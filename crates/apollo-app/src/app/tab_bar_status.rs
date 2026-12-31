use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};

use super::{state::TabBarStatusSegment, App};
use crate::config::TabBarRightEntryConfig;
use crate::core::{Core, CoreError};
use crate::engine::Role;
use crate::place::{place, Facts};

const DATETIME_REFRESH_INTERVAL: Duration = Duration::from_secs(1);
/// For core's answer after the time of a command is over.
const COMMAND_ANSWER: Duration = Duration::from_secs(20);
const MAX_STATUS_TEXT_CHARS: usize = 80;

pub(super) struct TabBarDatetimeRuntime {
    segment_index: usize,
    format: time::format_description::OwnedFormatItem,
}

pub(super) struct TabBarCommandRuntime {
    segment_index: usize,
    command: String,
    interval: Duration,
    timeout: Duration,
    next_run_at: std::time::Instant,
    running: bool,
}

/// The commands that run now, by their calls to core, or `None` when they have to end.
pub(super) struct Runs(Mutex<Option<HashSet<u64>>>);

impl Default for Runs {
    fn default() -> Self {
        Self(Mutex::new(Some(HashSet::new())))
    }
}

impl Runs {
    fn lock(&self) -> MutexGuard<'_, Option<HashSet<u64>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs a command, if it does not have to end already.
    fn run(&self, core: &Core, params: Value, limit: Duration) -> Result<Value, CoreError> {
        let over = || CoreError::new("cancelled", "the command is not needed any more");
        if self.lock().is_none() {
            return Err(over());
        }
        // Without the lock: the line can be slow, and the window ends all of them with it.
        let asked = core.ask("machine.exec", params)?;
        let is_counted = self.lock().as_mut().map(|calls| calls.insert(asked.id()));
        if is_counted.is_none() {
            core.cancel(asked.id());
            return Err(over());
        }
        let ended = core.hear_for(&asked, limit);
        if let Some(calls) = self.lock().as_mut() {
            calls.remove(&asked.id());
        }
        ended
    }

    fn end(&self, core: &Core) {
        let calls = self.lock().take();
        calls.into_iter().flatten().for_each(|call| core.cancel(call));
    }
}

