use super::*;

/// A client-only preview. Snapshot identity prevents Enter from using a reused workspace ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorkspaceNavigationTarget {
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) workspace_id: String,
    pub(super) boot_id: String,
    pub(super) generation: Option<u64>,
}

/// Display-only continuity while a direct focus request awaits its authoritative snapshot.
pub(super) struct PendingWorkspaceHighlight {
    pub(super) target: WorkspaceNavigationTarget,
    pub(super) request_id: String,
    expires_at: std::time::Instant,
}

impl WorkspaceNavigationTarget {
    pub(super) fn matches(&self, endpoint_id: &ClientEndpointId, workspace_id: &str) -> bool {
        &self.endpoint_id == endpoint_id && self.workspace_id == workspace_id
    }
}

/// Adjacent sidebar groups are ordered by their first snapshot member, which
/// can be a child even when the sidebar draws its parent first. Stock
/// `workspace.move_block` accepts that child's ID as an insertion anchor.
pub(super) fn adjacent_workspace_move(
    snapshot: &ClientShellSnapshot,
    earlier: bool,
) -> Option<crate::api::schema::WorkspaceMoveBlockParams> {
    let focus = snapshot.focused_workspace_id.as_deref()?;
    let rows = &snapshot.workspaces;
    let focused = rows.iter().find(|w| w.workspace_id == focus)?;
    if focused
        .worktree
        .as_ref()
        .is_some_and(|t| t.is_linked_worktree)
    {
        return None;
    }
    let grouped: HashSet<&str> = render::workspace_entries(snapshot, &HashSet::new())
        .into_iter()
        .filter(|entry| entry.indented)
        .filter_map(|entry| rows[entry.index].worktree.as_ref().map(|t| t.key.as_str()))
        .collect();
    let mut groups: Vec<Vec<&str>> = Vec::new();
    let mut positions = HashMap::new();
    let mut source = None;
    for w in rows {
        let key = w
            .worktree
            .as_ref()
            .map(|t| t.key.as_str())
            .filter(|k| grouped.contains(k));
        let position = key.map_or(groups.len(), |k| {
            *positions.entry(k).or_insert(groups.len())
        });
        if position == groups.len() {
            groups.push(Vec::new());
        }
        groups[position].push(w.workspace_id.as_str());
        if w.workspace_id == focus {
            source = Some(position);
        }
    }
    let position = source?;
    let before = if earlier {
        Some(*groups[position.checked_sub(1)?].first()?)
    } else {
        groups.get(position + 1)?;
        groups.get(position + 2).and_then(|g| g.first()).copied()
    };
    Some(crate::api::schema::WorkspaceMoveBlockParams {
        workspace_ids: groups[position].iter().map(|id| (*id).to_owned()).collect(),
        before_workspace_id: before.map(str::to_owned),
    })
}

impl ClientShellState {
    pub(super) fn reorder_focused_workspace(
        &mut self,
        earlier: bool,
        outcome: &mut ClientShellInput,
    ) {
        if let Some(params) = self
            .snapshot
            .as_deref()
            .and_then(|s| adjacent_workspace_move(s, earlier))
        {
            self.push_endpoint_method(
                crate::api::schema::Method::WorkspaceMoveBlock(params),
                outcome,
            );
        }
    }

    pub(crate) fn tick_workspace_highlight(&mut self, now: std::time::Instant) -> bool {
        if self
            .pending_workspace_highlight
            .as_ref()
            .is_some_and(|pending| now >= pending.expires_at)
        {
            self.pending_workspace_highlight = None;
            return true;
        }
        false
    }

    pub(super) fn reconcile_pending_workspace_highlight(&mut self) {
        if self
            .pending_workspace_highlight
            .as_ref()
            .is_some_and(|pending| {
                pending.target.endpoint_id != self.active_endpoint_id
                    || !self.navigation_target_valid(&pending.target)
                    || self.snapshot.as_deref().is_some_and(|snapshot| {
                        snapshot.focused_workspace_id.as_deref()
                            == Some(pending.target.workspace_id.as_str())
                    })
            })
        {
            self.pending_workspace_highlight = None;
        }
    }

    pub(super) fn navigation_target(
        &self,
        endpoint_id: &ClientEndpointId,
        workspace_id: &str,
    ) -> Option<WorkspaceNavigationTarget> {
        let endpoint = self
            .endpoints
            .iter()
            .find(|entry| &entry.endpoint_id == endpoint_id)?;
        let snapshot = endpoint.snapshot.as_deref()?;
        Some(WorkspaceNavigationTarget {
            endpoint_id: endpoint_id.clone(),
            workspace_id: workspace_id.to_owned(),
            boot_id: snapshot.boot_id.clone(),
            generation: endpoint.snapshot_generation,
        })
    }

    pub(super) fn focused_navigation_target(&self) -> Option<WorkspaceNavigationTarget> {
        let workspace_id = self.snapshot.as_deref()?.focused_workspace_id.as_deref()?;
        self.navigation_target(&self.active_endpoint_id, workspace_id)
    }

