use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

pub const SESSION_ENV_VAR: &str = "APOLLO_SESSION";
pub const DEFAULT_SESSION_NAME: &str = "default";

const MAX_SESSION_NAME_LEN: usize = 64;
const MAX_CORE_SESSION_NAME_LEN: usize = 32;

static EXPLICIT_SESSION_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionInfo {
    pub name: String,
    pub default: bool,
    pub running: bool,
    /// What core says: also `unknown`, when it can't tell.
    pub state: crate::core::sessions::State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_error: Option<String>,
    pub socket_path: String,
    pub session_dir: String,
}

pub fn configure_from_args(args: &[String]) -> Result<Vec<String>, String> {
    let mut cleaned = Vec::with_capacity(args.len());
    if let Some(program) = args.first() {
        cleaned.push(program.clone());
    }

    if args.get(1).map(String::as_str) == Some("session")
        && args.get(2).map(String::as_str) == Some("attach")
    {
        if matches!(
            args.get(3).map(String::as_str),
            Some("help" | "--help" | "-h")
        ) {
            return Ok(args.to_vec());
        }
        let Some(name) = args.get(3) else {
            return Err("usage: apollo session attach <name>".to_string());
        };
        if args.len() != 4 {
            return Err("usage: apollo session attach <name>".to_string());
        }
        apply_explicit_name(name)?;
        return Ok(cleaned);
    }

    let mut requested_session = None;
    let mut index = 1;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            cleaned.extend_from_slice(&args[index..]);
            break;
        }
        if arg == "--session" {
            let Some(value) = args.get(index + 1) else {
                return Err("missing value for --session".to_string());
            };
            requested_session = Some(value.clone());
            index += 2;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--session=") {
            requested_session = Some(value.to_string());
            index += 1;
            continue;
        }

        cleaned.push(arg.clone());
        index += 1;
    }

    if let Some(session) = requested_session {
        apply_explicit_name(&session)?;
    } else {
        set_name(named().map_or(Ok(None), |name| normalize_name(&name))?);
        EXPLICIT_SESSION_REQUESTED.store(false, Ordering::Relaxed);
    }

    Ok(cleaned)
}

/// The variables that can name the session of this process and of what it starts. Core gives its
/// programs `APC_SESSION`, so inside a pane that is the nearer one.
const VARIABLES: [&str; 2] = [crate::core::SESSION_VARIABLE, SESSION_ENV_VAR];

fn named() -> Option<String> {
    VARIABLES
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

pub fn active_name() -> Option<String> {
    named()
        .filter(|name| name != DEFAULT_SESSION_NAME)
        .filter(|name| check_name(name).is_ok())
}

/// The name of this process's session, also of the default one.
pub(crate) fn display_name() -> String {
    active_name().unwrap_or_else(|| DEFAULT_SESSION_NAME.to_owned())
}

pub fn local_attach_command() -> String {
    match active_name() {
        Some(name) => format!("apollo session attach {name}"),
        None => "apollo".to_string(),
    }
}

/// The name after `--session`, which this process doesn't use for itself: its own session is the
/// one from before.
pub(crate) fn take_explicit_name() -> Option<String> {
    if !EXPLICIT_SESSION_REQUESTED.swap(false, Ordering::Relaxed) {
        return None;
    }
    let name = active_name();
    for (variable, value) in BEFORE.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
        match value {
            Some(value) => std::env::set_var(variable, value),
            None => std::env::remove_var(variable),
        }
    }
    name
}