impl App {
    pub(super) fn configure_tab_bar_status(
        &mut self,
        entries: &[TabBarRightEntryConfig],
        separator: &str,
    ) {
        self.tab_bar_datetimes.clear();
        self.tab_bar_commands.clear();
        self.stop_tab_bar_commands();
        self.state.tab_bar_right.clear();
        self.state.tab_bar_right_separator = sanitize_separator(separator);

        let now = std::time::Instant::now();
        for entry in entries
            .iter()
            .take(crate::config::MAX_TAB_BAR_RIGHT_ENTRIES)
        {
            match entry {
                TabBarRightEntryConfig::Zoom => {
                    self.state.tab_bar_right.push(TabBarStatusSegment::Zoom);
                }
                TabBarRightEntryConfig::Hostname => {
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Text(sanitize_status_text(
                            crate::place::place().hostname().as_deref().unwrap_or_default(),
                        )));
                }
                TabBarRightEntryConfig::Datetime { format } => {
                    let Ok(format) = crate::config::parse_tab_bar_datetime_format(format) else {
                        continue;
                    };
                    let value = format_local_datetime(&format);
                    let segment_index = self.state.tab_bar_right.len();
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Text(value));
                    self.tab_bar_datetimes.push(TabBarDatetimeRuntime {
                        segment_index,
                        format,
                    });
                }
                TabBarRightEntryConfig::Text { text } => {
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Text(sanitize_literal_text(text)));
                }
                TabBarRightEntryConfig::Command {
                    command,
                    interval_seconds,
                    timeout_seconds,
                } => {
                    // Only a window shows what it says.
                    if !matches!(crate::engine::role(), None | Some(Role::Window))
                        || !crate::platform::status_commands_supported()
                        || command.trim().is_empty()
                        || *interval_seconds == 0
                        || *interval_seconds > crate::config::MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS
                        || *timeout_seconds == 0
                        || *timeout_seconds > crate::config::MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS
                    {
                        continue;
                    }
                    let segment_index = self.state.tab_bar_right.len();
                    self.state
                        .tab_bar_right
                        .push(TabBarStatusSegment::Text(None));
                    self.tab_bar_commands.push(TabBarCommandRuntime {
                        segment_index,
                        command: command.clone(),
                        interval: Duration::from_secs(*interval_seconds),
                        timeout: Duration::from_secs(*timeout_seconds),
                        next_run_at: now,
                        running: false,
                    });
                }
            }
        }

        self.next_tab_bar_datetime_refresh =
            (!self.tab_bar_datetimes.is_empty()).then_some(now + DATETIME_REFRESH_INTERVAL);
    }

    pub(crate) fn handle_tab_bar_status_tasks(&mut self, now: std::time::Instant) -> bool {
        let mut changed = false;

        if self
            .next_tab_bar_datetime_refresh
            .is_some_and(|deadline| now >= deadline)
        {
            for runtime in &self.tab_bar_datetimes {
                let value = format_local_datetime(&runtime.format);
                if let Some(TabBarStatusSegment::Text(current)) =
                    self.state.tab_bar_right.get_mut(runtime.segment_index)
                {
                    changed |= *current != value;
                    *current = value;
                }
            }
            self.next_tab_bar_datetime_refresh = Some(now + DATETIME_REFRESH_INTERVAL);
        }

        let command_due = self
            .tab_bar_commands
            .iter()
            .any(|runtime| !runtime.running && now >= runtime.next_run_at);
        if !command_due {
            return changed;
        }

        let generation = self.tab_bar_status_generation;
        let (environment, cwd) = self.custom_command_env();
        let core = self.core();
        for runtime in &mut self.tab_bar_commands {
            if runtime.running || now < runtime.next_run_at {
                continue;
            }
            runtime.next_run_at = now.checked_add(runtime.interval).unwrap_or(now);
            let Some(core) = core.clone() else {
                continue;
            };
            let segment_index = runtime.segment_index;
            let timeout = runtime.timeout;
            let mut params = command_params(&runtime.command);
            params["env"] = environment.iter().cloned().collect();
            params["cwd"] = json!(cwd);
            params["timeout"] = json!(timeout.as_secs());
            let events = self.event_tx.clone();
            let runs = Arc::clone(&self.tab_bar_runs);
            let started = crate::thread_spawn::spawn_named("apollo-status-command", move || {
                let result = run_status_command(&core, &runs, params, timeout);
                let _ = events.blocking_send(crate::events::AppEvent::TabBarCommandFinished {
                    generation,
                    segment_index,
                    result,
                });
            });
            match started {
                Ok(_) => {
                    crate::logging::works("status commands");
                    runtime.running = true;
                }
                Err(error) => crate::logging::failing!(
                    "status commands",
                    "cannot run a command of the tab bar: {}",
                    crate::logging::known(&error)
                ),
            }
        }

        changed
    }

    /// Ends the commands that still run. What they say after this counts no more.
    pub(super) fn stop_tab_bar_commands(&mut self) {
        self.tab_bar_status_generation = self.tab_bar_status_generation.wrapping_add(1);
        let runs = std::mem::take(&mut self.tab_bar_runs);
        if let Some(core) = self.core() {
            runs.end(&core);
        }
    }

    pub(crate) fn next_tab_bar_status_deadline(&self) -> Option<std::time::Instant> {
        self.tab_bar_commands
            .iter()
            .filter(|runtime| !runtime.running)
            .map(|runtime| runtime.next_run_at)
            .chain(self.next_tab_bar_datetime_refresh)
            .min()
    }

    pub(super) fn handle_tab_bar_command_finished(
        &mut self,
        generation: u64,
        segment_index: usize,
        result: Result<Option<String>, String>,
    ) -> bool {
        if generation != self.tab_bar_status_generation {
            return false;
        }
        let Some(runtime) = self
            .tab_bar_commands
            .iter_mut()
            .find(|runtime| runtime.segment_index == segment_index)
        else {
            return false;
        };
        runtime.running = false;

        let what = format!("the command at place {} of the tab bar", segment_index + 1);
        let output = match result {
            Ok(output) => {
                crate::logging::works(&what);
                output
            }
            Err(_) => {
                crate::logging::failing!(&what, "{what} failed");
                None
            }
        };
        let Some(TabBarStatusSegment::Text(current)) =
            self.state.tab_bar_right.get_mut(segment_index)
        else {
            return false;
        };
        let changed = *current != output;
        *current = output;
        changed
    }
}

