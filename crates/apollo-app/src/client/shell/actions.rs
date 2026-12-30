use super::*;

impl ClientShellState {
    pub(super) fn record_binding(
        &mut self,
        binding: crate::input::KeybindMatch,
        outcome: &mut ClientShellInput,
    ) {
        match binding {
            crate::input::KeybindMatch::Action(crate::input::KeybindAction::Detach) => {
                outcome.detach = true;
            }
            crate::input::KeybindMatch::Action(crate::input::KeybindAction::ToggleSidebar) => {
                self.sidebar_collapsed = !self.sidebar_collapsed;
                self.sidebar_collapsed_manual = true;
                self.reveal_navigation_workspace = true;
                self.invalidate_pane_surface();
                outcome.repaint = true;
                outcome.resize = true;
                self.persist_chrome_preferences(outcome);
            }
            crate::input::KeybindMatch::Action(action) => {
                if self.tree.pin.is_some()
                    && matches!(
                        action,
                        crate::input::KeybindAction::PreviousWorkspace
                            | crate::input::KeybindAction::NextWorkspace
                            | crate::input::KeybindAction::SwitchWorkspace(_)
                    )
                {
                    return; // A missing projected target must not fall through to a server keybind.
                }
                if self.workspace_preview_action_blocked()
                    && matches!(
                        action,
                        crate::input::KeybindAction::RenameWorkspace
                            | crate::input::KeybindAction::CloseWorkspace
                    )
                {
                    self.receive_endpoint_unavailable(
                        "Select an available workspace and press Enter before renaming or closing it"
                            .into(),
                    );
                    outcome.repaint = true;
                    return;
                }
                if matches!(
                    action,
                    crate::input::KeybindAction::NewWorktree
                        | crate::input::KeybindAction::OpenWorktree
                        | crate::input::KeybindAction::RemoveWorktree
                ) {
                    self.begin_worktree_action(action, outcome);
                    return;
                }
                if action == crate::input::KeybindAction::OpenNavigator {
                    self.open_navigator_overlay();
                    outcome.repaint = true;
                    return;
                }
                if action == crate::input::KeybindAction::Help {
                    self.overlay = Some(ClientShellOverlay::Help(ClientHelpOverlay {
                        query: TextEditor::default(),
                        search_focused: false,
                        scroll: 0,
                    }));
                    outcome.repaint = true;
                    return;
                }
                if action == crate::input::KeybindAction::Settings {
                    self.open_settings_overlay();
                    outcome.repaint = true;
                    return;
                }
                if action == crate::input::KeybindAction::OpenNotificationTarget {
                    self.focus_visible_notification(outcome);
                    return;
                }
                if action == crate::input::KeybindAction::ReloadConfig {
                    self.push_endpoint_method_with_kind(
                        crate::api::schema::Method::ServerReloadConfig(
                            crate::api::schema::EmptyParams::default(),
                        ),
                        PendingEndpointKind::ReloadConfig,
                        outcome,
                    );
                    self.reload_client_config();
                    self.invalidate_pane_surface();
                    outcome.repaint = true;
                    outcome.resize = true;
                    return;
                }
                if action == crate::input::KeybindAction::NewWorkspace {
                    if self.config.apollo_ui || self.config.prompt_new_workspace_name {
                        self.open_new_workspace_overlay();
                    } else {
                        self.push_endpoint_method(
                            crate::api::schema::Method::WorkspaceCreate(
                                crate::api::schema::WorkspaceCreateParams {
                                    source_workspace_id: self.workspace_action_id(),
                                    cwd: None,
                                    focus: true,
                                    label: None,
                                    env: Default::default(),
                                },
                            ),
                            outcome,
                        );
                    }
                    outcome.repaint = true;
                    return;
                }
                if action == crate::input::KeybindAction::RenameWorkspace {
                    self.open_rename_workspace_overlay();
                    outcome.repaint = true;
                    return;
                }
                if matches!(
                    action,
                    crate::input::KeybindAction::ClosePane
                        | crate::input::KeybindAction::CloseTab
                        | crate::input::KeybindAction::CloseWorkspace
                ) && self.close_is_late()
                {
                    return;
                }
                if action == crate::input::KeybindAction::CloseWorkspace {
                    if let Some(workspace_id) = self.workspace_action_id() {
                        self.request_workspace_close(workspace_id, None, outcome);
                    }
                    outcome.repaint = true;
                    return;
                }
                if action == crate::input::KeybindAction::ClosePane {
                    if self.peeked().is_some() {
                        // The box is in front, and its agent goes on.
                        self.run_peek_command(peek::PeekCommand::Close, outcome);
                        return;
                    }
                    if let Some(pane_id) = self
                        .snapshot
                        .as_deref()
                        .and_then(|snapshot| snapshot.focused_pane_id.clone())
                    {
                        self.request_pane_close(pane_id, outcome);
                    }
                    return;
                }
                if action == crate::input::KeybindAction::CloseTab {
                    if let Some(tab_id) = self
                        .snapshot
                        .as_deref()
                        .and_then(|snapshot| snapshot.focused_tab_id.clone())
                    {
                        self.request_tab_close(tab_id, outcome);
                    }
                    return;
                }
                if action == crate::input::KeybindAction::NewTab && self.config.prompt_new_tab_name
                {
                    self.open_new_tab_overlay();
                    outcome.repaint = true;
                    return;
                }
                if action == crate::input::KeybindAction::RenameTab {
                    self.open_rename_tab_overlay();
                    outcome.repaint = true;
                    return;
                }
                if action == crate::input::KeybindAction::RenamePane {
                    self.open_rename_pane_overlay();
                    outcome.repaint = true;
                    return;
                }
                if action == crate::input::KeybindAction::WorkspacePicker {
                    self.pending_workspace_highlight = None;
                    self.mobile_switcher_scroll = 0;
                    self.reveal_mobile_workspace = false;
                    self.mode = ClientShellMode::Navigate;
                    self.navigate_workspace_id = self.focused_navigation_target();
                    if self.config.apollo_ui {
                        self.start_tree_selector();
                    }
                    self.reveal_navigation_workspace = true;
                    outcome.repaint = true;
                    return;
                }
                let on_panes = matches!(
                    action,
                    crate::input::KeybindAction::EnterResizeMode
                        | crate::input::KeybindAction::CopyMode
                );
                if on_panes && self.peeked().is_some() {
                    outcome.repaint |= self.push_endpoint_notice(
                        ClientEndpointNoticeKind::Unavailable,
                        "covered_pane",
                        "Not for the box over the tab",
                        "Close it first, or keep its agent as a tab.",
                    );
                    return;
                }
                if action == crate::input::KeybindAction::EnterResizeMode {
                    self.mode = ClientShellMode::Resize;
                    outcome.repaint = true;
                    return;
                }
                if action == crate::input::KeybindAction::CopyMode {
                    if self.enter_copy_mode(outcome) {
                        outcome.repaint = true;
                    }
                    return;
                }
                if self.handle_endpoint_navigation(action, outcome) {
                    return;
                }
                if let Some(method) = self.endpoint_method_for_action(action) {
                    self.push_endpoint_method(method, outcome);
                    return;
                }
                outcome.actions.push(ClientShellAction::Keybind(action));
            }
            crate::input::KeybindMatch::Command(command) => {
                let action: crate::protocol::ClientShellCommandAction = command.action.into();
                let Some(command_id) = self
                    .resolve_manifest_command(&command)
                    .map(|manifest| manifest.command_id.clone())
                else {
                    self.set_endpoint_error(
                        "custom command is not available on this endpoint; reload configuration",
                    );
                    outcome.repaint = true;
                    return;
                };
                let Some(snapshot) = self.snapshot.as_deref() else {
                    return;
                };
                let selection = (action == crate::protocol::ClientShellCommandAction::PluginAction)
                    .then(|| {
                        let selection = self.selection.as_ref()?;
                        if !selection.is_visible() {
                            return None;
                        }
                        if snapshot.focused_pane_id.as_deref() != Some(selection.pane_id.as_str()) {
                            return None;
                        }
                        let content_revision = self
                            .pane_surface
                            .as_ref()?
                            .panes
                            .iter()
                            .find(|pane| pane.pane_id == selection.pane_id)?
                            .content_revision;
                        let (anchor, cursor) = selection.ordered_cells();
                        Some(crate::api::schema::PaneSelectionReadParams {
                            pane_id: selection.pane_id.clone(),
                            anchor: crate::api::schema::PaneTextPoint {
                                row: anchor.0,
                                col: anchor.1,
                            },
                            cursor: crate::api::schema::PaneTextPoint {
                                row: cursor.0,
                                col: cursor.1,
                            },
                            content_revision: Some(content_revision),
                        })
                    })
                    .flatten();
                let params = crate::api::schema::CommandInvokeParams {
                    command_id,
                    workspace_id: snapshot.focused_workspace_id.clone(),
                    tab_id: snapshot.focused_tab_id.clone(),
                    pane_id: snapshot.focused_pane_id.clone(),
                    selection,
                };
                if action == crate::protocol::ClientShellCommandAction::Popup {
                    self.popup_pending = true;
                    self.popup_pending_deadline = None;
                    if !self.push_endpoint_method_with_kind(
                        crate::api::schema::Method::CommandInvoke(params),
                        PendingEndpointKind::PopupCommand,
                        outcome,
                    ) {
                        self.popup_pending = false;
                    } else if self.mode == ClientShellMode::Prefix {
                        // The popup takes the keyboard, so control mode ends.
                        self.mode = self.copy_or_terminal_mode();
                        outcome.repaint = true;
                    }
                } else {
                    self.push_endpoint_method(
                        crate::api::schema::Method::CommandInvoke(params),
                        outcome,
                    );
                }
            }
        }
    }

