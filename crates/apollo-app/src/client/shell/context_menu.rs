use super::*;

// Sidebar entries can belong to other tabs, but pane swaps cannot cross tabs.
fn sidebar_swap_source<'a>(snapshot: &'a ClientShellSnapshot, pane_id: &str) -> Option<&'a String> {
    let focused = snapshot.focused_pane_id.as_ref()?;
    let target = snapshot.panes.iter().find(|p| p.pane_id == pane_id)?;
    snapshot
        .panes
        .iter()
        .find(|p| {
            p.pane_id == *focused
                && p.pane_id != pane_id
                && p.workspace_id == target.workspace_id
                && p.tab_id == target.tab_id
        })
        .map(|p| &p.pane_id)
}

impl ClientContextMenuOverlay {
    pub(super) fn items(&self) -> Vec<ClientContextMenuItem> {
        use ClientContextMenuAction as Action;

        let item = |label: &'static str, action| ClientContextMenuItem {
            label: label.into(),
            action,
        };
        let mut items = match &self.target {
            ClientContextMenuTarget::Workspace { is_git: false, .. } => {
                vec![item("Rename", Action::Rename), item("Close", Action::Close)]
            }
            ClientContextMenuTarget::Workspace {
                is_linked_worktree: false,
                has_worktree_children: false,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item("Close", Action::Close),
                item("New worktree", Action::NewWorktree),
                item("Open worktree...", Action::OpenWorktree),
            ],
            ClientContextMenuTarget::Workspace {
                is_linked_worktree: true,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item("Close", Action::Close),
                item("Delete worktree checkout...", Action::RemoveWorktree),
            ],
            ClientContextMenuTarget::Workspace {
                has_worktree_children: true,
                close_group,
                collapsed,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item(
                    if *close_group { "Close group" } else { "Close" },
                    Action::Close,
                ),
                item("New worktree", Action::NewWorktree),
                item("Open worktree...", Action::OpenWorktree),
                item(
                    if *collapsed { "Expand" } else { "Collapse" },
                    Action::ToggleGroup,
                ),
            ],
            ClientContextMenuTarget::Tab {
                can_keep_agents, ..
            } => {
                let mut items = vec![
                    item("New tab", Action::NewTab),
                    item("Start an agent...", Action::StartAgent),
                    item("Rename", Action::Rename),
                    item("Move into a tab...", Action::MoveInto),
                    item("Close", Action::Close),
                ];
                if *can_keep_agents {
                    items.push(item("Close tab (keep agents)", Action::CloseKeepAgents));
                }
                items
            }
            ClientContextMenuTarget::List { group_by, sort } => {
                use crate::config::{AgentPanelSortConfig as Sort, SidebarGroupByConfig as By};
                let choice = |label: &str, is_on: bool, action| ClientContextMenuItem {
                    label: format!(" {label}{}", if is_on { " ✓" } else { "" }).into(),
                    action,
                };
                let by_workspace = *group_by == By::Workspace;
                let mut items = vec![
                    item("Group by", Action::Heading),
                    choice("Machine", !by_workspace, Action::GroupByMachine),
                    choice("Workspace", by_workspace, Action::GroupByWorkspace),
                ];
                if let Some(sort) = sort {
                    items.extend([
                        item("Sort", Action::Heading),
                        choice("In order", *sort == Sort::Spaces, Action::SortInOrder),
                        choice("Priority", *sort == Sort::Priority, Action::SortByPriority),
                    ]);
                }
                items
            }
            ClientContextMenuTarget::Machine(_) => {
                vec![item("Rename machine", Action::RenameMachine)]
            }
            ClientContextMenuTarget::DetachedAgent { works, .. } => {
                let mut items = vec![
                    item("Reattach", Action::ReattachDetachedAgent),
                    item("Rename agent", Action::RenameAgent),
                ];
                if *works {
                    items.push(item("Interrupt", Action::Interrupt));
                }
                items.push(item("Stop", Action::StopDetachedAgent));
                items
            }
            ClientContextMenuTarget::Child { works, .. } => {
                let mut items = vec![
                    item("Peek", Action::Peek),
                    item("Rename agent", Action::RenameAgent),
                    item("Keep as a tab", Action::KeepAsTab),
                ];
                if *works {
                    items.push(item("Interrupt", Action::Interrupt));
                }
                items.push(item("End", Action::EndAgent));
                items
            }
            ClientContextMenuTarget::Pane {
                source_pane_id,
                sidebar_row,
                has_manual_label,
                right_click_passthrough,
                works,
                starter,
                ..
            } => {
                let mut items = Vec::new();
                if sidebar_row
                    .as_deref()
                    .is_some_and(tree::TreeId::attached_agent)
                {
                    items.push(item("Rename agent", Action::RenameAgent));
                }
                items.push(item("Rename pane", Action::RenamePane));
                if *has_manual_label {
                    items.push(item("Clear pane name", Action::ClearPaneName));
                }
                if *works {
                    items.push(item("Interrupt", Action::Interrupt));
                }
                if let Some(starter) = starter {
                    items.push(ClientContextMenuItem {
                        label: format!("Send back to {starter}").into(),
                        action: Action::SendBack,
                    });
                }
                if source_pane_id.is_some() {
                    items.push(item("Swap with focused pane", Action::SwapWithFocusedPane));
                }
                items.push(item("Move pane...", Action::MoveInto));
                items.extend([
                    item("Split right", Action::SplitRight),
                    item("Split down", Action::SplitDown),
                    item("Zoom", Action::Zoom),
                    item(
                        if *right_click_passthrough {
                            "Use Apollo right-click menu"
                        } else {
                            "Send right-clicks to pane"
                        },
                        Action::ToggleRightClickPassthrough,
                    ),
                    item("Close pane", Action::ClosePane),
                ]);
                items
            }
        };
        if let ClientContextMenuTarget::Workspace { can_join, parts, close_on, .. } = &self.target {
            // Before the line that closes it.
            let close = items.iter().position(|item| item.action == Action::Close);
            if let Some((machine, close)) = close_on.as_ref().zip(close) {
                items[close].label = format!("Close on {machine}...").into();
            }
            let mut more = Vec::new();
            if *can_join {
                more.push(item("Join with another workspace...", Action::JoinWorkspace));
            }
            more.extend(parts.iter().enumerate().map(|(at, (_, machine))| ClientContextMenuItem {
                label: format!("Separate {machine} again").into(),
                action: Action::Separate(at),
            }));
            let at = close.unwrap_or(items.len());
            items.splice(at..at, more);
        }
        if let ClientContextMenuTarget::Workspace {
            pin_target: Some(_),
            is_pinned,
            ..
        } = &self.target
        {
            items.push(if *is_pinned {
                item("All workspaces", Action::AllWorkspaces)
            } else {
                item("Focus workspace", Action::FocusWorkspace)
            });
        }
        items
    }
}

