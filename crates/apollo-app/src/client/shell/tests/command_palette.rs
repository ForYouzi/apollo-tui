use super::*;

fn state(config: &Config, snap: ClientShellSnapshot) -> ClientShellState {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config_for(config, true));
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snap));
    shell.set_pane_surface(surface());
    shell
}

fn draw(shell: &mut ClientShellState) -> Vec<String> {
    let frame = shell.compose(106, 30).unwrap();
    let rows = frame_rows(&frame);
    present_shell_test_frame(shell, frame);
    rows
}

fn search(shell: &mut ClientShellState, query: &str) {
    shell.handle_input_bytes(b"\x02p");
    shell.handle_input_bytes(query.as_bytes());
    draw(shell);
}

/// Leaves control mode, then types.
fn send_pane(shell: &mut ClientShellState, key: &[u8]) {
    if shell.mode == ClientShellMode::Prefix {
        shell.handle_input_bytes(b"\x1b");
    }
    let out = shell.handle_input_bytes(key);
    assert!(
        matches!(out.requests.as_slice(),[ClientMessage::ClientShellPaneInput{pane_id,..}] if pane_id=="pane_1")
    );
    assert!(out.actions.is_empty());
}

#[test]
fn about_palette_copies_only_the_safe_snapshot_and_restores_input() {
    let mut snap = snapshot();
    snap.workspaces[0].label = "private-canary".into();
    snap.config_diagnostic = Some("private-canary".into());
    let mut shell = state(&legacy_shell_config(), snap);
    search(&mut shell, "about apollo");
    let open = shell.handle_input_bytes(b"\r");
    assert!(open.requests.is_empty() && open.actions.is_empty());
    let view = draw(&mut shell).join("\n");
    assert!(
        view.contains("About Apollo") && view.contains("Copy debug info"),
        "{view}"
    );
    let small = shell.compose(37, 14).unwrap();
    present_shell_test_frame(&mut shell, small);
    assert!(shell
        .handle_input_bytes(b"x\x1b[6~\x1b[6~\x1b[6~")
        .requests
        .is_empty());
    let small = shell.compose(37, 14).unwrap();
    let text = frame_rows(&small).join("\n");
    assert!(
        text.contains("Background") && text.contains("Esc"),
        "{text}"
    );
    present_shell_test_frame(&mut shell, small);
    let copy = shell.handle_input_bytes(b"c");
    assert!(copy.requests.is_empty());
    let [ClientShellAction::ClipboardWrite(bytes)] = copy.actions.as_slice() else {
        panic!("missing copy")
    };
    let report = std::str::from_utf8(bytes).unwrap();
    for value in [
        "About Apollo",
        "106 x 30",
        "Workspaces",
        "Background",
        "Warning",
    ] {
        assert!(report.contains(value), "{report}");
    }
    assert!(!report.contains("private-canary") && !report.contains("Copy debug info"));
    assert!(shell.clipboard_result(false));
    assert!(draw(&mut shell).join("\n").contains("Copy failed"));
    assert!(shell.clipboard_result(true));
    assert!(draw(&mut shell).join("\n").contains("Copy sent"));
    assert!(shell.handle_input_bytes(b"\x1b").requests.is_empty());
    assert!(shell.overlay.is_none());
    send_pane(&mut shell, b"x");
}

#[test]
fn about_version_is_bound_to_the_current_connection() {
    let mut shell = state(&legacy_shell_config(), snapshot());
    let local = ClientEndpointId::Local;
    let report = |s: &mut ClientShellState| {
        s.open_about();
        let Some(ClientShellOverlay::Inspection(view)) = s.overlay.take() else {
            panic!("About")
        };
        view.lines.join("\n")
    };
    shell.set_server_version(&local, 1, Some("0.0.1"));
    let text = report(&mut shell);
    assert!(text.contains("0.0.1 (version mismatch)") && text.contains("Compatible"));
    shell.mark_endpoint_disconnected(&local);
    let text = report(&mut shell);
    assert!(!text.contains("0.0.1") && text.contains("Offline"));
    shell.set_endpoint_status(&local, ClientEndpointStatus::Online);
    shell.set_server_version(&local, 2, Some("0.0.2"));
    assert!(!report(&mut shell).contains("0.0.2"));
    shell.set_endpoint_snapshot_for_generation(&local, 2, Box::new(snapshot()));
    assert!(report(&mut shell).contains("0.0.2 (version mismatch)"));
}

