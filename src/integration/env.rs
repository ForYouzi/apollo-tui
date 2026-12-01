use std::io;
use std::path::PathBuf;
#[cfg(test)]
use std::sync::{Mutex, MutexGuard, OnceLock};

use portable_pty::CommandBuilder;

pub(crate) const PANE_ID_ENV_VAR: &str = crate::brand::PANE_ID_ENV;
pub(crate) const TAB_ID_ENV_VAR: &str = crate::brand::TAB_ID_ENV;
pub(crate) const WORKSPACE_ID_ENV_VAR: &str = crate::brand::WORKSPACE_ID_ENV;

pub(crate) const PI_CODING_AGENT_DIR_ENV_VAR: &str = "PI_CODING_AGENT_DIR";
pub(crate) const OMP_CONFIG_DIR_ENV_VAR: &str = "PI_CONFIG_DIR";
pub(crate) const CLAUDE_CONFIG_DIR_ENV_VAR: &str = "CLAUDE_CONFIG_DIR";
pub(crate) const CODEX_HOME_ENV_VAR: &str = "CODEX_HOME";
pub(crate) const KIMI_CODE_HOME_ENV_VAR: &str = "KIMI_CODE_HOME";
pub(crate) const COPILOT_HOME_ENV_VAR: &str = "COPILOT_HOME";
pub(crate) const QODERCLI_CONFIG_DIR_ENV_VAR: &str = "QODER_CONFIG_DIR";
pub(crate) const QWEN_HOME_ENV_VAR: &str = "QWEN_HOME";
pub(crate) const CURSOR_CONFIG_DIR_ENV_VAR: &str = "CURSOR_CONFIG_DIR";
pub(crate) const ANTIGRAVITY_CLI_CONFIG_DIR_ENV_VAR: &str = "ANTIGRAVITY_CLI_CONFIG_DIR";
pub(crate) const GROK_CONFIG_DIR_ENV_VAR: &str = "GROK_CONFIG_DIR";
/// The grok CLI's own config-home override (documented alongside
/// `$GROK_HOME/config.toml` and `$GROK_HOME/auth.json`).
pub(crate) const GROK_HOME_ENV_VAR: &str = "GROK_HOME";
pub(crate) const HERMES_HOME_ENV_VAR: &str = "HERMES_HOME";
pub(crate) const OPENCODE_CONFIG_DIR_ENV_VAR: &str = "OPENCODE_CONFIG_DIR";

pub(crate) fn apply_pane_base_env(cmd: &mut CommandBuilder) {
    if let Ok(executable) = crate::platform::launch_executable() {
        cmd.env(crate::brand::BIN_PATH_ENV, executable);
    }
    // A pane always names this server's own session, whatever its base env
    // (inherited, or a Windows registry overlay) or launch env says.
    match crate::session::active_name() {
        Some(session) => cmd.env(crate::session::SESSION_ENV_VAR, session),
        None => cmd.env_remove(crate::session::SESSION_ENV_VAR),
    }
}

/// Whether `key` starts with `HERDR_`, folding ASCII case when `ignore_case`.
fn herdr_prefix_matches(key: &std::ffi::OsStr, ignore_case: bool) -> bool {
    const PREFIX: &[u8] = b"HERDR_";
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        std::borrow::Cow::Borrowed(key.as_bytes())
    };
    // The prefix is ASCII, so a lossy view keeps it intact.
    #[cfg(not(unix))]
    let bytes = match key.to_string_lossy() {
        std::borrow::Cow::Borrowed(text) => std::borrow::Cow::Borrowed(text.as_bytes()),
        std::borrow::Cow::Owned(text) => std::borrow::Cow::Owned(text.into_bytes()),
    };
    match bytes.get(..PREFIX.len()) {
        Some(head) if ignore_case => head.eq_ignore_ascii_case(PREFIX),
        Some(head) => head == PREFIX,
        None => false,
    }
}

/// Whether `key` names a stock herdr variable. Windows env names are
/// case-insensitive, so `herdr_env` there is the same variable as `HERDR_ENV`.
fn is_herdr_key(key: &std::ffi::OsStr) -> bool {
    herdr_prefix_matches(key, cfg!(windows))
}

