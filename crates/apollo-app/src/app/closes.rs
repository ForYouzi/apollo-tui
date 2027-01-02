//! What a request closes. Its change can run again on a newer layout, and there the same id can be
//! that of something else: core can lose its last writes in a crash, and then counts them again.

use std::collections::HashSet;

use apollo_layout::Spot;

use super::api::responses::encode_error;
use super::App;
use crate::api::schema::{Method, Request};
use crate::terminal::TerminalId;
use crate::workspace::Tab;

/// Who wants a close, and what may end by it.
#[derive(Debug, Default)]
pub(crate) struct Rules {
    /// A window has asked its person, who saw the programs of all machines.
    pub(crate) by_window: bool,
    /// The ids of the terminals that may end. With any other one there, nothing does.
    pub(crate) limit: Option<Vec<String>>,
}

impl App {
    /// The programs of panes here that one sees in a tab of another machine. A script that closes a tab
    /// doesn't mean them, as a person doesn't: they stay, and their tab with them.
    pub(crate) fn seen_elsewhere(&self) -> HashSet<TerminalId> {
        let shared = self.on_core.as_ref().filter(|_| !self.close_rules.by_window);
        let Some(layout) = shared.map(|on| on.shared.for_windows()) else { return HashSet::new() };
        let elsewhere = layout.panes().filter(|(space, _, _, pane)| {
            pane.shown().is_some_and(|shown| shown.space.as_ref() == Some(&space.id))
        });
        elsewhere.filter_map(|(.., pane)| pane.terminal.as_deref()).map(TerminalId::of_core).collect()
    }

    /// Why this close may not go on: something would end, or starts there, that `named` does not have.
    pub(crate) fn beyond_limit(&self, method: &Method) -> Option<String> {
        let limit = match method {
            Method::WorktreeRemove(params) => params.named.as_ref(),
            _ => self.close_rules.limit.as_ref(),
        }?;
        let spaces = self.spaces_that_close(method);
        let mut ends = match spaces.is_empty() {
            true => self.closes(method)?,
            false => {
                let tabs = spaces.iter().filter_map(|at| self.state.workspaces.get(*at)).flat_map(|space| &space.tabs);
                tabs.flat_map(|tab| tab.panes.values()).map(|pane| pane.attached_terminal_id.clone()).collect()
            }
        };
        ends.retain(|id| !id.is_showing());
        if let Method::TabDetachClose(params) = method {
            let terminals = &self.state.terminals;
            ends.retain(|id| !params.all_panes && !terminals.get(id).is_some_and(|one| one.is_agent_terminal()));
        }
        ends.extend(self.children_that_end_with(&ends));
        let mut others: Vec<_> = ends.iter().filter(|id| !limit.iter().any(|one| one == id.as_str())).collect();
        others.sort_by_key(|id| id.as_str());
        if let Some(other) = others.first() {
            return Some(format!("{other} would end too, and `named` does not have it"));
        }
        // What starts goes on when agents do.
        let starts = if matches!(method, Method::TabDetachClose(_)) { Vec::new() } else { self.starts_in(method) };
        (!starts.is_empty()).then(|| "a program starts there right now, and `named` can't have it".to_owned())
    }

    /// The workspaces that go as a whole by this: what it may end is asked for the same ones.
    pub(crate) fn spaces_that_close(&self, method: &Method) -> Vec<usize> {
        let with_group = |at: usize, group: bool| match group {
            true => self.state.workspace_group_close_indices(at),
            false => self.state.workspace_close_indices(at),
        };
        let only_tab = |id: &str| {
            let (at, tab) = self.parse_tab_id(id)?;
            let space = self.state.workspaces.get(at)?;
            let elsewhere = self.seen_elsewhere();
            let mut panes = space.tabs.get(tab)?.panes.values();
            let is_whole = space.tabs.len() == 1 && !panes.any(|pane| elsewhere.contains(&pane.attached_terminal_id));
            is_whole.then_some(at)
        };
        let all = match method {
            Method::WorkspaceClose(params) => {
                self.parse_workspace_id(&params.workspace_id).map(|at| with_group(at, params.close_group))
            }
            Method::WorktreeRemove(params) => self.parse_workspace_id(&params.workspace_id).map(|at| vec![at]),
            Method::TabClose(params) => only_tab(&params.tab_id).map(|at| with_group(at, false)),
            Method::TabDetachClose(params) => only_tab(&params.tab_id).map(|at| with_group(at, params.close_group)),
            _ => None,
        };
        all.unwrap_or_default()
    }

