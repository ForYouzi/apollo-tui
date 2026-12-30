//! The settings file of a window: what it writes there, and what it says about it.

use super::*;

/// A temp `APOLLO_CONFIG_PATH`, held under the config env lock until dropped.
struct TempConfig {
    path: std::path::PathBuf,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl TempConfig {
    fn new(name: &str, content: &str) -> Self {
        let guard = crate::config::test_config_env_lock()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = std::env::temp_dir().join(format!(
            "apollo-settings-file-{name}-{}-{}.toml",
            env!("CARGO_BIN_NAME"),
            std::process::id()
        ));
        std::fs::write(&path, content).unwrap();
        std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path);
        Self {
            path,
            _guard: guard,
        }
    }

    fn write(&self, content: &str) {
        std::fs::write(&self.path, content).unwrap();
    }
}

impl Drop for TempConfig {
    fn drop(&mut self) {
        std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A shell built the way the client builds it at startup.
fn shell() -> ClientShellState {
    let loaded = Config::load();
    let config = ClientShellConfig::from_config(&loaded.config)
        .with_startup_config_diagnostic(crate::config::config_diagnostic_summary(
            &loaded.diagnostics,
        ))
        .with_local_process(true);
    let mut state = ClientShellState::new(config);
    state.set_pane_surface(surface());
    state
}

#[test]
fn a_damaged_layout_stands_before_what_client_and_endpoint_both_say() {
    use crate::client::shell::config::merged_config_diagnostic as merged;
    let (keys, layout) = ("config.toml has unknown keys", "the saved layout is lost");
    let both = format!("{layout}\n{keys}");
    let shown = |endpoint| merged(Some(keys), Some(endpoint)).unwrap();
    assert_eq!(shown(&both), format!("{layout}\nclient + endpoint: {keys}"));
    assert_eq!(shown(keys), format!("client + endpoint: {keys}"));
    assert_eq!(shown(layout), format!("client: {keys}\nendpoint: {layout}"));
    assert_eq!(merged(None, Some(&both)), Some(both));
}

#[test]
fn settings_choose_the_sidebar_side_and_move_it_at_once() {
    let config = TempConfig::new(
        "sidebar-side",
        "[ui]\nsidebar_start_collapsed = false\n\n[apollo.ui] # client only\nsidebar_side = \"right\"\ntab_separator = \"\"\n",
    );
    let mut state = shell();
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    let written = || std::fs::read_to_string(&config.path).unwrap();
    let selected = |state: &ClientShellState| match state.overlay.as_ref() {
        Some(ClientShellOverlay::Settings(settings)) => {
            assert_eq!(settings.section, ClientSettingsSection::Sidebar);
            settings.selected
        }
        _ => panic!("Settings should stay open"),
    };
    let text = |state: &mut ClientShellState| {
        let frame = state.compose(106, 30).unwrap();
        frame
            .cells
            .iter()
            .map(|cell| cell.symbol.as_str())
            .collect::<String>()
    };

    // Keyboard: the section opens on the side in use; Enter saves and moves it.
    state.open_settings_overlay();
    state.handle_input_bytes(b"\t");
    state.handle_input_bytes(b"\t");
    assert_eq!(selected(&state), 1);
    assert!(text(&mut state).contains("sidebar position"));
    assert!(state.layout(106, 30).sidebar.x > 0);
    state.handle_input_bytes(b"k");
    assert!(
        state.layout(106, 30).sidebar.x > 0,
        "moving the marker saves nothing"
    );
    let applied = state.handle_input_bytes(b"\r");
    assert!(applied.repaint);
    assert_eq!(selected(&state), 0);
    assert_eq!(state.layout(106, 30).sidebar.x, 0);
    assert!(written().contains("[apollo.ui] # client only\nsidebar_side = \"left\"\ntab_separator"));
    assert_eq!(written().matches("[apollo.ui]").count(), 1);

    // Mouse: one click on a choice saves it.
    text(&mut state);
    let right = state
        .hits
        .settings_choices
        .iter()
        .find(|(_, index)| *index == 1)
        .unwrap()
        .0;
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: right.x + 2,
        row: right.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert_eq!(selected(&state), 1);
    assert!(state.layout(106, 30).sidebar.x > 0);
    assert!(written().contains("sidebar_side = \"right\""));

    // A file without the table gets it, and stays valid.
    config.write("[ui]\nsidebar_start_collapsed = false\n[apollo.ui.tab_icons]\ndefault = \"x\"\n");
    state.handle_input_bytes(b"k");
    state.handle_input_bytes(b"\r");
    assert_eq!(state.layout(106, 30).sidebar.x, 0);
    let parsed: toml::Value = toml::from_str(&written()).unwrap();
    assert_eq!(
        parsed["apollo"]["ui"]["sidebar_side"].as_str(),
        Some("left")
    );
    assert_eq!(
        parsed["apollo"]["ui"]["tab_icons"]["default"].as_str(),
        Some("x")
    );
}