impl ClientShellState {
    // Use snapshot identity to choose the target; the hit map only positions the menu.
    pub(super) fn open_focused_context_menu(&mut self, function_key: u8) {
        if !self.endpoint_is_online(&self.active_endpoint_id) {
            return;
        }
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        match function_key {
            7 => {
                let Some(id) = snapshot.focused_workspace_id.as_ref() else {
                    return;
                };
                let anchor = self
                    .hits
                    .workspaces
                    .iter()
                    .find(|h| h.endpoint_id == self.active_endpoint_id && &h.workspace_id == id)
                    .map(|h| h.rect)
                    .unwrap_or_default();
                self.open_workspace_context_menu(id.clone(), anchor.x, anchor.y);
            }
            8 => {
                let Some(id) = snapshot.focused_tab_id.as_ref() else {
                    return;
                };
                let anchor = self
                    .hits
                    .tabs
                    .iter()
                    .find(|(_, tab_id)| tab_id == id)
                    .map(|(r, _)| *r)
                    .unwrap_or_default();
                self.open_tab_context_menu(id.clone(), anchor.x, anchor.y);
            }
            9 => {
                let Some(id) = self.looked_at_id() else {
                    return;
                };
                let panes = self.hits.panes.iter().filter(|h| !h.popup);
                let shown = panes.chain(&self.hits.popup);
                let anchor = shown
                    .filter(|h| h.pane_id == id)
                    .map(|h| h.rect)
                    .next()
                    .unwrap_or_default();
                self.open_pane_context_menu(id, anchor.x, anchor.y, None);
            }
            _ => {}
        }
    }

