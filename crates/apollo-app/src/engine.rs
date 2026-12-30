//! The state, API and drawing code of Apollo inside this process, straight on apollo-core.
//!
//! A window, a command and the helper each have an engine of their own. They share nothing but
//! core: its terminals, and the documents that hold the layout.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde_json::json;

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

#[cfg(all(test, unix))]
pub(crate) fn test_role(role: Role) {
    assert!(ROLE.set(role).is_ok());
}

pub(crate) fn share(shared: Shared) {
    let _ = SHARED.set(shared);
}

/// Whether this process shows panes to a person.
pub(crate) fn has_window() -> bool {
    role() == Some(Role::Window)
}

/// Whether the terminal of this process has the focus while nobody looks into it: a process
/// without a window, or that of a machine while its window shows another one.
pub(crate) fn focus_without_viewer() -> Option<bool> {
    role().is_some().then_some(false)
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

/// How often this process tries to take back the document about its window.
const TAKE_BACK_TRIES: usize = 3;
/// How long its end waits for core each time.
const LAST_CALL: Duration = Duration::from_secs(1);

/// What ends with this window: the terminals that only it shows, and the document about it.
struct Own {
    terminals: BTreeSet<String>,
    document: Option<String>,
    ending: bool,
}

static OWN: Mutex<Own> = Mutex::new(Own {
    terminals: BTreeSet::new(),
    document: None,
    ending: false,
});

fn own() -> MutexGuard<'static, Own> {
    OWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// This terminal ends with this process, whatever ends that.
pub(crate) fn owns(terminal: &str) {
    own().terminals.insert(terminal.to_owned());
}

/// The program of this terminal is over already.
pub(crate) fn owns_no_more(terminal: &str) {
    own().terminals.remove(terminal);
}

/// Notes the document that tells the others about this window. `false` when the window ends, so
/// that nobody may write it any more.
pub(crate) fn tells_window(document: &str) -> bool {
    let mut own = own();
    if !own.ending {
        own.document = Some(document.to_owned());
    }
    !own.ending
}

/// Ends what belongs to this window. Core has the kills when this returns, and goes on with them
/// when this process is gone. After a kill nothing does this: the next process finds the terminals
/// by [`mark`].
fn end_own() {
    let Some(core) = crate::core::active() else {
        return;
    };
    let (terminals, document) = {
        let mut own = own();
        own.ending = true;
        (std::mem::take(&mut own.terminals), own.document.take())
    };
    for terminal in terminals {
        core.post("terminal.kill", json!({"terminal": terminal}));
    }
    let Some(name) = document else {
        return;
    };
    for _ in 0..TAKE_BACK_TRIES {
        let taken = core
            .call_for("doc.get", json!({"name": name}), LAST_CALL)
            .and_then(|doc| {
                let nothing = json!({
                    "name": name, "value": null, "version": doc["version"], "ephemeral": true,
                });
                core.call_for("doc.set", nothing, LAST_CALL)
            });
        // The engine's last write was on its way.
        if !taken.is_err_and(|error| error.kind == "conflict") {
            return;
        }
    }
}

/// The id of the core of this computer, whichever core this process works with.
static COMPUTER: OnceLock<String> = OnceLock::new();

pub(crate) fn is_on(computer: &str) {
    let _ = COMPUTER.set(computer.to_owned());
}

/// This computer, by the id of its core.
pub(crate) fn computer() -> Option<&'static str> {
    COMPUTER.get().map(String::as_str)
}

/// Tells what is known of the pane whose program starts next.
pub(crate) fn comes(tell: impl FnOnce(&mut crate::shared::sync::Coming)) {
    if let Some(shared) = shared() {
        shared.comes(tell);
    }
}

/// This process, for what it does to the shared layout in several steps.
pub(crate) fn writer() -> Option<crate::shared::layout::Writer> {
    computer().map(crate::shared::layout::Writer::here)
}

/// A name for something of this process, which others can look up with [`is_alive`]: its number,
/// `own`, and its computer.
pub(crate) fn name(own: &str) -> String {
    format!("{}-{own}.{}", std::process::id(), computer().unwrap_or_default())
}

/// The number and the rest of a name, and whether it is of this computer.
fn parts(name: &str) -> Option<(u32, &str, bool)> {
    let here = computer().unwrap_or_default();
    let (pid, rest) = name.split_once('-')?;
    let (own, there) = rest.split_once('.').unwrap_or((rest, here));
    // An operation of the process adds its own number.
    let there = there.split('-').next()?;
    Some((pid.parse().ok()?, own, there == here))
}

/// Whether the process with this name still is there. `None` when it is on another computer,
/// where only the time that it gave counts.
pub(crate) fn is_alive(name: &str) -> Option<bool> {
    match parts(name) {
        Some((_, _, false)) => None,
        Some((pid, ..)) => Some(crate::platform::process_exists(pid)),
        None => Some(false),
    }
}

/// Names this process for the others: also when it started, as numbers come again.
pub(crate) fn mark() -> String {
    let started = crate::platform::process_start_token(std::process::id()).unwrap_or_default();
    name(&started.to_string())
}