fn format_local_datetime(format: &time::format_description::OwnedFormatItem) -> Option<String> {
    let datetime = crate::platform::local_datetime()?;
    datetime
        .format(format)
        .ok()
        .and_then(|value| sanitize_status_text(&value))
}

fn sanitize_separator(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .collect()
}

fn sanitize_literal_text(value: &str) -> Option<String> {
    let value: String = value
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    (!value.is_empty()).then_some(value)
}

fn sanitize_status_text(value: &str) -> Option<String> {
    let value: String = value
        .trim()
        .chars()
        .filter(|character| !character.is_control() && !is_unicode_format_control(*character))
        .take(MAX_STATUS_TEXT_CHARS)
        .collect();
    (!value.is_empty()).then_some(value)
}

fn is_unicode_format_control(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061c}'
            | '\u{06dd}'
            | '\u{070f}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08e2}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

fn command_output_text(output: &[u8]) -> Option<String> {
    let output = String::from_utf8_lossy(output);
    let output = strip_terminal_control_sequences(output.as_bytes());
    let output = String::from_utf8_lossy(&output);
    output.lines().next_back().and_then(sanitize_status_text)
}

#[derive(Clone, Copy)]
enum ControlSequenceState {
    Text,
    Escape,
    EscapeIntermediate,
    Csi,
    Osc,
    StString,
}

fn strip_terminal_control_sequences(value: &[u8]) -> Vec<u8> {
    use ControlSequenceState::*;

    let mut output = Vec::with_capacity(value.len());
    let mut state = Text;
    for &byte in value {
        state = match (state, byte) {
            (Text, b'\x1b') => Escape,
            (Text, _) => {
                output.push(byte);
                Text
            }
            (Escape, b'[') => Csi,
            (Escape, b']') => Osc,
            (Escape, b'P' | b'X' | b'^' | b'_') => StString,
            (Escape, 0x20..=0x2f) => EscapeIntermediate,
            (Escape, 0x30..=0x7e) => Text,
            (Escape, b'\x1b') => Escape,
            (Escape, b'\x18' | b'\x1a') => Text,
            (Escape, byte) if byte.is_ascii_control() => Escape,
            (Escape, _) => {
                output.push(byte);
                Text
            }
            (EscapeIntermediate, 0x20..=0x2f) => EscapeIntermediate,
            (EscapeIntermediate, 0x30..=0x7e) => Text,
            (EscapeIntermediate, b'\x1b') => Escape,
            (EscapeIntermediate, b'\x18' | b'\x1a') => Text,
            (EscapeIntermediate, byte) if byte.is_ascii_control() => EscapeIntermediate,
            (EscapeIntermediate, _) => {
                output.push(byte);
                Text
            }
            (Csi, 0x20..=0x3f) => Csi,
            (Csi, 0x40..=0x7e) => Text,
            (Csi, b'\x1b') => Escape,
            (Csi, b'\x18' | b'\x1a') => Text,
            (Csi, byte) if byte.is_ascii_control() => Csi,
            (Csi, _) => {
                output.push(byte);
                Text
            }
            (Osc, b'\x07') => Text,
            (Osc, b'\x1b') => Escape,
            (Osc, b'\x18' | b'\x1a') => Text,
            (Osc, _) => Osc,
            (StString, b'\x1b') => Escape,
            (StString, b'\x18' | b'\x1a') => Text,
            (StString, _) => StString,
        };
    }
    output
}