fn two_tabs() -> ClientShellSnapshot {
    let mut s = snapshot();
    let mut other = s.tabs[0].clone();
    other.tab_id = "tab_2".into();
    other.number = 2;
    other.focused = false;
    s.tabs.push(other);
    s
}

#[test]
fn async_palette_continuations_respect_intervening_input_and_new_dialogs() {
    for (command, code) in [
        ("new worktree", None),
        ("close tab", Some("confirmation_required")),
        ("split vertical", Some("denied")),
        ("split vertical", Some("stale_target")),
        ("split vertical", Some("endpoint_timeout")),
        ("split vertical", Some("endpoint_cancelled")),
    ] {
        for destination in ["pane", "rename", "confirm", "timely"] {
            let mut shell = state(&legacy_shell_config(), two_tabs());
            shell.config.confirm_close = true;
            search(&mut shell, command);
            let out = shell.handle_input_bytes(b"\r");
            let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
                panic!("missing {command}: {:?}", out.actions)
            };
            let opens = command == "split vertical";
            match destination {
                // It is for the new pane, so it waits.
                "pane" if opens => {
                    assert!(shell.handle_input_bytes(b"x").requests.is_empty());
                }
                "pane" => send_pane(&mut shell, b"x"),
                // A click can open a dialog meanwhile, and that has the keyboard.
                "rename" if opens => {
                    shell.open_rename_workspace_overlay();
                    shell.handle_input_bytes(b"my draft");
                }
                "rename" => {
                    shell.handle_input_bytes(b"\x02Wmy draft");
                }
                "confirm" if opens => {
                    let mut click = ClientShellInput::default();
                    shell.request_workspace_close("ws_1".into(), None, &mut click);
                }
                "confirm" => {
                    shell.handle_input_bytes(b"\x02D");
                }
                _ => {}
            }
            if code == Some("endpoint_cancelled") {
                assert!(shell.cancel_endpoint_request(&request.id));
            } else {
                let result = code.map_or_else(
                    || Ok(worktree_list_result(None)),
                    |code| {
                        Err(ClientShellEndpointError {
                            code: Some(code.into()),
                            message: format!("server: {code}"),
                        })
                    },
                );
                let (_, followup) = shell.handle_endpoint_result("boot-1", &request.id, result);
                assert!(followup.is_empty());
            }
            if destination == "timely" && command != "split vertical" {
                assert!(matches!(
                    (&shell.overlay, command),
                    (Some(ClientShellOverlay::ConfirmClose(_)), "close tab")
                        | (Some(ClientShellOverlay::WorktreeCreate(_)), "new worktree")
                ));
                continue;
            }
            assert!(
                shell.visible_endpoint_notice.is_some(),
                "{command}/{destination}/{code:?}: expected non-modal notice"
            );
            match destination {
                "rename" => {
                    shell.handle_input_bytes(b"!");
                    assert!(
                        matches!(&shell.overlay,Some(ClientShellOverlay::Rename(p)) if p.input.ends_with("my draft!"))
                    );
                }
                "confirm" => {
                    assert!(
                        matches!(&shell.overlay,Some(ClientShellOverlay::ConfirmClose(p)) if p.origin.is_none() && p.workspace_id=="ws_1")
                    );
                }
                _ => {
                    assert!(
                        shell.overlay.is_none(),
                        "{command}/{destination}/{code:?} captured the pane"
                    );
                    if opens && destination == "pane" {
                        // The end of the line whose beginning was dropped.
                        assert!(shell.handle_input_bytes(b"\r").requests.is_empty());
                    }
                    send_pane(&mut shell, b"y");
                }
            }
            assert_eq!(
                serde_json::to_value(&shell.palette_recents).unwrap(),
                serde_json::json!({})
            );
        }
    }
}