    pub(super) fn resolve_manifest_command(
        &self,
        command: &crate::config::CustomCommandKeybind,
    ) -> Option<&crate::protocol::ClientShellCommand> {
        let manifest = &self.snapshot.as_deref()?.commands;
        let action: crate::protocol::ClientShellCommandAction = command.action.into();
        let candidate = manifest
            .iter()
            .find(|c| c.command_id == command.command && c.action == action)
            .or_else(|| {
                let labels = command.bindings.labels();
                let mut candidates = manifest.iter().filter(|c| {
                    c.action == action
                        && !labels.is_empty()
                        && labels.iter().all(|l| c.binding_labels.contains(l))
                });
                let first = candidates.next()?;
                candidates.next().is_none().then_some(first)
            })?;
        // Both lookup paths eventually send only an opaque ID. Duplicate IDs cannot
        // identify which definition Apollo displayed. Stock keeps its original rule.
        (!self.config.apollo_ui
            || manifest
                .iter()
                .filter(|c| c.command_id == candidate.command_id)
                .take(2)
                .count()
                == 1)
            .then_some(candidate)
    }

    pub(super) fn request_selection_copy(&mut self, outcome: &mut ClientShellInput, live: bool) {
        let Some(selection) = self.selection.as_ref() else {
            return;
        };
        let pane_id = selection.pane_id.clone();
        let content_revision = self
            .pane_surface
            .as_ref()
            .and_then(|surface| surface.panes.iter().find(|pane| pane.pane_id == pane_id))
            .map(|pane| pane.content_revision)
            // Read an explicit selection atomically from the live terminal. Output
            // between the displayed frame and this request must not reject the copy.
            .filter(|_| !live);
        let (anchor, cursor) = selection.ordered_cells();
        self.push_endpoint_method_with_kind(
            crate::api::schema::Method::PaneSelectionRead(
                crate::api::schema::PaneSelectionReadParams {
                    pane_id,
                    anchor: crate::api::schema::PaneTextPoint {
                        row: anchor.0,
                        col: anchor.1,
                    },
                    cursor: crate::api::schema::PaneTextPoint {
                        row: cursor.0,
                        col: cursor.1,
                    },
                    content_revision,
                },
            ),
            PendingEndpointKind::SelectionCopy,
            outcome,
        );
    }

    pub(super) fn push_endpoint_method(
        &mut self,
        method: crate::api::schema::Method,
        outcome: &mut ClientShellInput,
    ) {
        self.push_endpoint_method_with_kind(method, PendingEndpointKind::Generic, outcome);
    }

