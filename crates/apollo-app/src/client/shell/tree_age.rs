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
    /// The terminals of agents that got a tab, by their panes.
    kept: HashMap<String, String>,
}
impl Ages {
    /// An agent that gets a tab, or goes back under its starter, has another key from then on.
    pub(super) fn follow_kept(&mut self, facts: Option<&crate::protocol::endpoint::SessionFacts>) {
        let kept: HashMap<_, _> = facts
            .into_iter()
            .flat_map(|facts| &facts.kept)
            .map(|(pane, kept)| (pane.clone(), kept.terminal.clone()))
            .collect();
        let new = kept.iter().filter(|(pane, _)| !self.kept.contains_key(*pane));
        let back = self.kept.iter().filter(|(pane, _)| !kept.contains_key(*pane));
        let moves: Vec<_> = new
            .map(|(pane, terminal)| (terminal, pane))
            .chain(back)
            .map(|(from, to)| (from.clone(), to.clone()))
            .collect();
        for (from, to) in moves {
            if let Some(age) = self.agents.remove(&from) {
                self.agents.insert(to, age);
            }
        }
        self.kept = kept;
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::endpoint::{KeptAgent, SessionFacts, Starter};

    #[test]
    fn an_agent_keeps_its_age_when_it_gets_a_tab_and_goes_back() {
        let agent = |pane: &str, status| {
            let mut agent = super::super::tests::plain_agent();
            agent.pane_id = pane.to_owned();
            agent.agent_status = status;
            agent
        };
        let mut shot = super::super::tests::snapshot();
        let mut ages = Ages::default();
        let start = Instant::now();
        let mut see = |ages: &mut Ages, agent, kept: bool, minutes: u64| {
            let starter = Starter { id: "w1:p1".into(), name: "claude".into() };
            let of = KeptAgent { terminal: "t3".into(), starter };
            let facts = SessionFacts {
                kept: kept.then(|| ("w1:p2".to_owned(), of)).into_iter().collect(),
                ..Default::default()
            };
            shot.agents = vec![agent];
            ages.follow_kept(Some(&facts));
            ages.observe(None, &shot, start + Duration::from_secs(60 * minutes));
        };
        let at = |ages: &Ages, pane: &str| ages.get(pane).unwrap().label(start + Duration::from_secs(300));
        see(&mut ages, agent("t3", AgentStatus::Working), false, 0);
        see(&mut ages, agent("t3", AgentStatus::Idle), false, 1);
        assert_eq!(at(&ages, "t3"), "4m");
        see(&mut ages, agent("w1:p2", AgentStatus::Idle), true, 2);
        assert_eq!(at(&ages, "w1:p2"), "4m");
        see(&mut ages, agent("t3", AgentStatus::Idle), false, 3);
        assert_eq!(at(&ages, "t3"), "4m");
    }
}