pub fn explicit_session_requested() -> bool {
    EXPLICIT_SESSION_REQUESTED.load(Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn clear_explicit_session_for_test() {
    std::env::remove_var(crate::core::SESSION_VARIABLE);
    EXPLICIT_SESSION_REQUESTED.store(false, Ordering::Relaxed);
}

pub fn data_dir() -> PathBuf {
    if let Some(machine) = crate::core::machines::elsewhere() {
        return crate::config::config_dir().join("machines").join(&machine.id);
    }
    data_dir_for(active_name().as_deref())
}

pub fn data_dir_for(name: Option<&str>) -> PathBuf {
    let config_dir = crate::config::config_dir();
    match name {
        Some(name) => config_dir.join("sessions").join(name),
        None => config_dir,
    }
}

pub fn api_socket_path_for(name: Option<&str>) -> PathBuf {
    data_dir_for(name).join("apollo.sock")
}

fn core_session_info(name: &str, session: Option<crate::core::sessions::Session>) -> SessionInfo {
    use crate::core::sessions::State;
    let state = session
        .as_ref()
        .map_or(State::Stopped, |session| session.state);
    let default = name == DEFAULT_SESSION_NAME;
    let (socket, why) = session.map_or((None, None), |session| (session.socket, session.why));
    SessionInfo {
        name: name.to_owned(),
        default,
        running: state == State::Running,
        state,
        connection_error: why,
        // Core knows no socket of a session it never ran.
        socket_path: socket.unwrap_or_default(),
        session_dir: data_dir_for((!default).then_some(name))
            .display()
            .to_string(),
    }
}

pub(crate) fn sessions() -> Result<Vec<SessionInfo>, crate::core::CoreError> {
    let mut found = crate::core::sessions::list()?;
    let default = found
        .iter()
        .position(|session| session.name == DEFAULT_SESSION_NAME)
        .map(|index| found.remove(index));
    let first = core_session_info(DEFAULT_SESSION_NAME, default);
    let others = found
        .into_iter()
        .map(|session| core_session_info(&session.name.clone(), Some(session)));
    Ok(std::iter::once(first).chain(others).collect())
}

/// A session, and how many terminals of other programs its core goes on for.
pub(crate) fn stop_core_session(name: &str) -> Result<(SessionInfo, usize), String> {
    let stop = || {
        let others = crate::core::sessions::Running::open(Some(name))?.stop(false)?;
        let session = crate::core::sessions::look_up(Some(name))?;
        Ok((core_session_info(name, session), others))
    };
    stop().map_err(|error: crate::core::CoreError| error.message)
}

/// The session as it is now, and what of it is gone.
pub(crate) fn delete_core_session(
    name: &str,
) -> Result<(SessionInfo, crate::core::sessions::Deleted), String> {
    if name == DEFAULT_SESSION_NAME {
        return Err("deleting the default session is not supported".to_string());
    }
    check_name(name)?;
    let delete = || {
        let deleted = crate::core::sessions::delete(name)?;
        if let Err(error) = crate::plugin_runs::Runs::of(Some(name)).delete() {
            tracing::error!(
                "cannot remove the logs of plugins: {}",
                crate::logging::known(&error)
            );
        }
        let session = crate::core::sessions::look_up(Some(name))?;
        Ok((core_session_info(name, session), deleted))
    };
    delete().map_err(|error: crate::core::CoreError| error.message)
}

pub fn parse_target_name(name: &str) -> Result<Option<String>, String> {
    normalize_name(name)
}

pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("session name cannot be empty".to_string());
    }
    if name.len() > MAX_SESSION_NAME_LEN {
        return Err(format!(
            "session name cannot be longer than {MAX_SESSION_NAME_LEN} bytes"
        ));
    }
    if name == "." || name == ".." {
        return Err("session name cannot be . or ..".to_string());
    }
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(
            "session name may only contain ASCII letters, numbers, '.', '_' and '-'".to_string(),
        );
    }
    Ok(())
}

/// The rule of core for a session's name.
fn check_name(name: &str) -> Result<(), String> {
    let allowed = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.');
    if (1..=MAX_CORE_SESSION_NAME_LEN).contains(&name.len())
        && name.bytes().all(allowed)
        && !matches!(name, "." | "..")
    {
        return Ok(());
    }
    Err(format!(
        "{name:?} cannot be the name of a session: use 1 to {MAX_CORE_SESSION_NAME_LEN} of a-z 0-9 - _ ."
    ))
}

/// Makes this the session of this process and of what it starts; `None` is the default one.
fn set_name(session: Option<String>) {
    for variable in VARIABLES {
        match &session {
            Some(session) => std::env::set_var(variable, session),
            None => std::env::remove_var(variable),
        }
    }
}