    pub(super) fn push_endpoint_notice(
        &mut self,
        kind: ClientEndpointNoticeKind,
        code: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> bool {
        let key = ClientEndpointNoticeKey {
            boot_id: self
                .snapshot
                .as_deref()
                .map(|snapshot| snapshot.boot_id.clone())
                .unwrap_or_else(|| "disconnected".to_owned()),
            kind,
            code: code.into(),
        };
        let body = body.into();
        if kind == ClientEndpointNoticeKind::Rejected {
            if self
                .visible_endpoint_notice
                .as_ref()
                .is_some_and(|notice| notice.key == key && notice.body == body)
            {
                return false;
            }
        } else if kind != ClientEndpointNoticeKind::Failed
            && !self.endpoint_notice_seen.insert(key.clone())
        {
            return false;
        }
        let duration_seconds = if kind == ClientEndpointNoticeKind::Rejected {
            3
        } else {
            8
        };
        self.visible_endpoint_notice = Some(ClientVisibleEndpointNotice {
            key,
            title: title.into(),
            body,
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(duration_seconds),
        });
        true
    }

    pub(super) fn push_endpoint_method_with_kind(
        &mut self,
        method: crate::api::schema::Method,
        kind: PendingEndpointKind,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.note_own_close(&method);
        let changes_focus = match &method {
            crate::api::schema::Method::WorkspaceFocus(_)
            | crate::api::schema::Method::TabFocus(_)
            | crate::api::schema::Method::PaneFocusDirection(_) => true,
            // An agent without a pane is only looked at.
            crate::api::schema::Method::PaneFocus(target) => {
                let endpoints = &mut self.endpoints.iter();
                let endpoint = endpoints.find(|e| e.endpoint_id == self.active_endpoint_id);
                let facts = endpoint.and_then(|endpoint| endpoint.facts.as_deref());
                !facts.is_some_and(|facts| facts.children.contains_key(&target.pane_id))
            }
            crate::api::schema::Method::WorkspaceCreate(params) => params.focus,
            crate::api::schema::Method::TabCreate(params) => params.focus,
            crate::api::schema::Method::PaneSplit(params) => params.focus,
            crate::api::schema::Method::AgentReattach(params) => params.focus,
            crate::api::schema::Method::PaneMove(params) => params.focus,
            _ => false,
        };
        if let Some(pin) = self.tree.pin.as_ref() {
            use crate::api::schema::Method;
            let allowed = match &method {
                Method::WorkspaceFocus(t) => pin.matches(&self.active_endpoint_id, &t.workspace_id),
                Method::TabFocus(t) => self.pin_allows_target(
                    &self.active_endpoint_id,
                    &ClientEndpointFocusTarget::Tab(t.tab_id.clone()),
                ),
                Method::PaneFocus(t) => self.pin_allows_target(
                    &self.active_endpoint_id,
                    &ClientEndpointFocusTarget::Pane(t.pane_id.clone()),
                ),
                Method::WorkspaceCreate(t) => !t.focus,
                Method::WorktreeOpen(t) => !t.focus,
                Method::WorktreeCreate(t) => !t.focus,
                Method::PaneMove(params) => {
                    use crate::api::schema::PaneMoveDestination::{NewTab, NewWorkspace, Tab};
                    !params.focus
                        || match &params.destination {
                            Tab { tab_id, .. } => self.pin_allows_target(
                                &self.active_endpoint_id,
                                &ClientEndpointFocusTarget::Tab(tab_id.clone()),
                            ),
                            NewTab { workspace_id, .. } => workspace_id
                                .as_deref()
                                .is_none_or(|id| pin.matches(&self.active_endpoint_id, id)),
                            NewWorkspace { .. } => false,
                        }
                }
                Method::AgentReattach(params) => {
                    !params.focus
                        || params
                            .workspace_id
                            .as_deref()
                            .is_some_and(|ws_id| pin.matches(&self.active_endpoint_id, ws_id))
                        || params.tab_id.as_deref().is_some_and(|tab_id| {
                            self.pin_allows_target(
                                &self.active_endpoint_id,
                                &ClientEndpointFocusTarget::Tab(tab_id.to_owned()),
                            )
                        })
                }
                _ => true,
            };
            if !allowed {
                outcome.repaint |= self.receive_endpoint_unavailable(
                    "Choose All workspaces before switching workspaces".into(),
                );
                return false;
            }
        }
        if changes_focus {
            outcome.repaint |= self.pending_workspace_highlight.take().is_some();
        }
        if !self.endpoint_is_online(&self.active_endpoint_id) {
            let label = self.active_endpoint_label().to_owned();
            outcome.repaint |= self.receive_endpoint_unavailable(format!("{label} is not ready"));
            return false;
        }
        let method_name = crate::api::api_method_name(&method).to_owned();
        if !self.supports_endpoint_method(&method) {
            outcome.repaint |= self.push_endpoint_notice(
                ClientEndpointNoticeKind::Unsupported,
                method_name.clone(),
                "Action unavailable",
                format!(
                    "This server does not support {method_name} yet. Update and restart it to enable this action."
                ),
            );
            return false;
        }
        let Some(snapshot) = self.snapshot.as_deref() else {
            return false;
        };
        let (confirmation_workspace_id, confirmation_detach_tab) = match &method {
            crate::api::schema::Method::TabClose(target) => (
                snapshot
                    .tabs
                    .iter()
                    .find(|tab| tab.tab_id == target.tab_id)
                    .map(|tab| tab.workspace_id.clone()),
                None,
            ),
            crate::api::schema::Method::TabDetachClose(params) if !params.close_group => (
                snapshot
                    .tabs
                    .iter()
                    .find(|tab| tab.tab_id == params.tab_id)
                    .map(|tab| tab.workspace_id.clone()),
                Some(params.clone()),
            ),
            crate::api::schema::Method::PaneClose(target) => (
                snapshot
                    .panes
                    .iter()
                    .find(|pane| pane.pane_id == target.pane_id)
                    .map(|pane| pane.workspace_id.clone()),
                None,
            ),
            _ => (None, None),
        };
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);
        let request_id = format!("client-shell:{request_id}");
        let boot_id = snapshot.boot_id.clone();
        if changes_focus {
            self.note_focus_request(&method, &request_id);
        }
        self.pending_requests.insert(
            request_id.clone(),
            PendingEndpointRequest {
                origin: None,
                boot_id: boot_id.clone(),
                method_name,
                confirmation_workspace_id,
                confirmation_detach_tab,
                kind,
            },
        );
        outcome.actions.push(ClientShellAction::Endpoint {
            expected_generation: None,
            endpoint_id: self.active_endpoint_id.clone(),
            boot_id,
            request: Box::new(crate::api::schema::Request {
                id: request_id,
                method,
            }),
        });
        true
    }

