//! Client-side projection shared by paint, hit testing, scrolling and preview.
use super::*;
use crate::{api::schema::AgentStatus, config::AgentPanelSortConfig};
use std::time::Instant;
use tree_age::{Age, Ages};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TreeId {
    pub(super) target: ClientNavigatorTarget,
    boot: Option<String>,
    pub(super) generation: Option<u64>,
    online: bool,
    // Pane IDs alone cannot distinguish a moved agent from its previously displayed row.
    parent: Option<Box<(String, String)>>,
}
impl TreeId {
    fn new(e: &ClientShellEndpoint, target: ClientNavigatorTarget) -> Self {
        Self {
            target,
            boot: e.snapshot.as_ref().map(|s| s.boot_id.clone()),
            generation: e.snapshot_generation,
            online: e.status == ClientEndpointStatus::Online,
            parent: None,
        }
    }
    fn agent(e: &ClientShellEndpoint, a: &crate::protocol::ClientShellAgent) -> Self {
        let mut id = Self::new(
            e,
            ClientNavigatorTarget::Pane {
                endpoint_id: e.endpoint_id.clone(),
                pane_id: a.pane_id.clone(),
            },
        );
        id.parent = Some(Box::new((a.workspace_id.clone(), a.tab_id.clone())));
        id
    }
    fn current_endpoint<'a>(&self, s: &'a ClientShellState) -> Option<&'a ClientShellEndpoint> {
        s.endpoints.iter().find(|e| {
            &e.endpoint_id == self.target.endpoint()
                && self.online == (e.status == ClientEndpointStatus::Online)
                && self.generation == e.snapshot_generation
                && self.boot.as_deref() == e.snapshot.as_ref().map(|s| s.boot_id.as_str())
        })
    }
    pub(super) fn removal_result_current(&self, shell: &ClientShellState, returned: &str) -> bool {
        let ClientNavigatorTarget::Workspace {
            endpoint_id,
            workspace_id,
        } = &self.target
        else {
            return false;
        };
        if workspace_id != returned
            || endpoint_id != &shell.active_endpoint_id
            || !self.online
            || self.generation.is_none()
        {
            return false;
        }
        // Zero copies is expected if the deletion snapshot beat its success reply.
        self.current_endpoint(shell)
            .and_then(|e| e.snapshot.as_deref())
            .is_some_and(|s| {
                s.workspaces
                    .iter()
                    .filter(|w| w.workspace_id == returned)
                    .nth(1)
                    .is_none()
            })
    }
    pub(super) fn current(&self, s: &ClientShellState) -> bool {
        let Some(endpoint) = self.current_endpoint(s) else {
            return false;
        };
        if matches!(self.target, ClientNavigatorTarget::Machine { .. }) {
            return true;
        }
        let Some(s) = endpoint
            .snapshot
            .as_deref()
            .filter(|_| self.online && self.generation.is_some())
        else {
            return false;
        };
        let workspace_unique =
            |id: &str| unique(s.workspaces.iter().filter(|w| w.workspace_id == id)).is_some();
        match &self.target {
            ClientNavigatorTarget::Workspace { workspace_id, .. } => workspace_unique(workspace_id),
            ClientNavigatorTarget::Pane { pane_id, .. } => {
                let Some((workspace, tab)) = self.parent.as_deref() else {
                    return false;
                };
                workspace_unique(workspace)
                    && unique(s.tabs.iter().filter(|t| t.tab_id == *tab))
                        .is_some_and(|t| t.workspace_id == *workspace)
                    && unique(s.agents.iter().filter(|a| a.pane_id == *pane_id))
                        .is_some_and(|a| a.workspace_id == *workspace && a.tab_id == *tab)
                    && unique(s.panes.iter().filter(|p| p.pane_id == *pane_id))
                        .is_some_and(|p| p.workspace_id == *workspace && p.tab_id == *tab)
            }
            ClientNavigatorTarget::Machine { .. } => true,
        }
    }
}

