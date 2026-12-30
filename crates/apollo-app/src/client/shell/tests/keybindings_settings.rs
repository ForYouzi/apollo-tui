use super::*;
use crate::input::TerminalKey;

#[test]
fn plus_commands_survive_snapshots_and_reload_for_both_keybinding_sources() {
    for source in [
        ClientShellKeybindingSource::Local,
        ClientShellKeybindingSource::Endpoint,
    ] {
        let mut state = ClientShellState::new(
            ClientShellConfig::from_config(&legacy_shell_config()).with_keybinding_source(source),
        );
        for (revision, key, modifiers) in [
            (1, "prefix+plus", KeyModifiers::empty()),
            (2, "prefix+ctrl+plus", KeyModifiers::CONTROL),
        ] {
            let config: Config = legacy_shell_config_with(&format!(
                "[[keys.command]]\nkey = {key:?}\ntype = \"shell\"\ncommand = \"echo plus\"\n"
            ));
            assert!(config.collect_diagnostics().is_empty());
            let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
            let app = crate::app::App::new(
                &config,
                crate::app::AppPolicy::TEST,
                None,
                api_rx,
                crate::api::EventHub::default(),
            );
            let mut projection = snapshot();
            projection.revision = revision;
            projection.server_keybindings_toml = config.local_keybindings_profile_toml().ok();
            projection.commands = app.client_shell_command_manifest();
            assert_eq!(projection.commands.len(), 1);
            let command_id = projection.commands[0].command_id.clone();
            state.set_snapshot(Box::new(projection));
            state.set_pane_surface(surface());
            assert_eq!(state.config.keybinds.keybinds.custom_commands.len(), 1);

            for plus in [
                TerminalKey::new(KeyCode::Char('+'), modifiers),
                TerminalKey::new(KeyCode::Char('+'), modifiers | KeyModifiers::SHIFT),
                TerminalKey::new(KeyCode::Char('='), modifiers | KeyModifiers::SHIFT)
                    .with_shifted_codepoint('+' as u32),
            ] {
                let outcome = state.handle_raw_events(vec![
                    RawInputEvent::Key(TerminalKey::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
                    RawInputEvent::Key(plus),
                ]);
                let [ClientShellAction::Endpoint { request, .. }] = &outcome.actions[..] else {
                    panic!(
                        "expected endpoint command invocation: {:?}",
                        outcome.actions
                    );
                };
                let crate::api::schema::Method::CommandInvoke(params) = &request.method else {
                    panic!("expected command.invoke");
                };
                assert_eq!(params.command_id, command_id);
            }
        }
    }
}

#[test]
fn shell_new_controls_use_the_same_client_action_routes_as_keybinds() {
    let mut config = legacy_shell_config();
    config.ui.prompt_new_workspace_name = false;
    config.ui.prompt_new_tab_name = true;
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(106, 20).expect("composed frame");

    let new_workspace = state.hits.new_workspace;
    let create_workspace =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: new_workspace.x + 1,
            row: new_workspace.y,
            modifiers: KeyModifiers::empty(),
        })]);
    let create_workspace = if state.config.apollo_ui {
        assert!(create_workspace.actions.is_empty() && state.overlay.is_some());
        state.handle_input_bytes(b"\r")
    } else {
        create_workspace
    };
    let [ClientShellAction::Endpoint { request, .. }] = &create_workspace.actions[..] else {
        panic!("new workspace click should use the endpoint API");
    };
    assert!(matches!(
        request.method,
        crate::api::schema::Method::WorkspaceCreate(_)
    ));

    let new_tab = state.hits.new_tab;
    let open_new_tab =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: new_tab.x + 1,
            row: new_tab.y,
            modifiers: KeyModifiers::empty(),
        })]);
    assert!(open_new_tab.actions.is_empty());
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            target: ClientRenameTarget::NewTab { .. },
            ..
        }))
    ));
}

