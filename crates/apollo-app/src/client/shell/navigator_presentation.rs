use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NavigatorStamp {
    pub(crate) tree_target: Option<Box<tree::TreeId>>,
    pub(crate) boot_id: String,
    pub(crate) palette_command: Option<&'static str>,
    pub(crate) generation: u64,
}

#[derive(Default)]
pub(super) struct NavigatorFrame {
    // The hit map belongs to the newest composition, not necessarily the newest successful write.
    sequence: u64,
    presented: bool,
    retired_selection: bool,
}

impl ClientNavigatorTarget {
    pub(super) fn endpoint(&self) -> &ClientEndpointId {
        match self {
            Self::Machine { endpoint_id }
            | Self::Workspace { endpoint_id, .. }
            | Self::Pane { endpoint_id, .. } => endpoint_id,
        }
    }
}

impl NavigatorFrame {
    pub(super) fn invalidate(&mut self) {
        self.sequence = self.sequence.wrapping_add(1);
        self.presented = false;
    }

    pub(super) fn presented(&self) -> bool {
        self.presented
    }

    pub(super) fn reselected(&mut self) {
        self.retired_selection = false;
    }

    pub(super) fn reset_selection(&mut self) {
        self.invalidate();
        self.reselected();
    }

    pub(super) fn retire(
        &mut self,
        id: &ClientEndpointId,
        overlay: Option<&ClientShellOverlay>,
        hits: &ShellHitMap,
    ) {
        if matches!(overlay, Some(ClientShellOverlay::CommandPalette(_))) {
            self.invalidate();
            return;
        }
        let Some(ClientShellOverlay::Navigator(nav)) = overlay else {
            return;
        };
        let selected = nav.selected.as_ref().or_else(|| {
            hits.navigator_selected_row
                .and_then(|i| hits.navigator_rows.get(i))
                .map(|(_, t)| t)
        });
        if selected.is_some_and(|t| {
            t.endpoint() == id && !matches!(t, ClientNavigatorTarget::Machine { .. })
        }) {
            self.retired_selection = true;
        }
        self.invalidate();
    }
}

impl ClientShellState {
    pub(super) fn navigator_guard_active(&self) -> bool {
        self.config.apollo_ui
            && matches!(
                self.overlay,
                Some(ClientShellOverlay::Navigator(_) | ClientShellOverlay::CommandPalette(_))
            )
    }

    pub(super) fn begin_navigator_frame(&mut self) -> Option<u64> {
        if !self.config.apollo_ui {
            return None;
        }
        self.navigator_frame.invalidate();
        Some(self.navigator_frame.sequence)
    }

    pub(crate) fn invalidate_navigator_presentation(&mut self) {
        if self.config.apollo_ui {
            self.navigator_frame.invalidate();
        }
    }

    pub(crate) fn commit_navigator_frame(&mut self, sequence: Option<u64>) {
        self.navigator_frame.presented =
            sequence == Some(self.navigator_frame.sequence) && self.config.apollo_ui;
        if self.navigator_frame.presented {
            if let Some(ClientShellOverlay::CommandPalette(p)) = self.overlay.as_mut() {
                if let Some((_, row)) = self
                    .hits
                    .palette_selected
                    .and_then(|i| self.hits.palette_rows.get(i))
                {
                    p.anchor = Some(Box::new(row.clone()));
                }
            }
        }
    }

    pub(super) fn retire_navigator_endpoint(&mut self, id: &ClientEndpointId) {
        if self.navigator_guard_active() {
            self.navigator_frame
                .retire(id, self.overlay.as_ref(), &self.hits);
        }
    }

    pub(super) fn navigator_stamp(&self, target: &ClientNavigatorTarget) -> Option<NavigatorStamp> {
        let endpoint = self
            .endpoints
            .iter()
            .find(|e| &e.endpoint_id == target.endpoint())?;
        if endpoint.status != ClientEndpointStatus::Online {
            return None;
        }
        Some(NavigatorStamp {
            tree_target: None,
            palette_command: None,
            generation: endpoint.snapshot_generation?,
            boot_id: endpoint.snapshot.as_ref()?.boot_id.clone(),
        })
    }

    pub(super) fn navigator_target_available(&self, target: &ClientNavigatorTarget) -> bool {
        let Some(e) = self
            .endpoints
            .iter()
            .find(|e| &e.endpoint_id == target.endpoint())
        else {
            return false;
        };
        let method = match target {
            ClientNavigatorTarget::Machine { .. } if e.status != ClientEndpointStatus::Online => {
                return true
            }
            ClientNavigatorTarget::Machine { .. } => None,
            ClientNavigatorTarget::Workspace { .. } => Some("workspace.focus"),
            ClientNavigatorTarget::Pane { .. } => Some("pane.focus"),
        };
        e.status == ClientEndpointStatus::Online
            && e.snapshot.is_some()
            && e.snapshot_generation.is_some()
            && method.is_none_or(|m| e.methods.as_ref().is_none_or(|methods| methods.contains(m)))
    }

    pub(super) fn navigator_enter_presented(&self, target: &ClientNavigatorTarget) -> bool {
        self.navigator_frame.presented
            && !self.navigator_frame.retired_selection
            && self
                .hits
                .navigator_selected_row
                .and_then(|i| self.hits.navigator_rows.get(i))
                .is_some_and(|(_, shown)| shown == target)
            && self.navigator_target_available(target)
    }

    pub(crate) fn navigator_activation_current(
        &self,
        endpoint_id: &ClientEndpointId,
        target: Option<&ClientEndpointFocusTarget>,
        stamp: &NavigatorStamp,
    ) -> bool {
        let Some(endpoint) = self
            .endpoints
            .iter()
            .find(|e| &e.endpoint_id == endpoint_id)
        else {
            return false;
        };
        if endpoint.status != ClientEndpointStatus::Online
            || endpoint.snapshot_generation != Some(stamp.generation)
        {
            return false;
        }
        let Some(snapshot) = endpoint
            .snapshot
            .as_ref()
            .filter(|s| s.boot_id == stamp.boot_id)
        else {
            return false;
        };
        if stamp
            .tree_target
            .as_ref()
            .is_some_and(|id| !id.current(self) || id.target.endpoint() != endpoint_id)
        {
            return false;
        }
        let supports = |name| endpoint.methods.as_ref().is_none_or(|m| m.contains(name));
        match target {
            Some(ClientEndpointFocusTarget::Pane(id)) => {
                supports("pane.focus")
                    && (snapshot.panes.iter().any(|p| &p.pane_id == id)
                        || snapshot.agents.iter().any(|a| &a.pane_id == id))
            }
            Some(ClientEndpointFocusTarget::Tab(id)) => {
                supports("tab.focus") && snapshot.tabs.iter().any(|t| &t.tab_id == id)
            }
            Some(ClientEndpointFocusTarget::Workspace(id)) => {
                supports("workspace.focus")
                    && snapshot.workspaces.iter().any(|w| &w.workspace_id == id)
            }
            None => true,
            #[cfg(windows)]
            _ => false,
        }
    }
}