#[test]
fn disabled_commands_show_the_concrete_reason_before_and_after_enter() {
    for (query, reason, setup) in [
        ("next agent", "no available target", "normal"),
        ("switch tab · 1", "target unavailable", "unsupported"),
        ("new worktree", "requires a repository parent", "linked"),
        ("test custom", "no unique endpoint command", "ambiguous"),
        ("what's new", "no release notes available", "normal"),
        ("command palette", "already open", "normal"),
        ("widen sidebar", "maximum width", "max"),
        ("workspace menu", "focused workspace", "empty"),
        ("tab menu", "focused tab", "empty"),
        ("pane menu", "focused pane", "empty"),
        (
            "move workspace earlier",
            "adjacent workspace group",
            "normal",
        ),
        ("widen sidebar", "expanded desktop sidebar", "collapsed"),
        ("restore sidebar width", "manual sidebar width", "normal"),
        (
            "switch agent order",
            "expanded sidebar, no custom agent view",
            "custom view",
        ),
        ("machine fold", "no visible active machine header", "collapsed"),
        ("open cursor link", "copy mode, visible link", "normal"),
        ("last pane", "no previous pane", "multi"),
        ("move tab left", "no other tab", "multi"),
        ("move tab right", "no other tab", "multi"),
        (
            "delete worktree checkout",
            "requires a linked worktree",
            "normal",
        ),
        ("rename tab", "no focused tab", "empty"),
        ("rename pane", "no focused pane", "empty"),
        ("new worktree", "select an available workspace", "empty"),
        (
            "open notification target",
            "no visible notification",
            "normal",
        ),
        (
            "rename workspace",
            "not supported by endpoint",
            "unsupported",
        ),
        ("test custom", "not supported by endpoint", "unsupported"),
        ("new worktree", "not supported by endpoint", "list only"),
        (
            "move workspace later",
            "not supported by endpoint",
            "two workspaces",
        ),
        ("open cursor link", "not supported by endpoint", "copy"),
    ] {
        let mut s = snapshot();
        if setup == "empty" {
            s.workspaces.clear();
            s.tabs.clear();
            s.panes.clear();
            s.focused_workspace_id = None;
            s.focused_tab_id = None;
            s.focused_pane_id = None;
        }
        if setup == "two workspaces" {
            let mut second = s.workspaces[0].clone();
            second.workspace_id = "ws_2".into();
            second.focused = false;
            s.workspaces.push(second);
        }
        s.commands.push(crate::protocol::ClientShellCommand {
            command_id: "cmd_bound".into(),
            action: crate::protocol::ClientShellCommandAction::Shell,
            binding_label: "prefix+f12".into(),
            binding_labels: vec!["prefix+f12".into()],
            description: Some("test custom".into()),
        });
        if setup == "linked" {
            s.workspaces[0].worktree = Some(ClientShellWorktree {
                key: "repo".into(),
                label: "topic".into(),
                is_linked_worktree: true,
            });
        }
        if setup == "custom view" {
            s.agent_view_label = Some("assigned".into());
        }
        if setup == "ambiguous" {
            s.commands.push(s.commands[0].clone());
        }
        let mut shell = state(&legacy_shell_config(), s);
        if setup == "max" {
            shell.sidebar_width = shell.config.sidebar_max_width;
        }
        if setup == "collapsed" {
            shell.sidebar_collapsed = true;
        }
        if setup == "multi" {
            let profile = SavedSshEndpoint {
                id: crate::client::endpoint::ProfileId::parse("0123456789abcdef0123456789abcdef")
                    .unwrap(),
                label: "remote".into(),
                target: "test.invalid".into(),
                session: "main".into(),
                enabled: true,
            };
            let id = ClientEndpointId::Ssh(profile.id.clone());
            shell.set_endpoint_catalog(&[profile]);
            shell.set_endpoint_status(&id, ClientEndpointStatus::Online);
            shell.cache_endpoint_snapshot_inactive_for_generation(&id, 7, Box::new(snapshot()));
            assert!(shell.multi_endpoint_active());
        }
        if setup == "unsupported" {
            shell.set_endpoint_methods(Some(vec!["workspace.focus".into()]));
        }
        if setup == "list only" {
            shell.set_endpoint_methods(Some(vec!["worktree.list".into()]));
        }
        if setup == "two workspaces" || setup == "copy" {
            shell.set_endpoint_methods(Some(vec!["workspace.focus".into()]));
        }
        if setup == "copy" {
            let mut pane = surface();
            pane.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
                offset_from_bottom: 0,
                max_offset_from_bottom: 0,
                viewport_rows: 2,
            });
            shell.set_pane_surface(pane);
            draw(&mut shell);
            shell.handle_input_bytes(b"\x02[");
            draw(&mut shell);
        }
        search(&mut shell, query);
        let rows = draw(&mut shell);
        let (hit, row) = shell
            .hits
            .palette_rows
            .iter()
            .find(|(_, r)| r.label == query)
            .expect("command row");
        let rendered = rows[hit.y as usize..hit.bottom() as usize].join("\n");
        assert_eq!(row.disabled, Some(reason), "{query}");
        assert!(
            rendered.contains(query) && rendered.contains(reason),
            "{rendered}"
        );
        let out = shell.handle_input_bytes(b"\r");
        assert!(out.actions.is_empty() && out.requests.is_empty());
        assert!(
            matches!(&shell.overlay,Some(ClientShellOverlay::CommandPalette(p)) if p.notice==Some(reason)),
            "{query} lost the reason on Enter"
        );
        let rows = draw(&mut shell);
        assert!(rows.iter().any(|r| r.contains(reason)));
        assert!(!rows.iter().any(|r| r.contains("Recent")));
        assert_eq!(
            serde_json::to_value(&shell.palette_recents).unwrap(),
            serde_json::json!({})
        );
    }
}