#[test]
fn remote_client_preferences_keep_the_same_identity_across_bridge_processes() {
    let first = ClientShellConfig::from_config(&legacy_shell_config()).with_endpoint_preferences(
        std::path::Path::new("/tmp/apollo-remote-100-dev-agents.sock"),
        Some(r#"["dev", "agents"]"#),
    );
    let next = ClientShellConfig::from_config(&legacy_shell_config()).with_endpoint_preferences(
        std::path::Path::new("/tmp/apollo-remote-200-dev-agents.sock"),
        Some(r#"["dev", "agents"]"#),
    );
    assert_eq!(first.preferences_path, next.preferences_path);
    let root =
        std::env::temp_dir().join(format!("apollo-remote-preferences-{}", std::process::id()));
    let first_path = root.join(
        first
            .preferences_path
            .as_ref()
            .unwrap()
            .file_name()
            .unwrap(),
    );
    let next_path = root.join(next.preferences_path.as_ref().unwrap().file_name().unwrap());
    let mut state = ClientShellState::new(first.with_preferences_path(first_path));
    state.sidebar_width = 31;
    state.sidebar_width_manual = true;
    state.sidebar_collapsed = true;
    state.sidebar_collapsed_manual = true;
    state.persist_chrome_preferences(&mut ClientShellInput::default());
    let restored = ClientShellState::new(next.with_preferences_path(next_path));
    assert_eq!(restored.sidebar_width, 31);
    assert!(restored.sidebar_collapsed);
    std::fs::remove_dir_all(root).unwrap();

    let local_socket = std::path::Path::new("/tmp/local.sock");
    for identity in [
        None,
        Some("invalid"),
        Some(r#"["dev", ""]"#),
        Some(r#"["", "agents"]"#),
    ] {
        let config = ClientShellConfig::from_config(&legacy_shell_config())
            .with_endpoint_preferences(local_socket, identity);
        assert_eq!(
            config.preferences_path,
            Some(super::super::preferences::path_for_local_endpoint(
                local_socket
            ))
        );
    }
}

#[test]
fn remote_client_preferences_process_child() {
    if std::env::var("APOLLO_TEST_PREFERENCES_CHILD").as_deref() != Ok("1") {
        return;
    }
    let expected_path = super::super::preferences::path_for_remote_endpoint("dev", "agents");
    if !expected_path.exists() {
        super::super::preferences::store(
            expected_path.as_path(),
            super::super::preferences::ClientChromePreferences {
                sidebar_width: Some(31),
                sidebar_collapsed: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let socket = crate::server::socket_paths::client_socket_path();
    let config = ClientShellConfig::from_config(&legacy_shell_config())
        .with_process_endpoint_preferences(&socket);
    assert_eq!(config.preferences_path, Some(expected_path));
    let restored = ClientShellState::new(config);
    assert_eq!(restored.sidebar_width, 31);
    assert!(restored.sidebar_collapsed);
}

#[test]
fn manual_client_chrome_preferences_round_trip_per_endpoint() {
    let path = std::env::temp_dir().join(format!(
        "apollo-client-shell-prefs-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let config =
        ClientShellConfig::from_config(&legacy_shell_config()).with_preferences_path(path.clone());
    let mut state = ClientShellState::new(config);
    state.sidebar_width = 31;
    state.sidebar_width_manual = true;
    state.sidebar_section_split = 0.7;
    state.sidebar_section_split_manual = true;
    state.sidebar_collapsed = true;
    state.sidebar_collapsed_manual = true;
    state.collapsed_groups.insert("repo-two".into());
    state.collapsed_groups.insert("repo-one".into());
    let profile =
        SavedSshEndpoint::new("Build", "dev@build.example", "agents").expect("saved SSH profile");
    let remote_id = ClientEndpointId::Ssh(profile.id.clone());
    state
        .remote_collapsed_groups
        .insert(remote_id.clone(), HashSet::from(["/repo".to_owned()]));
    state.persist_chrome_preferences(&mut ClientShellInput::default());
    let stored = std::fs::read_to_string(&path).expect("stored client chrome preferences");
    assert!(stored.contains(profile.id.as_str()));
    assert!(stored.contains("repo-one"));
    assert!(!stored.contains(&profile.label));
    assert!(!stored.contains(&profile.target));

    let reloaded_config =
        ClientShellConfig::from_config(&legacy_shell_config()).with_preferences_path(path.clone());
    let reloaded = ClientShellState::new(reloaded_config);
    assert_eq!(reloaded.sidebar_width, 31);
    assert!(reloaded.sidebar_width_manual);
    assert_eq!(reloaded.sidebar_section_split, 0.7);
    assert!(reloaded.sidebar_section_split_manual);
    assert!(reloaded.sidebar_collapsed);
    assert!(reloaded.sidebar_collapsed_manual);
    assert_eq!(
        reloaded.collapsed_groups,
        HashSet::from(["repo-one".to_string(), "repo-two".to_string()])
    );
    assert_eq!(
        reloaded.remote_collapsed_groups.get(&remote_id),
        Some(&HashSet::from(["/repo".to_owned()]))
    );
    let mut reloaded = reloaded;
    reloaded.persist_chrome_preferences(&mut ClientShellInput::default());
    let stored_again = std::fs::read_to_string(&path).expect("restored client chrome preferences");
    assert!(stored_again.contains(profile.id.as_str()));
    assert!(stored_again.contains("/repo"));
    std::fs::remove_file(path).expect("remove client chrome preferences");
}

#[test]
fn tab_bar_renders_endpoint_status_ellipses_and_clamps_to_useful_scroll() {
    let mut projected = snapshot();
    projected.tab_bar_right = vec![
        crate::protocol::ClientShellTabStatusSegment {
            text: "ZOOM".into(),
            accent: true,
        },
        crate::protocol::ClientShellTabStatusSegment {
            text: "host".into(),
            accent: false,
        },
    ];
    projected.tab_bar_right_separator = " · ".into();
    for number in 2..=8 {
        projected.tabs.push(ClientShellTab {
            tab_id: format!("tab_{number}"),
            workspace_id: "ws_1".into(),
            number,
            label: number.to_string(),
            custom_label: false,
            zoomed: false,
            focused: false,
            agent_status: AgentStatus::Idle,
        });
    }
    let mut config = ClientShellConfig::from_config(&legacy_shell_config());
    config.mobile_width_threshold = 0;
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    let frame = state.compose(106, 20).expect("status and overflow tabs");
    let top = frame.cells[..frame.width as usize]
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect::<String>();
    assert!(top.contains("ZOOM · host"));
    assert!(top.contains('…'));

    state.tab_scroll = usize::MAX;
    state.reveal_focused_tab = false;
    state.compose(106, 20).expect("clamped tab scroll");
    assert!(state.tab_scroll < 7);
    let manual_scroll = state.tab_scroll;
    let mut replacement = (**state.snapshot.as_ref().expect("snapshot")).clone();
    replacement.revision = 2;
    replacement.tab_bar_right[1].text = "tick".into();
    let mut replacement_surface = surface();
    replacement_surface.projection_revision = 2;
    state.set_snapshot(Box::new(replacement));
    state.set_pane_surface(replacement_surface);
    assert!(!state.reveal_focused_tab);
    state.compose(106, 20).expect("same-width status update");
    assert_eq!(state.tab_scroll, manual_scroll);

    state.compose(45, 20).expect("narrow tabs win over status");
    let narrow = state.compose(45, 20).expect("narrow tab frame");
    let top = narrow.cells[..narrow.width as usize]
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect::<String>();
    assert!(!top.contains("ZOOM · host"));
}

#[test]
fn inactive_auto_named_tab_label_does_not_stack_terminal_faint() {
    let mut projected = snapshot();
    projected.tabs.push(ClientShellTab {
        tab_id: "tab_2".into(),
        workspace_id: "ws_1".into(),
        number: 2,
        label: "beta".into(),
        custom_label: false,
        zoomed: false,
        focused: false,
        agent_status: AgentStatus::Idle,
    });
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    let frame = state.compose(106, 20).expect("tab bar frame");
    let rect = state
        .hits
        .tabs
        .iter()
        .find(|(_, tab_id)| tab_id == "tab_2")
        .expect("inactive tab hit")
        .0;
    let buffer = frame.to_ratatui_buffer().expect("tab bar buffer");
    let (x, y) = cell_symbol_position(
        &frame,
        rect,
        if state.config.apollo_ui {
            "repo #2"
        } else {
            "beta"
        },
    );
    let cell = buffer.cell((x, y)).expect("inactive tab cell");
    assert!(
        !cell.modifier.contains(Modifier::DIM),
        "inactive tab label at ({x},{y}) should not stack terminal faint: {cell:?}"
    );
}

#[test]
fn configured_prefix_is_client_owned_and_renders_its_bar() {
    let config = legacy_shell_config_with(
        r#"
[keys]
prefix = "ctrl+a"
detach = "prefix+x"
"#,
    );
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());

    let old_default = state.handle_input_bytes(&[0x02]);
    assert_eq!(
        old_default.requests.len(),
        1,
        "ctrl-b should reach the pane"
    );

    let prefix = state.handle_input_bytes(&[0x01]);
    assert!(prefix.requests.is_empty());
    assert!(prefix.repaint);
    let frame = state.compose(106, 20).expect("prefix frame");
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Control Mode"), "frame: {text:?}");

    let detach = state.handle_input_bytes(b"x");
    assert!(detach.detach);
    assert!(detach.requests.is_empty());
}

#[test]
fn prefix_endpoint_action_uses_public_api_with_stable_ids() {
    let mut config = legacy_shell_config();
    config.ui.prompt_new_tab_name = false;
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));

    assert!(state.handle_input_bytes(&[0x02]).actions.is_empty());
    let create = state.handle_input_bytes(b"c");
    let [ClientShellAction::Endpoint {
        boot_id, request, ..
    }] = &create.actions[..]
    else {
        panic!("expected one endpoint action: {:?}", create.actions);
    };
    assert_eq!(boot_id, "boot-1");
    match &request.method {
        crate::api::schema::Method::TabCreate(params) => {
            assert_eq!(params.workspace_id.as_deref(), Some("ws_1"));
            assert!(params.focus);
        }
        other => panic!("expected tab.create, got {other:?}"),
    }
    assert!(state.pending_requests.contains_key(&request.id));
}

#[test]
fn remote_keybinding_sources_keep_local_commands_off_endpoints_and_apply_server_profiles() {
    let local: Config = legacy_shell_config_with(
        r#"
[keys]
prefix = "ctrl+a"
new_tab = "prefix+c"

[[keys.command]]
key = "prefix+c"
command = "local-only"
"#,
    );
    let remote_local = ClientShellConfig::from_config(&local)
        .with_keybinding_source(ClientShellKeybindingSource::RemoteLocal);
    assert_eq!(remote_local.keybinds.prefix[0].0, KeyCode::Char('a'));
    assert!(remote_local.keybinds.keybinds.custom_commands.is_empty());
    assert_eq!(
        remote_local.keybinds.keybinds.new_tab.label().as_deref(),
        Some("prefix+c")
    );

    let mut local_state = ClientShellState::new(
        ClientShellConfig::from_config(&local)
            .with_keybinding_source(ClientShellKeybindingSource::Local),
    );
    let mut local_projection = snapshot();
    local_projection
        .commands
        .push(crate::protocol::ClientShellCommand {
            command_id: "cmd_loaded_endpoint".into(),
            binding_label: "prefix+c / prefix+y".into(),
            binding_labels: vec!["prefix+c".into(), "prefix+y".into()],
            action: crate::protocol::ClientShellCommandAction::Shell,
            description: Some("loaded endpoint command".into()),
        });
    local_state.set_snapshot(Box::new(local_projection));
    assert_eq!(
        local_state.config.keybinds.keybinds.custom_commands[0].label,
        "prefix+y"
    );
    assert_eq!(
        local_state
            .config
            .keybinds
            .keybinds
            .new_tab
            .label()
            .as_deref(),
        Some("prefix+c")
    );
    let mut command_outcome = ClientShellInput::default();
    local_state.record_binding(
        crate::input::KeybindMatch::Command(
            local_state.config.keybinds.keybinds.custom_commands[0].clone(),
        ),
        &mut command_outcome,
    );
    let [ClientShellAction::Endpoint { request, .. }] = &command_outcome.actions[..] else {
        panic!("expected surviving endpoint command binding");
    };
    let crate::api::schema::Method::CommandInvoke(params) = &request.method else {
        panic!("expected command invocation");
    };
    assert_eq!(params.command_id, "cmd_loaded_endpoint");

    let mut id_only_projection = snapshot();
    id_only_projection.revision = 2;
    id_only_projection
        .commands
        .push(crate::protocol::ClientShellCommand {
            command_id: "cmd_reloaded_endpoint".into(),
            binding_label: "prefix+c / prefix+y".into(),
            binding_labels: vec!["prefix+c".into(), "prefix+y".into()],
            action: crate::protocol::ClientShellCommandAction::Shell,
            description: Some("loaded endpoint command".into()),
        });
    local_state.mode = ClientShellMode::Prefix;
    local_state.set_snapshot(Box::new(id_only_projection));
    assert_eq!(local_state.mode, ClientShellMode::Prefix);
    assert_eq!(
        local_state.config.keybinds.keybinds.custom_commands[0].command,
        "cmd_reloaded_endpoint"
    );

    let endpoint: Config = legacy_shell_config_with(
        r#"
[keys]
prefix = "ctrl+x"
new_tab = "prefix+n"
"#,
    );
    let mut state = ClientShellState::new(
        ClientShellConfig::from_config(&local)
            .with_keybinding_source(ClientShellKeybindingSource::Endpoint),
    );
    let mut projection = snapshot();
    projection.server_keybindings_toml = endpoint.local_keybindings_profile_toml().ok();
    projection
        .commands
        .push(crate::protocol::ClientShellCommand {
            command_id: "cmd_remote".into(),
            binding_label: "prefix+z".into(),
            binding_labels: vec!["prefix+z".into()],
            action: crate::protocol::ClientShellCommandAction::Shell,
            description: Some("remote command".into()),
        });
    state.set_snapshot(Box::new(projection));

    assert_eq!(state.config.keybinds.prefix[0].0, KeyCode::Char('x'));
    assert_eq!(
        state.config.keybinds.keybinds.new_tab.label().as_deref(),
        Some("prefix+n")
    );
    assert_eq!(
        state.config.keybinds.keybinds.custom_commands[0].label,
        "prefix+z"
    );
    assert_eq!(
        state.config.keybinds.keybinds.custom_commands[0]
            .description
            .as_deref(),
        Some("remote command")
    );
    assert_eq!(
        state.config.keybinds.keybinds.custom_commands[0].command,
        "cmd_remote"
    );
}

#[test]
fn custom_binding_invokes_only_the_endpoint_manifest_id() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    let binding = crate::config::CustomCommandKeybind {
        bindings: crate::config::ActionKeybinds::prefix("z"),
        label: "prefix+z".into(),
        command: "secret-command --token hidden".into(),
        action: crate::config::CustomCommandAction::Shell,
        description: None,
        width: None,
        height: None,
    };
    let mut projection = snapshot();
    projection
        .commands
        .push(crate::protocol::ClientShellCommand {
            command_id: "cmd_0123456789abcdef0123456789abcdef".into(),
            binding_label: binding.label.clone(),
            binding_labels: binding.bindings.labels(),
            action: crate::protocol::ClientShellCommandAction::Shell,
            description: None,
        });
    state.set_snapshot(Box::new(projection));

    let mut outcome = ClientShellInput::default();
    state.record_binding(crate::input::KeybindMatch::Command(binding), &mut outcome);

    let [ClientShellAction::Endpoint { request, .. }] = &outcome.actions[..] else {
        panic!("expected endpoint command invocation");
    };
    let crate::api::schema::Method::CommandInvoke(params) = &request.method else {
        panic!("expected command.invoke");
    };
    assert_eq!(params.command_id, "cmd_0123456789abcdef0123456789abcdef");
    assert_eq!(params.workspace_id.as_deref(), Some("ws_1"));
    assert_eq!(params.tab_id.as_deref(), Some("tab_1"));
    assert_eq!(params.pane_id.as_deref(), Some("pane_1"));
    assert_eq!(params.selection, None);
    assert!(!serde_json::to_string(request)
        .unwrap()
        .contains("secret-command"));
}

#[test]
fn plugin_command_carries_client_owned_selection_coordinates() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    let binding = crate::config::CustomCommandKeybind {
        bindings: crate::config::ActionKeybinds::prefix("p"),
        label: "prefix+p".into(),
        command: "plugin.action".into(),
        action: crate::config::CustomCommandAction::PluginAction,
        description: None,
        width: None,
        height: None,
    };
    let mut projection = snapshot();
    projection
        .commands
        .push(crate::protocol::ClientShellCommand {
            command_id: "cmd_plugin".into(),
            binding_label: binding.label.clone(),
            binding_labels: binding.bindings.labels(),
            action: crate::protocol::ClientShellCommandAction::PluginAction,
            description: None,
        });
    state.set_snapshot(Box::new(projection));
    let mut pane_surface = surface();
    pane_surface.panes[0].content_revision = 42;
    state.set_pane_surface(pane_surface);
    let mut selection =
        crate::selection::Selection::absolute_range("pane_1".to_owned(), (2, 3), (4, 5));
    assert!(selection.finish());
    state.selection = Some(selection);

    let mut outcome = ClientShellInput::default();
    state.record_binding(crate::input::KeybindMatch::Command(binding), &mut outcome);

    let [ClientShellAction::Endpoint { request, .. }] = &outcome.actions[..] else {
        panic!("expected endpoint command invocation");
    };
    let crate::api::schema::Method::CommandInvoke(params) = &request.method else {
        panic!("expected command.invoke");
    };
    assert_eq!(
        params.selection,
        Some(crate::api::schema::PaneSelectionReadParams {
            pane_id: "pane_1".into(),
            anchor: crate::api::schema::PaneTextPoint { row: 2, col: 3 },
            cursor: crate::api::schema::PaneTextPoint { row: 4, col: 5 },
            content_revision: Some(42),
        })
    );
}

#[test]
fn unavailable_endpoint_method_is_disabled_without_disconnect() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.set_endpoint_methods(Some(vec!["pane.focus".into()]));
    let mut outcome = ClientShellInput::default();

    state.push_endpoint_method(
        crate::api::schema::Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget {
            workspace_id: "missing".into(),
        }),
        &mut outcome,
    );

    assert!(outcome.actions.is_empty());
    assert!(outcome.repaint);
    let notice = state
        .visible_endpoint_notice
        .as_ref()
        .expect("unsupported action notice");
    assert_eq!(notice.key.kind, ClientEndpointNoticeKind::Unsupported);
    assert_eq!(notice.key.code, "workspace.focus");
    assert!(notice.body.contains("This server"));
    assert!(state.endpoint_error.is_none());

    let mut repeated = ClientShellInput::default();
    state.push_endpoint_method(
        crate::api::schema::Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget {
            workspace_id: "missing".into(),
        }),
        &mut repeated,
    );
    assert!(repeated.actions.is_empty());
    assert!(!repeated.repaint);

    state.compose(106, 20).expect("endpoint notice frame");
    assert!(!state.hits.notification_toast.is_empty());

    state.handle_input_bytes(b"x");
    assert!(state.visible_endpoint_notice.is_some());

    let hit = state.hits.notification_toast;
    let dismissed =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x,
            row: hit.y,
            modifiers: KeyModifiers::empty(),
        })]);
    assert!(dismissed.repaint);
    assert!(state.visible_endpoint_notice.is_none());
}

