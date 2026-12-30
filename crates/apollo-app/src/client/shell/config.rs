use super::*;

pub(super) fn merged_config_diagnostic(
    local: Option<&str>,
    endpoint: Option<&str>,
) -> Option<String> {
    match (local, endpoint) {
        (Some(local), Some(endpoint)) => Some(match endpoint.strip_suffix(local) {
            // What is wrong with the saved layout stands before the same mistakes.
            Some(before) if before.is_empty() || before.ends_with('\n') => {
                format!("{before}client + endpoint: {local}")
            }
            _ => format!("client: {local}\nendpoint: {endpoint}"),
        }),
        (Some(local), None) => Some(local.to_owned()),
        (None, Some(endpoint)) => Some(endpoint.to_owned()),
        (None, None) => None,
    }
}

impl ClientShellState {
    pub(super) fn refresh_host_palette(&mut self) -> bool {
        let effective = crate::app::client_palette_for_appearance(
            &self.config.theme_runtime,
            self.host_appearance,
            &self.host_theme,
        );
        let preview = if let Some(ClientShellOverlay::Settings(settings)) = self.overlay.as_mut() {
            settings
                .original_theme_name
                .clone_from(&self.config.theme_runtime.manual_name);
            settings.original_palette = effective.clone();
            settings.theme_preview.as_deref()
        } else {
            None
        };
        let palette = if let Some(name) = preview {
            self.config.theme_name = name.to_owned();
            crate::app::client_palette_for_theme(&self.config.theme_runtime, name, &self.host_theme)
        } else {
            effective
        };
        if self.config.palette == palette {
            return false;
        }
        self.config.palette = palette;
        true
    }