#[test]
fn help_index_keys_do_not_claim_the_opener_and_remaining_keys_focus_the_shown_tab() {
    let config =
        legacy_shell_config_with("[apollo.ui]\ncommand_palette_key='prefix+1'");
    let mut shell = state(&config, two_tabs());
    shell.handle_input_bytes(b"\x02?/switch tab");
    let rows = draw(&mut shell);
    assert!(rows.iter().any(|r| r.contains("switch tab")));
    assert!(
        !rows.iter().any(|r| r.contains(" 1 /") || r.contains("1..9")),
        "help advertised the palette opener as a tab binding"
    );
    assert!(rows.iter().any(|r| r.contains(" 2 / 3")), "{rows:?}");
    shell.handle_input_bytes(b"\x1b");
    shell.handle_input_bytes(b"\x1b");
    let out = shell.handle_input_bytes(b"\x021");
    assert!(
        out.actions.is_empty()
            && matches!(shell.overlay, Some(ClientShellOverlay::CommandPalette(_)))
    );
    shell.handle_input_bytes(b"\x1b");
    let out = shell.handle_input_bytes(b"\x022");
    assert!(
        matches!(out.actions.as_slice(),[ClientShellAction::Endpoint{request,..}] if matches!(&request.method,crate::api::schema::Method::TabFocus(t) if t.tab_id=="tab_2"))
    );
}

