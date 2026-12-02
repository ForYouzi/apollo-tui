use std::{ffi::OsStr, process::Command};

/// Builds a subprocess whose stdio is controlled by the caller and which never opens a Windows console.
pub(crate) fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    crate::platform::configure_background_command(&mut command);
    command
}

pub(crate) fn curl_command() -> Command {
    command("curl")
}

/// A fake `curl` first on `PATH` that records each call and fails it, so a
/// test sees every request and nothing reaches the network. Env restored on
/// drop. Hold `config::test_config_env_lock` while it lives.
#[cfg(all(test, unix))]
pub(crate) struct RecordingCurl {
    _env: crate::config::TestEnv,
    log: std::path::PathBuf,
}

#[cfg(all(test, unix))]
impl RecordingCurl {
    pub(crate) fn install(dir: &std::path::Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("fake-bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = dir.join("curl.log");
        let script = bin.join("curl");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 22\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut path = std::ffi::OsString::from(&bin);
        if let Some(old) = std::env::var_os("PATH") {
            path.push(":");
            path.push(old);
        }
        let env = crate::config::TestEnv::set(&[("PATH", Some(path.as_os_str()))]);
        Self { _env: env, log }
    }

    /// Every recorded call's arguments, one line each.
    pub(crate) fn requests(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }
}
