//! Flat notebook projection; the workspace management tree has independent fold state.
use super::*;
use spaces::{FarHelper, Spaces};
use std::collections::BTreeMap;

#[path = "space_roster.rs"]
pub(super) mod by_space;

pub(in crate::client::shell) struct RosterPane {
    /// How far an agent is below one with a pane, and how urgent its family is.
    pub below: u8,
    urgency: u8,
    /// Started by an agent in the background, and listed below that one.
    in_background: bool,
    pub id: TreeId,
    pub workspace: TreeId,
    pub label: String,
    /// The workspace in front of the name, where no heading says it.
    pub prefix: String,
    /// The workspace of a name that a person gave, for the second line.
    pub place: String,
    /// The color of its workspace. One in the background has none.
    pub ink: Option<usize>,
    pub focused: bool,
    /// At the right end of the second line.
    pub chip: Option<Chip>,
    /// Who started it, where that one is not above it.
    pub from: String,
    /// Since when its machine is away, when that is long enough to say so.
    pub away: Option<Instant>,
}

/// What a row says about a place that its heading does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::client::shell) enum Chip {
    /// The machine where it runs.
    Machine(usize),
    /// By machine: the workspace that it belongs to, which stands below another machine.
    Space { name: String, ink: Option<usize> },
}

pub(in crate::client::shell) enum RosterEntry {
    Agent(
        RosterPane,
        Option<crate::detect::Agent>,
        AgentStatus,
        Option<Age>,
    ),
    Terminal(RosterPane, TerminalDetail),
    Terminals,
    DetachedHeader,
    DetachedAgent {
        id: TreeId,
        terminal_id: String,
        label: String,
        cli: Option<crate::detect::Agent>,
        status: AgentStatus,
        age: Option<Age>,
        workspace: String,
    },
    Empty(&'static str),
    Management(usize),
    /// The heading of a workspace in the list by workspace.
    Space(usize),
    /// Each section starts again for each machine, and names it.
    Title(MachineTitle),
    /// The machines without a title, as management rows.
    Machines(Vec<usize>),
}

#[derive(Clone, Copy)]
pub(in crate::client::shell) struct MachineTitle {
    pub terminals: bool,
    /// The machine's management row.
    pub machine: usize,
    pub count: usize,
}
impl RosterEntry {
    pub(in crate::client::shell) fn pane(&self) -> Option<&RosterPane> {
        match self {
            Self::Agent(p, ..) | Self::Terminal(p, ..) => Some(p),
            _ => None,
        }
    }

    fn height(&self, management: &[u16]) -> u16 {
        match self {
            Self::Agent(..) | Self::Terminal(..) | Self::DetachedAgent { .. } => 2,
            Self::Management(i) => management.get(*i).copied().unwrap_or(1),
            _ => 1,
        }
    }
}
impl RosterPane {
    /// Says the workspace of an agent that has no heading above it.
    fn say_workspace(
        &mut self,
        names: Option<&crate::api::schema::ShownNames>,
        workspace: &str,
        below_an_agent: bool,
    ) {
        let before = names.filter(|names| !names.given && names.agent != names.short);
        if before.is_some_and(|names| names.agent.ends_with(&names.short)) {
            self.prefix = workspace.to_owned();
        } else if !below_an_agent {
            // The one that started it says it, where that is in the list.
            self.place = workspace.to_owned();
        }
    }
}
#[derive(Default)]
pub(in crate::client::shell) struct Roster {
    pub rows: Vec<RosterEntry>,
    /// The first title. It is drawn in the fixed heading, not in the list.
    pub first_title: Option<MachineTitle>,
    /// Whether titles name their machine.
    pub federated: bool,
    pub heights: Vec<u16>,
    pub gaps: Vec<u16>,
    pub agents: usize,
    pub terminals: usize,
    pub detached_agents: usize,
    pub scoped_summary: Option<(usize, AgentStatus)>,
    /// By priority the agents are one list, without the headings of workspaces.
    pub flat: bool,
    /// By workspace, with their headings.
    pub spaces: Option<Vec<TreeRow>>,
}
// Assign identity colors before filtering or folding either presentation.
// Endpoint indices qualify workspace IDs that can repeat on different servers.
pub(super) fn workspace_inks<'a>(
    endpoints: &'a [ClientShellEndpoint],
    memory: &super::sidebar_memory::SidebarMemory,
) -> HashMap<(usize, &'a str), usize> {
    let mut inks = HashMap::new();
    for (index, endpoint) in endpoints.iter().enumerate() {
        if !spaces::is_listed(endpoint) {
            continue;
        }
        let storage_key = endpoint.endpoint_id.storage_key();
        if let Some(snapshot) = endpoint.snapshot.as_deref() {
            for workspace in &snapshot.workspaces {
                let fallback = inks.len() % super::sidebar_memory::WORKSPACE_SLOTS;
                let ink = memory
                    .workspace_ink(&storage_key, &workspace.workspace_id)
                    .unwrap_or(fallback);
                inks.entry((index, workspace.workspace_id.as_str()))
                    .or_insert(ink);
            }
        }
    }
    inks
}

