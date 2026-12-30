//! The one place that writes logs: `error`, `info` and `debug` of `tracing`, each event one line in
//! `apollo.log`, which every process of Apollo on this machine shares.
//!
//! `error`: something failed, and a person lost something or may have to act. `info`: rare events.
//! `debug`: what helps to find a fault.
//!
//! Never what is typed, what programs print, their arguments, prompts, messages, the clipboard,
//! what documents and settings hold, tokens or keys, nor text that came from elsewhere: use
//! [`known`] for an error. The names of [`terminal`] are the exception.

mod names;

use std::collections::BTreeSet;
use std::fmt::{self, Write as _};
use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::subscriber::Interest;
use tracing::{span, Event, Metadata, Subscriber};

pub(crate) use names::{name_terminal, quoted, terminal};

const FILE: &str = "apollo.log";
/// A fuller log is moved to `apollo.log.1`, in place of an older one.
const LIMIT: u64 = 1 << 20;
/// The level of one process, whatever the setting says.
const VARIABLE: &str = "APOLLO_LOG";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Error,
    Info,
    Debug,
}

impl Level {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "error" => Self::Error,
            "info" => Self::Info,
            "debug" => Self::Debug,
            _ => return None,
        })
    }

    fn of(metadata: &Metadata<'_>) -> Option<Self> {
        Some(match *metadata.level() {
            tracing::Level::ERROR => Self::Error,
            // The old server keeps its lines until it goes.
            tracing::Level::WARN | tracing::Level::INFO if crate::brand::IS_COMPANION => Self::Info,
            // Fields: this one was not gone through yet.
            tracing::Level::INFO if metadata.fields().len() == 1 => Self::Info,
            tracing::Level::WARN | tracing::Level::INFO => Self::Debug,
            tracing::Level::DEBUG => Self::Debug,
            tracing::Level::TRACE => return None,
        })
    }

    /// As wide as the longest one.
    fn padded(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Info => "info ",
            Self::Debug => "debug",
        }
    }
}

/// Whether a person may give this name to a level.
pub(crate) fn is_level(name: &str) -> bool {
    Level::named(name).is_some()
}

struct Own {
    /// What this process is: `tui`, `cmd` or `helper`.
    who: &'static str,
    /// `APOLLO_LOG` decides, and not the setting.
    fixed: bool,
}

static OWN: OnceLock<Own> = OnceLock::new();
/// The most this process writes.
static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);

/// What a process with these arguments is: a window, the helper or a command.
fn who(args: &[String]) -> &'static str {
    let mut words = args.iter().skip(1).map(String::as_str);
    while let Some(word) = words.next() {
        return match word {
            "--session" | "--remote" | "--remote-keybindings" | "--workspace" => {
                words.next();
                continue;
            }
            _ if word == "--machine" || word.starts_with("--machine=") => "cmd",
            _ if word.starts_with('-') => continue,
            // The window can be on another computer.
            "client" | "remote-client-bridge" => "tui",
            "session" if words.next() == Some("attach") => "tui",
            "helper" => "helper",
            _ => "cmd",
        };
    }
    "tui"
}

/// From now on this process writes logs. Call it before there are threads: what it starts doesn't
/// get `APOLLO_LOG`.
pub(crate) fn start(args: &[String]) {
    let asked = std::env::var(VARIABLE).ok().filter(|name| !name.is_empty());
    std::env::remove_var(VARIABLE);
    let own = Own {
        who: who(args),
        fixed: asked.is_some(),
    };
    if OWN.set(own).is_err() || tracing::subscriber::set_global_default(Log).is_err() {
        return;
    }
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let at = panic
            .location()
            .map(|at| format!(" at {}:{}", at.file(), at.line()))
            .unwrap_or_default();
        // Only a text of the source: any other can hold what was read or typed.
        match panic.payload().downcast_ref::<&'static str>() {
            Some(text) => tracing::error!("panic{at}: {text}"),
            None => tracing::error!("panic{at}"),
        }
        default(panic);
    }));
    match asked {
        Some(name) => set_level(&name, VARIABLE),
        None => follow(crate::config::log_setting().as_deref()),
    }
}