/// Whether the process with this mark still runs. `None` as for [`is_alive`].
pub(crate) fn has_mark(mark: &str) -> Option<bool> {
    let started = || {
        let (pid, started, _) = parts(mark)?;
        let now = crate::platform::process_start_token(pid).unwrap_or_default();
        Some(now == started.parse::<u64>().ok()?)
    };
    is_alive(mark).map(|alive| alive && started() == Some(true))
}

/// Whether the process with this mark still runs, or may do so on another computer.
pub(crate) fn runs(mark: &str) -> bool {
    has_mark(mark).unwrap_or(true)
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
    let core = crate::core::connect()?;
    crate::app::ask_ahead(&core);
    crate::core::machines::ask_settings_ahead(&core);
    let folder = private_folder()?;
    let _ = FOLDER.set(folder);
    finish_at_exit();
    let (ready, started) = std::sync::mpsc::channel();
    crate::thread_spawn::spawn_named("apollo-engine", move || {
        let _ends_too = EndsProcess;
        let failed = ready.clone();
        let result = crate::server::headless::run_engine(ready);
        let left = result.is_ok() && crate::core::machines::elsewhere().is_some();
        if let Err(error) = result {
            tracing::error!("cannot go on: {}", crate::logging::known(&error));
            if let Err(std::sync::mpsc::SendError(Err(error))) = failed.send(Err(error)) {
                // It worked before. The panic hook of a window gives the terminal back.
                panic!("Apollo cannot go on: {error}");
            }
        }
        if role == Role::Helper {
            // The next window or command starts another one. Without an error somebody stopped
            // Apollo on the machine of this one, and nobody starts it again.
            std::process::exit(i32::from(!left));
        }
    })?;
    started
        .recv()
        .unwrap_or_else(|_| Err(std::io::Error::other("the engine did not start")))
}

/// Without its engine a process shows nothing new and answers nobody, so a panic ends it whole.
struct EndsProcess;

impl Drop for EndsProcess {
    fn drop(&mut self) {
        if std::thread::panicking() {
            std::process::exit(101);
        }
    }
}

/// A new folder that only this user can enter. A later process removes what a killed one left.
/// Short, as the path of a socket has at most 104 bytes on macOS.
#[cfg(unix)]
pub(crate) fn private_folder() -> std::io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    remove_left_folders();
    let mut template = format!("/tmp/{FOLDER_NAME}{}-XXXXXX\0", std::process::id()).into_bytes();
    // SAFETY: the template is writable and ends with NUL. The folder is for this user only.
    if unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) }.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    template.pop();
    Ok(PathBuf::from(std::ffi::OsString::from_vec(template)))
}

#[cfg(windows)]
fn private_folder() -> std::io::Result<PathBuf> {
    remove_left_folders();
    let folder = std::env::temp_dir().join(format!("{FOLDER_NAME}{}-w", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

const FOLDER_NAME: &str = "apollo-e";

/// Removes the folders of processes that were killed.
fn remove_left_folders() {
    let place = if cfg!(windows) {
        std::env::temp_dir()
    } else {
        PathBuf::from("/tmp")
    };
    for folder in std::fs::read_dir(place).into_iter().flatten().flatten() {
        let name = folder.file_name();
        let pid = name.to_str().and_then(|name| {
            name.strip_prefix(FOLDER_NAME)?
                .split_once('-')?
                .0
                .parse()
                .ok()
        });
        if pid.is_some_and(|pid| !crate::platform::process_exists(pid)) {
            // One of another person stays: it can't be removed.
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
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
        end_own();
        let words = LAST_WORDS
            .lock()
            .map(|mut words| std::mem::take(&mut *words));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_of_a_killed_process_goes_and_that_of_a_living_one_stays() {
        let place = if cfg!(windows) {
            std::env::temp_dir()
        } else {
            PathBuf::from("/tmp")
        };
        let left = place.join(format!("{FOLDER_NAME}4000000-test"));
        std::fs::create_dir_all(left.join("inside")).unwrap();
        let mine = private_folder().unwrap();
        assert!(mine.is_dir() && !left.exists());
        remove_left_folders();
        assert!(mine.is_dir());
        std::fs::remove_dir_all(mine).unwrap();
    }

    #[test]
    fn a_mark_is_for_one_process_only() {
        let mark = mark();
        assert!(runs(&mark));
        let (pid, started, _) = parts(&mark).unwrap();
        let started: u64 = started.parse().unwrap();
        assert!(!runs(&format!("{pid}-{}", started + 1)), "its number again");
        assert!(!runs("4000000-1"));
        assert!(!runs("") && !runs("x-1") && !runs(&pid.to_string()));
        // The same number on another computer says nothing.
        let there = format!("{pid}-{}.elsewhere", started + 1);
        assert_eq!((has_mark(&there), is_alive(&there)), (None, None));
        assert!(runs(&there));
        assert_eq!(is_alive(&name("x")), Some(true));
        assert_eq!(is_alive(&format!("{}-7", name("x"))), Some(true));
    }
}
