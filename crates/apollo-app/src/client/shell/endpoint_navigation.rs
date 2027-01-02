use super::*;

impl ClientShellState {
    pub(super) fn active_endpoint_workspace_at(&self, point: (u16, u16)) -> Option<String> {
        self.hits
            .workspaces
            .iter()
            .find(|hit| {
                hit.endpoint_id == self.active_endpoint_id && super::contains(hit.rect, point)
            })
            .map(|hit| hit.workspace_id.clone())
    }

    pub(super) fn endpoint_workspace_is_draggable(&self, press: &ClientWorkspacePress) -> bool {
        press.tree.as_ref().is_none_or(|id| id.current(self))
            && press.endpoint_id == self.active_endpoint_id
            && self
                .snapshot
                .as_deref()
                .and_then(|snapshot| {
                    snapshot
                        .workspaces
                        .iter()
                        .find(|workspace| workspace.workspace_id == press.workspace_id)
                })
                .is_some_and(|workspace| {
                    !workspace
                        .worktree
                        .as_ref()
                        .is_some_and(|worktree| worktree.is_linked_worktree)
                })
    }

    pub(super) fn finish_endpoint_workspace_press(
        &mut self,
        press: ClientWorkspacePress,
        outcome: &mut ClientShellInput,
    ) {
        if let Some(id) = press.tree {
            self.accept_tree(&id, outcome);
            return;
        }
        self.focus_or_activate(
            press.endpoint_id,
            ClientEndpointFocusTarget::Workspace(press.workspace_id),
            outcome,
        );
    }

    pub(super) fn toggle_machine_section(
        &mut self,
        endpoint_id: &ClientEndpointId,
        outcome: &mut ClientShellInput,
    ) {
        self.tree.dirty = true;
        if !self.collapsed_endpoints.remove(endpoint_id) {
            self.collapsed_endpoints.insert(endpoint_id.clone());
        }
        outcome.repaint = true;
    }

    pub(super) fn handle_endpoint_machine_click(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(hit) = self
            .hits
            .machines
            .iter()
            .find(|hit| super::contains(hit.rect, point))
        else {
            return false;
        };
        let endpoint_id = hit.endpoint_id.clone();
        let collapse_toggle = super::contains(hit.collapse_toggle, point);
        if self.lists_by_workspace() && endpoint_id == self.active_endpoint_id && self.endpoint_is_online(&endpoint_id) {
            // There is nothing of its own to fold in this list.
            return true;
        }
        if collapse_toggle
            || (endpoint_id == self.active_endpoint_id
                && (endpoint_id.is_local()
                    || self.endpoint_is_online(&endpoint_id)
                    || self.endpoint_status(&endpoint_id) == Some(ClientEndpointStatus::Disabled)))
        {
            self.toggle_machine_section(&endpoint_id, outcome);
            if !collapse_toggle && endpoint_id.is_local() {
                self.activate_endpoint(endpoint_id, outcome);
            }
        } else {
            self.activate_endpoint(endpoint_id, outcome);
        }
        true
    }

    pub(super) fn handle_endpoint_agent_click(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some((endpoint_id, pane_id)) = self
            .hits
            .endpoint_agents
            .iter()
            .find(|(rect, _, _)| super::contains(*rect, point))
            .map(|(_, endpoint_id, pane_id)| (endpoint_id.clone(), pane_id.clone()))
        else {
            return false;
        };
        self.focus_or_activate(
            endpoint_id,
            ClientEndpointFocusTarget::Pane(pane_id),
            outcome,
        );
        true
    }

    pub(super) fn handle_endpoint_navigation(
        &mut self,
        action: crate::input::KeybindAction,
        outcome: &mut ClientShellInput,
    ) -> bool {
        use crate::input::KeybindAction;
        if !self.multi_endpoint_active() {
            return false;
        }
        if matches!(
            action,
            KeybindAction::SwitchTab(_) | KeybindAction::NextTab | KeybindAction::PreviousTab
        ) {
            self.project_tree();
            if !self.has_far_tabs() && self.tab_bar.hidden.is_empty() {
                return false;
            }
            if let Some(target) = self.bar_target(action) {
                self.focus_far_tab(target, outcome);
            }
            return true;
        }
        if !matches!(
            action,
            KeybindAction::PreviousWorkspace
                | KeybindAction::NextWorkspace
                | KeybindAction::PreviousAgent
                | KeybindAction::NextAgent
                | KeybindAction::PreviousAgentOnly
                | KeybindAction::NextAgentOnly
                | KeybindAction::FocusAgent(_)
        ) {
            return false;
        }
        if self.groups_by_workspace() {
            self.project_tree();
        }
        if let Some((id, t)) = self.relative_endpoint_target(action) {
            self.focus_catalog_target(id, t, outcome);
        }
        true
    }

