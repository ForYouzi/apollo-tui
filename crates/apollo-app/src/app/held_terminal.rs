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

/// The leases of terminals: their ids begin with a `t`.
pub(super) const LEASES: &str = "tui.lease.t*";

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

/// Whether the process that wrote this lease still has it. Its name begins with its number, so
/// one that crashed doesn't keep others waiting.
fn is_held(lease: &Value, now_ms: u64, lives: impl FnOnce(u32) -> bool) -> bool {
    let pid = lease["holder"]
        .as_str()
        .and_then(|holder| holder.split('-').next()?.parse().ok());
    lease["expires_ms"].as_u64().unwrap_or(0) > now_ms && pid.is_some_and(lives)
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
            if !mine && !takeover && is_held(&lease, now, crate::platform::process_exists) {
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
        // It is told when somebody takes over.
        self.listen_to_lease(&document(terminal))
            .map_err(|error| NotHeld::Failed(error.to_string()))?;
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

    /// Whether another process shows this terminal alone.
    pub(super) fn is_held_elsewhere(&self, terminal: &TerminalId) -> bool {
        let lease = self
            .core()
            .and_then(|core| core.call("doc.get", json!({"name": document(terminal)})).ok())
            .unwrap_or_default();
        is_held(
            &lease["value"],
            SystemClock.now_ms(),
            crate::platform::process_exists,
        )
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
            Err(NotHeld::Failed(error)) => {
                // Core is away. It forgets the lease when it starts again.
                tracing::warn!(%error, "the control of a terminal was not renewed");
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
        let lease = json!({"holder": "42-abc", "epoch": 1, "expires_ms": 1000});
        assert!(is_held(&lease, 999, |pid| pid == 42));
        assert!(!is_held(&lease, 1000, |_| true));
        assert!(!is_held(&lease, 999, |_| false));
        assert!(!is_held(&Value::Null, 0, |_| true));
        assert!(!is_held(&json!({"holder": "?", "expires_ms": 9}), 0, |_| true));
    }
}