#[test]
fn a_failure_is_shown_long_enough_and_again() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    state.set_snapshot(Box::new(snapshot()));
    let fails: [fn(&mut ClientShellState); 2] = [
        |state| {
            let _ = state.receive_endpoint_error(&ClientEndpointId::Local, "make failed\nno such port".into());
        },
        |state| {
            let failed = vec!["a.zip was not copied".to_owned()];
            state.show_files_copied(&ClientEndpointId::Local, &[], failed);
        },
    ];
    for fail in fails {
        for _ in 0..2 {
            let before = std::time::Instant::now();
            fail(&mut state);
            let notice = state.visible_endpoint_notice.as_ref().unwrap();
            assert_eq!(notice.key.kind, ClientEndpointNoticeKind::Failed);
            assert!(notice.deadline >= before + std::time::Duration::from_secs(8));
        }
        state.visible_endpoint_notice = None;
        fail(&mut state);
        assert!(state.visible_endpoint_notice.take().is_some());
    }
}

#[test]
fn generic_endpoint_failures_and_control_errors_are_visible() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    state.set_snapshot(Box::new(snapshot()));
    let mut outcome = ClientShellInput::default();
    state.push_endpoint_method(
        crate::api::schema::Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget {
            workspace_id: "missing".into(),
        }),
        &mut outcome,
    );
    let request_id = match &outcome.actions[..] {
        [ClientShellAction::Endpoint { request, .. }] => request.id.clone(),
        other => panic!("expected generic endpoint request, got {other:?}"),
    };
    let rejected_at = std::time::Instant::now();
    let (repaint, actions) = state.handle_endpoint_result(
        "boot-1",
        &request_id,
        Err(ClientShellEndpointError {
            code: Some("not_found".into()),
            message: "workspace no longer exists".into(),
        }),
    );
    assert!(repaint);
    assert!(actions.is_empty());
    let notice = state
        .visible_endpoint_notice
        .as_ref()
        .expect("rejected action notice");
    assert_eq!(notice.key.kind, ClientEndpointNoticeKind::Rejected);
    assert_eq!(notice.key.code, "workspace.focus:not_found");
    assert_eq!(notice.body, "workspace no longer exists");
    let observed_at = std::time::Instant::now();
    assert!(notice.deadline >= rejected_at + std::time::Duration::from_secs(3));
    assert!(notice.deadline <= observed_at + std::time::Duration::from_secs(3));
    assert!(state.endpoint_error.is_none());

    assert!(state.receive_endpoint_error(&ClientEndpointId::Local, "Paste rejected: too large".into()));
    let notice = state
        .visible_endpoint_notice
        .as_ref()
        .expect("paste rejection notice");
    assert_eq!(notice.key.kind, ClientEndpointNoticeKind::Rejected);
    assert_eq!(notice.key.code, "paste_rejected");
    assert_eq!(notice.body, "Paste rejected: too large");
    assert!(state.receive_endpoint_error(&ClientEndpointId::Local, "Paste rejected again".into()));
    assert_eq!(
        state
            .visible_endpoint_notice
            .as_ref()
            .map(|notice| notice.body.as_str()),
        Some("Paste rejected again")
    );
}

