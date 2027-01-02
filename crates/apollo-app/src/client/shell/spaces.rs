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

/// The shared layouts, and the machine of each, also of those that are only shown.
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

/// The group of a workspace, given by its machine and its id there.
pub(super) fn group_of(
    endpoints: &[ClientShellEndpoint],
    (machine, workspace): (&ClientEndpointId, &str),
) -> Option<String> {
    let endpoint = endpoints.iter().find(|endpoint| endpoint.endpoint_id == *machine)?;
    let shared = endpoint.facts.as_deref()?.shared.as_ref()?;
    Some(shared.layout.space(workspace)?.group()?.id)
}

/// Whether these are one workspace for a person.
pub(super) fn is_one(
    endpoints: &[ClientShellEndpoint],
    one: (&ClientEndpointId, &str),
    other: (&ClientEndpointId, &str),
) -> bool {
    one == other || group_of(endpoints, one).is_some_and(|id| group_of(endpoints, other) == Some(id))
}

impl Spaces {
    pub(super) fn of(endpoints: &[ClientShellEndpoint]) -> Self {
        let (sources, places) = sources(endpoints);
        let named = |sources: &[Source<'_>]| {
            let all = apollo_layout::joined(sources).into_iter();
            all.filter_map(|joined| Some((joined.group?, joined.name?))).collect::<HashMap<_, _>>()
        };
        let mut names = named(&sources);
        // What a window before this one saw gives a name only where nothing else does.
        let seen_now = sources.iter().zip(&places).filter(|(_, at)| !endpoints[**at].is_remembered);
        names.extend(named(&seen_now.map(|(source, _)| *source).collect::<Vec<_>>()));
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
    /// Those that it can be when two machines have the name that core there says.
    pub(super) either: Vec<(usize, String)>,
}

impl FarHelper<'_> {
    /// Why it stands below nobody.
    pub(super) fn no_starter(&self) -> &'static str {
        match self.either.is_empty() {
            true => "starter closed",
            false => "starter unknown",
        }
    }
}

pub(super) fn far_helpers(endpoints: &[ClientShellEndpoint]) -> Vec<FarHelper<'_>> {
    let facts = |at: usize| endpoints[at].facts.as_deref();
    let in_core = |at: usize, terminal: &str| -> Option<(usize, String)> {
        let shared = facts(at)?.shared.as_ref()?;
        let mut panes = shared.layout.panes();
        let pane = panes.find(|(_, _, _, pane)| pane.has(terminal));
        let id = pane.map_or(terminal, |(_, _, id, _)| id);
        let agents = endpoints[at].snapshot.as_deref()?.agents.iter();
        let mut agents = agents.chain(facts(at)?.from_far.iter().map(|far| &far.agent));
        agents.any(|agent| agent.pane_id == id).then(|| (at, id.to_owned()))
    };
    let find = |starter: &str, here: usize| -> Vec<(usize, String)> {
        let Some((core, terminal)) = starter.split_once('/') else {
            let mut beside = facts(here).into_iter().flat_map(|facts| &facts.from_far);
            let found = beside.any(|other| other.agent.pane_id == starter);
            return found.then(|| (here, starter.to_owned())).into_iter().collect();
        };
        let found = machines_of_core(endpoints, here, core).into_iter();
        found.filter_map(|at| in_core(at, terminal)).collect()
    };
    let all = endpoints.iter().enumerate().flat_map(|(at, endpoint)| {
        let facts = endpoint.facts.iter().filter(|_| endpoint.snapshot.is_some());
        facts.flat_map(move |facts| &facts.from_far).map(move |far| (at, far))
    });
    all.map(|(endpoint, far)| {
        let mut found = find(&far.starter, endpoint);
        let starter = if found.len() == 1 { found.pop() } else { None };
        FarHelper { endpoint, agent: &far.agent, starter, either: found }
    })
    .collect()
}

/// Which machines a core means that says a starter of `core`. It writes the id of that one, or a
/// name: the one that it has itself for it, or else what that one calls itself. More than one when
/// two have the same.
fn machines_of_core(endpoints: &[ClientShellEndpoint], here: usize, core: &str) -> Vec<usize> {
    let shared = |at: usize| endpoints[at].facts.as_deref()?.shared.as_ref();
    let all = || 0..endpoints.len();
    let with_id = |id: &str| all().filter(|at| shared(*at).is_some_and(|shared| shared.core == id)).collect();
    let by_id: Vec<_> = with_id(core);
    if !by_id.is_empty() {
        return by_id;
    }
    if let Some(id) = shared(here).and_then(|shared| shared.cores.get(core)) {
        return with_id(id);
    }
    all().filter(|at| *at != here && shared(*at).is_some_and(|shared| name_as_core(&shared.name) == core)).collect()
}

/// A name of a computer as core writes it in an address.
fn name_as_core(name: &str) -> String {
    let small = name.chars().map(|c| match c.to_ascii_lowercase() {
        c if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') => c,
        _ => '-',
    });
    small.skip_while(|c| !c.is_ascii_alphanumeric()).take(32).collect()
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