    /// The ids of the starts in what this closes that are not done yet.
    pub(crate) fn starts_in(&self, method: &Method) -> Vec<String> {
        let Some(layout) = self.on_core.as_ref().map(|on| on.shared.for_windows()) else { return Vec::new() };
        let spaces: Vec<_> = self.spaces_that_close(method).into_iter().map(|at| self.public_workspace_id(at)).collect();
        let is_in = |workspace: &str, tab: Option<&str>, pane: Option<&str>| match method {
            _ if spaces.iter().any(|id| id == workspace) => true,
            Method::TabClose(params) => tab == Some(&*params.tab_id),
            Method::TabDetachClose(params) => tab == Some(&*params.tab_id),
            Method::PaneClose(params) => pane == Some(layout.resolve(&params.pane_id)),
            _ => false,
        };
        let starts = layout.pending.iter().filter(|(_, start)| !start.closed && match &start.to {
            Some(Spot::NewTab { workspace, .. }) => is_in(workspace, None, None),
            Some(Spot::Again { pane } | Spot::Beside { pane, .. }) => {
                let pane = layout.resolve(pane);
                let mut panes = layout.panes();
                panes.any(|(space, tab, id, _)| id == pane && is_in(&space.id, Some(&tab.id), Some(id)))
            }
            _ => false,
        });
        starts.map(|(op, _)| op.clone()).collect()
    }

    /// The programs that end by this request, if it closes something that is there.
    pub(crate) fn closes(&self, method: &Method) -> Option<HashSet<TerminalId>> {
        let elsewhere = self.seen_elsewhere();
        let of = |tabs: &[Tab]| {
            let panes = tabs.iter().flat_map(|tab| tab.panes.values());
            panes.map(|pane| pane.attached_terminal_id.clone()).collect()
        };
        let workspaces = &self.state.workspaces;
        let pane = |id: &str| {
            let (at, pane) = self.parse_pane_id(id)?;
            Some(HashSet::from([workspaces.get(at)?.terminal_id(pane)?.clone()]))
        };
        let tab = |id: &str| {
            let (at, tab) = self.parse_tab_id(id)?;
            let mut all: HashSet<_> = of(std::slice::from_ref(workspaces.get(at)?.tabs.get(tab)?));
            all.retain(|id| !elsewhere.contains(id));
            Some(all)
        };
        match method {
            Method::WorkspaceClose(params) => {
                let at = self.parse_workspace_id(&params.workspace_id)?;
                Some(of(&workspaces.get(at)?.tabs))
            }
            Method::TabClose(params) => tab(&params.tab_id),
            Method::TabDetachClose(params) => tab(&params.tab_id),
            Method::PaneClose(params) => pane(&params.pane_id),
            Method::PluginPaneClose(params) => pane(&params.pane_id),
            _ => None,
        }
    }

