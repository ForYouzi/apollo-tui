//! The conversations of agents, on the labels of their terminals: from their hooks, or from a
//! report to Apollo.

use std::collections::BTreeMap;

use apollo_agents::processes::{Owner, Processes};
use apollo_agents::resume::{
    Conversation, CONVERSATION_LABEL, FOLDER_LABEL, NEW_LABEL, PID_LABEL, RESUME_LABEL,
};
use apollo_agents::Agent;
use serde_json::json;

use super::on_core::OnCore;
use super::way_back::{folder_of, listed, process_of};
use super::App;
use crate::core::Core;
use crate::shared::agents::{self, Session};
use crate::shared::conversation;
use crate::shared::sync::{Clock, SetError, SystemClock};
use crate::terminal::TerminalId;

const TRIES: usize = 8;

impl App {
    pub(super) fn hear_all_conversations(&mut self) {
        let terminals: Vec<TerminalId> = self.state.terminals.keys().cloned().collect();
        for terminal in terminals {
            self.hear_conversation(&terminal);
        }
    }

    /// Notes the conversation on the labels of a terminal, for as long as its agent is there.
    pub(super) fn hear_conversation(&mut self, id: &TerminalId) {
        let Some(on) = &self.on_core else { return };
        let Some(record) = on
            .agents
            .record(id.as_str())
            .filter(|record| record.pid.is_some())
        else {
            return;
        };
        let Some((conversation, pid)) = conversation::told(&record.labels) else {
            return;
        };
        if !self.has_open(id, conversation.agent(), pid) {
            self.find_who_told(id, conversation.agent(), pid);
        }
        self.write_way_back(id);
        for round in 0..TRIES {
            if round > 0 {
                SystemClock.sleep_ms(5 + SystemClock.random() % 40);
                self.read_agent(&agents::document(id.as_str()));
            }
            let Some(on) = &self.on_core else { return };
            let Some((known, version)) = on.agents.documents.get(id.as_str()) else {
                return;
            };
            let (agent, version) = (on.agents.document(id.as_str()), *version);
            if agent.about == known.about {
                break;
            }
            match self.write_agent(id, agent, version) {
                Err(SetError::Conflict) => {}
                _ => break,
            }
        }
        self.follow_agent(id);
    }

    /// Whether this process is known as the agent of the terminal.
    fn has_open(&self, id: &TerminalId, agent: Agent, pid: u32) -> bool {
        let owner = |on: &OnCore| on.agents.owner(id.as_str());
        let known = self.on_core.as_ref().and_then(owner);
        known.is_some_and(|(known, owner)| known == agent && owner.pid == pid)
    }

    /// Looks for the process that told its conversation. An old label says nothing about the agent
    /// that runs now.
    fn find_who_told(&mut self, id: &TerminalId, agent: Agent, pid: u32) {
        let params = json!({"terminal": id.as_str()});
        let answer = self
            .core()
            .map(|core| core.call("terminal.processes", params));
        let Some(Ok(answer)) = answer else { return };
        let processes = Processes::read(&answer);
        if !processes.lives(pid) {
            return;
        }
        self.recognize_agent_in(id, &processes);
        let known = self
            .on_core
            .as_ref()
            .and_then(|on| on.agents.owner(id.as_str()));
        if self.has_open(id, agent, pid) || known.is_none_or(|(known, _)| known != agent) {
            return;
        }
        // The one that was seen started it, such as `npx claude`.
        let itself = listed(&answer)
            .into_iter()
            .find(|(owner, _)| owner.pid == pid);
        if let Some((owner, _)) = itself {
            self.change_seen_agent(id, Some(owner), |terminal, _| terminal.see_agent(agent));
        }
    }

    /// Puts on the labels what a report changed from `before` to `next`. `program` is what the
    /// terminal runs.
    pub(super) fn label_conversation(
        &mut self,
        id: &TerminalId,
        before: &agents::Agent,
        next: &agents::Agent,
        program: Option<u32>,
    ) {
        if before.session == next.session && before.resume == next.resume {
            return;
        }
        let (Some(core), Some(on)) = (self.core(), &self.on_core) else {
            return;
        };
        let record = on.agents.record(id.as_str());
        let labels = record
            .map(|record| record.labels.clone())
            .unwrap_or_default();
        let mut now = next.clone();
        now.hear_labels(&labels, program);
        let mut changed = BTreeMap::new();
        if now.session != next.session {
            match &next.session {
                Some(session) => {
                    let known = (next.owner, program);
                    changed.extend(
                        told_labels(&core, id, session, known, &labels)
                            .into_iter()
                            .flatten(),
                    );
                }
                None => drop(changed.insert(PID_LABEL, String::new())),
            }
        }
        if now.resume != next.resume {
            let owner = next.owner.or(program.map(|pid| Owner {
                pid,
                started_ms: 0,
                group: None,
            }));
            let given = next.resume.as_ref().zip(owner);
            let label = given.map(|(resume, owner)| {
                conversation::given_label(&resume.agent, owner, &resume.argv)
            });
            changed.insert(RESUME_LABEL, label.unwrap_or_default());
        }
        if changed.is_empty() {
            return;
        }
        let params = json!({"terminal": id.as_str(), "labels": changed});
        match core.call("terminal.label", params) {
            Ok(record) => {
                self.take_record(&record);
                self.hear_conversation(id);
            }
            Err(error) => {
                crate::logging::core_failed!(
                    error,
                    "core has no conversation for {}",
                    crate::logging::terminal(id.as_str())
                );
            }
        }
    }
}

/// The labels for a conversation that an agent reported to Apollo and not to core.
fn told_labels(
    core: &Core,
    id: &TerminalId,
    session: &Session,
    (owner, program): (Option<Owner>, Option<u32>),
    labels: &conversation::Labels,
) -> Option<[(&'static str, String); 4]> {
    let agent = Agent::from_label(&session.agent)?;
    let conversation = Conversation::new(agent, &session.value)?;
    let answer = core
        .call("terminal.processes", json!({"terminal": id.as_str()}))
        .unwrap_or_default();
    let itself = owner.and_then(|owner| process_of(&answer, agent, owner));
    let (pid, argv) = match itself {
        Some((owner, argv)) => (owner.pid, argv),
        None => (owner.map(|owner| owner.pid).or(program)?, Vec::new()),
    };
    let folder = folder_of(agent, pid, &argv, labels).unwrap_or_default();
    Some([
        (CONVERSATION_LABEL, conversation.to_string()),
        (PID_LABEL, pid.to_string()),
        (FOLDER_LABEL, folder),
        // Nobody says whether this one has a message.
        (NEW_LABEL, String::new()),
    ])
}