    pub(super) fn open_workspace_context_menu(&mut self, workspace_id: String, x: u16, y: u16) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(workspace) = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
        else {
            return;
        };
        let worktree = workspace.worktree.as_ref();
        let group = self.worktree_group(snapshot, workspace);
        let close_group = super::sidebar::workspace_close_is_group(snapshot, workspace);
        let home = (self.active_endpoint_id.clone(), workspace_id.clone());
        let parts = self.other_parts(&home);
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Workspace {
                pin_target: self.navigation_target(&self.active_endpoint_id, &workspace_id),
                is_pinned: self.tree.pin.is_some(),
                workspace_id,
                is_git: worktree.is_some() || workspace.branch.is_some(),
                is_linked_worktree: worktree.is_some_and(|worktree| worktree.is_linked_worktree),
                has_worktree_children: group.is_some(),
                close_group,
                collapsed: group.is_some_and(|(_, collapsed)| collapsed),
                can_join: self.endpoints.len() > 1,
                close_on: (!self.groups_by_workspace() && !parts.is_empty())
                    .then(|| self.machine_word(&home.0)),
                parts,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn open_tab_context_menu(&mut self, tab_id: String, x: u16, y: u16) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(tab) = snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id) else {
            return;
        };
        let has_agent = snapshot.agents.iter().any(|agent| agent.tab_id == tab_id);
        let workspace_id = tab.workspace_id.clone();
        let can_keep_agents = has_agent && self.supports_endpoint_method_name("tab.detach_close");
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Tab {
                tab_id,
                workspace_id,
                can_keep_agents,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn open_list_menu(&mut self) {
        let at = self.hits.list_menu;
        let has_own_order = self.snapshot.as_deref().is_some_and(|s| s.agent_view_label.is_some());
        let group_by = self.config.sidebar_group_by;
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::List {
                group_by,
                sort: (!has_own_order).then_some(self.config.agent_panel_sort),
            },
            x: at.x + 2,
            y: at.bottom(),
            highlighted: if self.groups_by_workspace() { 2 } else { 1 },
        }));
    }

    pub(super) fn open_machine_context_menu(&mut self, id: ClientEndpointId, x: u16, y: u16) {
        if self.remote_unavailable().is_none() && self.saved_machines().any(|saved| saved == &id) {
            self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
                target: ClientContextMenuTarget::Machine(id),
                x,
                y,
                highlighted: 0,
            }));
        }
    }

    pub(super) fn open_detached_agent_context_menu(
        &mut self,
        endpoint_id: ClientEndpointId,
        terminal_id: String,
        x: u16,
        y: u16,
    ) {
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::DetachedAgent {
                works: self.detached_agent_works(&endpoint_id, &terminal_id),
                endpoint_id,
                terminal_id,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    fn detached_agent_works(&self, endpoint: &ClientEndpointId, terminal: &str) -> bool {
        let endpoint = self.endpoints.iter().find(|e| e.endpoint_id == *endpoint);
        let facts = endpoint.and_then(|endpoint| endpoint.facts.as_deref());
        facts.is_some_and(|facts| {
            let mut agents = facts.detached_agents.iter();
            agents.any(|agent| agent.terminal_id == terminal && agent.agent_status == "working")
        })
    }

    /// A helper that somebody on another machine started, while its own machine is not in front.
    pub(super) fn far_helper_of_row(&self, id: &tree::TreeId) -> Option<super::joining::Home> {
        let ClientNavigatorTarget::Pane { endpoint_id, pane_id } = &id.target else { return None };
        let endpoint = self.endpoints.iter().find(|e| e.endpoint_id == *endpoint_id)?;
        let mut far = endpoint.facts.as_deref()?.from_far.iter();
        let is_far = *endpoint_id != self.active_endpoint_id && far.any(|far| far.agent.pane_id == *pane_id);
        is_far.then(|| (endpoint_id.clone(), pane_id.clone()))
    }

    pub(super) fn open_sidebar_pane_menu(&mut self, id: tree::TreeId, x: u16, y: u16) {
        let ClientNavigatorTarget::Pane { pane_id, .. } = &id.target else {
            return;
        };
        self.open_pane_context_menu(pane_id.clone(), x, y, Some(id));
    }

    fn sidebar_pane_current(&mut self, id: &tree::TreeId) -> bool {
        let endpoint = id.target.endpoint();
        if endpoint != &self.active_endpoint_id {
            self.receive_endpoint_unavailable(
                "Switch to that machine before managing its panes".into(),
            );
        } else if id.current(self)
            && id.generation == self.active_snapshot_generation
            && self.snapshot.as_ref().is_some_and(|snap| {
                id.generation.is_some_and(|generation| {
                    self.endpoint_snapshot_matches(
                        endpoint,
                        generation,
                        &snap.boot_id,
                        snap.revision,
                    )
                })
            })
        {
            return true;
        } else {
            self.receive_endpoint_unavailable("Sidebar entry changed; reopen the menu".into());
        }
        false
    }

    pub(super) fn open_pane_context_menu(
        &mut self,
        pane_id: String,
        x: u16,
        y: u16,
        sidebar_row: Option<tree::TreeId>,
    ) {
        if sidebar_row
            .as_ref()
            .is_some_and(|id| !self.sidebar_pane_current(id))
        {
            return;
        }
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let front = self.endpoints.iter().find(|e| e.endpoint_id == self.active_endpoint_id);
        let agent = front.and_then(|endpoint| endpoint.agent(&pane_id));
        let works =
            agent.is_some_and(|a| a.agent_status == crate::api::schema::AgentStatus::Working);
        let Some(pane) = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id) else {
            if agent.is_some() {
                self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
                    target: ClientContextMenuTarget::Child {
                        row: sidebar_row.map(Box::new),
                        terminal_id: pane_id,
                        works,
                    },
                    x,
                    y,
                    highlighted: 0,
                }));
            }
            return;
        };
        let endpoint = self.endpoints.iter().find(|e| e.endpoint_id == self.active_endpoint_id);
        let starter = endpoint
            .and_then(|endpoint| endpoint.facts.as_deref())
            .and_then(|facts| facts.kept.get(&pane_id))
            .map(|kept| kept.starter.name.clone());
        let source_pane_id = if sidebar_row.is_some() {
            sidebar_swap_source(snapshot, &pane_id).cloned()
        } else {
            snapshot
                .focused_pane_id
                .clone()
                .filter(|focused| focused != &pane_id)
        };
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Pane {
                pane_id,
                workspace_id: pane.workspace_id.clone(),
                source_pane_id,
                sidebar_row: sidebar_row.map(Box::new),
                has_manual_label: pane.label.is_some(),
                right_click_passthrough: pane.right_click_passthrough,
                works,
                starter,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn move_context_menu_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        let items = menu.items();
        let is_choice = |at: &isize| {
            let item = usize::try_from(*at).ok().and_then(|at| items.get(at));
            item.is_some_and(|item| item.action != ClientContextMenuAction::Heading)
        };
        let step = delta.signum();
        let from = menu.highlighted as isize + step;
        let last = if step < 0 { 0 } else { items.len() as isize - 1 };
        let mut on_the_way = (from.min(last)..=from.max(last)).collect::<Vec<_>>();
        if step < 0 {
            on_the_way.reverse();
        }
        if let Some(next) = on_the_way.into_iter().find(is_choice) {
            menu.highlighted = next as usize;
        }
    }

    pub(super) fn activate_context_menu_item(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.take() else {
            return;
        };
        let Some(action) = menu.items().get(index).map(|item| item.action) else {
            outcome.repaint = true;
            return;
        };
        match menu.target {
            ClientContextMenuTarget::Workspace {
                workspace_id,
                close_group,
                pin_target,
                parts,
                ..
            } => match action {
                ClientContextMenuAction::JoinWorkspace => {
                    self.open_join((self.active_endpoint_id.clone(), workspace_id), outcome);
                }
                ClientContextMenuAction::Separate(at) => {
                    if let Some((part, _)) = parts.into_iter().nth(at) {
                        self.separate(part, outcome);
                    }
                }
                ClientContextMenuAction::FocusWorkspace => {
                    if let Some(target) = pin_target {
                        self.request_workspace_pin(target, outcome);
                    }
                }
                ClientContextMenuAction::AllWorkspaces => self.clear_workspace_pin(),
                _ => self.activate_workspace_context_action(
                    workspace_id,
                    close_group,
                    action,
                    outcome,
                ),
            },
            ClientContextMenuTarget::Tab {
                tab_id,
                workspace_id,
                ..
            } => self.activate_tab_context_action(tab_id, workspace_id, action, outcome),
            ClientContextMenuTarget::List { .. } => {
                use crate::config::{AgentPanelSortConfig as Sort, SidebarGroupByConfig as By};
                match action {
                    ClientContextMenuAction::GroupByMachine => self.set_group_by(By::Machine, outcome),
                    ClientContextMenuAction::GroupByWorkspace => self.set_group_by(By::Workspace, outcome),
                    ClientContextMenuAction::SortInOrder if self.config.agent_panel_sort != Sort::Spaces => {
                        self.toggle_agent_sort(outcome);
                    }
                    ClientContextMenuAction::SortByPriority if self.config.agent_panel_sort != Sort::Priority => {
                        self.toggle_agent_sort(outcome);
                    }
                    _ => {}
                }
            }
            ClientContextMenuTarget::Machine(id) => {
                // It may have been removed in another window.
                if self.saved_machines().any(|saved| saved == &id) {
                    self.ask_machine(super::machine_box::Ask::Rename, Some(id));
                }
                outcome.repaint = true;
            }
            ClientContextMenuTarget::Child { row, terminal_id, .. } => {
                outcome.repaint = true;
                if row.is_some_and(|id| !self.sidebar_pane_current(&id)) {
                    return;
                }
                self.activate_child_action(terminal_id, action, outcome);
            }
            ClientContextMenuTarget::DetachedAgent {
                endpoint_id,
                terminal_id,
                ..
            } => {
                if endpoint_id != self.active_endpoint_id {
                    self.receive_endpoint_unavailable(
                        "Switch to that machine before managing its background agents".into(),
                    );
                    outcome.repaint = true;
                    return;
                }
                match action {
                    ClientContextMenuAction::ReattachDetachedAgent => {
                        self.request_reattach_detached_agent(terminal_id, outcome);
                    }
                    ClientContextMenuAction::RenameAgent => {
                        self.open_agent_rename_for(&endpoint_id, &terminal_id, outcome);
                    }
                    ClientContextMenuAction::StopDetachedAgent => {
                        self.request_stop_detached_agent(terminal_id, outcome);
                    }
                    ClientContextMenuAction::Interrupt => {
                        self.interrupt_agent(terminal_id, outcome);
                    }
                    _ => {}
                }
            }
            ClientContextMenuTarget::Pane {
                pane_id,
                workspace_id,
                source_pane_id,
                sidebar_row,
                right_click_passthrough,
                ..
            } => {
                outcome.repaint = true;
                let origin = if let Some(id) = sidebar_row {
                    if !self.sidebar_pane_current(&id) {
                        return;
                    }
                    if action == ClientContextMenuAction::RenameAgent {
                        self.open_agent_rename_for(id.target.endpoint(), &pane_id, outcome);
                        return;
                    }
                    let Some(snapshot) = self.snapshot.as_deref() else {
                        return;
                    };
                    let swap = action == ClientContextMenuAction::SwapWithFocusedPane;
                    if swap && source_pane_id.as_ref() != sidebar_swap_source(snapshot, &pane_id) {
                        self.receive_endpoint_unavailable(
                            "Focused pane changed; reopen the menu".into(),
                        );
                        return;
                    }
                    Some(ActionOrigin::tree_command(*id, snapshot, swap))
                } else {
                    None
                };
                match action {
                    ClientContextMenuAction::MoveInto => {
                        return self.open_goals(super::tab_place::Moved::Pane((self.active_endpoint_id.clone(), pane_id)), outcome);
                    }
                    ClientContextMenuAction::Interrupt => {
                        return self.interrupt_agent(pane_id, outcome);
                    }
                    ClientContextMenuAction::SendBack => {
                        let target = crate::api::schema::AgentTarget { target: pane_id };
                        let method = crate::api::schema::Method::AgentDetach(target);
                        return self.push_endpoint_method(method, outcome);
                    }
                    _ => {}
                }
                let first = outcome.actions.len();
                self.activate_pane_context_action(
                    pane_id,
                    workspace_id,
                    source_pane_id,
                    right_click_passthrough,
                    action,
                    outcome,
                );
                if let Some(origin) = origin {
                    match self.overlay.as_mut() {
                        Some(ClientShellOverlay::Rename(p)) => p.origin = Some(origin),
                        Some(ClientShellOverlay::ConfirmClose(p)) => p.origin = Some(origin),
                        _ => {
                            for i in first..outcome.actions.len() {
                                self.qualify_presented_request(origin.clone(), outcome, i);
                            }
                        }
                    }
                }
            }
        }
        outcome.repaint = true;
    }

    fn activate_child_action(
        &mut self,
        terminal_id: String,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        match action {
            ClientContextMenuAction::Peek => self.push_endpoint_method(
                crate::api::schema::Method::PaneFocus(crate::api::schema::PaneTarget {
                    pane_id: terminal_id,
                }),
                outcome,
            ),
            ClientContextMenuAction::RenameAgent => {
                let endpoint = self.active_endpoint_id.clone();
                self.open_agent_rename_for(&endpoint, &terminal_id, outcome);
            }
            ClientContextMenuAction::KeepAsTab => self.keep_child(terminal_id, outcome),
            ClientContextMenuAction::Interrupt => self.interrupt_agent(terminal_id, outcome),
            ClientContextMenuAction::EndAgent => self.ask_to_end_agent(terminal_id, outcome),
            _ => {}
        }
    }

    fn activate_workspace_context_action(
        &mut self,
        workspace_id: String,
        close_group: bool,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::input::KeybindAction;

        match action {
            ClientContextMenuAction::Rename => {
                let label = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| {
                        snapshot
                            .workspaces
                            .iter()
                            .find(|workspace| workspace.workspace_id == workspace_id)
                    })
                    .map(|workspace| {
                        overlay_input::given_label(workspace.custom_label, &workspace.label).to_owned()
                    });
                if let Some(label) = label {
                    let seen_group = self.seen_group(&workspace_id);
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        origin: None,
                        title: "rename workspace",
                        input: TextEditor::new(&label, false),
                        target: ClientRenameTarget::Workspace { workspace_id, seen_group },
                    }));
                }
            }
            ClientContextMenuAction::Close => {
                self.request_workspace_close(workspace_id, Some(close_group), outcome);
            }
            ClientContextMenuAction::NewWorktree => {
                self.begin_worktree_action_for(KeybindAction::NewWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::OpenWorktree => {
                self.begin_worktree_action_for(KeybindAction::OpenWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::RemoveWorktree => {
                self.begin_worktree_action_for(KeybindAction::RemoveWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::ToggleGroup => {
                let key = self.snapshot.as_deref().and_then(|snapshot| {
                    snapshot
                        .workspaces
                        .iter()
                        .find(|workspace| workspace.workspace_id == workspace_id)
                        .and_then(|workspace| workspace.worktree.as_ref())
                        .map(|worktree| worktree.key.clone())
                });
                if let Some(key) = key {
                    let endpoint_id = self.active_endpoint_id.clone();
                    self.toggle_collapsed_group(&endpoint_id, key);
                    self.persist_chrome_preferences(outcome);
                }
            }
            _ => {}
        }
    }

    fn activate_tab_context_action(
        &mut self,
        tab_id: String,
        workspace_id: String,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{Method, TabTarget};

        self.push_endpoint_method(
            Method::TabFocus(TabTarget {
                tab_id: tab_id.clone(),
            }),
            outcome,
        );
        match action {
            ClientContextMenuAction::NewTab => {
                if self.config.prompt_new_tab_name {
                    let default_name = (self
                        .snapshot
                        .as_deref()
                        .map(|snapshot| {
                            snapshot
                                .tabs
                                .iter()
                                .filter(|tab| tab.workspace_id == workspace_id)
                                .count()
                        })
                        .unwrap_or(0)
                        + 1)
                    .to_string();
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        origin: None,
                        title: "new tab",
                        input: TextEditor::new(&default_name, true),
                        target: ClientRenameTarget::NewTab {
                            workspace_id,
                            default_name,
                        },
                    }));
                } else {
                    self.push_endpoint_method(
                        Method::TabCreate(crate::api::schema::TabCreateParams {
                            workspace_id: Some(workspace_id),
                            cwd: None,
                            focus: true,
                            label: None,
                            env: Default::default(),
                        }),
                        outcome,
                    );
                }
            }
            ClientContextMenuAction::StartAgent => self.open_start_agent(Some(workspace_id), outcome),
            ClientContextMenuAction::Rename => {
                let tab = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id));
                if let Some(tab) = tab {
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        origin: None,
                        title: "rename tab",
                        input: TextEditor::new(overlay_input::given_label(tab.custom_label, &tab.label), false),
                        target: ClientRenameTarget::Tab { tab_id },
                    }));
                }
            }
            ClientContextMenuAction::MoveInto => {
                self.open_goals(super::tab_place::Moved::Tab((self.active_endpoint_id.clone(), tab_id)), outcome);
            }
            ClientContextMenuAction::Close => {
                self.request_tab_close(tab_id, outcome);
            }
            ClientContextMenuAction::CloseKeepAgents => {
                self.request_tab_detach_close(tab_id, outcome);
            }
            _ => {}
        }
    }

    pub(super) fn request_tab_detach_close(
        &mut self,
        tab_id: String,
        outcome: &mut ClientShellInput,
    ) {
        let params = crate::api::schema::TabDetachCloseParams { tab_id, all_panes: false, close_group: false };
        let home = (self.active_endpoint_id.clone(), params.tab_id.clone());
        let is_done = self.cannot_close(&close_plan::CloseScope::Tab(home, close_plan::Keep::Agents))
            || (self.config.confirm_close && self.ask_to_keep_agents(params.clone()));
        if is_done {
            outcome.repaint = true;
            return;
        }
        self.push_endpoint_method(crate::api::schema::Method::TabDetachClose(params), outcome);
    }

    pub(super) fn request_reattach_detached_agent(
        &mut self,
        terminal_id: String,
        outcome: &mut ClientShellInput,
    ) {
        self.note_kept(&terminal_id);
        let method = self.reattach_method(terminal_id);
        self.push_endpoint_method(method, outcome);
    }

    pub(super) fn request_stop_detached_agent(
        &mut self,
        terminal_id: String,
        outcome: &mut ClientShellInput,
    ) {
        if let Some(ends_too) = self.ends_with(vec![terminal_id.clone()]) {
            let name = self.name_of_detached(&terminal_id).unwrap_or(&terminal_id);
            let detail = name.to_owned();
            let home = (self.active_endpoint_id.clone(), terminal_id.clone());
            self.overlay = Some(ClientShellOverlay::ConfirmClose(
                ClientConfirmCloseOverlay {
                    space: None,
                    list: None,
                    asked: self.told_about(close_plan::CloseScope::Agent(home), "", "").0,
                    origin: None,
                    workspace_id: String::new(),
                    close_group: false,
                    tab_target: None,
                    detach_close_params: None,
                    title: "End agent?".into(),
                    detail,
                    end_agent: Some(terminal_id),
                    ends_too: Some(ends_too),
                },
            ));
            outcome.repaint = true;
            return;
        }
        self.push_endpoint_method(
            crate::api::schema::Method::AgentStop(crate::api::schema::AgentTarget {
                target: terminal_id,
            }),
            outcome,
        );
    }

    fn activate_pane_context_action(
        &mut self,
        pane_id: String,
        workspace_id: String,
        source_pane_id: Option<String>,
        right_click_passthrough: bool,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{
            Method, PaneInputSetParams, PaneRenameParams, PaneRightClickTarget, PaneSplitParams,
            PaneSwapParams, PaneTarget, PaneZoomMode, PaneZoomParams, SplitDirection,
        };

        match action {
            ClientContextMenuAction::RenamePane => {
                let label = self.snapshot.as_deref().and_then(|snapshot| {
                    snapshot
                        .panes
                        .iter()
                        .find(|pane| pane.pane_id == pane_id)
                        .and_then(|pane| pane.label.clone())
                });
                self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                    origin: None,
                    title: "rename pane",
                    input: TextEditor::new(label.as_deref().unwrap_or_default(), label.is_none()),
                    target: ClientRenameTarget::Pane { pane_id },
                }));
            }
            ClientContextMenuAction::ClearPaneName => self.push_endpoint_method(
                Method::PaneRename(PaneRenameParams {
                    pane_id,
                    label: None,
                }),
                outcome,
            ),
            ClientContextMenuAction::SwapWithFocusedPane => {
                if let Some(source_pane_id) = source_pane_id {
                    self.push_endpoint_method(
                        Method::PaneSwap(PaneSwapParams {
                            pane_id: None,
                            direction: None,
                            source_pane_id: Some(source_pane_id.clone()),
                            target_pane_id: Some(pane_id),
                        }),
                        outcome,
                    );
                    self.push_endpoint_method(
                        Method::PaneFocus(PaneTarget {
                            pane_id: source_pane_id,
                        }),
                        outcome,
                    );
                }
            }
            ClientContextMenuAction::SplitRight | ClientContextMenuAction::SplitDown => {
                self.push_endpoint_method(
                    Method::PaneSplit(PaneSplitParams {
                        workspace_id: Some(workspace_id),
                        target_pane_id: Some(pane_id),
                        direction: if action == ClientContextMenuAction::SplitRight {
                            SplitDirection::Right
                        } else {
                            SplitDirection::Down
                        },
                        ratio: None,
                        cwd: None,
                        focus: true,
                        right_click: Default::default(),
                        env: Default::default(),
                    }),
                    outcome,
                );
            }
            ClientContextMenuAction::Zoom => self.push_endpoint_method(
                Method::PaneZoom(PaneZoomParams {
                    pane_id: Some(pane_id),
                    mode: PaneZoomMode::Toggle,
                }),
                outcome,
            ),
            ClientContextMenuAction::ToggleRightClickPassthrough => self.push_endpoint_method(
                Method::PaneInputSet(PaneInputSetParams {
                    pane_id,
                    right_click: if right_click_passthrough {
                        PaneRightClickTarget::Apollo
                    } else {
                        PaneRightClickTarget::Pane
                    },
                }),
                outcome,
            ),
            ClientContextMenuAction::ClosePane => self.request_pane_close(pane_id, outcome),
            _ => {}
        }
    }
}