#[test]
fn endpoint_timeout_is_a_deduplicated_server_notice() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    state.set_snapshot(Box::new(snapshot()));
    let mut outcome = ClientShellInput::default();
    state.push_endpoint_method(
        crate::api::schema::Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget {
            workspace_id: "work".into(),
        }),
        &mut outcome,
    );
    let request_id = match &outcome.actions[..] {
        [ClientShellAction::Endpoint { request, .. }] => request.id.clone(),
        other => panic!("expected endpoint request, got {other:?}"),
    };

    let (repaint, actions) = state.handle_endpoint_result(
        "boot-1",
        &request_id,
        Err(ClientShellEndpointError {
            code: Some("endpoint_timeout".into()),
            message: "transport timeout".into(),
        }),
    );

    assert!(repaint);
    assert!(actions.is_empty());
    let notice = state
        .visible_endpoint_notice
        .as_ref()
        .expect("timeout notice");
    assert_eq!(notice.key.kind, ClientEndpointNoticeKind::Timeout);
    assert_eq!(notice.key.code, "workspace.focus");
    assert!(notice.body.contains("workspace.focus"));
    assert!(state.endpoint_error.is_none());
}

#[test]
fn endpoint_notice_dedupe_resets_for_a_new_server_boot() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_endpoint_methods(Some(Vec::new()));
    let method = || {
        crate::api::schema::Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget {
            workspace_id: "work".into(),
        })
    };
    let mut first = ClientShellInput::default();
    state.push_endpoint_method(method(), &mut first);
    assert!(first.repaint);

    let mut next_snapshot = snapshot();
    next_snapshot.boot_id = "boot-2".into();
    state.set_snapshot(Box::new(next_snapshot));
    let mut second = ClientShellInput::default();
    state.push_endpoint_method(method(), &mut second);

    assert!(second.repaint);
    assert_eq!(
        state
            .visible_endpoint_notice
            .as_ref()
            .map(|notice| notice.key.boot_id.as_str()),
        Some("boot-2")
    );
}

