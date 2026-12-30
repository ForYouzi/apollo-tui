use super::*;
use crate::client::agent_rename::{self as lane, Session, Submission};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    generation: u64,
    epoch: u64,
    boot: String,
    pane: String,
    tab: String,
    kind: Option<String>,
    display: Option<String>,
    original: Option<String>,
}

#[derive(Debug)]
pub(super) struct Editor {
    target: Target,
    session: Arc<Session>,
    seq: Option<u64>,
    stopped: Arc<AtomicBool>,
    pub(super) error: Option<String>,
    retired: bool,
}
impl ClientRenameOverlay {
    pub(super) fn saving_agent(&self) -> bool {
        matches!(&self.target, ClientRenameTarget::Agent(e) if e.saving())
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl Editor {
    fn cancel(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(seq) = self.seq.take() {
            self.session.cancel(seq);
        }
    }
    pub(super) fn saving(&self) -> bool {
        self.seq.is_some()
    }
}

/// What the editor of a name shows about its agent.
#[derive(Debug, PartialEq)]
struct Shown<'a> {
    /// Empty without a pane.
    tab: &'a str,
    kind: Option<&'a str>,
    display: Option<&'a str>,
    name: Option<&'a str>,
}

impl<'a> From<&'a crate::protocol::ClientShellAgent> for Shown<'a> {
    fn from(agent: &'a crate::protocol::ClientShellAgent) -> Self {
        Self {
            tab: &agent.tab_id,
            kind: agent.agent.as_deref(),
            display: agent.display_agent.as_deref(),
            name: agent.name.as_deref(),
        }
    }
}

/// Without a name of its own an agent has the one that its starter gave it.
fn has_name(shown: Option<&str>, submitted: &str) -> bool {
    submitted.is_empty() || shown == Some(submitted)
}

fn displayed<'a>(
    s: &'a ClientShellSnapshot,
    facts: Option<&'a crate::protocol::endpoint::SessionFacts>,
    id: &str,
) -> Option<Shown<'a>> {
    let mut detached = facts.iter().flat_map(|facts| &facts.detached_agents);
    if let Some(agent) = detached.find(|agent| agent.terminal_id == id) {
        return Some(Shown {
            tab: "",
            kind: agent.agent.as_deref(),
            display: agent.display_agent.as_deref(),
            name: agent.name.as_deref(),
        });
    }
    // Stock accepts names as well as IDs. Never let an alias enter that resolver.
    let kind = |a: &crate::protocol::ClientShellAgent| {
        a.display_agent.as_deref().or(a.agent.as_deref()).is_some_and(|kind| !kind.is_empty())
    };
    let mut without_pane = s.agents.iter().filter(|a| a.pane_id == id && !a.has_pane());
    if let Some(agent) = without_pane.next() {
        return (without_pane.next().is_none() && kind(agent)).then(|| agent.into());
    }
    let ws = crate::workspace::public_pane_workspace(id)?;
    let mut panes = s.panes.iter().filter(|p| p.pane_id == id);
    let p = panes.next()?;
    let mut agents = s.agents.iter().filter(|a| a.pane_id == id);
    let a = agents.next()?;
    (panes.next().is_none()
        && agents.next().is_none()
        && ws == p.workspace_id
        && ws == a.workspace_id
        && p.tab_id == a.tab_id
        && kind(a))
    .then(|| a.into())
}