/// Takes over the setting `log`, unless `APOLLO_LOG` decides.
pub(crate) fn follow(setting: Option<&str>) {
    if OWN.get().is_some_and(|own| !own.fixed) {
        set_level(setting.unwrap_or("info"), "the setting log");
    }
}

fn set_level(name: &str, what: &str) {
    let level = Level::named(name);
    LEVEL.store(level.unwrap_or(Level::Info) as u8, Ordering::Relaxed);
    tracing::callsite::rebuild_interest_cache();
    if level.is_some() {
        over("log level");
    } else if !is_command() && began("log level") {
        tracing::error!("{what} must be error, info or debug; it counts as info");
    }
}

/// Whether this process answers one command. It tells its errors to the person who runs it.
pub(crate) fn is_command() -> bool {
    OWN.get().is_none_or(|own| own.who == "cmd")
}

/// The first line of a process that stays.
pub(crate) fn started() {
    let session = crate::session::display_name();
    let version = crate::build_info::version();
    if is_command() {
        tracing::debug!("started, apollo {version}, session {session}");
    } else {
        tracing::info!("started, apollo {version}, session {session}");
    }
}

/// Its last line, with the reason. Only the first one counts: it is nearest to the cause.
pub(crate) fn ended(why: &str) {
    static ENDED: AtomicBool = AtomicBool::new(false);
    if ENDED.swap(true, Ordering::Relaxed) {
        return;
    }
    if is_command() {
        tracing::debug!("ended: {why}");
    } else {
        tracing::info!("ended: {why}");
    }
}

/// Where the log is.
pub(crate) fn path() -> PathBuf {
    // The old server keeps its own log until it goes.
    if crate::brand::IS_COMPANION {
        return crate::session::data_dir().join("apollo-server.log");
    }
    crate::config::state_dir().join(FILE)
}

/// What goes on at the moment: things that failed and are tried again.
static GOING_ON: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Notes that `what` goes on. Whether it is news.
pub(crate) fn began(what: &str) -> bool {
    let mut going_on = GOING_ON.lock().unwrap_or_else(PoisonError::into_inner);
    !going_on.contains(what) && going_on.insert(what.to_owned())
}

/// Notes that `what` is over. Whether it went on until now.
pub(crate) fn over(what: &str) -> bool {
    let mut going_on = GOING_ON.lock().unwrap_or_else(PoisonError::into_inner);
    going_on.remove(what)
}

/// `what` failed and is tried again: one `error` when that begins, and `debug` until it is `over`.
macro_rules! failing {
    ($what:expr, $($text:tt)*) => {
        if $crate::logging::began($what) {
            tracing::error!($($text)*)
        } else {
            tracing::debug!($($text)*)
        }
    };
}
pub(crate) use failing;

/// What a log can have of an error that may come from anywhere: the words of the system or of the
/// source, the code that core gave, where a parser stopped, or else only its kind.
pub(crate) fn known(error: &(dyn std::error::Error + 'static)) -> String {
    if let Some(error) = error.downcast_ref::<io::Error>() {
        return match error.get_ref() {
            None => error.to_string(),
            Some(inner) if inner.is::<crate::core::CoreError>() => known(inner),
            Some(_) => error.kind().to_string(),
        };
    }
    if let Some(error) = error.downcast_ref::<crate::core::CoreError>() {
        let code = &error.kind;
        let plain = !code.is_empty()
            && code.len() <= 40
            && code.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'_'));
        return if plain {
            format!("apollo-core: {code}")
        } else {
            "apollo-core: another error".to_owned()
        };
    }
    if let Some(error) = error.downcast_ref::<crate::protocol::FramingError>() {
        use crate::protocol::FramingError::{Bincode, Io, Oversized, UnexpectedEof};
        return match error {
            Io(error) => known(error),
            Bincode(_) => "a message is not readable".to_owned(),
            Oversized { .. } | UnexpectedEof => error.to_string(),
        };
    }
    if let Some(error) = error.downcast_ref::<serde_json::Error>() {
        return format!(
            "not valid at line {}, column {}",
            error.line(),
            error.column()
        );
    }
    "an error of another kind".to_owned()
}