impl Roster {
    /// Whether the focused entry is below the workspace header at `index`. A
    /// workspace can lead a group in both sections; only one of them holds the
    /// focus. When no entry shows the focus, every header of its workspace counts.
    pub(in crate::client::shell) fn leads_to_focus(&self, index: usize) -> bool {
        let focused = |row: &RosterEntry| row.pane().is_some_and(|pane| pane.focused);
        self.rows[index + 1..]
            .iter()
            .take_while(|row| row.pane().is_some())
            .any(focused)
            || !self.rows.iter().any(focused)
    }

    pub(super) fn project(
        endpoints: &[ClientShellEndpoint],
        inks: &HashMap<(usize, &str), usize>,
        agents: &[aggregate_navigation::AggregateAgentRow<'_>],
        tree: &Tree,
        focus: Option<&FocusPane>,
        in_scope: impl Fn(&ClientEndpointId, &str) -> bool,
        active: &ClientEndpointId,
        scoped: bool,
        (spaces, helpers, now): (&Spaces, &[FarHelper<'_>], Instant),
    ) -> Self {
        // Scan snapshots only when metadata changes. Filtered-out agent panes are NOT terminals.
        let mut workspaces = HashMap::new();
        let mut tabs = HashMap::new();
        let mut terminals = Vec::new();
        let mut out = Self::default();
        let pane = |e: &ClientShellEndpoint,
                    id,
                    ws: &crate::protocol::ClientShellWorkspace,
                    label,
                    ink| RosterPane {
            below: 0,
            urgency: 0,
            in_background: false,
            focused: focus.is_some_and(|f| f.id == id),
            id,
            workspace: TreeId::new(
                e,
                ClientNavigatorTarget::Workspace {
                    endpoint_id: e.endpoint_id.clone(),
                    workspace_id: ws.workspace_id.clone(),
                },
            ),
            ink: Some(ink),
            label,
            prefix: String::new(),
            place: String::new(),
            chip: None,
            from: String::new(),
            away: spaces::away(e, now),
        };
        // A workspace with parts on several machines has one heading. Its programs on the others
        // say with a chip where they belong.
        let guest = |at: usize, workspace: &str, ink: usize| {
            let space = spaces.host_of(endpoints, at, workspace)?;
            Some(Chip::Space { name: space.name.clone(), ink: Some(ink) })
        };
        let mut online = false;
        for (i, e) in endpoints.iter().enumerate() {
            let Some(s) = e.snapshot.as_deref().filter(|_| spaces::is_listed(e)) else {
                continue;
            };
            for ws in &s.workspaces {
                let key = (i, ws.workspace_id.as_str());
                if let Some(&ink) = inks.get(&key) {
                    workspaces.insert(key, (ws, ink));
                }
            }
            let is_part = || s.workspaces.iter().any(|ws| in_scope(&e.endpoint_id, &ws.workspace_id));
            if scoped && &e.endpoint_id != active && !is_part() {
                continue;
            }
            online = true;
            for tab in &s.tabs {
                tabs.insert((i, tab.tab_id.as_str()), tab);
            }
            let occupied = tree::no_terminals(e, s);
            for p in &s.panes {
                if occupied.contains(p.pane_id.as_str())
                    || !in_scope(&e.endpoint_id, &p.workspace_id)
                {
                    continue;
                }
                let Some(&(ws, ink)) = workspaces.get(&(i, p.workspace_id.as_str())) else {
                    continue;
                };
                if tabs
                    .get(&(i, p.tab_id.as_str()))
                    .is_none_or(|tab| tab.workspace_id != p.workspace_id)
                {
                    continue;
                }
                let id = TreeId::pane(e, &p.pane_id, &p.workspace_id, &p.tab_id, true);
                let mut entry = pane(e, id, ws, terminal_name(e, p), ink);
                entry.chip = guest(i, &p.workspace_id, ink);
                terminals.push(RosterEntry::Terminal(
                    entry,
                    TerminalDetail::from_endpoint(e, &p.pane_id),
                ));
            }
        }
        let explicit_sort = matches!(aggregate_navigation::active_agent_view(endpoints.iter().find(|e| &e.endpoint_id==active)),Some(Ok(Some(view))) if !view.sort.is_empty());
        let flat = tree.sort == Some(AgentPanelSortConfig::Priority)
            && !agents
                .iter()
                .any(|r| r.endpoint.snapshot.agent_view_label.is_some())
            && !explicit_sort;
        out.flat = flat;
        for row in agents {
            let i = row.endpoint.endpoint_index;
            let a = row.agent;
            let e = &endpoints[i];
            if !spaces::is_listed(e)
                || !in_scope(&e.endpoint_id, &a.workspace_id)
                || families::is_in_background(row.endpoint.facts, a)
            {
                continue;
            }
            let Some(&(ws, ink)) = workspaces.get(&(i, a.workspace_id.as_str())) else {
                continue;
            };
            let mut entry = pane(e, TreeId::agent(e, a), ws, short_name(e.facts.as_deref(), a).into(), ink);
            // What is out of reach can't be answered, so it is not urgent.
            let urgency = if entry.away.is_some() { 0 } else { row.rank.0 };
            (entry.below, entry.urgency) = (row.depth, urgency);
            if flat {
                let starter = families::starter_of(row.endpoint.facts, a);
                let agents = e.snapshot.iter().flat_map(|snapshot| &snapshot.agents);
                let below = starter.is_some_and(|starter| {
                    agents.into_iter().any(|agent| agent.pane_id == starter.id)
                });
                let names = names_of(e.facts.as_deref(), &a.pane_id);
                entry.say_workspace(names, &ws.label, below);
            }
            entry.chip = guest(i, &a.workspace_id, ink);
            if entry.chip.is_some() {
                (entry.prefix, entry.place) = (String::new(), String::new());
            }
            out.rows.push(RosterEntry::Agent(
                entry,
                cli_kind(a),
                a.agent_status,
                tree.age(&e.endpoint_id, &a.pane_id),
            ));
            out.agents += 1;
        }
        for (at, helper) in helpers.iter().enumerate() {
            let e = &endpoints[helper.endpoint];
            let is_shown = spaces::is_listed(e) && !scoped;
            if let Some(entry) = is_shown.then(|| out.far_helper(endpoints, (spaces, inks), (helpers, at), (tree, now), focus)) {
                out.rows.extend(entry);
                out.agents += 1;
            }
        }
        if !explicit_sort && tree.sort == Some(AgentPanelSortConfig::Spaces) {
            let order: HashMap<_, _> = endpoints
                .iter()
                .enumerate()
                .flat_map(|(i, e)| {
                    e.snapshot.iter().flat_map(move |s| {
                        s.workspaces
                            .iter()
                            .enumerate()
                            .map(move |(j, w)| ((&e.endpoint_id, w.workspace_id.as_str()), (i, j)))
                    })
                })
                .collect();
            out.rows.sort_by_key(|r| {
                r.pane().and_then(|p| {
                    let ClientNavigatorTarget::Workspace {
                        endpoint_id,
                        workspace_id,
                    } = &p.workspace.target
                    else {
                        return None;
                    };
                    let (machine, at) = match order.get(&(endpoint_id, workspace_id.as_str())) {
                        Some(&(machine, at)) => (machine, at + 1),
                        None => (endpoints.iter().position(|e| e.endpoint_id == *endpoint_id)?, 0),
                    };
                    // Without a heading they come first, or they would stand below another one.
                    Some((machine, if p.chip.is_some() { 0 } else { at }))
                })
            });
        }
        if scoped {
            out.scoped_summary = Some((
                out.agents,
                out.rows
                    .iter()
                    .filter_map(|row| match row {
                        RosterEntry::Agent(_, _, status, ..) => Some(*status),
                        _ => None,
                    })
                    .max_by_key(|s| status_priority(*s))
                    .unwrap_or(AgentStatus::Unknown),
            ));
        }
        // Priority applies within each endpoint unless that endpoint provided its own order.
        if flat {
            out.rows.sort_by_key(|row| {
                std::cmp::Reverse(row.pane().map_or(0, |pane| pane.urgency))
            });
        }
        if online {
            if out.agents == 0 {
                out.rows.push(RosterEntry::Empty("No agents"));
            }
            out.rows.push(RosterEntry::Terminals);
            out.terminals = terminals.len();
            let machine = |row: &RosterEntry| {
                let id = row.pane().map(|pane| pane.id.target.endpoint());
                endpoints.iter().position(|e| Some(&e.endpoint_id) == id)
            };
            terminals.sort_by_key(|row| {
                (machine(row), row.pane().is_some_and(|pane| pane.chip.is_none()))
            });
            if terminals.is_empty() {
                out.rows.push(RosterEntry::Empty("No terminals"));
            }
            out.rows.extend(terminals);
            out.add_background(endpoints, tree, focus, |e: &ClientShellEndpoint, ws: Option<&str>| {
                !scoped || ws.is_some_and(|ws| in_scope(&e.endpoint_id, ws))
            });
        }
        out.heights = out.rows.iter().map(|row| row.height(&[])).collect();
        out
    }
    /// The agents without a pane that no agent in the list started.
    fn add_background(
        &mut self,
        endpoints: &[ClientShellEndpoint],
        tree: &Tree,
        focus: Option<&FocusPane>,
        in_scope: impl Fn(&ClientShellEndpoint, Option<&str>) -> bool,
    ) {
            let mut detached = Vec::new();
            for e in endpoints {
                if e.status != ClientEndpointStatus::Online {
                    continue;
                }
                let Some(facts) = e.facts.as_deref() else {
                    continue;
                };
                for agent in &facts.detached_agents {
                    if !in_scope(e, agent.origin_workspace_id.as_deref()) {
                        continue;
                    }
                    detached.push(RosterEntry::DetachedAgent {
                        id: TreeId::detached_agent(e, &agent.terminal_id),
                        terminal_id: agent.terminal_id.clone(),
                        label: detached_agent_label(agent).into(),
                        cli: detached_cli_kind(agent),
                        status: parse_detached_status(&agent.agent_status),
                        age: tree.age(&e.endpoint_id, &agent.terminal_id),
                        workspace: detached_workspace(e, agent).into(),
                    });
                    let Some(s) = e.snapshot.as_deref() else { continue };
                    for (below, a, _) in families::started_by(s, Some(facts), &agent.terminal_id) {
                        let id = TreeId::agent(e, a);
                        let entry = RosterPane {
                            below,
                            urgency: 0,
                            in_background: true,
                            focused: focus.is_some_and(|f| f.id == id),
                            id,
                            workspace: TreeId::new(
                                e,
                                ClientNavigatorTarget::Workspace {
                                    endpoint_id: e.endpoint_id.clone(),
                                    // It has no header of a workspace above it.
                                    workspace_id: String::new(),
                                },
                            ),
                            label: full_name(Some(facts), a).into(),
                            prefix: String::new(),
                            place: String::new(),
                            ink: None,
                            chip: None,
                            from: String::new(),
                            away: None,
                        };
                        detached.push(RosterEntry::Agent(
                            entry,
                            cli_kind(a),
                            a.agent_status,
                            tree.age(&e.endpoint_id, &a.pane_id),
                        ));
                    }
                }
            }
            if !detached.is_empty() {
                self.detached_agents = detached.len();
                self.rows.push(RosterEntry::DetachedHeader);
                self.rows.extend(detached);
            }
    }

    /// The row of an agent that somebody on another machine started, below its own machine.
    fn far_helper(
        &self,
        endpoints: &[ClientShellEndpoint],
        (spaces, inks): (&Spaces, &HashMap<(usize, &str), usize>),
        (helpers, at): (&[FarHelper<'_>], usize),
        (tree, now): (&Tree, Instant),
        focus: Option<&FocusPane>,
    ) -> Option<RosterEntry> {
        let helper = &helpers[at];
        let (e, a) = (&endpoints[helper.endpoint], helper.agent);
        let id = TreeId::agent(e, a);
        let space = spaces::space_of_helper(spaces, endpoints, helpers, &helper.starter);
        let ink = space.and_then(|space| {
            let first = space.parts.first()?;
            inks.get(&(first.endpoint, first.workspace.as_str())).copied()
        });
        let starter = helper.starter.as_ref().and_then(|starter| spaces::starter_name(endpoints, starter));
        let facts = e.facts.as_deref();
        let entry = RosterPane {
            below: 0,
            urgency: status_priority(a.agent_status),
            in_background: false,
            focused: focus.is_some_and(|f| f.id == id),
            id,
            workspace: TreeId::new(
                e,
                ClientNavigatorTarget::Workspace {
                    endpoint_id: e.endpoint_id.clone(),
                    workspace_id: String::new(),
                },
            ),
            label: short_name(facts, a).into(),
            prefix: String::new(),
            place: String::new(),
            ink,
            chip: space.map(|space| Chip::Space { name: space.name.clone(), ink }),
            from: starter.map_or_else(|| helper.no_starter().into(), |name| format!("from {name}")),
            away: spaces::away(e, now),
        };
        Some(RosterEntry::Agent(entry, cli_kind(a), a.agent_status, tree.age(&e.endpoint_id, &a.pane_id)))
    }
    pub(super) fn add_fold_controls(
        &mut self,
        management: &[TreeRow],
        heights: &[u16],
        in_scope: impl Fn(&ClientEndpointId, &str) -> bool,
        has_part: impl Fn(&ClientEndpointId) -> bool,
        scoped_group: Option<&str>,
        scoped: bool,
        collapsed: &HashSet<TreeId>,
    ) {
        let in_view = |row: &TreeRow| !scoped || has_part(row.id.target.endpoint());
        let is_machine = |row: &TreeRow| matches!(row.kind, RowKind::Machine { .. });
        let machines: Vec<_> = management.iter().filter(|row| is_machine(row)).collect();
        // A computer on its own that is offline keeps its row, which says so.
        self.federated = machines.len() > 1 || machines.iter().any(|row| row.folded.is_some());
        let mut folded_machines = HashSet::new();
        let mut controls = Vec::new();
        // Folded headers have no entry below them, so they lead their machine's agents.
        let mut folded = BTreeMap::<usize, Vec<RosterEntry>>::new();
        let mut machine = 0;
        for (i, r) in management.iter().enumerate().filter(|(_, r)| in_view(r)) {
            match &r.kind {
                RowKind::Machine { .. } => {
                    machine = i;
                    if r.folded == Some(true) {
                        folded_machines.insert(r.id.target.endpoint());
                        folded.entry(machine).or_default();
                    }
                    if !self.federated && (!scoped || r.folded != Some(false)) {
                        controls.push(RosterEntry::Management(i));
                    }
                }
                RowKind::Workspace { group, .. } if r.folded == Some(true) => {
                    if let ClientNavigatorTarget::Workspace { workspace_id, .. } = &r.id.target {
                        if !scoped
                            || in_scope(r.id.target.endpoint(), workspace_id)
                            || (group.is_some() && group.as_deref() == scoped_group)
                        {
                            folded.entry(machine).or_default().push(RosterEntry::Management(i));
                        }
                    }
                }
                _ => {}
            }
        }
        let workspace_rows: HashMap<_, _> = management
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row.kind, RowKind::Workspace { .. }))
            .map(|(index, row)| (&row.id, index))
            .collect();
        let hidden = |pane: &RosterPane| {
            folded_machines.contains(pane.id.target.endpoint())
                || collapsed.contains(&pane.workspace)
        };
        let rows = std::mem::take(&mut self.rows);
        // Decorate runs after sorting: never regroup a priority/custom view.
        if self.federated {
            controls = self.title_machines(management, in_view, rows, folded, &workspace_rows, hidden);
            let listed: HashSet<_> = controls
                .iter()
                .filter_map(|row| match row {
                    RosterEntry::Title(title) => Some(title.machine),
                    _ => None,
                })
                .collect();
            let others: Vec<_> = (0..management.len())
                .filter(|i| {
                    let row = &management[*i];
                    is_machine(row) && in_view(row) && !listed.contains(i)
                })
                .collect();
            if !others.is_empty() {
                controls.push(RosterEntry::Machines(others));
            }
            if let Some(RosterEntry::Title(title)) = controls.first() {
                self.first_title = Some(*title);
                controls.remove(0);
            }
        } else {
            controls.extend(folded.into_values().flatten());
            let mut previous = None;
            for row in rows {
                if row.pane().is_some_and(hidden) {
                    continue;
                }
                lead_with_workspace(&mut controls, &mut previous, self.headed(&row), &workspace_rows);
                controls.push(row);
            }
        }
        self.rows = controls;
        // A section separator, never padding between two-line items.
        self.gaps = (0..self.rows.len())
            .map(|i| {
                u16::from(matches!(
                    self.rows.get(i + 1),
                    Some(RosterEntry::Terminals | RosterEntry::Title(_) | RosterEntry::Machines(_))
                ))
            })
            .collect();
        self.heights = self.rows.iter().map(|row| row.height(heights)).collect();
    }
    /// The entry, when its workspace has a heading.
    fn headed<'a>(&self, row: &'a RosterEntry) -> Option<&'a RosterPane> {
        let agent = matches!(row, RosterEntry::Agent(..));
        row.pane().filter(|pane| pane.chip.is_none() && !(self.flat && agent) && pane.from.is_empty())
    }
    /// Start both sections again for each machine, in the order of their entries.
    fn title_machines(
        &self,
        management: &[TreeRow],
        in_view: impl Fn(&TreeRow) -> bool,
        rows: Vec<RosterEntry>,
        mut folded: BTreeMap<usize, Vec<RosterEntry>>,
        workspace_rows: &HashMap<&TreeId, usize>,
        hidden: impl Fn(&RosterPane) -> bool,
    ) -> Vec<RosterEntry> {
        let machines: HashMap<_, _> = management
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row.kind, RowKind::Machine { .. }) && in_view(row))
            .map(|(index, row)| (row.id.target.endpoint(), index))
            .collect();
        let online = rows.iter().any(|row| matches!(row, RosterEntry::Terminals));
        // With one machine an empty section is named too. A folded one has one title.
        let lone = machines.values().next().copied().filter(|&i| {
            machines.len() == 1 && management[i].folded == Some(false)
        });
        let mut sections = [Vec::new(), Vec::new()];
        let mut background = Vec::new();
        for row in rows {
            match &row {
                RosterEntry::Agent(pane, ..) if pane.in_background => background.push(row),
                RosterEntry::Agent(..) => sections[0].push(row),
                RosterEntry::Terminal(..) => sections[1].push(row),
                RosterEntry::DetachedHeader | RosterEntry::DetachedAgent { .. } => {
                    background.push(row)
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for (terminals, entries) in [false, true].into_iter().zip(sections) {
            let empty = entries.is_empty();
            let mut counts = HashMap::<usize, usize>::new();
            for pane in entries.iter().filter_map(RosterEntry::pane) {
                if let Some(&machine) = machines.get(pane.id.target.endpoint()) {
                    *counts.entry(machine).or_default() += 1;
                }
            }
            let title = |machine| {
                RosterEntry::Title(MachineTitle {
                    terminals,
                    machine,
                    count: counts.get(&machine).copied().unwrap_or(0),
                })
            };
            let machine_of = |pane: &RosterPane| machines.get(pane.id.target.endpoint()).copied();
            let shown: Vec<_> = entries
                .into_iter()
                .filter_map(|row| {
                    let machine = row.pane().filter(|pane| !hidden(pane)).map(machine_of)??;
                    Some((machine, row))
                })
                .collect();
            // Folded headers go with the first run of their machine. A machine without a
            // run keeps its place, unless the entries follow another order than machines.
            let mut waiting = std::mem::take(&mut folded);
            let mut alone = BTreeMap::new();
            for (machine, headers) in std::mem::take(&mut waiting) {
                if shown.iter().any(|(shown, _)| *shown == machine) {
                    waiting.insert(machine, headers);
                } else {
                    alone.insert(machine, headers);
                }
            }
            let ordered = shown.is_sorted_by_key(|(machine, _)| *machine);
            let (mut current, mut previous) = (None, None);
            for (machine, row) in shown {
                if current != Some(machine) {
                    if ordered {
                        let later = alone.split_off(&machine);
                        for (machine, headers) in std::mem::replace(&mut alone, later) {
                            out.push(title(machine));
                            out.extend(headers);
                        }
                    }
                    out.push(title(machine));
                    out.extend(waiting.remove(&machine).into_iter().flatten());
                    current = Some(machine);
                    previous = None;
                }
                lead_with_workspace(&mut out, &mut previous, self.headed(&row), workspace_rows);
                out.push(row);
            }
            for (machine, headers) in alone {
                out.push(title(machine));
                out.extend(headers);
            }
            if online && empty {
                let words = if terminals { "No terminals" } else { "No agents" };
                if let Some(machine) = lone {
                    // A folded workspace may have put the title there already.
                    let titled = |row: &RosterEntry| {
                        matches!(row, RosterEntry::Title(title) if title.terminals == terminals)
                    };
                    if !out.iter().any(titled) {
                        out.extend([title(machine), RosterEntry::Empty(words)]);
                    }
                } else if machines.len() == 1 {
                    // Folded: its one title answers for both sections.
                } else if terminals {
                    out.push(RosterEntry::Terminals);
                    out.push(RosterEntry::Empty(words));
                } else if out.is_empty() {
                    out.push(RosterEntry::Empty(words));
                }
            }
        }
        out.extend(background);
        out
    }

    /// The title of the section at the top of a list scrolled to `start`.
    pub(in crate::client::shell) fn title_at(&self, start: usize) -> Option<MachineTitle> {
        self.rows[..start.min(self.rows.len())]
            .iter()
            .rev()
            .find_map(|row| match row {
                RosterEntry::Title(title) => Some(*title),
                _ => None,
            })
            .or(self.first_title)
    }

    pub(in crate::client::shell) fn position(&self, id: &TreeId) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.pane().is_some_and(|p| &p.id == id))
    }
}

/// Put a workspace header before the first entry of each run of its entries.
fn lead_with_workspace(
    out: &mut Vec<RosterEntry>,
    previous: &mut Option<TreeId>,
    pane: Option<&RosterPane>,
    workspace_rows: &HashMap<&TreeId, usize>,
) {
    let workspace = pane.map(|pane| &pane.workspace);
    if previous.as_ref() != workspace {
        if let Some(&index) = workspace.and_then(|workspace| workspace_rows.get(workspace)) {
            out.push(RosterEntry::Management(index));
        }
        *previous = workspace.cloned();
    }
}