#[test]
fn palette_escape_restores_origin_and_navigation_stops_at_presented_edges() {
    for copying in [false, true] {
        let mut shell = state(&legacy_shell_config(), snapshot());
        if copying {
            let mut pane = surface();
            pane.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
                offset_from_bottom: 0,
                max_offset_from_bottom: 0,
                viewport_rows: 2,
            });
            shell.set_pane_surface(pane);
            draw(&mut shell);
            shell.handle_input_bytes(b"\x02[");
        }
        let origin = if copying {
            ClientShellMode::Copy
        } else {
            ClientShellMode::Terminal
        };
        assert_eq!(shell.mode, origin);
        search(&mut shell, "rename");
        let (r, _) = shell.hits.palette_rows.first().unwrap();
        let (x, y) = (r.x, r.y);
        for (input, expected) in [
            ("up", "rename_workspace"),
            ("ctrl+p", "rename_workspace"),
            ("down", "rename_tab"),
            ("ctrl+n", "rename_pane"),
            ("wheel down", "rename_agent"),
            ("down", "rename_machine"),
            ("down", "rename_machine"),
            ("up", "rename_agent"),
            ("wheel up", "rename_pane"),
            ("wheel up", "rename_tab"),
            ("wheel up", "rename_workspace"),
            ("wheel up", "rename_workspace"),
            ("ctrl+n", "rename_tab"),
            ("ctrl+p", "rename_workspace"),
        ] {
            let out = match input {
                "up" => shell.handle_input_bytes(b"\x1b[A"),
                "down" => shell.handle_input_bytes(b"\x1b[B"),
                "ctrl+n" => shell.handle_input_bytes(b"\x0e"),
                "ctrl+p" => shell.handle_input_bytes(b"\x10"),
                _ => shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                    kind: if input == "wheel up" {
                        MouseEventKind::ScrollUp
                    } else {
                        MouseEventKind::ScrollDown
                    },
                    column: x,
                    row: y,
                    modifiers: KeyModifiers::NONE,
                })]),
            };
            assert!(out.actions.is_empty() && out.requests.is_empty());
            draw(&mut shell);
            assert_eq!(
                shell.hits.palette_rows[shell.hits.palette_selected.unwrap()]
                    .1
                    .id,
                expected,
                "{input}"
            );
        }
        shell.handle_input_bytes(b"\x1b");
        draw(&mut shell);
        assert!(
            matches!(&shell.overlay,Some(ClientShellOverlay::CommandPalette(p)) if p.query.is_empty())
        );
        shell.handle_input_bytes(b"\x1b");
        assert!(shell.overlay.is_none());
        let under = if copying {
            ClientShellMode::Copy
        } else {
            ClientShellMode::Prefix
        };
        assert_eq!(shell.mode, under);
        if !copying {
            send_pane(&mut shell, b"y");
        }
    }
}

#[test]
fn disabling_or_moving_the_opener_restores_previous_tab_without_stealing_occupied_arrow() {
    for key in ["", "prefix+f12"] {
        let config = legacy_shell_config_with(&format!(
            "[apollo.ui]\ncommand_palette_key={key:?}\n[keys]\nsettings='prefix+left'"
        ));
        let mut shell = state(&config, two_tabs());
        let out = shell.handle_input_bytes(b"\x02p");
        assert!(
            matches!(out.actions.as_slice(),[ClientShellAction::Endpoint{request,..}] if matches!(&request.method,crate::api::schema::Method::TabFocus(t) if t.tab_id=="tab_2"))
        );
        assert!(shell.overlay.is_none());
        let out = shell.handle_input_bytes(b"\x02\x1b[D");
        assert!(
            out.actions.is_empty()
                && matches!(shell.overlay, Some(ClientShellOverlay::Settings(_)))
        );
    }
}

