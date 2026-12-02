//! apollo hides the local endpoint's config banner only when a stock server's
//! sole complaint about the shared config is `[apollo]`, and apollo's own
//! parse of that file is clean. The stock herdr bin always shows it, so every
//! test expects "hidden" only when `IS_APOLLO`.

use super::*;

const APOLLO_ONLY: &str = "[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detect = \"urls\"\n";
const APOLLO_AND_TYPO: &str =
    "[ui]\nconfirm_close = false\ntpyo = 1\n[apollo.ui]\nlink_detect = \"urls\"\n";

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
    let loaded = Config::load();
    let config = ClientShellConfig::from_config(&loaded.config)
        .with_startup_config_diagnostic(crate::config::config_diagnostic_summary(
            &loaded.diagnostics,
        ))
        .with_apollo_banner_check(local_process);
    let mut state = ClientShellState::new(config);
    state.set_pane_surface(surface());
    state
}

fn set_endpoint_diagnostic(state: &mut ClientShellState, diagnostic: &str) {
    let mut projected = snapshot();
    projected.config_diagnostic = Some(diagnostic.to_string());
    state.set_snapshot(Box::new(projected));
}

/// `None` in apollo, where the banner is hidden; the banner in stock herdr.
fn hidden_in_apollo(banner: &str) -> Option<String> {
    (!crate::brand::IS_APOLLO).then(|| banner.to_string())
}

#[test]
fn local_only_apollo_banner_is_hidden() {
    let _config = TempConfig::new("only", APOLLO_ONLY);
    let mut state = shell(true);
    let summary = stock_summary();

    set_endpoint_diagnostic(&mut state, &summary);

    assert_eq!(state.config_diagnostic, hidden_in_apollo(&summary));
}

#[test]
fn local_banner_with_an_extra_typo_is_shown() {
    let _config = TempConfig::new("typo", APOLLO_AND_TYPO);
    let mut state = shell(true);
    let summary = stock_summary();

    set_endpoint_diagnostic(&mut state, &summary);

    let shown = state.config_diagnostic.expect("banner shown");
    assert!(shown.ends_with(&format!("endpoint: {summary}")), "{shown}");
}

#[test]
fn remote_client_process_banner_is_shown() {
    let _config = TempConfig::new("remote-process", APOLLO_ONLY);
    let mut state = shell(false);
    let summary = stock_summary();

    set_endpoint_diagnostic(&mut state, &summary);

    assert_eq!(state.config_diagnostic.as_deref(), Some(summary.as_str()));
}

#[test]
fn ssh_endpoint_banner_is_shown() {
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
    assert_eq!(state.config_diagnostic, hidden_in_apollo(&summary));

    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.config_diagnostic = Some(summary.clone());
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));
    assert!(state.activate_endpoint_projection(&endpoint_id));

    assert_eq!(state.active_endpoint_id, endpoint_id);
    assert_eq!(state.config_diagnostic.as_deref(), Some(summary.as_str()));
}

#[test]
fn endpoint_banner_that_differs_from_the_computed_summary_is_shown() {
    let _config = TempConfig::new("differs", APOLLO_ONLY);
    let mut state = shell(true);
    let other = "config.toml has unknown keys; herdr config check";
    assert_ne!(other, stock_summary());

    set_endpoint_diagnostic(&mut state, other);

    assert_eq!(state.config_diagnostic.as_deref(), Some(other));
}

#[test]
fn reload_that_adds_a_typo_shows_the_banner() {
    let config = TempConfig::new("reload-typo", APOLLO_ONLY);
    let mut state = shell(true);
    let summary = stock_summary();
    set_endpoint_diagnostic(&mut state, &summary);
    assert_eq!(state.config_diagnostic, hidden_in_apollo(&summary));

    config.write(APOLLO_AND_TYPO);
    state.reload_client_config();

    let shown = state.config_diagnostic.clone().expect("banner shown");
    assert!(shown.ends_with(&format!("endpoint: {summary}")), "{shown}");

    config.write(APOLLO_ONLY);
    state.reload_client_config();

    assert_eq!(state.config_diagnostic, hidden_in_apollo(&summary));
}
