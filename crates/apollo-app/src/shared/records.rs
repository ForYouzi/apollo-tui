//! What core knows about the terminals: a copy that follows its events.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::agents::Owner;
use crate::detect::{Agent, AgentState};

/// What the log says once when the computer ends all programs.
const COMPUTER: &str = "the computer shuts down and stops the session";

/// The `status_by` of a status that the program printed itself.
pub(crate) const BY_PROGRAM: &str = "terminal";
/// The source of a status that core read off the screen.
pub(crate) const BY_SCREEN: &str = "apollo.core-screen";
/// The same as Apollo until 1.0.2 read it.
pub(crate) const BY_OLD_SCREEN: &str = "apollo.screen";

/// The leader of what is in front in a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Front {
    pub pid: u32,
    pub name: String,
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub state: AgentState,
    /// The program's name for machines, such as `claude`.
    pub app: Option<String>,
    pub message: Option<String>,
    /// It says `error`: a person has to look, but it takes the next message.
    pub failed: bool,
}

/// What core calls a terminal, and its tab and workspace. It can have the title of a session in it,
/// so it never goes into a log.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Names {
    /// The full name.
    pub agent: String,
    /// The same without the workspace.
    pub short: String,
    /// Whether a person gave it.
    pub given: bool,
    /// Only for a terminal in a pane, as the workspace.
    pub tab: Option<String>,
    pub workspace: Option<String>,
    /// The name of the checkout where the program is now, `~` for home.
    pub folder: String,
    pub cwd: String,
}

