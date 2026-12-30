//! Agents that other agents started. In every order each is directly below the one that started
//! it, and one that waits for a person takes that one up with it.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use super::*;
use crate::api::schema::AgentStatus;
use crate::protocol::endpoint::SessionFacts;
use crate::protocol::ClientShellAgent;

/// In front of the icon of an agent that another one started.
pub(super) const SIGN: &str = "↳";
/// One that was started further down is drawn like one of these.
const DEPTH_MAX: u8 = 2;

/// What decides the place of an agent among those that a person has to look at: its status, then
/// how new that is. All of a family have the same.
pub(super) type Rank = (u8, u64);

pub(super) struct Member<K> {
    pub(super) id: K,
    pub(super) starter: Option<K>,
    pub(super) status: AgentStatus,
    pub(super) recency: u64,
}

/// The one that started an agent without a pane.
pub(super) fn starter_of<'a>(
    facts: Option<&'a SessionFacts>,
    agent: &ClientShellAgent,
) -> Option<&'a crate::protocol::endpoint::Starter> {
    facts?.children.get(&agent.pane_id)
}

/// Whether an agent was started by one in the background, or by one that such an agent started.
pub(super) fn is_in_background(facts: Option<&SessionFacts>, agent: &ClientShellAgent) -> bool {
    let Some(facts) = facts else { return false };
    let above = |id: &&str| facts.children.get(*id).map(|starter| starter.id.as_str());
    // The way up can't be longer than all of them, also when it goes round.
    let first = std::iter::successors(Some(agent.pane_id.as_str()), above)
        .take(facts.children.len() + 1)
        .last();
    let mut detached = facts.detached_agents.iter();
    detached.any(|agent| Some(agent.terminal_id.as_str()) == first)
}

/// What a person has to know before `starters` end: how many agents end with them that work or ask
/// something.
pub(super) fn ends_too(
    snapshot: &ClientShellSnapshot,
    facts: Option<&SessionFacts>,
    starters: Vec<String>,
) -> Option<String> {
    let facts = facts?;
    let mut ending: HashSet<String> = starters.into_iter().collect();
    let mut busy = 0;
    loop {
        let more: Vec<_> = snapshot
            .agents
            .iter()
            .filter(|agent| !ending.contains(&agent.pane_id))
            .filter(|agent| !facts.going_on.contains(&agent.pane_id))
            .filter(|agent| {
                starter_of(Some(facts), agent).is_some_and(|starter| ending.contains(&starter.id))
            })
            .collect();
        if more.is_empty() {
            break;
        }
        let is_busy = |agent: &&&ClientShellAgent| {
            matches!(agent.agent_status, AgentStatus::Working | AgentStatus::Blocked)
        };
        busy += more.iter().filter(is_busy).count();
        ending.extend(more.into_iter().map(|agent| agent.pane_id.clone()));
    }
    match busy {
        0 => None,
        1 => Some("1 agent started here is not done and ends too.".into()),
        _ => Some(format!("{busy} agents started here are not done and end too.")),
    }
}

/// How far each is below an agent with a pane, and what decides its place.
pub(super) fn places<K: Eq + Hash>(members: &[Member<K>]) -> Vec<(u8, Rank)> {
    let at: HashMap<&K, usize> = members
        .iter()
        .enumerate()
        .map(|(i, m)| (&m.id, i))
        .collect();
    let above = |i: usize| {
        members[i]
            .starter
            .as_ref()
            .and_then(|starter| at.get(starter))
            .copied()
    };
    let own = |i: usize| (status_priority(members[i].status), members[i].recency);
    // The way up can't be longer than all of them, also when it goes round.
    let ways: Vec<Vec<usize>> = (0..members.len())
        .map(|i| {
            std::iter::successors(Some(i), |i| above(*i))
                .take(members.len())
                .collect()
        })
        .collect();
    let first = |i: usize| ways[i].last().copied().unwrap_or(i);
    let mut ranks: Vec<Rank> = (0..members.len()).map(own).collect();
    for (i, member) in members.iter().enumerate() {
        if member.status == AgentStatus::Blocked {
            let first = first(i);
            ranks[first] = ranks[first].max(own(i));
        }
    }
    (0..members.len())
        .map(|i| {
            let below = ways[i].len() - 1 + usize::from(members[first(i)].starter.is_some());
            (below.min(usize::from(DEPTH_MAX)) as u8, ranks[first(i)])
        })
        .collect()
}