/// Removes every `HERDR_*` key a pane would get: inherited from this process
/// or present in `cmd`'s full env (launch env, Windows registry overlay),
/// including keys and values that are not Unicode.
pub(crate) fn scrub_herdr_env(cmd: &mut CommandBuilder) {
    let mut keys: Vec<std::ffi::OsString> = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| is_herdr_key(key))
        .collect();
    keys.extend(
        cmd.iter_full_env_os()
            .filter(|(key, _)| is_herdr_key(key))
            .map(|(key, _)| key.to_os_string()),
    );
    for key in keys {
        cmd.env_remove(key);
    }
}

/// `scrub_herdr_env` for a `std::process::Command`.
pub(crate) fn scrub_herdr_command_env(cmd: &mut std::process::Command) {
    let mut keys: Vec<std::ffi::OsString> = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| is_herdr_key(key))
        .collect();
    keys.extend(
        cmd.get_envs()
            .filter(|(key, value)| value.is_some() && is_herdr_key(key))
            .map(|(key, _)| key.to_os_string()),
    );
    for key in keys {
        cmd.env_remove(key);
    }
}

pub(crate) fn pi_extension_dir() -> io::Result<PathBuf> {
    Ok(
        config_dir_from_env_or_home(PI_CODING_AGENT_DIR_ENV_VAR, &[".pi", "agent"])?
            .join("extensions"),
    )
}

pub(crate) fn omp_extension_dir() -> io::Result<PathBuf> {
    if let Some(value) =
        std::env::var_os(PI_CODING_AGENT_DIR_ENV_VAR).filter(|value| !value.is_empty())
    {
        return expand_tilde_path(PathBuf::from(value)).map(|path| path.join("extensions"));
    }

    let config_dir = std::env::var_os(OMP_CONFIG_DIR_ENV_VAR)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| ".omp".into());
    Ok(home_dir()?
        .join(config_dir)
        .join("agent")
        .join("extensions"))
}

pub(crate) fn claude_dir() -> io::Result<PathBuf> {
    config_dir_from_env_or_home(CLAUDE_CONFIG_DIR_ENV_VAR, &[".claude"])
}

pub(crate) fn codex_dir() -> io::Result<PathBuf> {
    config_dir_from_env_or_home(CODEX_HOME_ENV_VAR, &[".codex"])
}

pub(crate) fn kimi_dir() -> io::Result<PathBuf> {
    config_dir_from_env_or_home(KIMI_CODE_HOME_ENV_VAR, &[".kimi-code"])
}

pub(crate) fn copilot_dir() -> io::Result<PathBuf> {
    config_dir_from_env_or_home(COPILOT_HOME_ENV_VAR, &[".copilot"])
}

pub(crate) fn devin_dir() -> io::Result<PathBuf> {
    if let Some(value) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return expand_tilde_path(PathBuf::from(value)).map(|path| path.join("devin"));
    }

    #[cfg(windows)]
    if let Some(value) = std::env::var_os("APPDATA").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(value).join("devin"));
    }

    Ok(home_dir()?.join(".config").join("devin"))
}

pub(crate) fn droid_dir() -> io::Result<PathBuf> {
    Ok(home_dir()?.join(".factory"))
}

pub(crate) fn config_dir_from_env_or_home(
    env_var: &str,
    home_relative_segments: &[&str],
) -> io::Result<PathBuf> {
    if let Some(value) = std::env::var_os(env_var).filter(|value| !value.is_empty()) {
        return expand_tilde_path(PathBuf::from(value));
    }

    let mut path = home_dir()?;
    for segment in home_relative_segments {
        path.push(segment);
    }
    Ok(path)
}

pub(crate) fn expand_tilde_path(path: PathBuf) -> io::Result<PathBuf> {
    let Some(raw) = path.to_str() else {
        return Ok(path);
    };

    if raw == "~" {
        return home_dir();
    }

    if let Some(rest) = raw
        .strip_prefix("~/")
        .or_else(|| raw.strip_prefix("~\\"))
        .or_else(|| raw.strip_prefix('~'))
    {
        return Ok(home_dir()?.join(rest));
    }

    Ok(path)
}

fn xdg_config_dir() -> io::Result<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        Some(value) => Ok(PathBuf::from(value)),
        None => Ok(home_dir()?.join(".config")),
    }
}

