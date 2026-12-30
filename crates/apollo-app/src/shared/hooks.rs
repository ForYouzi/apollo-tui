//! The hooks of plugins that have to run, a document. A hook stands there before anybody is told
//! about it, and until its commands were started. So none gets lost with the process that had it:
//! another one takes it over. When nobody knows whether a hook ran, it runs again.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::layout;
use super::sync::{Clock, SetError, Store};
use crate::api::schema::{AgentStatus, EventEnvelope};

/// It ends with core, as the start hooks run once for each start of core.
pub(crate) const DOCUMENT: &str = "tui.hooks";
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
    /// The agents that hooks were last told about, by terminal. Nobody told anything when it isn't
    /// there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agents: Option<Agents>,
}

pub(crate) type Agents = BTreeMap<String, Heard>;

/// What hooks heard about an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Heard {
    pub(crate) agent: String,
    pub(crate) status: AgentStatus,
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
    /// Without one, these are the start hooks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) event: Option<EventEnvelope>,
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

/// Gives the start hooks to `me`, if nobody took them since core started.
pub(crate) fn start(
    store: &dyn Store,
    clock: &dyn Clock,
    id: &str,
    me: &str,
) -> Result<bool, String> {
    change(store, clock, |hooks| {
        if std::mem::replace(&mut hooks.started, true) {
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
            let take = if waiting.owner == me {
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

/// Which agents hooks were told about last.
pub(crate) fn agents(store: &dyn Store) -> Option<Agents> {
    read(store).ok()?.0.agents
}

pub(crate) fn note_agents(
    store: &dyn Store,
    clock: &dyn Clock,
    agents: Option<&Agents>,
) -> Result<(), String> {
    change(store, clock, |hooks| hooks.agents = agents.cloned())
}