fn unique<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BranchGuide {
    Sibling,
    Last,
    Unattached,
}

pub(super) enum RowKind {
    Machine {
        index: usize,
        count: usize,
    },
    Workspace {
        group: Option<String>,
        indented: bool,
        count: usize,
        git: String,
    },
    Agent {
        guide: BranchGuide,
        cli: Option<crate::detect::Agent>,
        workspace: String,
        detail: String,
        age: Option<Age>,
    },
}
pub(super) struct TreeRow {
    pub(super) id: TreeId,
    pub(super) label: String,
    pub(super) depth: u16,
    pub(super) focused: bool,
    pub(super) kind: RowKind,
    pub(super) status: AgentStatus,
    pub(super) folded: Option<bool>,
}
pub(super) struct FocusPane {
    pub id: Option<TreeId>,
    pub name: String,
    pub task: String,
    pub workspace_label: String,
    pub cli: Option<crate::detect::Agent>,
    pub workspace: TreeId,
    pub status: Option<AgentStatus>,
    pub age: Option<Age>,
}

impl FocusPane {
    fn from_endpoint(endpoint: &ClientShellEndpoint, tree: &Tree) -> Option<Self> {
        if endpoint.status != ClientEndpointStatus::Online {
            return None;
        }
        let s = endpoint.snapshot.as_deref()?;
        let pane_id = s.focused_pane_id.as_deref()?;
        let pane = unique(s.panes.iter().filter(|p| p.pane_id == pane_id))?;
        let tab = unique(s.tabs.iter().filter(|t| t.tab_id == pane.tab_id))?;
        let ws = unique(
            s.workspaces
                .iter()
                .filter(|w| w.workspace_id == pane.workspace_id),
        )?;
        if tab.workspace_id != ws.workspace_id
            || s.focused_workspace_id.as_deref() != Some(&ws.workspace_id)
            || s.focused_tab_id.as_deref() != Some(&tab.tab_id)
        {
            return None;
        }
        let mut agents = s.agents.iter().filter(|a| a.pane_id == pane_id);
        let agent = agents.next();
        if agents.next().is_some()
            || agent.is_some_and(|a| a.tab_id != tab.tab_id || a.workspace_id != ws.workspace_id)
        {
            return None;
        }
        let name = agent
            .map(agent_label)
            .unwrap_or_else(|| pane.label.as_deref().unwrap_or("Pane"));
        let detail = agent
            .and_then(|a| {
                [
                    a.terminal_title_stripped.as_deref(),
                    a.terminal_title.as_deref(),
                ]
                .into_iter()
                .flatten()
                .find(|v| !v.trim().is_empty())
            })
            .unwrap_or(&tab.label);
        Some(Self {
            id: agent.map(|a| TreeId::agent(endpoint, a)),
            name: name.into(),
            task: detail.into(),
            workspace_label: ws.label.clone(),
            cli: agent.and_then(cli_kind),
            workspace: TreeId::new(
                endpoint,
                ClientNavigatorTarget::Workspace {
                    endpoint_id: endpoint.endpoint_id.clone(),
                    workspace_id: ws.workspace_id.clone(),
                },
            ),
            status: agent.map(|a| a.agent_status),
            age: agent.and_then(|_| tree.age(&endpoint.endpoint_id, pane_id)),
        })
    }
}

fn cli_kind(a: &crate::protocol::ClientShellAgent) -> Option<crate::detect::Agent> {
    let label = a.agent.as_deref()?;
    crate::detect::parse_canonical_agent_label(label)
        .or_else(|| crate::detect::parse_agent_label(label))
}