pub(crate) fn opencode_dir() -> io::Result<PathBuf> {
    if let Some(value) =
        std::env::var_os(OPENCODE_CONFIG_DIR_ENV_VAR).filter(|value| !value.is_empty())
    {
        return Ok(PathBuf::from(value));
    }

    Ok(xdg_config_dir()?.join("opencode"))
}

pub(crate) fn opencode_state_dir() -> io::Result<PathBuf> {
    if let Some(value) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        return expand_tilde_path(PathBuf::from(value)).map(|path| path.join("opencode"));
    }

    Ok(home_dir()?.join(".local/state/opencode"))
}

pub(crate) fn kilo_dir() -> io::Result<PathBuf> {
    Ok(xdg_config_dir()?.join("kilo"))
}

pub(crate) fn hermes_dir() -> io::Result<PathBuf> {
    if let Some(value) = std::env::var_os(HERMES_HOME_ENV_VAR).filter(|value| !value.is_empty()) {
        return expand_tilde_path(PathBuf::from(value));
    }

    #[cfg(windows)]
    {
        let explicit_home = std::env::var_os("HOME").filter(|value| !value.is_empty());
        let profile = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty());
        if let Some(home) = explicit_home.filter(|home| profile.as_ref() != Some(home)) {
            return Ok(PathBuf::from(home).join(".hermes"));
        }
        if let Some(local_app_data) =
            std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())
        {
            return Ok(PathBuf::from(local_app_data).join("hermes"));
        }
    }

    Ok(home_dir()?.join(".hermes"))
}

pub(crate) fn hermes_plugin_dir() -> io::Result<PathBuf> {
    Ok(hermes_dir()?
        .join("plugins")
        .join(super::HERMES_PLUGIN_INSTALL_NAME))
}

pub(crate) fn qodercli_dir() -> io::Result<PathBuf> {
    config_dir_from_env_or_home(QODERCLI_CONFIG_DIR_ENV_VAR, &[".qoder"])
}

pub(crate) fn qwen_dir() -> io::Result<PathBuf> {
    config_dir_from_env_or_home(QWEN_HOME_ENV_VAR, &[".qwen"])
}

pub(crate) fn letta_dir() -> io::Result<PathBuf> {
    Ok(home_dir()?.join(".letta"))
}

pub(crate) fn cursor_dir() -> io::Result<PathBuf> {
    config_dir_from_env_or_home(CURSOR_CONFIG_DIR_ENV_VAR, &[".cursor"])
}

pub(crate) fn mastracode_dir() -> io::Result<PathBuf> {
    Ok(home_dir()?.join(".mastracode"))
}

pub(crate) fn antigravity_cli_dir() -> io::Result<PathBuf> {
    // Antigravity CLI discovers global customizations (hooks.json included)
    // from ~/.gemini/config; ~/.gemini/antigravity-cli holds runtime data and
    // is never read for hooks.
    config_dir_from_env_or_home(ANTIGRAVITY_CLI_CONFIG_DIR_ENV_VAR, &[".gemini", "config"])
}

pub(crate) fn grok_dir() -> io::Result<PathBuf> {
    // GROK_CONFIG_DIR is a herdr-level override only (primarily a test
    // seam); the grok CLI does not honor it, so it stays first and explicit.
    if let Some(value) = std::env::var_os(GROK_CONFIG_DIR_ENV_VAR).filter(|value| !value.is_empty())
    {
        return expand_tilde_path(PathBuf::from(value));
    }
    // The grok CLI honors GROK_HOME as its config home (config.toml,
    // auth.json, hooks/); mirror it so hook installs land where grok looks.
    config_dir_from_env_or_home(GROK_HOME_ENV_VAR, &[".grok"])
}

pub(crate) fn home_dir() -> io::Result<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(home));
    }

    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
            return Ok(PathBuf::from(profile));
        }
        if let (Some(drive), Some(path)) = (
            std::env::var_os("HOMEDRIVE").filter(|value| !value.is_empty()),
            std::env::var_os("HOMEPATH").filter(|value| !value.is_empty()),
        ) {
            let mut home = PathBuf::from(drive);
            home.push(path);
            return Ok(home);
        }
    }

    Err(io::Error::other(
        "home directory is not set; cannot locate home directory",
    ))
}

#[cfg(test)]
pub(crate) struct IntegrationEnvLock {
    _guard: MutexGuard<'static, ()>,
    #[cfg(windows)]
    appdata: Option<std::ffi::OsString>,
}

