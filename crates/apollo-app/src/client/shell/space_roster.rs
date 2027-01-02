//! The list by workspace: each one has its agents, with their helpers below them, then its
//! terminals, from every machine where it has a part. What runs on a machine that is away stays.

use super::*;
use aggregate_navigation::AggregateAgentRow;
use spaces::{away, Space};

pub(in crate::client::shell) struct BySpace<'a> {
    pub endpoints: &'a [ClientShellEndpoint],
    pub spaces: &'a Spaces,
    pub inks: &'a HashMap<(usize, &'a str), usize>,
    /// In the order of the list, without those that others on another machine started.
    pub agents: &'a [AggregateAgentRow<'a>],
    pub helpers: &'a [FarHelper<'a>],
    pub tree: &'a Tree,
    pub focus: Option<&'a FocusPane>,
    /// The machine whose tab is in front. The focus can be in a pane of another one.
    pub front: (&'a ClientEndpointId, Option<&'a ClientShellEndpoint>),
    /// Only this one is shown.
    pub only: Option<usize>,
    /// An order of its own, by a script or a plugin.
    pub has_own_order: bool,
    pub folded: &'a dyn Fn(&str) -> bool,
    pub now: Instant,
}

type Key = (usize, String);

/// An agent of any machine.
struct One<'a> {
    at: usize,
    agent: &'a crate::protocol::ClientShellAgent,
    starter: Option<Key>,
    recency: u64,
    /// Nobody in this window started it, as far as one can see.
    /// Why it stands below nobody, if it was started by somebody.
    orphan: Option<&'static str>,
}