#[test]
fn cancelled_prompts_and_unavailable_targets_never_create_a_recent() {
    for (command, id, change) in [
        ("rename workspace", "rename_workspace", "cancel"),
        ("close workspace", "close_workspace", "cancel"),
        ("rename workspace", "rename_workspace", "boot"),
        ("rename workspace", "rename_workspace", "generation"),
        ("rename workspace", "rename_workspace", "target"),
        ("rename workspace", "rename_workspace", "unsupported"),
    ] {
        let mut shell = state(&legacy_shell_config(), snapshot());
        shell.config.confirm_close = true;
        search(&mut shell, command);
        let enter = shell.handle_input_bytes(b"\r");
        assert!(enter.actions.is_empty());
        assert!(matches!(
            shell.overlay,
            Some(ClientShellOverlay::Rename(_) | ClientShellOverlay::ConfirmClose(_))
        ));
        let out = match change {
            "cancel" => shell.handle_input_bytes(b"\x1b"),
            "unsupported" => {
                shell.set_endpoint_methods(Some(vec![]));
                shell.handle_input_bytes(b"renamed\r")
            }
            _ => {
                let mut snap = snapshot();
                if change == "boot" {
                    snap.boot_id = "next-boot".into();
                }
                if change == "target" {
                    snap.workspaces.clear();
                }
                shell.set_endpoint_snapshot_for_generation(
                    &ClientEndpointId::Local,
                    if change == "generation" { 2 } else { 1 },
                    Box::new(snap),
                );
                shell.handle_input_bytes(b"\r")
            }
        };
        assert!(out.actions.is_empty());
        assert!(shell
            .palette_recents
            .position("local", id, Some("ws_1"))
            .is_none());
        assert!(shell.pending_requests.is_empty());
    }
}

#[test]
fn custom_recents_contain_only_manifest_identity_and_appear_after_server_success() {
    let config: Config = legacy_shell_config_with(
        "[[keys.command]]\nkey='prefix+f12'\ntype='shell'\ncommand='private config text'",
    );
    let root = std::env::temp_dir().join(format!("palette-custom-recents-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let mut shell = ClientShellState::new(
        ClientShellConfig::from_config_for(&config, true)
            .with_preferences_path(root.join("prefs.json")),
    );
    let mut snap = snapshot();
    snap.commands.push(crate::protocol::ClientShellCommand {
        command_id: "cmd_opaque_731".into(),
        action: crate::protocol::ClientShellCommandAction::Shell,
        binding_label: "prefix+f12".into(),
        binding_labels: vec!["prefix+f12".into()],
        description: Some("private description".into()),
    });
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snap));
    shell.set_pane_surface(surface());
    search(&mut shell, "custom private");
    let out = shell.handle_input_bytes(b"\r");
    let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
        panic!("missing custom request")
    };
    assert!(
        matches!(&request.method,crate::api::schema::Method::CommandInvoke(p) if p.command_id=="cmd_opaque_731")
    );
    assert!(!root.join("prefs.apollo-recents.json").exists());
    shell.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(crate::api::schema::ResponseResult::Ok {}),
    );
    let path = root.join("prefs.apollo-recents.json");
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        persisted,
        serde_json::json!({"local":{"entries":[["custom","cmd_opaque_731"]]}})
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn wrong_boot_or_generation_never_grants_a_late_confirmation_or_takes_pane_input() {
    for change in ["wrong boot", "new generation"] {
        let mut shell = state(&legacy_shell_config(), two_tabs());
        shell.config.confirm_close = true;
        search(&mut shell, "close tab");
        let out = shell.handle_input_bytes(b"\r");
        let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
            panic!("missing tab.close")
        };
        if change == "new generation" {
            shell.set_endpoint_snapshot_for_generation(
                &ClientEndpointId::Local,
                2,
                Box::new(two_tabs()),
            );
        }
        let (_, followup) = shell.handle_endpoint_result(
            if change == "wrong boot" {
                "obsolete"
            } else {
                "boot-1"
            },
            &request.id,
            Err(ClientShellEndpointError {
                code: Some("confirmation_required".into()),
                message: "old confirmation".into(),
            }),
        );
        assert!(followup.is_empty());
        assert!(
            shell.overlay.is_none() && shell.visible_endpoint_notice.is_some(),
            "{change}: missing non-modal outcome"
        );
        if change == "new generation" {
            shell.set_pane_surface(surface());
        }
        send_pane(&mut shell, b"y");
        assert!(shell
            .palette_recents
            .position("local", "close_tab", Some("tab_1"))
            .is_none());
    }
}

