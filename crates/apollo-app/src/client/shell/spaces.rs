//! Workspaces as a person sees them. Parts on several machines with the same mark are one: one
//! name, one color, one heading. Only the mark joins them, never a name or a folder.

use super::*;
use crate::protocol::ClientShellAgent;
use apollo_layout::Source;

/// A machine whose line is lost for less than this only gets another sign: nothing else moves.
pub(super) const BLINK: std::time::Duration = std::time::Duration::from_secs(3);

/// Whether its programs are in the list. Those of another machine that is out of reach stay, and say so.
pub(super) fn is_listed(endpoint: &ClientShellEndpoint) -> bool {
    let may_be_away = !endpoint.endpoint_id.is_local()
        && !matches!(endpoint.status, ClientEndpointStatus::Disabled | ClientEndpointStatus::Online);
    endpoint.snapshot.is_some() && (endpoint.status == ClientEndpointStatus::Online || may_be_away)
}

/// Since when the programs of a machine are out of reach, when that is no short break.
pub(super) fn away(endpoint: &ClientShellEndpoint, now: std::time::Instant) -> Option<std::time::Instant> {
    let since = endpoint.away_since.filter(|_| endpoint.reach() != ClientEndpointStatus::Online)?;
    (now.saturating_duration_since(since) >= BLINK).then_some(since)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Part {
    /// Its machine, by the place among all.
    pub(super) endpoint: usize,
    pub(super) workspace: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Space {
    /// The same after a restart: the id of the mark, or the machine and the workspace.
    pub(super) key: String,
    pub(super) group: Option<String>,
    pub(super) name: String,
    /// This computer first, then the machines as `machine.list` has them.
    pub(super) parts: Vec<Part>,
}

#[derive(Debug, Default)]
pub(super) struct Spaces {
    pub(super) all: Vec<Space>,
    at: HashMap<(usize, String), usize>,
}

/// The shared layouts, and the machine of each.
pub(super) fn sources(endpoints: &[ClientShellEndpoint]) -> (Vec<Source<'_>>, Vec<usize>) {
    let local_ms = crate::app::local_unix_ms();
    let known = endpoints.iter().enumerate().filter_map(|(at, endpoint)| {
        let shared = endpoint.facts.as_deref()?.shared.as_ref()?;
        let source = Source {
            core: &shared.core,
            layout: &shared.layout,
            fresh: endpoint.reach() == ClientEndpointStatus::Online,
            now_ms: local_ms.saturating_add_signed(shared.ahead_ms),
        };
        Some((source, at))
    });
    known.unzip()
}

impl Spaces {
    pub(super) fn of(endpoints: &[ClientShellEndpoint]) -> Self {
        let (sources, _) = sources(endpoints);
        let names: HashMap<_, _> = apollo_layout::joined(&sources)
            .into_iter()
            .filter_map(|joined| Some((joined.group?, joined.name?)))
            .collect();
        let mut spaces = Self::default();
        for (endpoint, of) in endpoints.iter().enumerate() {
            let Some(snapshot) = of.snapshot.as_deref() else {
                continue;
            };
            let shared = of.facts.as_deref().and_then(|facts| facts.shared.as_ref());
            let entries = render::workspace_entries(snapshot, &HashSet::new());
            for workspace in entries.iter().map(|entry| &snapshot.workspaces[entry.index]) {
                let id = &workspace.workspace_id;
                let space = shared.and_then(|shared| shared.layout.space(id));
                let group = space.and_then(|space| space.group()).map(|group| group.id);
                let known = group.as_ref().and_then(|group| {
                    spaces.all.iter().position(|space| space.group.as_ref() == Some(group))
                });
                let at = known.unwrap_or_else(|| {
                    let name = group.as_ref().and_then(|group| names.get(group));
                    let key = || format!("{}\t{id}", of.endpoint_id.storage_key());
                    spaces.all.push(Space {
                        key: group.clone().unwrap_or_else(key),
                        name: name.unwrap_or(&workspace.label).clone(),
                        group,
                        parts: Vec::new(),
                    });
                    spaces.all.len() - 1
                });
                spaces.all[at].parts.push(Part { endpoint, workspace: id.clone() });
                spaces.at.insert((endpoint, id.clone()), at);
            }
        }
        spaces
    }

    pub(super) fn position(&self, endpoint: usize, workspace: &str) -> Option<usize> {
        self.at.get(&(endpoint, workspace.to_owned())).copied()
    }

    pub(super) fn of_part(&self, endpoint: usize, workspace: &str) -> Option<&Space> {
        Some(&self.all[self.position(endpoint, workspace)?])
    }

    /// The workspace of a part that stands on another machine in a list by machine: its heading is
    /// there, below the first machine that is listed.
    pub(super) fn host_of(
        &self,
        endpoints: &[ClientShellEndpoint],
        endpoint: usize,
        workspace: &str,
    ) -> Option<&Space> {
        let space = self.of_part(endpoint, workspace)?;
        let first = space.parts.iter().find(|part| is_listed(&endpoints[part.endpoint]))?;
        (first.endpoint != endpoint).then_some(space)
    }

    /// Parts of one workspace have one color, that of the first.
    pub(super) fn share_inks<'a>(&'a self, inks: &mut HashMap<(usize, &'a str), usize>) {
        for space in self.all.iter().filter(|space| space.parts.len() > 1) {
            let ink = |part: &'a Part| inks.get(&(part.endpoint, part.workspace.as_str())).copied();
            let Some(ink) = space.parts.iter().find_map(ink) else {
                continue;
            };
            for part in &space.parts {
                inks.insert((part.endpoint, part.workspace.as_str()), ink);
            }
        }
    }
}

/// An agent without a pane that somebody on another machine started, or one below it.
pub(super) struct FarHelper<'a> {
    pub(super) endpoint: usize,
    pub(super) agent: &'a ClientShellAgent,
    /// The machine and the pane of the one that started it, or its terminal when it has no pane.
    /// None when this window can't see it: that one ended, or is on a machine that it doesn't have.
    pub(super) starter: Option<(usize, String)>,
}

pub(super) fn far_helpers(endpoints: &[ClientShellEndpoint]) -> Vec<FarHelper<'_>> {
    let facts = |at: usize| endpoints[at].facts.as_deref();
    let find = |starter: &str, here: usize| -> Option<(usize, String)> {
        let Some((core, terminal)) = starter.split_once('/') else {
            let mut beside = facts(here)?.from_far.iter();
            return beside
                .any(|other| other.agent.pane_id == starter)
                .then(|| (here, starter.to_owned()));
        };
        let of_core = |at: &usize| {
            let shared = facts(*at).and_then(|facts| facts.shared.as_ref());
            shared.is_some_and(|shared| shared.core == core)
        };
        let at = (0..endpoints.len()).find(of_core)?;
        let shared = facts(at)?.shared.as_ref()?;
        let mut panes = shared.layout.panes();
        let pane = panes.find(|(_, _, _, pane)| pane.has(terminal));
        let id = pane.map_or(terminal, |(_, _, id, _)| id);
        let agents = endpoints[at].snapshot.as_deref()?.agents.iter();
        let mut agents = agents.chain(facts(at)?.from_far.iter().map(|far| &far.agent));
        agents.any(|agent| agent.pane_id == id).then(|| (at, id.to_owned()))
    };
    let all = endpoints.iter().enumerate().flat_map(|(at, endpoint)| {
        let facts = endpoint.facts.iter().filter(|_| endpoint.snapshot.is_some());
        facts.flat_map(move |facts| &facts.from_far).map(move |far| (at, far))
    });
    all.map(|(endpoint, far)| FarHelper {
        endpoint,
        agent: &far.agent,
        starter: find(&far.starter, endpoint),
    })
    .collect()
}

