//! Flat notebook projection; the workspace management tree has independent fold state.
use super::*;

pub(in crate::client::shell) struct RosterPane {
    pub id: TreeId,
    pub workspace: TreeId,
    pub label: String,
    pub workspace_label: String,
    pub ink: usize,
    /// Item-layer color slot within its workspace.
    pub item_ink: Option<usize>,
    pub focused: bool,
}

pub(in crate::client::shell) enum RosterEntry {
    Agent(
        RosterPane,
        Option<crate::detect::Agent>,
        AgentStatus,
        String,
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
        detail: String,
        workspace: String,
    },
    Empty(&'static str),
    Management(usize),
}
impl RosterEntry {
    pub(in crate::client::shell) fn pane(&self) -> Option<&RosterPane> {
        match self {
            Self::Agent(p, ..) | Self::Terminal(p, ..) => Some(p),
            _ => None,
        }
    }
}
#[derive(Default)]
pub(in crate::client::shell) struct Roster {
    pub rows: Vec<RosterEntry>,
    pub heights: Vec<u16>,
    pub gaps: Vec<u16>,
    pub agents: usize,
    pub terminals: usize,
    pub detached_agents: usize,
    pub scoped_summary: Option<(usize, AgentStatus)>,
}
// Assign identity colors before filtering or folding either presentation.
// Endpoint indices qualify workspace IDs that can repeat on different servers.
pub(super) fn workspace_inks<'a>(
    endpoints: &'a [ClientShellEndpoint],
    memory: &super::sidebar_memory::SidebarMemory,
) -> HashMap<(usize, &'a str), usize> {
    let mut inks = HashMap::new();
    for (index, endpoint) in endpoints.iter().enumerate() {
        if endpoint.status != ClientEndpointStatus::Online {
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

/// Item color slots for grouped agents and plain terminals, keyed by endpoint and pane.
/// Persisted slots keep item colors stable across reorders and restarts.
pub(super) fn item_slots(
    endpoints: &[ClientShellEndpoint],
    memory: &super::sidebar_memory::SidebarMemory,
) -> HashMap<(ClientEndpointId, String), usize> {
    let mut slots = HashMap::new();
    for e in endpoints {
        let Some(s) = e
            .snapshot
            .as_deref()
            .filter(|_| e.status == ClientEndpointStatus::Online)
        else {
            continue;
        };
        let storage_key = e.endpoint_id.storage_key();
        let tabs: HashMap<_, _> = s
            .tabs
            .iter()
            .map(|t| (t.tab_id.as_str(), t.workspace_id.as_str()))
            .collect();
        let occupied: HashSet<_> = s.agents.iter().map(|a| a.pane_id.as_str()).collect();
        let agents = s
            .agents
            .iter()
            .map(|a| (a.workspace_id.as_str(), a.pane_id.as_str()));
        let plain = s
            .panes
            .iter()
            .filter(|p| {
                !occupied.contains(p.pane_id.as_str())
                    && tabs.get(p.tab_id.as_str()) == Some(&p.workspace_id.as_str())
            })
            .map(|p| (p.workspace_id.as_str(), p.pane_id.as_str()));
        let mut positions = HashMap::<&str, usize>::new();
        for (workspace, pane) in agents.chain(plain) {
            let position = positions.entry(workspace).or_default();
            let slot = memory
                .item_ink(&storage_key, pane)
                .unwrap_or_else(|| item_slot(*position));
            slots
                .entry((e.endpoint_id.clone(), pane.to_owned()))
                .or_insert(slot);
            *position += 1;
        }
    }
    slots
}

fn item_slot(position: usize) -> usize {
    position % 4
}

impl Roster {
    pub(super) fn project(
        endpoints: &[ClientShellEndpoint],
        inks: &HashMap<(usize, &str), usize>,
        items: &HashMap<(ClientEndpointId, String), usize>,
        agents: &[aggregate_navigation::AggregateAgentRow<'_>],
        tree: &Tree,
        focus: Option<&FocusPane>,
        in_scope: impl Fn(&ClientEndpointId, &str) -> bool,
        active: &ClientEndpointId,
        scoped: bool,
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
            focused: focus.is_some_and(|f| f.id == id),
            item_ink: match &id.target {
                ClientNavigatorTarget::Pane {
                    endpoint_id,
                    pane_id,
                } => items.get(&(endpoint_id.clone(), pane_id.clone())).copied(),
                _ => None,
            },
            id,
            workspace: TreeId::new(
                e,
                ClientNavigatorTarget::Workspace {
                    endpoint_id: e.endpoint_id.clone(),
                    workspace_id: ws.workspace_id.clone(),
                },
            ),
            ink,
            label,
            workspace_label: ws.label.clone(),
        };
        let mut online = false;
        for (i, e) in endpoints.iter().enumerate() {
            let Some(s) = e
                .snapshot
                .as_deref()
                .filter(|_| e.status == ClientEndpointStatus::Online)
            else {
                continue;
            };
            for ws in &s.workspaces {
                let key = (i, ws.workspace_id.as_str());
                if let Some(&ink) = inks.get(&key) {
                    workspaces.insert(key, (ws, ink));
                }
            }
            if scoped && &e.endpoint_id != active {
                continue;
            }
            online = true;
            for tab in &s.tabs {
                tabs.insert((i, tab.tab_id.as_str()), tab);
            }
            let occupied: HashSet<_> = s.agents.iter().map(|a| a.pane_id.as_str()).collect();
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
                terminals.push(RosterEntry::Terminal(
                    pane(e, id, ws, terminal_name(p), ink),
                    TerminalDetail::from_endpoint(e, &p.pane_id),
                ));
            }
        }
        for row in agents {
            let i = row.endpoint.endpoint_index;
            let a = row.agent;
            let e = &endpoints[i];
            if row.endpoint.stale() || !in_scope(&e.endpoint_id, &a.workspace_id) {
                continue;
            }
            let Some(&(ws, ink)) = workspaces.get(&(i, a.workspace_id.as_str())) else {
                continue;
            };
            let detail = agent_detail(e, a);
            out.rows.push(RosterEntry::Agent(
                pane(e, TreeId::agent(e, a), ws, agent_label(a).into(), ink),
                cli_kind(a),
                a.agent_status,
                detail.into(),
                tree.age(&e.endpoint_id, &a.pane_id),
            ));
            out.agents += 1;
        }
        let explicit_sort = matches!(aggregate_navigation::active_agent_view(endpoints.iter().find(|e| &e.endpoint_id==active)),Some(Ok(Some(view))) if !view.sort.is_empty());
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
                    order.get(&(endpoint_id, workspace_id.as_str())).copied()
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
        if tree.sort == Some(AgentPanelSortConfig::Priority)
            && !agents
                .iter()
                .any(|r| r.endpoint.snapshot.agent_view_label.is_some())
            && !explicit_sort
        {
            out.rows.sort_by_key(|row| {
                if let RosterEntry::Agent(_, _, status, ..) = row {
                    std::cmp::Reverse(status_priority(*status))
                } else {
                    std::cmp::Reverse(0)
                }
            });
        }
        if online {
            if out.agents == 0 {
                out.rows.push(RosterEntry::Empty("No agents"));
            }
            out.rows.push(RosterEntry::Terminals);
            out.terminals = terminals.len();
            if terminals.is_empty() {
                out.rows.push(RosterEntry::Empty("No terminals"));
            }
            out.rows.extend(terminals);
            let mut detached = Vec::new();
            for e in endpoints {
                if e.status != ClientEndpointStatus::Online {
                    continue;
                }
                if scoped && &e.endpoint_id != active {
                    continue;
                }
                let Some(facts) = e.facts.as_deref() else {
                    continue;
                };
                for agent in &facts.detached_agents {
                    if scoped
                        && !agent
                            .origin_workspace_id
                            .as_deref()
                            .is_some_and(|ws_id| in_scope(&e.endpoint_id, ws_id))
                    {
                        continue;
                    }
                    detached.push(RosterEntry::DetachedAgent {
                        id: TreeId::detached_agent(e, &agent.terminal_id),
                        terminal_id: agent.terminal_id.clone(),
                        label: detached_agent_label(agent).into(),
                        cli: detached_cli_kind(agent),
                        status: parse_detached_status(&agent.agent_status),
                        detail: detached_detail(agent).into(),
                        workspace: detached_workspace(e, agent).into(),
                    });
                }
            }
            if !detached.is_empty() {
                out.detached_agents = detached.len();
                out.rows.push(RosterEntry::DetachedHeader);
                out.rows.extend(detached);
            }
        }
        out.heights = out
            .rows
            .iter()
            .map(|r| match r {
                RosterEntry::Agent(..) | RosterEntry::Terminal(..) => 2,
                RosterEntry::DetachedAgent { .. } => 3,
                _ => 1,
            })
            .collect();
        out
    }
    pub(super) fn add_fold_controls(
        &mut self,
        management: &[TreeRow],
        heights: &[u16],
        active: &ClientEndpointId,
        scope: Option<&str>,
        scoped_group: Option<&str>,
        scoped: bool,
        collapsed: &HashSet<TreeId>,
    ) {
        let mut folded_machines = HashSet::new();
        let mut controls = Vec::new();
        for (i, r) in management.iter().enumerate() {
            if scoped && r.id.target.endpoint() != active {
                continue;
            }
            match &r.kind {
                RowKind::Machine { .. } => {
                    if r.folded == Some(true) {
                        folded_machines.insert(r.id.target.endpoint());
                    }
                    if !scoped || r.folded != Some(false) {
                        controls.push(RosterEntry::Management(i));
                    }
                }
                RowKind::Workspace { group, .. } if r.folded == Some(true) => {
                    if let ClientNavigatorTarget::Workspace { workspace_id, .. } = &r.id.target {
                        if !scoped
                            || Some(workspace_id.as_str()) == scope
                            || (group.is_some() && group.as_deref() == scoped_group)
                        {
                            controls.push(RosterEntry::Management(i));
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
        let mut previous = None;
        for row in std::mem::take(&mut self.rows) {
            if let Some(pane) = row.pane() {
                if folded_machines.contains(pane.id.target.endpoint())
                    || collapsed.contains(&pane.workspace)
                {
                    continue;
                }
                // Decorate runs after sorting: never regroup a priority/custom view.
                if previous.as_ref() != Some(&pane.workspace) {
                    if let Some(&index) = workspace_rows.get(&pane.workspace) {
                        controls.push(RosterEntry::Management(index));
                    }
                    previous = Some(pane.workspace.clone());
                }
            } else {
                previous = None;
            }
            controls.push(row);
        }
        self.rows = controls;
        self.gaps = self.rows.iter().enumerate().map(|(i, row)| {
            u16::from(row.pane().zip(self.rows.get(i + 1).and_then(RosterEntry::pane))
                .is_some_and(|(a, b)| a.workspace == b.workspace))
        }).collect();
        self.heights = self
            .rows
            .iter()
            .map(|r| match r {
                RosterEntry::Agent(..) | RosterEntry::Terminal(..) => 2,
                RosterEntry::DetachedAgent { .. } => 3,
                RosterEntry::Management(i) => heights[*i],
                _ => 1,
            })
            .collect();
    }
    pub(in crate::client::shell) fn position(&self, id: &TreeId) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.pane().is_some_and(|p| &p.id == id))
    }
}
