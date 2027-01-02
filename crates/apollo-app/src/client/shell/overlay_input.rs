use super::close_plan::{Asked, CloseScope, Keep, NoPlan};
use super::space_close::CloseQuestion;
use super::*;

/// What a rename box starts with: the name that a person gave, never one that core worked out.
pub(super) fn given_label(given: bool, label: &str) -> &str {
    if given { label } else { "" }
}

impl ClientShellState {
    pub(super) fn complete_onboarding(&mut self, outcome: &mut ClientShellInput) {
        if self.snapshot.is_none() {
            return;
        }
        if let Err(error) = crate::config::update_file_at(
            &self.config.local_config_path,
            "onboarding setting",
            |content| {
                Ok(crate::config::upsert_top_level_bool(
                    content,
                    "onboarding",
                    false,
                ))
            },
        ) {
            self.set_local_config_diagnostic(Some(error));
        }
        self.config.startup_onboarding = false;
        self.open_settings_overlay();
        self.select_settings_section(ClientSettingsSection::Integrations, outcome);
    }

    pub(super) fn open_navigator_overlay(&mut self) {
        self.navigator_frame.reset_selection();
        let mut navigator = ClientNavigatorOverlay {
            scope: self.tree.pin.clone(),
            query: TextEditor::default(),
            search_focused: false,
            selected: None,
            scroll: 0,
            filter: None,
        };
        let rows =
            render::client_navigator_rows(&self.endpoints, &self.active_endpoint_id, &navigator);
        navigator.selected = rows
            .iter()
            .find(|row| row.current)
            .map(|row| row.target.clone());
        self.overlay = Some(ClientShellOverlay::Navigator(navigator));
    }

