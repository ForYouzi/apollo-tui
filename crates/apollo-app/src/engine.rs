//! The state, API and drawing code of Apollo inside this process, straight on apollo-core.
//!
//! A window, a command and the helper each have an engine of their own. They share nothing but
//! core: its terminals, and the documents that hold the layout.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::shared::sync::Shared;

/// What this process is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// Shows panes in the size of its terminal.
    Window,
    /// Answers one command. It never changes the size of a pane.
    Command,
    /// Does what has to go on while no window is open. It looks only at panes it has to read.
    Helper,
}

/// How long the end of this process waits for a change of the layout.
const LAST_CHANGE: Duration = Duration::from_secs(5);

static ROLE: OnceLock<Role> = OnceLock::new();
static SHARED: OnceLock<Shared> = OnceLock::new();
static FOLDER: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn role() -> Option<Role> {
    ROLE.get().copied()
}

pub(crate) fn share(shared: Shared) {
    let _ = SHARED.set(shared);
}

/// Whether this process shows panes to a person.
pub(crate) fn has_window() -> bool {
    role() == Some(Role::Window)
}

/// Whether the terminal of this process has the focus, before it said so. Without a window
/// nobody looks.
pub(crate) fn focus_at_start() -> Option<bool> {
    matches!(role(), Some(Role::Command | Role::Helper)).then_some(false)
}

/// The layout that this process shares with others.
pub(crate) fn shared() -> Option<&'static Shared> {
    SHARED.get()
}

thread_local! {
    static PRIVATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `start`, whose pane belongs to this window only, such as an overlay.
pub(crate) fn private<R>(start: impl FnOnce() -> R) -> R {
    let before = PRIVATE.replace(true);
    let result = start();
    PRIVATE.set(before);
    result
}

pub(crate) fn is_private() -> bool {
    PRIVATE.get()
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
    finish_at_exit();
    let (ready, started) = std::sync::mpsc::channel();
    crate::thread_spawn::spawn_named("apollo-engine", move || {
        let failed = ready.clone();
        if let Err(error) = crate::server::headless::run_engine(ready) {
            tracing::error!(%error, "the engine ended");
            let _ = failed.send(Err(error));
        }
        if role == Role::Helper {
            // The next window or command starts another one.
            std::process::exit(1);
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

type LastWord = Box<dyn FnOnce() + Send>;

/// Runs `last` when this process ends, if it isn't killed.
pub(crate) fn at_exit(last: impl FnOnce() + Send + 'static) {
    if let Ok(mut words) = LAST_WORDS.lock() {
        words.push(Box::new(last));
    }
}

static LAST_WORDS: std::sync::Mutex<Vec<LastWord>> = std::sync::Mutex::new(Vec::new());

/// A change of the layout that ends halfway keeps every other process waiting for its lease.
fn finish_change() {
    let end = Instant::now() + LAST_CHANGE;
    while shared().is_some_and(Shared::is_changing) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn finish_at_exit() {
    extern "C" fn finish() {
        finish_change();
        let words = LAST_WORDS.lock().map(|mut words| std::mem::take(&mut *words));
        words.into_iter().flatten().for_each(|last| last());
        if let Some(folder) = FOLDER.get() {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
    // SAFETY: the engine's threads still run then, and answer the last calls to core. The handler
    // waits for them and removes a folder.
    unsafe {
        libc::atexit(finish);
    }
}
