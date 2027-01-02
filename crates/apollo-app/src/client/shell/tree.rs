//! Client-side projection shared by paint, hit testing, scrolling and preview.
use super::*;
use crate::{api::schema::AgentStatus, config::AgentPanelSortConfig};
use std::time::Instant;
use tree_age::{Age, Ages};

/// The folds of the list by workspace are kept apart from those of each machine.
pub(super) const BY_SPACE: &str = "by workspace";

#[path = "roster.rs"]
mod roster;
pub(super) use roster::by_space::BySpace;
pub(super) use roster::{Chip, MachineTitle, Roster, RosterEntry, RosterPane};
#[path = "pane_details.rs"]
pub(super) mod pane_details;
pub(super) use pane_details::TerminalDetail;
use pane_details::detached_workspace;
pub(in crate::client::shell) use pane_details::terminal_name;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TreeId {
    pub(super) target: ClientNavigatorTarget,
    boot: Option<String>,
    pub(super) generation: Option<u64>,
    online: bool,
    plain: bool,
    pub(super) detached: bool,
    // Pane IDs alone cannot distinguish a moved agent from its previously displayed row.
    parent: Option<Box<(String, String)>>,
}
impl TreeId {
    pub(super) fn new(e: &ClientShellEndpoint, target: ClientNavigatorTarget) -> Self {
        Self {
            target,
            boot: e.snapshot.as_ref().map(|s| s.boot_id.clone()),
            generation: e.snapshot_generation,
            online: e.status == ClientEndpointStatus::Online,
            parent: None,
            plain: false,
            detached: false,
        }
    }
    pub(super) fn detached_agent(e: &ClientShellEndpoint, terminal_id: &str) -> Self {
        let mut id = Self::new(
            e,
            ClientNavigatorTarget::Pane {
                endpoint_id: e.endpoint_id.clone(),
                pane_id: terminal_id.into(),
            },
        );
        id.detached = true;
        id
    }
    fn agent(e: &ClientShellEndpoint, a: &crate::protocol::ClientShellAgent) -> Self {
        Self::pane(e, &a.pane_id, &a.workspace_id, &a.tab_id, false)
    }
    fn pane(e: &ClientShellEndpoint, pane: &str, workspace: &str, tab: &str, plain: bool) -> Self {
        let mut id = Self::new(
            e,
            ClientNavigatorTarget::Pane {
                endpoint_id: e.endpoint_id.clone(),
                pane_id: pane.into(),
            },
        );
        id.parent = Some(Box::new((workspace.into(), tab.into())));
        id.plain = plain;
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
    pub(super) fn attached_agent(&self) -> bool {
        self.parent.is_some() && !self.plain && !self.detached
    }

    pub(super) fn current(&self, s: &ClientShellState) -> bool {
        let Some(endpoint) = self.current_endpoint(s) else {
            return false;
        };
        if matches!(self.target, ClientNavigatorTarget::Machine { .. }) {
            return true;
        }
        if self.detached {
            let ClientNavigatorTarget::Pane {
                pane_id: terminal_id,
                ..
            } = &self.target
            else {
                return false;
            };
            return self.online
                && self.generation.is_some()
                && endpoint.facts.as_deref().is_some_and(|facts| {
                    facts
                        .detached_agents
                        .iter()
                        .any(|agent| agent.terminal_id == *terminal_id)
                });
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
                let mut agents = s.agents.iter().filter(|a| a.pane_id == *pane_id);
                if tab.is_empty() {
                    let mut far = endpoint.facts.iter().flat_map(|facts| &facts.from_far);
                    if far.any(|far| far.agent.pane_id == *pane_id) {
                        return true;
                    }
                    return unique(agents)
                        .is_some_and(|a| !a.has_pane() && a.workspace_id == *workspace);
                }
                let same_kind = if self.plain {
                    agents.next().is_none()
                } else {
                    unique(agents).is_some_and(|a| a.workspace_id == *workspace && a.tab_id == *tab)
                };
                same_kind
                    && workspace_unique(workspace)
                    && unique(s.tabs.iter().filter(|t| t.tab_id == *tab))
                        .is_some_and(|t| t.workspace_id == *workspace)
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
        /// How far it is below an agent with a pane.
        below: u8,
        age: Option<Age>,
        cli: Option<crate::detect::Agent>,
        /// What the second line says besides the status.
        place: &'static str,
    },
    Terminal {
        detail: TerminalDetail,
    },
    DetachedAgent {
        terminal_id: String,
        age: Option<Age>,
        workspace: String,
        cli: Option<crate::detect::Agent>,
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
    pub(super) workspace_ink: Option<usize>,
}
pub(super) struct FocusPane {
    pub id: TreeId,
    pub name: String,
    pub workspace_label: String,
    pub workspace_ink: Option<usize>,
    pub cli: Option<crate::detect::Agent>,
    pub status: Option<AgentStatus>,
    pub age: Option<Age>,
    pub terminal: Option<TerminalDetail>,
}

impl FocusPane {
    /// An agent without a pane, in the card over the tab.
    fn of_child(
        endpoint: &ClientShellEndpoint,
        agent: &crate::protocol::ClientShellAgent,
        tree: &Tree,
    ) -> Option<Self> {
        let workspaces = &endpoint.snapshot.as_deref()?.workspaces;
        // One from another machine belongs to no workspace here.
        let ws = unique(workspaces.iter().filter(|w| w.workspace_id == agent.workspace_id));
        if ws.is_none() && !agent.workspace_id.is_empty() {
            return None;
        }
        Some(Self {
            id: TreeId::agent(endpoint, agent),
            name: short_name(endpoint.facts.as_deref(), agent).to_owned(),
            workspace_label: ws.map(|ws| ws.label.clone()).unwrap_or_default(),
            workspace_ink: None,
            cli: cli_kind(agent),
            status: Some(agent.agent_status),
            age: tree.age(&endpoint.endpoint_id, &agent.pane_id),
            terminal: None,
        })
    }

    /// The pane with the focus. One that shows a program of another machine is that program.
    fn from_endpoint(
        endpoint: &ClientShellEndpoint,
        tree: &Tree,
        far: Option<(&ClientShellEndpoint, &str)>,
    ) -> Option<Self> {
        let is_far = far.is_some();
        let (endpoint, far) = far.map_or((endpoint, None), |(endpoint, pane)| (endpoint, Some(pane)));
        if !is_far && endpoint.status != ClientEndpointStatus::Online {
            return None;
        }
        let s = endpoint.snapshot.as_deref()?;
        let pane_id = far.or(s.focused_pane_id.as_deref())?;
        let pane = unique(s.panes.iter().filter(|p| p.pane_id == pane_id))?;
        let tab = unique(s.tabs.iter().filter(|t| t.tab_id == pane.tab_id))?;
        let ws = unique(
            s.workspaces
                .iter()
                .filter(|w| w.workspace_id == pane.workspace_id),
        )?;
        let is_in_front = s.focused_workspace_id.as_deref() == Some(&ws.workspace_id)
            && s.focused_tab_id.as_deref() == Some(&tab.tab_id);
        if tab.workspace_id != ws.workspace_id || !(is_far || is_in_front) {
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
            .map(|agent| short_name(endpoint.facts.as_deref(), agent).to_owned())
            .unwrap_or_else(|| terminal_name(endpoint, pane));
        let terminal = agent
            .is_none()
            .then(|| TerminalDetail::from_endpoint(endpoint, pane_id));
        Some(Self {
            id: TreeId::pane(
                endpoint,
                pane_id,
                &ws.workspace_id,
                &tab.tab_id,
                agent.is_none(),
            ),
            name,
            workspace_label: ws.label.clone(),
            workspace_ink: None,
            cli: agent.and_then(cli_kind),
            status: agent.map(|a| a.agent_status),
            age: agent.and_then(|_| tree.age(&endpoint.endpoint_id, pane_id)),
            terminal,
        })
    }
}

fn parse_detached_status(status: &str) -> AgentStatus {
    match status {
        "idle" => AgentStatus::Idle,
        "working" => AgentStatus::Working,
        "blocked" => AgentStatus::Blocked,
        "done" => AgentStatus::Done,
        _ => AgentStatus::Unknown,
    }
}

/// The panes that are no terminals in the lists: every detected agent occupies its pane, even when
/// a custom view hides it, and a pane that shows a program of another machine has none of its own.
pub(super) fn no_terminals<'a>(
    endpoint: &'a ClientShellEndpoint,
    snapshot: &'a ClientShellSnapshot,
) -> HashSet<&'a str> {
    let shared = endpoint.facts.as_deref().and_then(|facts| facts.shared.as_ref());
    let panes = shared.into_iter().flat_map(|shared| shared.layout.panes());
    let places = panes.filter(|(.., pane)| pane.shows().is_some()).map(|(_, _, id, _)| id);
    snapshot.agents.iter().map(|agent| agent.pane_id.as_str()).chain(places).collect()
}

/// What people read as the name of what runs in a pane.
pub(super) fn names_of<'a>(
    facts: Option<&'a crate::protocol::endpoint::SessionFacts>,
    pane_id: &str,
) -> Option<&'a crate::api::schema::ShownNames> {
    facts?.names.get(pane_id)
}