/// Turns the events of `tracing` into lines.
struct Log;

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event()
            // What the libraries log is not ours.
            && metadata.target().starts_with("apollo")
            && Level::of(metadata).is_some_and(|level| level as u8 <= LEVEL.load(Ordering::Relaxed))
    }

    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if self.enabled(metadata) {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(match LEVEL.load(Ordering::Relaxed) {
            0 => LevelFilter::ERROR,
            1 => LevelFilter::INFO,
            _ => LevelFilter::DEBUG,
        })
    }

    fn event(&self, event: &Event<'_>) {
        let (Some(own), Some(level)) = (OWN.get(), Level::of(event.metadata())) else {
            return;
        };
        let mut text = Text::default();
        event.record(&mut text);
        let text = format!("{}{}", text.message, text.fields);
        let line = line(time::OffsetDateTime::now_utc(), level, own.who, &text);
        // Nobody can help when that fails, and the screen belongs to the panes.
        let _ = append(&path(), &line);
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

#[derive(Default)]
struct Text {
    message: String,
    fields: String,
}

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        // Other fields can hold anything, so only the old server writes them.
        let _ = if field.name() == "message" {
            write!(self.message, "{value:?}")
        } else if crate::brand::IS_COMPANION {
            write!(self.fields, " {}={value:?}", field.name())
        } else {
            Ok(())
        };
    }
}

/// One line, with everything escaped that could make it two.
fn line(at: time::OffsetDateTime, level: Level, who: &str, text: &str) -> String {
    let (year, month, day) = (at.year(), u8::from(at.month()), at.day());
    let (hour, minute, second, ms) = (at.hour(), at.minute(), at.second(), at.millisecond());
    let mut line = format!(
        "{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z {} {who}[{}]: ",
        level.padded(),
        std::process::id()
    );
    for c in text.chars() {
        // Line breaks, and what turns the rest of a line around.
        let odd = matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if c.is_control() || odd {
            line.extend(c.escape_default());
        } else {
            line.push(c);
        }
    }
    line.push('\n');
    line
}

/// Opens the log for each line: another process may have moved it aside meanwhile.
fn append(log: &Path, line: &str) -> io::Result<()> {
    let is_full = |file: std::fs::Metadata| file.len() + line.len() as u64 > LIMIT;
    let mut file = open(log)?;
    if file.metadata().is_ok_and(is_full) {
        move_aside(log, is_full)?;
        file = open(log)?;
    }
    file.write_all(line.as_bytes())
}

fn open(log: &Path) -> io::Result<std::fs::File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(log).or_else(|error| {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(error);
        }
        std::fs::create_dir_all(log.parent().unwrap_or(Path::new(".")))?;
        options.open(log)
    })
}

fn move_aside(log: &Path, is_full: impl Fn(std::fs::Metadata) -> bool) -> io::Result<()> {
    let older = log.with_extension("log.1");
    // One process moves it. The others go on in the new one, or for a line in the older one.
    let turn = open(&older)?;
    if turn.try_lock().is_ok() && std::fs::metadata(log).is_ok_and(is_full) {
        std::fs::rename(log, &older)?;
    }
    Ok(())
}

pub(crate) fn api_request_started(request_id: &str, method: &'static str, changes_ui: bool) {
    let event = "api.request.start";
    let subsystem = "api";
    let outcome = "started";
    let message = "api request received";
    if changes_ui && !is_routine_api_method(method) {
        tracing::info!(
            event,
            subsystem,
            outcome,
            request_id,
            method,
            changes_ui,
            "{message}"
        );
    } else {
        tracing::debug!(
            event,
            subsystem,
            outcome,
            request_id,
            method,
            changes_ui,
            "{message}"
        );
    }
}

