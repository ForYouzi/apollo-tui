//! What outlives a window about an agent: the document `tui.agent.<terminal>`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::layout::Extra;
use super::names::part;
use crate::agent_resume::AgentSessionRefKind;
use crate::detect::AgentState;
use crate::terminal::{HookMemory, Launch};

pub(crate) const PREFIX: &str = "tui.agent.";

pub(crate) fn document(terminal: &str) -> String {
    format!("{PREFIX}{}", part(terminal))
}

/// The process that is the agent. A later one can get the same number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Owner {
    pub pid: u32,
    #[serde(default)]
    pub started_ms: u64,
    /// Its process group. Windows has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
}

/// The conversation that the agent has open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Session {
    pub kind: AgentSessionRefKind,
    pub value: String,
    pub source: String,
    pub agent: String,
}

/// The hook that says how the agent is. The state itself is core's status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Hook {
    pub source: String,
    pub agent: String,
    /// What it said, when core can't keep it: that it doesn't know, or anything about a terminal
    /// whose shell is in front, where core forgets it soon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<AgentState>,
    /// The program of the terminal then. With another one, `state` says nothing any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<u32>,
}

/// The command that opens the conversation again, as the agent reported it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Resume {
    pub source: String,
    pub agent: String,
    pub argv: Vec<String>,
}

/// The last agent, which ended. What it still says doesn't count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ended {
    pub kind: String,
    pub at_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Agent {
    /// The real id: the document's name can't have every character.
    #[serde(default)]
    pub terminal: String,
    /// The agent that runs, such as `claude`. Absent when none does.
    #[serde(default)]
    pub kind: Option<String>,
    /// Goes up with every other conversation.
    #[serde(default)]
    pub incarnation: u64,
    #[serde(default)]
    pub session: Option<Session>,
    /// What the agent calls its conversation, and the order of these reports.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub name_seq: Option<u64>,
    #[serde(default)]
    pub owner: Option<Owner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<Hook>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ended>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<Launch>,
    /// The agent that a hook told about and then took back, though nothing says that it ended:
    /// it keeps its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unclear: Option<String>,
    /// Its first prompt is on the screen, though its state is not clear yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ready: bool,
    /// What decides whether a report of a hook counts.
    #[serde(default)]
    pub reports: HookMemory,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Agent {
    /// Whether `next` says something else than the order of the last reports. Core keeps that
    /// order for states, so a state alone needs no write.
    pub(crate) fn differs(&self, next: &Self) -> bool {
        let mut same = next.clone();
        same.reports.take_order(&self.reports);
        same != *self
    }
}

/// A document that can't be read counts as one that was never written.
pub(crate) fn read<T: DeserializeOwned + Default>(name: &str, value: Value) -> T {
    if value.is_null() {
        return T::default();
    }
    let what = format!("document {name}");
    match serde_json::from_value(value) {
        Ok(read) => {
            crate::logging::works(&what);
            read
        }
        Err(error) => {
            let error = crate::logging::known(&error);
            crate::logging::failing!(&what, "{what} counts as empty: {error}");
            T::default()
        }
    }
}
