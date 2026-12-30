//! Which program is apollo-core, and how to start a connection to it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::CoreError;

const UNIX_INSTALL_COMMAND: &str =
    "curl -fsSL https://github.com/ForYouzi/apollo-core/releases/latest/download/install.sh | sh";
const WINDOWS_INSTALL_COMMAND: &str = "powershell -ExecutionPolicy Bypass -c \"irm https://github.com/ForYouzi/apollo-core/releases/latest/download/install.ps1 | iex\"";
/// For this computer.
pub(crate) const INSTALL_COMMAND: &str = install_command(cfg!(windows));

pub(crate) const fn install_command(windows: bool) -> &'static str {
    if windows {
        WINDOWS_INSTALL_COMMAND
    } else {
        UNIX_INSTALL_COMMAND
    }
}

const SESSION_VARIABLE: &str = "APC_SESSION";

/// `apollo-core`, else `apc` if that is a link to it. Another program can be called `apc`, so it
/// has to say who it is.
pub(crate) fn find() -> Option<PathBuf> {
    let folders: Vec<PathBuf> = std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .chain(home().map(|home| home.join(".local/bin")))
        .collect();
    find_in(&folders)
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn find_in(folders: &[PathBuf]) -> Option<PathBuf> {
    ["apollo-core", "apc"].iter().find_map(|name| {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        folders
            .iter()
            .map(|folder| folder.join(&file))
            .find(|path| path.is_file() && is_core(path))
    })
}

fn is_core(program: &Path) -> bool {
    Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|output| {
            output.status.success() && output.stdout.starts_with(b"apollo-core ")
        })
}

/// `apollo-core connect` for this process's session.
pub(super) fn command() -> Result<Command, CoreError> {
    let program = find().ok_or_else(|| {
        CoreError::new(
            "missing",
            format!("apollo-core is not installed; install it with: {INSTALL_COMMAND}"),
        )
    })?;
    let mut command = Command::new(program);
    command.arg("connect");
    if let Some(session) = crate::session::active_name() {
        command.env(SESSION_VARIABLE, session);
    }
    Ok(command)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn program(folder: &Path, name: &str, says: &str) {
        std::fs::create_dir_all(folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho '{says}'\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn another_program_called_apc_is_never_used() {
        let root = std::env::temp_dir().join(format!("apollo-find-{}", std::process::id()));
        let (other, link, real) = (root.join("a"), root.join("b"), root.join("c"));
        program(&other, "apc", "apc UPS daemon 3.14");
        assert_eq!(find_in(std::slice::from_ref(&other)), None);
        program(&link, "apc", "apollo-core 0.1.0");
        assert_eq!(
            find_in(&[other.clone(), link.clone()]),
            Some(link.join("apc"))
        );
        program(&real, "apollo-core", "apollo-core 0.1.0");
        assert_eq!(
            find_in(&[other, link, real.clone()]),
            Some(real.join("apollo-core"))
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
