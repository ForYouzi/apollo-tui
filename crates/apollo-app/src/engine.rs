//! The state, API and drawing code of Apollo inside this process, straight on apollo-core.
//!
//! A window, a command and the helper each have an engine of their own. They share nothing but
//! core: its terminals, and the documents that hold the layout.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// What this process is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// Shows panes in the size of its terminal.
    Window,
    /// Answers one command. It never changes the size of a pane.
    Command,
}

static ROLE: OnceLock<Role> = OnceLock::new();
static FOLDER: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn role() -> Option<Role> {
    ROLE.get().copied()
}

/// The folder in which the client and the commands of this process find its engine.
pub(crate) fn folder() -> Option<&'static Path> {
    FOLDER.get().map(PathBuf::as_path)
}

/// Starts the engine once. It ends with the process.
pub(crate) fn start(role: Role) -> std::io::Result<()> {
    if ROLE.set(role).is_err() {
        return Ok(());
    }
    crate::core::connect()?;
    let folder = private_folder()?;
    let _ = FOLDER.set(folder);
    remove_folder_at_exit();
    let (ready, started) = std::sync::mpsc::channel();
    crate::thread_spawn::spawn_named("apollo-engine", move || {
        let failed = ready.clone();
        if let Err(error) = crate::server::headless::run_engine(ready) {
            tracing::error!(%error, "the engine ended");
            let _ = failed.send(Err(error));
        }
    })?;
    started
        .recv()
        .unwrap_or_else(|_| Err(std::io::Error::other("the engine did not start")))
}

/// Short, as the path of a socket has at most 104 bytes on macOS.
#[cfg(unix)]
fn private_folder() -> std::io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    let mut template = b"/tmp/apollo-XXXXXX\0".to_vec();
    // SAFETY: the template is writable and ends with NUL. The folder is for this user only.
    if unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) }.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    template.pop();
    Ok(PathBuf::from(std::ffi::OsString::from_vec(template)))
}

#[cfg(windows)]
fn private_folder() -> std::io::Result<PathBuf> {
    let folder = std::env::temp_dir().join(format!("apollo-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

fn remove_folder_at_exit() {
    extern "C" fn remove() {
        if let Some(folder) = FOLDER.get() {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
    // SAFETY: the handler only removes a folder and touches no other state.
    unsafe {
        libc::atexit(remove);
    }
}
