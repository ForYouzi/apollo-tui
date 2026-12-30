//! The conversations that the hooks of agents write on their terminals.

use apollo_agents::resume::{Conversation, CONVERSATION_LABEL};

use super::App;
use crate::agent_resume::AgentSessionRefKind;
use crate::shared::agents::{self, Session};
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
        let labels = record.labels.clone();
        let told = labels.get(CONVERSATION_LABEL);
        let known = on.agents.conversation(id.as_str());
        if told.is_none() || known.as_deref() == told.map(String::as_str) {
            return;
        }
        // An old label says nothing about the agent that runs now.
        let processes = self
            .core()
            .and_then(|core| super::agent_watch::processes(&core, id.as_str()));
        let Some(processes) = processes else { return };
        let Some(conversation) = Conversation::of_terminal(&labels, &processes) else {
            return;
        };
        self.recognize_agent_in(id, &processes);
        let label = conversation.agent().label();
        let is_path = conversation.id().contains(['/', '\\']);
        let session = Session {
            kind: if is_path {
                AgentSessionRefKind::Path
            } else {
                AgentSessionRefKind::Id
            },
            value: conversation.id().to_owned(),
            source: crate::agent_resume::source_of(conversation.agent()),
            agent: label.to_owned(),
        };
        for round in 0..TRIES {
            if round > 0 {
                SystemClock.sleep_ms(5 + SystemClock.random() % 40);
                self.read_agent(&agents::document(id.as_str()));
            }
            let Some((mut agent, version)) = self
                .on_core
                .as_ref()
                .and_then(|on| on.agents.documents.get(id.as_str()).cloned())
            else {
                return;
            };
            if agent.kind.as_deref() != Some(label) || agent.session.as_ref() == Some(&session) {
                return;
            }
            agent.incarnation += 1;
            agent.session = Some(session.clone());
            (agent.name, agent.name_seq, agent.resume) = (None, None, None);
            match self.write_agent(id, agent, version) {
                Err(SetError::Conflict) => {}
                _ => break,
            }
        }
        self.follow_agent(id);
    }
}
