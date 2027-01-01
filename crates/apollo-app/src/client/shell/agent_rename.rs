use super::*;

pub(super) const STALE: &str = "Agent or machine changed; reopen to rename";
const ELSEWHERE: &str = "Show the machine of this agent first";
const UNAVAILABLE: &str = "This agent cannot be renamed now";
const TIMED_OUT: &str = "Rename timed out; check the current agent name";
/// The most of an answer that the box shows.
const REASON: usize = 160;

/// The agent that a person sees while the box opens. Another one never gets its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    endpoint: ClientEndpointId,
    generation: u64,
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
    /// The request that is on its way.
    request: Option<String>,
    pub(super) error: Option<String>,
    retired: bool,
}

impl Editor {
    pub(super) fn saving(&self) -> bool {
        self.request.is_some()
    }
}

impl ClientRenameOverlay {
    pub(super) fn saving_agent(&self) -> bool {
        matches!(&self.target, ClientRenameTarget::Agent(e) if e.saving())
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
    // The request takes names as well as IDs, so nothing but an ID may get into it.
    let kind = |a: &crate::protocol::ClientShellAgent| {
        a.display_agent.as_deref().or(a.agent.as_deref()).is_some_and(|kind| !kind.is_empty())
    };
    let far = facts.iter().flat_map(|facts| &facts.from_far).map(|far| &far.agent);
    let mut without_pane = s.agents.iter().chain(far).filter(|a| a.pane_id == id && !a.has_pane());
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
        if endpoint != &self.active_endpoint_id {
            return Err(ELSEWHERE);
        }
        if !self.supports_endpoint_method_name("agent.rename") {
            return Err(UNAVAILABLE);
        }
        let stamp = self.palette_stamp(endpoint).ok_or(UNAVAILABLE)?;
        let s = self.snapshot.as_ref().ok_or(UNAVAILABLE)?;
        if self.active_snapshot_generation != Some(stamp.generation)
            || stamp.boot_id.is_empty()
            || stamp.boot_id != s.boot_id
            || !self.endpoint_snapshot_matches(endpoint, stamp.generation, &s.boot_id, s.revision)
        {
            return Err(STALE);
        }
        let own = self.endpoints.iter().find(|own| own.endpoint_id == *endpoint);
        let facts = own.and_then(|own| own.facts.as_deref());
        let a = displayed(s, facts, pane).ok_or("No current agent in this pane")?;
        Ok(Target {
            endpoint: endpoint.clone(),
            generation: stamp.generation,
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
                self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                    origin: None,
                    title: "rename agent",
                    input: TextEditor::new(target.original.as_deref().unwrap_or_default(), true),
                    target: ClientRenameTarget::Agent(Box::new(Editor {
                        target,
                        request: None,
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

    fn editor_current(&self, e: &Editor) -> bool {
        !e.retired
            && self
                .agent_rename_target(&e.target.endpoint, &e.target.pane)
                .is_ok_and(|current| current == e.target)
    }

    pub(super) fn check_rename_snapshot(
        &mut self,
        endpoint: &ClientEndpointId,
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
        if endpoint != &t.endpoint {
            return;
        }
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

    /// The box stays with its text, so that what is typed on goes nowhere else.
    pub(super) fn retire_agent_rename(&mut self) {
        if let Some(ClientShellOverlay::Rename(p)) = &mut self.overlay {
            if let ClientRenameTarget::Agent(e) = &mut p.target {
                e.retired = true;
                e.request = None;
                e.error = Some(STALE.into());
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
        let name = (!p.input.is_empty()).then(|| p.input.to_string());
        if !e.saving() {
            let valid = name.as_deref().map_or(Ok(()), crate::app::validate_agent_name);
            let taken = name.is_some()
                && self.snapshot.as_ref().is_some_and(|s| {
                    let mut others = s.agents.iter().filter(|a| a.pane_id != e.target.pane);
                    others.any(|a| a.name == name)
                });
            e.error = if !self.editor_current(e) {
                Some(STALE.into())
            } else if let Err(reason) = valid {
                Some(reason.into())
            } else if taken {
                Some("Agent name already in use".into())
            } else {
                let request = format!("client-shell:{}", self.next_request_id);
                let method = crate::api::schema::Method::AgentRename(
                    crate::api::schema::AgentRenameParams {
                        target: e.target.pane.clone(),
                        name,
                    },
                );
                let kind = PendingEndpointKind::AgentRename;
                if self.push_endpoint_method_with_kind(method, kind, out) {
                    e.request = Some(request);
                    None
                } else {
                    Some(UNAVAILABLE.into())
                }
            };
        }
        self.overlay = Some(ClientShellOverlay::Rename(p));
        out.repaint = true;
    }

    /// The answer to a request. One that nobody waits for any more changes nothing.
    pub(super) fn finish_agent_rename(
        &mut self,
        request: &str,
        result: Result<(), ClientShellEndpointError>,
    ) -> bool {
        let Some(ClientShellOverlay::Rename(p)) = &mut self.overlay else {
            return false;
        };
        let ClientRenameTarget::Agent(e) = &mut p.target else {
            return false;
        };
        if e.request.as_deref() != Some(request) {
            return false;
        }
        e.request = None;
        if let Err(error) = result {
            e.error = Some(match error.code.as_deref() {
                Some("agent_name_taken") => "Agent name already in use".into(),
                Some("endpoint_timeout") => TIMED_OUT.into(),
                Some("endpoint_cancelled") => STALE.into(),
                _ => {
                    let shown = error.message.chars().filter(|c| !c.is_control());
                    shown.take(REASON).collect()
                }
            });
            return true;
        }
        let done = self.overlay.take();
        if let Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            origin: Some(ActionOrigin::Palette(row)),
            ..
        })) = &done
        {
            self.record_palette_success(row);
        }
        true
    }
}
