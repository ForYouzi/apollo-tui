//! What outlives a window about an agent: the document `tui.agent.<terminal>`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::layout::Extra;
use super::names::part;
use super::sync::{Clock, Emit, SetError, Store};
use crate::agent_resume::AgentSessionRefKind;
use crate::terminal::HookMemory;

pub(crate) const PREFIX: &str = "tui.agent.";
const TRIES: usize = 8;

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
    /// It said that it doesn't know. Core has no word for that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unknown: bool,
}

/// The command that opens the conversation again, as the agent reported it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Resume {
    pub source: String,
    pub agent: String,
    pub argv: Vec<String>,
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
    serde_json::from_value(value).unwrap_or_else(|error| {
        tracing::warn!(%error, name, "a document is not readable");
        T::default()
    })
}

/// Changes a document until nobody else wrote in between. `change` says no with an error or, when
/// there is nothing to write, with `Ok(None)`.
pub(crate) fn change<T, R, E: From<String>>(
    store: &dyn Store,
    clock: &dyn Clock,
    name: &str,
    emit: &[Emit],
    mut change: impl FnMut(&mut T) -> Result<Option<R>, E>,
) -> Result<Option<R>, E>
where
    T: DeserializeOwned + Default + Serialize,
{
    for round in 0..TRIES {
        if round > 0 {
            clock.sleep_ms(5 + clock.random() % 40);
        }
        let (value, version) = store.get(name).map_err(E::from)?;
        let mut document: T = read(name, value);
        let Some(result) = change(&mut document)? else {
            return Ok(None);
        };
        let value = serde_json::to_value(&document).map_err(|error| E::from(error.to_string()))?;
        match store.set(name, value, version, emit) {
            Ok(_) => return Ok(Some(result)),
            Err(SetError::Conflict) => {}
            Err(SetError::Failed(why)) => return Err(E::from(why)),
        }
    }
    Err(E::from(format!("{name} is being changed by others; try again")))
}
