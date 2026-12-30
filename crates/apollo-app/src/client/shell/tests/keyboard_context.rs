use super::*;

const WS: &[u8] = b"\x02\x1b[18~";
const TAB: &[u8] = b"\x02\x1b[19~";
const PANE: &[u8] = b"\x02\x1b[20~";

fn shell(apollo: bool, config: &str) -> ClientShellState {
    let cfg = if config.is_empty() {
        legacy_shell_config()
    } else {
        toml::from_str(config).expect("test config")
    };
    ClientShellState::new(ClientShellConfig::from_config_for(&cfg, apollo))
}

#[test]
fn keyboard_context_uses_focused_ids_even_without_rendered_anchors() {
    let mut snap = snapshot();
    snap.workspaces[0].focused = false;
    snap.tabs[0].focused = false;
    snap.panes[0].focused = false;
    snap.workspaces.push(ClientShellWorkspace {
        workspace_id: "ws_2".into(),
        active_tab_id: "tab_2".into(),
        focused: true,
        number: 2,
        ..snap.workspaces[0].clone()
    });
    snap.tabs.push(ClientShellTab {
        tab_id: "tab_2".into(),
        workspace_id: "ws_2".into(),
        focused: true,
        ..snap.tabs[0].clone()
    });
    snap.panes.push(ClientShellPane {
        pane_id: "pane_2".into(),
        workspace_id: "ws_2".into(),
        tab_id: "tab_2".into(),
        focused: true,
        ..snap.panes[0].clone()
    });
    snap.focused_workspace_id = Some("ws_2".into());
    snap.focused_tab_id = Some("tab_2".into());
    snap.focused_pane_id = Some("pane_2".into());
    let mut state = shell(true, "");
    state.set_snapshot(Box::new(snap.clone()));
    for (keys, expected) in [(WS, "ws_2"), (TAB, "tab_2"), (PANE, "pane_2")] {
        let open = state.handle_input_bytes(keys);
        assert!(open.repaint && open.requests.is_empty() && open.actions.is_empty());
        let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
            panic!("expected menu for {expected}")
        };
        let id = match &menu.target {
            ClientContextMenuTarget::Workspace { workspace_id, .. } => workspace_id,
            ClientContextMenuTarget::Tab { tab_id, .. } => tab_id,
            ClientContextMenuTarget::Pane { pane_id, .. } => pane_id,
            ClientContextMenuTarget::DetachedAgent { terminal_id, .. } => terminal_id,
            ClientContextMenuTarget::Child { terminal_id, .. } => terminal_id,
            ClientContextMenuTarget::Machine(id) => panic!("menu of {id:?}"),
        };
        assert_eq!(id, expected);
        assert_eq!((menu.x, menu.y), (0, 0));
        state.handle_input_bytes(b"\x1b");
        assert!(state.overlay.is_none());
    }
    state.handle_input_bytes(PANE);
    snap.revision += 1;
    snap.focused_workspace_id = Some("ws_1".into());
    snap.focused_tab_id = Some("tab_1".into());
    snap.focused_pane_id = Some("pane_1".into());
    for w in &mut snap.workspaces {
        w.focused = w.workspace_id == "ws_1";
    }
    for t in &mut snap.tabs {
        t.focused = t.tab_id == "tab_1";
    }
    for p in &mut snap.panes {
        p.focused = p.pane_id == "pane_1";
    }
    state.set_snapshot(Box::new(snap));
    state.handle_input_bytes(b"\r");
    assert!(
        matches!(state.overlay, Some(ClientShellOverlay::Rename(ClientRenameOverlay { target: ClientRenameTarget::Pane { ref pane_id }, .. })) if pane_id == "pane_2")
    );
}

#[test]
fn keyboard_context_unavailable_targets_and_existing_bindings_win() {
    for (apollo, config, key, detach) in [
        (false, "", WS, false),
        (false, "", TAB, false),
        (false, "", PANE, false),
        (true, "", &b"\x02\x1b[20;2~"[..], false),
        (
            true,
            "[keys]\nprefix = 'ctrl+q'\ndetach = 'prefix+f9'",
            &b"\x11\x1b[20~"[..],
            true,
        ),
    ] {
        let mut state = shell(apollo, config);
        state.set_snapshot(Box::new(snapshot()));
        let outcome = state.handle_input_bytes(key);
        assert_eq!(outcome.detach, detach);
        assert!(outcome.requests.is_empty() && state.overlay.is_none());
    }
    let mut state = shell(true, "");
    let mut stale = snapshot();
    stale.focused_workspace_id = None;
    stale.focused_tab_id = Some("missing".into());
    stale.focused_pane_id = None;
    for keys in [WS, TAB, PANE] {
        let out = state.handle_input_bytes(keys);
        assert!(out.actions.is_empty() && out.requests.is_empty() && state.overlay.is_none());
    }
    state.set_snapshot(Box::new(stale));
    for keys in [WS, TAB, PANE] {
        let out = state.handle_input_bytes(keys);
        assert!(out.actions.is_empty() && out.requests.is_empty() && state.overlay.is_none());
    }
    let mut online = snapshot();
    online.revision += 1;
    state.set_snapshot(Box::new(online));
    state.set_endpoint_status(&ClientEndpointId::Local, ClientEndpointStatus::Reconnecting);
    for keys in [WS, TAB, PANE] {
        let out = state.handle_input_bytes(keys);
        assert!(out.actions.is_empty() && out.requests.is_empty() && state.overlay.is_none());
    }
}

#[test]
fn keyboard_context_anchors_to_the_visible_active_target_and_preserves_copy() {
    let mut state = shell(true, "");
    state.set_snapshot(Box::new(snapshot()));
    let mut frame = surface();
    frame.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 20,
        viewport_rows: 2,
    });
    state.set_pane_surface(frame);
    state.compose(106, 30).expect("composed frame");
    let workspace_rect = state.hits.workspaces[0].rect;
    state.hits.workspaces.insert(
        0,
        WorkspaceHit {
            rect: Rect::new(67, 19, 4, 1),
            workspace_id: "ws_1".into(),
            endpoint_id: ClientEndpointId::Ssh(
                crate::client::endpoint::ProfileId::parse("0123456789abcdef0123456789abcdef")
                    .unwrap(),
            ),
            indented: false,
            group_toggle: None,
        },
    );
    let tab_rect = state.hits.tabs[0].0;
    let pane_rect = state.hits.panes[0].rect;
    let mut popup_hit = state.hits.panes[0].clone();
    popup_hit.popup = true;
    popup_hit.rect = Rect::new(81, 14, 8, 3);
    state.hits.panes.insert(0, popup_hit);
    assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
    for (keys, rect) in [(WS, workspace_rect), (TAB, tab_rect), (PANE, pane_rect)] {
        state.handle_input_bytes(keys);
        let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
            panic!("expected a focused context menu")
        };
        assert_eq!((menu.x, menu.y), (rect.x, rect.y));
        state.handle_input_bytes(b"\x1b");
        assert!(state.overlay.is_none());
        state.handle_input_bytes(b"\x1b");
        assert_eq!(state.mode, ClientShellMode::Copy);
    }
}