fn names(value: &Value) -> Option<Names> {
    serde_json::from_value(value.clone()).ok()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Record {
    pub pid: Option<u32>,
    pub front: Option<Front>,
    /// The agent that runs there and its process. The outer `None` is of a core that can't say it.
    pub agent: Option<Option<(Agent, Owner)>>,
    pub status: Option<Status>,
    pub status_by: Option<String>,
    /// When the status last changed.
    pub status_ms: u64,
    /// The program of the status is stopped behind the shell.
    pub suspended: bool,
    /// Goes up when the status leaves `working`.
    pub turn: u64,
    /// The name that whoever started it gave.
    pub name: Option<String>,
    /// `None` with a core that does not tell them.
    pub names: Option<Names>,
    pub title: String,
    pub labels: BTreeMap<String, String>,
    /// The terminal that started it, and whether it ends with that one. One on another machine has
    /// the id of the core there before it.
    pub parent: Option<String>,
    pub ends_with_parent: bool,
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn number(value: &Value) -> Option<u32> {
    value.as_u64()?.try_into().ok()
}

fn front(value: &Value) -> Option<Front> {
    Some(Front {
        pid: number(&value["pid"])?,
        name: value["name"].as_str().unwrap_or_default().to_owned(),
        cwd: value["cwd"].as_str().unwrap_or_default().to_owned(),
    })
}

/// One of a kind that only a newer Apollo knows counts as none.
fn agent(value: &Value) -> Option<(Agent, Owner)> {
    let kind = Agent::from_label(value["kind"].as_str()?)?;
    Some((kind, serde_json::from_value(value.clone()).ok()?))
}

/// The words of a report as the screens know them. After an error, a person has to look.
fn state(word: &str) -> Option<AgentState> {
    match word {
        "working" => Some(AgentState::Working),
        "blocked" | "error" => Some(AgentState::Blocked),
        "idle" | "done" => Some(AgentState::Idle),
        _ => None,
    }
}

impl Record {
    pub(crate) fn read(value: &Value) -> Self {
        let mut record = Self {
            // Core keeps the number of a program that ended.
            pid: number(&value["pid"])
                .filter(|_| value["state"].as_str().is_none_or(|state| state == "live")),
            front: front(&value["foreground"]),
            agent: value.get("agent").map(agent),
            suspended: value["suspended"] == true,
            turn: value["turn"].as_u64().unwrap_or(0),
            name: text(&value["name"]),
            names: names(&value["names"]),
            title: value["title"].as_str().unwrap_or_default().to_owned(),
            labels: serde_json::from_value(value["labels"].clone()).unwrap_or_default(),
            parent: text(&value["parent"]),
            ends_with_parent: value["die_with_parent"] == true,
            ..Self::default()
        };
        record.read_status(value);
        record
    }

    fn read_status(&mut self, value: &Value) {
        let status = &value["status"];
        self.status = status["state"].as_str().and_then(state).map(|state| Status {
            state,
            app: text(&status["app"]),
            message: text(&status["msg"]),
            failed: status["state"] == "error",
        });
        self.status_by = self
            .status
            .is_some()
            .then(|| text(&value["status_by"]).unwrap_or_else(|| BY_PROGRAM.to_owned()));
        self.status_ms = value["status_ms"].as_u64().unwrap_or(0);
    }

    /// Takes over an event about this terminal. False when it says nothing that is kept here.
    fn apply(&mut self, kind: &str, data: &Value) -> bool {
        match kind {
            "status" => self.read_status(data),
            "suspended" => self.suspended = data["suspended"] == true,
            "turn" => self.turn = data["turn"].as_u64().unwrap_or(self.turn),
            "title" => self.title = data["title"].as_str().unwrap_or_default().to_owned(),
            "names" => self.names = names(data),
            "labels" => {
                self.labels = serde_json::from_value(data["labels"].clone()).unwrap_or_default();
            }
            "foreground" => self.front = front(data),
            "agent" => self.agent = Some(agent(data)),
            "keep" => self.ends_with_parent = data["die_with_parent"] == true,
            "lost" | "finished" => {
                if data["reason"] == "host_shutdown" && crate::logging::began(COMPUTER) {
                    crate::logging::rare(format_args!("{COMPUTER}"));
                }
                self.pid = None;
                self.front = None;
                self.agent = self.agent.map(|_| None);
            }
            _ => return false,
        }
        true
    }

    /// Whether the terminal's own program, its shell, is in front.
    pub(crate) fn shell_in_front(&self) -> bool {
        self.front.as_ref().map(|front| front.pid) == self.pid
    }

    pub(crate) fn label(&self, name: &str) -> Option<&str> {
        self.labels
            .get(name)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }
}

/// The terminals of this core, by address. Those of other machines are left out.
#[derive(Debug, Default)]
pub(crate) struct Records(HashMap<String, Record>);

impl Records {
    /// Starts again from a snapshot.
    pub(crate) fn replace(&mut self, terminals: &Value) {
        self.0 = terminals
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| Some((address(&value["address"])?, Record::read(value))))
            .collect();
        for (id, record) in &self.0 {
            crate::logging::name_terminal(id, &record.labels);
        }
    }

    pub(crate) fn get(&self, terminal: &str) -> Option<&Record> {
        self.0.get(terminal)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &Record)> {
        self.0.iter().map(|(terminal, record)| (terminal.as_str(), record))
    }

    /// Takes over the whole record that an answer or an event has.
    pub(crate) fn put(&mut self, value: &Value) {
        if let Some(id) = address(&value["address"]) {
            let record = Record::read(value);
            crate::logging::name_terminal(&id, &record.labels);
            self.0.insert(id, record);
        }
    }

    /// Takes over an event. False when nothing changed.
    pub(crate) fn apply(&mut self, terminal: &str, kind: &str, data: &Value) -> bool {
        match kind {
            "created" | "restarted" => {
                self.put(data);
                true
            }
            "removed" => self.0.remove(terminal).is_some(),
            _ => self
                .0
                .get_mut(terminal)
                .is_some_and(|record| {
                    let before = record.clone();
                    let changed = record.apply(kind, data) && *record != before;
                    if changed && kind == "labels" {
                        crate::logging::name_terminal(terminal, &record.labels);
                    }
                    changed
                }),
        }
    }
}

/// The address of a terminal of this core.
pub(crate) fn address(value: &Value) -> Option<String> {
    text(value).filter(|address| !address.contains('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_starter_on_another_machine_is_known_by_the_core_there() {
        for parent in ["t1", "fc6c89df8ae41e0bab925af581f66e6c/t1"] {
            let record = Record::read(&serde_json::json!({"address": "t3", "parent": parent}));
            assert_eq!(record.parent.as_deref(), Some(parent));
        }
    }

    #[test]
    fn core_says_what_a_terminal_is_called_and_when_that_changes() {
        let told = |agent: &str| {
            serde_json::json!({"agent": agent, "short": "api #2", "given": false, "tab": "api #2",
                "workspace": "Suite", "folder": "api", "cwd": "/work/api", "later": 1})
        };
        let mut records = Records::default();
        records.put(&serde_json::json!({"address": "t1", "names": told("Suite · api #2")}));
        records.put(&serde_json::json!({"address": "t2"}));
        assert_eq!(records.get("t2").unwrap().names, None, "an older core");
        let names = records.get("t1").unwrap().names.clone().unwrap();
        assert_eq!((names.agent.as_str(), names.short.as_str()), ("Suite · api #2", "api #2"));
        assert_eq!(names.workspace.as_deref(), Some("Suite"));
        assert!(!records.apply("t1", "names", &told("Suite · api #2")), "nothing new");
        let free = serde_json::json!({"agent": "Fix it", "short": "Fix it", "given": true,
            "folder": "~", "cwd": "/home/me"});
        assert!(records.apply("t1", "names", &free));
        let names = records.get("t1").unwrap().names.clone().unwrap();
        assert!(names.given && names.tab.is_none() && names.workspace.is_none());
    }

    #[test]
    fn a_core_that_cannot_say_which_agent_runs_is_not_one_without_agents() {
        let mut records = Records::default();
        let agent = |records: &Records| records.get("t1").unwrap().agent;
        let claude = serde_json::json!({"kind": "claude", "pid": 20, "started_ms": 5, "group": 20,
            "conversation": "claude/s1"});
        let owner = Owner { pid: 20, started_ms: 5, group: Some(20) };
        records.put(&serde_json::json!({"address": "t1"}));
        assert_eq!(agent(&records), None);
        records.put(&serde_json::json!({"address": "t1", "agent": null}));
        assert_eq!(agent(&records), Some(None));
        assert!(records.apply("t1", "agent", &claude));
        assert_eq!(agent(&records), Some(Some((Agent::Claude, owner))));
        records.apply("t1", "agent", &serde_json::json!({"kind": "of-tomorrow", "pid": 20}));
        assert_eq!(agent(&records), Some(None));
        records.apply("t1", "agent", &claude);
        records.apply("t1", "lost", &serde_json::json!({}));
        assert_eq!(agent(&records), Some(None), "its program is gone");
    }

    #[test]
    fn a_program_that_ends_with_the_computer_is_said_once_for_all() {
        let terminal = serde_json::json!({"address": "t1"});
        let mut records = Records::default();
        records.put(&terminal);
        records.apply("t1", "lost", &serde_json::json!({"reason": "server_stop"}));
        assert!(!crate::logging::over(COMPUTER));
        records.apply("t1", "lost", &serde_json::json!({"reason": "host_shutdown"}));
        assert!(!crate::logging::began(COMPUTER));
        assert!(crate::logging::over(COMPUTER));
    }
}