/// `argv` or `line` of core's `machine.exec`, for the shell that runs every custom command.
fn command_params(command: &str) -> Value {
    if !place().is_here() {
        return params_there(command, place().facts());
    }
    if cfg!(windows) {
        return line_on_windows(command);
    }
    let process = crate::platform::detached_custom_command_process(command);
    let argv: Vec<_> = std::iter::once(process.get_program())
        .chain(process.get_args())
        .map(|word| word.to_string_lossy())
        .collect();
    json!({"argv": argv})
}

fn line_on_windows(command: &str) -> Value {
    let (name, value) = crate::platform::ONLY_IN_PATH;
    json!({"line": command, "env": {name: value}})
}

/// The same on another machine, whose system can be another one.
fn params_there(command: &str, facts: &Facts) -> Value {
    if facts.is_windows() {
        line_on_windows(command)
    } else {
        json!({"argv": ["/bin/sh", "-lc", command]})
    }
}

fn run_status_command(
    core: &Core,
    runs: &Runs,
    params: Value,
    timeout: Duration,
) -> Result<Option<String>, String> {
    let _place = super::command_places::Place::take(core, timeout + COMMAND_ANSWER)?;
    let ended = runs.run(core, params, timeout + COMMAND_ANSWER);
    command_result(&ended.map_err(|error| error.to_string())?, timeout)
}