    pub(super) fn focus_catalog_target(
        &mut self,
        endpoint: ClientEndpointId,
        target: ClientEndpointFocusTarget,
        out: &mut ClientShellInput,
    ) {
        let agent = matches!(target, ClientEndpointFocusTarget::Pane(_));
        if self.focus_or_activate(endpoint.clone(), target.clone(), out) && agent {
            if let ClientEndpointFocusTarget::Pane(pane) = target {
                if endpoint == self.active_endpoint_id {
                    self.reveal_endpoint_agent(&endpoint, &pane, self.hits.agent_body.height);
                } else {
                    self.pending_agent_reveal = Some((endpoint, pane));
                }
            }
            out.repaint = true;
        }
    }

    pub(super) fn relative_endpoint_target(
        &self,
        action: crate::input::KeybindAction,
    ) -> Option<(ClientEndpointId, ClientEndpointFocusTarget)> {
        use crate::input::KeybindAction;
        if let Some(pin) = &self.tree.pin {
            if matches!(
                action,
                KeybindAction::PreviousWorkspace | KeybindAction::NextWorkspace
            ) {
                return Some((
                    pin.endpoint_id.clone(),
                    ClientEndpointFocusTarget::Workspace(pin.workspace_id.clone()),
                ));
            }
        }
        if matches!(
            action,
            KeybindAction::PreviousWorkspace | KeybindAction::NextWorkspace
        ) {
            let workspaces = match self.groups_by_workspace() {
                true => self.space_targets(),
                false => self
                .endpoints
                .iter()
                .filter(|endpoint| endpoint.status == ClientEndpointStatus::Online)
                .flat_map(|endpoint| {
                    endpoint
                        .snapshot
                        .as_deref()
                        .map_or_else(Vec::new, |snapshot| {
                            render::workspace_entries(snapshot, &HashSet::new())
                                .into_iter()
                                .filter_map(|entry| {
                                    snapshot.workspaces.get(entry.index).map(|workspace| {
                                        (
                                            endpoint.endpoint_id.clone(),
                                            workspace.workspace_id.clone(),
                                        )
                                    })
                                })
                                .collect()
                        })
                })
                .collect::<Vec<_>>(),
            };
            if workspaces.is_empty() {
                return None;
            }
            let focused = self
                .snapshot
                .as_deref()
                .and_then(|snapshot| snapshot.focused_workspace_id.as_deref());
            let is_current = |(endpoint_id, workspace_id): &(ClientEndpointId, String)| {
                endpoint_id == &self.active_endpoint_id && Some(workspace_id.as_str()) == focused
            };
            let current = workspaces.iter().position(is_current);
            let next = match (current, action) {
                (Some(index), KeybindAction::PreviousWorkspace) => {
                    (index + workspaces.len() - 1) % workspaces.len()
                }
                (Some(index), KeybindAction::NextWorkspace) => (index + 1) % workspaces.len(),
                (None, KeybindAction::PreviousWorkspace) => workspaces.len() - 1,
                (None, KeybindAction::NextWorkspace) => 0,
                _ => unreachable!("endpoint workspace navigation"),
            };
            let (endpoint_id, workspace_id) = workspaces[next].clone();
            return Some((
                endpoint_id,
                ClientEndpointFocusTarget::Workspace(workspace_id),
            ));
        }
        if matches!(
            action,
            KeybindAction::PreviousAgent
                | KeybindAction::NextAgent
                | KeybindAction::PreviousAgentOnly
                | KeybindAction::NextAgentOnly
                | KeybindAction::FocusAgent(_)
        ) {
            if let KeybindAction::FocusAgent(index) = action {
                if let Some(agents) = self.listed_targets(false) {
                    let (endpoint_id, pane_id) = agents.get(index)?.clone();
                    return Some((endpoint_id, ClientEndpointFocusTarget::Pane(pane_id)));
                }
                let mut agents = super::aggregate_navigation::online_agent_targets(
                    &self.endpoints,
                    &self.active_endpoint_id,
                    self.config.agent_panel_sort,
                );
                if self.tree.pin.is_some() {
                    agents.retain(|target| {
                        self.pin_allows_target(
                            &target.endpoint_id,
                            &ClientEndpointFocusTarget::Pane(target.pane_id.clone()),
                        )
                    });
                }
                let target = agents.get(index)?;
                return Some((
                    target.endpoint_id.clone(),
                    ClientEndpointFocusTarget::Pane(target.pane_id.clone()),
                ));
            }
            let include_terminals = matches!(
                action,
                KeybindAction::PreviousAgent | KeybindAction::NextAgent
            );
            let targets = self.sidebar_cycle_targets(include_terminals);
            if targets.is_empty() {
                return None;
            }
            let here = self.looked_at_id();
            let current = targets.iter().position(|(endpoint_id, pane_id)| {
                endpoint_id == &self.active_endpoint_id && Some(pane_id) == here.as_ref()
            });
            let previous = matches!(
                action,
                KeybindAction::PreviousAgent | KeybindAction::PreviousAgentOnly
            );
            let next = match (current, previous) {
                (Some(index), true) => (index + targets.len() - 1) % targets.len(),
                (Some(index), false) => (index + 1) % targets.len(),
                (None, true) => targets.len() - 1,
                (None, false) => 0,
            };
            let (endpoint_id, pane_id) = &targets[next];
            return Some((
                endpoint_id.clone(),
                ClientEndpointFocusTarget::Pane(pane_id.clone()),
            ));
        }
        None
    }

