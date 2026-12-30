use super::App;
use crate::layout::PaneId;
use crate::terminal::TerminalId;

impl App {
    pub(crate) fn should_shutdown_workspace_terminal_runtimes_for_worktree_remove(
        force: bool,
    ) -> bool {
        force || cfg!(windows)
    }

    pub(crate) fn close_removed_linked_worktree_workspace(&mut self, ws_idx: usize) {
        let removed_workspace_was_active = self.state.active == Some(ws_idx);
        let parent_key = self
            .state
            .workspaces
            .get(ws_idx)
            .and_then(|workspace| workspace.worktree_space())
            .filter(|space| space.is_linked_worktree)
            .map(|space| space.key.clone());

        self.state.selected = ws_idx;
        self.state.close_selected_workspace();

        if !removed_workspace_was_active {
            return;
        }
        let Some(parent_key) = parent_key else {
            return;
        };
        let Some(parent_idx) = self.state.workspaces.iter().position(|workspace| {
            workspace
                .worktree_space()
                .is_some_and(|space| !space.is_linked_worktree && space.key == parent_key)
        }) else {
            return;
        };
        self.state.switch_workspace(parent_idx);
    }

    /// The programs in a workspace whose checkout goes. Inside a change of the layout this tells
    /// the other processes that the panes stay when their programs end.
    pub(crate) fn claim_panes_for_worktree_remove(
        &mut self,
        ws_idx: usize,
    ) -> Vec<(PaneId, TerminalId)> {
        let programs: Vec<_> = self
            .state
            .pane_ids_for_workspace(ws_idx)
            .into_iter()
            .filter_map(|pane_id| {
                let terminal_id = self.state.terminal_id_for_pane(ws_idx, pane_id)?;
                // On core a program runs whether this process shows it or not.
                (self.on_core.is_some() || self.terminal_runtimes.get(&terminal_id).is_some())
                    .then_some((pane_id, terminal_id))
            })
            .collect();
        let panes: Vec<_> = programs
            .iter()
            .filter_map(|(pane_id, _)| self.public_pane_id(ws_idx, *pane_id))
            .collect();
        self.hold_panes(&panes);
        programs
    }

    /// Ends programs before `git` removes their folder. Each sender of `ended` goes with one.
    pub(crate) fn end_programs_for_worktree_remove(
        &mut self,
        programs: Vec<(PaneId, TerminalId)>,
        ended: &std::sync::mpsc::Sender<()>,
    ) -> Vec<PaneId> {
        let mut shutdown_panes = Vec::new();
        for (pane_id, terminal_id) in programs {
            tracing::debug!(
                terminal_id = %terminal_id,
                "shutting down terminal runtime before worktree removal"
            );
            *self
                .pending_worktree_remove_runtime_exits
                .entry(pane_id)
                .or_default() += 1;
            shutdown_panes.push(pane_id);
            self.end_terminal_for_worktree_remove(terminal_id, pane_id, ended.clone());
        }
        shutdown_panes
    }
}

#[cfg(test)]
mod tests {
    use super::App;

    #[test]
    fn worktree_remove_runtime_shutdown_policy_preserves_windows_safe_remove() {
        assert_eq!(
            App::should_shutdown_workspace_terminal_runtimes_for_worktree_remove(false),
            cfg!(windows)
        );
        assert!(App::should_shutdown_workspace_terminal_runtimes_for_worktree_remove(true));
    }
}