    /// Names the machine when it is not the one in front.
    pub(super) fn title_from(&self, endpoint_id: &ClientEndpointId, title: &str) -> String {
        if self.endpoint_is_active(endpoint_id) {
            title.to_owned()
        } else {
            format!("{}: {title}", self.endpoint_label(endpoint_id))
        }
    }

    /// Shows an error whatever the notifications are set to. When the message has a first line of
    /// its own, that says what failed.
    pub(crate) fn receive_endpoint_error(
        &mut self,
        endpoint_id: &ClientEndpointId,
        message: String,
    ) -> bool {
        if let Some((title, body)) = message.split_once('\n') {
            let title = self.title_from(endpoint_id, title);
            return self.push_endpoint_notice(ClientEndpointNoticeKind::Failed, "failed", title, body);
        }
        let title = self.title_from(endpoint_id, "Paste rejected");
        self.push_endpoint_notice(
            ClientEndpointNoticeKind::Rejected,
            "paste_rejected",
            title,
            message,
        )
    }

    pub(crate) fn reject_stale_navigator_activation(&mut self) -> bool {
        self.push_endpoint_notice(
            ClientEndpointNoticeKind::Rejected,
            "stale_navigator_target",
            "Target changed",
            "Reopen the navigator and select the target again.",
        )
    }

    pub(crate) fn receive_endpoint_unavailable(&mut self, message: String) -> bool {
        self.push_endpoint_notice(
            ClientEndpointNoticeKind::Unavailable,
            message.clone(),
            "Endpoint unavailable",
            message,
        )
    }

