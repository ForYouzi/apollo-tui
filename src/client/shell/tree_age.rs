//! Local observation times. Server sequence numbers describe events, not elapsed time.
use super::*;
use crate::api::schema::AgentStatus;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(super) struct Age {
    status: AgentStatus,
    since: Instant,
    lower_bound: bool,
}
impl Age {
    pub(super) fn label(self, now: Instant) -> String {
        format!(
            "{}{}m",
            if self.lower_bound { "≥" } else { "" },
            now.saturating_duration_since(self.since).as_secs() / 60
        )
    }
    pub(super) fn next(self, now: Instant) -> Instant {
        self.since
            + Duration::from_secs(
                (now.saturating_duration_since(self.since).as_secs() / 60 + 1) * 60,
            )
    }
}
#[derive(Default)]
pub(super) struct Ages {
    boot: String,
    generation: Option<u64>,
    agents: HashMap<String, Age>,
}
impl Ages {
    pub(super) fn observe(&mut self, gen: Option<u64>, s: &ClientShellSnapshot, now: Instant) {
        if self.boot != s.boot_id || self.generation != gen {
            self.boot.clone_from(&s.boot_id);
            self.generation = gen;
            self.agents.clear();
        }
        let mut previous = std::mem::take(&mut self.agents);
        for a in &s.agents {
            let age = match previous.remove(&a.pane_id) {
                Some(age) if age.status == a.agent_status => age,
                old => Age {
                    status: a.agent_status,
                    since: now,
                    lower_bound: old.is_none(),
                },
            };
            self.agents.insert(a.pane_id.clone(), age);
        }
    }
    pub(super) fn get(&self, pane: &str) -> Option<Age> {
        self.agents.get(pane).copied()
    }
}