/// The name of an agent below its workspace.
pub(super) fn short_name<'a>(
    facts: Option<&'a crate::protocol::endpoint::SessionFacts>,
    a: &'a crate::protocol::ClientShellAgent,
) -> &'a str {
    names_of(facts, &a.pane_id).map_or_else(|| agent_label(a), |names| &names.short)
}

/// The name of an agent where nothing else says its workspace.
pub(super) fn full_name<'a>(
    facts: Option<&'a crate::protocol::endpoint::SessionFacts>,
    a: &'a crate::protocol::ClientShellAgent,
) -> &'a str {
    names_of(facts, &a.pane_id).map_or_else(|| agent_label(a), |names| &names.agent)
}

pub(super) fn detached_agent_label(a: &crate::api::schema::DetachedAgentInfo) -> &str {
    [
        a.names.as_ref().map(|names| names.agent.as_str()),
        a.name.as_deref(),
        a.display_agent.as_deref(),
        a.agent.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find(|v| !v.trim().is_empty())
    .unwrap_or(&a.terminal_id)
}

fn detached_cli_kind(a: &crate::api::schema::DetachedAgentInfo) -> Option<crate::detect::Agent> {
    let label = a.agent.as_deref()?;
    crate::detect::parse_canonical_agent_label(label)
        .or_else(|| crate::detect::parse_agent_label(label))
}

pub(super) fn cli_kind(a: &crate::protocol::ClientShellAgent) -> Option<crate::detect::Agent> {
    let label = a.agent.as_deref()?;
    crate::detect::parse_canonical_agent_label(label)
        .or_else(|| crate::detect::parse_agent_label(label))
}

/// Its name from a server that does not tell those of core.
pub(super) fn agent_label(a: &crate::protocol::ClientShellAgent) -> &str {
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

/// The branch of a workspace, unless its name says it, and how far that is from its remote.
fn git_text(workspace: &crate::protocol::ClientShellWorkspace, label: &str) -> String {
    use std::fmt::Write as _;
    let says_more = |branch: &&str| {
        !branch.is_empty() && *branch != label && branch.strip_prefix("worktree/") != Some(label)
    };
    let mut git = workspace.branch.as_deref().filter(says_more).unwrap_or_default().to_owned();
    if let Some((ahead, behind)) = workspace.git_ahead_behind {
        if ahead > 0 {
            let _ = write!(git, " ↑{ahead}");
        }
        if behind > 0 {
            let _ = write!(git, " ↓{behind}");
        }
    }
    git
}

#[derive(Default)]
pub(super) struct Tree {
    pub(super) highlights: tree_render::TreeHighlights,
    pub(super) rows: Vec<TreeRow>,
    heights: Vec<u16>,
    compact_heights: Vec<u16>,
    pub focus: Option<FocusPane>,
    pub workspace_only: bool,
    pub(super) pin: Option<WorkspaceNavigationTarget>,
    /// The group of the pinned workspace: its parts on other machines belong to the pin.
    pub(super) pin_group: Option<String>,
    pub(super) pending_pin: Option<workspace_pin::PendingPin>,
    pub roster: Roster,
    pub(super) index_preview: Option<TreeId>,
    pub(super) selected: Option<TreeId>,
    pub(super) retired_at: Option<usize>,
    pub(super) hover: Option<TreeId>,
    pub(super) dirty: bool,
    sort: Option<AgentPanelSortConfig>,
    group_by: Option<crate::config::SidebarGroupByConfig>,
    pub(super) spaces: super::spaces::Spaces,
    /// When a machine that is out of reach is so for long enough to say it.
    pub(super) away_at: Option<Instant>,
    pub(super) folded: HashSet<TreeId>,
    pub(super) times: HashMap<ClientEndpointId, Ages>,
    pub(super) deadline: Option<Instant>,
    /// The last frame that was drawn only for newer times.
    ticked_at: Option<Instant>,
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
        &self.roster.heights
    }
    pub(super) fn view_gaps(&self, index: bool) -> &[u16] {
        if index { &self.roster.gaps } else { &[] }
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
        self.tree
            .times
            .entry(id.clone())
            .or_default()
            .observe(gen, s, now);
    }
    /// When to draw again for the times on the screen. Many agents would each have a minute of
    /// their own.
    pub(super) fn next_tree_tick(&self) -> Option<Instant> {
        let next = self.hits.tree_age_deadline?;
        let soonest = self.tree.ticked_at.map(|at| at + tree_age::REDRAW);
        Some(soonest.map_or(next, |at| next.max(at)))
    }
    pub(crate) fn tick_tree_age(&mut self, now: Instant) -> bool {
        if self.tree.away_at.is_some_and(|at| now >= at) {
            self.tree.away_at = None;
            self.tree.dirty = true;
            return true;
        }
        if self.hits.veils_change.take_if(|at| now >= *at).is_some() {
            return true;
        }
        if self.tree.deadline.is_some_and(|d| now >= d) {
            self.tree.deadline = None;
            self.tree.ticked_at = Some(now);
            return true;
        }
        false
    }
    pub(super) fn project_tree(&mut self) {
        self.tree.highlights.refresh(&self.config.palette);
        let group_by = self.config.sidebar_group_by;
        let same = self.tree.sort == Some(self.config.agent_panel_sort) && self.tree.group_by == Some(group_by);
        if !self.tree.dirty && same {
            return;
        }
        self.tree.group_by = Some(group_by);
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
        let peeked = self.peeked_id();
        let mut focus = active.and_then(|e| {
            match peeked.as_deref().and_then(|id| e.agent(id)) {
                Some(agent) => FocusPane::of_child(e, agent, &self.tree),
                None => {
                    let place = e.snapshot.as_deref()?.focused_pane_id.as_deref();
                    let far = place.and_then(|place| self.far_target(place));
                    let far = far.as_ref().and_then(|(machine, pane)| {
                        let there = self.endpoints.iter().find(|one| one.endpoint_id == *machine)?;
                        Some((there, pane.as_str()))
                    });
                    FocusPane::from_endpoint(e, &self.tree, far)
                }
            }
        });
        let pin = self.tree.pin.as_ref();
        let scoped_endpoint = pin.map_or(&self.active_endpoint_id, |p| &p.endpoint_id);
        let workspace_only = self.tree.workspace_only || pin.is_some();
        let scope = self
            .endpoints
            .iter()
            .find(|e| {
                &e.endpoint_id == scoped_endpoint
                    && workspace_only
                    && e.status == ClientEndpointStatus::Online
            })
            .and_then(|e| {
                let s = e.snapshot.as_deref()?;
                let id = pin
                    .map(|p| p.workspace_id.as_str())
                    .or(s.focused_workspace_id.as_deref())?;
                unique(s.workspaces.iter().filter(|w| w.workspace_id == id))
            });
        let in_scope = |endpoint: &ClientEndpointId, ws: &str| {
            !workspace_only
                || scope.is_some_and(|w| {
                    spaces::is_one(&self.endpoints, (scoped_endpoint, &w.workspace_id), (endpoint, ws))
                })
        };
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
        let agent_rows = aggregate_navigation::aggregate_agent_rows(
            &self.endpoints,
            &self.active_endpoint_id,
            AgentPanelSortConfig::Spaces,
        );
        let now = Instant::now();
        let by_space = group_by == crate::config::SidebarGroupByConfig::Workspace;
        let spaces = spaces::Spaces::of(&self.endpoints);
        let helpers = spaces::far_helpers(&self.endpoints);
        let mut workspace_inks = roster::workspace_inks(&self.endpoints, &self.sidebar_memory);
        spaces.share_inks(&mut workspace_inks);
        if let Some(focus) = focus.as_mut() {
            focus.workspace_ink = self
                .endpoints
                .iter()
                .position(|e| &e.endpoint_id == focus.id.target.endpoint())
                .zip(focus.id.parent.as_ref())
                .and_then(|(i, parent)| workspace_inks.get(&(i, parent.0.as_str())).copied());
        }
        let mut roster = if by_space {
            let scoped_at = self.endpoints.iter().position(|e| &e.endpoint_id == scoped_endpoint);
            let only = scope.zip(scoped_at).and_then(|(w, at)| spaces.position(at, &w.workspace_id));
            let of = BySpace {
                endpoints: &self.endpoints,
                spaces: &spaces,
                inks: &workspace_inks,
                agents: &agent_rows,
                helpers: &helpers,
                tree: &self.tree,
                focus: focus.as_ref(),
                front: (&self.active_endpoint_id, active),
                only,
                has_own_order: server_sorted,
                folded: &|key| self.sidebar_memory.is_folded(BY_SPACE, key),
                now,
            };
            Roster::by_space(&of)
        } else {
            Roster::project(
                &self.endpoints,
                &workspace_inks,
                &agent_rows,
                &self.tree,
                focus.as_ref(),
                in_scope,
                &self.active_endpoint_id,
                workspace_only,
                (&spaces, &helpers, now),
            )
        };
        for row in agent_rows {
            if row.endpoint.stale() {
                continue;
            }
            let (count, highest) = &mut machine_totals[row.endpoint.endpoint_index];
            *count += 1;
            if status_priority(row.agent.agent_status) > status_priority(*highest) {
                *highest = row.agent.agent_status;
            }
            if families::is_in_background(row.endpoint.facts, row.agent) {
                continue;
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
                bucket.sort_by_key(|r| std::cmp::Reverse(r.rank));
            }
        }
        let empty = HashSet::new();
        let mut collapsed_roster = HashSet::new();
        let mut rows = Vec::new();
        let mut heights = Vec::new();
        let mut compact_heights = Vec::new();
        for (i, e) in self.endpoints.iter().enumerate() {
            let id = &e.endpoint_id;
            let active = id == &self.active_endpoint_id;
            let machine_fold = self.collapsed_endpoints.contains(id);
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
                workspace_ink: None,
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
            let Some(s) = e
                .snapshot
                .as_deref()
                .filter(|_| e.status == ClientEndpointStatus::Online && !machine_fold)
            else {
                continue;
            };
            // Preserve attention without attributing a malformed row to an unrelated workspace.
            for agent in orphans.remove(&i).unwrap_or_default() {
                rows.push(TreeRow {
                    id: TreeId::agent(e, agent),
                    label: full_name(e.facts.as_deref(), agent).into(),
                    depth: 1,
                    focused: false,
                    status: agent.agent_status,
                    folded: None,
                    workspace_ink: None,
                    kind: RowKind::Agent {
                        below: 0,
                        age: None,
                        cli: cli_kind(agent),
                        place: "missing workspace",
                    },
                });
                heights.push(2);
                compact_heights.push(2);
            }
            let groups = self.collapsed_groups_for_endpoint(id).unwrap_or(&empty);
            let tabs: HashMap<_, _> = s
                .tabs
                .iter()
                .map(|tab| (tab.tab_id.as_str(), tab))
                .collect();
            let occupied = no_terminals(e, s);
            let mut plain = HashMap::<&str, Vec<_>>::new();
            for pane in &s.panes {
                if !occupied.contains(pane.pane_id.as_str())
                    && tabs
                        .get(pane.tab_id.as_str())
                        .is_some_and(|tab| tab.workspace_id == pane.workspace_id)
                {
                    plain
                        .entry(pane.workspace_id.as_str())
                        .or_default()
                        .push(pane);
                }
            }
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
            let shown_entries = render::workspace_entries(s, groups);
            let shown_indices: HashSet<usize> = shown_entries.iter().map(|entry| entry.index).collect();
            for (ws_index, w) in s.workspaces.iter().enumerate() {
                if shown_indices.contains(&ws_index)
                    || pin.is_some_and(|p| !p.matches(id, &w.workspace_id))
                {
                    continue;
                }
                collapsed_roster.insert(TreeId::new(
                    e,
                    ClientNavigatorTarget::Workspace {
                        endpoint_id: id.clone(),
                        workspace_id: w.workspace_id.clone(),
                    },
                ));
            }
            for entry in shown_entries {
                let w = &s.workspaces[entry.index];
                if pin.is_some_and(|p| !p.matches(id, &w.workspace_id)) {
                    continue;
                }
                let workspace_ink = workspace_inks.get(&(i, w.workspace_id.as_str())).copied();
                let depth = 1 + u16::from(entry.indented);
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
                    || self.workspace_folded(id, &w.workspace_id)
                    || group.as_ref().is_some_and(|k| groups.contains(k));
                let agents = children
                    .remove(&(i, w.workspace_id.as_str()))
                    .unwrap_or_default();
                let terminals = plain.remove(w.workspace_id.as_str()).unwrap_or_default();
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
                let space = spaces.of_part(i, &w.workspace_id);
                let label = space.map_or(w.label.as_str(), |space| space.name.as_str());
                let git = git_text(w, label);
                if fold || parent_folded {
                    collapsed_roster.insert(target.clone());
                }
                rows.push(TreeRow {
                    id: target,
                    label: label.into(),
                    depth,
                    focused: active && w.focused,
                    folded: (!parent_folded
                        && (count > 0 || !terminals.is_empty() || group.is_some()))
                    .then_some(fold),
                    workspace_ink,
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
                for row in agents {
                    let a = row.agent;
                    let agent_id = TreeId::agent(e, a);
                    rows.push(TreeRow {
                        focused: focus.as_ref().is_some_and(|focus| focus.id == agent_id),
                        id: agent_id,
                        label: short_name(e.facts.as_deref(), a).into(),
                        depth: depth + 1,
                        status: a.agent_status,
                        folded: None,
                        workspace_ink,
                        kind: RowKind::Agent {
                            below: row.depth,
                            age: self.tree.age(id, &a.pane_id),
                            cli: cli_kind(a),
                            place: "",
                        },
                    });
                    heights.push(2);
                    compact_heights.push(2);
                }
                for pane in terminals {
                    let pane_id =
                        TreeId::pane(e, &pane.pane_id, &pane.workspace_id, &pane.tab_id, true);
                    let detail = TerminalDetail::from_endpoint(e, &pane.pane_id);
                    rows.push(TreeRow {
                        focused: focus.as_ref().is_some_and(|focus| focus.id == pane_id),
                        id: pane_id,
                        label: terminal_name(e, pane),
                        depth: depth + 1,
                        status: detail.status(),
                        folded: None,
                        workspace_ink,
                        kind: RowKind::Terminal { detail },
                    });
                    heights.push(2);
                    compact_heights.push(2);
                }
            }
            if let Some(facts) = e.facts.as_deref() {
                for detached in &facts.detached_agents {
                    if pin.is_some_and(|p| {
                        !detached
                            .origin_workspace_id
                            .as_deref()
                            .is_some_and(|ws_id| p.matches(id, ws_id))
                    }) {
                        continue;
                    }
                    rows.push(TreeRow {
                        id: TreeId::detached_agent(e, &detached.terminal_id),
                        label: detached_agent_label(detached).into(),
                        depth: 1,
                        focused: false,
                        status: parse_detached_status(&detached.agent_status),
                        folded: None,
                        workspace_ink: None,
                        kind: RowKind::DetachedAgent {
                            terminal_id: detached.terminal_id.clone(),
                            age: self.tree.age(id, &detached.terminal_id),
                            workspace: detached_workspace(e, detached).into(),
                            cli: detached_cli_kind(detached),
                        },
                    });
                    heights.push(2);
                    compact_heights.push(2);
                    let started = families::started_by(s, Some(facts), &detached.terminal_id);
                    for (below, a, _) in started {
                        let agent_id = TreeId::agent(e, a);
                        rows.push(TreeRow {
                            focused: focus.as_ref().is_some_and(|focus| focus.id == agent_id),
                            id: agent_id,
                            label: full_name(Some(facts), a).into(),
                            depth: 1,
                            status: a.agent_status,
                            folded: None,
                            workspace_ink: None,
                            kind: RowKind::Agent {
                                below,
                                age: self.tree.age(id, &a.pane_id),
                                cli: cli_kind(a),
                                place: "",
                            },
                        });
                        heights.push(2);
                        compact_heights.push(2);
                    }
                }
            }
        }
        // A collapsed machine remains reachable from the notebook. Reuse its
        // checked identity, badge and status row instead of a second renderer.
        if by_space {
            let machines = rows.iter().enumerate().filter(|(_, row)| {
                matches!(row.kind, RowKind::Machine { .. }) && !row.id.target.endpoint().is_local()
            });
            roster.add_machines(machines.map(|(at, _)| at).collect());
        } else {
            roster.add_fold_controls(
                &rows,
                &heights,
                in_scope,
                |machine| {
                    let mut all = self.endpoints.iter().filter(|one| one.endpoint_id == *machine);
                    let mut all = all.by_ref().flat_map(|one| &one.snapshot).flat_map(|there| &there.workspaces);
                    machine == scoped_endpoint || all.any(|one| in_scope(machine, &one.workspace_id))
                },
                scope
                    .and_then(|w| w.worktree.as_ref())
                    .map(|g| g.key.as_str()),
                workspace_only,
                &collapsed_roster,
            );
        }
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
        if self.tree.index_preview.as_ref().is_some_and(|id| {
            self.tree.focus.as_ref().is_some_and(|f| f.id == *id) || roster.position(id).is_none()
        }) {
            self.tree.index_preview = None;
        }
        self.tree.roster = roster;
        self.tree.spaces = spaces;
        self.project_tab_bar(now);
        let out_of_reach = self.endpoints.iter().filter(|e| {
            spaces::is_listed(e) && e.reach() != ClientEndpointStatus::Online
        });
        self.tree.away_at = out_of_reach
            .filter_map(|e| Some(e.away_since? + spaces::BLINK))
            .filter(|at| *at > now)
            .min();
        self.tree.rows = rows;
        self.tree.heights = heights;
        self.tree.compact_heights = compact_heights;
        if self.tree.selected.is_some() {
            self.reveal_navigation_workspace = true;
        }
    }
}
