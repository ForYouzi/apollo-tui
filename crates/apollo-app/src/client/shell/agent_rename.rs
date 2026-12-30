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

fn displayed<'a>(
    s: &'a ClientShellSnapshot,
    id: &str,
) -> Option<&'a crate::protocol::ClientShellAgent> {
    // The request takes names as well as IDs, so nothing but an ID may get into it.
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
        && a.display_agent
            .as_deref()
            .or(a.agent.as_deref())
            .is_some_and(|kind| !kind.is_empty()))
    .then_some(a)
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
        if !self.config.apollo_ui || !self.supports_endpoint_method_name("agent.rename") {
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
        let a = displayed(s, pane).ok_or("No current agent in this pane")?;
        Ok(Target {
            endpoint: endpoint.clone(),
            generation: stamp.generation,
            boot: stamp.boot_id,
            pane: pane.into(),
            tab: a.tab_id.clone(),
            kind: a.agent.clone(),
            display: a.display_agent.clone(),
            original: a.name.clone(),
        })
    }

    pub(super) fn open_focused_agent_rename(&mut self, out: &mut ClientShellInput) {
        self.open_agent_rename_for(
            &self.active_endpoint_id.clone(),
            &self.focused_pane_id().unwrap_or_default(),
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
            || !displayed(snapshot, &t.pane).is_some_and(|a| {
                a.tab_id == t.tab
                    && a.agent == t.kind
                    && a.display_agent == t.display
                    && (a.name == t.original
                        || (e.saving()
                            && a.name.as_deref().unwrap_or_default() == p.input.as_str()))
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
