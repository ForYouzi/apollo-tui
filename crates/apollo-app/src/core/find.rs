//! Which program is apollo-core, and how to start a connection to it.

use crate::start_program::StartProgram as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use serde_json::Value;

use super::CoreError;

const UNIX_INSTALL_COMMAND: &str =
    "curl -fsSL https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.sh | sh";
const WINDOWS_INSTALL_COMMAND: &str = "powershell -ExecutionPolicy Bypass -c \"irm https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.ps1 | iex\"";
/// For this computer.
pub(crate) const INSTALL_COMMAND: &str = install_command(cfg!(windows));

pub(crate) const fn install_command(windows: bool) -> &'static str {
    if windows {
        WINDOWS_INSTALL_COMMAND
    } else {
        UNIX_INSTALL_COMMAND
    }
}

/// Names the session of core that a process and all it starts use.
pub(crate) const SESSION_VARIABLE: &str = "APC_SESSION";
/// One socket, whatever the session.
pub(crate) const SOCKET_VARIABLE: &str = "APC_SOCKET";

/// The path of core, for `apollo` in a pane: a shell or a hook there can have another `PATH`.
pub(crate) const PROGRAM_VARIABLE: &str = "APOLLO_CORE_PATH";

static USED: OnceLock<PathBuf> = OnceLock::new();

/// The program that this process reaches core with, once it did.
pub(crate) fn program_in_use() -> Option<&'static Path> {
    USED.get().map(PathBuf::as_path)
}

/// `apollo-core`, else `apc` if that is a link to it. Another program can be called `apc`, so it
/// has to say who it is.
pub(crate) fn find() -> Option<PathBuf> {
    let mut folders = folders();
    let told = std::env::var_os(PROGRAM_VARIABLE).map(PathBuf::from);
    let told = told.filter(|program| program.is_absolute());
    folders.extend(told.as_deref().and_then(Path::parent).map(Path::to_path_buf));
    find_in(&folders)
}

fn folders() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .chain(own_folder())
        .collect()
}

/// Where core puts itself. Not every `PATH` has it.
fn own_folder() -> Option<PathBuf> {
    let (parent, folder) = if cfg!(windows) {
        ("LOCALAPPDATA", r"Programs\apollo-core")
    } else {
        ("HOME", ".local/bin")
    };
    std::env::var_os(parent).map(|parent| Path::new(&parent).join(folder))
}

fn file_of(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

fn find_in(folders: &[PathBuf]) -> Option<PathBuf> {
    ["apollo-core", "apc"].iter().find_map(|name| {
        folders
            .iter()
            .map(|folder| folder.join(file_of(name)))
            .find(|path| path.is_file() && version_of(path).is_some())
    })
}

/// The version of a program, if it is core.
fn version_of(program: &Path) -> Option<String> {
    let output = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .start_and_read()
        .ok()
        .filter(|output| output.status.success())?;
    let said = String::from_utf8(output.stdout).ok()?;
    let version = said
        .strip_prefix("apollo-core ")?
        .split_whitespace()
        .next()?;
    Some(version.to_owned())
}

/// The version of the program, which can be newer than the core that runs.
pub(super) fn installed_version() -> Option<String> {
    version_of(&find()?)
}

/// What a person types to update core: `apc` only where a shell finds core under that name.
pub(super) fn update_command() -> String {
    format!("{} update", short_name(&folders()))
}

fn short_name(folders: &[PathBuf]) -> &'static str {
    let first = folders
        .iter()
        .map(|folder| folder.join(file_of("apc")))
        .find(|path| path.is_file());
    match first.and_then(|path| version_of(&path)) {
        Some(_) => "apc",
        None => "apollo-core",
    }
}

pub(super) fn program(session: Option<&str>) -> Result<Command, CoreError> {
    let program = find().ok_or_else(|| {
        CoreError::new(
            "missing",
            format!("apollo-core is not installed; install it with: {INSTALL_COMMAND}"),
        )
    })?;
    let _ = USED.set(program.clone());
    let mut command = Command::new(program);
    if let Some(session) = session {
        command.env(SESSION_VARIABLE, session);
        command.env_remove(SOCKET_VARIABLE);
    }
    Ok(command)
}

/// `apollo-core connect` for a session, or for that of this process.
pub(super) fn command(session: Option<&str>) -> Result<Command, CoreError> {
    let mut command = program(session)?;
    command.arg("connect");
    Ok(command)
}

/// Runs a command of core to its end and gives the JSON it prints.
pub(super) fn ask(session: Option<&str>, args: &[&str]) -> Result<Value, CoreError> {
    let output = program(session)?
        .arg("--json")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .start_and_read()
        .map_err(|error| CoreError::unreachable(format!("cannot start apollo-core: {error}")))?;
    if !output.status.success() {
        return Err(CoreError::from_stderr(&output.stderr));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| CoreError::unreachable(format!("bad answer of apollo-core: {error}")))
}

/// Starts core if none runs. `all_programs` is for an elevated core on Windows: programs of this
/// account that aren't elevated may use it too.
pub(crate) fn start(all_programs: bool) -> Result<(), CoreError> {
    let mut args = vec!["server", "start"];
    if all_programs {
        args.push("--allow-unelevated-clients");
    }
    ask(None, &args).map(drop)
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
            find_in(&[other.clone(), link.clone(), real.clone()]),
            Some(real.join("apollo-core"))
        );
        // The command that a person is told runs core too.
        assert_eq!(short_name(&[other, link.clone()]), "apollo-core");
        assert_eq!(short_name(&[real.clone(), link]), "apc");
        assert_eq!(short_name(std::slice::from_ref(&real)), "apollo-core");
        std::fs::remove_dir_all(root).unwrap();
    }
}