#[test]
fn custom_binding_missing_from_endpoint_manifest_is_not_forwarded() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    state.set_snapshot(Box::new(snapshot()));
    let binding = crate::config::CustomCommandKeybind {
        bindings: crate::config::ActionKeybinds::prefix("z"),
        label: "prefix+z".into(),
        command: "secret-command".into(),
        action: crate::config::CustomCommandAction::Shell,
        description: None,
        width: None,
        height: None,
    };

    let mut outcome = ClientShellInput::default();
    state.record_binding(crate::input::KeybindMatch::Command(binding), &mut outcome);

    assert!(outcome.actions.is_empty());
    assert!(outcome.repaint);
    assert!(state
        .endpoint_error
        .as_deref()
        .is_some_and(|error| error.contains("not available")));
}

#[test]
fn help_overlay_restores_released_search_scroll_and_custom_binding_behavior() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    let mut projection = snapshot();
    projection
        .commands
        .push(crate::protocol::ClientShellCommand {
            command_id: "plugin-action".into(),
            binding_label: "prefix+z".into(),
            binding_labels: vec!["prefix+z".into()],
            action: crate::protocol::ClientShellCommandAction::PluginAction,
            description: Some("run plugin action".into()),
        });
    state.set_snapshot(Box::new(projection));
    state.set_pane_surface(surface());
    let mut open = ClientShellInput::default();
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::Help),
        &mut open,
    );
    let initial = state.compose(106, 30).expect("help overlay");
    let text = initial
        .cells
        .chunks(initial.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("global"));
    assert!(state.hits.help_max_scroll > 0);
    assert_ne!(state.hits.help_scrollbar, Rect::default());

    state.handle_input_bytes(b"/");
    state.handle_input_bytes(b"plugin");
    let custom = state.compose(106, 30).expect("custom help search");
    let text = custom
        .cells
        .chunks(custom.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("custom"));
    assert!(text.contains("run plugin action"));
    state.handle_input_bytes(b"\x1b");

    state.handle_input_bytes(b"/");
    state.handle_input_bytes(b"does-not-exist");
    let empty = state.compose(106, 30).expect("empty help search");
    let text = empty
        .cells
        .chunks(empty.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("no matching keybinds"));

    state.handle_input_bytes(b"\x1b");
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Help(ClientHelpOverlay {
            search_focused: false,
            ref query,
            scroll: 0,
        })) if query.is_empty()
    ));
    state.compose(106, 30).expect("restored help");
    state.handle_input_bytes(b"\x1b[F");
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Help(ClientHelpOverlay { scroll, .. }))
            if scroll == state.hits.help_max_scroll
    ));
    state.handle_input_bytes(b"\x1b[H");
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Help(ClientHelpOverlay {
            scroll: 0,
            ..
        }))
    ));
    state.handle_input_bytes(b"?");
    assert!(state.overlay.is_none());
}

#[test]
fn resize_mode_reuses_endpoint_resize_and_stays_active_until_done() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());

    assert!(state.handle_input_bytes(&[0x02]).actions.is_empty());
    assert!(state.handle_input_bytes(b"r").actions.is_empty());
    assert_eq!(state.mode, ClientShellMode::Resize);

    let modified = state.handle_input_bytes(b"\x1b[1;2D");
    assert!(matches!(
        &modified.actions[..],
        [ClientShellAction::Endpoint { request, .. }]
            if matches!(
                &request.method,
                crate::api::schema::Method::PaneResize(params)
                    if params.direction == crate::api::schema::PaneDirection::Left
            )
    ));
    assert_eq!(state.mode, ClientShellMode::Resize);

    let resize = state.handle_input_bytes(b"h");
    let [ClientShellAction::Endpoint { request, .. }] = &resize.actions[..] else {
        panic!("resize should use endpoint API");
    };
    assert!(matches!(
        &request.method,
        crate::api::schema::Method::PaneResize(params)
            if params.pane_id.as_deref() == Some("pane_1")
                && params.direction == crate::api::schema::PaneDirection::Left
    ));
    assert_eq!(state.mode, ClientShellMode::Resize);

    assert!(state.handle_input_bytes(b"\r").actions.is_empty());
    assert_eq!(state.mode, ClientShellMode::Terminal);
}

#[test]
fn prefix_p_opens_commands_in_apollo_without_switching_the_previous_tab() {
    for apollo in [false, true] {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config_for(
            &legacy_shell_config(),
            apollo,
        ));
        let mut projected = snapshot();
        let mut second = projected.tabs[0].clone();
        second.tab_id = "tab_2".into();
        second.number = 2;
        second.focused = false;
        projected.tabs.push(second);
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            1,
            Box::new(projected),
        );
        shell.set_pane_surface(surface());
        let mut client = crate::client::state::ClientState::test_new();
        client.shell = Some(shell);
        let frame = client.shell.as_mut().unwrap().compose(106, 30).unwrap();
        assert!(client.try_present_frame_to(&mut Vec::new(), frame));
        let shell = client.shell.as_mut().unwrap();
        let out = shell.handle_input_bytes(b"\x02p");
        if !apollo {
            assert!(
                matches!(out.actions.as_slice(),[ClientShellAction::Endpoint {request,..}] if matches!(&request.method,crate::api::schema::Method::TabFocus(t) if t.tab_id == "tab_2"))
            );
            assert!(shell.overlay.is_none());
            continue;
        }
        assert!(
            out.actions.is_empty() && out.requests.is_empty(),
            "Apollo palette opener sent a tab action: {:?}",
            out.actions
        );
        assert!(shell.overlay.is_some(), "Apollo palette did not open");
        shell.handle_input_bytes(b"rename workspace");
        let frame = shell.compose(106, 30).unwrap();
        assert!(frame_rows(&frame)
            .iter()
            .any(|row| row.to_lowercase().contains("rename workspace")));
        assert!(client.try_present_frame_to(&mut Vec::new(), frame));
        let shell = client.shell.as_mut().unwrap();
        let activate = shell.handle_input_bytes(b"\r");
        assert!(activate.actions.is_empty() && activate.requests.is_empty());
        assert!(
            matches!(&shell.overlay,Some(ClientShellOverlay::Rename(ClientRenameOverlay {target:ClientRenameTarget::Workspace {workspace_id},..})) if workspace_id == "ws_1")
        );
    }
}