#[test]
fn apollo_fallback_resolution_rejects_duplicate_opaque_id_even_if_only_one_shortcut_matches() {
    let config: Config = legacy_shell_config_with(
        "[[keys.command]]\nkey='prefix+f12'\ncommand='private local definition'\ntype='shell'",
    );
    let keymap = config.keybinds();
    let mut snap = snapshot();
    for key in ["prefix+f12", "prefix+f11"] {
        snap.commands.push(crate::protocol::ClientShellCommand {
            command_id: "cmd_same".into(),
            action: crate::protocol::ClientShellCommandAction::Shell,
            binding_label: key.into(),
            binding_labels: vec![key.into()],
            description: None,
        });
    }
    for apollo in [true, false] {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config_for(&config, apollo));
        shell.set_snapshot(Box::new(snap.clone()));
        let mut out = ClientShellInput::default();
        shell.record_binding(
            crate::input::KeybindMatch::Command(keymap.custom_commands[0].clone()),
            &mut out,
        );
        assert_eq!(out.actions.len(), usize::from(!apollo));
        assert!(shell
            .palette_recents
            .position("local", "custom", Some("cmd_same"))
            .is_none());
    }
}

#[test]
fn a_completed_palette_worktree_request_cannot_dismiss_a_newer_rename_editor() {
    let mut snap = snapshot();
    snap.workspaces[0].worktree = Some(ClientShellWorktree {
        key: "repo".into(),
        label: "repo".into(),
        is_linked_worktree: true,
    });
    let mut shell = state(&legacy_shell_config(), snap);
    search(&mut shell, "delete worktree checkout");
    let prepare = shell.handle_input_bytes(b"\r");
    let [ClientShellAction::Endpoint { request, .. }] = prepare.actions.as_slice() else {
        panic!("missing prepare")
    };
    shell.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(worktree_list_result(Some("ws_1"))),
    );
    let out = shell.handle_input_bytes(b"\r");
    let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
        panic!("missing removal")
    };
    shell.set_pane_surface(surface_with_popup());
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02Wsaved draft");
    assert!(matches!(
        &shell.overlay,
        Some(ClientShellOverlay::Rename(_))
    ));
    let (_, extra) = shell.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(crate::api::schema::ResponseResult::WorktreeRemoved {
            workspace_id: "ws_1".into(),
            path: "/repo-feature".into(),
            forced: false,
        }),
    );
    assert!(extra.is_empty());
    shell.handle_input_bytes(b"!");
    assert!(
        matches!(&shell.overlay,Some(ClientShellOverlay::Rename(p)) if p.input.ends_with("saved draft!"))
    );
}

#[test]
fn a_refused_deferred_focus_does_not_replace_the_current_prompt() {
    let mut shell = state(&legacy_shell_config(), snapshot());
    shell.set_endpoint_methods(Some(vec![]));
    shell.handle_input_bytes(b"\x02Wmy draft");
    let stamp = NavigatorStamp {
        tree_target: None,
        boot_id: "boot-1".into(),
        generation: 1,
        palette_command: Some("switch_tab"),
    };
    let out =
        shell.focus_endpoint_target(ClientEndpointFocusTarget::Tab("tab_1".into()), Some(&stamp));
    assert!(out.is_empty() && shell.visible_endpoint_notice.is_some());
    shell.handle_input_bytes(b"!");
    assert!(
        matches!(&shell.overlay,Some(ClientShellOverlay::Rename(p)) if p.input.ends_with("my draft!"))
    );
}
