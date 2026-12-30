//! Who runs in a terminal now, from core and the documents `tui.agent.<terminal>` and `tui.names`.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{json, Value};

use super::{CurrentIdentity, Lookup};
use crate::agent_resume::AgentSessionRefKind;
use crate::api::schema::AgentIdentity;
use crate::core::Core;
use crate::shared::names::part;
use crate::shared::sync::Store;

#[derive(Deserialize)]
struct Agent {
    kind: Option<String>,
    incarnation: u64,
    session: Session,
    owner: Option<Owner>,
}

#[derive(Deserialize)]
struct Session {
    kind: AgentSessionRefKind,
    value: String,
    /// The agent whose hook told it.
    agent: Option<String>,
}

/// The process that is the agent. A later one can get the same number.
#[derive(Deserialize)]
struct Owner {
    pid: u64,
    #[serde(default)]
    started_ms: u64,
}

#[derive(Default, Deserialize)]
struct Names {
    #[serde(default)]
    live: BTreeMap<String, Named>,
}

#[derive(Deserialize)]
struct Named {
    terminal: String,
    kind: String,
}

impl Owner {
    fn lives(&self, processes: &Value) -> bool {
        // Core says when it couldn't read all of them.
        processes["complete"] != true
            || processes["processes"].as_array().is_some_and(|list| {
                list.iter().any(|process| {
                    process["pid"] == self.pid && process["started_ms"] == self.started_ms
                })
            })
    }
}

/// Whether nothing runs any more but the terminal's own program.
fn shell_is_back(terminal: &Value) -> bool {
    terminal["status"].is_null()
        && terminal["suspended"] != true
        && terminal["foreground"]["pid"] == terminal["pid"]
}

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
        let (agent, _) = self.store.get(&format!("tui.agent.{}", part(terminal)))?;
        // Without a session there is nothing that tells one agent from the next.
        let Ok(agent) = serde_json::from_value::<Agent>(agent) else {
            return Ok(None);
        };
        let ask = |method| self.core.call(method, json!({"terminal": terminal}));
        let runs = match &agent.owner {
            Some(owner) => ask("terminal.processes").map(|answer| owner.lives(&answer)),
            None => ask("terminal.get")
                .map(|answer| answer["state"] == "live" && !shell_is_back(&answer)),
        };
        match runs {
            Ok(true) => {}
            Ok(false) => return Ok(None),
            Err(error) if matches!(error.kind.as_str(), "finished" | "not_found") => {
                return Ok(None)
            }
            Err(error) => return Err(error.to_string()),
        }
        let status = self
            .core
            .call("server.status", json!({}))
            .map_err(|error| error.to_string())?;
        let (names, _) = self.store.get("tui.names")?;
        Ok(current(terminal, &status["core"]["id"], agent, names))
    }
}

fn current(terminal: &str, core: &Value, agent: Agent, names: Value) -> Option<CurrentIdentity> {
    let name = agent.session.agent.or_else(|| agent.kind.clone())?;
    if agent.kind.is_some_and(|kind| kind != name) {
        // The session belongs to the agent that ran here before.
        return None;
    }
    let names: Names = serde_json::from_value(names).unwrap_or_default();
    let alias = names
        .live
        .into_iter()
        .find(|(_, named)| named.terminal == terminal && named.kind == name)
        .map(|(alias, _)| alias);
    Some(CurrentIdentity {
        identity: AgentIdentity {
            server_id: core.as_str()?.to_owned(),
            terminal_id: terminal.to_owned(),
            incarnation: agent.incarnation,
            agent: name,
            session_kind: agent.session.kind,
            session_value: agent.session.value,
        },
        alias,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(value: Value) -> Agent {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn the_documents_of_the_specification_give_an_identity_and_a_name() {
        let document = json!({
            "kind": "claude", "incarnation": 3,
            "session": {"kind": "id", "value": "s1", "source": "apollo:claude"},
            "name": "its own title", "name_seq": 4, "owner": {"pid": 20, "started_ms": 5},
        });
        let names = json!({"live": {
            "Author": {"terminal": "t7", "kind": "claude", "session": "s1"},
            "Other": {"terminal": "t8", "kind": "claude"},
        }, "dormant": {}});
        let found = current("t7", &json!("core"), agent(document.clone()), names.clone()).unwrap();
        assert_eq!(found.alias.as_deref(), Some("Author"));
        assert_eq!(
            serde_json::to_value(&found.identity).unwrap(),
            json!({"server_id": "core", "terminal_id": "t7", "incarnation": 3, "agent": "claude",
                   "session_kind": "id", "session_value": "s1"})
        );
        // The name of another kind of agent doesn't count, and nobody has to have one.
        let mut other = document.clone();
        other["kind"] = json!("codex");
        let found = current("t7", &json!("core"), agent(other), names).unwrap();
        assert_eq!(
            (found.identity.agent.as_str(), found.alias),
            ("codex", None)
        );
        // A session that another agent left here is not this agent's.
        let mut stale = document;
        stale["session"]["agent"] = json!("codex");
        assert!(current("t7", &json!("core"), agent(stale), Value::Null).is_none());
    }

    #[test]
    fn a_later_process_with_the_same_number_is_not_the_agent() {
        let owner = Owner {
            pid: 20,
            started_ms: 5,
        };
        let list = |started_ms: u64, complete: bool| json!({"processes": [{"pid": 20, "started_ms": started_ms}], "complete": complete});
        assert!(owner.lives(&list(5, true)));
        assert!(!owner.lives(&list(6, true)));
        assert!(owner.lives(&list(6, false)));
        assert!(!owner.lives(&json!({"processes": [], "complete": true})));
    }

    #[test]
    fn an_agent_without_a_known_process_is_over_when_the_shell_is_back() {
        let shell = json!({"pid": 10, "foreground": {"pid": 10}, "status": null});
        assert!(shell_is_back(&shell));
        let mut suspended = shell.clone();
        suspended["suspended"] = json!(true);
        assert!(!shell_is_back(&suspended));
        let mut other = shell;
        other["foreground"]["pid"] = json!(20);
        assert!(!shell_is_back(&other));
    }
}
