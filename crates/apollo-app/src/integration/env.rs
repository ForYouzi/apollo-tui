use std::io;
use std::path::PathBuf;
#[cfg(test)]
use std::sync::{Mutex, MutexGuard, OnceLock};

use portable_pty::CommandBuilder;

pub(crate) const APOLLO_PANE_ID_ENV_VAR: &str = "APOLLO_PANE_ID";
pub(crate) const APOLLO_TAB_ID_ENV_VAR: &str = "APOLLO_TAB_ID";
pub(crate) const APOLLO_WORKSPACE_ID_ENV_VAR: &str = "APOLLO_WORKSPACE_ID";

pub(crate) fn apply_pane_base_env(cmd: &mut CommandBuilder) {
    if crate::engine::role().is_some() {
        cmd.env_remove(crate::api::SOCKET_PATH_ENV_VAR);
    } else {
        cmd.env(crate::api::SOCKET_PATH_ENV_VAR, crate::api::socket_path());
    }
    if let Ok(executable) = crate::platform::launch_executable() {
        cmd.env("APOLLO_BIN_PATH", executable);
    }
    if let Some(core) = crate::core::program_in_use() {
        cmd.env(crate::core::PROGRAM_VARIABLE, core);
    }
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
