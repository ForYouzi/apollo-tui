//! What a request closes. Its change can run again on a newer layout, and there the same id can be
//! that of something else: core can lose its last writes in a crash, and then counts them again.

use std::collections::HashSet;

use super::api::responses::encode_error;
use super::App;
use crate::api::schema::{Method, Request};
use crate::terminal::TerminalId;
use crate::workspace::Tab;

impl App {
    /// The programs that end by this request, if it closes something that is there.
    pub(crate) fn closes(&self, method: &Method) -> Option<HashSet<TerminalId>> {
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
            Some(of(std::slice::from_ref(workspaces.get(at)?.tabs.get(tab)?)))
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
        if !is_another.is_some_and(|(asked, now)| asked.is_disjoint(now)) {
            return answer(self, request);
        }
        let (code, what) = match request.method {
            Method::WorkspaceClose(_) => ("workspace_not_found", "workspace"),
            Method::TabClose(_) | Method::TabDetachClose(_) => ("tab_not_found", "tab"),
            _ => ("pane_not_found", "pane"),
        };
        encode_error(request.id, code, format!("this {what} is gone"))
    }
}