#[test]
fn palette_opener_remaps_disables_and_falls_back_on_live_reload() {
    let configured = |key: &str| {
        legacy_shell_config_with(&format!(
            "[apollo.ui]\ncommand_palette_key = {key:?}"
        ))
    };
    let config = configured("prefix+P");
    let mut shell = ClientShellState::new(ClientShellConfig::from_config_for(&config, true));
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02p");
    assert!(
        shell.overlay.is_none(),
        "lowercase p must no longer open the palette"
    );
    shell.handle_raw_events(vec![
        RawInputEvent::Key(TerminalKey::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
        RawInputEvent::Key(TerminalKey::new(KeyCode::Char('p'), KeyModifiers::SHIFT)),
    ]);
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::CommandPalette(_))
    ));
    shell.handle_input_bytes(b"\x1b");
    shell.config.apply_live_config(&configured(""), &[], &[]);
    shell.handle_input_bytes(b"\x02p");
    assert!(shell.overlay.is_none());
    let invalid = configured("ctrl+p");
    assert!(invalid
        .apollo
        .ui
        .diagnostics()
        .iter()
        .any(|d| d.contains("apollo.ui.command_palette_key")));
    shell.config.apply_live_config(&invalid, &[], &[]);
    shell.handle_input_bytes(b"\x02p");
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::CommandPalette(_))
    ));
}

#[test]
fn palette_arrow_fallbacks_follow_effective_binding_source_and_never_steal_an_arrow() {
    for (source, settings, key, expected) in [
        (
            ClientShellKeybindingSource::Endpoint,
            "",
            KeyCode::Left,
            Some("tab_3"),
        ),
        (
            ClientShellKeybindingSource::RemoteLocal,
            "",
            KeyCode::Right,
            Some("tab_2"),
        ),
        (
            ClientShellKeybindingSource::Local,
            "previous_tab = ''",
            KeyCode::Left,
            None,
        ),
        (
            ClientShellKeybindingSource::Endpoint,
            "next_tab = 'prefix+f12'",
            KeyCode::Right,
            None,
        ),
        (
            ClientShellKeybindingSource::Local,
            "next_tab = 'prefix+left'",
            KeyCode::Left,
            Some("tab_2"),
        ),
    ] {
        let config: Config = legacy_shell_config_with(&format!("[keys]\n{settings}"));
        let mut shell = ClientShellState::new(
            ClientShellConfig::from_config_for(&config, true).with_keybinding_source(source),
        );
        let mut s = snapshot();
        s.server_keybindings_toml = config.local_keybindings_profile_toml().ok();
        for n in 2..=3 {
            let mut t = s.tabs[0].clone();
            t.tab_id = format!("tab_{n}");
            t.focused = false;
            s.tabs.push(t);
        }
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(s));
        shell.set_pane_surface(surface());
        let out = shell.handle_raw_events(vec![
            RawInputEvent::Key(TerminalKey::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
            RawInputEvent::Key(TerminalKey::new(key, KeyModifiers::NONE)),
        ]);
        let got = match out.actions.as_slice() {
            [ClientShellAction::Endpoint { request, .. }] => match &request.method {
                crate::api::schema::Method::TabFocus(t) => Some(t.tab_id.as_str()),
                m => panic!("unexpected method {m:?}"),
            },
            [] => None,
            other => panic!("{other:?}"),
        };
        assert_eq!(got, expected, "{source:?}: {settings}");
    }
}

#[test]
fn palette_catalog_searches_effective_keys_and_renders_generic_help_even_without_agents() {
    for source in [
        ClientShellKeybindingSource::RemoteLocal,
        ClientShellKeybindingSource::Endpoint,
        ClientShellKeybindingSource::Local,
    ] {
        let local: Config = legacy_shell_config_with("[keys]\nsettings = ['prefix+f2','alt+f3']");
        let remote: Config = legacy_shell_config_with("[keys]\nsettings = ['prefix+f4','alt+f5']");
        let mut shell = ClientShellState::new(
            ClientShellConfig::from_config_for(&local, true).with_keybinding_source(source),
        );
        let mut s = snapshot();
        s.server_keybindings_toml = remote.local_keybindings_profile_toml().ok();
        s.agents.clear();
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(s));
        shell.set_pane_surface(surface());
        shell.handle_input_bytes(b"\x02pGlObAl ");
        let chip = if source == ClientShellKeybindingSource::Endpoint {
            "alt+f5"
        } else {
            "alt+f3"
        };
        shell.handle_input_bytes(chip.as_bytes());
        let mut client = crate::client::state::ClientState::test_new();
        client.shell = Some(shell);
        let frame = client.shell.as_mut().unwrap().compose(92, 23).unwrap();
        assert!(
            frame_rows(&frame)
                .iter()
                .any(|r| r.contains("settings") && r.contains(chip)),
            "{source:?}"
        );
        assert!(client.try_present_frame_to(&mut Vec::new(), frame));
        let shell = client.shell.as_mut().unwrap();
        shell.handle_input_bytes(b"\r");
        assert!(matches!(
            shell.overlay,
            Some(ClientShellOverlay::Settings(_))
        ));
        shell.overlay = None;
        shell.handle_input_bytes(b"\x02?/machine fold");
        let frame = shell.compose(100, 30).unwrap();
        assert!(frame_rows(&frame)
            .iter()
            .any(|r| r.contains("navigator") && r.contains("machine")));
        shell.overlay = None;
        shell.handle_input_bytes(b"\x02?/focus agent");
        let frame = shell.compose(100, 30).unwrap();
        assert!(frame_rows(&frame).iter().any(|r| r.contains("focus agent")));
    }
}

#[test]
fn palette_indexed_tab_uses_a_typed_displayed_target_not_the_current_slot() {
    for remove in [false, true] {
        let mut shell =
            ClientShellState::new(ClientShellConfig::from_config_for(&legacy_shell_config(), true));
        let mut s = snapshot();
        let mut other = s.tabs[0].clone();
        other.tab_id = "tab_b".into();
        other.label = "Orchid".into();
        other.focused = false;
        s.tabs.push(other);
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            1,
            Box::new(s.clone()),
        );
        shell.set_pane_surface(surface());
        shell.handle_input_bytes(b"\x02pOrChId SwItCh");
        let mut client = crate::client::state::ClientState::test_new();
        client.shell = Some(shell);
        let frame = client.shell.as_mut().unwrap().compose(100, 30).unwrap();
        assert!(frame_rows(&frame)
            .iter()
            .any(|r| r.contains("Orchid") && r.contains("[Control Mode + 2]")));
        assert!(client.try_present_frame_to(&mut Vec::new(), frame));
        let shell = client.shell.as_mut().unwrap();
        s.tabs.swap(0, 1);
        if remove {
            s.tabs.remove(0);
        }
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(s));
        let outcome = shell.handle_input_bytes(b"\r");
        if remove {
            assert!(outcome.actions.is_empty());
            assert!(matches!(
                shell.overlay,
                Some(ClientShellOverlay::CommandPalette(_))
            ));
        } else {
            assert!(
                matches!(outcome.actions.as_slice(),[ClientShellAction::Endpoint {request, expected_generation:Some(1),..}] if matches!(&request.method,crate::api::schema::Method::TabFocus(t) if t.tab_id == "tab_b"))
            );
        }
    }
}

