//! Notices about what has no place on the screen: agents without a pane, and panes that went at
//! once because their program failed. The window that acts for all tells them.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::state::ToastKind;
use super::{App, AppState};
use crate::detect::{Agent, AgentState};
use crate::terminal::TerminalId;

/// A program that ends with an error this soon after its pane was made failed to start.
const FAILS_WITHIN_MS: u64 = 2_000;
/// So many of its last lines are in the notice.
const LAST_LINES: usize = 3;
const COMMAND_CHARS: usize = 60;

/// What a person has to hear about an agent without a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackgroundNotice {
    pub kind: ToastKind,
    pub label: String,
    pub agent: Option<Agent>,
    /// The workspace that it came from.
    pub context: String,
}

struct Pending {
    notice: BackgroundNotice,
    state: AgentState,
    since: Instant,
    /// This window found it when its core came back.
    found: bool,
}

/// The notices that nobody heard yet.
#[derive(Default)]
pub(super) struct Background {
    agents: HashMap<TerminalId, Pending>,
    failed: Vec<(String, String)>,
}

/// How an agent without a pane is.
pub(super) struct Look {
    state: AgentState,
    label: Option<String>,
    agent: Option<Agent>,
    seen: bool,
}

/// `None` for an agent in a pane.
pub(super) fn look(state: &AppState, id: &TerminalId) -> Option<Look> {
    let detached = state
        .detached_terminals
        .iter()
        .find(|detached| detached.terminal_id == *id)?;
    let terminal = state.terminals.get(id)?;
    Some(Look {
        state: terminal.state,
        label: terminal.effective_agent_label().map(str::to_owned),
        agent: terminal.effective_known_agent(),
        seen: detached.seen,
    })
}

/// The same news as about an agent in a tab that is not in front.
fn news(before: &Look, now: &Look) -> Option<(ToastKind, String, Option<Agent>)> {
    let kind = super::actions::notification_toast_for_state_change(false, before.state, now.state)?;
    if kind == ToastKind::Finished && now.seen {
        return None;
    }
    let label = now.label.clone().or_else(|| before.label.clone())?;
    Some((kind, label, now.agent.or(before.agent)))
}

impl App {
    /// Takes the steps that an agent without a pane went through.
    pub(super) fn note_background_agent(&mut self, id: &TerminalId, steps: &[Option<Look>]) {
        for step in steps.windows(2) {
            let [Some(before), Some(now)] = step else { continue };
            if before.state == now.state {
                continue;
            }
            let notice = news(before, now).map(|(kind, label, agent)| Pending {
                notice: BackgroundNotice {
                    kind,
                    label,
                    agent,
                    context: self.background_context(id),
                },
                state: now.state,
                since: Instant::now(),
                found: false,
            });
            let Some(on) = &mut self.on_core else { return };
            // What it did last counts.
            match notice {
                Some(notice) => drop(on.background.agents.insert(id.clone(), notice)),
                None if now.label.is_some() => drop(on.background.agents.remove(id)),
                None => {}
            }
        }
    }

    fn background_context(&self, id: &TerminalId) -> String {
        let origin = self
            .state
            .detached_terminals
            .iter()
            .find(|detached| detached.terminal_id == *id)
            .and_then(|detached| detached.origin_workspace_id.as_ref());
        let workspace = origin.and_then(|origin| {
            let mut workspaces = self.state.workspaces.iter();
            workspaces.find(|workspace| workspace.id == *origin)
        });
        match workspace {
            Some(workspace) => {
                let name = workspace.display_name_from_terminals(&self.state.terminals);
                format!("{name} · background")
            }
            None => "background".into(),
        }
    }

    /// The notices whose time has come, `delay` after their news.
    pub(crate) fn take_background_notices(&mut self, delay: Duration) -> Vec<BackgroundNotice> {
        let waits = self.is_coming_back();
        let Some(on) = &mut self.on_core else {
            return Vec::new();
        };
        if on.background.agents.is_empty() {
            return Vec::new();
        }
        if waits {
            let found = on.background.agents.values_mut();
            found.for_each(|pending| pending.found = true);
            return Vec::new();
        }
        let (due, later) = std::mem::take(&mut on.background.agents)
            .into_iter()
            .partition::<HashMap<_, _>, _>(|(_, pending)| pending.since.elapsed() >= delay);
        on.background.agents = later;
        due.into_iter()
            // Meanwhile it may do something else, or be in a pane again.
            .filter(|(id, pending)| {
                (delay.is_zero() && !pending.found)
                    || look(&self.state, id).is_some_and(|now| now.state == pending.state)
            })
            .map(|(_, pending)| pending.notice)
            .collect()
    }