fn agent_label(a: &crate::protocol::ClientShellAgent) -> &str {
    [
        a.name.as_deref(),
        a.display_agent.as_deref(),
        a.agent.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find(|v| !v.trim().is_empty())
    .unwrap_or("agent")
}

#[derive(Default)]
pub(super) struct Tree {
    pub(super) highlights: tree_render::TreeHighlights,
    pub(super) rows: Vec<TreeRow>,
    heights: Vec<u16>,
    compact_heights: Vec<u16>,
    pub focus: Option<FocusPane>,
    pub other_count: usize,
    pub workspace_only: bool,
    pub scoped_summary: Option<(usize, AgentStatus)>,
    pub index: Vec<usize>,
    index_heights: Vec<u16>,
    pub(super) index_preview: Option<TreeId>,
    pub(super) selected: Option<TreeId>,
    pub(super) retired_at: Option<usize>,
    pub(super) hover: Option<TreeId>,
    pub(super) dirty: bool,
    sort: Option<AgentPanelSortConfig>,
    pub(super) folded: HashSet<TreeId>,
    pub(super) times: HashMap<ClientEndpointId, Ages>,
    pub(super) deadline: Option<Instant>,
    #[cfg(test)]
    pub(super) rebuilds: usize,
}
impl Tree {
    pub(super) fn heights(&self, content_width: u16) -> &[u16] {
        if content_width < 24 {
            &self.compact_heights
        } else {
            &self.heights
        }
    }
    pub(super) fn view_heights(&self, width: u16, index: bool) -> &[u16] {
        if !index {
            return self.heights(width);
        }
        &self.index_heights
    }
    pub(super) fn age(&self, id: &ClientEndpointId, pane: &str) -> Option<Age> {
        self.times.get(id)?.get(pane)
    }
}
impl ClientShellState {
    pub(super) fn observe_tree_agents_at(
        &mut self,
        id: &ClientEndpointId,
        gen: Option<u64>,
        s: &ClientShellSnapshot,
        now: Instant,
    ) {
        if self.config.apollo_ui {
            self.tree
                .times
                .entry(id.clone())
                .or_default()
                .observe(gen, s, now);
        }
    }
    pub(crate) fn tick_tree_age(&mut self, now: Instant) -> bool {
        if self.tree.deadline.is_some_and(|d| now >= d) {
            self.tree.deadline = None;
            return true;
        }
        false
    }
    pub(super) fn project_tree(&mut self) {
        self.tree.highlights.refresh(&self.config.palette);
        if !self.tree.dirty && self.tree.sort == Some(self.config.agent_panel_sort) {
            return;
        }
        self.tree.sort = Some(self.config.agent_panel_sort);
        self.tree.dirty = false;
        #[cfg(test)]
        {
            self.tree.rebuilds += 1;
        }
        let active = self
            .endpoints
            .iter()
            .find(|e| e.endpoint_id == self.active_endpoint_id);
        let focus = active.and_then(|e| FocusPane::from_endpoint(e, &self.tree));
        let scope = active
            .filter(|_| self.tree.workspace_only)
            .filter(|e| e.status == ClientEndpointStatus::Online)
            .and_then(|e| {
                let s = e.snapshot.as_deref()?;
                let id = s.focused_workspace_id.as_deref()?;
                unique(s.workspaces.iter().filter(|w| w.workspace_id == id))
            });
        let workspace_only = self.tree.workspace_only;
        let in_scope = |endpoint: &ClientEndpointId, ws: &str| {
            !workspace_only
                || (endpoint == &self.active_endpoint_id
                    && scope.is_some_and(|w| w.workspace_id == ws))
        };
        let mut other_count = 0;
        let mut scoped_summary = (0, AgentStatus::Unknown);
        let view = aggregate_navigation::active_agent_view(active);
        let server_sorted = matches!(view,Some(Ok(Some(v))) if !v.sort.is_empty());
        let legacy = !matches!(view, Some(Ok(_)));
        let mut children = HashMap::new();
        let workspaces = self
            .endpoints
            .iter()
            .map(|e| {
                e.snapshot
                    .iter()
                    .flat_map(|s| s.workspaces.iter().map(|w| w.workspace_id.as_str()))
                    .collect::<HashSet<_>>()
            })
            .collect::<Vec<_>>();
        let mut machine_totals = vec![(0usize, AgentStatus::Unknown); self.endpoints.len()];
        let mut orphans = HashMap::<usize, Vec<_>>::new();
        // Request server order first. A local priority sort must not reorder a legacy
        // endpoint's explicit agent_order, nor move agents outside their workspace.
        for row in aggregate_navigation::aggregate_agent_rows(
            &self.endpoints,
            &self.active_endpoint_id,
            AgentPanelSortConfig::Spaces,
        ) {
            if row.endpoint.stale() {
                continue;
            }
            let is_focus = row.endpoint.endpoint_id == &self.active_endpoint_id
                && focus.as_ref().and_then(|p| p.id.as_ref()).is_some()
                && row.endpoint.snapshot.focused_pane_id.as_deref() == Some(&row.agent.pane_id);
            if in_scope(row.endpoint.endpoint_id, &row.agent.workspace_id) {
                other_count += usize::from(!is_focus);
                if workspace_only {
                    scoped_summary.0 += 1;
                    if status_priority(row.agent.agent_status) > status_priority(scoped_summary.1) {
                        scoped_summary.1 = row.agent.agent_status;
                    }
                }
            }
            let (count, highest) = &mut machine_totals[row.endpoint.endpoint_index];
            *count += 1;
            if status_priority(row.agent.agent_status) > status_priority(*highest) {
                *highest = row.agent.agent_status;
            }
            if !workspaces[row.endpoint.endpoint_index].contains(row.agent.workspace_id.as_str()) {
                orphans
                    .entry(row.endpoint.endpoint_index)
                    .or_default()
                    .push(row.agent);
                continue;
            }
            children
                .entry((row.endpoint.endpoint_index, row.agent.workspace_id.as_str()))
                .or_insert_with(Vec::new)
                .push(row);
        }
        if self.config.agent_panel_sort == AgentPanelSortConfig::Priority && !server_sorted {
            for ((i, _), bucket) in &mut children {
                if legacy
                    && self.endpoints[*i]
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| s.agent_view_label.is_some())
                {
                    continue;
                }
                bucket.sort_by_key(|r| {
                    (
                        std::cmp::Reverse(status_priority(r.agent.agent_status)),
                        std::cmp::Reverse(r.recency),
                    )
                });
            }
        }
        let empty = HashSet::new();
        let mut rows = Vec::new();
        let mut heights = Vec::new();
        let mut compact_heights = Vec::new();
        for (i, e) in self.endpoints.iter().enumerate() {
            let id = &e.endpoint_id;
            let active = id == &self.active_endpoint_id;
            let header = self.endpoints.len() > 1
                || orphans.contains_key(&i)
                || e.snapshot.is_none()
                || e.status != ClientEndpointStatus::Online;
            let machine_fold = self.collapsed_endpoints.contains(id);
            if header {
                let (count, highest) = machine_totals[i];
                rows.push(TreeRow {
                    id: TreeId::new(
                        e,
                        ClientNavigatorTarget::Machine {
                            endpoint_id: id.clone(),
                        },
                    ),
                    label: e.label.clone(),
                    depth: 0,
                    focused: active,
                    kind: RowKind::Machine { index: i, count },
                    status: highest,
                    folded: (e.status == ClientEndpointStatus::Online).then_some(machine_fold),
                });
                let lines =
                    if (machine_fold && e.status == ClientEndpointStatus::Online && count > 0)
                        || e.status == ClientEndpointStatus::Reconnecting
                    {
                        2
                    } else {
                        1
                    };
                heights.push(lines);
                compact_heights.push(lines);
            }
            let Some(s) = e
                .snapshot
                .as_deref()
                .filter(|_| e.status == ClientEndpointStatus::Online && !(header && machine_fold))
            else {
                continue;
            };
            // Preserve attention without attributing a malformed row to an unrelated workspace.
            for agent in orphans.remove(&i).unwrap_or_default() {
                rows.push(TreeRow {
                    id: TreeId::agent(e, agent),
                    label: agent
                        .name
                        .as_deref()
                        .or(agent.display_agent.as_deref())
                        .or(agent.agent.as_deref())
                        .unwrap_or("agent")
                        .into(),
                    depth: 1,
                    focused: false,
                    status: agent.agent_status,
                    folded: None,
                    kind: RowKind::Agent {
                        guide: BranchGuide::Unattached,
                        cli: cli_kind(agent),
                        workspace: "missing workspace".into(),
                        detail: "missing workspace".into(),
                        age: None,
                    },
                });
                heights.push(2);
                compact_heights.push(2);
            }
            let groups = self.collapsed_groups_for_endpoint(id).unwrap_or(&empty);
            let tabs = s
                .tabs
                .iter()
                .map(|t| (t.tab_id.as_str(), t.label.as_str()))
                .collect::<HashMap<_, _>>();
            let mut summaries = HashMap::<&str, (usize, AgentStatus)>::new();
            for w in &s.workspaces {
                if let Some(wt) = w.worktree.as_ref().filter(|t| t.is_linked_worktree) {
                    let summary = summaries
                        .entry(&wt.key)
                        .or_insert((0, AgentStatus::Unknown));
                    if let Some(agents) = children.get(&(i, w.workspace_id.as_str())) {
                        summary.0 += agents.len();
                        for row in agents {
                            let a = row.agent;
                            if status_priority(a.agent_status) > status_priority(summary.1) {
                                summary.1 = a.agent_status;
                            }
                        }
                    }
                }
            }
            for entry in render::workspace_entries(s, groups) {
                let w = &s.workspaces[entry.index];
                let depth = u16::from(header) + u16::from(entry.indented);
                let target = TreeId::new(
                    e,
                    ClientNavigatorTarget::Workspace {
                        endpoint_id: id.clone(),
                        workspace_id: w.workspace_id.clone(),
                    },
                );
                let group = w
                    .worktree
                    .as_ref()
                    .filter(|t| !t.is_linked_worktree && summaries.contains_key(t.key.as_str()))
                    .map(|t| t.key.clone());
                let parent_folded = entry.indented
                    && w.worktree
                        .as_ref()
                        .is_some_and(|wt| groups.contains(&wt.key));
                let fold = self.tree.folded.contains(&target)
                    || group.as_ref().is_some_and(|k| groups.contains(k));
                let agents = children
                    .remove(&(i, w.workspace_id.as_str()))
                    .unwrap_or_default();
                let (mut count, mut status) = group
                    .as_ref()
                    .and_then(|k| summaries.get(k.as_str()).copied())
                    .unwrap_or((0, AgentStatus::Unknown));
                count += agents.len();
                for row in &agents {
                    let a = row.agent;
                    if status_priority(a.agent_status) > status_priority(status) {
                        status = a.agent_status;
                    }
                }
                let label = if entry.indented && !w.custom_label {
                    w.branch
                        .as_deref()
                        .map(|b| b.strip_prefix("worktree/").unwrap_or(b))
                        .unwrap_or(&w.label)
                } else {
                    &w.label
                };
                let mut git = w
                    .branch
                    .as_deref()
                    .filter(|branch| {
                        !branch.is_empty()
                            && *branch != label
                            && branch.strip_prefix("worktree/") != Some(label)
                    })
                    .unwrap_or_default()
                    .to_owned();
                if let Some((ahead, behind)) = w.git_ahead_behind {
                    use std::fmt::Write as _;
                    if ahead > 0 {
                        let _ = write!(git, " ↑{ahead}");
                    }
                    if behind > 0 {
                        let _ = write!(git, " ↓{behind}");
                    }
                }
                rows.push(TreeRow {
                    id: target,
                    label: label.into(),
                    depth,
                    focused: active && w.focused,
                    folded: (!parent_folded && (count > 0 || group.is_some())).then_some(fold),
                    kind: RowKind::Workspace {
                        group,
                        indented: entry.indented,
                        count,
                        git,
                    },
                    status,
                });
                heights.push(1);
                compact_heights.push(1);
                if fold || parent_folded {
                    continue;
                }
                let child_count = agents.len();
                for (child, row) in agents.into_iter().enumerate() {
                    let a = row.agent;
                    let name = agent_label(a);
                    let detail = [
                        a.terminal_title_stripped.as_deref(),
                        a.terminal_title.as_deref(),
                        tabs.get(a.tab_id.as_str()).copied(),
                    ]
                    .into_iter()
                    .flatten()
                    .find(|v| !v.trim().is_empty())
                    .unwrap_or("");
                    rows.push(TreeRow {
                        id: TreeId::agent(e, a),
                        label: name.into(),
                        depth: depth + 1,
                        focused: active && a.focused,
                        status: a.agent_status,
                        folded: None,
                        kind: RowKind::Agent {
                            cli: cli_kind(a),
                            guide: if child + 1 == child_count {
                                BranchGuide::Last
                            } else {
                                BranchGuide::Sibling
                            },
                            workspace: label.into(),
                            detail: detail.into(),
                            age: self.tree.age(id, &a.pane_id),
                        },
                    });
                    heights.push(2);
                    compact_heights.push(1);
                }
            }
        }
        let scoped_group = scope
            .and_then(|w| w.worktree.as_ref())
            .filter(|wt| wt.is_linked_worktree)
            .map(|wt| wt.key.clone());
        let scope = scope.map(|w| w.workspace_id.clone());
        if self.tree_selecting() && self.tree.retired_at.is_none() {
            if let Some(id) = &self.tree.selected {
                if !rows.iter().any(|r| &r.id == id) {
                    self.tree.retired_at =
                        self.tree.rows.iter().position(|r| &r.id == id).or(Some(0));
                    self.receive_endpoint_unavailable("Selected tree row is no longer available. Use Up or Down to select another row.".into());
                }
            }
        }
        self.tree.focus = focus;
        self.tree.other_count = other_count;
        self.tree.index.clear();
        self.tree.index_heights.clear();
        self.tree.scoped_summary = workspace_only.then_some(scoped_summary);
        for (i, row) in rows.iter().enumerate() {
            if self.tree.focus.as_ref().and_then(|f| f.id.as_ref()) == Some(&row.id) {
                continue;
            }
            if matches!(row.kind, RowKind::Workspace { .. }) && row.folded != Some(true) {
                continue;
            }
            if workspace_only {
                let relevant = match &row.id.target {
                    ClientNavigatorTarget::Machine { .. } => row.folded != Some(false),
                    ClientNavigatorTarget::Workspace { workspace_id, .. } => {
                        Some(workspace_id) == scope.as_ref()
                            || matches!(&row.kind, RowKind::Workspace { group: Some(key), .. } if Some(key) == scoped_group.as_ref())
                    }
                    ClientNavigatorTarget::Pane { .. } => row
                        .id
                        .parent
                        .as_ref()
                        .is_some_and(|p| Some(&p.0) == scope.as_ref()),
                };
                if row.id.target.endpoint() != &self.active_endpoint_id || !relevant {
                    continue;
                }
            }
            self.tree.index.push(i);
            self.tree
                .index_heights
                .push(if matches!(row.kind, RowKind::Agent { .. }) {
                    3
                } else {
                    heights[i]
                });
        }
        if self
            .tree
            .index_preview
            .as_ref()
            .is_some_and(|id| !self.tree.index.iter().any(|&i| &rows[i].id == id))
        {
            self.tree.index_preview = None;
        }
        self.tree.rows = rows;
        self.tree.heights = heights;
        self.tree.compact_heights = compact_heights;
        if self.tree.selected.is_some() {
            self.reveal_navigation_workspace = true;
        }
    }
}
