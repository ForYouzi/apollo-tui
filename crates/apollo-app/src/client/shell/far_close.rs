//! A close that the engine in front can't do alone, or that a person said yes to. Programs of other
//! machines end first, then the tab goes. Each machine gets its part with what the person was told: when
//! another program is there by then, nothing ends there and the person is asked again. What the line to
//! a machine lost is not closed later.

use apollo_layout::Refused;

use super::close_plan::{CloseScope, Keep, NoPlan, Said};
use super::layout_writes::{Failed, Then};
use super::*;
use crate::api::schema::{Method, ResponseResult};

struct HeldClose {
    machine: ClientEndpointId,
    generation: Option<u64>,
    boot_id: String,
    method: Method,
    places: Vec<(ClientEndpointId, String)>,
}

#[derive(Default)]
pub(super) struct Closes {
    /// What the person was told, by the ids of the requests, until these are dispatched.
    approved: HashMap<String, (CloseScope, Said)>,
    held: HashMap<String, HeldClose>,
}

impl Closes {
    pub(super) fn is_closing(&self, machine: &ClientEndpointId, place: &str) -> bool {
        let mut places = self.held.values().flat_map(|close| &close.places);
        places.any(|(one, id)| (one, id.as_str()) == (machine, place))
    }
}

impl ClientShellState {
    /// This request closes what a person said yes to, and nothing else.
    pub(super) fn approve(&mut self, actions: &[ClientShellAction], asked: &(CloseScope, Said)) {
        for action in actions {
            let ClientShellAction::Endpoint { endpoint_id, request, .. } = action else { continue };
            if self.close_scope_of(endpoint_id, &request.method).is_some() {
                self.layout_writes.closes.approved.insert(request.id.clone(), asked.clone());
            }
        }
    }

    /// Takes a close that is more than one machine does, or that has to name what it closes. Gives back
    /// what goes to the engine in front as it is.
    pub(crate) fn hold_close(&mut self, action: ClientShellAction) -> Option<ClientShellAction> {
        let ClientShellAction::Endpoint { endpoint_id, boot_id, request, .. } = &action else {
            return Some(action);
        };
        let Some(scope) = self.close_scope_of(endpoint_id, &request.method) else {
            return Some(action);
        };
        let asked = self.layout_writes.closes.approved.remove(&request.id);
        let keep = match &scope {
            CloseScope::Tab(_, keep) | CloseScope::Workspaces(.., keep) => *keep,
            _ => Keep::Nothing,
        };
        let (machine, id, boot_id) = (endpoint_id.clone(), request.id.clone(), boot_id.clone());
        let plan = match self.close_plan(&scope) {
            Ok(plan) => plan,
            // That engine says itself what it thinks of it.
            Err(NoPlan::Older | NoPlan::Gone) => return Some(action),
            Err(no) => {
                let why = format!("{} Nothing was closed.", self.why_no_plan(&no));
                self.end_request(&boot_id, &id, "program_not_closed", why);
                return None;
            }
        };
        // An engine from before these writes knows only the request.
        let can_name = self.methods_of(&machine, "workspace.add_part");
        let is_same = asked.as_ref().is_none_or(|(told, said)| *told == scope && *said == plan.said);
        if is_same && !plan.is_mixed && !(asked.is_some() && can_name) {
            return Some(action);
        }
        if !plan.keeps_space && self.closes_a_group(&machine, &request.method) {
            // The engine asks the same when such a tab is its alone.
            self.end_request(&boot_id, &id, "confirmation_required", String::new());
            return None;
        }
        let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == machine);
        let held = HeldClose {
            generation: endpoint.and_then(|one| one.snapshot_generation),
            machine: machine.clone(),
            boot_id,
            method: request.method.clone(),
            places: plan.places,
        };
        self.layout_writes.closes.held.insert(id.clone(), held);
        if !is_same {
            let refused = Some(Refused::Changed);
            let failed = Failed { machine, written: 0, is_unknown: false, refused, message: String::new() };
            self.far_is_closed(&id, Some(failed));
            return None;
        }
        let parts = plan.jobs.into_iter().flatten().collect();
        self.write_closes(parts, keep, &plan.said, Then::Close(id));
        None
    }

    /// Whether the last tab of a workspace goes that others were made from.
    fn closes_a_group(&self, machine: &ClientEndpointId, method: &Method) -> bool {
        let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == *machine);
        let Some(snapshot) = endpoint.and_then(|one| one.snapshot.as_deref()) else { return false };
        let tab_id = match method {
            Method::TabClose(target) => &target.tab_id,
            Method::TabDetachClose(params) if !params.close_group => &params.tab_id,
            // The last pane takes its tab along.
            Method::PaneClose(target) => {
                let pane = snapshot.panes.iter().find(|pane| pane.pane_id == target.pane_id);
                let Some(pane) = pane else { return false };
                if snapshot.panes.iter().filter(|one| one.tab_id == pane.tab_id).count() > 1 {
                    return false;
                }
                &pane.tab_id
            }
            _ => return false,
        };
        let Some(tab) = snapshot.tabs.iter().find(|tab| tab.tab_id == *tab_id) else { return false };
        let is_last = snapshot.tabs.iter().filter(|one| one.workspace_id == tab.workspace_id).count() == 1;
        let mut workspaces = snapshot.workspaces.iter();
        let workspace = workspaces.find(|one| one.workspace_id == tab.workspace_id);
        is_last && workspace.is_some_and(|one| sidebar::workspace_close_is_group(snapshot, one))
    }

    fn end_request(&mut self, boot_id: &str, request: &str, code: &str, message: String) -> bool {
        let error = ClientShellEndpointError { code: Some(code.into()), message };
        self.handle_endpoint_result(boot_id, request, Err(error)).0
    }

    /// Everything is closed, or the close went no further than this.
    pub(super) fn far_is_closed(&mut self, request: &str, failed: Option<Failed>) -> bool {
        let Some(held) = self.layout_writes.closes.held.remove(request) else {
            return false;
        };
        let Some(failed) = failed else {
            return self.handle_endpoint_result(&held.boot_id, request, Ok(ResponseResult::Ok {})).0;
        };
        // The same tab of another machine, or of an engine that started since, is not what was meant.
        let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == held.machine);
        let is_same = self.active_endpoint_id == held.machine
            && endpoint.is_some_and(|one| {
                one.snapshot_generation == held.generation
                    && one.snapshot.as_deref().is_some_and(|snapshot| snapshot.boot_id == held.boot_id)
            });
        if failed.refused == Some(Refused::Changed)
            && is_same
            && self.overlay.is_none()
            && self.pending_requests.contains_key(request)
        {
            self.end_request(&held.boot_id, request, "stale_target", String::new());
            if self.ask_close_again(&held.method) {
                let title = match failed.written {
                    0 => "Nothing was closed yet",
                    _ => "Not all was closed yet",
                };
                self.say_not_done(title, "Something changed there. Look again.");
                return true;
            }
        }
        let label = self.endpoint_label(&failed.machine);
        let message = match (&failed.refused, failed.is_unknown) {
            (_, true) => format!("{label} went away meanwhile. See what still runs there."),
            (Some(Refused::Changed), _) => format!("Something else runs there now, on {label}."),
            _ => failed.message,
        };
        let message = match failed.written {
            0 if !failed.is_unknown => format!("{message} Nothing was closed."),
            _ => message,
        };
        if self.pending_requests.contains_key(request) && is_same {
            return self.end_request(&held.boot_id, request, "program_not_closed", message);
        }
        self.pending_requests.remove(request);
        self.say_not_done("Not closed", &message);
        true
    }
}
