//! A program that fails as soon as it is started takes its pane along: a notice says why.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::App;
use crate::engine::Role;
use crate::shared::repair::PANE_LABEL;

/// A program that lived longer did not fail to start.
const SOON_MS: u64 = 2_000;
const LINES: usize = 5;
const SHOWN: Duration = Duration::from_secs(10);

/// The code of a program that failed soon after its start. `end` is what core says about it.
fn failed(created_ms: u64, end: &Value) -> Option<i64> {
    let code = end["exit_code"].as_i64().filter(|code| *code != 0)?;
    let lived = end["finished_ms"].as_u64()?.checked_sub(created_ms)?;
    (end["reason"] == "exited" && lived <= SOON_MS).then_some(code)
}

/// One line: the code, and the last lines of the screen.
fn text(code: i64, screen: &str) -> String {
    let lines: Vec<&str> = screen
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let last = lines[lines.len().saturating_sub(LINES)..].join(" · ");
    if last.is_empty() {
        format!("exit code {code}")
    } else {
        format!("exit code {code}: {last}")
    }
}

impl App {
    /// Shows a notice about the end of a program in a pane, if it failed to start.
    pub(crate) fn tell_failed_start(&mut self, terminal: &str, end: &Value) -> bool {
        let Some(why) = self.failed_start(terminal, end) else {
            return false;
        };
        self.state.config_diagnostic = Some(format!("Terminal failed to start: {why}"));
        self.config_diagnostic_deadline = Some(Instant::now() + SHOWN);
        true
    }

    fn failed_start(&self, terminal: &str, end: &Value) -> Option<String> {
        // The person looks at a window.
        if crate::engine::role() != Some(Role::Window) {
            return None;
        }
        let record = self.on_core.as_ref()?.agents.record(terminal)?;
        let code = failed(record.created_ms, end)?;
        record.labels.get(PANE_LABEL)?;
        // Whoever closes the pane may have removed the terminal already.
        let screen = self
            .core()?
            .call("terminal.read", json!({"terminal": terminal}))
            .unwrap_or_default();
        Some(text(code, screen["text"].as_str().unwrap_or_default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_program_that_failed_at_once_is_told() {
        let end = |code: Value, lived: u64, reason: &str| json!({"exit_code": code, "finished_ms": 1_000 + lived, "reason": reason});
        assert_eq!(failed(1_000, &end(json!(127), 2_000, "exited")), Some(127));
        for other in [
            end(json!(0), 10, "exited"),
            end(json!(1), 2_001, "exited"),
            end(json!(1), 10, "killed"),
            end(Value::Null, 10, "exited"),
        ] {
            assert_eq!(failed(1_000, &other), None, "{other}");
        }
    }

    #[test]
    fn the_notice_is_one_line_with_the_end_of_the_screen() {
        assert_eq!(text(1, " \n"), "exit code 1");
        assert_eq!(
            text(127, "1\n2\n\n3 \n4\n5\n6\n"),
            "exit code 127: 2 · 3 · 4 · 5 · 6"
        );
    }
}