    pub(super) fn set_local_config_diagnostic(&mut self, diagnostic: Option<String>) {
        self.local_config_diagnostic = diagnostic;
        self.config_diagnostic = merged_config_diagnostic(
            self.local_config_diagnostic.as_deref(),
            self.visible_endpoint_config_diagnostic(
                self.snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.config_diagnostic.as_deref()),
            ),
        );
    }

    pub(super) fn visible_endpoint_config_diagnostic<'a>(
        &self,
        endpoint: Option<&'a str>,
    ) -> Option<&'a str> {
        endpoint.filter(|&summary| {
            self.active_endpoint_id != ClientEndpointId::Local
                || self.config.apollo_only_endpoint_diagnostic.as_deref() != Some(summary)
        })
    }

    /// Shared by keyboard and drag; the caller persists on keypress or drag release.
    pub(super) fn set_manual_sidebar_width(
        &mut self,
        width: u16,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let (min, max) = crate::config::validated_sidebar_bounds(
            self.config.sidebar_min_width,
            self.config.sidebar_max_width,
        )
        .unwrap_or((18, 36));
        let width = width.clamp(min, max);
        if self.sidebar_width == width {
            return false;
        }
        self.sidebar_width = width;
        self.sidebar_width_manual = true;
        self.invalidate_pane_surface();
        outcome.repaint = true;
        outcome.resize = true;
        true
    }

    pub(super) fn toggle_agent_sort(&mut self, outcome: &mut ClientShellInput) {
        let sort = match self.config.agent_panel_sort {
            crate::config::AgentPanelSortConfig::Spaces => {
                crate::config::AgentPanelSortConfig::Priority
            }
            crate::config::AgentPanelSortConfig::Priority => {
                crate::config::AgentPanelSortConfig::Spaces
            }
        };
        self.config.agent_panel_sort = sort;
        self.agent_panel_sort_manual = true;
        self.agent_scroll = 0;
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
    }

    /// The compact and mobile layouts do not draw these controls. Do not rely
    /// on mouse hit targets: keyboard controls also work with mouse capture off.
    pub(super) fn keyboard_display_control(
        &mut self,
        code: KeyCode,
        outcome: &mut ClientShellInput,
    ) {
        let (Some((cols, rows)), Some(snapshot)) =
            (self.last_composed_size, self.snapshot.as_ref())
        else {
            return;
        };
        if self.sidebar_collapsed || cols <= self.config.mobile_width_threshold || rows == 0 {
            return;
        }
        if code == KeyCode::F(6) {
            if snapshot.agent_view_label.is_none() {
                self.toggle_agent_sort(outcome);
            }
            return;
        }
        let drawn = self.layout(cols, rows).sidebar.width;
        if code == KeyCode::Home {
            if self.sidebar_width_manual {
                self.sidebar_width = self.config.sidebar_width;
                self.sidebar_width_manual = false;
                if self.layout(cols, rows).sidebar.width != drawn {
                    self.invalidate_pane_surface();
                    outcome.resize = true;
                    outcome.repaint = true;
                }
                self.persist_chrome_preferences(outcome);
            }
            return;
        }
        let Some(width) = self.adjusted_sidebar_width(code, cols, drawn) else {
            return;
        };
        if self.set_manual_sidebar_width(width, outcome) {
            self.persist_chrome_preferences(outcome);
        }
    }

    pub(super) fn adjusted_sidebar_width(
        &self,
        code: KeyCode,
        cols: u16,
        drawn: u16,
    ) -> Option<u16> {
        let (min, max) = crate::config::validated_sidebar_bounds(
            self.config.sidebar_min_width,
            self.config.sidebar_max_width,
        )
        .unwrap_or((18, 36));
        let width = match code {
            KeyCode::Left if drawn > min => drawn - 1,
            KeyCode::Right if drawn < max.min(cols.saturating_sub(1)) => drawn + 1,
            _ => return None,
        };
        Some(width)
    }

    pub(super) fn persist_chrome_preferences(&mut self, outcome: &mut ClientShellInput) {
        let Some(path) = self.config.preferences_path.as_deref() else {
            return;
        };
        let mut collapsed_groups = self.collapsed_groups.iter().cloned().collect::<Vec<_>>();
        collapsed_groups.sort();
        let mut remote_collapsed_groups = self
            .remote_collapsed_groups
            .iter()
            .filter_map(|(endpoint_id, groups)| {
                let ClientEndpointId::Ssh(profile_id) = endpoint_id else {
                    return None;
                };
                let mut collapsed_groups = groups.iter().cloned().collect::<Vec<_>>();
                collapsed_groups.sort();
                (!collapsed_groups.is_empty()).then(|| preferences::ClientRemoteCollapsedGroups {
                    profile_id: profile_id.to_string(),
                    collapsed_groups,
                })
            })
            .collect::<Vec<_>>();
        remote_collapsed_groups.sort_by(|left, right| left.profile_id.cmp(&right.profile_id));
        let preferences = preferences::ClientChromePreferences {
            sidebar_width: self.sidebar_width_manual.then_some(self.sidebar_width),
            sidebar_section_split: self
                .sidebar_section_split_manual
                .then_some(self.sidebar_section_split),
            sidebar_collapsed: self
                .sidebar_collapsed_manual
                .then_some(self.sidebar_collapsed),
            agent_panel_sort: self
                .agent_panel_sort_manual
                .then_some(self.config.agent_panel_sort),
            collapsed_groups,
            remote_collapsed_groups,
        };
        if let Err(error) = preferences::store(path, preferences) {
            self.set_endpoint_error(error);
            outcome.repaint = true;
        }
    }

    /// Store changed sidebar memory outside rendering; keep dirty on failure so retries persist.
    pub(super) fn flush_sidebar_memory(&mut self) -> Result<(), String> {
        if !self.config.apollo_ui || !self.sidebar_memory.is_dirty() {
            return Ok(());
        }
        let Some(path) = self.config.preferences_path.as_deref() else {
            return Ok(());
        };
        self.sidebar_memory.store(path)?;
        self.sidebar_memory.clear_dirty();
        Ok(())
    }

    /// Store changed sidebar memory. Call from input/event handlers, never from rendering.
    pub(super) fn persist_sidebar_memory(&mut self, outcome: &mut ClientShellInput) {
        if let Err(error) = self.flush_sidebar_memory() {
            self.set_endpoint_error(error);
            outcome.repaint = true;
        }
    }

    pub(crate) fn reload_client_config(&mut self) {
        self.apply_reloaded_client_config(crate::config::load_live_config_with_apollo_banner());
    }

    /// Apply one live load. `apollo_banner` was computed from the same text
    /// the load parsed, so suppression never follows a later file.
    pub(crate) fn apply_reloaded_client_config(
        &mut self,
        (loaded, apollo_banner): (
            Result<crate::config::LoadedConfig, Vec<String>>,
            Option<String>,
        ),
    ) {
        self.config
            .set_apollo_only_endpoint_diagnostic(apollo_banner);
        match loaded {
            Ok(loaded) => {
                let agent_panel_sort = self.config.agent_panel_sort;
                let diagnostics = self.config.apply_live_config(
                    &loaded.config,
                    &loaded.diagnostics,
                    &loaded.invalid_sections,
                );
                self.refresh_host_palette();
                if !self.sidebar_width_manual {
                    self.sidebar_width = self.config.sidebar_width;
                }
                if self.agent_panel_sort_manual {
                    self.config.agent_panel_sort = agent_panel_sort;
                }
                self.set_local_config_diagnostic(self.config.local_config_diagnostic(&diagnostics));
                if let Some(snapshot) = self.snapshot.as_deref() {
                    let profile = snapshot.server_keybindings_toml.clone();
                    let commands = snapshot.commands.clone();
                    if let Err(err) = self
                        .config
                        .apply_snapshot_keybindings(profile.as_deref(), &commands)
                    {
                        self.set_endpoint_error(err);
                    }
                }
            }
            Err(diagnostics) => {
                self.set_local_config_diagnostic(self.config.local_config_diagnostic(&diagnostics));
            }
        }
        self.reconcile_input_source();
    }
}

