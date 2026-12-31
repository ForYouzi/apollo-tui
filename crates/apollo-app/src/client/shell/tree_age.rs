//! Local observation times. Server sequence numbers describe events, not elapsed time.
use super::*;
use crate::api::schema::AgentStatus;
use std::time::{Duration, Instant};

/// The least time between two frames that only show newer times, as in the Apollo app.
pub(super) const REDRAW: Duration = Duration::from_secs(30);

/// `<1m`, `12m`, `3h` or `2d`.
pub(crate) fn short_age(minutes: u64) -> String {
    match minutes {
        0 => "<1m".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Age {
    status: AgentStatus,
    since: Instant,
    /// How old it was then. A computer that just started has no earlier `Instant` on Windows.
    before: Duration,
    lower_bound: bool,
}
impl Age {
    pub(super) fn label(self, now: Instant) -> String {
        match (self.minutes(now), self.lower_bound) {
            (0, true) => "≥0m".into(),
            (minutes, true) => format!("≥{}", short_age(minutes)),
            (minutes, false) => short_age(minutes),
        }
    }
    fn elapsed(self, now: Instant) -> Duration {
        now.saturating_duration_since(self.since) + self.before
    }
    fn minutes(self, now: Instant) -> u64 {
        self.elapsed(now).as_secs() / 60
    }
    /// When the label changes next.
    pub(super) fn next(self, now: Instant) -> Instant {
        let minutes = self.minutes(now);
        let step = match minutes {
            0..60 => 1,
            60..1440 => 60,
            _ => 1440,
        };
        let then = Duration::from_secs((minutes / step + 1) * step * 60);
        now + then.saturating_sub(self.elapsed(now))
    }
}
#[derive(Default)]
pub(super) struct Ages {
    boot: String,
    generation: Option<u64>,
    agents: HashMap<String, Age>,
    /// Those in the background, by their terminals.
    background: HashMap<String, Age>,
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
                    before: Duration::ZERO,
                    lower_bound: old.is_none(),
                },
            };
            self.agents.insert(a.pane_id.clone(), age);
        }
    }
    /// Core knows since when: also from before this window was there.
    pub(super) fn told(&mut self, ages_ms: &std::collections::BTreeMap<String, u64>, now: Instant) {
        self.background.clear();
        for (pane, ms) in ages_ms {
            let before = Duration::from_millis(*ms);
            if let Some(age) = self.agents.get_mut(pane) {
                (age.since, age.before) = (now, before);
                age.lower_bound = false;
            } else {
                let age = Age { status: AgentStatus::Unknown, since: now, before, lower_bound: false };
                self.background.insert(pane.clone(), age);
            }
        }
    }
    pub(super) fn get(&self, pane: &str) -> Option<Age> {
        self.agents.get(pane).or_else(|| self.background.get(pane)).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::endpoint::{KeptAgent, SessionFacts, Starter};

    #[test]
    fn a_label_is_as_short_as_in_the_app_and_says_when_it_changes() {
        let since = Instant::now();
        let age = |lower_bound| Age {
            status: AgentStatus::Working,
            since,
            before: Duration::ZERO,
            lower_bound,
        };
        let minute = 60;
        for (seconds, label, next) in [
            (0, "<1m", minute),
            (59, "<1m", minute),
            (12 * minute + 5, "12m", 13 * minute),
            (59 * minute, "59m", 60 * minute),
            (3 * 60 * minute + 1, "3h", 4 * 60 * minute),
            (47 * 60 * minute, "1d", 48 * 60 * minute),
        ] {
            let now = since + Duration::from_secs(seconds);
            assert_eq!(age(false).label(now), label);
            assert_eq!(age(false).next(now), since + Duration::from_secs(next), "{label}");
        }
        assert_eq!(age(true).label(since), "≥0m");
        assert_eq!(age(true).label(since + Duration::from_secs(7200)), "≥2h");
    }

    #[test]
    fn core_says_how_old_a_status_is_that_this_window_never_saw_begin() {
        let mut shot = super::super::tests::snapshot();
        let mut agent = super::super::tests::plain_agent();
        agent.agent_status = AgentStatus::Working;
        let pane = agent.pane_id.clone();
        shot.agents = vec![agent];
        let mut ages = Ages::default();
        let now = Instant::now();
        ages.observe(None, &shot, now);
        assert_eq!(ages.get(&pane).unwrap().label(now), "≥0m");
        ages.told(&[(pane.clone(), 12 * 60_000), ("t9".to_owned(), 3000 * 3_600_000)].into(), now);
        assert_eq!(ages.get(&pane).unwrap().label(now), "12m");
        ages.observe(None, &shot, now + Duration::from_secs(60));
        assert_eq!(ages.get(&pane).unwrap().label(now + Duration::from_secs(60)), "13m");
        assert_eq!(ages.get("t9").unwrap().label(now), "125d", "older than this computer runs");
        assert_eq!(ages.get(&pane).unwrap().next(now), now + Duration::from_secs(60));
        ages.told(&Default::default(), now);
        assert!(ages.get("t9").is_none());
    }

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