impl BySpace<'_> {
    fn endpoint(&self, at: usize) -> &ClientShellEndpoint {
        &self.endpoints[at]
    }

    fn ink_of(&self, space: &Space) -> Option<usize> {
        let ink = |part: &spaces::Part| self.inks.get(&(part.endpoint, part.workspace.as_str())).copied();
        space.parts.iter().find_map(ink)
    }

    fn pane(&self, at: usize, id: TreeId, label: String, space: Option<&Space>) -> RosterPane {
        let e = self.endpoint(at);
        let workspace = id.parent.as_ref().map(|parent| parent.0.clone()).unwrap_or_default();
        RosterPane {
            below: 0,
            urgency: 0,
            in_background: false,
            workspace: TreeId::new(
                e,
                ClientNavigatorTarget::Workspace {
                    endpoint_id: e.endpoint_id.clone(),
                    workspace_id: workspace,
                },
            ),
            focused: self.focus.is_some_and(|focus| focus.id == id),
            id,
            label,
            prefix: String::new(),
            place: String::new(),
            ink: space.and_then(|space| self.ink_of(space)),
            chip: (!e.endpoint_id.is_local()).then_some(Chip::Machine(at)),
            from: String::new(),
            away: away(e, self.now),
        }
    }

    /// Every agent with its helpers directly below it, whichever machines they are on.
    fn families(&self, by_priority: bool) -> Vec<(One<'_>, u8, families::Rank)> {
        let mut all: Vec<One> = self
            .agents
            .iter()
            .filter(|row| !families::is_in_background(row.endpoint.facts, row.agent))
            .map(|row| {
                let at = row.endpoint.endpoint_index;
                let starter = families::starter_of(row.endpoint.facts, row.agent);
                One {
                    at,
                    agent: row.agent,
                    starter: starter.map(|starter| (at, starter.id.clone())),
                    recency: row.recency,
                    orphan: None,
                }
            })
            .collect();
        all.extend(self.helpers.iter().map(|helper| One {
            at: helper.endpoint,
            agent: helper.agent,
            starter: helper.starter.clone(),
            recency: helper.agent.state_change_seq,
            orphan: helper.starter.is_none().then(|| helper.no_starter()),
        }));
        // What is out of reach can't be answered, so it is not urgent.
        let status = |one: &One| match away(self.endpoint(one.at), self.now) {
            Some(_) => AgentStatus::Unknown,
            None => one.agent.agent_status,
        };
        let members: Vec<_> = all
            .iter()
            .map(|one| families::Member {
                id: (one.at, one.agent.pane_id.clone()),
                starter: one.starter.clone(),
                status: status(one),
                recency: one.recency,
            })
            .collect();
        let places = families::places(&members);
        let mut rows: Vec<_> = all.into_iter().zip(places).map(|(one, (depth, rank))| (one, depth, rank)).collect();
        if by_priority {
            rows.sort_by_key(|(_, _, rank)| std::cmp::Reverse(*rank));
        }
        families::gather(rows, |(one, _, _)| ((one.at, one.agent.pane_id.clone()), one.starter.clone()))
    }

    fn agent(&self, one: &One<'_>, depth: u8, space: Option<&Space>) -> RosterEntry {
        let e = self.endpoint(one.at);
        let label = short_name(e.facts.as_deref(), one.agent).to_owned();
        let mut pane = self.pane(one.at, TreeId::agent(e, one.agent), label, space);
        pane.below = depth;
        if let Some(why) = one.orphan {
            pane.from = why.into();
        }
        let age = self.tree.age(&e.endpoint_id, &one.agent.pane_id);
        RosterEntry::Agent(pane, cli_kind(one.agent), one.agent.agent_status, age)
    }

    fn terminals(&self, space: &Space) -> Vec<RosterEntry> {
        let mut out = Vec::new();
        for part in &space.parts {
            let e = self.endpoint(part.endpoint);
            let Some(s) = e.snapshot.as_deref() else { continue };
            let occupied = tree::no_terminals(e, s);
            let panes = s.panes.iter().filter(|pane| {
                let has_tab = |tab: &crate::protocol::ClientShellTab| {
                    tab.tab_id == pane.tab_id && tab.workspace_id == pane.workspace_id
                };
                pane.workspace_id == part.workspace
                    && !occupied.contains(pane.pane_id.as_str())
                    && s.tabs.iter().any(has_tab)
            });
            out.extend(panes.map(|pane| {
                let id = TreeId::pane(e, &pane.pane_id, &pane.workspace_id, &pane.tab_id, true);
                let row = self.pane(part.endpoint, id, terminal_name(e, pane), Some(space));
                RosterEntry::Terminal(row, TerminalDetail::from_endpoint(e, &pane.pane_id))
            }));
        }
        out
    }

    /// The heading stands for the part where the person is, else for the first one in reach.
    fn heading(&self, space: &Space, rows: &[RosterEntry]) -> TreeRow {
        let in_front = |part: &&spaces::Part| {
            let (machine, endpoint) = self.front;
            let snapshot = endpoint.and_then(|endpoint| endpoint.snapshot.as_deref());
            let workspace = snapshot.and_then(|snapshot| snapshot.focused_workspace_id.as_ref());
            *machine == self.endpoint(part.endpoint).endpoint_id && workspace == Some(&part.workspace)
        };
        let in_reach = |part: &&spaces::Part| {
            self.endpoint(part.endpoint).status == ClientEndpointStatus::Online
        };
        let mut parts = space.parts.iter();
        let front = parts.clone().find(in_front);
        // A menu works on the machine in front.
        let beside = |part: &&spaces::Part| *self.front.0 == self.endpoint(part.endpoint).endpoint_id;
        let part = front
            .or_else(|| parts.clone().find(beside))
            .or_else(|| parts.clone().find(in_reach))
            .or_else(|| parts.next());
        let part = part.cloned().unwrap_or(spaces::Part { endpoint: 0, workspace: String::new() });
        let e = self.endpoint(part.endpoint);
        let workspaces = e.snapshot.iter().flat_map(|snapshot| &snapshot.workspaces);
        let workspace = workspaces.clone().find(|one| one.workspace_id == part.workspace);
        let linked = workspace.and_then(|one| one.worktree.as_ref()).filter(|tree| tree.is_linked_worktree);
        let has_parent = linked.is_some_and(|linked| {
            workspaces.clone().any(|one| {
                let tree = one.worktree.as_ref();
                tree.is_some_and(|tree| tree.key == linked.key && !tree.is_linked_worktree)
            })
        });
        let (mut count, mut status) = (0, AgentStatus::Unknown);
        for row in rows {
            if let RosterEntry::Agent(pane, _, of, _) = row {
                count += 1;
                if pane.away.is_none() && status_priority(*of) > status_priority(status) {
                    status = *of;
                }
            }
        }
        TreeRow {
            id: TreeId::new(
                e,
                ClientNavigatorTarget::Workspace {
                    endpoint_id: e.endpoint_id.clone(),
                    workspace_id: part.workspace,
                },
            ),
            label: space.name.clone(),
            depth: 1,
            focused: front.is_some(),
            kind: RowKind::Workspace {
                group: None,
                indented: has_parent,
                count,
                git: workspace.map(|one| git_text(one, &space.name)).unwrap_or_default(),
            },
            status,
            folded: Some((self.folded)(&space.key)),
            workspace_ink: self.ink_of(space),
        }
    }
}

