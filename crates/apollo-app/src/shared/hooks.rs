//! The hooks of plugins that have to run, a document. A hook stands there before anybody is told
//! about it, and until its commands were started. So none gets lost with the process that had it:
//! another one takes it over. The id of a hook here is also the mark of its commands where they
//! run, and a mark is made only once. So a hook that was started and is still here starts nothing.
//!
//! On another machine a script reads and writes it too, so it has the same name for every client.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::layout;
use super::sync::{Clock, SetError, Store};
use crate::api::schema::{AgentStatus, EventEnvelope};

/// It ends with core, as the start hooks run once for each start of core.
pub(crate) const DOCUMENT: &str = "apollo.hooks";
/// The lease of the process that runs the hooks for all others.
pub(crate) const LEASE: &str = "apollo.lease.hooks";
const TRIES: usize = 20;
/// After this long, news of a hook got lost.
const LATE_MS: u64 = 10_000;
/// After this long, a process that lives doesn't do its work.
const TOO_LATE_MS: u64 = 60_000;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Hooks {
    /// Somebody has the start hooks, or had them.
    #[serde(default)]
    started: bool,
    /// By ids that are in the order of time.
    #[serde(default)]
    waiting: BTreeMap<String, Waiting>,
    /// The agents that hooks were last told about, by terminal. Without it, nobody told anything.
    #[serde(default)]
    agents: Option<Agents>,
    /// The panes of which the script told that their program ended.
    #[serde(default)]
    exits: BTreeMap<String, serde_json::Value>,
    /// What a newer client wrote.
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

/// The name of the script on another machine that runs hooks while no helper does.
pub(crate) const SCRIPT: &str = "script";

pub(crate) type Agents = BTreeMap<String, Heard>;

/// What hooks heard about an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Heard {
    #[serde(default)]
    pub(crate) agent: String,
    #[serde(default = "unknown")]
    pub(crate) status: AgentStatus,
    /// Who told it: `script`, or nothing for a process of Apollo.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) by: String,
}

fn unknown() -> AgentStatus {
    AgentStatus::Unknown
}

impl Heard {
    pub(crate) fn new(agent: &str, status: AgentStatus) -> Self {
        Self {
            agent: agent.to_owned(),
            status,
            by: String::new(),
        }
    }
}

/// Hooks that have to run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Waiting {
    /// The process that runs them.
    pub(crate) owner: String,
    /// The process that tells the event.
    pub(crate) teller: String,
    pub(crate) since_ms: u64,
    /// The version of the layout that the event comes with. Without it, nothing happened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) layout: Option<u64>,
    /// Without one, these are the start hooks. A newer client can have events that are not known
    /// here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) event: Option<serde_json::Value>,
}

impl Waiting {
    /// `None` when this program doesn't know the event.
    pub(crate) fn event(&self) -> Option<Option<EventEnvelope>> {
        let event = self.event.clone();
        event.map(serde_json::from_value).transpose().ok()
    }
}

fn read(store: &dyn Store) -> Result<(Hooks, u64), String> {
    let (value, version) = store.get(DOCUMENT)?;
    if value.is_null() {
        return Ok((Hooks::default(), version));
    }
    let hooks = serde_json::from_value(value).map_err(|error| error.to_string())?;
    Ok((hooks, version))
}

/// `change` runs again when somebody else wrote meanwhile. Without a change, nothing is written.
fn change<R>(
    store: &dyn Store,
    clock: &dyn Clock,
    mut change: impl FnMut(&mut Hooks) -> R,
) -> Result<R, String> {
    for _ in 0..TRIES {
        let (before, version) = read(store)?;
        let mut hooks = before.clone();
        let result = change(&mut hooks);
        if hooks == before {
            return Ok(result);
        }
        let value = serde_json::to_value(&hooks).map_err(|error| error.to_string())?;
        match store.set(DOCUMENT, value, version, &[]) {
            Ok(_) => return Ok(result),
            Err(SetError::Conflict) => clock.sleep_ms(1 + clock.random() % 20),
            Err(SetError::Failed(error)) => return Err(error),
        }
    }
    Err("others keep changing the hooks that wait".to_owned())
}

/// Whether somebody took the start hooks since core started.
pub(crate) fn is_started(store: &dyn Store) -> bool {
    read(store).is_ok_and(|(hooks, _)| hooks.started)
}

/// Gives the start hooks to `me`, if nobody took them since core started and a session begins with
/// that. `begins` finds that out, and fails when nobody can tell.
pub(crate) fn start(
    store: &dyn Store,
    clock: &dyn Clock,
    id: &str,
    me: &str,
    begins: impl FnOnce() -> Result<bool, String>,
) -> Result<bool, String> {
    if read(store)?.0.started {
        return Ok(false);
    }
    let begins = begins()?;
    change(store, clock, |hooks| {
        if std::mem::replace(&mut hooks.started, true) || !begins {
            return false;
        }
        let waiting = Waiting {
            owner: me.to_owned(),
            teller: me.to_owned(),
            since_ms: clock.now_ms(),
            layout: None,
            event: None,
        };
        hooks.waiting.insert(id.to_owned(), waiting);
        true
    })
}

