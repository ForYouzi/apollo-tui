//! What a window asks core to do with an agent: a text for it, its stop key, or its start. The
//! window goes on meanwhile, and hears later when it did not work.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::api::responses::{encode_error, encode_error_body, encode_success};
use super::App;
use crate::api::schema::{AgentMessageParams, ErrorBody, ResponseResult};
use crate::core::{Core, CoreError};
use crate::engine::Role;
use crate::events::AppEvent;
use crate::protocol::endpoint::OwnNotice;
use crate::protocol::PeekMessage;
use crate::terminal::{TerminalId, TerminalState};

/// Core waits at most a minute for a person who types in the same terminal.
const ANSWERS: Duration = Duration::from_secs(90);

/// How an agent got a text, or why it did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageAnswer {
    pub(super) terminal: TerminalId,
    pub(super) number: u64,
    /// Why, and whether it is only that the agent asks something.
    pub(super) failed: Option<(String, bool)>,
}

/// The texts on their way, and the last that failed for each agent.
#[derive(Debug, Default)]
pub(super) struct Messages {
    list: HashMap<TerminalId, PeekMessage>,
    last: u64,
}

impl Messages {
    pub(super) fn of(&self, id: &TerminalId) -> Option<&PeekMessage> {
        self.list.get(id)
    }

    fn is_on_its_way(&self, id: &TerminalId) -> bool {
        self.of(id).is_some_and(|message| !message.failed)
    }

    fn put(&mut self, id: TerminalId, text: String) -> u64 {
        self.last += 1;
        let message = PeekMessage {
            number: self.last,
            text,
            failed: false,
        };
        self.list.insert(id, message);
        self.last
    }
}

/// A command ends with its answer, so it waits for core. A window has other things to do.
pub(super) fn goes_on() -> bool {
    crate::engine::role() == Some(Role::Window)
}

fn answer(id: String, done: Result<Value, CoreError>) -> String {
    match done {
        Ok(_) => encode_success(id, ResponseResult::Ok {}),
        Err(error) if error.kind == "blocked" => {
            encode_error(id, "agent_blocked", error.to_string())
        }
        Err(error) => encode_error(id, "agent_not_reached", error.to_string()),
    }
}

impl App {
    /// The terminal of an agent, with or without a pane.
    fn terminal_of_agent(&self, target: &str) -> Result<TerminalId, ErrorBody> {
        if let Some(child) = self.child_target(target) {
            return Ok(child);
        }
        if let Ok(at) = self.resolve_detached_agent_index(target) {
            return Ok(self.state.detached_terminals[at].terminal_id.clone());
        }
        self.resolve_agent_target(target)
            .map(|resolved| TerminalId::of_core(&resolved.terminal_id))
            .map_err(|error| self.agent_target_error_body(error))
    }

    fn asked_agent(&self, target: &str) -> Result<(Arc<Core>, TerminalId), ErrorBody> {
        let id = self.terminal_of_agent(target)?;
        let terminal = self.state.terminals.get(&id);
        let is_agent = terminal.is_some_and(TerminalState::is_agent_terminal);
        // What is no agent would take the text as a command.
        let core = self.core().filter(|_| is_agent);
        core.map(|core| (core, id)).ok_or_else(|| ErrorBody {
            code: "agent_not_found".into(),
            message: format!("no agent runs in {target} now"),
        })
    }

    pub(super) fn send_message(
        &mut self,
        request: String,
        params: AgentMessageParams,
        respond_to: Sender<String>,
    ) {
        let (core, id) = match self.asked_agent(&params.target) {
            Ok(found) => found,
            Err(error) => return drop(respond_to.send(encode_error_body(request, error))),
        };
        if self.messages.is_on_its_way(&id) {
            let error = encode_error(request, "agent_busy", "another text is on its way");
            return drop(respond_to.send(error));
        }
        // Whatever comes in front until core types it is not whom the text is for.
        let front = self.core_and_front(&id).and_then(|(_, front)| front);
        let about = json!({"terminal": id.as_str(), "text": params.text, "if_front": front});
        let events = self.event_tx.clone();
        let window = goes_on().then(|| self.messages.put(id.clone(), params.text));
        let failed = respond_to.clone();
        let failed_request = request.clone();
        let asked_terminal = id.clone();
        let waiting = respond_to.clone();
        let asked = request.clone();
        let started = crate::thread_spawn::spawn_named("apollo-core-ask", move || {
            let done = core.call_for("terminal.send", about, ANSWERS);
            let Some(number) = window else {
                return drop(waiting.send(answer(asked, done)));
            };
            let failed = done
                .err()
                .map(|error| (error.to_string(), error.kind == "blocked"));
            let answer = MessageAnswer {
                terminal: id,
                number,
                failed,
            };
            let _ = events.blocking_send(AppEvent::MessageAnswered(answer));
        });
        match started {
            Ok(_) if window.is_some() => {
                let _ = respond_to.send(encode_success(request, ResponseResult::Ok {}));
            }
            Ok(_) => {}
            Err(error) => {
                self.messages.list.remove(&asked_terminal);
                let error = encode_error(failed_request, "agent_not_reached", error.to_string());
                let _ = failed.send(error);
            }
        }
    }