impl Roster {
    pub(in crate::client::shell) fn by_space(of: &BySpace<'_>) -> Self {
        let is_flat = of.tree.sort == Some(AgentPanelSortConfig::Priority) && !of.has_own_order;
        let mut out = Self { flat: is_flat, federated: false, ..Self::default() };
        let mut headings = Vec::new();
        let count = of.spaces.all.len();
        let mut agents: Vec<Vec<RosterEntry>> = (0..count).map(|_| Vec::new()).collect();
        let (mut flat, mut without) = (Vec::new(), Vec::new());
        let mut home = None;
        for (one, depth, rank) in of.families(is_flat) {
            // A helper is where the one is that started it, whatever its own machine says.
            if depth == 0 || one.starter.is_none() {
                home = of.spaces.position(one.at, &one.agent.workspace_id);
            }
            let space = home.map(|at| &of.spaces.all[at]);
            let mut entry = of.agent(&one, if one.orphan.is_some() { 0 } else { depth }, space);
            match home {
                Some(at) if of.only.is_none_or(|only| only == at) => {
                    if is_flat {
                        if let RosterEntry::Agent(pane, ..) = &mut entry {
                            pane.urgency = rank.0;
                            // The second line has the chip, and the starter says it for a helper.
                            if depth == 0 {
                                pane.prefix.clone_from(&of.spaces.all[at].name);
                            }
                        }
                        flat.push(entry);
                    } else {
                        agents[at].push(entry);
                    }
                    out.agents += 1;
                }
                None if of.only.is_none() => without.push(entry),
                _ => {}
            }
        }
        out.rows.append(&mut flat);
        let mut terminals: Vec<_> = of.spaces.all.iter().map(|space| of.terminals(space)).collect();
        if let Some(only) = of.only {
            for (at, rows) in terminals.iter_mut().enumerate() {
                if at != only {
                    rows.clear();
                }
            }
        }
        out.terminals = terminals.iter().map(Vec::len).sum();
        if is_flat && out.terminals > 0 {
            out.rows.push(RosterEntry::Terminals);
        }
        for (space, (agents, terminals)) in of.spaces.all.iter().zip(agents.into_iter().zip(terminals)) {
            if agents.is_empty() && terminals.is_empty() {
                continue;
            }
            let rows: Vec<_> = agents.into_iter().chain(terminals).collect();
            let heading = of.heading(space, &rows);
            let is_folded = heading.folded == Some(true);
            out.rows.push(RosterEntry::Space(headings.len()));
            headings.push(heading);
            if !is_folded {
                out.rows.extend(rows);
            }
        }
        if out.rows.is_empty() {
            out.rows.push(RosterEntry::Empty("No agents"));
        }
        let only = of.only.map(|only| &of.spaces.all[only]);
        out.add_background(
            of.endpoints,
            of.tree,
            of.focus,
            |_| true,
            |e, workspace| {
                only.is_none_or(|only| {
                    only.parts.iter().any(|part| {
                        of.endpoint(part.endpoint).endpoint_id == e.endpoint_id
                            && Some(part.workspace.as_str()) == workspace
                    })
                })
            },
        );
        if !without.is_empty() {
            if out.detached_agents == 0 {
                out.rows.push(RosterEntry::DetachedHeader);
            }
            out.detached_agents += without.len();
            out.rows.extend(without);
        }
        out.spaces = Some(headings);
        out
    }

    /// The last row names the other machines. These are their rows in the workspaces view.
    pub(in crate::client::shell) fn add_machines(&mut self, machines: Vec<usize>) {
        let out = self;
        if !machines.is_empty() {
            out.rows.push(RosterEntry::Machines(machines));
        }
        out.gaps = (0..out.rows.len())
            .map(|i| {
                u16::from(matches!(
                    out.rows.get(i + 1),
                    Some(
                        RosterEntry::Terminals
                            | RosterEntry::Space(_)
                            | RosterEntry::DetachedHeader
                            | RosterEntry::Machines(_)
                    )
                ) && !matches!(out.rows[i], RosterEntry::Terminals))
            })
            .collect();
        out.heights = out.rows.iter().map(|row| row.height(&[])).collect();
    }
}