/// Notes hooks that have to run, and forgets others.
pub(crate) fn put(
    store: &dyn Store,
    clock: &dyn Clock,
    forget: &[String],
    new: &[(String, Waiting)],
) -> Result<(), String> {
    change(store, clock, |hooks| {
        hooks.waiting.retain(|id, _| !forget.contains(id));
        hooks.waiting.extend(new.iter().cloned());
    })
}

/// Whether `me` still has to run these hooks. It does so too when nobody knows.
pub(crate) fn has(store: &dyn Store, id: &str, me: &str) -> bool {
    read(store).map_or(true, |(hooks, _)| {
        hooks
            .waiting
            .get(id)
            .is_some_and(|waiting| waiting.owner == me)
    })
}

/// Takes over what nobody else will run, and gives it with what `me` didn't hear about.
/// `missed` says that news got lost.
pub(crate) fn take_over(
    store: &dyn Store,
    clock: &dyn Clock,
    me: &str,
    lives: impl Fn(&str) -> bool,
    missed: bool,
) -> Result<Vec<(String, Waiting)>, String> {
    if read(store)?.0.waiting.is_empty() {
        return Ok(Vec::new());
    }
    let (_, layout) = store.get(layout::DOCUMENT)?;
    change(store, clock, |hooks| {
        let now = clock.now_ms();
        let mut mine = Vec::new();
        hooks.waiting.retain(|id, waiting| {
            let age = now.abs_diff(waiting.since_ms);
            if waiting.layout.is_some_and(|version| version > layout) {
                // Its change isn't written yet, or never will be.
                let limit = if lives(&waiting.teller) {
                    TOO_LATE_MS
                } else {
                    LATE_MS
                };
                return age < limit;
            }
            let take = if waiting.event().is_none() {
                false
            } else if waiting.owner == me {
                missed || age >= LATE_MS
            } else {
                age >= TOO_LATE_MS || !lives(&waiting.owner)
            };
            if take {
                me.clone_into(&mut waiting.owner);
                waiting.since_ms = now;
                mine.push((id.clone(), waiting.clone()));
            }
            true
        });
        mine
    })
}

/// Whether any hook waits, also when nobody can tell.
pub(crate) fn wait(store: &dyn Store) -> bool {
    !read(store).is_ok_and(|(hooks, _)| hooks.waiting.is_empty())
}

/// Which agents hooks were told about last.
pub(crate) fn agents(store: &dyn Store) -> Option<Agents> {
    read(store).ok()?.0.agents
}

/// Tidies what is noted about agents. `now` are those that run; without it, no hook asks for them.
/// They are only taken over when nothing is known yet: what changed later is news, and [`claim`]
/// notes it. `lives` tells whether a terminal is still there, and `ended` whether the program of a
/// pane that is there has ended.
pub(crate) fn note_agents(
    store: &dyn Store,
    clock: &dyn Clock,
    now: Option<&Agents>,
    lives: impl Fn(&str) -> bool,
    ended: impl Fn(&str) -> bool,
) -> Result<(), String> {
    change(store, clock, |hooks| {
        hooks.exits.retain(|pane, _| ended(pane));
        match (&mut hooks.agents, now) {
            (Some(known), Some(_)) => known.retain(|terminal, _| lives(terminal)),
            (known, now) => *known = now.cloned(),
        }
    })
}

/// What an event says about the agent in a terminal.
#[derive(Debug, Clone, Copy)]
pub(crate) enum News<'a> {
    /// Another agent, or none.
    Agent(Option<&'a str>),
    Status(AgentStatus),
}

/// Notes something about an agent and, in the same step, the hooks that have to hear of it. False
/// when the script on that machine did it already: whoever is first runs the hooks.
pub(crate) fn claim(
    store: &dyn Store,
    clock: &dyn Clock,
    terminal: &str,
    news: News<'_>,
    id: &str,
    waiting: &Waiting,
) -> Result<bool, String> {
    change(store, clock, |hooks| {
        let agents = hooks.agents.get_or_insert_with(Agents::new);
        let known = agents.get(terminal);
        let told = match (known, news) {
            (Some(known), News::Agent(agent)) => Some(known.agent.as_str()) == agent,
            (Some(known), News::Status(status)) => known.status == status,
            (None, News::Agent(agent)) => agent.is_none(),
            (None, News::Status(_)) => false,
        };
        // The script forgets an agent that is gone. What another process told here can be about
        // something else, such as a title.
        let by_script = told && known.is_none_or(|known| known.by == SCRIPT);
        match news {
            News::Agent(None) => {
                agents.remove(terminal);
            }
            News::Agent(Some(agent)) => {
                let status = known.map_or(AgentStatus::Unknown, |known| known.status);
                agents.insert(terminal.to_owned(), Heard::new(agent, status));
            }
            News::Status(status) => {
                let agent = known.map(|known| known.agent.clone()).unwrap_or_default();
                agents.insert(terminal.to_owned(), Heard::new(&agent, status));
            }
        }
        if by_script {
            return false;
        }
        hooks.waiting.insert(id.to_owned(), waiting.clone());
        true
    })
}

/// Whether the script told hooks that the program of this pane ended.
pub(crate) fn heard_exit(store: &dyn Store, pane: &str) -> bool {
    read(store).is_ok_and(|(hooks, _)| hooks.exits.contains_key(pane))
}
