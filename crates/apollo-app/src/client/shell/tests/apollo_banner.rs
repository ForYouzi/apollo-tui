//! Local Apollo-only config noise is hidden; other client and endpoint warnings remain visible.

use super::*;

const APOLLO_ONLY: &str = "[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detect = \"urls\"\n";
const APOLLO_AND_TYPO: &str =
    "[ui]\nconfirm_close = false\ntpyo = 1\n[apollo.ui]\nlink_detect = \"urls\"\n";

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
            "apollo-apollo-banner-{name}-{}-{}.toml",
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

/// What a stock server shows for a config whose only issue is `[apollo]`.
fn stock_summary() -> String {
    crate::config::config_diagnostic_summary(&[
        "unknown config section [apollo]; ignoring section".to_string()
    ])
    .unwrap()
}

/// A shell built the way the client builds it at startup.
fn shell(local_process: bool) -> ClientShellState {
    shell_from(crate::config::load_with_apollo_banner(), local_process)
}

fn shell_from(
    (loaded, apollo_banner): (crate::config::LoadedConfig, Option<String>),
    local_process: bool,
) -> ClientShellState {
    let config = ClientShellConfig::from_config(&loaded.config)
        .with_startup_config_diagnostic(crate::config::config_diagnostic_summary(
            &loaded.diagnostics,
        ))
        .with_apollo_banner_check(local_process, apollo_banner);
    let mut state = ClientShellState::new(config);
    state.set_pane_surface(surface());
    state
}

fn set_endpoint_diagnostic(state: &mut ClientShellState, diagnostic: &str) {
    let mut projected = snapshot();
    projected.config_diagnostic = Some(diagnostic.to_string());
    state.set_snapshot(Box::new(projected));
}

/// The diagnostic without client-side filtering.
fn unchanged(state: &ClientShellState, endpoint: &str) -> Option<String> {
    crate::client::shell::config::merged_config_diagnostic(
        state.local_config_diagnostic.as_deref(),
        Some(endpoint),
    )
}

fn assert_hidden_in_apollo(state: &ClientShellState, summary: &str) {
    if crate::brand::IS_APOLLO {
        assert_eq!(state.config_diagnostic, None);
    } else {
        assert_eq!(state.config_diagnostic, unchanged(state, summary));
    }
}

fn assert_unchanged(state: &ClientShellState, endpoint: &str) {
    assert!(state.config_diagnostic.is_some());
    assert_eq!(state.config_diagnostic, unchanged(state, endpoint));
}

#[test]
fn local_only_apollo_banner_is_hidden() {
    let _config = TempConfig::new("only", APOLLO_ONLY);
    let mut state = shell(true);
    let summary = stock_summary();

    set_endpoint_diagnostic(&mut state, &summary);

    assert_hidden_in_apollo(&state, &summary);
}

#[test]
fn local_banner_with_an_extra_typo_is_shown_unchanged() {
    let _config = TempConfig::new("typo", APOLLO_AND_TYPO);
    let mut state = shell(true);
    let summary = stock_summary();

    set_endpoint_diagnostic(&mut state, &summary);

    assert_unchanged(&state, &summary);
}

#[test]
fn remote_client_process_banner_is_shown_unchanged() {
    let _config = TempConfig::new("remote-process", APOLLO_ONLY);
    let mut state = shell(false);
    let summary = stock_summary();

    set_endpoint_diagnostic(&mut state, &summary);

    assert_unchanged(&state, &summary);
}

#[test]
fn ssh_endpoint_banner_is_shown_unchanged() {
    let _config = TempConfig::new("ssh", APOLLO_ONLY);
    let mut state = shell(true);
    let summary = stock_summary();
    let profile = crate::client::endpoint::SavedSshEndpoint {
        id: crate::client::endpoint::ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "build".into(),
        session: "agents".into(),
        enabled: true,
    };
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);
    set_endpoint_diagnostic(&mut state, &summary);
    assert_hidden_in_apollo(&state, &summary);

    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.config_diagnostic = Some(summary.clone());
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));
    assert!(state.activate_endpoint_projection(&endpoint_id));

    assert_eq!(state.active_endpoint_id, endpoint_id);
    assert_unchanged(&state, &summary);
}

