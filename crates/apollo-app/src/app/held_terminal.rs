//! One pane alone in a terminal, as `apollo agent attach` shows it. The lease of its terminal says
//! which process controls it. This is an agreement between processes of Apollo: core lets
//! everybody type.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::App;
use crate::core::Core;
use crate::shared::names::part;
use crate::shared::sync::{Clock, SystemClock};
use crate::terminal::TerminalId;

const EXPIRES_MS: u64 = 15_000;
const RENEW: Duration = Duration::from_secs(5);
const TRIES: usize = 8;

/// Before the number of a terminal: the lease that says who controls it.
pub(super) const LEASE: &str = "tui.lease.t";

fn document(terminal: &TerminalId) -> String {
    format!("tui.lease.{}", part(terminal.as_str()))
}

pub(super) struct Held {
    core: Arc<Core>,
    me: String,
    terminal: TerminalId,
    renew_at: Instant,
}

/// Why a process doesn't control a terminal.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotHeld {
    /// Another process does.
    Taken,
    Failed(String),
}

/// Whether the process that wrote this lease still has it. One that crashed doesn't keep others
/// waiting.
fn is_held(lease: &Value, now_ms: u64) -> bool {
    let holder = lease["holder"].as_str();
    lease["expires_ms"].as_u64().unwrap_or(0) > now_ms
        && holder.is_some_and(|holder| crate::engine::is_alive(holder).unwrap_or(true))
}

impl Held {
    fn read(&self) -> Result<(Value, u64), String> {
        let mut doc = self
            .core
            .call("doc.get", json!({"name": document(&self.terminal)}))
            .map_err(|error| error.to_string())?;
        Ok((doc["value"].take(), doc["version"].as_u64().unwrap_or(0)))
    }

    /// Writes the lease with this end. False when somebody else wrote it meanwhile.
    fn write(&self, lease: &Value, version: u64, expires_ms: u64) -> Result<bool, String> {
        let mine = lease["holder"] == self.me.as_str();
        let epoch = lease["epoch"].as_u64().unwrap_or(0) + u64::from(!mine);
        let mut lease = match lease {
            Value::Object(_) => lease.clone(),
            _ => json!({}),
        };
        lease["holder"] = json!(self.me);
        lease["epoch"] = json!(epoch);
        lease["expires_ms"] = json!(expires_ms);
        let params = json!({"name": document(&self.terminal), "value": lease,
                            "version": version, "ephemeral": true});
        match self.core.call("doc.set", params) {
            Ok(_) => Ok(true),
            Err(error) if error.kind == "conflict" => Ok(false),
            Err(error) => Err(error.to_string()),
        }
    }

    fn take(&mut self, takeover: bool) -> Result<(), NotHeld> {
        for _ in 0..TRIES {
            let now = SystemClock.now_ms();
            let (lease, version) = self.read().map_err(NotHeld::Failed)?;
            let mine = lease["holder"] == self.me.as_str();
            if !mine && !takeover && is_held(&lease, now) {
                return Err(NotHeld::Taken);
            }
            if self
                .write(&lease, version, now + EXPIRES_MS)
                .map_err(NotHeld::Failed)?
            {
                self.renew_at = Instant::now() + RENEW;
                return Ok(());
            }
        }
        Err(NotHeld::Taken)
    }

    /// Gives the lease back, if it wasn't taken over.
    fn let_go(&self) {
        if let Ok((lease, version)) = self.read() {
            if lease["holder"] == self.me.as_str() {
                let _ = self.write(&lease, version, 0);
            }
        }
    }
}

impl App {
    /// Makes this process the one that controls a terminal.
    pub(crate) fn hold_terminal(
        &mut self,
        terminal: &TerminalId,
        takeover: bool,
    ) -> Result<(), NotHeld> {
        let (Some(core), Some(me)) = (self.core(), self.my_name()) else {
            return Ok(());
        };
        let mut held = Held {
            core,
            me,
            terminal: terminal.clone(),
            renew_at: Instant::now(),
        };
        held.take(takeover)?;
        let last = Held {
            core: held.core.clone(),
            me: held.me.clone(),
            terminal: held.terminal.clone(),
            renew_at: held.renew_at,
        };
        crate::engine::at_exit(move || last.let_go());
        self.held = Some(held);
        Ok(())
    }

    /// Whether this document says who controls the terminal that this process holds.
    pub(crate) fn is_about_held_terminal(&self, name: &str) -> bool {
        self.held.as_ref().is_some_and(|held| document(&held.terminal) == name)
    }

    /// Whether something here looks at this lease when it changed.
    pub(super) fn reads_lease(&self, name: &str) -> bool {
        self.is_about_held_terminal(name)
            || self.terminals_in_front().iter().any(|id| document(id) == name)
    }

    /// Whether another process shows this terminal alone.
    pub(super) fn is_held_elsewhere(&self, terminal: &TerminalId) -> bool {
        let name = document(terminal);
        if !self.may_have_lease(&name) {
            return false;
        }
        let lease = self
            .core()
            .and_then(|core| core.call("doc.get", json!({"name": name})).ok())
            .unwrap_or_default();
        is_held(&lease["value"], SystemClock.now_ms())
    }

    /// Renews the lease in time. Gives the terminal whose control another process took.
    pub(crate) fn keep_held_terminal(&mut self, told: bool) -> Option<TerminalId> {
        let held = self.held.as_mut()?;
        if !told && Instant::now() < held.renew_at {
            return None;
        }
        match held.read() {
            Ok((lease, _)) if lease["holder"] != held.me.as_str() && !lease.is_null() => {
                return self.held.take().map(|held| held.terminal);
            }
            _ if told => return None,
            _ => {}
        }
        match held.take(false) {
            Ok(()) => None,
            Err(NotHeld::Taken) => self.held.take().map(|held| held.terminal),
            Err(NotHeld::Failed(_)) => {
                // Core is away. It forgets the lease when it starts again.
                tracing::debug!("the control of a terminal was not renewed");
                held.renew_at = Instant::now() + RENEW;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lease_ends_with_its_time_and_with_its_process() {
        let lease = |holder: &str| json!({"holder": holder, "epoch": 1, "expires_ms": 1000});
        let mine = lease(&crate::engine::name("abc"));
        assert!(is_held(&mine, 999) && !is_held(&mine, 1000));
        assert!(!is_held(&lease("4000000-abc"), 999));
        let there = lease("4000000-abc.elsewhere");
        assert!(is_held(&there, 999) && !is_held(&there, 1000));
        assert!(!is_held(&Value::Null, 0) && !is_held(&lease("?"), 0));
    }
}