/// What a person calls the one that started a helper on another machine.
pub(super) fn starter_name(endpoints: &[ClientShellEndpoint], (at, id): &(usize, String)) -> Option<String> {
    let endpoint = endpoints.get(*at)?;
    let facts = endpoint.facts.as_deref();
    let agents = endpoint.snapshot.iter().flat_map(|snapshot| &snapshot.agents);
    let far = facts.into_iter().flat_map(|facts| &facts.from_far).map(|far| &far.agent);
    let agent = agents.chain(far).find(|agent| agent.pane_id == *id)?;
    Some(tree::short_name(facts, agent).to_owned())
}

/// The workspace of the one that started a helper: that of the first with a pane on the way up.
pub(super) fn space_of_helper<'a>(
    spaces: &'a Spaces,
    endpoints: &[ClientShellEndpoint],
    helpers: &[FarHelper<'_>],
    starter: &Option<(usize, String)>,
) -> Option<&'a Space> {
    let mut next = starter.clone();
    for _ in 0..=helpers.len() {
        let (at, id) = next?;
        let mut agents = endpoints[at].snapshot.as_deref()?.agents.iter();
        if let Some(agent) = agents.find(|agent| agent.pane_id == id) {
            return spaces.of_part(at, &agent.workspace_id);
        }
        let mut above = helpers.iter();
        next = above.find(|one| one.endpoint == at && one.agent.pane_id == id)?.starter.clone();
    }
    None
}