#[cfg(test)]
impl Drop for IntegrationEnvLock {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(appdata) = self.appdata.take() {
            std::env::set_var("APPDATA", appdata);
        } else {
            std::env::remove_var("APPDATA");
        }
    }
}

#[cfg(test)]
pub(crate) fn integration_env_lock() -> IntegrationEnvLock {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let guard = LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
    IntegrationEnvLock {
        _guard: guard,
        #[cfg(windows)]
        appdata: std::env::var_os("APPDATA"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value that is not valid Unicode on this OS.
    #[cfg(any(unix, windows))]
    fn non_unicode_value() -> std::ffi::OsString {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            std::ffi::OsStr::from_bytes(b"pro\xffbe").to_os_string()
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0x70, 0xd800, 0x65])
        }
    }

    /// Builder entries the parent env does not have (a Windows registry
    /// overlay, or a launch env value) are scrubbed even when their value is
    /// not Unicode, which `iter_full_env_as_str` skips.
    #[cfg(any(unix, windows))]
    #[test]
    fn scrub_removes_builder_only_keys_with_non_unicode_values() {
        let value = non_unicode_value();
        assert!(value.to_str().is_none());
        let mut cmd = CommandBuilder::new("shell");
        cmd.env("HERDR_REGISTRY_ONLY", &value);
        cmd.env("APOLLO_KEEP", &value);
        assert!(std::env::var_os("HERDR_REGISTRY_ONLY").is_none());

        scrub_herdr_env(&mut cmd);

        assert!(cmd.get_env("HERDR_REGISTRY_ONLY").is_none());
        assert_eq!(cmd.get_env("APOLLO_KEEP"), Some(value.as_os_str()));
    }

    #[test]
    fn herdr_prefix_matching_follows_platform_case_rules() {
        use std::ffi::OsStr;
        for key in ["HERDR_ENV", "HERDR_"] {
            assert!(herdr_prefix_matches(OsStr::new(key), false), "{key}");
            assert!(herdr_prefix_matches(OsStr::new(key), true), "{key}");
        }
        // Windows env lookup is case-insensitive: these reach children as HERDR_*.
        for key in ["herdr_env", "Herdr_Pane_Id", "hErDr_x"] {
            assert!(!herdr_prefix_matches(OsStr::new(key), false), "{key}");
            assert!(herdr_prefix_matches(OsStr::new(key), true), "{key}");
        }
        for key in ["HERDR", "XHERDR_ENV", "APOLLO_ENV", "herd_x", ""] {
            assert!(!herdr_prefix_matches(OsStr::new(key), false), "{key}");
            assert!(!herdr_prefix_matches(OsStr::new(key), true), "{key}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            assert!(herdr_prefix_matches(
                OsStr::from_bytes(b"HERDR_\xff"),
                false
            ));
            assert!(herdr_prefix_matches(OsStr::from_bytes(b"herdr_\xff"), true));
            assert!(!herdr_prefix_matches(
                OsStr::from_bytes(b"\xffHERDR_"),
                true
            ));
        }
        assert_eq!(
            is_herdr_key(OsStr::new("herdr_env")),
            cfg!(windows),
            "only Windows folds case"
        );
    }

    #[test]
    fn opencode_state_dir_defaults_to_local_state() {
        let _lock = integration_env_lock();
        let original = std::env::var_os("XDG_STATE_HOME");
        std::env::remove_var("XDG_STATE_HOME");
        let expected = home_dir().unwrap().join(".local/state/opencode");
        assert_eq!(opencode_state_dir().unwrap(), expected);
        match original {
            Some(value) => std::env::set_var("XDG_STATE_HOME", value),
            None => std::env::remove_var("XDG_STATE_HOME"),
        }
    }

    #[test]
    fn opencode_state_dir_honors_xdg_state_home() {
        let _lock = integration_env_lock();
        let original = std::env::var_os("XDG_STATE_HOME");
        let xdg = std::env::temp_dir().join("herdr-xdg-state");
        std::env::set_var("XDG_STATE_HOME", &xdg);
        assert_eq!(opencode_state_dir().unwrap(), xdg.join("opencode"));
        match original {
            Some(value) => std::env::set_var("XDG_STATE_HOME", value),
            None => std::env::remove_var("XDG_STATE_HOME"),
        }
    }
}