pub(crate) fn api_request_completed(
    request_id: &str,
    method: &'static str,
    outcome: &'static str,
    changes_ui: bool,
) {
    let event = "api.request.complete";
    let subsystem = "api";
    let message = "api request completed";
    if outcome != "ok" || (changes_ui && !is_routine_api_method(method)) {
        tracing::info!(event, subsystem, outcome, request_id, method, "{message}");
    } else {
        tracing::debug!(event, subsystem, outcome, request_id, method, "{message}");
    }
}

fn is_routine_api_method(method: &str) -> bool {
    matches!(
        method,
        "pane.get"
            | "pane.read"
            | "pane.list"
            | "workspace.list"
            | "tab.list"
            | "pane.report_agent"
            | "pane.report_agent_session"
            | "pane.report_metadata"
    )
}

pub(crate) fn api_request_failed(request_id: &str, method: &'static str, err: &str) {
    tracing::warn!(
        event = "api.request.fail",
        subsystem = "api",
        outcome = "error",
        request_id,
        method,
        err,
        "api request failed"
    );
}

pub(crate) fn api_wait_started(request_id: &str, pane_id: &str, timeout_ms: Option<u64>) {
    tracing::info!(
        event = "api.wait.start",
        subsystem = "api",
        outcome = "started",
        request_id,
        pane_id,
        timeout_ms,
        "api output wait started"
    );
}

pub(crate) fn api_wait_completed(request_id: &str, pane_id: &str, outcome: &'static str) {
    tracing::info!(
        event = "api.wait.complete",
        subsystem = "api",
        outcome,
        request_id,
        pane_id,
        "api output wait finished"
    );
}

pub(crate) fn api_wait_timed_out(request_id: &str, pane_id: &str) {
    tracing::warn!(
        event = "api.wait.timeout",
        subsystem = "api",
        outcome = "timeout",
        request_id,
        pane_id,
        "api output wait timed out"
    );
}

pub(crate) fn pane_spawn_started(
    pane_id: u32,
    rows: u16,
    cols: u16,
    scrollback_limit_bytes: usize,
) {
    tracing::info!(
        event = "pane.spawn.start",
        subsystem = "pane",
        outcome = "started",
        pane_id,
        rows,
        cols,
        scrollback_limit_bytes,
        "spawning pane terminal"
    );
}

pub(crate) fn pane_spawned(pane_id: u32, pid: u32) {
    tracing::info!(
        event = "pane.spawned",
        subsystem = "pane",
        outcome = "ok",
        pane_id,
        pid,
        "pane child spawned"
    );
}

pub(crate) fn pane_exited(pane_id: u32, status: &str) {
    tracing::info!(
        event = "pane.exit",
        subsystem = "pane",
        outcome = "completed",
        pane_id,
        status,
        "pane child exited"
    );
}

pub(crate) fn pane_exit_failed(pane_id: u32, err: &str) {
    tracing::error!(
        event = "pane.exit",
        subsystem = "pane",
        outcome = "error",
        pane_id,
        err,
        "pane child wait failed"
    );
}

pub(crate) fn workspace_renamed(workspace_id: &str) {
    tracing::info!(
        event = "workspace.rename",
        subsystem = "workspace",
        outcome = "ok",
        workspace_id,
        "workspace renamed"
    );
}

pub(crate) fn tab_renamed(workspace_id: &str, tab_id: &str) {
    tracing::info!(
        event = "tab.rename",
        subsystem = "tab",
        outcome = "ok",
        workspace_id,
        tab_id,
        "tab renamed"
    );
}

pub(crate) fn session_saved(path: &Path, workspaces: usize) {
    tracing::info!(
        event = "persist.save",
        subsystem = "persist",
        outcome = "ok",
        path = %path.display(),
        workspaces,
        "session saved"
    );
}

pub(crate) fn session_save_failed(path: &Path, err: &str) {
    tracing::error!(
        event = "persist.save",
        subsystem = "persist",
        outcome = "error",
        path = %path.display(),
        err,
        "failed to save session"
    );
}