#[test]
fn palette_custom_command_requires_same_unambiguous_manifest_identity_at_activation() {
    for change in ["unchanged", "ambiguous", "replaced"] {
        let config:Config=legacy_shell_config_with("[[keys.command]]\nkey='prefix+f12'\ncommand='never execute this text'\ntype='shell'\ndescription='inspect orchard'");
        let mut shell = ClientShellState::new(
            ClientShellConfig::from_config_for(&config, true)
                .with_keybinding_source(ClientShellKeybindingSource::Endpoint),
        );
        let mut s = snapshot();
        s.server_keybindings_toml = config.local_keybindings_profile_toml().ok();
        s.commands = vec![crate::protocol::ClientShellCommand {
            command_id: "cmd_original".into(),
            binding_label: "prefix+f12".into(),
            binding_labels: vec!["prefix+f12".into()],
            action: crate::protocol::ClientShellCommandAction::Shell,
            description: Some("inspect orchard".into()),
        }];
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            1,
            Box::new(s.clone()),
        );
        shell.set_pane_surface(surface());
        shell.handle_input_bytes(b"\x02pCuStOm OrChArD");
        let mut client = crate::client::state::ClientState::test_new();
        client.shell = Some(shell);
        let frame = client.shell.as_mut().unwrap().compose(100, 30).unwrap();
        assert!(frame_rows(&frame)
            .iter()
            .any(|r| r.contains("inspect orchard") && r.contains("[Control Mode + f12]")));
        assert!(client.try_present_frame_to(&mut Vec::new(), frame));
        let shell = client.shell.as_mut().unwrap();
        if change == "replaced" {
            s.commands[0].command_id = "cmd_other".into();
        }
        if change == "ambiguous" {
            let mut second = s.commands[0].clone();
            second.description = Some("same opaque ID, different definition".into());
            s.commands.push(second);
        }
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(s));
        let out = shell.handle_input_bytes(b"\r");
        if change == "unchanged" {
            assert!(
                matches!(out.actions.as_slice(),[ClientShellAction::Endpoint {request, ..}] if matches!(&request.method,crate::api::schema::Method::CommandInvoke(p) if p.command_id=="cmd_original"))
            );
        } else {
            assert!(out.actions.is_empty());
            assert!(matches!(
                shell.overlay,
                Some(ClientShellOverlay::CommandPalette(_))
            ));
        }
    }
}

#[test]
fn palette_recents_persist_only_successful_submissions_with_opaque_identities() {
    let root = std::env::temp_dir().join(format!("palette-recents-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let prefs = root.join("client.json");
    let recents = prefs.with_extension("apollo-recents.json");
    let mut shell = ClientShellState::new(
        ClientShellConfig::from_config_for(&legacy_shell_config(), true)
            .with_preferences_path(prefs.clone()),
    );
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02prename workspace");
    let frame = shell.compose(100, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"\r");
    assert!(!recents.exists());
    let out = shell.handle_input_bytes(b"private label\r");
    let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
        panic!("missing rename")
    };
    assert!(!recents.exists());
    shell.handle_endpoint_result(
        "boot-1",
        &request.id,
        Err(ClientShellEndpointError {
            code: Some("denied".into()),
            message: "no permission".into(),
        }),
    );
    assert!(shell.overlay.is_none());
    assert!(shell
        .visible_endpoint_notice
        .as_ref()
        .is_some_and(|n| n.body.contains("no permission")));
    shell.handle_input_bytes(b"\x1b");
    let next = shell.handle_input_bytes(b"y");
    assert!(
        matches!(next.requests.as_slice(),[ClientMessage::ClientShellPaneInput {pane_id,..}] if pane_id=="pane_1")
    );
    assert!(!recents.exists());
    shell.handle_input_bytes(b"\x02prename workspace");
    let frame = shell.compose(100, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"\r");
    let out = shell.handle_input_bytes(b"private label\r");
    let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
        panic!("missing rename")
    };
    shell.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(crate::api::schema::ResponseResult::WorkspaceInfo {
            workspace: crate::api::schema::WorkspaceInfo {
                workspace_id: "ws_1".into(),
                number: 1,
                label: "private label".into(),
                focused: true,
                pane_count: 1,
                tab_count: 1,
                active_tab_id: "tab_1".into(),
                agent_status: AgentStatus::Idle,
                tokens: Default::default(),
                worktree: None,
            },
        }),
    );
    assert!(recents.is_file());
    assert_ne!(recents, prefs);
    let json = std::fs::read_to_string(&recents).unwrap();
    assert!(
        json.contains("rename_workspace")
            && json.contains("ws_1")
            && !json.contains("private label")
            && !json.contains("prefix+")
    );
    // Each window has an engine of its own, so the same machine comes with another boot.
    for boot in ["boot-1", "boot-2"] {
        let mut next = ClientShellState::new(
            ClientShellConfig::from_config_for(&legacy_shell_config(), true)
                .with_preferences_path(prefs.clone()),
        );
        let mut s = snapshot();
        s.boot_id = boot.into();
        next.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(s));
        let mut frame = surface();
        frame.boot_id = boot.into();
        next.set_pane_surface(frame);
        next.handle_input_bytes(b"\x02p");
        let frame = next.compose(100, 30).unwrap();
        assert!(frame_rows(&frame)
            .iter()
            .any(|r| r.contains("Recent") && r.contains("rename workspace")));
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_late_palette_failure_does_not_take_the_next_key_from_the_pane() {
    let mut shell =
        ClientShellState::new(ClientShellConfig::from_config_for(&legacy_shell_config(), true));
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02psplit vertical");
    let frame = shell.compose(106, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    let accepted = shell.handle_input_bytes(b"\r");
    let [ClientShellAction::Endpoint { request, .. }] = accepted.actions.as_slice() else {
        panic!("split was not queued: {:?}", accepted.actions)
    };
    assert!(matches!(
        request.method,
        crate::api::schema::Method::PaneSplit(_)
    ));
    shell.handle_input_bytes(b"\x1b");
    let first = shell.handle_input_bytes(b"x");
    assert!(first.requests.is_empty(), "it is for the new pane");
    let (_, followup) = shell.handle_endpoint_result(
        "boot-1",
        &request.id,
        Err(ClientShellEndpointError {
            code: Some("denied".into()),
            message: "permission denied".into(),
        }),
    );
    assert!(followup.is_empty());
    let frame = shell.compose(106, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    let escape = shell.typed_ahead(std::time::Instant::now()).unwrap();
    assert!(shell.handle_raw_events(escape).requests.is_empty());
    assert_eq!(shell.mode, ClientShellMode::Terminal);
    // The end of the line whose beginning was dropped.
    assert!(shell.handle_input_bytes(b"\r").requests.is_empty());
    let next = shell.handle_input_bytes(b"y");
    assert!(
        matches!(next.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1"),
        "late palette error took the next key from pane_1: {:?}",
        shell.overlay
    );
    assert!(next.actions.is_empty() && shell.visible_endpoint_notice.is_some());
}

#[test]
fn palette_recents_keep_eight_unique_targets_in_success_order() {
    let mut shell =
        ClientShellState::new(ClientShellConfig::from_config_for(&legacy_shell_config(), true));
    let mut s = snapshot();
    for n in 2..=10 {
        let mut t = s.tabs[0].clone();
        t.label = format!("unique-{n:02}");
        t.tab_id = format!("tab_{n}");
        t.focused = false;
        s.tabs.push(t);
    }
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(s));
    shell.set_pane_surface(surface());
    for n in (2..=10).chain([5]) {
        shell.handle_input_bytes(format!("\x02pswitch tab unique-{n:02}").as_bytes());
        let frame = shell.compose(100, 30).unwrap();
        present_shell_test_frame(&mut shell, frame);
        let out = shell.handle_input_bytes(b"\r");
        let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
            panic!("missing focus")
        };
        shell.handle_endpoint_result(
            "boot-1",
            &request.id,
            Ok(crate::api::schema::ResponseResult::Ok {}),
        );
    }
    shell.handle_input_bytes(b"\x02p");
    let rows = frame_rows(&shell.compose(100, 30).unwrap());
    let recent = rows
        .iter()
        .filter(|r| r.contains("Recent"))
        .collect::<Vec<_>>();
    assert_eq!(recent.len(), 8);
    assert!(recent[0].contains("unique-05"));
    assert!(recent[1].contains("unique-10"));
    assert!(!recent.iter().any(|r| r.contains("unique-02")));
    shell.handle_input_bytes(b"unique-");
    let rows = frame_rows(&shell.compose(100, 30).unwrap());
    let matches: Vec<_> = rows
        .iter()
        .filter(|line| line.contains("switch tab · unique-"))
        .collect();
    assert_eq!(matches.len(), 9);
    assert!(matches[0].contains("unique-02"));
    assert!(matches.iter().all(|line| !line.contains("Recent")));
}

#[test]
fn palette_does_not_offer_custom_keys_shadowed_by_the_opener_or_builtin_dispatch() {
    let config =
        legacy_shell_config_with("[apollo.ui]\ncommand_palette_key='prefix+f12'");
    let mut state = ClientShellState::new(
        ClientShellConfig::from_config_for(&config, true)
            .with_keybinding_source(ClientShellKeybindingSource::Endpoint),
    );
    let mut snap = snapshot();
    snap.server_keybindings_toml = legacy_shell_config().local_keybindings_profile_toml().ok();
    snap.commands.push(crate::protocol::ClientShellCommand {
        command_id: "cmd_hidden".into(),
        binding_label: "prefix+f12 / prefix+w".into(),
        binding_labels: vec!["prefix+f12".into(), "prefix+w".into()],
        action: crate::protocol::ClientShellCommandAction::Shell,
        description: Some("shadowed action".into()),
    });
    state.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snap));
    state.set_pane_surface(surface());
    state.handle_input_bytes(b"\x02\x1b[24~shadowed");
    let frame = state.compose(100, 30).unwrap();
    assert!(frame_rows(&frame)
        .iter()
        .any(|r| r.contains("No matching commands")));
    assert!(state.hits.palette_rows.is_empty());
}