    pub(super) fn move_navigator_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() else {
            return;
        };
        let rows =
            render::client_navigator_rows(&self.endpoints, &self.active_endpoint_id, navigator);
        if rows.is_empty() {
            navigator.selected = None;
            return;
        }
        let selected =
            super::aggregate_navigation::navigator_selected_index(&rows, navigator).unwrap_or(0);
        let next =
            (selected as isize + delta).clamp(0, rows.len().saturating_sub(1) as isize) as usize;
        self.navigator_frame.reselected();
        navigator.selected = Some(rows[next].target.clone());
    }

    pub(super) fn scroll_navigator_to(&mut self, scroll: usize, viewport_rows: usize) {
        let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() else {
            return;
        };
        let rows =
            render::client_navigator_rows(&self.endpoints, &self.active_endpoint_id, navigator);
        let viewport_rows = viewport_rows.max(1);
        self.navigator_frame.reset_selection();
        navigator.scroll = scroll.min(rows.len().saturating_sub(viewport_rows));
        let selected =
            super::aggregate_navigation::navigator_selected_index(&rows, navigator).unwrap_or(0);
        // Keep the selection in the dragged viewport so rendering does not snap back to it.
        let selected = selected.clamp(navigator.scroll, navigator.scroll + viewport_rows - 1);
        navigator.selected = rows.get(selected).map(|row| row.target.clone());
    }

    fn move_navigator_workspace(&mut self, forward: bool) {
        let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() else {
            return;
        };
        let rows =
            render::client_navigator_rows(&self.endpoints, &self.active_endpoint_id, navigator);
        let Some(selected) =
            super::aggregate_navigation::navigator_selected_index(&rows, navigator)
        else {
            return;
        };
        let section = rows[..=selected]
            .iter()
            .rposition(|row| !matches!(row.target, ClientNavigatorTarget::Pane { .. }))
            .unwrap_or(selected);
        let mut destinations = rows.windows(2).enumerate().filter(|(index, pair)| {
            matches!(pair[0].target, ClientNavigatorTarget::Workspace { .. })
                && matches!(pair[1].target, ClientNavigatorTarget::Pane { .. })
                && if forward {
                    *index > section
                } else {
                    *index < section
                }
        });
        let destination = if forward {
            destinations.next()
        } else {
            destinations.next_back()
        };
        if let Some((_, pair)) = destination {
            self.navigator_frame.reselected();
            navigator.selected = Some(pair[1].target.clone());
        }
    }

    pub(super) fn selected_navigator_target(&self) -> Option<ClientNavigatorTarget> {
        let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_ref() else {
            return None;
        };
        let rows =
            render::client_navigator_rows(&self.endpoints, &self.active_endpoint_id, navigator);
        super::aggregate_navigation::selected_navigator_target(&rows, navigator)
    }

    pub(super) fn accept_navigator_selection(&mut self, outcome: &mut ClientShellInput) {
        let Some(target) = self.selected_navigator_target() else {
            return;
        };
        if !self.navigator_enter_presented(&target) {
            outcome.repaint = true;
            return;
        }
        self.accept_navigator_target(target, outcome);
    }

    pub(super) fn accept_navigator_target(
        &mut self,
        target: ClientNavigatorTarget,
        outcome: &mut ClientShellInput,
    ) {
        let stamp = self.navigator_stamp(&target);
        let first = outcome.actions.len();
        let activated = match target {
            ClientNavigatorTarget::Machine { endpoint_id } => {
                self.activate_endpoint(endpoint_id, outcome)
            }
            ClientNavigatorTarget::Workspace {
                endpoint_id,
                workspace_id,
            } => self.focus_or_activate(
                endpoint_id,
                ClientEndpointFocusTarget::Workspace(workspace_id),
                outcome,
            ),
            ClientNavigatorTarget::Pane {
                endpoint_id,
                pane_id,
            } => self.focus_or_activate(
                endpoint_id,
                ClientEndpointFocusTarget::Pane(pane_id),
                outcome,
            ),
        };
        if activated {
            if let Some(stamp) = stamp {
                match outcome.actions.get_mut(first) {
                    Some(ClientShellAction::Endpoint {
                        expected_generation,
                        ..
                    }) => *expected_generation = Some(stamp.generation),
                    Some(ClientShellAction::ActivateEndpoint { expected, .. }) => {
                        *expected = Some(stamp)
                    }
                    _ => {}
                }
            }
            self.overlay = None;
        }
        outcome.repaint = true;
    }

    pub(super) fn workspace_action_id(&self) -> Option<String> {
        if self.tree_selecting() {
            return self.tree.selected.as_ref().and_then(|id| match &id.target {
                ClientNavigatorTarget::Workspace {
                    endpoint_id,
                    workspace_id,
                } if id.current(self) && endpoint_id == &self.active_endpoint_id => {
                    Some(workspace_id.clone())
                }
                _ => None,
            });
        }
        self.navigate_workspace_id
            .as_ref()
            .filter(|target| {
                target.endpoint_id == self.active_endpoint_id
                    && self.navigation_target_valid(target)
            })
            .map(|target| target.workspace_id.clone())
            .or_else(|| {
                self.snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.focused_workspace_id.clone())
            })
    }

    /// Whether the paths of what is in front are those of this computer. A window started with
    /// `--remote` has one machine, which is another one, and doesn't know the saved ones.
    fn shows_this_computer(&self) -> bool {
        self.active_endpoint_id.is_local() && self.machine_events.is_some()
    }

    pub(super) fn open_new_workspace_overlay(&mut self) {
        let source_workspace_id = self.workspace_action_id();
        let cwd = self.snapshot.as_deref().and_then(|snapshot| {
            let workspace_id = source_workspace_id.as_deref()?;
            snapshot
                .workspaces
                .iter()
                .find(|workspace| workspace.workspace_id == workspace_id)
                .map(|workspace| workspace.new_workspace_cwd.clone())
        });
        let suggested_name = cwd
            .as_deref()
            .map(|cwd| {
                if self.shows_this_computer() {
                    crate::workspace::derive_label_from_cwd(std::path::Path::new(cwd))
                } else {
                    crate::place::name_on_another_machine(cwd)
                }
            })
            .unwrap_or_else(|| "workspace".to_owned());
        self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            origin: None,
            title: "new workspace",
            input: TextEditor::new(&suggested_name, true),
            target: ClientRenameTarget::NewWorkspace {
                source_workspace_id,
                cwd,
            },
        }));
    }

    pub(super) fn open_rename_workspace_overlay(&mut self) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(workspace_id) = self.workspace_action_id() else {
            return;
        };
        let Some(workspace) = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
        else {
            return;
        };
        let seen_group = self.seen_group(&workspace_id);
        self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            origin: None,
            title: "rename workspace",
            input: TextEditor::new(given_label(workspace.custom_label, &workspace.label), false),
            target: ClientRenameTarget::Workspace { workspace_id, seen_group },
        }));
    }

    pub(super) fn open_new_tab_overlay(&mut self) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(workspace_id) = (if self.tree_selecting() {
            self.workspace_action_id()
        } else {
            snapshot.focused_workspace_id.clone()
        }) else {
            return;
        };
        let default_name = (snapshot
            .tabs
            .iter()
            .filter(|tab| tab.workspace_id == workspace_id)
            .count()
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
    }

    pub(super) fn open_rename_tab_overlay(&mut self) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(tab_id) = snapshot.focused_tab_id.as_deref() else {
            return;
        };
        let Some(tab) = snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id) else {
            return;
        };
        self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            origin: None,
            title: "rename tab",
            input: TextEditor::new(given_label(tab.custom_label, &tab.label), false),
            target: ClientRenameTarget::Tab {
                tab_id: tab.tab_id.clone(),
            },
        }));
    }

    pub(super) fn open_rename_pane_overlay(&mut self) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(pane_id) = snapshot.focused_pane_id.as_deref() else {
            return;
        };
        let Some(pane) = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id) else {
            return;
        };
        self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            origin: None,
            title: "rename pane",
            input: TextEditor::new(
                pane.label.as_deref().unwrap_or_default(),
                pane.label.is_none(),
            ),
            target: ClientRenameTarget::Pane {
                pane_id: pane.pane_id.clone(),
            },
        }));
    }

    pub(super) fn insert_overlay_text(&mut self, text: &str) -> bool {
        if self.insert_machine_text(text)
            || self.insert_start_agent_text(text)
            || self.insert_worktree_overlay_text(text)
        {
            return true;
        }
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::CommandPalette(palette)) => {
                if palette.query.insert(text) {
                    palette.selected = 0;
                    palette.anchor = None;
                    self.navigator_frame.invalidate();
                }
                true
            }
            Some(ClientShellOverlay::Rename(rename)) => {
                if !rename.saving_agent() {
                    rename.input.insert(text);
                }
                true
            }
            Some(ClientShellOverlay::Help(help)) if help.search_focused => {
                if help.query.insert(text) {
                    help.scroll = 0;
                }
                true
            }
            Some(ClientShellOverlay::Navigator(navigator)) if navigator.search_focused => {
                if navigator.query.insert(text) {
                    self.navigator_frame.reset_selection();
                    navigator.filter = None;
                    navigator.selected = None;
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn route_overlay_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        use crossterm::event::KeyModifiers;

        if let Some(ClientShellOverlay::Inspection(view)) = self.overlay.as_mut() {
            view.copy_sent = None;
            match key.code {
                KeyCode::Esc => self.overlay = None,
                KeyCode::Enter if !view.about => self.overlay = None,
                KeyCode::Char('c') if view.about && key.modifiers.is_empty() => {
                    outcome.actions.push(ClientShellAction::ClipboardWrite(view.lines.join("\n").into_bytes()));
                }
                KeyCode::Up => view.scroll = view.scroll.saturating_sub(1),
                KeyCode::Down => view.scroll = view.scroll.saturating_add(1).min(view.max_scroll),
                KeyCode::PageUp => view.scroll = view.scroll.saturating_sub(10),
                KeyCode::PageDown => view.scroll = view.scroll.saturating_add(10).min(view.max_scroll),
                KeyCode::Home => view.scroll = 0,
                KeyCode::End if view.about => view.scroll = view.max_scroll,
                _ => {}
            }
            outcome.repaint = true;
            return;
        }
        if matches!(self.overlay, Some(ClientShellOverlay::CommandPalette(_))) {
            self.palette_key(key, outcome);
            return;
        }
        if matches!(self.overlay, Some(ClientShellOverlay::Machine(_))) {
            self.machine_box_key(key, outcome);
            return;
        }
        if matches!(self.overlay, Some(ClientShellOverlay::StartAgent(_))) {
            self.start_agent_key(key, outcome);
            return;
        }
        if matches!(self.overlay, Some(ClientShellOverlay::Onboarding)) {
            if matches!(
                key.code,
                KeyCode::Enter | KeyCode::Right | KeyCode::Char('l')
            ) {
                self.complete_onboarding(outcome);
            }
            return;
        }

        if matches!(self.overlay, Some(ClientShellOverlay::GlobalMenu(_))) {
            match key.code {
                KeyCode::Esc => {
                    self.overlay = None;
                    outcome.repaint = true;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.move_global_menu_selection(-1);
                    outcome.repaint = true;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.move_global_menu_selection(1);
                    outcome.repaint = true;
                }
                KeyCode::Enter => {
                    let highlighted = match self.overlay.as_ref() {
                        Some(ClientShellOverlay::GlobalMenu(menu)) => menu.highlighted,
                        _ => return,
                    };
                    self.activate_global_menu_item(highlighted, outcome);
                }
                _ => {}
            }
            return;
        }

        if self.route_settings_key(key, outcome) {
            return;
        }

        if matches!(self.overlay, Some(ClientShellOverlay::ContextMenu(_))) {
            match key.code {
                KeyCode::Esc => {
                    self.overlay = None;
                    outcome.repaint = true;
                }
                KeyCode::Up => {
                    self.move_context_menu_selection(-1);
                    outcome.repaint = true;
                }
                KeyCode::Down => {
                    self.move_context_menu_selection(1);
                    outcome.repaint = true;
                }
                KeyCode::Enter => {
                    let highlighted = match self.overlay.as_ref() {
                        Some(ClientShellOverlay::ContextMenu(menu)) => menu.highlighted,
                        _ => return,
                    };
                    self.activate_context_menu_item(highlighted, outcome);
                }
                _ => {}
            }
            return;
        }

        if self.route_worktree_overlay_key(key, outcome) {
            return;
        }
        if matches!(self.overlay, Some(ClientShellOverlay::Navigator(_))) {
            let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
            let search_focused = matches!(
                self.overlay,
                Some(ClientShellOverlay::Navigator(ClientNavigatorOverlay {
                    search_focused: true,
                    ..
                }))
            );
            if code == KeyCode::Esc {
                if search_focused {
                    if let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() {
                        self.navigator_frame.invalidate();
                        navigator.search_focused = false;
                    }
                } else {
                    self.overlay = None;
                }
                outcome.repaint = true;
                return;
            }
            if code == KeyCode::Enter {
                self.accept_navigator_selection(outcome);
                return;
            }
            if search_focused {
                if let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() {
                    if let Some(content_changed) = navigator.query.handle_key(key) {
                        if content_changed {
                            self.navigator_frame.reset_selection();
                            navigator.filter = None;
                            navigator.selected = None;
                        }
                        outcome.repaint = true;
                        return;
                    }
                }
                if code == KeyCode::Up
                    || code == KeyCode::Char('p') && modifiers == KeyModifiers::CONTROL
                {
                    self.move_navigator_selection(-1);
                    outcome.repaint = true;
                    return;
                }
                if code == KeyCode::Down
                    || code == KeyCode::Char('n') && modifiers == KeyModifiers::CONTROL
                {
                    self.move_navigator_selection(1);
                    outcome.repaint = true;
                    return;
                }
                return;
            }
            if code == KeyCode::Char(' ') && modifiers.is_empty() {
                if !self.sidebar_collapsed
                    && self.multi_endpoint_active()
                    && self.last_composed_size.is_some_and(|(cols, rows)| {
                        self.layout(cols, rows).sidebar.width > 1 && rows > 0
                    })
                {
                    if let Some(ClientNavigatorTarget::Machine { endpoint_id }) =
                        self.selected_navigator_target()
                    {
                        self.toggle_machine_section(&endpoint_id, outcome);
                        self.overlay = None;
                    }
                }
                return;
            }
            if matches!(code, KeyCode::Left | KeyCode::Right) && modifiers.is_empty() {
                self.move_navigator_workspace(code == KeyCode::Right);
                outcome.repaint = true;
                return;
            }
            if code == KeyCode::Backspace && modifiers.is_empty() {
                if let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() {
                    if navigator.filter.take().is_some() {
                        self.navigator_frame.reset_selection();
                        navigator.selected = None;
                    }
                }
                outcome.repaint = true;
                return;
            }
            if code == KeyCode::Home && modifiers.is_empty() {
                if let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() {
                    self.navigator_frame.reset_selection();
                    navigator.selected = None;
                    navigator.scroll = 0;
                }
                outcome.repaint = true;
                return;
            }
            if matches!(code, KeyCode::End | KeyCode::Char('G')) && modifiers.is_empty() {
                let last = self.overlay.as_ref().and_then(|overlay| match overlay {
                    ClientShellOverlay::Navigator(navigator) => render::client_navigator_rows(
                        &self.endpoints,
                        &self.active_endpoint_id,
                        navigator,
                    )
                    .last()
                    .map(|row| row.target.clone()),
                    _ => None,
                });
                if let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() {
                    self.navigator_frame.reselected();
                    navigator.selected = last;
                }
                outcome.repaint = true;
                return;
            }
            // Match the typed character so layouts where `/` needs Shift work
            // when the host reports it as a shifted key (report-all panes).
            // A shifted key needs the host's text or shifted alternate: bare
            // `CSI 47;2u` is Shift+/, which is not `/` on most layouts.
            let shifted_without_evidence = key.modifiers.contains(KeyModifiers::SHIFT)
                && key.generated_text.is_none()
                && key.shifted_codepoint.is_none();
            if !shifted_without_evidence && crate::input::keybind_help_text_char(key) == Some('/') {
                if let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() {
                    self.navigator_frame.invalidate();
                    navigator.search_focused = true;
                    navigator.filter = None;
                }
                outcome.repaint = true;
                return;
            }
            if matches!(code, KeyCode::Down | KeyCode::Char('j')) && modifiers.is_empty() {
                self.move_navigator_selection(1);
                outcome.repaint = true;
                return;
            }
            if matches!(code, KeyCode::Up | KeyCode::Char('k')) && modifiers.is_empty() {
                self.move_navigator_selection(-1);
                outcome.repaint = true;
                return;
            }
            if code == KeyCode::Char('d') && modifiers.contains(KeyModifiers::CONTROL) {
                self.move_navigator_selection(8);
                outcome.repaint = true;
                return;
            }
            if code == KeyCode::Char('u') && modifiers.contains(KeyModifiers::CONTROL) {
                self.move_navigator_selection(-8);
                outcome.repaint = true;
                return;
            }
            if let Some(filter) = match code {
                KeyCode::Char('b') if modifiers.is_empty() => Some(ClientNavigatorFilter::Blocked),
                KeyCode::Char('w') if modifiers.is_empty() => Some(ClientNavigatorFilter::Working),
                KeyCode::Char('i') if modifiers.is_empty() => Some(ClientNavigatorFilter::Idle),
                KeyCode::Char('d') if modifiers.is_empty() => Some(ClientNavigatorFilter::Done),
                _ => None,
            } {
                if let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() {
                    self.navigator_frame.reset_selection();
                    navigator.query.clear();
                    navigator.filter = Some(filter);
                    navigator.selected = None;
                }
                outcome.repaint = true;
                return;
            }
            if code == KeyCode::Char('a') && modifiers.is_empty() {
                if let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() {
                    self.navigator_frame.reset_selection();
                    navigator.query.clear();
                    navigator.filter = None;
                    navigator.selected = None;
                }
                outcome.repaint = true;
                return;
            }
            return;
        }

        if matches!(self.overlay, Some(ClientShellOverlay::Help(_))) {
            let text_character = crate::input::keybind_help_text_char(key);
            let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
            let search_focused = matches!(
                self.overlay,
                Some(ClientShellOverlay::Help(ClientHelpOverlay {
                    search_focused: true,
                    ..
                }))
            );
            if search_focused {
                if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
                    if let Some(content_changed) = help.query.handle_key(key) {
                        if content_changed {
                            help.scroll = 0;
                        }
                        outcome.repaint = true;
                        return;
                    }
                }
                match code {
                    KeyCode::Esc => {
                        if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
                            help.search_focused = false;
                            help.query.clear();
                            help.scroll = 0;
                        }
                    }
                    KeyCode::Enter => self.overlay = None,
                    KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::PageUp
                    | KeyCode::PageDown
                    | KeyCode::Char('n' | 'p')
                        if !matches!(code, KeyCode::Char(_))
                            || modifiers == KeyModifiers::CONTROL =>
                    {
                        let delta = match code {
                            KeyCode::Up | KeyCode::Char('p') => -1,
                            KeyCode::Down | KeyCode::Char('n') => 1,
                            KeyCode::PageUp => -8,
                            KeyCode::PageDown => 8,
                            _ => unreachable!(),
                        };
                        if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
                            help.scroll = help
                                .scroll
                                .saturating_add_signed(delta)
                                .min(self.hits.help_max_scroll);
                        }
                    }
                    _ => {}
                }
                outcome.repaint = true;
                return;
            }

            match code {
                KeyCode::Esc | KeyCode::Enter => self.overlay = None,
                KeyCode::Home => {
                    if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
                        help.scroll = 0;
                    }
                }
                KeyCode::End => {
                    if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
                        help.scroll = self.hits.help_max_scroll;
                    }
                }
                KeyCode::Up
                | KeyCode::Char('k')
                | KeyCode::Down
                | KeyCode::Char('j')
                | KeyCode::PageUp
                | KeyCode::PageDown => {
                    let delta = match code {
                        KeyCode::Up | KeyCode::Char('k') => -1,
                        KeyCode::Down | KeyCode::Char('j') => 1,
                        KeyCode::PageUp => -8,
                        KeyCode::PageDown => 8,
                        _ => unreachable!(),
                    };
                    if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
                        help.scroll = help
                            .scroll
                            .saturating_add_signed(delta)
                            .min(self.hits.help_max_scroll);
                    }
                }
                _ if text_character == Some('/') => {
                    if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
                        help.search_focused = true;
                        help.scroll = 0;
                    }
                }
                _ if text_character == Some('?') => self.overlay = None,
                _ => {}
            }
            outcome.repaint = true;
            return;
        }

        if matches!(self.overlay, Some(ClientShellOverlay::ConfirmClose(_))) {
            let lines = match key.code {
                KeyCode::Up | KeyCode::Char('k') => -1,
                KeyCode::Down | KeyCode::Char('j') => 1,
                KeyCode::PageUp => -8,
                KeyCode::PageDown => 8,
                _ => 0,
            };
            if lines != 0 {
                outcome.repaint |= self.scroll_close_question(lines);
            } else if key.code == KeyCode::Enter {
                self.accept_close_confirmation(outcome);
            } else if key.code == KeyCode::Esc {
                let from_tree = matches!(&self.overlay,Some(ClientShellOverlay::ConfirmClose(p)) if matches!(p.origin.as_ref(),Some(ActionOrigin::Tree(_))));
                let ends_agent = matches!(&self.overlay, Some(ClientShellOverlay::ConfirmClose(p)) if p.end_agent.is_some());
                self.overlay = None;
                if from_tree {
                    self.mode = self.copy_or_terminal_mode();
                    self.navigate_workspace_id = None;
                } else if !ends_agent && self.mode != ClientShellMode::Prefix {
                    self.mode = ClientShellMode::Navigate;
                    self.navigate_workspace_id = self.focused_navigation_target();
                    self.reveal_navigation_workspace = true;
                }
                outcome.repaint = true;
            }
            return;
        }

        let Some(ClientShellOverlay::Rename(rename)) = self.overlay.as_mut() else {
            return;
        };
        if key.code == KeyCode::Enter {
            self.save_rename_overlay(outcome);
            return;
        }
        if key.code == KeyCode::Esc {
            self.overlay = None;
            outcome.repaint = true;
            return;
        }
        if rename.saving_agent() {
            return;
        }
        if key
            .generated_text
            .as_deref()
            .is_some_and(|text| !text.is_empty())
        {
            outcome.repaint |= rename.input.handle_key(key).is_some();
            return;
        }
        if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
            rename.input.clear();
            outcome.repaint = true;
            return;
        }
        if key.code == KeyCode::Backspace && key.modifiers.contains(KeyModifiers::SUPER) {
            rename.input.clear();
            outcome.repaint = true;
            return;
        }
        if rename.input.handle_key(key).is_some() {
            outcome.repaint = true;
        }
    }

    pub(super) fn reject_dialog_origin(
        &mut self,
        origin: Option<&ActionOrigin>,
        reason: &'static str,
    ) {
        if matches!(origin, Some(ActionOrigin::Palette(_))) {
            self.recover_palette(reason);
        } else {
            self.overlay = None;
            self.receive_endpoint_unavailable(reason.into());
        }
    }
    pub(super) fn save_rename_overlay(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::Rename(rename)) = self.overlay.take() else {
            return;
        };
        if matches!(rename.target, ClientRenameTarget::Agent(_)) {
            self.submit_agent_rename(rename, outcome);
            return;
        }
        if rename.origin.as_ref().is_some_and(|o| !o.current(self)) {
            self.reject_dialog_origin(
                rename.origin.as_ref(),
                "Target changed; select the command again",
            );
            outcome.repaint = true;
            return;
        }
        let trimmed = rename.input.trim();
        if matches!(rename.target, ClientRenameTarget::NewWorkspace { .. }) && trimmed.is_empty() {
            self.overlay = Some(ClientShellOverlay::Rename(rename));
            outcome.repaint = true;
            return;
        }
        let method = match rename.target {
            ClientRenameTarget::Agent(_) => unreachable!("handled above"),
            ClientRenameTarget::NewWorkspace {
                source_workspace_id,
                cwd,
            } => Some(crate::api::schema::Method::WorkspaceCreate(
                crate::api::schema::WorkspaceCreateParams {
                    source_workspace_id,
                    cwd,
                    focus: true,
                    label: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                    env: Default::default(),
                },
            )),
            ClientRenameTarget::Workspace { workspace_id, seen_group } => (!trimmed.is_empty()).then(|| {
                crate::api::schema::Method::WorkspaceRename(
                    crate::api::schema::WorkspaceRenameParams {
                        workspace_id,
                        label: trimmed.to_owned(),
                        seen_group,
                    },
                )
            }),
            ClientRenameTarget::NewTab {
                workspace_id,
                default_name,
            } => Some(crate::api::schema::Method::TabCreate(
                crate::api::schema::TabCreateParams {
                    workspace_id: Some(workspace_id),
                    cwd: None,
                    focus: true,
                    label: (!trimmed.is_empty() && trimmed != default_name)
                        .then(|| trimmed.to_owned()),
                    env: Default::default(),
                },
            )),
            ClientRenameTarget::Tab { tab_id } => (!trimmed.is_empty()).then(|| {
                crate::api::schema::Method::TabRename(crate::api::schema::TabRenameParams {
                    tab_id,
                    label: trimmed.to_owned(),
                })
            }),
            ClientRenameTarget::Pane { pane_id } => Some(crate::api::schema::Method::PaneRename(
                crate::api::schema::PaneRenameParams {
                    pane_id,
                    label: Some(trimmed.to_owned()),
                },
            )),
        };
        if let Some(method) = method {
            let start = outcome.actions.len();
            self.push_endpoint_method(method, outcome);
            if let Some(row) = rename.origin {
                self.qualify_presented_request(row, outcome, start);
            }
        }
        outcome.repaint = true;
    }

    pub(super) fn request_workspace_close(
        &mut self,
        workspace_id: String,
        close_group: Option<bool>,
        outcome: &mut ClientShellInput,
    ) {
        let home = (self.active_endpoint_id.clone(), workspace_id.clone());
        let is_joined = self.space_of(&home).is_some_and(|space| space.parts.len() > 1);
        if is_joined && close_group != Some(true) {
            // By machine the heading stands for what runs there.
            let scope = match self.groups_by_workspace() {
                true => CloseScope::Space(home),
                false => CloseScope::Machine(home),
            };
            self.request_space_close(scope, outcome);
            return;
        }
        if self.config.confirm_close {
            self.open_close_confirmation(workspace_id, None, close_group);
            return;
        }
        let close_group = close_group.unwrap_or_else(|| {
            self.snapshot.as_deref().is_some_and(|snapshot| {
                snapshot.workspaces.iter().any(|workspace| {
                    workspace.workspace_id == workspace_id
                        && super::sidebar::workspace_close_is_group(snapshot, workspace)
                })
            })
        });
        self.push_endpoint_method(
            crate::api::schema::Method::WorkspaceClose(crate::api::schema::WorkspaceCloseParams {
                workspace_id,
                close_group,
            }),
            outcome,
        );
    }

    pub(super) fn request_pane_close(&mut self, pane_id: String, outcome: &mut ClientShellInput) {
        if self.cannot_close(&CloseScope::Pane((self.active_endpoint_id.clone(), pane_id.clone()))) {
            outcome.repaint = true;
            return;
        }
        let target = self.snapshot.as_deref().and_then(|snapshot| {
            let pane = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id)?;
            let tab = snapshot
                .tabs
                .iter()
                .find(|tab| tab.tab_id == pane.tab_id && tab.workspace_id == pane.workspace_id)?;
            (self.config.confirm_close
                && !snapshot
                    .panes
                    .iter()
                    .any(|other| other.tab_id == tab.tab_id && other.pane_id != pane_id)
                && !snapshot.tabs.iter().any(|other| {
                    other.workspace_id == tab.workspace_id && other.tab_id != tab.tab_id
                }))
            .then(|| (tab.workspace_id.clone(), tab.tab_id.clone()))
        });
        if let Some((workspace_id, tab_id)) = target {
            if self.open_close_confirmation(workspace_id, Some(tab_id), None) {
                // What goes out closes the pane, so the question is about that.
                let scope = CloseScope::Pane((self.active_endpoint_id.clone(), pane_id.clone()));
                let told = match &self.overlay {
                    Some(ClientShellOverlay::ConfirmClose(confirm)) => match confirm.list {
                        Some(_) => self.told_in_full(scope, &confirm.title, &confirm.detail),
                        None => self.told_about(scope, &confirm.title, &confirm.detail),
                    },
                    _ => (None, None),
                };
                if let Some(ClientShellOverlay::ConfirmClose(confirm)) = self.overlay.as_mut() {
                    (confirm.asked, confirm.list) = told;
                    if let Some(target) = confirm.tab_target.as_mut() {
                        target.pane_id = Some(pane_id);
                    }
                }
                outcome.repaint = true;
                return;
            }
        } else if self.ask_when_more_ends(&pane_id, outcome) {
            return;
        }
        self.push_endpoint_method(
            crate::api::schema::Method::PaneClose(crate::api::schema::PaneTarget { pane_id }),
            outcome,
        );
    }

    pub(super) fn request_tab_close(&mut self, tab_id: String, outcome: &mut ClientShellInput) {
        if self.cannot_close(&CloseScope::Tab((self.active_endpoint_id.clone(), tab_id.clone()), Keep::Nothing)) {
            outcome.repaint = true;
            return;
        }
        let at = self.endpoints.iter().position(|one| one.endpoint_id == self.active_endpoint_id);
        // A tab whose programs one sees elsewhere is in no bar.
        let empty = space_tabs::empty_tabs(&self.endpoints);
        let is_seen = |tab: &str| at.is_none_or(|at| !empty.contains(&(at, tab.to_owned())));
        let workspace_id = self.snapshot.as_deref().and_then(|snapshot| {
            let target = snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id)?;
            let mut others = snapshot.tabs.iter().filter(|tab| tab.tab_id != tab_id);
            (self.config.confirm_close
                && !others.any(|tab| tab.workspace_id == target.workspace_id && is_seen(&tab.tab_id)))
            .then(|| target.workspace_id.clone())
        });
        if let Some(workspace_id) = workspace_id {
            if self.open_close_confirmation(workspace_id, Some(tab_id.clone()), None) {
                outcome.repaint = true;
                return;
            }
        } else if self.ask_when_more_ends(&tab_id, outcome) {
            return;
        }
        self.push_endpoint_method(
            crate::api::schema::Method::TabClose(crate::api::schema::TabTarget { tab_id }),
            outcome,
        );
    }

    /// What ends with these panes, for the question before it. `None` when nobody wants questions.
    pub(super) fn ends_with(&self, panes: Vec<String>) -> Option<String> {
        let endpoints = self.endpoints.iter();
        let active = &self.active_endpoint_id;
        let facts = endpoints.filter(|one| one.endpoint_id == *active).find_map(|one| one.facts.as_deref());
        let snapshot = self.snapshot.as_deref().filter(|_| self.config.confirm_close)?;
        let far = self.far_helpers_that_end(&panes);
        let here = families::ends_too(snapshot, facts, panes);
        let lines: Vec<String> = here.into_iter().chain(far).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// The machine and the id of every pane here, or of the program that it shows.
    pub(super) fn real_panes(&self, panes: &[String]) -> HashSet<(usize, String)> {
        let at = |machine: &ClientEndpointId| self.endpoints.iter().position(|e| e.endpoint_id == *machine);
        let Some(own) = at(&self.active_endpoint_id) else {
            return HashSet::new();
        };
        let look = self.look_to_show();
        let sources = look.sources();
        let here = look.at(&self.active_endpoint_id);
        let shown = apollo_layout::shown_panes(&sources);
        let is_place = |pane: &str| {
            let mut all = here.into_iter().flat_map(|here| sources[here].layout.panes());
            all.any(|(_, _, id, one)| id == pane && one.shows().is_some())
        };
        let real = panes.iter().filter_map(|pane| {
            let mut seen = shown.iter().filter(|(_, (at, place))| Some(*at) == here && place == pane);
            match seen.next() {
                Some(((there, real), _)) => Some((at(look.machine(*there))?, real.clone())),
                // Nobody knows what it shows, and nothing there ends.
                None if is_place(pane) => None,
                None => Some((own, pane.clone())),
            }
        });
        real.collect()
    }

    /// What ends on other machines with these panes, a line for each that is not done.
    fn far_helpers_that_end(&self, panes: &[String]) -> Vec<String> {
        const MOST: usize = 3;
        let here = self.endpoints.iter().position(|e| e.endpoint_id == self.active_endpoint_id);
        let helpers = self.helpers_of(&mut self.real_panes(panes));
        let mut lines = Vec::new();
        for (at, helper, _) in helpers.iter().filter(|(at, ..)| Some(*at) != here) {
            let endpoint = &self.endpoints[*at];
            let facts = endpoint.facts.as_deref();
            let agents = endpoint.snapshot.iter().flat_map(|snapshot| &snapshot.agents);
            let far = facts.into_iter().flat_map(|facts| &facts.from_far).map(|far| &far.agent);
            let Some(agent) = agents.chain(far).find(|agent| agent.pane_id == *helper) else {
                continue;
            };
            if !matches!(agent.agent_status, crate::api::schema::AgentStatus::Working | crate::api::schema::AgentStatus::Blocked) {
                continue;
            }
            let (name, label) = (tree::short_name(facts, agent), &endpoint.label);
            lines.push(match endpoint.reach() {
                ClientEndpointStatus::Online => format!("{name} on {label} is not done and ends too."),
                _ => format!("{name} ends when {label} is back."),
            });
        }
        if lines.len() > MOST + 1 {
            let more = lines.len() - MOST;
            lines.truncate(MOST);
            lines.push(format!("{more} more on other machines end too."));
        }
        lines
    }

    fn panes_where(&self, is_in: impl Fn(&crate::protocol::ClientShellPane) -> bool) -> Vec<String> {
        let panes = self.snapshot.iter().flat_map(|snapshot| &snapshot.panes);
        panes.filter(|pane| is_in(pane)).map(|pane| pane.pane_id.clone()).collect()
    }

    /// Closing a pane or a tab asks when agents that were started there are not done.
    fn ask_when_more_ends(&mut self, id: &str, outcome: &mut ClientShellInput) -> bool {
        let panes = self.panes_where(|pane| pane.pane_id == id || pane.tab_id == id);
        let Some(first) = panes.first().cloned() else {
            return false;
        };
        let pane_id = (first == id).then_some(first.clone());
        // One with programs of several machines says what it takes along.
        let home = (self.active_endpoint_id.clone(), id.to_owned());
        let scope = match &pane_id {
            Some(_) => CloseScope::Pane(home),
            None => CloseScope::Tab(home, Keep::Nothing),
        };
        let plan = self.close_plan(&scope).ok().filter(|_| self.config.confirm_close);
        let says_more = plan.is_some_and(|plan| plan.surprises || (pane_id.is_none() && plan.needs_list));
        let asks = (self.ends_with(panes).is_some() || says_more)
            && self.open_part_confirmation(&first, pane_id);
        outcome.repaint |= asks;
        asks
    }

    /// Asks before a pane or tab close that was not the first key after the
    /// prefix: it may be text typed after a forgotten Esc. The last pane or tab
    /// of a workspace keeps the workspace question of the usual close path.
    pub(super) fn confirm_stray_close(&mut self, binding: &crate::input::KeybindMatch) -> bool {
        use crate::input::{KeybindAction, KeybindMatch};
        let closes_pane = match binding {
            KeybindMatch::Action(KeybindAction::ClosePane) if self.peeked().is_some() => return false,
            KeybindMatch::Action(KeybindAction::ClosePane) => true,
            KeybindMatch::Action(KeybindAction::CloseTab) => false,
            _ => return false,
        };
        // A close for a pane that is gone already does nothing, so there is nothing to ask.
        if !self.config.confirm_close || self.close_is_late() {
            return false;
        }
        let Some(snapshot) = self.snapshot.as_deref() else {
            return false;
        };
        let Some(tab) = snapshot
            .tabs
            .iter()
            .find(|tab| Some(&tab.tab_id) == snapshot.focused_tab_id.as_ref())
        else {
            return false;
        };
        let panes = snapshot
            .panes
            .iter()
            .filter(|pane| pane.tab_id == tab.tab_id)
            .count();
        let only_tab = !snapshot
            .tabs
            .iter()
            .any(|other| other.workspace_id == tab.workspace_id && other.tab_id != tab.tab_id);
        if only_tab && (!closes_pane || panes <= 1) {
            return false;
        }
        let Some(focused) = snapshot.focused_pane_id.clone() else {
            return false;
        };
        let pane_id = closes_pane.then(|| focused.clone());
        self.open_part_confirmation(&focused, pane_id)
    }

    /// The question before `pane_id` closes, or else the whole tab that has the pane `inside`.
    fn open_part_confirmation(&mut self, inside: &str, pane_id: Option<String>) -> bool {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return false;
        };
        let pane = snapshot.panes.iter().find(|pane| pane.pane_id == inside);
        let tab = pane.and_then(|pane| {
            let mut tabs = snapshot.tabs.iter();
            tabs.find(|tab| tab.tab_id == pane.tab_id)
        });
        let Some(tab) = tab else {
            return false;
        };
        let Some(workspace) = self.navigation_target(&self.active_endpoint_id, &tab.workspace_id)
        else {
            return false;
        };
        let is_focused = pane_id.is_some() && pane_id == snapshot.focused_pane_id;
        let panes = self.panes_where(|pane| pane.tab_id == tab.tab_id);
        let scope = match (&pane_id, panes.len()) {
            (Some(_), _) if is_focused => "the focused pane".to_owned(),
            (Some(_), _) | (None, 1) => "1 pane".to_owned(),
            (None, panes) => format!("{panes} panes"),
        };
        let title = if pane_id.is_some() { "Close pane?" } else { "Close tab?" };
        let closing = pane_id.clone().map_or(panes, |pane| vec![pane]);
        let here = self.active_endpoint_id.clone();
        let what = match &pane_id {
            Some(pane) => CloseScope::Pane((here, pane.clone())),
            None => CloseScope::Tab((here, tab.tab_id.clone()), Keep::Nothing),
        };
        let (asked, list) = self.told_about(what, title, &format!("tab {}", tab.label));
        let ends_too = self.ends_with(closing);
        self.overlay = Some(ClientShellOverlay::ConfirmClose(
            ClientConfirmCloseOverlay {
                origin: None,
                workspace_id: tab.workspace_id.clone(),
                close_group: false,
                title: title.to_owned(),
                detail: format!("tab {} — {scope}", tab.label),
                tab_target: Some(ClientTabCloseConfirmation {
                    pane_id,
                    tab_id: tab.tab_id.clone(),
                    workspace,
                }),
                detach_close_params: None,
                end_agent: None,
                ends_too,
                space: None,
                list,
                asked,
            },
        ));
        true
    }

    /// What a question about this says: for the answer, and as a list when a short line is not enough.
    pub(super) fn told_about(
        &self,
        scope: CloseScope,
        title: &str,
        about: &str,
    ) -> (Option<Box<Asked>>, Option<Box<CloseQuestion>>) {
        let (asked, list) = self.told_in_full(scope, title, about);
        (asked, list.filter(|list| list.plan.needs_list))
    }

    fn told_in_full(
        &self,
        scope: CloseScope,
        title: &str,
        about: &str,
    ) -> (Option<Box<Asked>>, Option<Box<CloseQuestion>>) {
        let Ok(plan) = self.close_plan(&scope) else {
            return (None, None);
        };
        let asked = Some(Box::new((scope.clone(), plan.said.clone())));
        (asked, Some(Box::new(CloseQuestion::new(scope, title.to_owned(), about.to_owned(), plan))))
    }

    fn panes_of(&self, confirm: &ClientConfirmCloseOverlay) -> Vec<String> {
        match (&confirm.end_agent, &confirm.tab_target) {
            (Some(agent), _) => vec![agent.clone()],
            (None, Some(ClientTabCloseConfirmation { pane_id: Some(pane), .. })) => vec![pane.clone()],
            (None, Some(target)) => self.panes_where(|pane| pane.tab_id == target.tab_id),
            (None, None) => self.panes_where(|pane| pane.workspace_id == confirm.workspace_id),
        }
    }

    /// Says so when nothing of this can close now.
    pub(super) fn cannot_close(&mut self, scope: &CloseScope) -> bool {
        match self.close_plan(scope) {
            Err(no @ (NoPlan::Away(_) | NoPlan::Unnamed)) => {
                let why = self.why_no_plan(&no);
                self.say_not_done("Nothing was closed", &why);
                true
            }
            _ => false,
        }
    }

    /// Asks once more about what this request closes.
    pub(super) fn ask_close_again(&mut self, method: &crate::api::schema::Method) -> bool {
        use crate::api::schema::Method;
        let (tab, pane) = match method {
            Method::PaneClose(target) => (None, Some(target.pane_id.clone())),
            Method::TabClose(target) => (Some(&target.tab_id), None),
            Method::TabDetachClose(params) if params.close_group => {
                let workspace = self.workspace_of_tab(&params.tab_id);
                let Some(workspace) = workspace else { return false };
                self.open_confirm_detach_close_overlay(workspace, params.clone());
                return self.overlay.is_some();
            }
            Method::TabDetachClose(params) => return self.ask_to_keep_agents(params.clone()),
            Method::WorkspaceClose(params) => {
                return self.open_close_confirmation(params.workspace_id.clone(), None, Some(params.close_group));
            }
            _ => return false,
        };
        let inside = self.panes_where(|one| pane.as_ref() == Some(&one.pane_id) || tab == Some(&one.tab_id));
        inside.first().is_some_and(|inside| self.open_part_confirmation(inside, pane))
    }

    fn workspace_of_tab(&self, tab: &str) -> Option<String> {
        let mut tabs = self.snapshot.as_deref()?.tabs.iter();
        tabs.find(|one| one.tab_id == tab).map(|one| one.workspace_id.clone())
    }

    /// The question before a tab closes whose agents go on, when it takes programs of several machines.
    pub(super) fn ask_to_keep_agents(&mut self, params: crate::api::schema::TabDetachCloseParams) -> bool {
        let keep = if params.all_panes { Keep::All } else { Keep::Agents };
        let scope = CloseScope::Tab((self.active_endpoint_id.clone(), params.tab_id.clone()), keep);
        let Some(workspace_id) = self.workspace_of_tab(&params.tab_id) else { return false };
        let tabs = self.snapshot.iter().flat_map(|snapshot| &snapshot.tabs);
        let name = tabs.filter(|tab| tab.tab_id == params.tab_id).map(|tab| tab.label.clone()).collect::<String>();
        let title = "Close tab (keep agents)?";
        let (asked, list) = self.told_about(scope, title, &format!("tab {name}"));
        let Some(list) = list else { return false };
        self.overlay = Some(ClientShellOverlay::ConfirmClose(ClientConfirmCloseOverlay {
            origin: None,
            workspace_id,
            close_group: false,
            tab_target: None,
            detach_close_params: Some(params),
            end_agent: None,
            ends_too: None,
            title: title.to_owned(),
            detail: format!("tab {name}"),
            space: None,
            list: Some(list),
            asked,
        }));
        true
    }

    /// Whether the person saw all that this question names.
    fn is_read(&self) -> bool {
        let Some(ClientShellOverlay::ConfirmClose(confirm)) = &self.overlay else { return true };
        confirm.space.as_ref().or(confirm.list.as_ref()).is_none_or(|list| list.is_read())
    }

    /// Whether there is a list that moves.
    pub(super) fn scroll_close_question(&mut self, lines: isize) -> bool {
        let Some(ClientShellOverlay::ConfirmClose(confirm)) = &mut self.overlay else { return false };
        let Some(list) = confirm.space.as_mut().or(confirm.list.as_mut()) else { return false };
        list.scroll_by(lines);
        true
    }

    pub(super) fn accept_close_confirmation(&mut self, outcome: &mut ClientShellInput) {
        if !self.is_read() {
            outcome.repaint = true;
            self.scroll_close_question(8);
            return;
        }
        let Some(ClientShellOverlay::ConfirmClose(confirm)) = self.overlay.take() else {
            return;
        };
        outcome.repaint = true;
        if confirm.origin.as_ref().is_some_and(|r| !r.current(self)) {
            self.receive_endpoint_unavailable("Close target changed".into());
            return;
        }
        if let Some(question) = confirm.space {
            self.accept_space_close(*question);
            self.set_worktree_origin(confirm.origin);
            return;
        }
        if let Some(asked) = &confirm.asked {
            let (scope, said) = &**asked;
            // A worktree can have been added to the group meanwhile.
            let scope = &match scope {
                CloseScope::Workspaces(machine, _, keep) if confirm.close_group => {
                    CloseScope::Workspaces(machine.clone(), self.group_of(machine, &confirm.workspace_id), *keep)
                }
                scope => scope.clone(),
            };
            match self.close_plan(scope) {
                Ok(plan) if plan.said == *said => {}
                Err(no @ (NoPlan::Away(_) | NoPlan::Unnamed)) => {
                    let why = self.why_no_plan(&no);
                    self.say_not_done("Nothing was closed", &why);
                    return;
                }
                // The checks below say that it is gone.
                Err(NoPlan::Gone | NoPlan::Older) => {}
                // The person did not say yes to this.
                Ok(_) => {
                    let scope = scope.clone();
                    let panes = self.panes_of(&confirm);
                    let mut confirm = confirm;
                    let about = confirm.list.as_ref().map_or(confirm.detail.clone(), |list| list.about.clone());
                    // Now with every name: the short question had only a number.
                    (confirm.asked, confirm.list) = self.told_in_full(scope, &confirm.title, &about);
                    if let Some(list) = &mut confirm.list {
                        list.again = true;
                    }
                    confirm.ends_too = self.ends_with(panes).or(confirm.ends_too);
                    self.overlay = Some(ClientShellOverlay::ConfirmClose(confirm));
                    self.say_not_done("Nothing was closed yet", "Something changed there. Look again.");
                    return;
                }
            }
        }
        let method = if let Some(target) = confirm.end_agent {
            crate::api::schema::Method::AgentStop(crate::api::schema::AgentTarget { target })
        } else if let Some(mut params) = confirm.detach_close_params {
            if !self.snapshot.as_deref().is_some_and(|snapshot| {
                snapshot.tabs.iter().any(|tab| {
                    tab.tab_id == params.tab_id && tab.workspace_id == confirm.workspace_id
                })
            }) {
                self.receive_endpoint_unavailable(
                    "Close target changed; try closing it again".into(),
                );
                return;
            }
            params.close_group |= confirm.close_group;
            crate::api::schema::Method::TabDetachClose(params)
        } else if let Some(target) = confirm.tab_target {
            if target.workspace.endpoint_id != self.active_endpoint_id
                || !self.navigation_target_valid(&target.workspace)
                || !self.snapshot.as_deref().is_some_and(|snapshot| {
                    snapshot.tabs.iter().any(|tab| {
                        tab.tab_id == target.tab_id
                            && tab.workspace_id == target.workspace.workspace_id
                    })
                })
                || target.pane_id.as_ref().is_some_and(|pane_id| {
                    !self.snapshot.as_deref().is_some_and(|snapshot| {
                        snapshot.panes.iter().any(|pane| {
                            pane.pane_id == *pane_id
                                && pane.tab_id == target.tab_id
                                && pane.workspace_id == target.workspace.workspace_id
                        })
                    })
                })
            {
                self.receive_endpoint_unavailable(
                    "Close target changed; try closing it again".into(),
                );
                return;
            }
            if let Some(pane_id) = target.pane_id {
                crate::api::schema::Method::PaneClose(crate::api::schema::PaneTarget { pane_id })
            } else {
                crate::api::schema::Method::TabClose(crate::api::schema::TabTarget {
                    tab_id: target.tab_id,
                })
            }
        } else {
            crate::api::schema::Method::WorkspaceClose(crate::api::schema::WorkspaceCloseParams {
                workspace_id: confirm.workspace_id,
                close_group: confirm.close_group,
            })
        };
        // There was no layout for a list when it was asked, and now there is one.
        let scope = self.close_scope_of(&self.active_endpoint_id, &method).filter(|_| confirm.asked.is_none());
        if scope.is_some_and(|scope| self.close_plan(&scope).is_ok()) {
            self.ask_close_again(&method);
            self.say_not_done("Nothing was closed yet", "Something changed there. Look again.");
            return;
        }
        let start = outcome.actions.len();
        self.push_endpoint_method(method, outcome);
        if let Some(asked) = confirm.asked {
            self.approve(&outcome.actions[start..], &asked);
        }
        if let Some(row) = confirm.origin {
            self.qualify_presented_request(row, outcome, start);
        }
    }

    pub(super) fn open_confirm_close_overlay(&mut self, workspace_id: String) {
        self.open_close_confirmation(workspace_id, None, None);
    }

    pub(super) fn open_confirm_detach_close_overlay(
        &mut self,
        workspace_id: String,
        params: crate::api::schema::TabDetachCloseParams,
    ) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some((_, detail)) =
            Self::close_confirmation_summary(snapshot, &workspace_id, Some(true))
        else {
            return;
        };
        let title = "Close worktree group (keep agents)?";
        let group = self.group_of(&self.active_endpoint_id, &workspace_id);
        let keep = if params.all_panes { Keep::All } else { Keep::Agents };
        let scope = CloseScope::Workspaces(self.active_endpoint_id.clone(), group, keep);
        if self.cannot_close(&scope) {
            return;
        }
        let (asked, list) = self.told_about(scope, title, &detail);
        self.overlay = Some(ClientShellOverlay::ConfirmClose(
            ClientConfirmCloseOverlay {
                origin: None,
                workspace_id,
                close_group: true,
                tab_target: None,
                detach_close_params: Some(params),
                end_agent: None,
                ends_too: None,
                space: None,
                list,
                asked,
                title: title.to_owned(),
                detail,
            },
        ));
    }

    fn close_confirmation_summary(
        snapshot: &ClientShellSnapshot,
        workspace_id: &str,
        close_group: Option<bool>,
    ) -> Option<(bool, String)> {
        let workspace = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)?;
        let group_key = workspace
            .worktree
            .as_ref()
            .filter(|_| {
                close_group.unwrap_or_else(|| {
                    super::sidebar::workspace_close_is_group(snapshot, workspace)
                })
            })
            .map(|worktree| worktree.key.as_str());
        let group = group_key
            .map(|key| {
                snapshot
                    .workspaces
                    .iter()
                    .filter(|member| {
                        member
                            .worktree
                            .as_ref()
                            .is_some_and(|worktree| worktree.key == key)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| vec![workspace]);
        let closes_group = group.len() > 1;
        let pane_count = group
            .iter()
            .map(|member| {
                snapshot
                    .panes
                    .iter()
                    .filter(|pane| pane.workspace_id == member.workspace_id)
                    .count()
            })
            .sum::<usize>();
        let panes = if pane_count == 1 {
            "1 pane".to_owned()
        } else {
            format!("{pane_count} panes")
        };
        let scope = if closes_group {
            format!("{} workspaces, {panes}", group.len())
        } else {
            panes
        };
        Some((closes_group, format!("{} — {scope}", workspace.label)))
    }

    fn open_close_confirmation(
        &mut self,
        workspace_id: String,
        tab_id: Option<String>,
        close_group: Option<bool>,
    ) -> bool {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return false;
        };
        let Some((closes_group, detail)) =
            Self::close_confirmation_summary(snapshot, &workspace_id, close_group)
        else {
            return false;
        };
        let group = closes_group.then(|| {
            let mut workspaces = snapshot.workspaces.iter();
            let first = workspaces.find(|one| one.workspace_id == workspace_id);
            first.and_then(|one| one.worktree.as_ref()).map(|worktree| worktree.key.clone())
        });
        let group = group.flatten();
        let closes = |id: &str| {
            let mut workspaces = snapshot.workspaces.iter();
            let one = workspaces.find(|one| one.workspace_id == id);
            let key = one.and_then(|one| one.worktree.as_ref()).map(|worktree| &worktree.key);
            id == workspace_id || (group.is_some() && key == group.as_ref())
        };
        let closing = self.panes_where(|pane| closes(&pane.workspace_id));
        let ends_too = self.ends_with(closing.clone());
        // Keep parent-group tab closes on the existing server confirmation path.
        if tab_id.is_some() && closes_group {
            return false;
        }
        let home = (self.active_endpoint_id.clone(), workspace_id.clone());
        let is_joined = self.space_of(&home).is_some_and(|space| space.parts.len() > 1);
        let tabs = snapshot.tabs.iter().filter(|tab| tab.workspace_id == workspace_id);
        // Then its workspace stays: it has more on other machines, or programs that one sees elsewhere.
        let stays = tab_id.is_some() && (is_joined || tabs.count() > 1);
        let tab_target = if let Some(tab_id) = tab_id {
            let Some(workspace) = self.navigation_target(&self.active_endpoint_id, &workspace_id)
            else {
                return false;
            };
            Some(ClientTabCloseConfirmation {
                tab_id,
                workspace,
                pane_id: None,
            })
        } else {
            None
        };
        let title = if closes_group {
            "Close worktree group?"
        } else if stays {
            "Close tab?"
        } else {
            "Close workspace?"
        };
        let here = self.active_endpoint_id.clone();
        let scope = match &tab_target {
            Some(target) => CloseScope::Tab((here, target.tab_id.clone()), Keep::Nothing),
            None if closes_group => {
                let group = self.group_of(&here, &workspace_id);
                CloseScope::Workspaces(here, group, Keep::Nothing)
            }
            None => CloseScope::Workspaces(here, vec![workspace_id.clone()], Keep::Nothing),
        };
        // Nobody can say yes to what has no list.
        if tab_target.is_none() && self.cannot_close(&scope) {
            return false;
        }
        // The last one of a part: its workspace goes on elsewhere, so a number of panes says too little.
        let (asked, list) = match stays {
            true => self.told_in_full(scope, title, &detail),
            false => self.told_about(scope, title, &detail),
        };
        self.overlay = Some(ClientShellOverlay::ConfirmClose(
            ClientConfirmCloseOverlay {
                origin: None,
                workspace_id,
                close_group: closes_group,
                tab_target,
                detach_close_params: None,
                end_agent: None,
                ends_too,
                space: None,
                list,
                asked,
                title: title.to_owned(),
                detail,
            },
        ));
        true
    }
}
