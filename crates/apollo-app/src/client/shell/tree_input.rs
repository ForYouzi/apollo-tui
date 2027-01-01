use super::*;
use tree::{RowKind, TreeId};
impl ClientShellState {
    pub(super) fn tree_catalog_branch(&self, machine: bool) -> Option<&tree::TreeRow> {
        if self.sidebar_collapsed || self.mobile_layout_active() {
            return None;
        }
        self.tree.rows.iter().find(|r| {
            r.focused
                && (if machine {
                    matches!(r.kind, RowKind::Machine { .. })
                } else {
                    matches!(r.kind, RowKind::Workspace { .. })
                })
                && self.hits.tree_rows.iter().any(|(_, id)| id == &r.id)
                && r.id.current(self)
        })
    }
    pub(super) fn tree_selecting(&self) -> bool {
        self.mode == ClientShellMode::Navigate && self.tree.selected.is_some()
    }
    pub(super) fn tree_binding_origin(
        &self,
        binding: &crate::input::KeybindMatch,
    ) -> Result<Option<ActionOrigin>, &'static str> {
        use crate::input::{KeybindAction::*, KeybindMatch::Action};
        if matches!(
            binding,
            Action(
                Help | Settings
                    | Detach
                    | ToggleSidebar
                    | OpenNavigator
                    | WorkspacePicker
                    | ReloadConfig
                    | OpenNotificationTarget
            )
        ) {
            return Ok(None);
        }
        let id = self
            .selected_tree_presented()
            .ok_or("Wait for the selected tree row to be displayed")?;
        let snap = self
            .snapshot
            .as_deref()
            .filter(|_| id.current(self) && id.target.endpoint() == &self.active_endpoint_id)
            .ok_or("Select a current row on the active machine")?;
        let workspace_scoped = matches!(
            binding,
            Action(
                NewWorkspace
                    | RenameWorkspace
                    | CloseWorkspace
                    | NewWorktree
                    | OpenWorktree
                    | RemoveWorktree
                    | NewTab
            )
        );
        if workspace_scoped {
            if !matches!(id.target, ClientNavigatorTarget::Workspace { .. }) {
                return Err("Select a workspace for this command");
            }
        } else {
            let focused = match &id.target {
                ClientNavigatorTarget::Workspace { workspace_id, .. } => {
                    snap.focused_workspace_id.as_ref() == Some(workspace_id)
                }
                ClientNavigatorTarget::Pane { pane_id, .. } => {
                    snap.focused_pane_id.as_ref() == Some(pane_id)
                }
                _ => false,
            };
            if !focused {
                return Err("Focus this workspace or pane before using a pane command");
            }
        }
        Ok(Some(ActionOrigin::tree_command(
            id,
            snap,
            !workspace_scoped,
        )))
    }
    pub(super) fn preview_index_agent(&mut self, backwards: bool) {
        if self.sidebar_collapsed || !self.hits.focus_index || self.tree_selecting() {
            return;
        }
        self.project_tree();
        let tree = &self.tree;
        let n = tree.roster.rows.len();
        let last = tree
            .index_preview
            .as_ref()
            .and_then(|id| tree.roster.position(id));
        for step in 0..n {
            let pos = if backwards {
                (last.unwrap_or(n) + n - 1 - step) % n
            } else {
                (last.map_or(0, |i| i + 1) + step) % n
            };
            if let tree::RosterEntry::Agent(row, ..) = &tree.roster.rows[pos] {
                if row.focused {
                    continue;
                }
                self.workspace_scroll = scroll::list_scroll_start_to_reveal(
                    tree.view_heights(self.hits.workspace_body.width, true),
                    tree.view_gaps(true),
                    self.hits.workspace_body.height,
                    self.workspace_scroll,
                    pos,
                );
                self.tree.index_preview = Some(row.id.clone());
                break;
            }
        }
    }
    pub(super) fn start_tree_selector(&mut self) {
        self.tree.index_preview = None;
        self.tree.retired_at = None;
        self.project_tree();
        self.tree.selected = self
            .tree
            .rows
            .iter()
            .find(|r| r.focused && matches!(r.kind, RowKind::Workspace { .. }))
            .or_else(|| self.tree.rows.first())
            .map(|r| r.id.clone());
        self.reveal_navigation_workspace = true;
    }
    pub(super) fn move_tree_selector(&mut self, delta: isize) {
        self.project_tree();
        let rows = &self.tree.rows;
        if rows.is_empty() {
            return;
        }
        let i = if let Some(old) = self.tree.retired_at.take() {
            if delta < 0 {
                old.saturating_sub(1)
            } else {
                old
            }
            .min(rows.len() - 1)
        } else {
            self.tree
                .selected
                .as_ref()
                .and_then(|id| rows.iter().position(|r| &r.id == id))
                .map_or(0, |i| {
                    (i as isize + delta).rem_euclid(rows.len() as isize) as usize
                })
        };
        self.tree.selected = Some(rows[i].id.clone());
        self.reveal_navigation_workspace = true;
    }
    pub(super) fn selected_tree_presented(&self) -> Option<TreeId> {
        self.tree
            .selected
            .as_ref()
            .filter(|id| {
                self.tree.retired_at.is_none()
                    && self.navigator_frame.presented()
                    && self.hits.tree_selected.as_ref() == Some(*id)
            })
            .cloned()
    }
    pub(super) fn workspace_folded(&self, endpoint: &ClientEndpointId, workspace_id: &str) -> bool {
        self.sidebar_memory
            .is_folded(&endpoint.storage_key(), workspace_id)
    }
    /// Whether the row with this id is folded in the list that is drawn. None when it can't be.
    pub(super) fn folded_in_view(&self, id: &TreeId) -> Option<bool> {
        let rows = match &self.tree.roster.spaces {
            Some(spaces) if self.hits.focus_index => spaces,
            _ => &self.tree.rows,
        };
        rows.iter().find(|row| row.id == *id).and_then(|row| row.folded)
    }

    /// The heading of a workspace in the list by workspace, which has folds of its own.
    fn fold_space(&mut self, id: &TreeId, fold: bool, out: &mut ClientShellInput) -> bool {
        let in_list = self.hits.focus_index && !self.tree_selecting();
        let spaces = self.tree.roster.spaces.as_ref().filter(|_| in_list);
        if !spaces.is_some_and(|spaces| spaces.iter().any(|row| row.id == *id)) {
            return false;
        }
        let ClientNavigatorTarget::Workspace { endpoint_id, workspace_id } = &id.target else {
            return false;
        };
        let machine = self.endpoints.iter().position(|e| e.endpoint_id == *endpoint_id);
        let space = machine.and_then(|at| self.tree.spaces.of_part(at, workspace_id));
        if let Some(key) = space.map(|space| space.key.clone()) {
            self.sidebar_memory.set_folded(tree::BY_SPACE, &key, fold);
            self.persist_sidebar_memory(out);
            self.tree.dirty = true;
            out.repaint = true;
        }
        true
    }

    pub(super) fn fold_tree(&mut self, id: &TreeId, fold: bool, out: &mut ClientShellInput) {
        if self.fold_space(id, fold, out) || !id.current(self) {
            return;
        }
        let Some(row) = self
            .tree
            .rows
            .iter()
            .find(|r| &r.id == id && r.folded == Some(!fold))
        else {
            return;
        };
        match &row.kind {
            RowKind::Machine { .. } => self.toggle_machine_section(id.target.endpoint(), out),
            RowKind::Workspace {
                group: Some(key), ..
            } => {
                let key = key.clone();
                self.set_collapsed_group(id.target.endpoint(), key, fold);
                self.persist_chrome_preferences(out);
                if !fold {
                    self.tree.folded.remove(id);
                    if let ClientNavigatorTarget::Workspace {
                        endpoint_id,
                        workspace_id,
                    } = &id.target
                    {
                        self.sidebar_memory
                            .set_folded(&endpoint_id.storage_key(), workspace_id, false);
                        self.persist_sidebar_memory(out);
                    }
                }
            }
            RowKind::Workspace { .. } => {
                if fold {
                    self.tree.folded.insert(id.clone());
                } else {
                    self.tree.folded.remove(id);
                }
                if let ClientNavigatorTarget::Workspace {
                    endpoint_id,
                    workspace_id,
                } = &id.target
                {
                    self.sidebar_memory
                        .set_folded(&endpoint_id.storage_key(), workspace_id, fold);
                    self.persist_sidebar_memory(out);
                }
            }
            RowKind::Agent { .. } | RowKind::Terminal { .. } | RowKind::DetachedAgent { .. } => return,
        }
        self.tree.dirty = true;
        out.repaint = true;
    }
    pub(super) fn pin_tree_request(
        &mut self,
        id: TreeId,
        out: &mut ClientShellInput,
        start: usize,
    ) {
        if matches!(
            out.actions.get(start),
            Some(ClientShellAction::Endpoint { .. })
        ) {
            self.qualify_presented_request(ActionOrigin::tree(id), out, start);
        }
    }
    pub(super) fn accept_tree(&mut self, id: &TreeId, out: &mut ClientShellInput) {
        if id.detached {
            if let ClientNavigatorTarget::Pane {
                endpoint_id,
                pane_id: terminal_id,
            } = &id.target
            {
                if id.current(self)
                    && endpoint_id == &self.active_endpoint_id
                    && self.supports_endpoint_method_name("agent.reattach")
                {
                    let start = out.actions.len();
                    self.request_reattach_detached_agent(terminal_id.clone(), out);
                    self.pin_tree_request(id.clone(), out, start);
                } else if endpoint_id != &self.active_endpoint_id {
                    self.receive_endpoint_unavailable(
                        "Switch to that machine before reattaching its background agent".into(),
                    );
                } else {
                    self.receive_endpoint_unavailable(
                        "Detached agent is no longer available".into(),
                    );
                }
            }
            self.mode = self.copy_or_terminal_mode();
            self.tree.selected = None;
            self.navigate_workspace_id = None;
            out.repaint = true;
            return;
        }
        if id.current(self) && self.navigator_target_available(&id.target) {
            if matches!(id.target, ClientNavigatorTarget::Machine { .. })
                && !self.endpoint_is_online(id.target.endpoint())
            {
                self.select_unready_machine(id.target.endpoint(), out);
            } else {
                let start = out.actions.len();
                self.accept_navigator_target(id.target.clone(), out);
                self.pin_tree_request(id.clone(), out, start);
                if let Some(ClientShellAction::ActivateEndpoint {
                    expected: Some(stamp),
                    ..
                }) = out.actions.get_mut(start)
                {
                    stamp.tree_target = Some(Box::new(id.clone()));
                }
            }
        } else {
            self.receive_endpoint_unavailable("Tree target is no longer available".into());
        }
        self.mode = self.copy_or_terminal_mode();
        self.tree.selected = None;
        self.navigate_workspace_id = None;
        out.repaint = true;
    }
    pub(super) fn rename_tree_row(&mut self, out: &mut ClientShellInput) {
        let Some(id) = self.selected_tree_presented() else {
            out.repaint = true;
            return;
        };
        match &id.target {
            _ if !id.current(self) => {
                self.receive_endpoint_unavailable("Tree target is no longer available".into());
            }
            ClientNavigatorTarget::Pane {
                endpoint_id,
                pane_id,
            } => {
                self.open_agent_rename_for(endpoint_id, pane_id, out);
            }
            ClientNavigatorTarget::Workspace { endpoint_id, .. }
                if endpoint_id != &self.active_endpoint_id =>
            {
                self.receive_endpoint_unavailable(
                    "Switch to that machine before renaming its workspace".into(),
                );
            }
            ClientNavigatorTarget::Workspace { .. }
                if self.supports_endpoint_method_name("workspace.rename") =>
            {
                self.open_rename_workspace_overlay();
                if let (Some(snapshot), Some(ClientShellOverlay::Rename(prompt))) =
                    (self.snapshot.as_deref(), self.overlay.as_mut())
                {
                    prompt.origin = Some(ActionOrigin::tree_command(id, snapshot, false));
                }
            }
            ClientNavigatorTarget::Workspace { .. } => {
                self.receive_endpoint_unavailable("Workspace is unavailable for rename".into());
            }
            ClientNavigatorTarget::Machine { .. } => {
                self.receive_endpoint_unavailable("Select a workspace or agent to rename".into());
            }
        }
        self.mode = self.copy_or_terminal_mode();
        self.tree.selected = None;
        self.navigate_workspace_id = None;
        out.repaint = true;
    }
}