impl ClientShellConfig {
    pub(crate) fn from_config(config: &Config) -> Self {
        Self::from_config_for(config, crate::brand::IS_APOLLO)
    }

    /// `apollo` is whether this is the apollo bin: only apollo applies
    /// `[apollo.ui]`, so the stock apollo bin always draws the stock bar.
    pub(crate) fn from_config_for(config: &Config, apollo: bool) -> Self {
        let stock_ui = crate::config::ApolloUiConfig::default();
        let apollo_ui = if apollo { &config.apollo.ui } else { &stock_ui };
        let theme_runtime = crate::app::client_theme_runtime_from_config(config);
        Self {
            sidebar_right: apollo
                && apollo_ui.sidebar_side != crate::config::SidebarSideConfig::Left,
            sidebar_width: config.ui.sidebar_width,
            sidebar_min_width: config.ui.sidebar_min_width,
            sidebar_max_width: config.ui.sidebar_max_width,
            sidebar_start_collapsed: config.ui.sidebar_start_collapsed,
            sidebar_collapsed_mode: config.ui.sidebar_collapsed_mode,
            mobile_width_threshold: config.ui.mobile_width_threshold,
            tab_bar_position: config.ui.tab_bar_position,
            hide_tab_bar_when_single_tab: config.ui.hide_tab_bar_when_single_tab,
            spaces: config.ui.sidebar.spaces.clone(),
            agents: config.ui.sidebar.agents.clone(),
            agent_panel_sort: config.ui.agent_panel_sort,
            status_indicators: config.ui.status_indicators,
            sound_enabled: config.ui.sound.enabled,
            toast_delivery: config.ui.toast.delivery,
            toast_delay_seconds: config.ui.toast.delay_seconds,
            toast_position: config.ui.toast.apollo.position,
            copy_on_select: config.ui.copy_on_select,
            clipboard_toast_enabled: config.ui.toast.clipboard.enabled,
            clipboard_toast_position: config.ui.toast.clipboard.position,
            theme_name: theme_runtime.manual_name.clone(),
            theme_runtime,
            palette: crate::app::client_palette_from_config(config),
            keybinds: config
                .live_keybinds_with_diagnostics()
                .map(|(keybinds, _diagnostics)| keybinds)
                .unwrap_or_else(|_diagnostics| LiveKeybindConfig {
                    prefix: config.prefix_keys(),
                    keybinds: config.keybinds(),
                }),
            local_keys: config.keys.clone(),
            keybinding_source: ClientShellKeybindingSource::Local,
            prompt_new_tab_name: config.ui.prompt_new_tab_name,
            prompt_new_workspace_name: config.ui.prompt_new_workspace_name,
            confirm_close: config.ui.confirm_close,
            mouse_capture: config.ui.mouse_capture,
            mouse_scroll_lines: config.ui.mouse_scroll_lines(),
            right_click_passthrough_modifiers: config.ui.right_click_passthrough_modifiers(),
            redraw_on_focus_gained: config.ui.redraw_on_focus_gained,
            switch_ascii_input_source_in_prefix: config
                .experimental
                .switch_ascii_input_source_in_prefix,
            local_config_path: crate::config::config_path(),
            preferences_path: None,
            preferences: preferences::ClientChromePreferences::default(),
            startup_config_diagnostic: None,
            update_channel: config.update.channel.as_str(),
            startup_onboarding: false,
            apollo_banner_local_process: false,
            apollo_only_endpoint_diagnostic: None,
            tab_look: super::tab_look::TabLook::for_client(apollo_ui, apollo),
            pills: super::pills::PillBar::from_ui(apollo_ui),
            apollo_ui: apollo,
            path_links: apollo_ui.link_detect == crate::config::LinkDetectConfig::UrlsAndPaths,
            rename_combo: apollo_ui.effective_rename_combo(),
            palette_combo: apollo_ui.effective_palette_combo(),
            sidebar_icons: super::render::sidebar::SidebarIcons::from_config(
                &apollo_ui.sidebar_icons,
            ),
        }
    }

    /// Remote clients cannot verify the local endpoint’s config.
    pub(crate) fn with_apollo_banner_check(
        mut self,
        local_process: bool,
        apollo_banner: Option<String>,
    ) -> Self {
        self.apollo_banner_local_process = local_process;
        self.set_apollo_only_endpoint_diagnostic(apollo_banner);
        self
    }

    pub(super) fn set_apollo_only_endpoint_diagnostic(&mut self, banner: Option<String>) {
        self.apollo_only_endpoint_diagnostic =
            banner.filter(|_| crate::brand::IS_APOLLO && self.apollo_banner_local_process);
    }

    pub(crate) fn with_startup_config_diagnostic(mut self, diagnostic: Option<String>) -> Self {
        self.startup_config_diagnostic = diagnostic;
        self
    }

    pub(crate) fn with_startup_onboarding(mut self, show: bool) -> Self {
        self.startup_onboarding = show;
        self
    }