pub(crate) fn session_cleared(path: &Path) {
    tracing::info!(
        event = "persist.clear",
        subsystem = "persist",
        outcome = "ok",
        path = %path.display(),
        "session cleared"
    );
}

pub(crate) fn session_clear_failed(path: &Path, err: &str) {
    tracing::error!(
        event = "persist.clear",
        subsystem = "persist",
        outcome = "error",
        path = %path.display(),
        err,
        "failed to clear session"
    );
}

pub(crate) fn session_restored(workspaces: usize, outcome: &'static str) {
    tracing::info!(
        event = "persist.restore",
        subsystem = "persist",
        outcome,
        workspaces,
        "session restore evaluated"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &str) -> Vec<String> {
        std::iter::once("apollo")
            .chain(words.split_whitespace())
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn an_event_is_one_line_whatever_is_in_its_text() {
        let at = time::OffsetDateTime::from_unix_timestamp_nanos(1_798_565_412_007_900_000);
        let text = "lost: a\nb\r\u{1b}[31m\u{2028}c \u{202e}d 登录";
        assert_eq!(
            line(at.unwrap(), Level::Info, "tui", text),
            format!(
                "2026-12-29T17:30:12.007Z info  tui[{}]: \
                 lost: a\\nb\\r\\u{{1b}}[31m\\u{{2028}}c \\u{{202e}}d 登录\n",
                std::process::id()
            )
        );
        let widths = [Level::Error, Level::Info, Level::Debug].map(|level| level.padded().len());
        assert_eq!(widths, [5; 3]);
    }

    #[test]
    fn a_process_says_what_it_is() {
        for (words, is) in [
            ("", "tui"),
            ("--session work", "tui"),
            ("--workspace=pane", "tui"),
            ("--remote box --session work", "tui"),
            ("session attach work", "tui"),
            ("client", "tui"),
            ("session list", "cmd"),
            ("--session work pane list", "cmd"),
            ("--machine box pane list", "cmd"),
            ("server", "cmd"),
            ("helper", "helper"),
        ] {
            assert_eq!(who(&args(words)), is, "{words}");
        }
    }

    #[test]
    fn a_full_log_moves_aside_and_there_are_never_more_than_two() {
        let folder = std::env::temp_dir().join(format!("apollo-log-test-{}", std::process::id()));
        let log = folder.join("new").join(FILE);
        let writers: Vec<_> = (0..4)
            .map(|writer| {
                let log = log.clone();
                std::thread::spawn(move || {
                    for n in 0..9_000 {
                        append(&log, &format!("{writer} {n:06} {}\n", "x".repeat(80))).unwrap();
                    }
                })
            })
            .collect();
        writers
            .into_iter()
            .for_each(|writer| writer.join().unwrap());
        let mut files: Vec<_> = std::fs::read_dir(log.parent().unwrap())
            .unwrap()
            .map(|file| file.unwrap())
            .map(|file| (file.file_name(), file.metadata().unwrap().len()))
            .collect();
        files.sort();
        let names: Vec<_> = files
            .iter()
            .map(|(name, _)| name.to_str().unwrap())
            .collect();
        assert_eq!(names, [FILE, "apollo.log.1"]);
        // A line that was on its way when the log moved can still end up there.
        assert!(
            files.iter().all(|(_, size)| *size < LIMIT + 1000),
            "{files:?}"
        );
        for file in [log.clone(), log.with_extension("log.1")] {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(text.lines().all(|line| line.len() == 89), "a line was torn");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_fails_again_and_again_begins_once_and_ends_once() {
        assert!(!over("logging test"));
        let news = [
            began("logging test"),
            began("logging test"),
            began("logging test 2"),
        ];
        assert_eq!(news, [true, false, true]);
        assert_eq!([over("logging test"), over("logging test")], [true, false]);
        assert!(over("logging test 2"));
    }

    #[test]
    fn of_an_error_from_elsewhere_only_its_kind_is_known() {
        let parser = serde_json::from_str::<u32>(r#""SECRET""#).unwrap_err();
        assert_eq!(known(&parser), "not valid at line 1, column 8");
        assert_eq!(known(&io::Error::from(parser)), "invalid data");
        assert_eq!(known(&io::Error::other("SECRET")), "other error");
        assert!(known(&io::Error::from_raw_os_error(2)).contains("os error 2"));
        let core = |kind: &str| crate::core::CoreError {
            kind: kind.to_owned(),
            message: "SECRET".to_owned(),
            data: serde_json::Value::Null,
        };
        assert_eq!(known(&core("not_found")), "apollo-core: not_found");
        assert_eq!(
            known(&io::Error::from(core("not_found"))),
            "apollo-core: not_found"
        );
        assert_eq!(known(&core("SECRET")), "apollo-core: another error");
        assert_eq!(known(&std::fmt::Error), "an error of another kind");
    }

    /// Talk to the person who runs a command, before or after a window.
    const TALKERS: [&str; 11] = [
        "main.rs",
        "cli.rs",
        "cli/",
        "client/mod.rs",
        "client/terminal_sessions.rs",
        "import.rs",
        "integration/registry.rs",
        "remote.rs",
        "remote/",
        "server/headless/bootstrap.rs",
        "update.rs",
    ];
    /// Not gone through yet.
    const LATER: [&str; 25] = [
        "api/",
        "app/agent_resume.rs",
        "app/agent_watch.rs",
        "app/api.rs",
        "app/api/",
        "app/followed_",
        "app/on_core.rs",
        "app/plugins_on_core.rs",
        "app/recovery.rs",
        "app/session.rs",
        "app/shared_events.rs",
        "app/windows.rs",
        "app/worktrees.rs",
        "core/",
        "engine.rs",
        "import.rs",
        "kitty_graphics.rs",
        "pane",
        "persist/",
        "platform/macos/launchd_spawn.rs",
        "plugin_runs.rs",
        "pty/",
        "remote/",
        "server/",
        "shared/",
    ];

    fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
        for file in std::fs::read_dir(folder).unwrap() {
            let path = file.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }

    #[test]
    fn code_logs_only_here_and_only_a_text_of_its_own() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        sources(&root.join("../../ghostty-vt/src"), &mut files);
        assert!(files.len() > 100);
        let wrong = |pattern: &str| regex::Regex::new(pattern).unwrap();
        let rules = [
            (
                "three levels",
                wrong(r"\b(warn|trace)!\s*\(|\blog::(error|warn|info|debug|trace)!"),
            ),
            (
                "one text, no fields",
                wrong(r#"\b(error|info|debug)!\s*\(\s*(target: LOG_TARGET,\s*)?[^"\s$t]"#),
            ),
            (
                "nobody else logs",
                wrong(r"\bset_(global_)?default\(|\bdbg!\s*\(|\bevent!\s*\("),
            ),
        ];
        let printing = wrong(r"\beprint(ln)?!|\bstderr\(\)");
        let tests = wrong(r"(?m)^#\[cfg\([^\n]*\btest\b[^\n]*\]\nmod \w+ \{");
        let mut found = Vec::new();
        for file in files {
            let name = file
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let is_test = name.contains("tests/") || name.ends_with("tests.rs");
            if is_test || name == "logging.rs" || name == "integration/test_support.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            let end = tests.find(&text).map_or(text.len(), |tests| tests.start());
            let text = &text[..end];
            if !TALKERS.iter().any(|talker| name.starts_with(talker)) && printing.is_match(text) {
                found.push(format!("{name}: prints"));
            }
            if LATER.iter().any(|later| name.starts_with(later)) {
                continue;
            }
            for (rule, pattern) in &rules {
                for at in pattern.find_iter(text) {
                    let line = text[..at.start()].matches('\n').count() + 1;
                    found.push(format!("{name}:{line}: {rule}"));
                }
            }
        }
        assert!(found.is_empty(), "{found:#?}");
    }
}
