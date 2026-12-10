//! Best-effort executable observations from existing process probes, never argv or titles.
//! shortcut: short commands and shell builtins may run entirely between probes.

use std::time::{Duration, Instant};

use crate::api::schema::{TerminalCommandInfo, TerminalCommandStatus};

const MAX_EXECUTABLE_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandObservation {
    Running { process_id: u32, executable: String },
    Shell,
    Unavailable,
}

impl CommandObservation {
    /// `executable` must be a process name, not a joined command line or argv.
    pub fn from_process(process_id: u32, executable: &str) -> Self {
        let Some(executable) = safe_executable(executable) else {
            return Self::Unavailable;
        };
        if crate::platform::is_pane_shell_process_name(&executable) {
            Self::Shell
        } else {
            Self::Running {
                process_id,
                executable,
            }
        }
    }
}

/// Removes escape sequences before extracting a basename, including on Windows.
fn safe_executable(raw: &str) -> Option<String> {
    // Retain only the current basename, plus room for a removable .exe suffix.
    let mut basename_bytes = [0; MAX_EXECUTABLE_BYTES + 4];
    let mut basename_len = 0;
    let mut truncated = false;
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        let escape = match ch {
            '\u{1b}' => chars.next(),
            '\u{009b}' => Some('['),
            '\u{009d}' => Some(']'),
            '\u{0090}' => Some('P'),
            '\u{0098}' => Some('X'),
            '\u{009e}' => Some('^'),
            '\u{009f}' => Some('_'),
            _ => None,
        };
        if let Some(escape) = escape {
            match escape {
                '[' => {
                    for next in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                ']' | 'P' | 'X' | '^' | '_' => {
                    while let Some(next) = chars.next() {
                        if matches!(next, '\u{7}' | '\u{009c}') {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                '\u{20}'..='\u{2f}' => {
                    for next in chars.by_ref() {
                        if ('\u{30}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if !ch.is_control()
            && !matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            if matches!(ch, '/' | '\\') {
                basename_len = 0;
                truncated = false;
            } else if !(truncated || (basename_len == 0 && ch == '-')) {
                if basename_len + ch.len_utf8() <= basename_bytes.len() {
                    ch.encode_utf8(&mut basename_bytes[basename_len..]);
                    basename_len += ch.len_utf8();
                } else {
                    truncated = true;
                }
            }
        }
    }
    let basename = std::str::from_utf8(&basename_bytes[..basename_len]).ok()?;
    let basename = if !truncated
        && basename
            .get(basename.len().saturating_sub(4)..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".exe"))
    {
        &basename[..basename.len() - 4]
    } else {
        basename
    };
    let mut end = basename.len().min(MAX_EXECUTABLE_BYTES);
    while !basename.is_char_boundary(end) {
        end -= 1;
    }
    (end > 0).then(|| basename[..end].to_string())
}

/// Server-local identity for metadata comparison; elapsed running time is not a change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum CommandChangeKey {
    Running {
        process_id: u32,
        executable: String,
        started_at: Instant,
    },
    Last {
        executable: String,
        elapsed: Duration,
    },
    Unavailable,
}

/// Keeps at most one running observation and one observed completion.
#[derive(Debug, Clone, Default)]
pub struct CommandState {
    running: Option<(u32, String, Instant)>,
    last: Option<(String, Duration)>,
    observed_at: Option<Instant>,
}

impl CommandState {
    pub fn observe(&mut self, observation: CommandObservation, observed_at: Instant) -> bool {
        if self.observed_at.is_some_and(|latest| observed_at < latest) {
            return false;
        }
        self.observed_at = Some(observed_at);
        match observation {
            CommandObservation::Running {
                process_id,
                executable,
            } => {
                if self
                    .running
                    .as_ref()
                    .is_some_and(|(pid, name, _)| *pid == process_id && *name == executable)
                {
                    return false;
                }
                self.running = Some((process_id, executable, observed_at));
                self.last = None;
                true
            }
            CommandObservation::Shell => {
                let Some((_, executable, started_at)) = self.running.take() else {
                    return false;
                };
                self.last = Some((
                    executable,
                    observed_at.saturating_duration_since(started_at),
                ));
                true
            }
            CommandObservation::Unavailable => {
                let changed = self.running.is_some() || self.last.is_some();
                self.running = None;
                self.last = None;
                changed
            }
        }
    }

    pub(crate) fn change_key(&self) -> CommandChangeKey {
        if let Some((process_id, executable, started_at)) = &self.running {
            CommandChangeKey::Running {
                process_id: *process_id,
                executable: executable.clone(),
                started_at: *started_at,
            }
        } else if let Some((executable, elapsed)) = &self.last {
            CommandChangeKey::Last {
                executable: executable.clone(),
                elapsed: *elapsed,
            }
        } else {
            CommandChangeKey::Unavailable
        }
    }

    pub fn snapshot(&self, now: Instant) -> TerminalCommandInfo {
        let (state, executable, elapsed) = if let Some((_, executable, started_at)) = &self.running
        {
            (
                TerminalCommandStatus::Running,
                Some(executable.clone()),
                now.saturating_duration_since(*started_at),
            )
        } else if let Some((executable, elapsed)) = &self.last {
            (
                TerminalCommandStatus::Last,
                Some(executable.clone()),
                *elapsed,
            )
        } else {
            (TerminalCommandStatus::Unavailable, None, Duration::ZERO)
        };
        TerminalCommandInfo {
            state,
            executable,
            elapsed_ms: elapsed.as_millis().min(u64::MAX as u128) as u64,
        }
    }
}

/// Pure deduplication for the bounded runtime event channel.
pub(crate) fn changed_observation(
    previous: &mut Option<CommandObservation>,
    observation: CommandObservation,
) -> Option<CommandObservation> {
    if previous.as_ref() == Some(&observation) {
        return None;
    }
    *previous = Some(observation.clone());
    Some(observation)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{changed_observation, CommandObservation, CommandState};
    use crate::api::schema::TerminalCommandStatus;

    #[test]
    fn command_metadata_change_key_ignores_elapsed_but_tracks_same_executable_replacement() {
        let start = Instant::now();
        let mut command = CommandState::default();
        let unavailable = command.change_key();
        command.observe(CommandObservation::from_process(99, "sleep"), start);
        let running = command.change_key();
        assert_ne!(unavailable, running);
        command.observe(
            CommandObservation::from_process(99, "sleep"),
            start + Duration::from_secs(2),
        );
        assert_eq!(command.change_key(), running);
        assert_eq!(
            command.snapshot(start + Duration::from_secs(3)).elapsed_ms,
            3000
        );
        command.observe(
            CommandObservation::from_process(100, "sleep"),
            start + Duration::from_secs(4),
        );
        assert_ne!(command.change_key(), running);
        let replacement = command.change_key();
        command.observe(CommandObservation::Shell, start + Duration::from_secs(5));
        assert_ne!(command.change_key(), replacement);
        let last = command.change_key();
        command.observe(CommandObservation::Shell, start + Duration::from_secs(6));
        assert_eq!(command.change_key(), last);
        // A reused PID after observed completion is still a new command.
        command.observe(
            CommandObservation::from_process(99, "sleep"),
            start + Duration::from_secs(7),
        );
        assert_ne!(command.change_key(), running);
        command.observe(
            CommandObservation::Unavailable,
            start + Duration::from_secs(8),
        );
        assert_eq!(command.change_key(), unavailable);
    }

    #[test]
    fn command_telemetry_observed_shell_freezes_duration_without_resetting_identical_process() {
        let start = Instant::now();
        let running = CommandObservation::from_process(99, "/usr/bin/sleep");
        let mut state = CommandState::default();
        assert!(state.observe(running.clone(), start));
        assert!(!state.observe(running, start + Duration::from_secs(2)));
        let snapshot = state.snapshot(start + Duration::from_secs(3));
        assert_eq!(snapshot.state, TerminalCommandStatus::Running);
        assert_eq!(snapshot.executable.as_deref(), Some("sleep"));
        assert_eq!(snapshot.elapsed_ms, 3000);

        assert!(state.observe(CommandObservation::Shell, start + Duration::from_secs(4)));
        let snapshot = state.snapshot(start + Duration::from_secs(20));
        assert_eq!(snapshot.state, TerminalCommandStatus::Last);
        assert_eq!(snapshot.executable.as_deref(), Some("sleep"));
        assert_eq!(snapshot.elapsed_ms, 4000);
        assert!(!state.observe(CommandObservation::Shell, start + Duration::from_secs(21)));
    }

    #[test]
    fn command_telemetry_failed_probe_never_records_completion() {
        let start = Instant::now();
        let mut state = CommandState::default();
        assert_eq!(
            state.snapshot(start).state,
            TerminalCommandStatus::Unavailable
        );
        assert!(!state.observe(CommandObservation::Shell, start));
        state.observe(CommandObservation::from_process(99, "sleep"), start);
        assert!(state.observe(
            CommandObservation::Unavailable,
            start + Duration::from_secs(2)
        ));
        assert!(!state.observe(CommandObservation::Shell, start + Duration::from_secs(3)));
        let snapshot = state.snapshot(start + Duration::from_secs(4));
        assert_eq!(snapshot.state, TerminalCommandStatus::Unavailable);
        assert_eq!(snapshot.executable, None);
        assert_eq!(snapshot.elapsed_ms, 0);
    }

    #[test]
    fn command_telemetry_replacement_process_restarts_monotonic_duration() {
        let start = Instant::now();
        let mut state = CommandState::default();
        state.observe(CommandObservation::from_process(99, "sleep"), start);
        assert!(state.observe(
            CommandObservation::from_process(100, "sleep"),
            start + Duration::from_secs(3)
        ));
        assert_eq!(
            state.snapshot(start + Duration::from_secs(4)).elapsed_ms,
            1000
        );
        assert_eq!(state.snapshot(start).elapsed_ms, 0);
        assert!(state.observe(
            CommandObservation::from_process(100, "vim"),
            start + Duration::from_secs(5)
        ));
        assert_eq!(
            state.snapshot(start + Duration::from_secs(6)).elapsed_ms,
            1000
        );
    }

    #[test]
    fn command_telemetry_sanitizes_executable_and_bounds_utf8_bytes() {
        for (raw, expected) in [
            ("/usr/local/bin/vim", "vim"),
            (r"C:\Program Files\Editor\VIM.EXE", "VIM"),
            ("-vim", "vim"),
            (
                "\u{1b}[31m/usr/bin/vi\u{1b}[0mm\u{0000}\u{0085}\u{202e}\u{2066}",
                "vim",
            ),
            ("\u{1b}]0;private-title\u{7}vim", "vim"),
            ("\u{009b}31mvim\u{009b}0m", "vim"),
        ] {
            assert_eq!(
                CommandObservation::from_process(99, raw),
                CommandObservation::Running {
                    process_id: 99,
                    executable: expected.to_string(),
                },
                "{raw:?}"
            );
        }
        assert_eq!(
            CommandObservation::from_process(99, &"界".repeat(100)),
            CommandObservation::Running {
                process_id: 99,
                executable: "界".repeat(85),
            }
        );
        for empty in ["", "/", "\u{1b}[31m\u{202e}", "\u{1b}]unterminated"] {
            assert_eq!(
                CommandObservation::from_process(99, empty),
                CommandObservation::Unavailable
            );
        }
    }

    #[test]
    fn command_telemetry_rejects_stale_observations_after_running_last_and_unavailable() {
        let start = Instant::now();
        let newer = start + Duration::from_secs(3);
        let mut state = CommandState::default();
        let running = CommandObservation::from_process(99, "sleep");
        state.observe(running.clone(), start);
        assert!(!state.observe(running, newer));
        for stale in [
            CommandObservation::Shell,
            CommandObservation::Unavailable,
            CommandObservation::from_process(100, "vim"),
        ] {
            assert!(!state.observe(stale, start + Duration::from_secs(2)));
        }
        let snapshot = state.snapshot(start + Duration::from_secs(4));
        assert_eq!(snapshot.state, TerminalCommandStatus::Running);
        assert_eq!(snapshot.executable.as_deref(), Some("sleep"));
        assert_eq!(snapshot.elapsed_ms, 4000);

        state.observe(CommandObservation::Shell, start + Duration::from_secs(5));
        assert!(!state.observe(CommandObservation::from_process(100, "vim"), newer));
        let snapshot = state.snapshot(start + Duration::from_secs(6));
        assert_eq!(snapshot.state, TerminalCommandStatus::Last);
        assert_eq!(snapshot.elapsed_ms, 5000);

        state.observe(
            CommandObservation::Unavailable,
            start + Duration::from_secs(7),
        );
        assert!(!state.observe(
            CommandObservation::from_process(100, "vim"),
            start + Duration::from_secs(6)
        ));
        assert_eq!(
            state.snapshot(start + Duration::from_secs(8)).state,
            TerminalCommandStatus::Unavailable
        );
    }

    #[test]
    fn command_telemetry_recognizes_root_and_nested_shell_names() {
        for shell in [
            "/bin/zsh",
            "-bash",
            "dash",
            "fish",
            "ksh",
            "mksh",
            "csh",
            "tcsh",
            "elvish",
            "xonsh",
            "nu",
            r"C:\Windows\System32\CMD.EXE",
            "PowerShell.exe",
            "pwsh.exe",
        ] {
            for process_id in [42, 99] {
                assert_eq!(
                    CommandObservation::from_process(process_id, shell),
                    CommandObservation::Shell,
                    "{shell}"
                );
            }
        }
    }

    #[test]
    fn command_telemetry_publishes_only_changed_observations() {
        let mut previous = None;
        let running = CommandObservation::from_process(99, "vim");
        assert_eq!(
            changed_observation(&mut previous, running.clone()),
            Some(running.clone())
        );
        assert_eq!(changed_observation(&mut previous, running), None);
        assert_eq!(
            changed_observation(&mut previous, CommandObservation::Unavailable),
            Some(CommandObservation::Unavailable)
        );
        assert_eq!(
            changed_observation(&mut previous, CommandObservation::Unavailable),
            None
        );
        assert_eq!(
            changed_observation(&mut previous, CommandObservation::Shell),
            Some(CommandObservation::Shell)
        );
    }
}