    pub(crate) fn with_keybinding_source(mut self, source: ClientShellKeybindingSource) -> Self {
        self.keybinding_source = source;
        self.keybinds.keybinds.custom_commands.clear();
        self
    }

    pub(crate) fn uses_endpoint_keybindings(&self) -> bool {
        self.keybinding_source == ClientShellKeybindingSource::Endpoint
    }

    pub(super) fn local_config_diagnostic(&self, diagnostics: &[String]) -> Option<String> {
        if self.uses_endpoint_keybindings() {
            crate::config::config_diagnostic_summary_without_keybindings(diagnostics)
        } else {
            crate::config::config_diagnostic_summary(diagnostics)
        }
    }

    pub(crate) fn with_local_endpoint(self, socket_path: &std::path::Path) -> Self {
        // The socket of an engine has another folder each time.
        let session = crate::engine::folder()
            .filter(|folder| socket_path.starts_with(folder))
            .map(|_| crate::server::socket_paths::session_socket_path());
        self.with_preferences_path(preferences::path_for_local_endpoint(
            session.as_deref().unwrap_or(socket_path),
        ))
    }

    pub(crate) fn with_process_endpoint_preferences(self, socket_path: &std::path::Path) -> Self {
        self.with_endpoint_preferences(
            socket_path,
            std::env::var(crate::remote::REMOTE_PREFERENCES_ENV_VAR)
                .ok()
                .as_deref(),
        )
    }

    pub(crate) fn with_endpoint_preferences(
        self,
        socket_path: &std::path::Path,
        remote_identity: Option<&str>,
    ) -> Self {
        let identity = remote_identity
            .and_then(|value| serde_json::from_str::<(String, String)>(value).ok())
            .filter(|(target, session)| !target.is_empty() && !session.is_empty());
        match identity {
            Some((target, session)) => {
                self.with_preferences_path(preferences::path_for_remote_endpoint(&target, &session))
            }
            None => self.with_local_endpoint(socket_path),
        }
    }