    pub(crate) fn focus_endpoint_target(
        &mut self,
        target: ClientEndpointFocusTarget,
        expected: Option<&NavigatorStamp>,
    ) -> Vec<ClientShellAction> {
        #[cfg(windows)]
        if !self.notification_target_is_current(&self.active_endpoint_id, &target) {
            return Vec::new();
        }
        let qualified = expected
            .and_then(|s| s.palette_command)
            .map(|id| (id, target.clone()));
        let method = match target {
            ClientEndpointFocusTarget::Workspace(workspace_id) => {
                crate::api::schema::Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget {
                    workspace_id,
                })
            }
            ClientEndpointFocusTarget::Tab(tab_id) => {
                crate::api::schema::Method::TabFocus(crate::api::schema::TabTarget { tab_id })
            }
            ClientEndpointFocusTarget::Pane(pane_id) => {
                crate::api::schema::Method::PaneFocus(crate::api::schema::PaneTarget { pane_id })
            }
            #[cfg(windows)]
            ClientEndpointFocusTarget::Notification { pane_id, .. } => {
                crate::api::schema::Method::PaneFocus(crate::api::schema::PaneTarget { pane_id })
            }
        };
        let mut outcome = ClientShellInput::default();
        if self.push_endpoint_method_with_kind(method, PendingEndpointKind::Generic, &mut outcome) {
            if let Some(id) = expected.and_then(|s| s.tree_target.as_deref()) {
                self.pin_tree_request(id.clone(), &mut outcome, 0);
            }
            if let Some((id, t)) = qualified {
                self.qualify_activation_request(id, t, &mut outcome);
            }
        }
        outcome.actions
    }

    pub(crate) fn cancel_endpoint_request(&mut self, request_id: &str) -> bool {
        let Some(pending) = self.pending_requests.get(request_id) else {
            return false;
        };
        let boot_id = pending.boot_id.clone();
        let (repaint, actions) = self.handle_endpoint_result(
            &boot_id,
            request_id,
            Err(ClientShellEndpointError {
                code: Some("endpoint_cancelled".into()),
                message: "This server action was interrupted. Check its state before retrying."
                    .into(),
            }),
        );
        debug_assert!(
            actions.is_empty(),
            "cancellation must not start another action"
        );
        repaint
    }

    pub(crate) fn handle_endpoint_result(
        &mut self,
        boot_id: &str,
        request_id: &str,
        result: Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        let Some(pending) = self.pending_requests.remove(request_id) else {
            return (false, Vec::new());
        };
        self.note_opening_answer(request_id, result.as_ref().map_err(|_| ()));
        let owns_dialog = self
            .command_dialog_request
            .take_if(|id| id == request_id)
            .is_some()
            && self.overlay.is_none()
            && self.popup_terminal_id.is_none()
            && !self.popup_pending;
        if pending.boot_id != boot_id
            || self
                .snapshot
                .as_deref()
                .is_none_or(|snapshot| snapshot.boot_id != boot_id)
        {
            let repaint = pending.origin.is_some()
                && self.receive_endpoint_unavailable(
                    "Ignoring a response from a previous endpoint".into(),
                );
            return (repaint, Vec::new());
        }
        if let Some(ActionOrigin::Palette(row)) = pending.origin.as_ref() {
            if result.is_ok()
                && !matches!(
                    pending.kind,
                    PendingEndpointKind::CopyLink(_)
                        | PendingEndpointKind::PrepareWorktreeCreate { .. }
                        | PendingEndpointKind::PrepareWorktreeOpen { .. }
                        | PendingEndpointKind::PrepareWorktreeRemove { .. }
                )
            {
                self.record_palette_success(row);
            }
        }
        if matches!(pending.kind, PendingEndpointKind::AgentRename) {
            let repaint = self.finish_agent_rename(request_id, result.map(|_| ()));
            return (repaint, Vec::new());
        }
        if let PendingEndpointKind::PaneLinkResolve { target }
        | PendingEndpointKind::PanePathAt { target, click: None } = pending.kind
        {
            return self.complete_link_hover(target, result);
        }
        if result.is_ok() {
            let timeout_key = ClientEndpointNoticeKey {
                boot_id: boot_id.to_owned(),
                kind: ClientEndpointNoticeKind::Timeout,
                code: pending.method_name.clone(),
            };
            self.endpoint_notice_seen.remove(&timeout_key);
        }
        if let Err(error) = &result {
            if self
                .pending_workspace_highlight
                .as_ref()
                .is_some_and(|pending| pending.request_id == request_id)
            {
                self.pending_workspace_highlight = None;
            }
            let code = error.code.as_deref().unwrap_or("invalid_response");
            if (pending.origin.is_some()
                && (code != "confirmation_required" || pending.confirmation_workspace_id.is_none()))
                || !matches!(
                    code,
                    "confirmation_required" | "stale_content" | "stale_target"
                )
            {
                let (kind, notice_code, title, body) = match code {
                    "endpoint_timeout" => (
                        ClientEndpointNoticeKind::Timeout,
                        pending.method_name.clone(),
                        "Server timed out",
                        format!("This server did not respond to {}.", pending.method_name),
                    ),
                    "endpoint_cancelled" => (
                        ClientEndpointNoticeKind::Unavailable,
                        "cancelled".to_owned(),
                        "Action interrupted",
                        error.message.clone(),
                    ),
                    "server_unavailable" => (
                        ClientEndpointNoticeKind::Unavailable,
                        "server".to_owned(),
                        "Server unavailable",
                        error.message.clone(),
                    ),
                    _ => (
                        ClientEndpointNoticeKind::Rejected,
                        format!("{}:{code}", pending.method_name),
                        "Action rejected",
                        error.message.clone(),
                    ),
                };
                self.push_endpoint_notice(kind, notice_code, title, body);
            }
        }
        match pending.kind {
            PendingEndpointKind::Generic => {}
            PendingEndpointKind::PlaceForAgent { kind } => {
                return (false, self.launch_in(kind, result.ok()));
            }
            PendingEndpointKind::AgentMessage { to, text } => {
                if result.is_err() {
                    self.give_message_back(to, text);
                    return (true, Vec::new());
                }
            }
            PendingEndpointKind::PinWorkspace => {
                if result.is_err()
                    && self
                        .tree
                        .pending_pin
                        .as_ref()
                        .is_some_and(|p| p.request_id == request_id)
                {
                    self.tree.pending_pin = None;
                }
            }
            PendingEndpointKind::PanePathAt {
                target,
                click: Some(click),
            } => return self.complete_path_click(&target, click, result),
            PendingEndpointKind::PaneLinkResolve { .. }
            | PendingEndpointKind::PanePathAt { click: None, .. }
            | PendingEndpointKind::AgentRename => {
                unreachable!("handled above")
            }
            PendingEndpointKind::ProductAnnouncementDismiss { version, id } => {
                return match result {
                    Ok(_) => (false, Vec::new()),
                    Err(_) => {
                        let key = (version.clone(), id.clone());
                        if self.dismissed_product_announcement.as_ref() == Some(&key) {
                            self.dismissed_product_announcement = None;
                        }
                        if self.overlay.is_none() {
                            if let Some(announcement) = self
                                .snapshot
                                .as_deref()
                                .and_then(|snapshot| snapshot.product_announcement.as_ref())
                                .filter(|announcement| {
                                    announcement.version == version && announcement.id == id
                                })
                            {
                                self.overlay = Some(ClientShellOverlay::ProductAnnouncement(
                                    product_announcement_state(announcement),
                                ));
                            }
                        }
                        (true, Vec::new())
                    }
                };
            }
            PendingEndpointKind::ReleaseNotesDismiss => {
                return match result {
                    Ok(_) => (false, Vec::new()),
                    Err(_) => {
                        if self.overlay.is_none() {
                            if let Some(notes) = self
                                .snapshot
                                .as_deref()
                                .and_then(|snapshot| snapshot.release_notes.as_ref())
                            {
                                self.overlay = Some(ClientShellOverlay::ReleaseNotes(
                                    release_notes_state(notes),
                                ));
                            }
                        }
                        (true, Vec::new())
                    }
                };
            }
            PendingEndpointKind::PopupCommand => {
                return match result {
                    Ok(_) => {
                        self.popup_pending_deadline =
                            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
                        (false, Vec::new())
                    }
                    Err(_) => {
                        self.popup_pending = false;
                        self.popup_pending_deadline = None;
                        (true, Vec::new())
                    }
                };
            }
            PendingEndpointKind::PaneScroll { pane_id, serial } => {
                let mut outcome = ClientShellInput::default();
                let repaint = self.complete_pane_scroll(pane_id, serial, result, &mut outcome);
                return (repaint, outcome.actions);
            }
            PendingEndpointKind::CopyLink(target) => {
                if let Some(ActionOrigin::Palette(row)) = pending.origin.as_ref() {
                    let completed = self.complete_displayed_copy_link(target, result, true);
                    if !completed.0 && self.copy_mode.as_ref().is_some_and(|c| c.link_open_latched)
                    {
                        self.record_palette_success(row);
                    } else {
                        self.receive_endpoint_unavailable(
                            "No current web link at the copy cursor".into(),
                        );
                        return (true, Vec::new());
                    }
                    return completed;
                }
                return self.complete_copy_link(target, result);
            }
            PendingEndpointKind::SelectionCopy => {
                return match result {
                    Ok(crate::api::schema::ResponseResult::PaneSelection { text, .. })
                        if !text.is_empty() =>
                    {
                        (
                            false,
                            vec![ClientShellAction::ClipboardWrite(text.into_bytes())],
                        )
                    }
                    Ok(crate::api::schema::ResponseResult::PaneSelection { .. }) => {
                        (false, Vec::new())
                    }
                    Ok(_) => {
                        self.set_endpoint_error("endpoint returned an unexpected selection result");
                        (true, Vec::new())
                    }
                    Err(_) => (true, Vec::new()),
                };
            }
            PendingEndpointKind::WordSelection {
                pane_id,
                absolute_row,
                generation,
            } => {
                return self.complete_word_selection_row(pane_id, absolute_row, generation, result);
            }
            PendingEndpointKind::PaneLinkActivate {
                pane_id,
                inner_rect,
                fallback_events,
            } => {
                let completed_before_release = !fallback_events.iter().any(|event| {
                    event.kind
                        == crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left)
                });
                let replay = (self.config.mouse_capture
                    && self.mode == ClientShellMode::Terminal
                    && self.overlay.is_none()
                    && self
                        .hits
                        .panes
                        .iter()
                        .any(|hit| hit.pane_id == pane_id && hit.inner_rect == inner_rect))
                .then_some(fallback_events);
                if replay.is_none() {
                    self.url_click_consumes_until_up = completed_before_release;
                }
                let replay_action = |events: Option<Vec<crossterm::event::MouseEvent>>| {
                    events
                        .map(ClientShellAction::ReplayMouse)
                        .into_iter()
                        .collect()
                };
                return match result {
                    Ok(crate::api::schema::ResponseResult::PaneLinkActivated {
                        handled: true,
                        ..
                    }) => {
                        self.url_click_consumes_until_up = completed_before_release;
                        (false, Vec::new())
                    }
                    Ok(crate::api::schema::ResponseResult::PaneLinkActivated {
                        url: Some(url),
                        handled: false,
                    }) if crate::app::actions::safe_web_url(&url).is_some() && replay.is_some() => {
                        self.url_click_consumes_until_up = completed_before_release;
                        (false, vec![ClientShellAction::OpenSafeWebUrl(url)])
                    }
                    Ok(crate::api::schema::ResponseResult::PaneLinkActivated { url, .. }) => {
                        if let (None, Some(click)) = (url, &replay) {
                            let mut outcome = ClientShellInput::default();
                            if self.click_path(&pane_id, click, &mut outcome) {
                                return (outcome.repaint, outcome.actions);
                            }
                        }
                        (false, replay_action(replay))
                    }
                    Ok(_) => {
                        self.set_endpoint_error("endpoint returned an unexpected link result");
                        (true, replay_action(replay))
                    }
                    Err(error) if error.code.as_deref() == Some("plugin_link_failed") => {
                        self.url_click_consumes_until_up = completed_before_release;
                        (true, Vec::new())
                    }
                    Err(error)
                        if matches!(
                            error.code.as_deref(),
                            Some("stale_content" | "stale_target" | "endpoint_cancelled")
                        ) =>
                    {
                        self.url_click_consumes_until_up = completed_before_release;
                        (false, Vec::new())
                    }
                    Err(_) => (true, replay_action(replay)),
                };
            }
            PendingEndpointKind::CopyMotion {
                pane_id,
                origin,
                session_generation,
            } => {
                let mut outcome = ClientShellInput::default();
                let (repaint, continue_queue) = match result {
                    Ok(crate::api::schema::ResponseResult::PaneCopyMotion {
                        pane_id: returned_pane_id,
                        cursor,
                        content_revision,
                    }) if returned_pane_id == pane_id => (
                        self.apply_copy_motion_target(
                            &pane_id,
                            origin,
                            cursor,
                            content_revision,
                            &mut outcome,
                        ),
                        true,
                    ),
                    Ok(crate::api::schema::ResponseResult::PaneCopyMotion { .. }) => (false, false),
                    Ok(_) => {
                        self.set_endpoint_error(
                            "endpoint returned an unexpected copy-motion result",
                        );
                        (true, false)
                    }
                    Err(_) => (true, false),
                };
                self.complete_copy_operation(session_generation, continue_queue, &mut outcome);
                return (repaint || outcome.repaint, outcome.actions);
            }
            PendingEndpointKind::CopySearch {
                pane_id,
                origin,
                query,
                direction,
                repeat,
                generation,
                session_generation,
            } => {
                let mut outcome = ClientShellInput::default();
                let (repaint, continue_queue) = match result {
                    Ok(crate::api::schema::ResponseResult::PaneCopySearch {
                        pane_id: returned_pane_id,
                        content_revision,
                        matches,
                        total,
                        current,
                        current_global,
                    }) if returned_pane_id == pane_id => {
                        let repaint = self.apply_copy_search_result(
                            &pane_id,
                            origin,
                            query,
                            direction,
                            repeat,
                            generation,
                            ClientCopySearchResult {
                                content_revision,
                                matches,
                                total,
                                current: current.and_then(|index| usize::try_from(index).ok()),
                                current_global,
                            },
                            &mut outcome,
                        );
                        if !repaint {
                            self.cancel_deferred_copy_after_search(generation);
                        }
                        (repaint, repaint)
                    }
                    Ok(crate::api::schema::ResponseResult::PaneCopySearch { .. }) => {
                        self.cancel_deferred_copy_after_search(generation);
                        (false, false)
                    }
                    Ok(_) => {
                        self.cancel_deferred_copy_after_search(generation);
                        self.set_endpoint_error(
                            "endpoint returned an unexpected copy-search result",
                        );
                        (true, false)
                    }
                    Err(_) => {
                        self.cancel_deferred_copy_after_search(generation);
                        (true, false)
                    }
                };
                self.complete_copy_operation(session_generation, continue_queue, &mut outcome);
                return (repaint || outcome.repaint, outcome.actions);
            }
            PendingEndpointKind::ReloadConfig => {
                let repaint = match result {
                    Ok(crate::api::schema::ResponseResult::ConfigReload { .. }) => false,
                    Ok(_) => {
                        self.set_endpoint_error(
                            "endpoint returned an unexpected config reload result",
                        );
                        true
                    }
                    Err(_) => true,
                };
                return (repaint, Vec::new());
            }
            kind @ (PendingEndpointKind::IntegrationList
            | PendingEndpointKind::IntegrationInstall) => {
                return self.handle_settings_endpoint_result(kind, result);
            }
            kind => {
                let mut outcome = ClientShellInput::default();
                let preparing = matches!(
                    kind,
                    PendingEndpointKind::PrepareWorktreeCreate { .. }
                        | PendingEndpointKind::PrepareWorktreeOpen { .. }
                        | PendingEndpointKind::PrepareWorktreeRemove { .. }
                );
                let prepared = preparing && result.is_ok();
                if let Some(row) = pending.origin.as_ref() {
                    if preparing && (!owns_dialog || !row.current(self)) {
                        if result.is_ok() {
                            self.receive_endpoint_unavailable(
                                "Worktree preparation is no longer current; open it again".into(),
                            );
                        }
                        return (true, Vec::new());
                    }
                    if !preparing
                        && self
                            .overlay
                            .as_mut()
                            .and_then(ClientShellOverlay::worktree_origin_mut)
                            .and_then(|origin| origin.as_ref())
                            .is_none_or(|p| p.submission_id() != Some(request_id))
                    {
                        // The operation may have succeeded. Its old dialog no longer owns
                        // dismissal, inline error state, force confirmation, or follow-up focus.
                        return (true, Vec::new());
                    }
                }
                if !preparing {
                    if let Some(origin @ ActionOrigin::Tree(_)) = pending.origin.as_ref() {
                        let current = match (&kind, &result) {
                            (
                                PendingEndpointKind::WorktreeRemove { .. },
                                Ok(crate::api::schema::ResponseResult::WorktreeRemoved {
                                    workspace_id,
                                    ..
                                }),
                            ) => origin.removal_result_current(self, workspace_id),
                            _ => origin.current(self),
                        };
                        if !current {
                            self.overlay = None;
                            self.receive_endpoint_unavailable(
                                "Worktree target changed; ignoring stale result".into(),
                            );
                            return (true, Vec::new());
                        }
                    }
                }
                let repaint = self.handle_worktree_endpoint_result(kind, result, &mut outcome);
                if !preparing && !outcome.actions.is_empty() {
                    if let Some(origin @ ActionOrigin::Tree(_)) = pending.origin.as_ref() {
                        self.qualify_presented_request(origin.clone(), &mut outcome, 0);
                    }
                }
                if prepared {
                    if let (Some(row), Some(origin)) = (
                        pending.origin,
                        self.overlay
                            .as_mut()
                            .and_then(ClientShellOverlay::worktree_origin_mut),
                    ) {
                        *origin = Some(row);
                    }
                }
                return (repaint || outcome.repaint, outcome.actions);
            }
        }
        let repaint = match result {
            Ok(_) => false,
            Err(error)
                if self.config.confirm_close
                    && error.code.as_deref() == Some("confirmation_required")
                    && pending.confirmation_workspace_id.is_some() =>
            {
                if pending
                    .origin
                    .as_ref()
                    .is_some_and(|r| !owns_dialog || !r.current(self))
                {
                    self.receive_endpoint_unavailable(
                        "Close confirmation is no longer current; request it again".into(),
                    );
                    return (true, Vec::new());
                }
                if let Some(workspace_id) = pending.confirmation_workspace_id {
                    if let Some(detach_params) = pending.confirmation_detach_tab {
                        self.open_confirm_detach_close_overlay(workspace_id, detach_params);
                    } else {
                        self.open_confirm_close_overlay(workspace_id);
                    }
                    if let Some(ClientShellOverlay::ConfirmClose(prompt)) = self.overlay.as_mut() {
                        prompt.origin = pending.origin;
                    }
                }
                true
            }
            Err(_) => true,
        };
        (repaint, Vec::new())
    }

    pub(super) fn endpoint_method_for_action(
        &mut self,
        action: crate::input::KeybindAction,
    ) -> Option<crate::api::schema::Method> {
        let method = self.project_binding_method(action)?;
        if let crate::api::schema::Method::WorkspaceFocus(t) = &method {
            self.reveal_workspace(&t.workspace_id);
        }
        if matches!(
            action,
            crate::input::KeybindAction::NextAgent
                | crate::input::KeybindAction::PreviousAgent
                | crate::input::KeybindAction::NextAgentOnly
                | crate::input::KeybindAction::PreviousAgentOnly
        ) {
            if let crate::api::schema::Method::PaneFocus(t) = &method {
                if self.config.apollo_ui {
                    let active = self.active_endpoint_id.clone();
                    self.reveal_endpoint_agent(&active, &t.pane_id, self.hits.agent_body.height);
                } else if !self.hits.agents.iter().any(|(_, id)| id == &t.pane_id) {
                    if let Some(pos) = self.snapshot.as_ref().and_then(|s| {
                        self.scoped_agent_pane_ids(s)
                            .iter()
                            .position(|id| id == &t.pane_id)
                    }) {
                        self.agent_scroll = pos.min(self.hits.agent_max_scroll);
                    }
                }
            }
        }
        Some(method)
    }

    pub(super) fn project_binding_method(
        &self,
        action: crate::input::KeybindAction,
    ) -> Option<crate::api::schema::Method> {
        use crate::api::schema::{
            Method, PaneDirection, PaneFocusDirectionParams, PaneResizeParams, PaneSplitParams,
            PaneSwapParams, PaneTarget, PaneZoomMode, PaneZoomParams, SplitDirection,
            TabCreateParams, TabMoveParams, TabTarget, WorkspaceTarget,
        };
        use crate::input::KeybindAction;

        let snapshot = self.snapshot.as_deref()?;
        let focused_workspace = snapshot.focused_workspace_id.clone()?;
        let focused_tab = snapshot.focused_tab_id.clone();
        let focused_pane = snapshot.focused_pane_id.clone();
        let direction = |action| match action {
            KeybindAction::FocusPaneLeft
            | KeybindAction::SwapPaneLeft
            | KeybindAction::ResizePaneLeft => Some(PaneDirection::Left),
            KeybindAction::FocusPaneDown
            | KeybindAction::SwapPaneDown
            | KeybindAction::ResizePaneDown => Some(PaneDirection::Down),
            KeybindAction::FocusPaneUp
            | KeybindAction::SwapPaneUp
            | KeybindAction::ResizePaneUp => Some(PaneDirection::Up),
            KeybindAction::FocusPaneRight
            | KeybindAction::SwapPaneRight
            | KeybindAction::ResizePaneRight => Some(PaneDirection::Right),
            _ => None,
        };

        match action {
            KeybindAction::FocusAgent(index) => {
                let agents = self.scoped_agent_pane_ids(snapshot);
                Some(Method::PaneFocus(PaneTarget {
                    pane_id: agents.get(index)?.clone(),
                }))
            }
            KeybindAction::PreviousAgent
            | KeybindAction::NextAgent
            | KeybindAction::PreviousAgentOnly
            | KeybindAction::NextAgentOnly => {
                let here = self.looked_at_id();
                let include_terminals = matches!(
                    action,
                    KeybindAction::PreviousAgent | KeybindAction::NextAgent
                );
                let targets = self.single_endpoint_cycle_pane_ids(snapshot, include_terminals);
                if targets.is_empty() {
                    return None;
                }
                let current = targets.iter().position(|pane_id| Some(pane_id) == here.as_ref());
                let previous = matches!(
                    action,
                    KeybindAction::PreviousAgent | KeybindAction::PreviousAgentOnly
                );
                let next = match (current, previous) {
                    (Some(current), true) => (current + targets.len() - 1) % targets.len(),
                    (Some(current), false) => (current + 1) % targets.len(),
                    (None, true) => targets.len() - 1,
                    (None, false) => 0,
                };
                let pane_id = targets[next].clone();
                Some(Method::PaneFocus(PaneTarget { pane_id }))
            }
            KeybindAction::SwitchWorkspace(index) => {
                let entries = self.navigation_workspace_entries(snapshot);
                let workspace_id = snapshot
                    .workspaces
                    .get(entries.get(index)?.index)?
                    .workspace_id
                    .clone();
                Some(Method::WorkspaceFocus(WorkspaceTarget { workspace_id }))
            }
            KeybindAction::PreviousWorkspace | KeybindAction::NextWorkspace => {
                let entries = self.navigation_workspace_entries(snapshot);
                if entries.is_empty() {
                    return None;
                }
                let current = entries
                    .iter()
                    .position(|entry| {
                        snapshot.workspaces[entry.index].workspace_id == focused_workspace
                    })
                    .unwrap_or(0);
                let delta = if action == KeybindAction::PreviousWorkspace {
                    -1
                } else {
                    1
                };
                let next = (current as isize + delta).rem_euclid(entries.len() as isize) as usize;
                let workspace_id = snapshot.workspaces[entries[next].index]
                    .workspace_id
                    .clone();
                Some(Method::WorkspaceFocus(WorkspaceTarget { workspace_id }))
            }
            KeybindAction::SwitchTab(index) => {
                let tabs = snapshot
                    .tabs
                    .iter()
                    .filter(|tab| tab.workspace_id == focused_workspace)
                    .collect::<Vec<_>>();
                Some(Method::TabFocus(TabTarget {
                    tab_id: tabs.get(index)?.tab_id.clone(),
                }))
            }
            KeybindAction::PreviousTab | KeybindAction::NextTab => {
                let tabs = snapshot
                    .tabs
                    .iter()
                    .filter(|tab| tab.workspace_id == focused_workspace)
                    .collect::<Vec<_>>();
                let focused_tab = focused_tab?;
                let current = tabs.iter().position(|tab| tab.tab_id == focused_tab)?;
                let delta = if action == KeybindAction::PreviousTab {
                    -1
                } else {
                    1
                };
                let next = (current as isize + delta).rem_euclid(tabs.len() as isize) as usize;
                Some(Method::TabFocus(TabTarget {
                    tab_id: tabs[next].tab_id.clone(),
                }))
            }
            KeybindAction::MoveTabPrevious | KeybindAction::MoveTabNext => {
                let tabs = snapshot
                    .tabs
                    .iter()
                    .filter(|tab| tab.workspace_id == focused_workspace)
                    .collect::<Vec<_>>();
                if tabs.len() <= 1 {
                    return None;
                }
                let focused_tab = focused_tab?;
                let source = tabs.iter().position(|tab| tab.tab_id == focused_tab)?;
                let insert_index = if action == KeybindAction::MoveTabNext {
                    if source + 1 >= tabs.len() {
                        0
                    } else {
                        source + 2
                    }
                } else if source == 0 {
                    tabs.len()
                } else {
                    source - 1
                };
                Some(Method::TabMove(TabMoveParams {
                    tab_id: focused_tab,
                    insert_index,
                }))
            }
            KeybindAction::NewTab if !self.config.prompt_new_tab_name => {
                Some(Method::TabCreate(TabCreateParams {
                    workspace_id: if self.tree_selecting() {
                        self.workspace_action_id()
                    } else {
                        Some(focused_workspace)
                    },
                    cwd: None,
                    focus: true,
                    label: None,
                    env: Default::default(),
                }))
            }
            KeybindAction::FocusPaneLeft
            | KeybindAction::FocusPaneDown
            | KeybindAction::FocusPaneUp
            | KeybindAction::FocusPaneRight => {
                Some(Method::PaneFocusDirection(PaneFocusDirectionParams {
                    pane_id: focused_pane,
                    direction: direction(action)?,
                }))
            }
            KeybindAction::SwapPaneLeft
            | KeybindAction::SwapPaneDown
            | KeybindAction::SwapPaneUp
            | KeybindAction::SwapPaneRight => Some(Method::PaneSwap(PaneSwapParams {
                pane_id: focused_pane,
                direction: Some(direction(action)?),
                source_pane_id: None,
                target_pane_id: None,
            })),
            KeybindAction::SplitVertical | KeybindAction::SplitHorizontal => {
                Some(Method::PaneSplit(PaneSplitParams {
                    workspace_id: Some(focused_workspace),
                    target_pane_id: focused_pane,
                    direction: if action == KeybindAction::SplitVertical {
                        SplitDirection::Right
                    } else {
                        SplitDirection::Down
                    },
                    ratio: None,
                    cwd: None,
                    focus: true,
                    right_click: Default::default(),
                    env: Default::default(),
                }))
            }
            KeybindAction::CyclePaneNext | KeybindAction::CyclePanePrevious => {
                let focused_tab = focused_tab?;
                let panes = snapshot
                    .panes
                    .iter()
                    .filter(|pane| pane.tab_id == focused_tab)
                    .collect::<Vec<_>>();
                if panes.is_empty() {
                    return None;
                }
                let focused_pane = focused_pane?;
                let current = panes
                    .iter()
                    .position(|pane| pane.pane_id == focused_pane)
                    .unwrap_or(0);
                let next = if action == KeybindAction::CyclePanePrevious {
                    (current + panes.len() - 1) % panes.len()
                } else {
                    (current + 1) % panes.len()
                };
                Some(Method::PaneFocus(PaneTarget {
                    pane_id: panes[next].pane_id.clone(),
                }))
            }
            KeybindAction::LastPane => {
                let pane_id = self.previous_pane_id.as_ref()?;
                if Some(pane_id.as_str()) == focused_pane.as_deref()
                    || !snapshot.panes.iter().any(|pane| &pane.pane_id == pane_id)
                {
                    return None;
                }
                Some(Method::PaneFocus(PaneTarget {
                    pane_id: pane_id.clone(),
                }))
            }
            KeybindAction::Zoom => Some(Method::PaneZoom(PaneZoomParams {
                pane_id: focused_pane,
                mode: PaneZoomMode::Toggle,
            })),
            KeybindAction::ClearPane => Some(Method::PaneClear(PaneTarget {
                pane_id: focused_pane?,
            })),
            KeybindAction::EditScrollback => Some(Method::PaneEditScrollback(PaneTarget {
                pane_id: focused_pane?,
            })),
            KeybindAction::ResizePaneLeft
            | KeybindAction::ResizePaneDown
            | KeybindAction::ResizePaneUp
            | KeybindAction::ResizePaneRight => Some(Method::PaneResize(PaneResizeParams {
                pane_id: focused_pane,
                direction: direction(action)?,
                amount: None,
            })),
            _ => None,
        }
    }
}