impl ClientShellState {
    pub(super) fn agent_rename_target(
        &self,
        endpoint: &ClientEndpointId,
        pane: &str,
    ) -> Result<Target, &'static str> {
        if !self.config.apollo_ui || !endpoint.is_local() || !self.panes_are_local() {
            return Err(lane::UNAVAILABLE);
        }
        let session = self.rename_session.as_ref().ok_or(lane::UNAVAILABLE)?;
        let epoch = session.active_epoch().ok_or(lane::UNAVAILABLE)?;
        let stamp = self.palette_stamp(endpoint).ok_or(lane::UNAVAILABLE)?;
        let s = self.snapshot.as_ref().ok_or(lane::UNAVAILABLE)?;
        if self.active_snapshot_generation != Some(session.generation)
            || session.generation != stamp.generation
            || stamp.boot_id.is_empty()
            || !self.endpoint_snapshot_matches(endpoint, session.generation, &s.boot_id, s.revision)
            || stamp.boot_id != s.boot_id
        {
            return Err(lane::STALE);
        }
        let own = self.endpoints.iter().find(|own| own.endpoint_id == *endpoint);
        let facts = own.and_then(|own| own.facts.as_deref());
        let a = displayed(s, facts, pane).ok_or("No current agent in this pane")?;
        Ok(Target {
            generation: stamp.generation,
            epoch,
            boot: stamp.boot_id,
            pane: pane.into(),
            tab: a.tab.to_owned(),
            kind: a.kind.map(str::to_owned),
            display: a.display.map(str::to_owned),
            original: a.name.map(str::to_owned),
        })
    }

    pub(super) fn open_focused_agent_rename(&mut self, out: &mut ClientShellInput) {
        self.open_agent_rename_for(
            &self.active_endpoint_id.clone(),
            &self.looked_at_id().unwrap_or_default(),
            out,
        );
    }

    pub(super) fn open_agent_rename_for(
        &mut self,
        endpoint: &ClientEndpointId,
        pane: &str,
        out: &mut ClientShellInput,
    ) {
        out.repaint = true;
        match self.agent_rename_target(endpoint, pane) {
            Ok(target) => {
                let Some(session) = self.rename_session.clone() else {
                    return;
                };
                self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                    origin: None,
                    title: "rename agent",
                    input: TextEditor::new(target.original.as_deref().unwrap_or_default(), true),
                    target: ClientRenameTarget::Agent(Box::new(Editor {
                        target,
                        session,
                        seq: None,
                        stopped: Arc::default(),
                        retired: false,
                        error: None,
                    })),
                }));
            }
            Err(reason) => {
                self.receive_endpoint_unavailable(reason.into());
            }
        }
    }

    fn editor_current(&self, e: &Editor, submitted: Option<&str>) -> bool {
        if e.retired
            || !self
                .rename_session
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(s, &e.session))
        {
            return false;
        }
        self.agent_rename_target(&ClientEndpointId::Local, &e.target.pane)
            .is_ok_and(|mut current| {
                if let Some(name) = submitted {
                    if has_name(current.original.as_deref(), name) {
                        current.original.clone_from(&e.target.original);
                    }
                }
                current == e.target
            })
    }

    pub(super) fn check_rename_snapshot(
        &mut self,
        snapshot: &ClientShellSnapshot,
        facts: Option<&crate::protocol::endpoint::SessionFacts>,
        generation: Option<u64>,
    ) {
        let Some(ClientShellOverlay::Rename(p)) = &self.overlay else {
            return;
        };
        let ClientRenameTarget::Agent(e) = &p.target else {
            return;
        };
        let t = &e.target;
        if generation != Some(t.generation)
            || snapshot.boot_id != t.boot
            || !displayed(snapshot, facts, &t.pane).is_some_and(|a| {
                a.tab == t.tab
                    && a.kind == t.kind.as_deref()
                    && a.display == t.display.as_deref()
                    && (a.name == t.original.as_deref()
                        || (e.saving() && has_name(a.name, p.input.as_str())))
            })
        {
            self.retire_agent_rename();
        }
    }
    pub(in crate::client) fn retire_agent_rename(&mut self) {
        if let Some(ClientShellOverlay::Rename(p)) = &mut self.overlay {
            if let ClientRenameTarget::Agent(e) = &mut p.target {
                e.retired = true;
                e.cancel();
                e.error = Some(lane::STALE.into());
            }
        }
    }

    pub(super) fn submit_agent_rename(
        &mut self,
        mut p: ClientRenameOverlay,
        out: &mut ClientShellInput,
    ) {
        let ClientRenameTarget::Agent(e) = &mut p.target else {
            return;
        };
        if !e.saving() {
            e.error = if !self.editor_current(e, None) {
                Some(lane::STALE.into())
            } else if let Err(reason) = (!p.input.is_empty())
                .then_some(p.input.as_str())
                .map_or(Ok(()), crate::app::validate_agent_name)
            {
                Some(reason.into())
            } else if !p.input.is_empty()
                && self.snapshot.as_ref().is_some_and(|s| {
                    s.agents.iter().any(|a| {
                        a.pane_id != e.target.pane && a.name.as_deref() == Some(p.input.as_str())
                    })
                })
            {
                Some("Agent name already in use".into())
            } else {
                let seq = self.next_request_id;
                self.next_request_id += 1;
                e.seq = Some(seq);
                e.stopped = Arc::default();
                out.actions.push(ClientShellAction::RenameAgent(seq));
                None
            };
        }
        self.overlay = Some(ClientShellOverlay::Rename(p));
        out.repaint = true;
    }

    pub(in crate::client) fn dispatch_agent_rename(
        &mut self,
        seq: u64,
        endpoints: &crate::client::endpoint::EndpointRegistry,
    ) {
        let Some(ClientShellOverlay::Rename(p)) = &self.overlay else {
            return;
        };
        let ClientRenameTarget::Agent(e) = &p.target else {
            return;
        };
        if e.seq != Some(seq) {
            return;
        }
        let result = if !endpoints.active_id().is_local()
            || !endpoints.active_surface_available()
            || !endpoints.accepts(&ClientEndpointId::Local, e.target.generation)
            || !endpoints.has_rename_session(&e.session)
            || !self.editor_current(e, None)
            || !e.session.arm(seq, e.target.epoch)
        {
            Err(lane::STALE)
        } else {
            let job = Submission {
                session: e.session.clone(),
                seq,
                stopped: e.stopped.clone(),
                target: crate::api::schema::AgentRenameParams {
                    target: e.target.pane.clone(),
                    name: (!p.input.is_empty()).then(|| p.input.to_string()),
                },
                deadline: lane::deadline(),
            };
            self.rename_worker
                .as_ref()
                .ok_or(lane::UNAVAILABLE)
                .and_then(|tx| {
                    tx.try_send(job)
                        .map_err(|_| "Rename worker unavailable or busy")
                })
        };
        if let Err(error) = result {
            self.finish_agent_rename(seq, Err(error.into()));
        }
    }

    pub(in crate::client) fn finish_agent_rename(
        &mut self,
        seq: u64,
        result: Result<(), String>,
    ) -> bool {
        let Some(ClientShellOverlay::Rename(p)) = &self.overlay else {
            return false;
        };
        let ClientRenameTarget::Agent(e) = &p.target else {
            return false;
        };
        if e.seq != Some(seq) {
            return false;
        }
        let result = if self.editor_current(e, Some(&p.input)) {
            result
        } else {
            Err(lane::STALE.into())
        };
        let Some(ClientShellOverlay::Rename(mut p)) = self.overlay.take() else {
            return false;
        };
        if let Err(reason) = result {
            if let ClientRenameTarget::Agent(e) = &mut p.target {
                e.cancel();
                e.error = Some(reason);
            }
            self.overlay = Some(ClientShellOverlay::Rename(p));
        } else if let Some(ActionOrigin::Palette(row)) = &p.origin {
            self.record_palette_success(row);
        }
        true
    }
}
