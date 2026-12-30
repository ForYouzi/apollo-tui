use super::App;
use crate::layout::PaneId;
use crate::shared::lease::Owner;
use crate::terminal::TerminalId;

impl App {
    pub(crate) fn should_shutdown_workspace_terminal_runtimes_for_worktree_remove(
        force: bool,
    ) -> bool {
        // Windows keeps the folder of a program that runs.
        force || crate::place::place().facts().is_windows()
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

        let id = self.public_workspace_id(ws_idx);
        self.state.closed_whole.insert(id);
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

    /// The panes of a workspace whose checkout goes, with their programs. Only these go with it;
    /// what comes later stays. With an `owner` their programs end now, and the other processes
    /// leave the panes alone as long as it works.
    pub(crate) fn claim_panes_for_worktree_remove(
        &mut self,
        ws_idx: usize,
        owner: Option<&Owner>,
    ) -> Vec<(PaneId, TerminalId)> {
        let programs: Vec<_> = self
            .state
            .pane_ids_for_workspace(ws_idx)
            .into_iter()
            .filter_map(|pane_id| Some((pane_id, self.state.terminal_id_for_pane(ws_idx, pane_id)?)))
            .collect();
        if let Some(owner) = owner {
            let panes: Vec<_> = programs
                .iter()
                .filter_map(|(pane_id, _)| self.public_pane_id(ws_idx, *pane_id))
                .collect();
            self.hold_panes(&panes, owner);
        }
        programs
    }

    /// Ends programs before `git` removes their folder. Each sender of `ended` goes with one.
    pub(crate) fn end_programs_for_worktree_remove(
        &mut self,
        programs: &[(PaneId, TerminalId)],
        ended: &std::sync::mpsc::Sender<()>,
    ) -> Vec<PaneId> {
        let mut shutdown_panes = Vec::new();
        for (pane_id, terminal_id) in programs {
            // On core a program runs whether this process shows it or not.
            if self.on_core.is_none() && self.terminal_runtimes.get(terminal_id).is_none() {
                continue;
            }
            *self
                .pending_worktree_remove_runtime_exits
                .entry(*pane_id)
                .or_default() += 1;
            shutdown_panes.push(*pane_id);
            self.end_terminal_for_worktree_remove(terminal_id.clone(), *pane_id, ended.clone());
        }
        shutdown_panes
    }
}

#[cfg(test)]
mod tests {
    use super::App;

    #[test]
    fn the_system_of_the_checkout_says_whether_programs_end_first() {
        let other = if cfg!(windows) { "linux" } else { "windows" };
        crate::place::work_as(other);
        assert_eq!(
            App::should_shutdown_workspace_terminal_runtimes_for_worktree_remove(false),
            other == "windows"
        );
    }

    #[test]
    fn worktree_remove_runtime_shutdown_policy_preserves_windows_safe_remove() {
        assert_eq!(
            App::should_shutdown_workspace_terminal_runtimes_for_worktree_remove(false),
            cfg!(windows)
        );
        assert!(App::should_shutdown_workspace_terminal_runtimes_for_worktree_remove(true));
    }
}
