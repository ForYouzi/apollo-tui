use super::machine_box::Ask;
use super::*;

#[path = "command_catalog.rs"]
mod catalog;
#[path = "command_lines.rs"]
mod lines;
use crate::api::schema::Method;
use crate::input::{ApolloCommand, KeybindAction, KeybindMatch};
use crossterm::event::KeyModifiers;

#[derive(Debug, Default)]
pub(super) struct CommandPalette {
    pub selected: usize,
    pub anchor: Option<Box<PaletteRow>>,
    pub query: TextEditor,
    pub notice: Option<&'static str>,
    /// The list has only what this can go to.
    pub goal: Option<Goal>,
}

/// What a person looks for a place for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Goal {
    /// A tab for it.
    Move(super::tab_place::Moved),
    /// Another workspace, to make both one.
    Join(super::joining::Home),
}

#[derive(Clone, Debug, PartialEq)]
enum PaletteAction {
    Binding(KeybindAction),
    Focus(ClientEndpointFocusTarget),
    Custom {
        id: String,
        kind: crate::protocol::ClientShellCommandAction,
    },
    TreeFold {
        target: tree::TreeId,
        fold: bool,
    },
    WorkspaceScope(bool),
    TabDetachClose,
    GroupBy(crate::config::SidebarGroupByConfig),
    /// The list of tabs for it.
    Goals(super::tab_place::Moved),
    /// The list of workspaces that it can be joined with.
    Joinable(super::joining::Home),
    Join {
        one: super::joining::Home,
        other: super::joining::Home,
    },
    Separate(super::joining::Home),
    CloseSpace(super::space_close::CloseScope),
    /// The box with the agents of another machine.
    StartOn(ClientEndpointId),
    TerminalOn(super::elsewhere::StartThere),
    /// Marks the place in that tab.
    Place {
        moved: super::tab_place::Moved,
        into: super::joining::Home,
    },
    About,
    Apollo(ApolloCommand),
    /// The list of machines, with this search.
    Remote(String),
    /// The box with the form of a new machine.
    AddMachine,
    Machine(Ask),
    /// Of an agent without a pane.
    RenameAgent(String),
    /// Sends the row's `projected` request as it is.
    Send,
    FoldWorktrees {
        key: String,
        fold: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PaletteRow {
    pub(super) submission_id: Option<String>,
    pub recent: Option<usize>,
    pub id: &'static str,
    pub group: &'static str,
    pub label: String,
    pub keys: String,
    pub disabled: Option<&'static str>,
    action: PaletteAction,
    workspace: Option<WorkspaceNavigationTarget>,
    tab: Option<String>,
    pane: Option<String>,
    endpoint: ClientEndpointId,
    stamp: Option<NavigatorStamp>,
    rename_target: Option<Box<super::agent_rename::Target>>,
    projected: Option<Box<Method>>,
    copy_link: Option<Box<copy_link::CopyLinkTarget>>,
}

impl PaletteRow {
    /// The row's keys, each saying when it works: `[Control Mode + x]`,
    /// `[ctrl+v in Normal Mode]`, or `[o in copy mode]` for a key that belongs
    /// to one place.
    pub(super) fn key_chips(&self) -> Vec<String> {
        // By id: a fold row's action names the branch, not the command.
        let place = crate::input::APOLLO_COMMANDS
            .iter()
            .find(|spec| spec.id == self.id)
            .and_then(|spec| spec.context.split(',').next())
            .unwrap_or(crate::input::NORMAL_MODE);
        let elsewhere = crate::input::any_time_keys(&self.keys);
        let control = self
            .keys
            .split(" / ")
            .filter(|key| !key.is_empty() && !elsewhere.contains(key))
            .map(crate::input::shown_keys)
            .collect::<Vec<_>>();
        let mut chips = Vec::new();
        if !control.is_empty() {
            let mode = super::pills::CONTROL_MODE;
            chips.push(format!("[{mode} + {}]", control.join(" / ")));
        }
        if !elsewhere.is_empty() {
            chips.push(format!("[{} in {place}]", elsewhere.join(" / ")));
        }
        chips
    }

    pub(super) fn same_selection(&self, other: &Self) -> bool {
        self.id == other.id
            && self.action == other.action
            && self.stamp == other.stamp
            && self.endpoint == other.endpoint
            && self.disabled == other.disabled
            && self.rename_target == other.rename_target
            && self.copy_link == other.copy_link
            && (matches!(self.action, PaletteAction::Focus(_))
                || (self.workspace == other.workspace
                    && self.tab == other.tab
                    && self.pane == other.pane
                    && self.projected == other.projected
                    && self.keys == other.keys))
    }

    fn recent_target(&self) -> Option<&str> {
        match &self.action {
            PaletteAction::Custom { id, .. } | PaletteAction::RenameAgent(id) => Some(id),
            PaletteAction::Send => self.projected.as_deref().and_then(lines::target_of),
            PaletteAction::Focus(
                ClientEndpointFocusTarget::Pane(id)
                | ClientEndpointFocusTarget::Tab(id)
                | ClientEndpointFocusTarget::Workspace(id),
            ) => Some(id),
            _ if self.group == "Workspaces" => {
                self.workspace.as_ref().map(|t| t.workspace_id.as_str())
            }
            _ if self.group == "Tabs" => self.tab.as_deref(),
            PaletteAction::Apollo(
                ApolloCommand::RenameAgent
                | ApolloCommand::InterruptAgent
                | ApolloCommand::KeepAgent
                | ApolloCommand::EndAgent,
            ) => {
                self.pane.as_deref()
            }
            _ if self.group == "Panes" => self.pane.as_deref(),
            _ => None,
        }
    }
}

impl ClientShellState {
    pub(super) fn record_palette_success(&mut self, row: &PaletteRow) {
        let Some(stamp) = row.stamp.as_ref() else {
            return;
        };
        self.store_palette_success(&row.endpoint, stamp, row.id, row.recent_target());
    }

    fn store_palette_success(
        &mut self,
        endpoint: &ClientEndpointId,
        stamp: &NavigatorStamp,
        id: &str,
        target: Option<&str>,
    ) {
        if self.palette_stamp(endpoint).as_ref() != Some(stamp) {
            return;
        }
        if let Err(e) = self.palette_recents.record(
            endpoint.storage_key(),
            id,
            target,
            self.config.preferences_path.as_deref(),
        ) {
            self.set_endpoint_error(e);
        }
    }

    pub(crate) fn record_activation_success(
        &mut self,
        command: &'static str,
        endpoint: &ClientEndpointId,
        target: &ClientEndpointFocusTarget,
        boot: &str,
        generation: u64,
    ) {
        let Some(stamp) = self.palette_stamp(endpoint) else {
            return;
        };
        if stamp.boot_id != boot || stamp.generation != generation {
            return;
        }
        let target = match target {
            ClientEndpointFocusTarget::Workspace(id)
            | ClientEndpointFocusTarget::Tab(id)
            | ClientEndpointFocusTarget::Pane(id) => id,
            #[cfg(windows)]
            ClientEndpointFocusTarget::Notification { pane_id, .. } => pane_id,
        };
        self.store_palette_success(endpoint, &stamp, command, Some(target));
    }

    pub(super) fn qualify_activation_request(
        &mut self,
        command: &'static str,
        target: ClientEndpointFocusTarget,
        out: &mut ClientShellInput,
    ) {
        let row = self.catalog_row(
            command,
            "",
            "".into(),
            String::new(),
            PaletteAction::Focus(target),
        );
        self.qualify_palette_request(Box::new(row), out, 0);
    }

    pub(super) fn recover_palette(&mut self, reason: &'static str) {
        self.navigator_frame.reset_selection();
        self.overlay = Some(ClientShellOverlay::CommandPalette(CommandPalette {
            notice: Some(reason),
            ..Default::default()
        }));
    }

    pub(super) fn palette_target_current(&self, row: &PaletteRow) -> bool {
        if matches!(
            row.action,
            PaletteAction::Remote(_) | PaletteAction::AddMachine | PaletteAction::Machine(_)
        ) {
            return true;
        }
        if row.stamp.is_none() || self.palette_stamp(&row.endpoint) != row.stamp {
            return false;
        }
        if let PaletteAction::Focus(target) = &row.action {
            return row.stamp.as_ref().is_some_and(|stamp| {
                self.navigator_activation_current(&row.endpoint, Some(target), stamp)
            });
        }
        if row.endpoint != self.active_endpoint_id
            || row
                .workspace
                .as_ref()
                .is_some_and(|t| !self.navigation_target_valid(t))
        {
            return false;
        }
        let Some(s) = self.snapshot.as_ref() else {
            return false;
        };
        match &row.action {
            PaletteAction::Binding(
                KeybindAction::RenameWorkspace | KeybindAction::CloseWorkspace,
            ) => row.workspace.is_some(),
            PaletteAction::Custom { id, kind } => {
                s.focused_tab_id == row.tab
                    && s.focused_pane_id == row.pane
                    && self
                        .config
                        .keybinds
                        .keybinds
                        .custom_commands
                        .iter()
                        .any(|b| {
                            self.config.effective_custom_keys(b).as_deref()
                                == Some(row.keys.as_str())
                                && self
                                    .resolve_manifest_command(b)
                                    .is_some_and(|m| &m.command_id == id && &m.action == kind)
                        })
            }
            PaletteAction::Apollo(ApolloCommand::CopyLink) => {
                self.palette_copy_link_target().as_ref() == row.copy_link.as_deref()
                    && row.copy_link.is_some()
            }
            PaletteAction::Apollo(ApolloCommand::Earlier | ApolloCommand::Later) => {
                workspace_navigation::adjacent_workspace_move(
                    s,
                    matches!(row.action, PaletteAction::Apollo(ApolloCommand::Earlier)),
                )
                .map(Method::WorkspaceMoveBlock)
                .as_ref()
                    == row.projected.as_deref()
            }
            PaletteAction::Binding(action) if row.projected.is_some() => {
                self.project_binding_method(*action).as_ref() == row.projected.as_deref()
                    && s.focused_tab_id == row.tab
                    && s.focused_pane_id == row.pane
            }
            _ => {
                row.tab
                    .as_ref()
                    .is_none_or(|id| s.tabs.iter().any(|t| &t.tab_id == id))
                    && row
                        .pane
                        .as_ref()
                        .is_none_or(|id| s.panes.iter().any(|p| &p.pane_id == id))
            }
        }
    }

    /// Whether the shown rows may run. A frozen view of an offline machine never
    /// counts as drawn; its own commands are refused by their missing stamp, and
    /// what is left is how to reach a machine.
    pub(super) fn palette_presented(&self) -> bool {
        self.navigator_frame.presented()
            || self.endpoint_status(&self.active_endpoint_id) != Some(ClientEndpointStatus::Online)
    }

    pub(super) fn accept_palette_row(
        &mut self,
        row: Option<PaletteRow>,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_ref() else {
            return;
        };
        if !self.palette_presented() {
            if let Some(ClientShellOverlay::CommandPalette(p)) = self.overlay.as_mut() {
                p.notice = Some("Wait for the selected command to be displayed");
            }
            outcome.repaint = true;
            return;
        }
        if let Some(reason) = row.as_ref().and_then(|r| r.disabled) {
            if let Some(ClientShellOverlay::CommandPalette(p)) = self.overlay.as_mut() {
                p.notice = Some(reason);
            }
            outcome.repaint = true;
            return;
        }
        let current = self.palette_rows(palette);
        let Some(shown) = row.filter(|r| {
            r.disabled.is_none()
                && self.palette_target_current(r)
                && current.iter().any(|c| {
                    c.disabled.is_none()
                        && if matches!(r.action, PaletteAction::Focus(_)) {
                            c.id == r.id
                                && c.action == r.action
                                && c.stamp == r.stamp
                                && c.endpoint == r.endpoint
                        } else {
                            c == r
                        }
                })
        }) else {
            if let Some(ClientShellOverlay::CommandPalette(p)) = self.overlay.as_mut() {
                p.notice = Some("Command unavailable; check the displayed target");
            }
            outcome.repaint = true;
            return;
        };
        self.navigator_frame.invalidate();
        self.overlay = None;
        let start = outcome.actions.len();
        match &shown.action {
            PaletteAction::Binding(a) => self.record_binding(KeybindMatch::Action(*a), outcome),
            PaletteAction::Custom { id, .. } => {
                if let Some(b) = self
                    .config
                    .keybinds
                    .keybinds
                    .custom_commands
                    .iter()
                    .find(|b| {
                        self.resolve_manifest_command(b)
                            .is_some_and(|m| &m.command_id == id)
                    })
                    .cloned()
                {
                    self.record_binding(KeybindMatch::Command(b), outcome);
                }
            }
            PaletteAction::Focus(t) => {
                if shown.id == "open_notification_target" {
                    self.focus_visible_notification(outcome);
                } else {
                    self.focus_catalog_target(shown.endpoint.clone(), t.clone(), outcome);
                }
            }
            PaletteAction::Apollo(ApolloCommand::CopyLink) => {
                if let Some(target) = shown.copy_link.as_deref() {
                    self.request_copy_link(target.clone(), outcome);
                }
            }
            PaletteAction::WorkspaceScope(only) => {
                if *only {
                    if let Some(target) = shown.workspace.clone() {
                        self.request_workspace_pin(target, outcome);
                    }
                } else {
                    self.clear_workspace_pin();
                }
            }
            PaletteAction::Remote(search) => {
                self.open_machine_box(search);
                outcome.repaint = true;
                return;
            }
            PaletteAction::AddMachine => {
                self.add_machine();
                outcome.repaint = true;
                return;
            }
            PaletteAction::Machine(ask) => {
                self.ask_machine(*ask, None);
                outcome.repaint = true;
                return;
            }
            PaletteAction::Goals(moved) => {
                self.open_goals(moved.clone(), outcome);
                return;
            }
            PaletteAction::Place { moved, into } => {
                self.open_place(moved.clone(), into.clone(), outcome);
                return;
            }
            PaletteAction::Joinable(home) => {
                self.open_join(home.clone(), outcome);
                return;
            }
            PaletteAction::Join { one, other } => self.join_spaces(one, other, outcome),
            PaletteAction::Separate(home) => self.separate(home.clone(), outcome),
            PaletteAction::CloseSpace(scope) => {
                self.request_space_close(scope.clone(), outcome);
                return;
            }
            PaletteAction::StartOn(machine) => {
                self.open_start_agent_on(machine.clone(), None, outcome);
                return;
            }
            PaletteAction::TerminalOn(start) => {
                self.start_there(start.clone(), outcome);
                return;
            }
            PaletteAction::GroupBy(by) => self.set_group_by(*by, outcome),
            PaletteAction::About => self.open_about(),
            PaletteAction::RenameAgent(id) => {
                self.open_agent_rename_for(&shown.endpoint, id, outcome);
            }
            PaletteAction::Send => {
                if let Some(Method::AgentStop(agent)) = shown.projected.as_deref() {
                    self.request_stop_detached_agent(agent.target.clone(), outcome);
                } else if let Some(method) = shown.projected.as_deref() {
                    self.push_endpoint_method(method.clone(), outcome);
                }
            }
            PaletteAction::FoldWorktrees { key, fold } => {
                let endpoint = self.active_endpoint_id.clone();
                self.set_collapsed_group(&endpoint, key.clone(), *fold);
                self.persist_chrome_preferences(outcome);
            }
            PaletteAction::TabDetachClose => {
                if let Some(tab_id) = shown.tab.clone() {
                    self.request_tab_detach_close(tab_id, outcome);
                }
            }
            PaletteAction::TreeFold { target, fold } => self.fold_tree(target, *fold, outcome),
            PaletteAction::Apollo(a) => self.run_apollo_command(*a, outcome),
        }
        if let Some(ClientShellOverlay::Rename(prompt)) = self.overlay.as_mut() {
            prompt.origin = Some(ActionOrigin::Palette(Box::new(shown)));
        } else if let Some(ClientShellOverlay::ConfirmClose(prompt)) = self.overlay.as_mut() {
            prompt.origin = Some(ActionOrigin::Palette(Box::new(shown)));
        } else if let Some(ClientShellAction::ActivateEndpoint { expected, .. }) =
            outcome.actions.get_mut(start)
        {
            *expected = shown.stamp.map(|mut stamp| {
                stamp.palette_command = Some(shown.id);
                stamp
            });
        } else if outcome.actions.len() > start {
            self.qualify_palette_request(Box::new(shown), outcome, start);
        } else if self.overlay.is_some()
            || outcome.detach
            || !matches!(
                self.mode,
                ClientShellMode::Terminal | ClientShellMode::Prefix
            )
            || matches!(
                shown.action,
                PaletteAction::Binding(KeybindAction::ToggleSidebar)
                    | PaletteAction::WorkspaceScope(_)
                    | PaletteAction::GroupBy(_)
                    | PaletteAction::Join { .. }
                    | PaletteAction::Separate(_)
                    | PaletteAction::TreeFold { .. }
                    | PaletteAction::FoldWorktrees { .. }
                    | PaletteAction::Apollo(
                        ApolloCommand::Narrower
                            | ApolloCommand::Wider
                            | ApolloCommand::ResetWidth
                            | ApolloCommand::AgentOrder
                            | ApolloCommand::GroupBy
                            | ApolloCommand::IndexNext
                            | ApolloCommand::IndexPrevious
                    )
            )
        {
            self.record_palette_success(&shown);
        } else {
            self.recover_palette("Command unavailable");
        }
        outcome.repaint = true;
    }

    pub(super) fn run_apollo_command(&mut self, a: ApolloCommand, out: &mut ClientShellInput) {
        use ApolloCommand::*;
        match a {
            Palette => {
                self.navigator_frame.reset_selection();
                self.load_ssh_hosts();
                self.overlay = Some(ClientShellOverlay::CommandPalette(CommandPalette::default()));
            }
            RenameAgent => self.open_focused_agent_rename(out),
            KeepAgent | EndAgent => {
                let child = self.peeked_id();
                match child {
                    Some(child) if a == KeepAgent => self.keep_child(child, out),
                    Some(child) => self.ask_to_end_agent(child, out),
                    None => {}
                }
            }
            StartAgent => self.open_start_agent(None, out),
            InterruptAgent => {
                if let Some(target) = self.working_agent() {
                    self.interrupt_agent(target, out);
                }
            }
            InspectSidebar => self.inspect_sidebar_entry(out),
            WorkspaceMenu => self.open_focused_context_menu(7),
            TabMenu => self.open_focused_context_menu(8),
            PaneMenu => self.open_focused_context_menu(9),
            JoinTab => {
                let tab = self.snapshot.as_deref().and_then(|s| s.focused_tab_id.clone());
                if let Some(tab) = tab {
                    self.open_goals(super::tab_place::Moved::Tab((self.active_endpoint_id.clone(), tab)), out);
                }
            }
            GlobalMenu if self.snapshot.is_some() => self.toggle_global_menu(),
            GlobalMenu => {}
            Earlier | Later => self.reorder_focused_workspace(a == Earlier, out),
            Narrower => self.keyboard_display_control(KeyCode::Left, out),
            Wider => self.keyboard_display_control(KeyCode::Right, out),
            ResetWidth => self.keyboard_display_control(KeyCode::Home, out),
            IndexNext | IndexPrevious => self.preview_index_agent(a == IndexPrevious),
            AgentOrder => self.keyboard_display_control(KeyCode::F(6), out),
            GroupBy => self.toggle_group_by(out),
            // Always off, with its reason: the notes are on the web page of the release.
            WhatsNew => {}
            CopyLink => self.open_copy_link(out),
            FoldBranch | ExpandBranch => {
                if let Some(id) = self.selected_tree_presented() {
                    self.fold_tree(&id, a == FoldBranch, out);
                }
            }
            FoldMachine => {
                if let Some(ClientNavigatorTarget::Machine { endpoint_id }) =
                    self.selected_navigator_target()
                {
                    self.toggle_machine_section(&endpoint_id, out);
                    self.overlay = None;
                }
            }
        }
    }

    pub(crate) fn presented_request_current(&self, request: &crate::api::schema::Request) -> bool {
        self.pending_requests
            .get(&request.id)
            .is_some_and(|pending| {
                if matches!(pending.kind, PendingEndpointKind::PinWorkspace)
                    && !self.tree.pending_pin.as_ref().is_some_and(|pin| {
                        pin.request_id.as_ref() == Some(&request.id) && pin.target.endpoint_id == self.active_endpoint_id
                            && self.navigation_target_valid(&pin.target) && self.supports_endpoint_method(&request.method)
                    }) {
                    return false;
                }
                pending.origin.as_ref().is_none_or(|origin| {
                    if !origin.current(self) || !self.supports_endpoint_method(&request.method) {return false;}
                    if let (Some(id), Method::WorkspaceRename(rename)) = (origin.tree_id(),&request.method) {
                        return matches!(&id.target, ClientNavigatorTarget::Workspace {endpoint_id,workspace_id}
                            if endpoint_id == &self.active_endpoint_id && workspace_id == &rename.workspace_id);
                    }
                    true
                })
            })
    }

    pub(super) fn qualify_palette_request(
        &mut self,
        row: Box<PaletteRow>,
        outcome: &mut ClientShellInput,
        start: usize,
    ) {
        self.qualify_presented_request(ActionOrigin::Palette(row), outcome, start);
    }
    pub(super) fn qualify_presented_request(
        &mut self,
        mut origin: ActionOrigin,
        outcome: &mut ClientShellInput,
        start: usize,
    ) {
        if let Some(ClientShellAction::Endpoint {
            request,
            expected_generation,
            ..
        }) = outcome.actions.get_mut(start)
        {
            *expected_generation = match &origin {
                ActionOrigin::Palette(row) => row.stamp.as_ref().map(|s| s.generation),
                ActionOrigin::Tree(_) => origin.tree_id().and_then(|id| id.generation),
            };
            if let Some(pending) = self.pending_requests.get_mut(&request.id) {
                if pending.confirmation_workspace_id.is_some()
                    || matches!(
                        pending.kind,
                        PendingEndpointKind::PrepareWorktreeCreate { .. }
                            | PendingEndpointKind::PrepareWorktreeOpen { .. }
                            | PendingEndpointKind::PrepareWorktreeRemove { .. }
                    )
                {
                    self.command_dialog_request = Some(request.id.clone());
                }
                if matches!(
                    pending.kind,
                    PendingEndpointKind::WorktreeCreate
                        | PendingEndpointKind::WorktreeOpen
                        | PendingEndpointKind::WorktreeRemove { .. }
                ) {
                    origin.set_submission_id(&request.id);
                    if let Some(origin) = self
                        .overlay
                        .as_mut()
                        .and_then(ClientShellOverlay::worktree_origin_mut)
                        .and_then(Option::as_mut)
                    {
                        origin.set_submission_id(&request.id);
                    }
                }
                pending.origin = Some(origin);
            }
        } else {
            if matches!(origin, ActionOrigin::Palette(_)) {
                self.recover_palette("Endpoint action unavailable");
            } else {
                self.receive_endpoint_unavailable("Endpoint action unavailable".into());
            }
            outcome.repaint = true;
        }
    }

    pub(super) fn move_palette(&mut self, delta: isize) {
        let Some(ClientShellOverlay::CommandPalette(p)) = self.overlay.as_ref() else {
            return;
        };
        let rows = self.palette_rows(p);
        let current = p
            .anchor
            .as_ref()
            .and_then(|a| rows.iter().position(|r| r.same_selection(a)))
            .unwrap_or(p.selected);
        let end = rows.len().saturating_sub(1);
        if let Some(ClientShellOverlay::CommandPalette(p)) = self.overlay.as_mut() {
            p.selected = current.saturating_add_signed(delta).min(end);
            p.anchor = rows.get(p.selected).cloned().map(Box::new);
            p.notice = None;
            self.navigator_frame.invalidate();
        }
    }

    pub(super) fn palette_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut() else {
            return;
        };
        match (key.code, key.modifiers) {
            (KeyCode::Enter, KeyModifiers::NONE) => {
                let row = self
                    .hits
                    .palette_selected
                    .and_then(|idx| self.hits.palette_rows.get(idx))
                    .map(|(_, r)| r.clone());
                self.accept_palette_row(row, outcome);
                return;
            }
            (KeyCode::Esc, _) if palette.query.is_empty() => self.overlay = None,
            (KeyCode::Esc, _) => {
                palette.query.clear();
                palette.selected = 0;
                palette.anchor = None;
                palette.notice = None;
            }
            (KeyCode::Down, KeyModifiers::NONE) | (KeyCode::Char('n'), KeyModifiers::CONTROL) => {
                self.move_palette(1)
            }
            (KeyCode::Up, KeyModifiers::NONE) | (KeyCode::Char('p'), KeyModifiers::CONTROL) => {
                self.move_palette(-1)
            }
            _ => {
                if let Some(changed) = palette.query.handle_key(key) {
                    if changed {
                        palette.selected = 0;
                        palette.anchor = None;
                        palette.notice = None;
                    }
                } else {
                    return;
                }
            }
        }
        self.navigator_frame.invalidate();
        outcome.repaint = true;
    }
}