    /// Answers a request that was to end the programs in `asked`, unless the id has none of them
    /// any more.
    pub(crate) fn answer_close(
        &mut self,
        asked: Option<&HashSet<TerminalId>>,
        request: Request,
        answer: impl FnOnce(&mut Self, Request) -> String,
    ) -> String {
        let now = self.closes(&request.method);
        let is_another = asked.zip(now.as_ref());
        if !is_another.is_some_and(|(asked, now)| !asked.is_empty() && asked.is_disjoint(now)) {
            return match self.beyond_limit(&request.method) {
                Some(why) => encode_error(request.id, "not_named", why),
                None => answer(self, request),
            };
        }
        let (code, what) = match request.method {
            Method::WorkspaceClose(_) => ("workspace_not_found", "workspace"),
            Method::TabClose(_) | Method::TabDetachClose(_) => ("tab_not_found", "tab"),
            _ => ("pane_not_found", "pane"),
        };
        encode_error(request.id, code, format!("this {what} is gone"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{TabDetachCloseParams, TabTarget};
    use crate::workspace::Workspace;

    #[test]
    fn a_script_ends_only_what_it_names() {
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Default::default(), crate::app::AppPolicy::TEST, rx, Default::default());
        let mut workspace = Workspace::test_new("one");
        let (agent, shell) = (workspace.tabs[0].root_pane, workspace.test_split(ratatui::layout::Direction::Horizontal));
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        let of = |app: &App, pane| app.state.workspaces[0].terminal_id(pane).unwrap().clone();
        let (agent, shell) = (of(&app, agent), of(&app, shell));
        let terminal = app.state.terminals.get_mut(&agent).unwrap();
        terminal.set_detected_state(Some(crate::detect::Agent::Claude), crate::detect::AgentState::Working);
        let tab_id = app.public_tab_id(0, 0).unwrap();
        let close = Method::TabClose(TabTarget { tab_id: tab_id.clone() });
        let keep = Method::TabDetachClose(TabDetachCloseParams { tab_id, all_panes: false, close_group: false });
        let (agent, shell) = (agent.to_string(), shell.to_string());
        let mut answer = |method: &Method, named: Option<&[&String]>| {
            app.close_rules.limit = named.map(|all| all.iter().map(|id| (*id).clone()).collect());
            let request = Request { id: "r".into(), method: method.clone() };
            app.answer_close(None, request, |_, _| "closed".into())
        };
        assert_eq!(answer(&close, None), "closed");
        assert_eq!(answer(&close, Some(&[&agent, &shell])), "closed");
        assert!(answer(&close, Some(&[])).contains("not_named"));
        let refused = answer(&close, Some(&[&shell]));
        assert!(refused.contains("not_named") && refused.contains(&agent), "{refused}");
        assert_eq!(answer(&keep, Some(&[&shell])), "closed", "the agent goes on");
        assert!(answer(&keep, Some(&[&agent])).contains("not_named"));
    }

    #[test]
    fn a_limit_counts_all_worktrees_that_close_with_the_last_tab() {
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Default::default(), crate::app::AppPolicy::TEST, rx, Default::default());
        let space = |is_linked: bool| crate::workspace::WorktreeSpaceMembership {
            key: "repo".into(),
            label: "repo".into(),
            repo_root: "/repo".into(),
            checkout_path: if is_linked { "/repo-login" } else { "/repo" }.into(),
            is_linked_worktree: is_linked,
        };
        let (mut parent, mut linked) = (Workspace::test_new("repo"), Workspace::test_new("login"));
        (parent.worktree_space, linked.worktree_space) = (Some(space(false)), Some(space(true)));
        app.state.workspaces = vec![parent, linked];
        app.state.ensure_test_terminals();
        let shell = |at: usize| {
            let space = &app.state.workspaces[at];
            space.terminal_id(space.tabs[0].root_pane).unwrap().to_string()
        };
        let (own, other) = (shell(0), shell(1));
        let tab_id = app.public_tab_id(0, 0).unwrap();
        let close = Method::TabDetachClose(TabDetachCloseParams { tab_id, all_panes: false, close_group: true });
        app.close_rules.limit = Some(vec![own.clone()]);
        assert!(app.beyond_limit(&close).unwrap().contains(&other));
        app.close_rules.limit = Some(vec![own, other]);
        assert_eq!(app.beyond_limit(&close), None);
    }
}