#[test]
fn palette_at_sidebar_width_limit_is_unavailable_not_recent() {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config_for(
        &legacy_shell_config_with("[ui]\nsidebar_width=26\nsidebar_min_width=26\nsidebar_max_width=30"),
        true,
    ));
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02pnarrow sidebar");
    let frame = shell.compose(100, 30).unwrap();
    assert!(frame_rows(&frame)
        .iter()
        .any(|r| r.contains("minimum width")));
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"\r");
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::CommandPalette(_))
    ));
    assert_eq!(shell.sidebar_width, 26);
}

#[test]
fn palette_ambiguity_checks_do_not_change_stock_manifest_id_dispatch() {
    for apollo in [false, true] {
        let config: Config = legacy_shell_config_with(
            "[[keys.command]]\nkey='prefix+f12'\ncommand='cmd_duplicate'\ntype='shell'",
        );
        let keymap = config.keybinds();
        let mut state = ClientShellState::new(ClientShellConfig::from_config_for(&config, apollo));
        let mut snap = snapshot();
        let cmd = crate::protocol::ClientShellCommand {
            command_id: "cmd_duplicate".into(),
            binding_label: "prefix+f12".into(),
            binding_labels: vec!["prefix+f12".into()],
            action: crate::protocol::ClientShellCommandAction::Shell,
            description: None,
        };
        snap.commands = vec![cmd.clone(), cmd];
        state.set_snapshot(Box::new(snap));
        let mut out = ClientShellInput::default();
        state.record_binding(
            crate::input::KeybindMatch::Command(keymap.custom_commands[0].clone()),
            &mut out,
        );
        assert_eq!(out.actions.len(), usize::from(!apollo));
    }
}

#[test]
fn rename_agent_chip_tracks_effective_startup_and_reloaded_bindings() {
    let configured = |key: &str, extra: &str| {
        legacy_shell_config_with(&format!(
            "[apollo.ui]\nrename_agent_key={key:?}\n{extra}"
        ))
    };
    let mut shell = ClientShellState::new(ClientShellConfig::from_config_for(
        &configured("prefix+A", ""),
        true,
    ));
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snapshot()));
    let chip = |s: &ClientShellState| {
        s.palette_rows(&Default::default())
            .into_iter()
            .find(|r| r.id == "rename_agent")
            .expect("rename command always present")
            .keys
    };
    assert_eq!(chip(&shell), "prefix+shift+a");
    for (key, extra, expected) in [
        ("", "", ""),
        ("ctrl+q", "", "prefix+a"),
        ("prefix+a", "command_palette_key='prefix+a'", ""),
        ("prefix+f12", "[keys]\nsettings='prefix+f12'", ""),
        ("prefix+1", "[keys]\nswitch_tab='prefix+1..9'", ""),
        (
            "prefix+a",
            "[[keys.command]]\nkey='prefix+a'\ncommand='test-command'\ntype='shell'",
            "",
        ),
    ] {
        let config = configured(key, extra);
        assert_eq!(
            config
                .apollo
                .ui
                .diagnostics()
                .iter()
                .any(|d| d.contains("rename_agent_key")),
            key == "ctrl+q"
        );
        shell.config.apply_live_config(&config, &[], &[]);
        assert_eq!(chip(&shell), expected, "{key} {extra}");
    }
}
