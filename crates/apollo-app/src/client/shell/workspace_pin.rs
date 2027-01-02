//! Workspace pins are local to one client. A focus request is not a focus acknowledgement.
use super::joining::Home;
use super::*;
use crate::api::schema::Method;

const FOCUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

pub(super) struct PendingPin {
    pub(super) target: WorkspaceNavigationTarget,
    /// None when it comes to the front together with its machine.
    pub(super) request_id: Option<String>,
    deadline: std::time::Instant,
}

impl ClientShellState {
    pub(crate) fn set_launch_workspace(&mut self, selector: String) {
        self.launch_workspace = Some((selector, std::time::Instant::now() + FOCUS_TIMEOUT));
    }

    pub(super) fn awaiting_workspace(&self) -> bool {
        self.launch_workspace.is_some() || self.tree.pending_pin.is_some()
    }

    pub(super) fn cancel_workspace_selection(&mut self, reason: &str) {
        self.launch_workspace = None;
        self.clear_workspace_pin();
        self.receive_endpoint_unavailable(reason.into());
    }

    pub(in crate::client) fn tick_workspace_pin(&mut self, now: std::time::Instant) -> bool {
        if self
            .launch_workspace
            .as_ref()
            .is_some_and(|(_, deadline)| now >= *deadline)
            || self
                .tree
                .pending_pin
                .as_ref()
                .is_some_and(|p| now >= p.deadline)
        {
            self.cancel_workspace_selection("Workspace focus timed out; showing all workspaces");
            true
        } else {
            false
        }
    }