    /// The program of a terminal ended. Says why, when it failed right after its pane was made.
    pub(super) fn note_failed_start(&mut self, terminal: &str, end: &Value) {
        if !has_failed_to_start(end) || !crate::engine::has_window() {
            return;
        }
        let Some(core) = self.core() else { return };
        let Ok(record) = core.call("terminal.get", json!({"terminal": terminal})) else {
            return;
        };
        // One that core brought back is as old as its pane.
        if record["labels"][crate::shared::repair::PANE_LABEL].is_null() || !ended_at_once(&record) {
            return;
        }
        let text = core
            .call("terminal.read", json!({"terminal": terminal}))
            .map(|answer| answer["text"].as_str().unwrap_or_default().to_owned())
            .unwrap_or_default();
        let title = format!("{} failed: exit code {}", command(&record), end["exit_code"]);
        if let Some(on) = &mut self.on_core {
            on.background.failed.push((title, last_lines(&text)));
        }
    }

    /// The programs that failed since the last call: what each was, and its last lines.
    pub(crate) fn take_failed_starts(&mut self) -> Vec<(String, String)> {
        self.on_core
            .as_mut()
            .map(|on| std::mem::take(&mut on.background.failed))
            .unwrap_or_default()
    }
}

/// Whether the end of a program may be such a failure.
pub(super) fn has_failed_to_start(end: &Value) -> bool {
    end["reason"] == "exited" && end["exit_code"].as_i64().is_some_and(|code| code != 0)
}

fn ended_at_once(record: &Value) -> bool {
    let time = |name: &str| record[name].as_u64();
    let (Some(created), Some(finished)) = (time("created_ms"), time("finished_ms")) else {
        return false;
    };
    finished.saturating_sub(created) < FAILS_WITHIN_MS
}

/// What a person typed or chose, as far as the record says it.
fn command(record: &Value) -> String {
    let argv: Vec<&str> = record["argv"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    // `sh -c "npm run dev"` runs the last part.
    let in_shell = argv.get(1).is_some_and(|flag| flag.starts_with('-') && flag.ends_with('c'));
    let line = match (in_shell, argv.as_slice()) {
        (true, [_, _, line, ..]) => (*line).to_owned(),
        (_, [program, rest @ ..]) => {
            let program = program.rsplit(['/', '\\']).next().unwrap_or(program);
            [&[program], rest].concat().join(" ")
        }
        _ => "The program".to_owned(),
    };
    let line = line.lines().next().unwrap_or_default();
    match line.char_indices().nth(COMMAND_CHARS) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines[lines.len().saturating_sub(LAST_LINES)..].join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_without_a_pane_is_news_as_one_in_a_tab_behind() {
        let look = |state, seen| Look {
            state,
            label: Some("pi".into()),
            agent: Some(Agent::Pi),
            seen,
        };
        let kind = |before, now, seen| news(&look(before, true), &look(now, seen)).map(|news| news.0);
        use AgentState::{Blocked, Idle, Unknown, Working};
        assert_eq!(kind(Working, Idle, false), Some(ToastKind::Finished));
        assert_eq!(kind(Working, Blocked, true), Some(ToastKind::NeedsAttention));
        // A window that shows it alone has seen it, and a start is no work.
        assert_eq!(kind(Working, Idle, true), None);
        assert_eq!(kind(Unknown, Idle, true), None);
        assert_eq!(kind(Idle, Working, true), None);
    }

    #[test]
    fn a_program_that_failed_at_once_is_named_with_its_last_lines() {
        let record = |argv: Value| json!({"argv": argv, "created_ms": 1_000, "finished_ms": 2_999});
        assert!(ended_at_once(&record(json!([]))));
        let mut late = record(json!([]));
        late["finished_ms"] = json!(3_000);
        assert!(!ended_at_once(&late));
        assert_eq!(command(&record(json!(["/bin/sh", "-lc", "npm run dev\n"]))), "npm run dev");
        assert_eq!(command(&record(json!(["/usr/bin/vim", "a b"]))), "vim a b");
        assert_eq!(command(&record(json!(["x".repeat(70)]))), format!("{}…", "x".repeat(60)));
        assert_eq!(last_lines("one\n\ntwo  \nthree\nfour\n\n"), "two · three · four");
        assert_eq!(last_lines(""), "");
    }
}