/// Puts each directly below the one that started it. Everything else stays as it was.
pub(super) fn gather<T, K: Eq + Hash + Clone>(
    rows: Vec<T>,
    who: impl Fn(&T) -> (K, Option<K>),
) -> Vec<T> {
    let ids: Vec<(K, Option<K>)> = rows.iter().map(who).collect();
    let known: HashSet<&K> = ids.iter().map(|(id, _)| id).collect();
    if !ids
        .iter()
        .any(|(_, starter)| starter.as_ref().is_some_and(|id| known.contains(id)))
    {
        return rows;
    }
    let mut below = HashMap::<&K, Vec<usize>>::new();
    let mut waiting = Vec::new();
    for (i, (_, starter)) in ids.iter().enumerate().rev() {
        match starter.as_ref().filter(|starter| known.contains(starter)) {
            Some(starter) => below.entry(starter).or_default().push(i),
            None => waiting.push(i),
        }
    }
    let mut rows: Vec<Option<T>> = rows.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(rows.len());
    while let Some(i) = waiting.pop() {
        out.extend(rows[i].take());
        waiting.extend(below.remove(&ids[i].0).unwrap_or_default());
    }
    // Nobody is lost, whatever a peer says about who started whom.
    out.extend(rows.into_iter().flatten());
    out
}

/// The agents that a pane started, each below the one that started it, and how far.
pub(super) fn started_by<'a>(
    snapshot: &'a ClientShellSnapshot,
    facts: Option<&'a SessionFacts>,
    pane: &str,
) -> Vec<(
    u8,
    &'a ClientShellAgent,
    &'a crate::protocol::endpoint::Starter,
)> {
    let of = |id: &str, depth: u8| -> Vec<_> {
        let agents = snapshot.agents.iter().rev();
        agents
            .filter_map(|agent| Some((agent, starter_of(facts, agent)?)))
            .filter(|(_, starter)| starter.id == id)
            .map(|(agent, starter)| (depth.min(DEPTH_MAX), agent, starter))
            .collect()
    };
    let mut found = Vec::new();
    let mut waiting = of(pane, 1);
    while let Some(next) = waiting
        .pop()
        .filter(|_| found.len() < snapshot.agents.len())
    {
        waiting.extend(of(&next.1.pane_id, next.0 + 1));
        found.push(next);
    }
    found
}