    pub(crate) fn command_help(&self) -> Vec<crate::input::KeybindHelpGroup> {
        use std::borrow::Cow;
        let keys = &self.keybinds.keybinds;
        let mut groups = Vec::<crate::input::KeybindHelpGroup>::new();
        let mut add = |group, keys: String, label: Cow<'static, str>| {
            let index = groups
                .iter()
                .position(|(g, _)| *g == group)
                .unwrap_or_else(|| {
                    groups.push((group, Vec::new()));
                    groups.len() - 1
                });
            groups[index].1.push((
                if keys.is_empty() {
                    "unset".into()
                } else {
                    keys
                },
                label,
            ));
        };
        add(
            "Global",
            crate::config::format_prefix_combos(&self.keybinds.prefix),
            crate::input::CONTROL_MODE_HELP.into(),
        );
        for spec in crate::input::COMMANDS {
            let shown = self.catalog_keys(spec.action, (spec.bindings)(keys));
            let label = crate::input::with_any_time(&shown, spec.label.into());
            add(spec.group, shown, label);
        }
        for spec in crate::input::INDEXED {
            let shown = crate::input::indexed_label(&self.effective_indexed_bindings(spec));
            let label = format!("{} 1-9", spec.label).into();
            let label = crate::input::with_any_time(&shown, label);
            add(spec.group, shown, label);
        }
        for spec in crate::input::APOLLO_COMMANDS {
            add(
                spec.group,
                self.apollo_command_key(spec.action, spec.key),
                format!("{} ({})", spec.label, spec.context).into(),
            );
        }
        for command in &keys.custom_commands {
            if let Some(shown) = self.effective_custom_keys(command) {
                let label = command
                    .description
                    .clone()
                    .unwrap_or_else(|| "custom command".into())
                    .into();
                let label = crate::input::with_any_time(&shown, label);
                add("Custom", shown, label);
            }
        }
        groups.push(crate::input::navigation_help(keys));
        groups
    }

    fn catalog_binding_match(
        &self,
        prefix: bool,
        combo: crate::config::KeyCombo,
    ) -> Option<crate::input::KeybindMatch> {
        let key = crate::input::TerminalKey::new(combo.0, combo.1);
        if prefix {
            if self.palette_combo == Some(combo) {
                return None;
            }
            crate::input::resolve_prefix_binding(&self.keybinds.keybinds, &key)
        } else {
            crate::input::resolve_direct_binding(&self.keybinds.keybinds, &key)
        }
    }

    pub(crate) fn effective_indexed_bindings(
        &self,
        spec: &crate::input::IndexedSpec,
    ) -> Vec<crate::config::IndexedKeybind> {
        (spec.bindings)(&self.keybinds.keybinds)
            .iter()
            .filter(|binding| {
                let combo = binding.trigger.combo();
                let key = crate::input::TerminalKey::new(combo.0, combo.1);
                let Some(index) = binding.matched_index(&key) else { return false; };
                matches!(self.catalog_binding_match(binding.trigger.is_prefix(), combo), Some(crate::input::KeybindMatch::Action(action)) if action == (spec.action)(index))
            })
            .cloned()
            .collect()
    }

    pub(super) fn effective_custom_keys(
        &self,
        command: &crate::config::CustomCommandKeybind,
    ) -> Option<String> {
        let effective = command.bindings.bindings.iter().filter(|binding| {
            matches!(self.catalog_binding_match(binding.trigger.is_prefix(), binding.trigger.combo()), Some(crate::input::KeybindMatch::Command(c)) if c.command == command.command && c.action == command.action)
        }).map(|binding| binding.label.as_str()).collect::<Vec<_>>();
        (!effective.is_empty()).then(|| effective.join(" / "))
    }

    pub(crate) fn catalog_keys(
        &self,
        action: crate::input::KeybindAction,
        bindings: &crate::config::ActionKeybinds,
    ) -> String {
        let mut labels = bindings
            .bindings
            .iter()
            .filter(|b| !(b.trigger.is_prefix() && Some(b.trigger.combo()) == self.palette_combo))
            .map(|b| b.label.clone())
            .collect::<Vec<_>>();
        for arrow in [KeyCode::Left, KeyCode::Right] {
            if self.tab_arrow_fallback(arrow) == Some(action)
                && !self.prefix_occupied(arrow, crossterm::event::KeyModifiers::NONE)
                && self.rename_combo != Some((arrow, crossterm::event::KeyModifiers::NONE))
            {
                labels.push(
                    if arrow == KeyCode::Left {
                        "prefix+left"
                    } else {
                        "prefix+right"
                    }
                    .into(),
                );
            }
        }
        labels.join(" / ")
    }

    /// The key that runs `action` in control mode, as screens show it.
    pub(super) fn control_key(
        &self,
        action: crate::input::KeybindAction,
        bindings: &crate::config::ActionKeybinds,
    ) -> Option<String> {
        self.catalog_keys(action, bindings)
            .split(" / ")
            .find_map(|key| key.strip_prefix("prefix+"))
            .map(str::to_owned)
    }

    fn prefix_occupied(&self, code: KeyCode, mods: crossterm::event::KeyModifiers) -> bool {
        let key = crate::input::TerminalKey::new(code, mods);
        code == KeyCode::Esc
            || self.keybinds.matches_prefix(&key)
            || self
                .palette_combo
                .is_some_and(|c| crate::config::terminal_key_matches_combo(&key, c))
            || crate::input::resolve_prefix_binding(&self.keybinds.keybinds, &key).is_some()
    }

    pub(crate) fn apollo_command_key(
        &self,
        action: crate::input::ApolloCommand,
        key: &str,
    ) -> String {
        if action == crate::input::ApolloCommand::Palette {
            return self
                .palette_combo
                .map(|c| format!("prefix+{}", crate::config::format_key_combo(c)))
                .unwrap_or_default();
        }
        if action == crate::input::ApolloCommand::RenameAgent {
            return self
                .rename_combo
                .filter(|&(c, m)| !self.prefix_occupied(c, m))
                .map(|c| format!("prefix+{}", crate::config::format_key_combo(c)))
                .unwrap_or_default();
        }
        key.split(" / ")
            .filter(|key| {
                !crate::config::apollo_prefix_combo(key).is_some_and(|(c, m)| {
                    self.prefix_occupied(c, m) || Some((c, m)) == self.rename_combo
                })
            })
            .collect::<Vec<_>>()
            .join(" / ")
    }

    pub(super) fn tab_arrow_fallback(&self, arrow: KeyCode) -> Option<crate::input::KeybindAction> {
        use crate::input::KeybindAction;
        let keys = &self.keybinds.keybinds;
        let (bindings, original, action) = match arrow {
            KeyCode::Left => (&keys.previous_tab, 'p', KeybindAction::PreviousTab),
            KeyCode::Right => (&keys.next_tab, 'n', KeybindAction::NextTab),
            _ => return None,
        };
        let [binding] = bindings.bindings.as_slice() else {
            return None;
        };
        (binding.trigger.is_prefix()
            && binding.trigger.combo()
                == (
                    KeyCode::Char(original),
                    crossterm::event::KeyModifiers::NONE,
                ))
            .then_some(action)
    }

    pub(super) fn with_preferences_path(mut self, path: std::path::PathBuf) -> Self {
        self.preferences = preferences::load(&path).unwrap_or_default();
        self.preferences_path = Some(path);
        self
    }

    pub(super) fn apply_snapshot_keybindings(
        &mut self,
        profile: Option<&str>,
        commands: &[crate::protocol::ClientShellCommand],
    ) -> Result<(), String> {
        let mut keybinds = match self.keybinding_source {
            ClientShellKeybindingSource::Endpoint => crate::config::keybindings_from_profile_toml(
                profile.ok_or("endpoint did not publish its keybindings")?,
            )?,
            ClientShellKeybindingSource::RemoteLocal => return Ok(()),
            ClientShellKeybindingSource::Local => {
                let mut config = crate::config::Config {
                    keys: self.local_keys.clone(),
                    ..Default::default()
                };
                config.keys.command = commands
                    .iter()
                    .filter_map(|command| {
                        let action_type = match command.action {
                            crate::protocol::ClientShellCommandAction::Shell => {
                                crate::config::CommandKeybindType::Shell
                            }
                            crate::protocol::ClientShellCommandAction::Pane => {
                                crate::config::CommandKeybindType::Pane
                            }
                            crate::protocol::ClientShellCommandAction::Popup => {
                                crate::config::CommandKeybindType::Popup
                            }
                            crate::protocol::ClientShellCommandAction::PluginAction => {
                                crate::config::CommandKeybindType::PluginAction
                            }
                            crate::protocol::ClientShellCommandAction::Unknown => return None,
                        };
                        Some(crate::config::CommandKeybindConfig {
                            key: if command.binding_labels.len() == 1 {
                                crate::config::BindingConfig::One(command.binding_labels[0].clone())
                            } else {
                                crate::config::BindingConfig::Many(command.binding_labels.clone())
                            },
                            // The client never executes this field; preserve the opaque endpoint ID
                            // through the shared config collision resolver.
                            command: command.command_id.clone(),
                            action_type,
                            description: command.description.clone(),
                            width: None,
                            height: None,
                        })
                    })
                    .collect();
                config
                    .live_keybinds_with_diagnostics()
                    .map(|(keybinds, _diagnostics)| keybinds)
                    .map_err(|diagnostics| diagnostics.join("; "))?
            }
        };
        if self.keybinding_source == ClientShellKeybindingSource::Endpoint {
            for command in commands {
                let Ok(action) = command.action.try_into() else {
                    continue;
                };
                keybinds
                    .keybinds
                    .custom_commands
                    .push(crate::config::CustomCommandKeybind {
                        bindings: crate::config::ActionKeybinds::from_labels(
                            &command.binding_labels,
                        )?,
                        label: command.binding_label.clone(),
                        command: command.command_id.clone(),
                        action,
                        description: command.description.clone(),
                        width: None,
                        height: None,
                    });
            }
        }
        self.keybinds = keybinds;
        Ok(())
    }

    pub(super) fn apply_live_config(
        &mut self,
        config: &Config,
        load_diagnostics: &[String],
        invalid_sections: &[String],
    ) -> Vec<String> {
        let mut diagnostics = load_diagnostics.to_vec();
        let invalid_section =
            |section: &str| invalid_sections.iter().any(|invalid| invalid == section);

        if !invalid_section("update") {
            self.update_channel = config.update.channel.as_str();
        }
        if !invalid_section("keys")
            && self.keybinding_source != ClientShellKeybindingSource::Endpoint
        {
            match config.live_keybinds_with_diagnostics() {
                Ok((mut keybinds, keybind_diagnostics)) => {
                    self.local_keys = config.keys.clone();
                    if self.keybinding_source == ClientShellKeybindingSource::RemoteLocal {
                        keybinds.keybinds.custom_commands.clear();
                    }
                    self.keybinds = keybinds;
                    diagnostics.extend(keybind_diagnostics);
                }
                Err(keybind_diagnostics) => diagnostics.extend(
                    keybind_diagnostics
                        .into_iter()
                        .map(|diagnostic| format!("{diagnostic}; kept current keybinds")),
                ),
            }
        }

        if !invalid_section("ui") {
            if let Some(diagnostic) = config.invalid_sidebar_bounds_diagnostic() {
                diagnostics.push(format!("{diagnostic}; keeping previous [ui] settings"));
            } else {
                let ui = &config.ui;
                diagnostics.extend(ui.sound.diagnostics());
                self.sidebar_width = ui.sidebar_width;
                self.sidebar_min_width = ui.sidebar_min_width;
                self.sidebar_max_width = ui.sidebar_max_width;
                self.sidebar_collapsed_mode = ui.sidebar_collapsed_mode;
                self.mobile_width_threshold = ui.mobile_width_threshold;
                self.tab_bar_position = ui.tab_bar_position;
                self.hide_tab_bar_when_single_tab = ui.hide_tab_bar_when_single_tab;
                self.spaces = ui.sidebar.spaces.clone();
                self.agents = ui.sidebar.agents.clone();
                self.agent_panel_sort = ui.agent_panel_sort;
                self.status_indicators = ui.status_indicators;
                self.sound_enabled = ui.sound.enabled;
                self.toast_delivery = ui.toast.delivery;
                self.toast_delay_seconds = ui.toast.delay_seconds;
                self.toast_position = ui.toast.apollo.position;
                self.copy_on_select = ui.copy_on_select;
                self.clipboard_toast_enabled = ui.toast.clipboard.enabled;
                self.clipboard_toast_position = ui.toast.clipboard.position;
                self.prompt_new_tab_name = ui.prompt_new_tab_name;
                self.prompt_new_workspace_name = ui.prompt_new_workspace_name;
                self.confirm_close = ui.confirm_close;
                self.mouse_capture = ui.mouse_capture;
                self.mouse_scroll_lines = ui.mouse_scroll_lines();
                self.right_click_passthrough_modifiers = ui.right_click_passthrough_modifiers();
                self.redraw_on_focus_gained = ui.redraw_on_focus_gained;
            }
        }

        if !invalid_section("theme") {
            self.theme_runtime = crate::app::client_theme_runtime_from_config(config);
            self.theme_name = self.theme_runtime.manual_name.clone();
            self.palette = crate::app::client_palette_from_config(config);
        }
        if self.apollo_ui && !invalid_section("apollo") {
            self.rename_combo = config.apollo.ui.effective_rename_combo();
            self.palette_combo = config.apollo.ui.effective_palette_combo();
            self.path_links =
                config.apollo.ui.link_detect == crate::config::LinkDetectConfig::UrlsAndPaths;
            self.sidebar_icons =
                super::render::sidebar::SidebarIcons::from_config(&config.apollo.ui.sidebar_icons);
            self.sidebar_right =
                config.apollo.ui.sidebar_side != crate::config::SidebarSideConfig::Left;
            let titles = self.tab_look.titles.take();
            self.tab_look = super::tab_look::TabLook::for_client(&config.apollo.ui, true);
            self.tab_look.titles = titles;
            self.pills = super::pills::PillBar::from_ui(&config.apollo.ui);
        }
        if !invalid_section("experimental") {
            self.switch_ascii_input_source_in_prefix =
                config.experimental.switch_ascii_input_source_in_prefix;
        }

        diagnostics
    }

    pub(super) fn layout(
        &self,
        cols: u16,
        rows: u16,
        sidebar_collapsed: bool,
        tab_count: usize,
        sidebar_width: u16,
    ) -> ClientShellLayout {
        if cols <= self.mobile_width_threshold {
            let header_height = rows.min(2);
            return ClientShellLayout {
                sidebar: Rect::default(),
                tab_bar: Rect::default(),
                mobile_header: Rect::new(0, 0, cols, header_height),
                pane_surface: Rect::new(0, header_height, cols, rows.saturating_sub(header_height)),
            };
        }

        let sidebar_width = if sidebar_collapsed {
            match self.sidebar_collapsed_mode {
                SidebarCollapsedModeConfig::Compact => 4,
                SidebarCollapsedModeConfig::Hidden => 0,
            }
        } else {
            let (min, max) = crate::config::validated_sidebar_bounds(
                self.sidebar_min_width,
                self.sidebar_max_width,
            )
            .unwrap_or((18, 36));
            sidebar_width.clamp(min, max)
        }
        .min(cols.saturating_sub(1));
        let main_width = cols - sidebar_width;
        let (sidebar_x, main_x) = if self.sidebar_right {
            (main_width, 0)
        } else {
            (0, sidebar_width)
        };
        let main = Rect::new(main_x, 0, main_width, rows);
        let show_tab_bar = rows > 1 && !(self.hide_tab_bar_when_single_tab && tab_count == 1);
        let tab_height = u16::from(show_tab_bar);
        let (tab_bar, pane_surface) = match self.tab_bar_position {
            TabBarPositionConfig::Top => (
                Rect::new(main.x, 0, main.width, tab_height),
                Rect::new(
                    main.x,
                    tab_height,
                    main.width,
                    rows.saturating_sub(tab_height),
                ),
            ),
            TabBarPositionConfig::Bottom => (
                Rect::new(
                    main.x,
                    rows.saturating_sub(tab_height),
                    main.width,
                    tab_height,
                ),
                Rect::new(main.x, 0, main.width, rows.saturating_sub(tab_height)),
            ),
        };

        ClientShellLayout {
            sidebar: Rect::new(sidebar_x, 0, sidebar_width, rows),
            tab_bar,
            mobile_header: Rect::default(),
            pane_surface,
        }
    }

    pub(crate) fn initial_surface_size(&self, cols: u16, rows: u16) -> ClientSurfaceSize {
        let sidebar_collapsed = self
            .preferences
            .sidebar_collapsed
            .unwrap_or(self.sidebar_start_collapsed);
        let (min_width, max_width) =
            crate::config::validated_sidebar_bounds(self.sidebar_min_width, self.sidebar_max_width)
                .unwrap_or((18, 36));
        let sidebar_width = self
            .preferences
            .sidebar_width
            .unwrap_or(self.sidebar_width)
            .clamp(min_width, max_width);
        let surface = self
            .layout(cols, rows, sidebar_collapsed, 0, sidebar_width)
            .pane_surface;
        ClientSurfaceSize {
            cols: surface.width.max(1),
            rows: surface.height.max(1),
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    #[test]
    fn live_reload_applies_client_owned_sections() {
        let mut shell = ClientShellConfig::from_config(&Config::default());
        let mut next = Config::default();
        next.ui.sidebar_width = 31;
        next.ui.tab_bar_position = TabBarPositionConfig::Bottom;
        next.ui.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
        next.ui.status_indicators = crate::config::StatusIndicatorStyle::Symbols;
        next.ui.sidebar.agents = toml::from_str("rows = [[{ token = 'machine', rules = [{ equals = 'Local', bold = true }] }]]\nrow_gap = 2").unwrap();
        next.keys.prefix = crate::config::BindingConfig::one("ctrl+a");

        let diagnostics = shell.apply_live_config(&next, &[], &[]);

        assert!(diagnostics.is_empty());
        assert_eq!(shell.sidebar_width, 31);
        assert_eq!(shell.tab_bar_position, TabBarPositionConfig::Bottom);
        assert_eq!(
            shell.agent_panel_sort,
            crate::config::AgentPanelSortConfig::Priority
        );
        assert_eq!(
            shell.status_indicators,
            crate::config::StatusIndicatorStyle::Symbols
        );
        assert_eq!(shell.agents.row_gap, 2);
        assert_eq!(
            shell.agents.rows[0][0]
                .style_for_value("Local")
                .unwrap()
                .bold,
            Some(true)
        );
        let previous = shell.agents.clone();
        shell.apply_live_config(
            &Config::default(),
            &[],
            &["ui".to_owned(), "keys".to_owned()],
        );
        assert_eq!(shell.agents, previous);
        assert_eq!(
            shell.keybinds.prefix,
            vec![(KeyCode::Char('a'), KeyModifiers::CONTROL)]
        );
    }

    #[test]
    fn startup_and_reload_set_tab_look() {
        let defaults = ClientShellConfig::from_config(&Config::default());
        assert_eq!(
            defaults.tab_look,
            super::super::tab_look::TabLook::for_client(
                &Config::default().apollo.ui,
                crate::brand::IS_APOLLO
            )
        );

        let mut apollo = Config::default();
        apollo.apollo.ui.tab_label = Some("{number}:{name}".into());
        apollo.apollo.ui.tab_separator = String::new();
        apollo.apollo.ui.tab_style.active.bg = Some("blue".into());
        let startup = ClientShellConfig::from_config_for(&apollo, true);
        assert_eq!(
            startup.tab_look,
            super::super::tab_look::TabLook::from_ui(&apollo.apollo.ui)
        );

        let mut shell = ClientShellConfig::from_config_for(&Config::default(), true);
        shell.apply_live_config(&apollo, &[], &[]);
        assert_eq!(shell.tab_look.label.as_deref(), Some("{number}:{name}"));
        assert_eq!(shell.tab_look.active.bg, Some(ratatui::style::Color::Blue));

        shell.apply_live_config(&Config::default(), &[], &["apollo".to_owned()]);
        assert_eq!(
            shell.tab_look.separator, "",
            "an invalid [apollo] keeps the current look"
        );
        shell.apply_live_config(&Config::default(), &[], &[]);
        assert_eq!(
            shell.tab_look,
            super::super::tab_look::TabLook::for_client(&Config::default().apollo.ui, true)
        );
    }

    #[test]
    fn initial_surface_size_uses_persisted_endpoint_chrome() {
        let path = std::env::temp_dir().join(format!(
            "apollo-initial-shell-preferences-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        preferences::store(
            &path,
            preferences::ClientChromePreferences {
                sidebar_width: Some(31),
                sidebar_collapsed: Some(true),
                ..preferences::ClientChromePreferences::default()
            },
        )
        .expect("persist endpoint chrome");
        let config =
            ClientShellConfig::from_config(&Config::default()).with_preferences_path(path.clone());
        let initial = config.initial_surface_size(100, 30);
        let state = ClientShellState::new(config);
        assert_eq!(initial, state.surface_size(100, 30));
        std::fs::remove_file(path).expect("remove endpoint chrome");
    }

    #[test]
    fn live_reload_preserves_invalid_client_owned_sections() {
        let mut initial = Config::default();
        initial.ui.sidebar_width = 29;
        initial.keys.prefix = crate::config::BindingConfig::one("ctrl+x");
        let mut shell = ClientShellConfig::from_config(&initial);

        let mut invalid = Config::default();
        invalid.ui.sidebar_width = 35;
        invalid.keys.prefix = crate::config::BindingConfig::one("ctrl+a");
        let invalid_sections = vec!["ui".to_owned(), "keys".to_owned()];
        shell.apply_live_config(&invalid, &[], &invalid_sections);

        assert_eq!(shell.sidebar_width, 29);
        assert_eq!(
            shell.keybinds.prefix,
            vec![(KeyCode::Char('x'), KeyModifiers::CONTROL)]
        );
    }
}
