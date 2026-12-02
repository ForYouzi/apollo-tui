//! apollo never hides the local endpoint's config banner. When a stock
//! server's sole complaint about the shared config is `[apollo]` and apollo's
//! own parse is clean, apollo annotates the banner so it explains itself; a
//! stock summary cannot tell `[apollo]` alone from `[apollo]` plus a real
//! warning, so the banner always stays. The stock herdr bin never annotates.

use super::*;

const APOLLO_ONLY: &str = "[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detect = \"urls\"\n";
const APOLLO_AND_TYPO: &str =
    "[ui]\nconfirm_close = false\ntpyo = 1\n[apollo.ui]\nlink_detect = \"urls\"\n";
const ANNOTATION: &str = " ([apollo] is apollo's section; stock herdr ignores it)";

/// A temp `HERDR_CONFIG_PATH`, held under the config env lock until dropped.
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
            "herdr-apollo-banner-{name}-{}-{}.toml",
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

/// The banner as stock herdr would show it, with no apollo annotation.
fn unchanged(state: &ClientShellState, endpoint: &str) -> Option<String> {
    crate::client::shell::config::merged_config_diagnostic(
        state.local_config_diagnostic.as_deref(),
        Some(endpoint),
    )
}

/// The banner stays visible, keeps the stock summary, and in apollo carries
/// the annotation.
fn assert_annotated_in_apollo(state: &ClientShellState, summary: &str) {
    if crate::brand::IS_APOLLO {
        let shown = state.config_diagnostic.as_deref().expect("banner shown");
        assert!(shown.contains(summary), "{shown}");
        assert_eq!(shown, format!("{summary}{ANNOTATION}"));
    } else {
        assert_eq!(state.config_diagnostic, unchanged(state, summary));
    }
}

fn assert_unchanged(state: &ClientShellState, endpoint: &str) {
    let shown = state.config_diagnostic.as_deref().expect("banner shown");
    assert!(!shown.contains(ANNOTATION), "{shown}");
    assert_eq!(state.config_diagnostic, unchanged(state, endpoint));
}

#[test]
fn local_only_apollo_banner_is_shown_annotated() {
    let _config = TempConfig::new("only", APOLLO_ONLY);
    let mut state = shell(true);
    let summary = stock_summary();

    set_endpoint_diagnostic(&mut state, &summary);

    assert_annotated_in_apollo(&state, &summary);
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
    assert_annotated_in_apollo(&state, &summary);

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
    let other = "config.toml has unknown keys; herdr config check";
    assert_ne!(other, stock_summary());

    set_endpoint_diagnostic(&mut state, other);

    assert_unchanged(&state, other);
}

#[test]
fn reload_that_adds_a_typo_drops_the_annotation() {
    let config = TempConfig::new("reload-typo", APOLLO_ONLY);
    let mut state = shell(true);
    let summary = stock_summary();
    set_endpoint_diagnostic(&mut state, &summary);
    assert_annotated_in_apollo(&state, &summary);

    config.write(APOLLO_AND_TYPO);
    state.reload_client_config();

    assert_unchanged(&state, &summary);

    config.write(APOLLO_ONLY);
    state.reload_client_config();

    assert_annotated_in_apollo(&state, &summary);
}

/// The annotation follows the content the reload parsed (A), not a later
/// read of the file (B).
#[test]
fn reload_annotation_follows_the_parsed_content_not_a_later_file() {
    let config = TempConfig::new("toctou-reload", APOLLO_AND_TYPO);
    let mut state = shell(true);
    let summary = stock_summary();
    set_endpoint_diagnostic(&mut state, &summary);
    assert_unchanged(&state, &summary);

    config.write(APOLLO_ONLY);
    let loaded = crate::config::load_live_config_with_apollo_banner();
    config.write(APOLLO_AND_TYPO);
    state.apply_reloaded_client_config(loaded);
    assert_annotated_in_apollo(&state, &summary);

    let loaded = crate::config::load_live_config_with_apollo_banner();
    config.write(APOLLO_ONLY);
    state.apply_reloaded_client_config(loaded);
    assert_unchanged(&state, &summary);
}

#[test]
fn startup_annotation_follows_the_parsed_content_not_a_later_file() {
    let config = TempConfig::new("toctou-startup", APOLLO_ONLY);
    let loaded = crate::config::load_with_apollo_banner();
    config.write(APOLLO_AND_TYPO);
    let mut state = shell_from(loaded, true);
    let summary = stock_summary();

    set_endpoint_diagnostic(&mut state, &summary);

    assert_annotated_in_apollo(&state, &summary);
}
