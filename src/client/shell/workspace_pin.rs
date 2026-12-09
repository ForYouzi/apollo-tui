//! Workspace pins are local to one client. A focus request is not a focus acknowledgement.
use super::*;
use crate::api::schema::Method;

const FOCUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

pub(super) struct PendingPin {
    pub(super) target: WorkspaceNavigationTarget,
    pub(super) request_id: String,
    deadline: std::time::Instant,
}

impl ClientShellState {
    pub(crate) fn set_launch_workspace(&mut self, selector: String) {
        self.launch_workspace = Some((selector, std::time::Instant::now() + FOCUS_TIMEOUT));
    }

    pub(super) fn awaiting_workspace(&self) -> bool {
        self.launch_workspace.is_some() || self.tree.pending_pin.is_some()
    }

    pub(super) fn cancel_workspace_selection(&mut self, reason: &str) {
        self.launch_workspace = None;
        self.clear_workspace_pin();
        self.receive_endpoint_unavailable(reason.into());
    }

    pub(in crate::client) fn tick_workspace_pin(&mut self, now: std::time::Instant) -> bool {
        if self
            .launch_workspace
            .as_ref()
            .is_some_and(|(_, deadline)| now >= *deadline)
            || self
                .tree
                .pending_pin
                .as_ref()
                .is_some_and(|p| now >= p.deadline)
        {
            self.cancel_workspace_selection("Workspace focus timed out; showing all workspaces");
            true
        } else {
            false
        }
    }

    pub(super) fn clear_workspace_pin(&mut self) {
        self.tree.pin = None;
        self.tree.pending_pin = None;
        self.tree.workspace_only = false;
        self.tree.dirty = true;
        self.workspace_scroll = 0;
    }
    pub(super) fn request_workspace_pin(
        &mut self,
        target: WorkspaceNavigationTarget,
        out: &mut ClientShellInput,
    ) {
        if self.snapshot.as_ref().is_none_or(|s| {
            s.workspaces
                .iter()
                .filter(|w| w.workspace_id == target.workspace_id)
                .count()
                != 1
        }) || target.endpoint_id != self.active_endpoint_id
            || target.generation.is_none()
            || !self.navigation_target_valid(&target)
        {
            out.repaint |=
                self.receive_endpoint_unavailable("Workspace changed; select it again".into());
            return;
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.focused_workspace_id.as_ref() == Some(&target.workspace_id))
        {
            self.tree.pending_pin = None;
            self.tree.pin = Some(target);
            self.tree.workspace_only = true;
            self.tree.dirty = true;
            self.workspace_scroll = 0;
            out.repaint = true;
            return;
        }
        if self.push_endpoint_method_with_kind(
            Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget {
                workspace_id: target.workspace_id.clone(),
            }),
            PendingEndpointKind::PinWorkspace,
            out,
        ) {
            if let Some(ClientShellAction::Endpoint {
                expected_generation,
                request,
                ..
            }) = out.actions.last_mut()
            {
                *expected_generation = target.generation;
                self.tree.pending_pin = Some(PendingPin {
                    target,
                    request_id: request.id.clone(),
                    deadline: std::time::Instant::now() + FOCUS_TIMEOUT,
                });
            }
        }
    }
    pub(super) fn reconcile_workspace_pin(&mut self) {
        if let Some(pending) = self.tree.pending_pin.as_ref() {
            let target = &pending.target;
            if target.endpoint_id != self.active_endpoint_id
                || !self.navigation_target_valid(target)
            {
                self.tree.pending_pin = None;
                self.receive_endpoint_unavailable(
                    "Selected workspace is no longer available".into(),
                );
            } else if self
                .snapshot
                .as_ref()
                .and_then(|s| s.focused_workspace_id.as_ref())
                == Some(&target.workspace_id)
            {
                self.tree.pin = self.tree.pending_pin.take().map(|p| p.target);
                self.tree.workspace_only = true;
                self.tree.dirty = true;
                self.workspace_scroll = 0;
            } else if !self.pending_requests.contains_key(&pending.request_id) {
                // The reply arrived, but this client's next snapshot focused elsewhere.
                self.cancel_workspace_selection("Workspace focus changed; showing all workspaces");
            }
        }
        if self.tree.pin.as_ref().is_some_and(|p| {
            p.endpoint_id != self.active_endpoint_id
                || !self.navigation_target_valid(p)
                || self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.focused_workspace_id.as_ref())
                    != Some(&p.workspace_id)
        }) {
            self.clear_workspace_pin();
            self.receive_endpoint_unavailable(
                "Focused workspace is no longer active; showing all workspaces".into(),
            );
        }
    }
    pub(super) fn scoped_agent_pane_ids(&self, snapshot: &ClientShellSnapshot) -> Vec<String> {
        let mut agents = super::agent_sidebar::ordered_agent_pane_ids(
            snapshot,
            self.config.agent_panel_sort,
        );
        if self.tree.pin.is_some() {
            agents.retain(|pane| {
                self.pin_allows_target(
                    &self.active_endpoint_id,
                    &ClientEndpointFocusTarget::Pane(pane.clone()),
                )
            });
        }
        agents
    }

    pub(super) fn pin_allows_target(
        &self,
        endpoint: &ClientEndpointId,
        t: &ClientEndpointFocusTarget,
    ) -> bool {
        let Some(pin) = &self.tree.pin else {
            return true;
        };
        if &pin.endpoint_id != endpoint {
            return false;
        }
        let Some(s) = self.snapshot.as_ref() else {
            return false;
        };
        match t {
            ClientEndpointFocusTarget::Workspace(w) => w == &pin.workspace_id,
            ClientEndpointFocusTarget::Tab(id) => s
                .tabs
                .iter()
                .any(|t| t.tab_id == *id && t.workspace_id == pin.workspace_id),
            ClientEndpointFocusTarget::Pane(id) => s
                .panes
                .iter()
                .any(|p| p.pane_id == *id && p.workspace_id == pin.workspace_id),
            #[cfg(windows)]
            ClientEndpointFocusTarget::Notification { pane_id, .. } => s
                .panes
                .iter()
                .any(|p| p.pane_id == *pane_id && p.workspace_id == pin.workspace_id),
        }
    }
    pub(crate) fn resolve_launch_workspace(&mut self) -> Result<ClientShellInput, String> {
        let mut out = ClientShellInput::default();
        if !self.active_endpoint_id.is_local() || self.active_snapshot_generation.is_none() {
            return Ok(out);
        }
        let Some(s) = self.snapshot.as_ref() else {
            return Ok(out);
        };
        let Some((selector, _)) = self.launch_workspace.take() else {
            return Ok(out);
        };
        let mut ids = s.workspaces.iter().filter(|w| w.workspace_id == selector);
        let id = ids.next().map(|w| &w.workspace_id);
        if ids.next().is_some() {
            return Err(format!("Ambiguous workspace ID {selector:?}"));
        }
        let mut named = s.workspaces.iter().filter(|w| w.label == selector);
        let id = if let Some(id) = id {
            id
        } else {
            let w = named
                .next()
                .ok_or_else(|| format!("No workspace named {selector:?}"))?;
            if named.next().is_some() {
                return Err(format!("Ambiguous workspace name {selector:?}; use its ID"));
            }
            &w.workspace_id
        };
        let target = self
            .navigation_target(&self.active_endpoint_id, id)
            .ok_or("Workspace is no longer available")?;
        self.request_workspace_pin(target, &mut out);
        if self.tree.pin.is_none() && self.tree.pending_pin.is_none() {
            return Err("Could not focus the requested workspace".into());
        }
        Ok(out)
    }
}
