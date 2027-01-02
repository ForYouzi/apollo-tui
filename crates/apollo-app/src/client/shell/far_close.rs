//! Closing a pane or a tab with programs of other machines. These end first, then their places go with
//! the tab. A tab with programs of this machine only goes the same way once a person was asked. Each
//! machine gets its part with what the person was asked about: when another program is
//! there by then, nothing ends there and the person is asked again. When one of the machines is away,
//! nothing is closed, and nothing is closed later either.

use apollo_layout::{shown_panes, Intent, Named, Refused, Spot, What, Writer};

use super::layout_writes::{Failed, Then};
use super::*;
use crate::api::schema::{Method, ResponseResult};

/// What a person said may end: programs by their terminals, and programs that are still being
/// started, each on its machine.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Approval {
    pub(super) programs: HashSet<(ClientEndpointId, String)>,
    pub(super) starts: HashSet<(ClientEndpointId, String)>,
    /// Agents without a pane, which end with the one that started them.
    pub(super) helpers: HashSet<(ClientEndpointId, String)>,
}

impl Approval {
    /// Whether nothing is there now that was not there when it was asked.
    pub(super) fn covers(&self, now: &Self) -> bool {
        now.programs.is_subset(&self.programs)
            && now.starts.is_subset(&self.starts)
            && now.helpers.is_subset(&self.helpers)
    }

    pub(super) fn named(&self, machine: &ClientEndpointId) -> Named {
        let of = |all: &HashSet<(ClientEndpointId, String)>| {
            all.iter().filter(|(one, _)| one == machine).map(|(_, id)| id.clone()).collect()
        };
        Named { programs: of(&self.programs), starts: of(&self.starts) }
    }
}

