use super::*;
use crate::config::AgentPanelSortConfig::{Priority, Spaces};

const NARROW: &[u8] = b"\x02\x1b[1;5D";
const WIDEN: &[u8] = b"\x02\x1b[1;5C";
const RESET: &[u8] = b"\x02\x1b[1;5H";
const SORT: &[u8] = b"\x02\x1b[17~";

fn display(config: &str, cols: u16) -> ClientShellState {
    let mut cfg = legacy_shell_config();
    let overrides: toml::Value = toml::from_str(config).unwrap();
    if let Some(ui) = overrides.get("ui").and_then(toml::Value::as_table) {
        // These geometry cases need an expanded sidebar unless they explicitly hide it.
        let parsed: Config = toml::from_str(config).unwrap();
        cfg.ui = parsed.ui;
        if !ui.contains_key("sidebar_start_collapsed") {
            cfg.ui.sidebar_start_collapsed = false;
        }
        if !ui.contains_key("sidebar_collapsed_mode") {
            cfg.ui.sidebar_collapsed_mode = SidebarCollapsedModeConfig::Compact;
        }
    }
    if overrides.get("keys").is_some() {
        cfg.keys = toml::from_str::<Config>(config).unwrap().keys;
    }
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&cfg));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(cols, 30).unwrap();
    state
}