    pub(super) fn navigation_target_valid(&self, target: &WorkspaceNavigationTarget) -> bool {
        self.endpoints.iter().any(|endpoint| {
            endpoint.endpoint_id == target.endpoint_id
                && endpoint.status == ClientEndpointStatus::Online
                && endpoint.snapshot_generation == target.generation
                && endpoint.snapshot.as_deref().is_some_and(|snapshot| {
                    snapshot.boot_id == target.boot_id
                        && snapshot
                            .workspaces
                            .iter()
                            .any(|workspace| workspace.workspace_id == target.workspace_id)
                })
        })
    }

    pub(super) fn workspace_preview_action_blocked(&self) -> bool {
        if self.tree_selecting() {
            return self.tree.selected.as_ref().is_some_and(|id| {
                id.target.endpoint() != &self.active_endpoint_id || !id.current(self)
            });
        }
        self.navigate_workspace_id.as_ref().is_some_and(|target| {
            target.endpoint_id != self.active_endpoint_id || !self.navigation_target_valid(target)
        })
    }

    pub(super) fn move_navigate_workspace(&mut self, delta: isize) {
        if self.config.apollo_ui && self.tree.selected.is_some() {
            self.move_tree_selector(delta);
            return;
        }
        let mobile = self.mobile_layout_active();
        let surface_available = self.snapshot.is_some() && self.pane_surface.is_some();
        let empty_collapsed_groups = HashSet::new();
        let mut targets = Vec::new();
        for endpoint in &self.endpoints {
            if endpoint.status != ClientEndpointStatus::Online {
                continue;
            }
            let Some(snapshot) = endpoint.snapshot.as_deref() else {
                continue;
            };
            let entries = if self.sidebar_collapsed && !mobile && surface_available {
                snapshot
                    .workspaces
                    .iter()
                    .enumerate()
                    .map(|(index, _)| WorkspaceEntry {
                        index,
                        indented: false,
                        last_child: false,
                    })
                    .collect()
            } else {
                let collapsed_groups = if mobile && surface_available {
                    &empty_collapsed_groups
                } else {
                    self.collapsed_groups_for_endpoint(&endpoint.endpoint_id)
                        .unwrap_or(&empty_collapsed_groups)
                };
                render::workspace_entries(snapshot, collapsed_groups)
            };
            for entry in entries {
                targets.push(WorkspaceNavigationTarget {
                    endpoint_id: endpoint.endpoint_id.clone(),
                    workspace_id: snapshot.workspaces[entry.index].workspace_id.clone(),
                    boot_id: snapshot.boot_id.clone(),
                    generation: endpoint.snapshot_generation,
                });
            }
        }
        if targets.is_empty() {
            return;
        }
        let current = self
            .navigate_workspace_id
            .as_ref()
            .and_then(|selected| targets.iter().position(|target| target == selected));
        let next = match current {
            Some(current) if mobile => {
                (current as isize + delta).clamp(0, targets.len() as isize - 1) as usize
            }
            Some(current) => (current as isize + delta).rem_euclid(targets.len() as isize) as usize,
            None if delta < 0 => targets.len() - 1,
            None => 0,
        };
        let target = targets.swap_remove(next);
        self.collapsed_endpoints.remove(&target.endpoint_id);
        if self.endpoints.len() == 1 && !mobile {
            self.reveal_workspace(&target.workspace_id);
        }
        self.navigate_workspace_id = Some(target);
        self.reveal_mobile_workspace = mobile;
        self.reveal_navigation_workspace =
            !mobile || self.snapshot.is_none() || self.pane_surface.is_none();
    }

    pub(super) fn accept_navigate_workspace(&mut self, outcome: &mut ClientShellInput) {
        if self.config.apollo_ui {
            if let Some(id) = self.tree.selected.clone() {
                self.project_tree();
                if self.tree.retired_at.is_some() {
                    self.receive_endpoint_unavailable("Selected tree row is no longer available. Use Up or Down to select another row.".into());
                } else if self.selected_tree_presented().as_ref() == Some(&id) {
                    self.accept_tree(&id, outcome);
                }
                outcome.repaint = true;
                return;
            }
        }
        let Some(target) = self.navigate_workspace_id.clone() else {
            self.mode = self.copy_or_terminal_mode();
            outcome.repaint = true;
            return;
        };
        if !self.navigation_target_valid(&target) {
            self.receive_endpoint_unavailable(
                "Workspace is no longer available; select a connected workspace".into(),
            );
            outcome.repaint = true;
            return;
        }
        let action_index = outcome.actions.len();
        if self.focus_or_activate(
            target.endpoint_id.clone(),
            ClientEndpointFocusTarget::Workspace(target.workspace_id.clone()),
            outcome,
        ) {
            // Endpoint handoffs already retain their coherent source frame in the runtime.
            // Only retain a highlight if a focus request was actually enqueued.
            if let Some(ClientShellAction::Endpoint { request, .. }) =
                outcome.actions.get(action_index)
            {
                self.pending_workspace_highlight = Some(PendingWorkspaceHighlight {
                    target,
                    request_id: request.id.clone(),
                    // A later focus can be coalesced with this one before a snapshot is sent.
                    expires_at: std::time::Instant::now() + std::time::Duration::from_secs(1),
                });
                self.reconcile_pending_workspace_highlight();
            }
            self.mode = ClientShellMode::Terminal;
            self.navigate_workspace_id = None;
        }
        outcome.repaint = true;
    }
}