/// What is closed in the layout of the machine in front.
#[derive(Clone, Copy, Debug)]
pub(super) enum Closed<'a> {
    Workspace(&'a str),
    Tab(&'a str),
    Pane(&'a str),
}

impl Closed<'_> {
    pub(super) fn has(self, space: &str, tab: &str, pane: &str) -> bool {
        match self {
            Self::Workspace(one) => one == space,
            Self::Tab(one) => one == tab,
            Self::Pane(one) => one == pane,
        }
    }
}

struct HeldClose {
    boot_id: String,
    method: Method,
    /// The engine of the tab does the rest by this request. Without it the last write does.
    then: Option<ClientShellAction>,
    places: Vec<(ClientEndpointId, String)>,
}

#[derive(Default)]
pub(super) struct Closes {
    /// By the ids of their requests, until the question for them is dispatched.
    approved: HashMap<String, Approval>,
    held: HashMap<String, HeldClose>,
    /// Requests whose programs on other machines are closed.
    closed_first: HashSet<String>,
}

impl Closes {
    pub(super) fn is_closing(&self, machine: &ClientEndpointId, place: &str) -> bool {
        let mut places = self.held.values().flat_map(|close| &close.places);
        places.any(|(one, id)| (one, id.as_str()) == (machine, place))
    }
}

fn close(what: What, named: Named) -> Intent {
    Intent::Close { what, layout: None, named: Some(named), by: Writer::here(""), now_ms: 0 }
}

impl ClientShellState {
    /// What would end now, here and on the machines whose programs are shown there.
    pub(super) fn approval_for(&self, closed: Closed<'_>) -> Approval {
        let look = self.look_at_layouts();
        let sources = look.sources();
        let Some(here) = look.at(&self.active_endpoint_id) else {
            return Approval::default();
        };
        let shown = shown_panes(&sources);
        let mut approval = Approval::default();
        // Each pane that goes, by its machine.
        let mut panes: HashSet<(usize, &str)> = HashSet::new();
        for (space, tab, id, _) in sources[here].layout.panes() {
            if closed.has(&space.id, &tab.id, id) {
                panes.insert((here, id));
                let mut real = shown.iter().filter(|(_, (at, place))| (*at, place.as_str()) == (here, id));
                panes.extend(real.next().map(|((at, pane), _)| (*at, pane.as_str())));
            }
        }
        for (at, source) in sources.iter().enumerate() {
            let machine = look.machine(at);
            let goes = |id: &str| panes.contains(&(at, source.layout.resolve(id)));
            for (_, _, id, pane) in source.layout.panes() {
                if let Some(program) = pane.terminal.as_ref().filter(|_| goes(id)) {
                    approval.programs.insert((machine.clone(), program.clone()));
                }
            }
            for (op, start) in &source.layout.pending {
                let ends = match &start.to {
                    Some(Spot::Again { pane }) => goes(pane),
                    Some(Spot::Beside { pane, .. }) => !matches!(closed, Closed::Pane(_)) && goes(pane),
                    Some(Spot::NewTab { workspace, .. }) => {
                        at == here && matches!(closed, Closed::Workspace(one) if one == workspace)
                    }
                    Some(Spot::NewWorkspace { .. }) | None => false,
                };
                if ends && !start.closed {
                    approval.starts.insert((machine.clone(), op.clone()));
                }
            }
        }
        approval
    }

    /// This request closes what a person said yes to, and nothing else.
    pub(super) fn approve(&mut self, actions: &[ClientShellAction], approval: Approval) {
        for action in actions {
            let ClientShellAction::Endpoint { request, .. } = action else { continue };
            if matches!(request.method, Method::PaneClose(_) | Method::TabClose(_)) {
                self.layout_writes.closes.approved.insert(request.id.clone(), approval.clone());
            }
        }
    }

    /// Keeps a close of places where programs of other machines are. Gives back what does not wait.
    pub(crate) fn hold_close(&mut self, action: ClientShellAction) -> Option<ClientShellAction> {
        let ClientShellAction::Endpoint { endpoint_id, boot_id, request, .. } = &action else {
            return Some(action);
        };
        let (closed, keeps) = match &request.method {
            Method::PaneClose(params) => (Closed::Pane(&params.pane_id), None),
            Method::TabClose(params) => (Closed::Tab(&params.tab_id), None),
            Method::TabDetachClose(params) => (Closed::Tab(&params.tab_id), Some(params.all_panes)),
            _ => return Some(action),
        };
        if self.layout_writes.closes.closed_first.contains(&request.id) {
            return Some(action);
        }
        let now = self.approval_for(closed);
        let approval = self.layout_writes.closes.approved.remove(&request.id);
        let (id, boot_id, method) = (request.id.clone(), boot_id.clone(), request.method.clone());
        let look = self.look_at_layouts();
        let sources = look.sources();
        let Some(here) = look.at(endpoint_id) else { return Some(action) };
        let (mut places, mut parts, mut away) = (Vec::new(), Vec::new(), None);
        let approved = approval.as_ref().unwrap_or(&now);
        for ((at, real), (seen_at, place)) in shown_panes(&sources) {
            let mut panes = sources[here].layout.panes();
            let is_closed = |(space, tab, id, _): (&apollo_layout::Space, &apollo_layout::Tab, &str, _)| {
                id == place && closed.has(&space.id, &tab.id, id)
            };
            if seen_at != here || !panes.any(is_closed) {
                continue;
            }
            let machine = look.machine(at);
            if !sources[at].fresh {
                away = Some(machine.clone());
            }
            let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == *machine);
            let agents = endpoint.and_then(|one| one.snapshot.as_deref()).map(|one| &one.agents);
            let is_agent = || agents.is_some_and(|agents| agents.iter().any(|agent| agent.pane_id == real));
            let intent = match keeps {
                Some(all) if all || is_agent() => Intent::Detach { pane: real, now_ms: 0 },
                _ => close(What::Pane(real), approved.named(machine)),
            };
            places.push((endpoint_id.clone(), place));
            parts.push((machine.clone(), vec![intent]));
        }
        // What a person was asked about is closed by what the question named, also without another
        // machine. An engine from before that knows only the request.
        let is_asked = approval.is_some() && self.methods_of(endpoint_id, "workspace.add_part");
        if parts.is_empty() && !(is_asked && keeps.is_none()) {
            return Some(action);
        }
        let own = match closed {
            _ if keeps.is_some() => None,
            Closed::Pane(pane) => Some(What::Pane(pane.to_owned())),
            Closed::Tab(tab) | Closed::Workspace(tab) => Some(What::Tab(tab.to_owned())),
        };
        let then = own.is_none();
        if let Some(what) = own {
            parts.push((endpoint_id.clone(), vec![close(what, approved.named(endpoint_id))]));
        }
        let is_same = approved.covers(&now);
        let held = HeldClose { boot_id, method, then: then.then_some(action), places };
        self.layout_writes.closes.held.insert(id.clone(), held);
        let refused = (!is_same).then_some(Refused::Changed);
        if let Some(machine) = away.or_else(|| refused.as_ref().map(|_| self.active_endpoint_id.clone())) {
            let message = format!("{} is away.", self.endpoint_label(&machine));
            self.far_is_closed(&id, Some(Failed { machine, written: 0, is_unknown: false, refused, message }));
        } else {
            self.write_closes(parts, Then::Close(id));
        }
        None
    }

    /// Everything is closed, or the close went no further than this.
    pub(super) fn far_is_closed(&mut self, request: &str, failed: Option<Failed>) -> bool {
        let Some(held) = self.layout_writes.closes.held.remove(request) else {
            return false;
        };
        let Some(failed) = failed else {
            let Some(action) = held.then else {
                return self.handle_endpoint_result(&held.boot_id, request, Ok(ResponseResult::Ok {})).0;
            };
            self.layout_writes.closes.closed_first.insert(request.to_owned());
            self.layout_writes.actions.push(action);
            return false;
        };
        let end = |shell: &mut Self, code: &str, message: String| {
            let error = ClientShellEndpointError { code: Some(code.into()), message };
            shell.handle_endpoint_result(&held.boot_id, request, Err(error)).0
        };
        if failed.refused == Some(Refused::Changed) && self.overlay.is_none() && self.ask_close_again(&held.method) {
            end(self, "stale_target", String::new());
            let title = match failed.written {
                0 => "Nothing was closed yet",
                _ => "Not all was closed yet",
            };
            self.say_not_done(title, "Something new runs there. Look again.");
            return true;
        }
        let label = self.endpoint_label(&failed.machine);
        let message = match (&failed.refused, failed.is_unknown) {
            (_, true) => format!("{label} went away meanwhile. See what still runs there."),
            (Some(Refused::Changed), _) => "Something else runs there now.".to_owned(),
            _ => failed.message,
        };
        let message = match failed.written {
            0 if !failed.is_unknown => format!("{message} Nothing was closed."),
            _ => message,
        };
        end(self, "program_not_closed", message)
    }

    /// The answer to a request that closes places. Another window can have hidden them already.
    pub(super) fn note_places_closed(
        &mut self,
        request: &str,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> Result<ResponseResult, ClientShellEndpointError> {
        if !self.layout_writes.closes.closed_first.remove(request) {
            return result;
        }
        result.or_else(|error| match error.code.as_deref() {
            Some("pane_not_found" | "tab_not_found") => Ok(ResponseResult::Ok {}),
            _ => Err(error),
        })
    }
}
