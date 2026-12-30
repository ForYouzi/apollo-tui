//! Who runs in a terminal now, from core, the document about the agent there, and the names.

use serde_json::json;

use super::{CurrentIdentity, Lookup};
use crate::api::schema::AgentIdentity;
use crate::core::Core;
use crate::detect::parse_agent_label;
use crate::detect::processes::{Processes, Sight};
use crate::shared::agents::{self, Agent};
use crate::shared::given_names::{self, Names};
use crate::shared::records::Record;
use crate::shared::sync::{Clock, Store, SystemClock};

/// Looks for agents on core.
pub(crate) struct Agents<'a> {
    pub(crate) core: &'a Core,
    pub(crate) store: &'a dyn Store,
}

impl Lookup for Agents<'_> {
    fn documents(&self, prefix: &str) -> Result<Vec<String>, String> {
        let answer = self
            .core
            .call("doc.list", json!({"prefix": prefix}))
            .map_err(|error| error.to_string())?;
        Ok(answer["docs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|document| document["name"].as_str().map(str::to_owned))
            .collect())
    }

    fn agent(&self, terminal: &str) -> Result<Option<CurrentIdentity>, String> {
        let document = agents::document(terminal);
        let mut agent: Agent = agents::read(&document, self.store.get(&document)?.0);
        let ask = |method| self.core.call(method, json!({"terminal": terminal}));
        let is_gone = |kind: &str| matches!(kind, "finished" | "not_found");
        let answer = match ask("terminal.get") {
            Ok(answer) => answer,
            Err(error) if is_gone(&error.kind) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let record = Record::read(&answer);
        agent.hear_labels(&record.labels, record.pid);
        if agent.session.is_none() {
            return Ok(None);
        }
        let names: Names = agents::read(
            given_names::DOCUMENT,
            self.store.get(given_names::DOCUMENT)?.0,
        );
        let runs = if agent.owner.is_some() {
            ask("terminal.processes").map(|answer| lives(&agent, &Processes::read(&answer)))
        } else {
            // Nobody knows its process, as with a hook of one's own.
            let over = record.status.is_none() && !record.suspended && record.shell_in_front();
            Ok(answer["state"] == "live" && !over)
        };
        match runs {
            Ok(true) => {}
            Ok(false) => return Ok(None),
            Err(error) if is_gone(&error.kind) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        }
        let status = self
            .core
            .call("server.status", json!({}))
            .map_err(|error| error.to_string())?;
        let core = status["core"]["id"].as_str().ok_or("core has no id")?;
        Ok(current(terminal, core, &agent, &names))
    }
}

/// Whether the process of an agent is still there, in front or behind another one.
fn lives(agent: &Agent, processes: &Processes) -> bool {
    let kind = agent.kind.as_deref().and_then(parse_agent_label);
    let (Some(kind), Some(owner)) = (kind, agent.owner) else {
        return false;
    };
    match processes.look_for(Some((kind, owner)), &crate::detect::Here) {
        // The group stays when the first process of an agent hands over to the next.
        Sight::InFront(seen, by) => {
            seen == kind && (by == owner || by.group.is_some() && by.group == owner.group)
        }
        Sight::Behind | Sight::Unclear => true,
        Sight::Gone => false,
    }
}

fn current(terminal: &str, core: &str, agent: &Agent, names: &Names) -> Option<CurrentIdentity> {
    let session = agent.session.as_ref()?;
    let alias = names.shown(
        terminal,
        Some(&session.agent),
        Some(&session.value),
        SystemClock.now_ms(),
    );
    Some(CurrentIdentity {
        identity: AgentIdentity {
            server_id: core.to_owned(),
            terminal_id: terminal.to_owned(),
            incarnation: agent.incarnation,
            agent: session.agent.clone(),
            session_kind: session.kind,
            session_value: session.value.clone(),
        },
        alias: alias.map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn claude() -> Value {
        json!({
            "terminal": "t7", "kind": "claude", "incarnation": 3, "about": "claude/s1",
            "name": "its own title", "name_seq": 4,
            "owner": {"pid": 20, "started_ms": 5, "group": 20},
        })
    }

    #[test]
    fn the_documents_give_an_identity_and_a_name() {
        let names: Names = serde_json::from_value(json!({"live": {
            "Author": {"terminal": "t7", "kind": "claude", "session": "s1"},
            "Other": {"terminal": "t8", "kind": "claude"},
        }}))
        .unwrap();
        let now = |document: Value, conversation: &str| {
            let mut agent: Agent = serde_json::from_value(document).unwrap();
            let record = json!({"pid": 10, "labels": {
                "apollo.conversation": conversation, "apollo.conversation-pid": "20"}});
            agent.hear_labels(&Record::read(&record).labels, Some(10));
            current("t7", "core", &agent, &names)
        };
        let found = now(claude(), "claude/s1").unwrap();
        assert_eq!(found.alias.as_deref(), Some("Author"));
        assert_eq!(
            serde_json::to_value(&found.identity).unwrap(),
            json!({"server_id": "core", "terminal_id": "t7", "incarnation": 3, "agent": "claude",
                   "session_kind": "id", "session_value": "s1"})
        );
        // The name of another kind of agent doesn't count, and nobody has to have one.
        let mut other = claude();
        other["kind"] = json!("codex");
        assert_eq!(
            now(other.clone(), "claude/s1"),
            None,
            "a session of the agent before"
        );
        let found = now(other, "codex/s1").unwrap();
        assert_eq!(
            (found.identity.agent.as_str(), found.alias),
            ("codex", None)
        );
    }

    #[test]
    fn only_the_same_process_or_the_next_of_its_group_is_the_agent() {
        let agent: Agent = serde_json::from_value(claude()).unwrap();
        let lives = |pid: u32, started_ms: u64, group: u32, name: &str, complete: bool| {
            let process = json!({"pid": pid, "started_ms": started_ms, "group": group,
                                 "foreground": true, "name": name, "argv": [name]});
            let answer = json!({"processes": [process], "complete": complete});
            super::lives(&agent, &Processes::read(&answer))
        };
        assert!(lives(20, 5, 20, "claude", true));
        assert!(lives(21, 9, 20, "claude", true));
        assert!(
            !lives(20, 9, 30, "claude", true),
            "a later one with its number"
        );
        assert!(!lives(30, 9, 30, "claude", true));
        assert!(!lives(20, 9, 20, "codex", true));
        assert!(!lives(10, 1, 10, "zsh", true));
        assert!(
            lives(10, 1, 10, "zsh", false),
            "core couldn't read them all"
        );
    }
}