    pub(super) fn clear_workspace_pin(&mut self) {
        (self.tree.pin, self.tree.pin_core) = (None, None);
        self.tree.pending_pin = None;
        self.tree.workspace_only = false;
        self.tree.dirty = true;
        self.workspace_scroll = 0;
    }
    pub(super) fn request_workspace_pin(
        &mut self,
        target: WorkspaceNavigationTarget,
        out: &mut ClientShellInput,
    ) {
        if self.snapshot.as_ref().is_none_or(|s| {
            s.workspaces
                .iter()
                .filter(|w| w.workspace_id == target.workspace_id)
                .count()
                != 1
        }) || target.endpoint_id != self.active_endpoint_id
            || target.generation.is_none()
            || !self.navigation_target_valid(&target)
        {
            out.repaint |=
                self.receive_endpoint_unavailable("Workspace changed; select it again".into());
            return;
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.focused_workspace_id.as_ref() == Some(&target.workspace_id))
        {
            self.set_pin(target);
            out.repaint = true;
            return;
        }
        if self.push_endpoint_method_with_kind(
            Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget {
                workspace_id: target.workspace_id.clone(),
            }),
            PendingEndpointKind::PinWorkspace,
            out,
        ) {
            if let Some(ClientShellAction::Endpoint {
                expected_generation,
                request,
                ..
            }) = out.actions.last_mut()
            {
                *expected_generation = target.generation;
                self.tree.pending_pin = Some(PendingPin {
                    target,
                    request_id: Some(request.id.clone()),
                    deadline: std::time::Instant::now() + FOCUS_TIMEOUT,
                });
            }
        }
    }
    fn set_pin(&mut self, target: WorkspaceNavigationTarget) {
        self.tree.pin_core = self.core_of(&target.endpoint_id);
        (self.tree.pin, self.tree.pending_pin) = (Some(target), None);
        self.tree.workspace_only = true;
        self.tree.dirty = true;
        self.workspace_scroll = 0;
    }

    pub(super) fn reconcile_workspace_pin(&mut self) {
        // The pin goes along to another part of the same workspace.
        if let (Some(front), Some(pin)) = (self.focused_navigation_target(), &self.tree.pin) {
            let is_other = !pin.matches(&front.endpoint_id, &front.workspace_id);
            if is_other && self.pin_has(&front.endpoint_id, &front.workspace_id) {
                self.set_pin(front);
            }
        }
        if let Some(pending) = self.tree.pending_pin.as_ref() {
            let target = &pending.target;
            let is_on_the_way = pending.request_id.is_none()
                && self.navigation_target_valid(target)
                && self.focused_navigation_target().is_none_or(|front| {
                    !target.matches(&front.endpoint_id, &front.workspace_id)
                });
            if is_on_the_way {
                // Until the time is over.
            } else if target.endpoint_id != self.active_endpoint_id
                || !self.navigation_target_valid(target)
            {
                self.tree.pending_pin = None;
                self.receive_endpoint_unavailable(
                    "Selected workspace is no longer available".into(),
                );
            } else if self
                .snapshot
                .as_ref()
                .and_then(|s| s.focused_workspace_id.as_ref())
                == Some(&target.workspace_id)
            {
                let target = target.clone();
                self.set_pin(target);
            } else if pending.request_id.as_ref().is_none_or(|id| !self.pending_requests.contains_key(id)) {
                // The reply arrived, but this client's next snapshot focused elsewhere.
                self.cancel_workspace_selection("Workspace focus changed; showing all workspaces");
            }
        }
        if self.tree.pin.as_ref().is_some_and(|p| {
            p.endpoint_id != self.active_endpoint_id
                || !self.navigation_target_valid(p)
                || self.tree.pin_core != self.core_of(&p.endpoint_id)
                || self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.focused_workspace_id.as_ref())
                    != Some(&p.workspace_id)
        }) {
            self.clear_workspace_pin();
            self.receive_endpoint_unavailable(
                "Focused workspace is no longer active; showing all workspaces".into(),
            );
        }
    }
    pub(super) fn scoped_agent_pane_ids(&self, snapshot: &ClientShellSnapshot) -> Vec<String> {
        if let Some(agents) = self.listed_targets(false) {
            return agents.into_iter().map(|(_, pane)| pane).collect();
        }
        let active = self.endpoints.iter().find(|e| e.endpoint_id == self.active_endpoint_id);
        let facts = active.and_then(|endpoint| endpoint.facts.as_deref());
        let mut agents: Vec<_> = families::ordered(snapshot, facts, self.config.agent_panel_sort)
            .into_iter()
            .map(|agent| agent.pane_id.clone())
            .collect();
        if self.tree.pin.is_some() {
            agents.retain(|pane| {
                self.pin_allows_target(
                    &self.active_endpoint_id,
                    &ClientEndpointFocusTarget::Pane(pane.clone()),
                )
            });
        }
        agents
    }

    /// By workspace: what the list shows and what can be in front, from the top to the bottom.
    pub(super) fn listed_targets(
        &self,
        include_terminals: bool,
    ) -> Option<Vec<(ClientEndpointId, String)>> {
        self.tree.roster.spaces.as_ref().filter(|_| self.groups_by_workspace())?;
        let listed = self.tree.roster.rows.iter().filter_map(|row| match row {
            tree::RosterEntry::Agent(pane, ..) => Some(pane),
            tree::RosterEntry::Terminal(pane, _) if include_terminals => Some(pane),
            _ => None,
        });
        let targets = listed.filter_map(|pane| match &pane.id.target {
            ClientNavigatorTarget::Pane { endpoint_id, pane_id } => {
                self.endpoint_is_online(endpoint_id).then(|| (endpoint_id.clone(), pane_id.clone()))
            }
            _ => None,
        });
        Some(targets.collect())
    }

    /// By workspace: each one once. Where it is in front it is that part, else the first in reach.
    pub(super) fn space_targets(&self) -> Vec<(ClientEndpointId, String)> {
        let focused = self.snapshot.as_deref().and_then(|s| s.focused_workspace_id.as_deref());
        let target = |part: &spaces::Part| {
            let endpoint = &self.endpoints[part.endpoint];
            let is_online = endpoint.status == ClientEndpointStatus::Online;
            is_online.then(|| (endpoint.endpoint_id.clone(), part.workspace.clone()))
        };
        let spaces = self.tree.spaces.all.iter().filter_map(|space| {
            let in_reach = || space.parts.iter().filter_map(target);
            let front = in_reach().find(|(endpoint, workspace)| {
                endpoint == &self.active_endpoint_id && Some(workspace.as_str()) == focused
            });
            front.or_else(|| in_reach().next())
        });
        spaces.collect()
    }

    /// Return sidebar cycle targets in drawn top-to-bottom order, skipping
    /// offline/collapsed machines and folded workspaces.
    pub(super) fn sidebar_cycle_targets(
        &self,
        include_terminals: bool,
    ) -> Vec<(ClientEndpointId, String)> {
        if let Some(targets) = self.listed_targets(include_terminals) {
            return targets;
        }
        let pin = self.tree.pin.as_ref();
        let scoped_endpoint = pin.map_or(&self.active_endpoint_id, |p| &p.endpoint_id);
        let workspace_only = self.tree.workspace_only || pin.is_some();
        let scope_ws_id = self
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
                s.workspaces
                    .iter()
                    .find(|w| w.workspace_id == id)
                    .map(|w| w.workspace_id.as_str())
            });
        let in_scope = |endpoint: &ClientEndpointId, ws: &str| {
            let is_one = |id| spaces::is_one(&self.endpoints, (scoped_endpoint, id), (endpoint, ws));
            !workspace_only || scope_ws_id.is_some_and(is_one)
        };

        let empty_groups = HashSet::new();
        let mut hidden_workspaces: HashSet<(usize, &str)> = HashSet::new();
        let mut shown_by_endpoint: Vec<Vec<usize>> = Vec::with_capacity(self.endpoints.len());
        for (i, e) in self.endpoints.iter().enumerate() {
            let Some(s) = e
                .snapshot
                .as_deref()
                .filter(|_| e.status == ClientEndpointStatus::Online)
            else {
                shown_by_endpoint.push(Vec::new());
                continue;
            };
            let valid_ws: HashSet<&str> = s
                .workspaces
                .iter()
                .map(|w| w.workspace_id.as_str())
                .collect();
            let has_orphans = s
                .agents
                .iter()
                .any(|a| !valid_ws.contains(a.workspace_id.as_str()));
            let header = self.endpoints.len() > 1 || has_orphans;
            if header && self.collapsed_endpoints.contains(&e.endpoint_id) {
                for w in &s.workspaces {
                    hidden_workspaces.insert((i, w.workspace_id.as_str()));
                }
                shown_by_endpoint.push(Vec::new());
                continue;
            }
            let groups = self
                .collapsed_groups_for_endpoint(&e.endpoint_id)
                .unwrap_or(&empty_groups);
            let linked_groups: HashSet<&str> = s
                .workspaces
                .iter()
                .filter_map(|w| {
                    w.worktree
                        .as_ref()
                        .filter(|wt| wt.is_linked_worktree)
                        .map(|wt| wt.key.as_str())
                })
                .collect();
            let shown_entries = render::workspace_entries(s, groups);
            let shown_indices: HashSet<usize> =
                shown_entries.iter().map(|entry| entry.index).collect();
            for (ws_idx, w) in s.workspaces.iter().enumerate() {
                if !shown_indices.contains(&ws_idx) {
                    hidden_workspaces.insert((i, w.workspace_id.as_str()));
                }
            }
            let mut visible = Vec::new();
            for entry in shown_entries {
                let w = &s.workspaces[entry.index];
                if !in_scope(&e.endpoint_id, &w.workspace_id) {
                    continue;
                }
                let target = tree::TreeId::new(
                    e,
                    ClientNavigatorTarget::Workspace {
                        endpoint_id: e.endpoint_id.clone(),
                        workspace_id: w.workspace_id.clone(),
                    },
                );
                let group = w
                    .worktree
                    .as_ref()
                    .filter(|t| !t.is_linked_worktree && linked_groups.contains(t.key.as_str()))
                    .map(|t| t.key.as_str());
                let parent_folded = entry.indented
                    && w.worktree
                        .as_ref()
                        .is_some_and(|wt| groups.contains(&wt.key));
                let folded = self.tree.folded.contains(&target)
                    || self.workspace_folded(&e.endpoint_id, &w.workspace_id)
                    || group.is_some_and(|k| groups.contains(k));
                if folded || parent_folded {
                    hidden_workspaces.insert((i, w.workspace_id.as_str()));
                } else {
                    visible.push(entry.index);
                }
            }
            shown_by_endpoint.push(visible);
        }

        let active = self
            .endpoints
            .iter()
            .find(|e| e.endpoint_id == self.active_endpoint_id);
        let view = aggregate_navigation::active_agent_view(active);
        let server_sorted = matches!(view, Some(Ok(Some(v))) if !v.sort.is_empty());
        let legacy = !matches!(view, Some(Ok(_)));
        let agent_rows = aggregate_navigation::aggregate_agent_rows(
            &self.endpoints,
            &self.active_endpoint_id,
            crate::config::AgentPanelSortConfig::Spaces,
        );
        let agent_rows = agent_rows
            .into_iter()
            .filter(|row| !families::is_in_background(row.endpoint.facts, row.agent));

        let mut out = Vec::new();
        if self.tree_selecting() {
            // Management view draws each visible workspace's agents, then its terminals.
            let mut children: HashMap<(usize, &str), Vec<_>> = HashMap::new();
            for row in agent_rows {
                if row.endpoint.stale()
                    || hidden_workspaces.contains(&(
                        row.endpoint.endpoint_index,
                        row.agent.workspace_id.as_str(),
                    ))
                    || !in_scope(row.endpoint.endpoint_id, &row.agent.workspace_id)
                {
                    continue;
                }
                children
                    .entry((
                        row.endpoint.endpoint_index,
                        row.agent.workspace_id.as_str(),
                    ))
                    .or_default()
                    .push(row);
            }
            if self.config.agent_panel_sort == crate::config::AgentPanelSortConfig::Priority
                && !server_sorted
            {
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
            for (i, e) in self.endpoints.iter().enumerate() {
                let Some(s) = e
                    .snapshot
                    .as_deref()
                    .filter(|_| e.status == ClientEndpointStatus::Online)
                else {
                    continue;
                };
                let tabs: HashMap<&str, &str> = s
                    .tabs
                    .iter()
                    .map(|t| (t.tab_id.as_str(), t.workspace_id.as_str()))
                    .collect();
                let occupied: HashSet<&str> =
                    s.agents.iter().map(|a| a.pane_id.as_str()).collect();
                for &ws_idx in &shown_by_endpoint[i] {
                    let w = &s.workspaces[ws_idx];
                    if let Some(bucket) = children.remove(&(i, w.workspace_id.as_str())) {
                        for row in bucket {
                            out.push((e.endpoint_id.clone(), row.agent.pane_id.clone()));
                        }
                    }
                    if include_terminals {
                        for pane in &s.panes {
                            if pane.workspace_id == w.workspace_id
                                && !occupied.contains(pane.pane_id.as_str())
                                && tabs.get(pane.tab_id.as_str()) == Some(&w.workspace_id.as_str())
                            {
                                out.push((e.endpoint_id.clone(), pane.pane_id.clone()));
                            }
                        }
                    }
                }
            }
            return out;
        }

        // Everyday sidebar draws Agents first (grouped or priority), then Terminals.
        let mut visible_agents: Vec<_> = agent_rows
            .into_iter()
            .filter(|row| {
                !row.endpoint.stale()
                    && !hidden_workspaces.contains(&(
                        row.endpoint.endpoint_index,
                        row.agent.workspace_id.as_str(),
                    ))
                    && in_scope(row.endpoint.endpoint_id, &row.agent.workspace_id)
                    && self.endpoints[row.endpoint.endpoint_index]
                        .snapshot
                        .as_deref()
                        .is_some_and(|s| {
                            s.workspaces
                                .iter()
                                .any(|w| w.workspace_id == row.agent.workspace_id)
                        })
            })
            .collect();
        if !server_sorted
            && self.config.agent_panel_sort == crate::config::AgentPanelSortConfig::Spaces
        {
            let order: HashMap<(usize, &str), (usize, usize)> = self
                .endpoints
                .iter()
                .enumerate()
                .flat_map(|(i, e)| {
                    e.snapshot.iter().flat_map(move |s| {
                        s.workspaces
                            .iter()
                            .enumerate()
                            .map(move |(j, w)| ((i, w.workspace_id.as_str()), (i, j)))
                    })
                })
                .collect();
            visible_agents.sort_by_key(|row| {
                order.get(&(
                    row.endpoint.endpoint_index,
                    row.agent.workspace_id.as_str(),
                ))
            });
        }
        if self.config.agent_panel_sort == crate::config::AgentPanelSortConfig::Priority
            && !visible_agents
                .iter()
                .any(|r| r.endpoint.snapshot.agent_view_label.is_some())
            && !server_sorted
        {
            visible_agents.sort_by_key(|row| std::cmp::Reverse(row.rank.0));
        }
        for row in visible_agents {
            out.push((
                row.endpoint.endpoint_id.clone(),
                row.agent.pane_id.clone(),
            ));
        }
        if include_terminals {
            for (i, e) in self.endpoints.iter().enumerate() {
                let Some(s) = e
                    .snapshot
                    .as_deref()
                    .filter(|_| e.status == ClientEndpointStatus::Online)
                else {
                    continue;
                };
                let tabs: HashMap<&str, &str> = s
                    .tabs
                    .iter()
                    .map(|t| (t.tab_id.as_str(), t.workspace_id.as_str()))
                    .collect();
                let occupied: HashSet<&str> =
                    s.agents.iter().map(|a| a.pane_id.as_str()).collect();
                let valid_ws: HashSet<&str> = s
                    .workspaces
                    .iter()
                    .map(|w| w.workspace_id.as_str())
                    .collect();
                for pane in &s.panes {
                    if occupied.contains(pane.pane_id.as_str())
                        || !valid_ws.contains(pane.workspace_id.as_str())
                        || hidden_workspaces.contains(&(i, pane.workspace_id.as_str()))
                        || !in_scope(&e.endpoint_id, &pane.workspace_id)
                        || tabs.get(pane.tab_id.as_str()) != Some(&pane.workspace_id.as_str())
                    {
                        continue;
                    }
                    out.push((e.endpoint_id.clone(), pane.pane_id.clone()));
                }
            }
        }
        // The background is last, and an agent there is only shown once it is back.
        for e in &self.endpoints {
            let online = e.status == ClientEndpointStatus::Online;
            let (Some(s), Some(facts)) = (e.snapshot.as_deref(), e.facts.as_deref()) else {
                continue;
            };
            let detached = facts.detached_agents.iter().filter(|agent| {
                let home = agent.origin_workspace_id.as_deref().unwrap_or_default();
                online && in_scope(&e.endpoint_id, home)
            });
            for agent in detached {
                let started = families::started_by(s, Some(facts), &agent.terminal_id);
                out.extend(started.into_iter().map(|(_, agent, _)| {
                    (e.endpoint_id.clone(), agent.pane_id.clone())
                }));
            }
        }
        out
    }

    pub(super) fn single_endpoint_cycle_pane_ids(&self, include_terminals: bool) -> Vec<String> {
        self.sidebar_cycle_targets(include_terminals)
            .into_iter()
            .filter(|(endpoint, _)| endpoint == &self.active_endpoint_id)
            .map(|(_, pane_id)| pane_id)
            .collect()
    }

    /// Whether this workspace is the pinned one, or a part of it on another machine.
    pub(super) fn pin_has(&self, endpoint: &ClientEndpointId, workspace: &str) -> bool {
        let is_reached = || {
            let mut all = self.endpoints.iter().filter(|one| one.endpoint_id == *endpoint);
            all.any(|one| one.reach() == ClientEndpointStatus::Online)
        };
        self.tree.pin.as_ref().is_none_or(|pin| {
            let own = (&pin.endpoint_id, pin.workspace_id.as_str());
            pin.matches(endpoint, workspace)
                || spaces::is_one(&self.endpoints, own, (endpoint, workspace)) && is_reached()
        })
    }

    /// Whether this is a helper without a pane that an agent of the pinned workspace started elsewhere.
    fn pin_has_helper(&self, endpoint: &ClientEndpointId, id: &str) -> bool {
        let helpers = spaces::far_helpers(&self.endpoints);
        let helper = helpers.iter().find(|one| {
            self.endpoints[one.endpoint].endpoint_id == *endpoint && one.agent.pane_id == id
        });
        let space = helper.and_then(|helper| {
            spaces::space_of_helper(&self.tree.spaces, &self.endpoints, &helpers, &helper.starter)
        });
        space.is_some_and(|space| {
            space.parts.iter().any(|part| self.pin_has(&self.endpoints[part.endpoint].endpoint_id, &part.workspace))
        })
    }

    pub(super) fn pin_allows_target(
        &self,
        endpoint: &ClientEndpointId,
        t: &ClientEndpointFocusTarget,
    ) -> bool {
        if self.tree.pin.is_none() {
            return true;
        }
        let Some(s) = self.snapshot_of(endpoint) else {
            return false;
        };
        let pane = |id: &String| {
            let panes = s.panes.iter().filter(|p| p.pane_id == *id).map(|p| &p.workspace_id);
            let agents = s.agents.iter().filter(|a| a.pane_id == *id).map(|a| &a.workspace_id);
            panes.chain(agents).any(|workspace| self.pin_has(endpoint, workspace)) || self.pin_has_helper(endpoint, id)
        };
        match t {
            ClientEndpointFocusTarget::Workspace(w) => self.pin_has(endpoint, w),
            ClientEndpointFocusTarget::Tab(id) => {
                s.tabs.iter().any(|t| t.tab_id == *id && self.pin_has(endpoint, &t.workspace_id))
            }
            ClientEndpointFocusTarget::Pane(id) => pane(id),
            #[cfg(windows)]
            ClientEndpointFocusTarget::Notification { pane_id, .. } => pane(pane_id),
        }
    }

    /// The time to wait for machines is over, and a workspace was named at the start.
    pub(crate) fn launch_is_due(&self, now: std::time::Instant) -> bool {
        self.launch_workspace.as_ref().is_some_and(|(_, until)| now >= *until)
    }

    /// Looks for the workspace that the window was started with: here first, then on the others. Which
    /// one it is must not depend on who answers first, so that waits for all of them, or for the time.
    pub(crate) fn resolve_launch_workspace(&mut self, now: std::time::Instant) -> Result<ClientShellInput, String> {
        let mut out = ClientShellInput::default();
        if !self.active_endpoint_id.is_local() || self.active_snapshot_generation.is_none() {
            return Ok(out);
        }
        let Some(s) = self.snapshot.as_ref() else {
            return Ok(out);
        };
        let Some((selector, until)) = self.launch_workspace.take() else {
            return Ok(out);
        };
        let only_one = |found: Vec<Home>, what: &str| match &found[..] {
            [_, _, ..] => Err(format!("Ambiguous workspace {what}")),
            _ => Ok(found.into_iter().next()),
        };
        let here = |is_it: &dyn Fn(&ClientShellWorkspace) -> bool| {
            let found = s.workspaces.iter().filter(|w| is_it(w));
            found.map(|w| (ClientEndpointId::Local, w.workspace_id.clone())).collect()
        };
        let by_id = only_one(here(&|w| w.workspace_id == selector), &format!("ID {selector:?}"))?;
        let by_name = format!("name {selector:?}; use its ID");
        let mut home = match by_id {
            Some(home) => Some(home),
            None => only_one(here(&|w| w.label == selector), &by_name)?,
        };
        if home.is_none() {
            let is_silent = |e: &ClientShellEndpoint| {
                !matches!(e.status, ClientEndpointStatus::Disabled | ClientEndpointStatus::Attention)
                    && e.reach() != ClientEndpointStatus::Online
            };
            let waits = self.endpoints.iter().any(is_silent);
            let found = self.parts_in_reach(&selector);
            if waits && (now < until || found.is_empty()) {
                // When nobody answered in time, the window says so and shows all.
                self.launch_workspace = Some((selector, until));
                return Ok(out);
            }
            home = only_one(found, &by_name)?;
        }
        let Some((endpoint_id, workspace)) = home else {
            return Err(format!("No workspace named {selector:?}"));
        };
        let target = self
            .navigation_target(&endpoint_id, &workspace)
            .ok_or("Workspace is no longer available")?;
        if endpoint_id.is_local() {
            self.request_workspace_pin(target, &mut out);
        } else {
            let pin = PendingPin { target, request_id: None, deadline: std::time::Instant::now() + FOCUS_TIMEOUT };
            self.tree.pending_pin = Some(pin);
            out.actions.push(ClientShellAction::ActivateEndpoint {
                expected: None,
                endpoint_id,
                target: Some(ClientEndpointFocusTarget::Workspace(workspace)),
            });
        }
        if self.tree.pin.is_none() && self.tree.pending_pin.is_none() {
            return Err("Could not focus the requested workspace".into());
        }
        Ok(out)
    }

    /// The workspaces with this name, or the one with this group: of each its first part. Only machines
    /// that can be reached say what is called so.
    fn parts_in_reach(&self, selector: &str) -> Vec<Home> {
        let reached = self.endpoints.iter().filter(|one| one.reach() == ClientEndpointStatus::Online);
        let reached: Vec<_> = reached.cloned().collect();
        let spaces = spaces::Spaces::of(&reached);
        let found = spaces.all.iter().filter(|s| s.name == selector || s.group.as_deref() == Some(selector));
        let first = found.filter_map(|space| space.parts.first());
        first.map(|part| (reached[part.endpoint].endpoint_id.clone(), part.workspace.clone())).collect()
    }
}