    /// Selecting a machine that is waiting to reconnect asks for an attempt now.
    pub(super) fn select_unready_machine(
        &mut self,
        endpoint_id: &ClientEndpointId,
        outcome: &mut ClientShellInput,
    ) {
        if !self.retry_machine(endpoint_id) {
            let label = self.endpoint_label(endpoint_id).to_owned();
            self.receive_endpoint_unavailable(format!("{label} is not ready"));
        }
        outcome.repaint = true;
    }

    pub(super) fn activate_endpoint(
        &mut self,
        endpoint_id: ClientEndpointId,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self
            .tree
            .pin
            .as_ref()
            .is_some_and(|pin| pin.endpoint_id != endpoint_id)
        {
            outcome.repaint |= self.receive_endpoint_unavailable(
                "Choose All workspaces before switching machines".into(),
            );
            self.choice_refused();
            return false;
        }
        self.pending_workspace_highlight = None;
        self.pending_agent_reveal = None;
        let online = self.endpoint_is_online(&endpoint_id);
        if !online && !endpoint_id.is_local() {
            self.select_unready_machine(&endpoint_id, outcome);
            self.choice_refused();
            return false;
        }
        if (endpoint_id.is_local() && (self.multi_endpoint_active() || !online))
            || endpoint_id != self.active_endpoint_id
        {
            outcome.actions.push(ClientShellAction::ActivateEndpoint {
                expected: None,
                endpoint_id,
                target: None,
            });
        }
        true
    }

    pub(super) fn focus_or_activate(
        &mut self,
        endpoint_id: ClientEndpointId,
        target: ClientEndpointFocusTarget,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !self.pin_allows_target(&endpoint_id, &target) {
            outcome.repaint |= self.receive_endpoint_unavailable(
                "Choose All workspaces before switching workspaces".into(),
            );
            self.choice_refused();
            return false;
        }
        #[cfg(windows)]
        if !self.notification_target_is_current(&endpoint_id, &target) {
            return false;
        }
        self.pending_workspace_highlight = None;
        self.pending_agent_reveal = None;
        let online = self.endpoint_is_online(&endpoint_id);
        if !online && !endpoint_id.is_local() {
            self.select_unready_machine(&endpoint_id, outcome);
            self.choice_refused();
            return false;
        }
        // Local can still be displayed while a remote activation is pending.
        // Route explicit selections through the runtime so they can cancel that handoff.
        if endpoint_id == self.active_endpoint_id
            && !(endpoint_id.is_local() && (self.multi_endpoint_active() || !online))
        {
            let method = match target {
                ClientEndpointFocusTarget::Workspace(workspace_id) => {
                    crate::api::schema::Method::WorkspaceFocus(
                        crate::api::schema::WorkspaceTarget { workspace_id },
                    )
                }
                ClientEndpointFocusTarget::Tab(tab_id) => {
                    crate::api::schema::Method::TabFocus(crate::api::schema::TabTarget { tab_id })
                }
                ClientEndpointFocusTarget::Pane(pane_id) => {
                    crate::api::schema::Method::PaneFocus(crate::api::schema::PaneTarget {
                        pane_id,
                    })
                }
                #[cfg(windows)]
                ClientEndpointFocusTarget::Notification { pane_id, .. } => {
                    crate::api::schema::Method::PaneFocus(crate::api::schema::PaneTarget {
                        pane_id,
                    })
                }
            };
            self.push_endpoint_method(method, outcome);
        } else {
            outcome.actions.push(ClientShellAction::ActivateEndpoint {
                expected: None,
                endpoint_id,
                target: Some(target),
            });
        }
        true
    }
}
