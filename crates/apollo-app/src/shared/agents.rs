//! What outlives a window about an agent and only Apollo TUI needs: the document
//! `tui.agent.<terminal>`. Its conversation and how it starts again are on the labels of the
//! terminal, see [`super::conversation`].

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::conversation::{self, Labels};
use super::layout::Extra;
use super::names::part;
use crate::agent_resume::AgentSessionRefKind;
use crate::detect::AgentState;
use crate::terminal::{HookMemory, Launch};

pub(crate) const PREFIX: &str = "tui.agent.";

pub(crate) fn document(terminal: &str) -> String {
    format!("{PREFIX}{}", part(terminal))
}

pub(crate) use apollo_agents::processes::Owner;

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resume {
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
    /// The conversation that `incarnation` and `name` belong to, as its label has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// From the labels.
    #[serde(skip)]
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
    /// From the labels.
    #[serde(skip)]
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
    /// Takes over what the labels of its terminal say. `program` is what the terminal runs: the
    /// agent itself, or what it was told about when nobody knows its process.
    pub(crate) fn hear_labels(&mut self, labels: &Labels, program: Option<u32>) {
        let pid = self.owner.map(|owner| owner.pid).or(program);
        self.session = pid
            .and_then(|pid| conversation::session(labels, pid))
            .filter(|session| self.kind.as_ref().is_none_or(|kind| *kind == session.agent));
        self.resume = pid
            .and_then(|pid| conversation::given(labels, pid))
            .map(|(agent, argv)| Resume { agent, argv });
        let about = self.open();
        if about.is_some() && about != self.about {
            self.incarnation += 1;
            (self.name, self.name_seq, self.about) = (None, None, about);
        }
    }

    /// The conversation that it has open, as the label says it.
    pub(crate) fn open(&self) -> Option<String> {
        let session = self.session.as_ref()?;
        Some(format!("{}/{}", session.agent, session.value))
    }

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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_labels_say_which_conversation_an_agent_has() {
        let mut agent: Agent = serde_json::from_value(json!({
            "kind": "claude", "owner": {"pid": 20}, "incarnation": 3, "about": "claude/s1",
            "name": "its title",
        }))
        .unwrap();
        let labels = |id: &str, pid: &str| {
            Labels::from([
                ("apollo.conversation".to_owned(), id.to_owned()),
                ("apollo.conversation-pid".to_owned(), pid.to_owned()),
            ])
        };
        let known = |agent: &Agent| (agent.open(), agent.incarnation, agent.name.clone());
        agent.hear_labels(&labels("claude/s1", "20"), Some(10));
        let title = Some("its title".to_owned());
        assert_eq!(known(&agent), (Some("claude/s1".into()), 3, title.clone()));
        // Of another process, or another agent.
        for other in [labels("claude/s2", "10"), labels("codex/s2", "20")] {
            agent.hear_labels(&other, Some(10));
            assert_eq!(known(&agent), (None, 3, title.clone()));
        }
        agent.hear_labels(&labels("claude/s2", "20"), Some(10));
        assert_eq!(known(&agent), (Some("claude/s2".into()), 4, None));
        let written = serde_json::to_value(&agent).unwrap();
        assert_eq!(written["about"], "claude/s2");
        assert!(written.get("session").is_none() && written.get("resume").is_none());

        // Nobody knows its process: then the program of the terminal stands for it.
        let mut agent = Agent::default();
        agent.hear_labels(&labels("claude/s1", "10"), Some(10));
        assert_eq!(known(&agent), (Some("claude/s1".into()), 1, None));
    }
}