/// What named the session before `--session` did.
static BEFORE: Mutex<Vec<(&str, Option<OsString>)>> = Mutex::new(Vec::new());

fn apply_explicit_name(name: &str) -> Result<(), String> {
    let name = normalize_name(name)?;
    *BEFORE.lock().unwrap_or_else(PoisonError::into_inner) = VARIABLES
        .iter()
        .chain([&crate::core::SOCKET_VARIABLE])
        .map(|variable| (*variable, std::env::var_os(variable)))
        .collect();
    set_name(name);
    // It would win over the name.
    std::env::remove_var(crate::core::SOCKET_VARIABLE);
    EXPLICIT_SESSION_REQUESTED.store(true, Ordering::Relaxed);
    Ok(())
}

fn normalize_name(name: &str) -> Result<Option<String>, String> {
    if name == DEFAULT_SESSION_NAME {
        return Ok(None);
    }
    check_name(name)?;
    Ok(Some(name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_lock() -> &'static Mutex<()> {
        crate::config::test_config_env_lock()
    }

    #[test]
    fn core_has_a_rule_of_its_own_for_the_name_of_a_session() {
        for name in ["a", "work-2_b.c", &"a".repeat(32)] {
            assert_eq!(check_name(name), Ok(()), "{name}");
        }
        for name in ["", ".", "..", "Work", "a b", "a/b", "ä", &"a".repeat(33)] {
            let error = check_name(name).unwrap_err();
            assert!(error.ends_with("use 1 to 32 of a-z 0-9 - _ ."), "{error}");
        }
    }

    #[test]
    fn configure_from_args_removes_global_session_option() {
        let _guard = env_lock().lock().unwrap();
        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
        let args = vec![
            "apollo".to_string(),
            "--session".to_string(),
            "work".to_string(),
            "workspace".to_string(),
            "list".to_string(),
        ];

        let cleaned = configure_from_args(&args).unwrap();

        assert_eq!(std::env::var(SESSION_ENV_VAR).as_deref(), Ok("work"));
        assert!(explicit_session_requested());
        assert_eq!(cleaned, vec!["apollo", "workspace", "list"]);
        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
    }

    #[test]
    fn configure_from_args_accepts_equals_form() {
        let _guard = env_lock().lock().unwrap();
        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
        let args = vec![
            "apollo".to_string(),
            "server".to_string(),
            "stop".to_string(),
            "--session=api".to_string(),
        ];

        let cleaned = configure_from_args(&args).unwrap();

        assert_eq!(std::env::var(SESSION_ENV_VAR).as_deref(), Ok("api"));
        assert!(explicit_session_requested());
        assert_eq!(cleaned, vec!["apollo", "server", "stop"]);
        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
    }

    #[test]
    fn configure_from_args_preserves_child_session_option_after_separator() {
        let _guard = env_lock().lock().unwrap();
        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
        let args = vec![
            "apollo".to_string(),
            "agent".to_string(),
            "start".to_string(),
            "repro".to_string(),
            "--".to_string(),
            "/bin/echo".to_string(),
            "--session".to_string(),
            "child-session".to_string(),
        ];

        let cleaned = configure_from_args(&args).unwrap();

        assert_eq!(cleaned, args);
        assert!(std::env::var(SESSION_ENV_VAR).is_err());
        assert!(!explicit_session_requested());
    }

    #[test]
    fn configure_from_args_preserves_child_session_equals_option_after_separator() {
        let _guard = env_lock().lock().unwrap();
        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
        let args = vec![
            "apollo".to_string(),
            "agent".to_string(),
            "start".to_string(),
            "repro".to_string(),
            "--".to_string(),
            "/bin/echo".to_string(),
            "--session=child-session".to_string(),
        ];

        let cleaned = configure_from_args(&args).unwrap();

        assert_eq!(cleaned, args);
        assert!(std::env::var(SESSION_ENV_VAR).is_err());
        assert!(!explicit_session_requested());
    }

    #[test]
    fn configure_from_args_rewrites_session_attach_to_default_launch() {
        let _guard = env_lock().lock().unwrap();
        std::env::set_var(SESSION_ENV_VAR, "bad/name");
        std::env::set_var(crate::api::SOCKET_PATH_ENV_VAR, "/tmp/inherited.sock");
        clear_explicit_session_for_test();
        let args = vec![
            "apollo".to_string(),
            "session".to_string(),
            "attach".to_string(),
            "work".to_string(),
        ];

        let cleaned = configure_from_args(&args).unwrap();

        assert_eq!(std::env::var(SESSION_ENV_VAR).as_deref(), Ok("work"));
        assert!(explicit_session_requested());
        assert_eq!(cleaned, vec!["apollo"]);
        std::env::remove_var(SESSION_ENV_VAR);
        std::env::remove_var(crate::api::SOCKET_PATH_ENV_VAR);
        clear_explicit_session_for_test();
    }

    #[test]
    fn configure_from_args_leaves_session_attach_help_for_cli_dispatch() {
        let _guard = env_lock().lock().unwrap();
        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
        let args = vec![
            "apollo".to_string(),
            "session".to_string(),
            "attach".to_string(),
            "-h".to_string(),
        ];

        let cleaned = configure_from_args(&args).unwrap();

        assert_eq!(cleaned, args);
        assert!(!explicit_session_requested());
    }

    #[test]
    fn configure_from_args_maps_default_session_name_to_default_path() {
        let _guard = env_lock().lock().unwrap();
        let config_home =
            std::env::temp_dir().join(format!("apollo-session-default-{}", std::process::id()));
        std::env::set_var("XDG_CONFIG_HOME", &config_home);
        std::env::set_var(SESSION_ENV_VAR, "work");
        clear_explicit_session_for_test();
        std::env::set_var(crate::api::SOCKET_PATH_ENV_VAR, "/tmp/inherited.sock");
        let args = vec![
            "apollo".to_string(),
            "--session".to_string(),
            DEFAULT_SESSION_NAME.to_string(),
            "workspace".to_string(),
            "list".to_string(),
        ];

        let cleaned = configure_from_args(&args).unwrap();

        assert_eq!(cleaned, vec!["apollo", "workspace", "list"]);
        assert!(std::env::var(SESSION_ENV_VAR).is_err());
        assert!(explicit_session_requested());
        assert_eq!(
            active_api_socket_path(),
            config_home
                .join(crate::config::app_dir_name())
                .join("apollo.sock")
        );
        std::env::remove_var("XDG_CONFIG_HOME");
        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
        std::env::remove_var(crate::api::SOCKET_PATH_ENV_VAR);
    }

    #[test]
    fn env_session_does_not_mark_session_explicit() {
        let _guard = env_lock().lock().unwrap();
        std::env::set_var(SESSION_ENV_VAR, "env-session");
        EXPLICIT_SESSION_REQUESTED.store(true, Ordering::Relaxed);
        let args = vec![
            "apollo".to_string(),
            "workspace".to_string(),
            "list".to_string(),
        ];

        let cleaned = configure_from_args(&args).unwrap();

        assert_eq!(cleaned, vec!["apollo", "workspace", "list"]);
        assert_eq!(std::env::var(SESSION_ENV_VAR).as_deref(), Ok("env-session"));
        assert!(!explicit_session_requested());
        std::env::remove_var(SESSION_ENV_VAR);
    }

    #[test]
    fn env_default_session_name_uses_default_path() {
        let _guard = env_lock().lock().unwrap();
        let config_home =
            std::env::temp_dir().join(format!("apollo-env-session-default-{}", std::process::id()));
        std::env::set_var("XDG_CONFIG_HOME", &config_home);
        std::env::remove_var(crate::api::SOCKET_PATH_ENV_VAR);
        std::env::set_var(SESSION_ENV_VAR, DEFAULT_SESSION_NAME);
        EXPLICIT_SESSION_REQUESTED.store(true, Ordering::Relaxed);
        let args = vec![
            "apollo".to_string(),
            "workspace".to_string(),
            "list".to_string(),
        ];

        let cleaned = configure_from_args(&args).unwrap();

        assert_eq!(cleaned, vec!["apollo", "workspace", "list"]);
        assert!(std::env::var(SESSION_ENV_VAR).is_err());
        assert!(!explicit_session_requested());
        assert_eq!(
            active_api_socket_path(),
            config_home
                .join(crate::config::app_dir_name())
                .join("apollo.sock")
        );
        std::env::remove_var("XDG_CONFIG_HOME");
        std::env::remove_var(SESSION_ENV_VAR);
        std::env::remove_var(crate::api::SOCKET_PATH_ENV_VAR);
        clear_explicit_session_for_test();
    }

    #[test]
    fn local_attach_command_uses_default_launch_for_default_session() {
        let _guard = env_lock().lock().unwrap();
        std::env::remove_var(SESSION_ENV_VAR);

        assert_eq!(local_attach_command(), "apollo");
    }

    #[test]
    fn local_attach_command_uses_session_attach_for_named_session() {
        let _guard = env_lock().lock().unwrap();
        std::env::set_var(SESSION_ENV_VAR, "work");

        assert_eq!(local_attach_command(), "apollo session attach work");

        std::env::remove_var(SESSION_ENV_VAR);
    }

    #[test]
    fn explicit_session_socket_ignores_inherited_socket_override() {
        let _guard = env_lock().lock().unwrap();
        let config_home =
            std::env::temp_dir().join(format!("apollo-session-precedence-{}", std::process::id()));
        std::env::set_var("XDG_CONFIG_HOME", &config_home);
        std::env::set_var(SESSION_ENV_VAR, "work");
        EXPLICIT_SESSION_REQUESTED.store(true, Ordering::Relaxed);
        std::env::set_var(crate::api::SOCKET_PATH_ENV_VAR, "/tmp/inherited.sock");

        let path = active_api_socket_path();

        assert_eq!(
            path,
            config_home
                .join(crate::config::app_dir_name())
                .join("sessions")
                .join("work")
                .join("apollo.sock")
        );
        std::env::remove_var("XDG_CONFIG_HOME");
        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
        std::env::remove_var(crate::api::SOCKET_PATH_ENV_VAR);
    }

    #[test]
    fn the_environment_names_the_session_and_a_wrong_name_is_refused() {
        let _guard = env_lock().lock().unwrap();
        let args = ["apollo", "workspace", "list"].map(str::to_owned);
        let variable = crate::core::SESSION_VARIABLE;
        clear_explicit_session_for_test();
        std::env::set_var(SESSION_ENV_VAR, "farther");
        std::env::set_var(variable, "bad/name");
        assert!(configure_from_args(&args).is_err());

        std::env::set_var(variable, " nearer ");
        assert_eq!(configure_from_args(&args).unwrap(), args);
        assert_eq!(active_name().as_deref(), Some("nearer"));
        assert!(!explicit_session_requested());
        assert_eq!(std::env::var(SESSION_ENV_VAR).as_deref(), Ok("nearer"));

        std::env::remove_var(SESSION_ENV_VAR);
        clear_explicit_session_for_test();
    }

    #[test]
    fn a_name_for_another_machine_leaves_the_session_here() {
        let _guard = env_lock().lock().unwrap();
        let variable = crate::core::SESSION_VARIABLE;
        clear_explicit_session_for_test();
        std::env::set_var(variable, "mine");
        let args = ["apollo", "--session", "far"].map(str::to_owned);
        configure_from_args(&args).unwrap();
        assert_eq!(take_explicit_name().as_deref(), Some("far"));
        assert_eq!(active_name().as_deref(), Some("mine"));
        assert_eq!(take_explicit_name(), None);
        clear_explicit_session_for_test();
    }

    #[test]
    fn invalid_names_are_rejected() {
        let _guard = env_lock().lock().unwrap();
        assert!(validate_name("../prod").is_err());
        assert!(validate_name("").is_err());
        assert!(validate_name("work session").is_err());
    }

    #[test]
    fn parse_default_target_name_maps_to_default_session() {
        assert_eq!(parse_target_name(DEFAULT_SESSION_NAME).unwrap(), None);
        assert_eq!(parse_target_name("work").unwrap(), Some("work".to_string()));
    }
}
