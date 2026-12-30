//! Which panes this process follows. A pane that it doesn't follow is known only by what core says
//! about its terminal.

use std::time::Duration;

use super::App;
use crate::api::schema::Method;
use crate::layout::PaneId;

/// How long a command waits for the screen of a pane.
const PATIENCE: Duration = Duration::from_secs(10);

impl App {
    /// Follows the panes whose screen or modes this request of a command needs.
    pub(crate) fn follow_panes_for(&self, method: &Method) -> std::io::Result<()> {
        for (ws_idx, pane_id) in self.panes_read_by(method) {
            let runtime =
                self.state
                    .runtime_for_pane_in_workspace(&self.terminal_runtimes, ws_idx, pane_id);
            if let Some(runtime) = runtime {
                runtime.follow(PATIENCE)?;
            }
        }
        Ok(())
    }

    fn panes_read_by(&self, method: &Method) -> Vec<(usize, PaneId)> {
        let pane = match method {
            Method::PaneCurrent(params) => {
                self.resolve_optional_pane(params.caller_pane_id.as_deref())
            }
            Method::PaneGet(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneRead(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneSendKeys(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneSendInput(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneSelectionRead(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneCopyMotion(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneCopySearch(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneLinkResolve(params) | Method::PaneLinkActivate(params) => {
                self.parse_pane_id(&params.pane_id)
            }
            // Which agent runs and how it is can be on the screen only.
            _ if method.operation().name.starts_with("agent.") => return self.all_panes(),
            _ => None,
        };
        pane.into_iter().collect()
    }

    fn all_panes(&self) -> Vec<(usize, PaneId)> {
        let workspaces = self.state.workspaces.iter().enumerate();
        workspaces
            .flat_map(|(ws_idx, workspace)| {
                let tabs = workspace.tabs.iter();
                tabs.flat_map(move |tab| tab.panes.keys().map(move |pane_id| (ws_idx, *pane_id)))
            })
            .collect()
    }
}
