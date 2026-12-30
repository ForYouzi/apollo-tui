//! A lease for what one process does for all others. It ends when it isn't renewed, so what a
//! late holder can still do must be harmless.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::layout::Extra;
use super::names::part;
use super::sync::{Clock, SetError, Store};

pub(super) const LEASE_MS: u64 = 15_000;

/// Renew a lease that has less than this left.
const RENEW_BELOW_MS: u64 = 10_000;
/// With less than this left, a holder does nothing any more.
const ACT_ABOVE_MS: u64 = 5_000;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Lease {
    #[serde(default)]
    holder: String,
    #[serde(default)]
    epoch: u64,
    #[serde(default)]
    expires_ms: u64,
    #[serde(flatten)]
    extra: Extra,
}

pub(crate) fn document(what: &str) -> String {
    format!("tui.lease.{}", part(what))
}

/// One process and one lease, which it may have or not.
pub(crate) struct Holder {
    document: String,
    me: String,
    held: Option<(Lease, u64)>,
    /// The version of another holder's lease, and since when it is there.
    seen: Option<(u64, u64)>,
    look_at_ms: u64,
    /// The document changed, so what is known here can be wrong.
    changed: bool,
}

impl Holder {
    pub(crate) fn new(what: &str, me: &str) -> Self {
        Self::of(document(what), me)
    }

    /// The same for a document that other clients know too.
    pub(crate) fn of(document: String, me: &str) -> Self {
        Self {
            document,
            me: me.to_owned(),
            held: None,
            seen: None,
            look_at_ms: 0,
            changed: false,
        }
    }

    pub(crate) fn document(&self) -> &str {
        &self.document
    }

    /// The document changed: look at it now.
    pub(crate) fn look_again(&mut self) {
        self.look_at_ms = 0;
        self.changed = true;
    }

    /// Somebody read the document after it changed: nothing waits for that here.
    pub(crate) fn hear(&mut self, value: Value, version: u64, clock: &dyn Clock) {
        if self.held.as_ref().is_some_and(|(_, held)| *held == version) {
            return;
        }
        self.held = None;
        let lease: Lease = serde_json::from_value(value).unwrap_or_default();
        if self.is_free(&lease, version, clock.now_ms()) {
            self.look_at_ms = 0;
        }
    }

    /// Whether this process can take a lease that it sees now. If not, it knows when to look again.
    fn is_free(&mut self, lease: &Lease, version: u64, now: u64) -> bool {
        if self.seen.is_none_or(|(seen, _)| seen != version) {
            self.seen = Some((version, now));
        }
        // The holder may have another clock, on another machine.
        let still = self.seen.map_or(0, |(_, since)| now.saturating_sub(since));
        let free = lease.expires_ms <= now || lease.holder == self.me || still >= LEASE_MS;
        if !free {
            self.look_at_ms = lease.expires_ms.min(now + LEASE_MS - still);
        }
        free
    }

    /// Whether there is enough time left to do something.
    pub(crate) fn may_act(&self, clock: &dyn Clock) -> bool {
        self.held
            .as_ref()
            .is_some_and(|(lease, _)| lease.expires_ms > clock.now_ms() + ACT_ABOVE_MS)
    }

    /// Takes the lease if it is free, and renews it in time. Tells whether this process has it.
    pub(crate) fn keep(&mut self, store: &dyn Store, clock: &dyn Clock) -> bool {
        let now = clock.now_ms();
        if std::mem::take(&mut self.changed) {
            if let (Some((_, version)), Ok((_, latest))) = (&self.held, store.get(&self.document)) {
                if *version != latest {
                    self.held = None;
                }
            }
        }
        if let Some((lease, version)) = self.held.clone() {
            if lease.expires_ms >= now + RENEW_BELOW_MS {
                return true;
            }
            self.held = None;
            if self.put(store, lease, version, now) {
                return true;
            }
        }
        if now < self.look_at_ms {
            return false;
        }
        let Ok((value, version)) = store.get(&self.document) else {
            return false;
        };
        let mut lease: Lease = serde_json::from_value(value).unwrap_or_default();
        if !self.is_free(&lease, version, now) {
            return false;
        }
        if lease.holder != self.me {
            lease.holder.clone_from(&self.me);
            lease.epoch += 1;
        }
        self.put(store, lease, version, now)
    }

    fn put(&mut self, store: &dyn Store, mut lease: Lease, version: u64, now: u64) -> bool {
        lease.expires_ms = now + LEASE_MS;
        let Ok(value) = serde_json::to_value(&lease) else {
            return false;
        };
        match store.set(&self.document, value, version, &[]) {
            Ok(version) => self.held = Some((lease, version)),
            Err(SetError::Conflict) => self.look_at_ms = 0,
            Err(SetError::Failed(_)) => self.look_at_ms = now + 1_000,
        }
        self.held.is_some()
    }
}

/// Who does something that takes its time, and the lease that it keeps meanwhile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Owner {
    pub(crate) lease: String,
    pub(crate) holder: String,
    /// `engine::mark` of its process.
    pub(crate) process: String,
}

impl Owner {
    /// Whether it still works: it has not given its lease back, and has renewed it or still
    /// runs on this computer. Core forgets all leases when it starts again.
    pub(crate) fn lives(&self, store: &dyn Store, clock: &dyn Clock) -> bool {
        let Ok((value, _)) = store.get(&self.lease) else {
            return true;
        };
        let runs = || crate::engine::has_mark(&self.process) == Some(true);
        if value.is_null() {
            return runs();
        }
        let lease: Lease = serde_json::from_value(value).unwrap_or_default();
        lease.holder == self.holder
            && lease.expires_ms > 0
            && (lease.expires_ms > clock.now_ms() || runs())
    }
}

/// Whether anybody has the lease now.
pub(crate) fn is_held(store: &dyn Store, clock: &dyn Clock, what: &str) -> bool {
    store.get(&document(what)).is_ok_and(|(value, _)| {
        serde_json::from_value::<Lease>(value)
            .is_ok_and(|lease| lease.expires_ms > clock.now_ms())
    })
}

/// Gives a lease back, if `me` has it. It keeps its epoch for the next holder.
pub(crate) fn give_back(store: &dyn Store, document: &str, me: &str) {
    let Ok((value, version)) = store.get(document) else {
        return;
    };
    let mut lease: Lease = serde_json::from_value(value).unwrap_or_default();
    if lease.holder != me {
        return;
    }
    lease.expires_ms = 0;
    if let Ok(value) = serde_json::to_value(&lease) {
        let _ = store.set(document, value, version, &[]);
    }
}