/// What a command that ended says: its last line.
fn command_result(ended: &Value, timeout: Duration) -> Result<Option<String>, String> {
    if ended["timed_out"] == true {
        return Err(format!("timed out after {}s", timeout.as_secs()));
    }
    match (&ended["code"], &ended["signal"]) {
        (code, _) if *code == 0 => {}
        (Value::Null, signal) => return Err(format!("ended by signal {signal}")),
        (code, _) => return Err(format!("exited with {code}")),
    }
    if ended["truncated"] == true {
        return Err("wrote too much".into());
    }
    let output = base64::engine::general_purpose::STANDARD
        .decode(ended["stdout"].as_str().unwrap_or_default())
        .map_err(|error| error.to_string())?;
    Ok(command_output_text(&output))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn test_app() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            api_rx,
            crate::api::EventHub::default(),
        )
    }

    #[test]
    fn a_command_there_gets_the_shell_of_its_system() {
        let on = |os: &str| Facts {
            os: os.into(),
            ..Facts::default()
        };
        let windows = params_there("echo %OS% \"a b\"", &on("windows"));
        let env = json!({"NoDefaultCurrentDirectoryInExePath": "1"});
        assert_eq!(windows, json!({"line": "echo %OS% \"a b\"", "env": env}));
        for os in ["linux", "macos"] {
            let unix = params_there("echo \"a b\"", &on(os));
            assert_eq!(unix, json!({"argv": ["/bin/sh", "-lc", "echo \"a b\""]}));
        }
    }

    #[test]
    fn a_command_says_its_last_line_or_why_not() {
        let result = |ended: Value| command_result(&ended, Duration::from_secs(3));
        let stdout = base64::engine::general_purpose::STANDARD.encode("old\nfinal\n");
        let said = json!({"code": 0, "stdout": stdout, "timed_out": false, "truncated": false});
        assert_eq!(result(said.clone()), Ok(Some("final".into())));
        let but = |name: &str, value: Value| {
            let mut ended = said.clone();
            ended[name] = value;
            result(ended).unwrap_err()
        };
        assert_eq!(but("code", json!(3)), "exited with 3");
        assert_eq!(but("timed_out", json!(true)), "timed out after 3s");
        assert_eq!(but("truncated", json!(true)), "wrote too much");
        let killed = json!({"code": null, "signal": 9, "stdout": ""});
        assert_eq!(result(killed).unwrap_err(), "ended by signal 9");
    }

    #[test]
    fn stale_command_result_does_not_replace_reloaded_status() {
        let mut app = test_app();
        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Command {
                command: "status".into(),
                interval_seconds: 5,
                timeout_seconds: 2,
            }],
            " ",
        );
        let stale_generation = app.tab_bar_status_generation;
        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Text {
                text: "fresh".into(),
            }],
            " ",
        );

        app.handle_tab_bar_command_finished(stale_generation, 0, Ok(Some("stale".into())));

        assert_eq!(
            app.state.tab_bar_right,
            vec![TabBarStatusSegment::Text(Some("fresh".into()))]
        );
    }

    #[test]
    fn a_running_command_has_no_second_deadline() {
        let mut app = test_app();
        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Command {
                command: "status".into(),
                interval_seconds: 5,
                timeout_seconds: 2,
            }],
            " ",
        );
        assert!(app.next_tab_bar_status_deadline().is_some());
        app.tab_bar_commands[0].running = true;
        assert_eq!(app.next_tab_bar_status_deadline(), None);
        let generation = app.tab_bar_status_generation;
        app.handle_tab_bar_command_finished(generation, 0, Ok(None));
        assert!(app.next_tab_bar_status_deadline().is_some());
    }

    #[test]
    fn datetime_refresh_updates_its_segment_once_per_deadline() {
        let mut app = test_app();
        app.configure_tab_bar_status(
            &[TabBarRightEntryConfig::Datetime {
                format: "%Y-%m-%d %H:%M:%S".into(),
            }],
            " ",
        );
        app.state.tab_bar_right[0] = TabBarStatusSegment::Text(None);
        let deadline = app
            .next_tab_bar_datetime_refresh
            .expect("datetime refresh deadline");

        assert!(app.handle_tab_bar_status_tasks(deadline));
        assert!(matches!(
            &app.state.tab_bar_right[0],
            TabBarStatusSegment::Text(Some(value)) if !value.is_empty()
        ));
        assert!(!app.handle_tab_bar_status_tasks(deadline));
    }

    #[test]
    fn command_output_uses_sanitized_last_line() {
        assert_eq!(
            command_output_text(b"old\n win\x1b[31mter\r\n"),
            Some("winter".into())
        );
        assert_eq!(command_output_text(b"\r\n"), None);
    }

    #[test]
    fn command_output_strips_ansi_style_sequences() {
        assert_eq!(
            command_output_text(b"\x1b[32mHELLO\x1b[0m"),
            Some("HELLO".into())
        );
    }

    #[test]
    fn command_output_strips_terminal_control_sequence_families() {
        assert_eq!(
            command_output_text(b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\"),
            Some("link".into())
        );
        assert_eq!(
            command_output_text(b"\x1bPignored\x1b\\visible\x1b7"),
            Some("visible".into())
        );
        assert_eq!(command_output_text(b"\x1b[31m\x1b[0m"), None);
        assert_eq!(
            command_output_text(b"\x1b\x07[32mHELLO\x1b[0m"),
            Some("HELLO".into())
        );
        assert_eq!(
            command_output_text(b"\x1bPignored\x18VISIBLE"),
            Some("VISIBLE".into())
        );
        assert_eq!(
            command_output_text(b"\x1bPignored\x1b7VISIBLE"),
            Some("VISIBLE".into())
        );
        assert_eq!(
            command_output_text(b"\x1b]ignored\x1aVISIBLE"),
            Some("VISIBLE".into())
        );
        assert_eq!(command_output_text(b"\xc2\x1b[31m\xa2"), Some("��".into()));

        let styled = format!("\x1b[38;2;1;2;3m{}\x1b[0m", "x".repeat(80));
        assert_eq!(command_output_text(styled.as_bytes()), Some("x".repeat(80)));
    }

    #[test]
    fn status_text_strips_bidi_and_zero_width_format_controls() {
        assert_eq!(
            sanitize_status_text("safe\u{202e}evil\u{200b}"),
            Some("safeevil".into())
        );
    }

    #[test]
    fn separator_preserves_printable_spacing_and_drops_controls() {
        assert_eq!(sanitize_separator(" \x1b|\n "), " | ");
    }
}