/// The agents of one machine in the order of the list.
pub(super) fn ordered<'a>(
    snapshot: &'a ClientShellSnapshot,
    facts: Option<&SessionFacts>,
    sort: crate::config::AgentPanelSortConfig,
) -> Vec<&'a ClientShellAgent> {
    let starter = |agent: &ClientShellAgent| starter_of(facts, agent).map(|by| by.id.clone());
    let mut agents: Vec<&ClientShellAgent> = Vec::new();
    if snapshot.agent_view_label.is_some() {
        let named = snapshot.agent_order.iter();
        agents.extend(named.filter_map(|id| snapshot.agents.iter().find(|a| a.pane_id == *id)));
        // The view names panes. Whoever is in it brings those that it started.
        for agent in &snapshot.agents {
            let shown = |id: &str| agents.iter().any(|agent| agent.pane_id == id);
            if !shown(&agent.pane_id) && starter(agent).is_some_and(|by| shown(&by)) {
                agents.push(agent);
            }
        }
    } else {
        agents.extend(&snapshot.agents);
        if sort == crate::config::AgentPanelSortConfig::Priority {
            let members: Vec<_> = agents
                .iter()
                .map(|agent| Member {
                    id: agent.pane_id.clone(),
                    starter: starter(agent),
                    status: agent.agent_status,
                    recency: agent.state_change_seq,
                })
                .collect();
            let mut ranked: Vec<_> = places(&members).into_iter().zip(agents).collect();
            ranked.sort_by_key(|((_, rank), _)| Reverse(*rank));
            agents = ranked.into_iter().map(|(_, agent)| agent).collect();
        }
    }
    gather(agents, |agent| (agent.pane_id.clone(), starter(agent)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKING: AgentStatus = AgentStatus::Working;
    const BLOCKED: AgentStatus = AgentStatus::Blocked;
    const IDLE: AgentStatus = AgentStatus::Idle;

    fn member(
        id: &'static str,
        starter: Option<&'static str>,
        status: AgentStatus,
        recency: u64,
    ) -> Member<&'static str> {
        Member {
            id,
            starter,
            status,
            recency,
        }
    }

    fn by_priority(members: Vec<Member<&'static str>>) -> Vec<&'static str> {
        let mut rows: Vec<_> = places(&members).into_iter().zip(members).collect();
        rows.sort_by_key(|((_, rank), _)| Reverse(*rank));
        let rows = rows.into_iter().map(|(_, member)| member).collect();
        gather(rows, |member: &Member<_>| (member.id, member.starter))
            .into_iter()
            .map(|member| member.id)
            .collect()
    }

    #[test]
    fn children_are_below_their_starter_in_every_order() {
        let rows = vec![
            ("tests", Some("claude")),
            ("reviewer", None),
            ("lint", Some("tests")),
            ("claude", None),
            ("docs", Some("claude")),
        ];
        let order: Vec<_> = gather(rows, |row| *row)
            .into_iter()
            .map(|row| row.0)
            .collect();
        assert_eq!(order, ["reviewer", "claude", "tests", "lint", "docs"]);
    }

    #[test]
    fn a_child_moves_with_its_starter() {
        let order = by_priority(vec![
            member("idle", None, IDLE, 9),
            member("claude", None, WORKING, 1),
            member("docs", Some("claude"), IDLE, 8),
            member("other", None, WORKING, 5),
        ]);
        assert_eq!(order, ["other", "claude", "docs", "idle"]);
    }

    #[test]
    fn a_child_that_needs_the_person_lifts_its_starter() {
        let order = by_priority(vec![
            member("first", None, BLOCKED, 3),
            member("claude", None, IDLE, 1),
            member("tests", Some("claude"), WORKING, 2),
            member("lint", Some("tests"), BLOCKED, 7),
            member("other", None, WORKING, 9),
        ]);
        assert_eq!(order, ["claude", "tests", "lint", "first", "other"]);
        let order = by_priority(vec![
            member("claude", None, IDLE, 1),
            member("tests", Some("claude"), WORKING, 9),
            member("other", None, WORKING, 2),
        ]);
        assert_eq!(
            order,
            ["other", "claude", "tests"],
            "work alone lifts nobody"
        );
    }

    #[test]
    fn the_indent_has_two_steps_at_most() {
        let members = [
            member("claude", None, IDLE, 0),
            member("tests", Some("claude"), IDLE, 0),
            member("lint", Some("tests"), IDLE, 0),
            member("fix", Some("lint"), IDLE, 0),
            member("server", Some("a shell"), IDLE, 0),
        ];
        let depths: Vec<_> = places(&members)
            .into_iter()
            .map(|(depth, _)| depth)
            .collect();
        assert_eq!(depths, [0, 1, 2, 2, 1]);
    }

    #[test]
    fn a_circle_loses_nobody() {
        let members = [
            member("a", Some("b"), BLOCKED, 0),
            member("b", Some("a"), IDLE, 0),
        ];
        assert_eq!(places(&members).len(), 2);
        let rows = vec![("a", Some("b")), ("b", Some("a")), ("c", None)];
        assert_eq!(gather(rows, |row| *row).len(), 3);
    }

    #[test]
    fn whoever_an_agent_in_the_background_started_is_there_too() {
        let starter = |id: &str| crate::protocol::endpoint::Starter {
            id: id.into(),
            name: "x".into(),
        };
        let detached = serde_json::json!({
            "terminal_id": "t1", "agent_status": "idle", "cwd": "/", "detached_at_unix_ms": 0,
        });
        let facts = SessionFacts {
            children: [
                ("t2", "t1"),
                ("t3", "t2"),
                ("t5", "w1:p1"),
                ("t6", "t7"),
                ("t7", "t6"),
            ]
            .map(|(id, by)| (id.to_owned(), starter(by)))
            .into(),
            detached_agents: vec![serde_json::from_value(detached).unwrap()],
            ..Default::default()
        };
        let agent = |id: &str| {
            let mut agent = super::super::tests::plain_agent();
            agent.pane_id = id.to_owned();
            agent
        };
        let found = ["t2", "t3", "t5", "t6"].map(|id| is_in_background(Some(&facts), &agent(id)));
        assert_eq!(found, [true, true, false, false]);
    }
}