#[test]
fn keyboard_display_resizes_by_one_clamps_and_resets_the_saved_override() {
    let path = std::env::temp_dir().join(format!(
        "apollo-display-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut state = display(
        "[ui]\nsidebar_width=26\nsidebar_min_width=25\nsidebar_max_width=27",
        106,
    );
    state.config.mouse_capture = false;
    state.config.preferences_path = Some(path.clone());
    let run = |s: &mut ClientShellState, keys: &[u8]| {
        let r = s.handle_input_bytes(keys);
        assert!(r.actions.is_empty() && r.requests.is_empty());
        r.resize
    };
    assert!(run(&mut state, WIDEN));
    assert_eq!(state.sidebar_width, 27);
    assert!(state.pane_surface.is_none());
    assert_eq!(preferences::load(&path).unwrap().sidebar_width, Some(27));
    state.set_pane_surface(surface());
    state.compose(106, 30).unwrap();
    assert!(!run(&mut state, WIDEN));
    assert!(state.pane_surface.is_some());
    assert!(run(&mut state, NARROW));
    assert_eq!(state.sidebar_width, 26);
    assert!(state.sidebar_width_manual);
    // Reset must clear the override even when the effective width already equals the default.
    run(&mut state, RESET);
    assert!(!state.sidebar_width_manual);
    assert_eq!(preferences::load(&path).unwrap().sidebar_width, None);
    assert!(run(&mut state, NARROW));
    assert_eq!(state.sidebar_width, 25);
    assert!(!run(&mut state, NARROW));
    assert!(run(&mut state, RESET));
    assert_eq!(state.sidebar_width, 26);
    assert!(!state.sidebar_width_manual);
    let sort = state.handle_input_bytes(SORT);
    assert!(!sort.resize && sort.actions.is_empty() && sort.requests.is_empty());
    assert_eq!(
        preferences::load(&path).unwrap().agent_panel_sort,
        Some(Priority)
    );
    let cfg =
        ClientShellConfig::from_config(&legacy_shell_config()).with_preferences_path(path.clone());
    assert_eq!(ClientShellState::new(cfg).config.agent_panel_sort, Priority);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn keyboard_display_uses_effective_width_and_never_steals_the_last_pane_column() {
    let mut state=display("[ui]\nsidebar_width=100\nsidebar_min_width=0\nsidebar_max_width=120\nmobile_width_threshold=1",40);
    assert_eq!(state.layout(40, 30).sidebar.width, 39);
    assert!(!state.handle_input_bytes(WIDEN).resize);
    assert!(state.handle_input_bytes(NARROW).resize);
    assert_eq!(state.sidebar_width, 38);
    state.config.sidebar_min_width = 80;
    assert!(!state.handle_input_bytes(NARROW).resize);
    assert!(!state.handle_input_bytes(WIDEN).resize);
    state.config.sidebar_min_width = 0;
    state.sidebar_width = 0;
    assert!(state.handle_input_bytes(WIDEN).resize);
    assert_eq!(state.sidebar_width, 1);
}

#[test]
fn keyboard_display_respects_surface_modes_server_views_and_keybindings() {
    for (config, cols) in [
        (
            "[ui]\nsidebar_start_collapsed=true\nsidebar_collapsed_mode='hidden'",
            106,
        ),
        ("[ui]\nsidebar_start_collapsed=true", 106),
        ("[ui]\nmobile_width_threshold=70", 60),
    ] {
        let mut s = display(config, cols);
        for k in [NARROW, WIDEN, RESET, SORT] {
            let r = s.handle_input_bytes(k);
            assert!(!r.resize && r.requests.is_empty() && r.actions.is_empty());
        }
        assert_eq!(s.config.agent_panel_sort, Spaces);
        assert!(!s.agent_panel_sort_manual && !s.sidebar_width_manual);
    }
    let mut s = display("", 106);
    s.config.mouse_capture = false;
    s.agent_scroll = 5;
    let sort = s.handle_input_bytes(SORT);
    assert!(sort.repaint && !sort.resize);
    assert_eq!(s.config.agent_panel_sort, Priority);
    assert_eq!(s.agent_scroll, 0);
    s.handle_input_bytes(SORT);
    assert_eq!(s.config.agent_panel_sort, Spaces);
    let mut snap = snapshot();
    snap.revision += 1;
    snap.agent_view_label = Some("custom".into());
    s.set_snapshot(Box::new(snap));
    s.handle_input_bytes(SORT);
    assert_eq!(s.config.agent_panel_sort, Spaces);
    let mut s = display("[keys]\nprefix='ctrl+q'\ndetach='prefix+ctrl+right'", 106);
    assert!(s.handle_input_bytes(b"\x11\x1b[1;5C").detach);
    assert!(!s.sidebar_width_manual);
    s.handle_raw_events(vec![crate::raw_input::RawInputEvent::Key(
        crate::input::TerminalKey::new(KeyCode::Esc, KeyModifiers::NONE),
    )]);
    let bare = s.handle_input_bytes(b"\x1b[1;5C");
    assert!(matches!(
        bare.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { .. }]
    ));
}

#[test]
fn keyboard_display_requires_both_a_snapshot_and_a_composed_size() {
    for waiting_for_snapshot in [true, false] {
        let mut state =
            ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
        if waiting_for_snapshot {
            state.compose(106, 30).expect("waiting frame");
            assert!(state.snapshot.is_none() && state.last_composed_size == Some((106, 30)));
        } else {
            state.set_snapshot(Box::new(snapshot()));
            state.set_pane_surface(surface());
            assert!(state.snapshot.is_some() && state.last_composed_size.is_none());
        }
        // A saved, nondefault width makes an accidental reset observable.
        state.sidebar_width = 28;
        state.sidebar_width_manual = true;
        state.agent_scroll = 5;
        for key in [NARROW, WIDEN, RESET, SORT] {
            let out = state.handle_input_bytes(key);
            assert!(!out.resize && out.requests.is_empty() && out.actions.is_empty());
            assert_eq!(state.sidebar_width, 28);
            assert!(state.sidebar_width_manual);
            assert_eq!(state.config.agent_panel_sort, Spaces);
            assert!(!state.agent_panel_sort_manual);
            assert_eq!(state.agent_scroll, 5);
        }
    }
}

/// macOS takes Ctrl+Left/Right for Mission Control, so Shift works too (#131).
#[test]
fn keyboard_display_shift_arrows_resize_like_ctrl_arrows() {
    const SHIFT_NARROW: &[u8] = b"\x02\x1b[1;2D";
    const SHIFT_WIDEN: &[u8] = b"\x02\x1b[1;2C";
    let mut s = display("[ui]\nsidebar_width=26", 106);
    assert!(s.handle_input_bytes(SHIFT_WIDEN).resize);
    assert_eq!(s.sidebar_width, 27);
    assert!(s.handle_input_bytes(SHIFT_NARROW).resize);
    assert!(s.handle_input_bytes(NARROW).resize);
    assert_eq!(s.sidebar_width, 25);

    let label = |s: &ClientShellState| {
        s.config
            .command_help()
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .find(|(_, label)| label.starts_with("widen sidebar"))
            .unwrap()
            .0
    };
    assert_eq!(label(&s), "prefix+shift+right / prefix+ctrl+right");

    // A user binding hides only the key it takes.
    let mut s = display("[keys]\nprefix='ctrl+b'\ndetach='prefix+shift+right'", 106);
    assert_eq!(label(&s), "prefix+ctrl+right");
    assert!(s.handle_input_bytes(SHIFT_WIDEN).detach);
    assert!(!s.sidebar_width_manual);
    assert!(s.handle_input_bytes(WIDEN).resize);
}

#[test]
fn the_help_lists_every_prefix_and_the_keys_in_use() {
    let config = legacy_shell_config_with(
        "[keys]\nprefix = ['ctrl+space', 'ctrl+s']\nswap_pane_left = ['prefix+f2', 'ctrl+f3']\nswap_pane_right = ''",
    );
    let help = ClientShellConfig::from_config(&config).command_help();
    let all: Vec<_> = help.into_iter().flat_map(|(_, entries)| entries).collect();
    assert_eq!(all[0].0, "ctrl+space / ctrl+s");
    assert_eq!(all[0].1, crate::input::CONTROL_MODE_HELP);
    let keys = |label: &str| {
        let found = all
            .iter()
            .find(|(_, shown)| shown.to_lowercase().starts_with(label));
        found.unwrap_or_else(|| panic!("no {label}")).0.as_str()
    };
    assert_eq!(keys("swap pane left"), "prefix+f2 / ctrl+f3");
    assert_eq!(keys("swap pane right"), "unset");
}