    pub(super) fn message_answered(&mut self, answer: MessageAnswer) {
        let Some(message) = self.messages.list.get_mut(&answer.terminal) else {
            return;
        };
        if message.number != answer.number {
            return;
        }
        let Some((why, asks)) = answer.failed else {
            self.messages.list.remove(&answer.terminal);
            return;
        };
        message.failed = true;
        // The box says itself that a question comes first.
        if !asks || self.peeked() != Some(&answer.terminal) {
            let name = self.name_of(&answer.terminal);
            let name = name.unwrap_or_else(|| "the agent".to_owned());
            self.tell_own_person(format!("Message to {name} not sent"), why);
        }
    }

    pub(super) fn interrupt_agent(
        &mut self,
        request: String,
        target: &str,
        respond_to: Sender<String>,
    ) {
        let (core, id) = match self.asked_agent(target) {
            Ok(found) => found,
            Err(error) => return drop(respond_to.send(encode_error_body(request, error))),
        };
        let name = self.name_of(&id).unwrap_or_else(|| target.to_owned());
        // Every agent stops at Esc, whatever it does now. Without a key core takes the one for a job.
        let terminal = self.state.terminals.get(&id);
        let key = terminal.and_then(|terminal| terminal.effective_agent_label().map(|_| "esc"));
        let mut about = json!({"terminal": id.as_str(), "timeout": 1});
        if let Some(key) = key {
            about["key"] = key.into();
        }
        let title = format!("{name} was not interrupted");
        self.do_beside(request, title, respond_to, move || {
            let done = core.call_for("terminal.interrupt", about, ANSWERS);
            let done = done.map_err(|error| error.to_string())?;
            let outcome = done["outcome"].as_str().unwrap_or("unknown").to_owned();
            Ok(ResponseResult::AgentInterrupted { outcome })
        });
    }

    /// Does something that can take long. The window hears only when it did not work.
    pub(super) fn do_beside(
        &mut self,
        request: String,
        title: String,
        respond_to: Sender<String>,
        work: impl FnOnce() -> Result<ResponseResult, String> + Send + 'static,
    ) {
        let goes_on = goes_on();
        let events = self.event_tx.clone();
        let (id, waiting) = (request.clone(), respond_to.clone());
        let started =
            crate::thread_spawn::spawn_named("apollo-core-ask", move || match (work(), goes_on) {
                (Ok(_), true) => {}
                (Err(why), true) => {
                    let _ = events.blocking_send(AppEvent::NotDone { title, why });
                }
                (Ok(done), false) => {
                    let _ = waiting.send(encode_success(id, done));
                }
                (Err(why), false) => {
                    let why = format!("{title}: {why}");
                    let _ = waiting.send(encode_error(id, "agent_not_reached", why));
                }
            });
        match started {
            Ok(_) if goes_on => {
                let _ = respond_to.send(encode_success(request, ResponseResult::Ok {}));
            }
            Ok(_) => {}
            Err(error) => {
                let error = encode_error(request, "agent_not_reached", error.to_string());
                let _ = respond_to.send(error);
            }
        }
    }

    /// Says something in this window and in no other.
    pub(super) fn tell_own_person(&mut self, title: String, why: String) {
        let number = self.own_notice.as_ref().map_or(1, |last| last.number + 1);
        self.own_notice = Some(OwnNotice { number, title, why });
    }
}