#[test]
fn endpoint_banner_that_differs_from_the_computed_summary_is_shown_unchanged() {
    let _config = TempConfig::new("differs", APOLLO_ONLY);
    let mut state = shell(true);
    let other = "config.toml has unknown keys; apollo config check";
    assert_ne!(other, stock_summary());

    set_endpoint_diagnostic(&mut state, other);

    assert_unchanged(&state, other);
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
fn reload_that_adds_a_typo_restores_the_banner() {
    let config = TempConfig::new("reload-typo", APOLLO_ONLY);
    let mut state = shell(true);
    let summary = stock_summary();
    set_endpoint_diagnostic(&mut state, &summary);
    assert_hidden_in_apollo(&state, &summary);

    config.write(APOLLO_AND_TYPO);
    state.reload_client_config();

    assert_unchanged(&state, &summary);

    config.write(APOLLO_ONLY);
    state.reload_client_config();

    assert_hidden_in_apollo(&state, &summary);
}

/// Suppression follows the content the reload parsed (A), not a later
/// read of the file (B).
#[test]
fn reload_suppression_follows_the_parsed_content_not_a_later_file() {
    let config = TempConfig::new("toctou-reload", APOLLO_AND_TYPO);
    let mut state = shell(true);
    let summary = stock_summary();
    set_endpoint_diagnostic(&mut state, &summary);
    assert_unchanged(&state, &summary);

    config.write(APOLLO_ONLY);
    let loaded = crate::config::load_live_config_with_apollo_banner();
    config.write(APOLLO_AND_TYPO);
    state.apply_reloaded_client_config(loaded);
    assert_hidden_in_apollo(&state, &summary);

    let loaded = crate::config::load_live_config_with_apollo_banner();
    config.write(APOLLO_ONLY);
    state.apply_reloaded_client_config(loaded);
    assert_unchanged(&state, &summary);
}

#[test]
fn startup_suppression_follows_the_parsed_content_not_a_later_file() {
    let config = TempConfig::new("toctou-startup", APOLLO_ONLY);
    let loaded = crate::config::load_with_apollo_banner();
    config.write(APOLLO_AND_TYPO);
    let mut state = shell_from(loaded, true);
    let summary = stock_summary();

    set_endpoint_diagnostic(&mut state, &summary);

    assert_hidden_in_apollo(&state, &summary);
}

#[test]
fn settings_choose_the_sidebar_side_and_move_it_at_once() {
    let config = TempConfig::new(
        "sidebar-side",
        "[ui]\nsidebar_start_collapsed = false\n\n[apollo.ui] # client only\nsidebar_side = \"right\"\ntab_separator = \"\"\n",
    );
    if !crate::brand::IS_APOLLO {
        return; // Only the client reads `[apollo]`.
    }
    let mut state = shell(true);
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
        frame.cells.iter().map(|cell| cell.symbol.as_str()).collect::<String>()
    };

    // Keyboard: the section opens on the side in use; Enter saves and moves it.
    state.open_settings_overlay();
    state.handle_input_bytes(b"\t");
    state.handle_input_bytes(b"\t");
    assert_eq!(selected(&state), 1);
    assert!(text(&mut state).contains("sidebar position"));
    assert!(state.layout(106, 30).sidebar.x > 0);
    state.handle_input_bytes(b"k");
    assert!(state.layout(106, 30).sidebar.x > 0, "moving the marker saves nothing");
    let applied = state.handle_input_bytes(b"\r");
    assert!(applied.repaint);
    assert_eq!(selected(&state), 0);
    assert_eq!(state.layout(106, 30).sidebar.x, 0);
    assert!(written().contains("[apollo.ui] # client only\nsidebar_side = \"left\"\ntab_separator"));
    assert_eq!(written().matches("[apollo.ui]").count(), 1);

    // Mouse: one click on a choice saves it.
    text(&mut state);
    let right = state.hits.settings_choices.iter().find(|(_, index)| *index == 1).unwrap().0;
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
    assert_eq!(parsed["apollo"]["ui"]["sidebar_side"].as_str(), Some("left"));
    assert_eq!(parsed["apollo"]["ui"]["tab_icons"]["default"].as_str(), Some("x"));
}
