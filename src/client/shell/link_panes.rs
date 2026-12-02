//! Pane context for apollo host links: each visible pane's text rect, its own
//! cwd, and whether its paths may link on this machine.

use super::*;
use crate::client::host_links::LinkPane;

impl ClientShellState {
    /// Panes from the last composition. Paths link only when the active
    /// endpoint is Local and this is not a remote-client/bridge process; the
    /// keybinding source is `Local` exactly when stock remote detection
    /// (`is_remote_client_process`) is false.
    pub(crate) fn link_panes(&self) -> Vec<LinkPane> {
        let local = self.active_endpoint_id.is_local()
            && self.config.keybinding_source == ClientShellKeybindingSource::Local;
        let panes = self
            .snapshot
            .as_deref()
            .map(|snapshot| snapshot.panes.as_slice())
            .unwrap_or_default();
        self.hits
            .panes
            .iter()
            .map(|hit| LinkPane {
                inner: hit.inner_rect,
                cwd: panes
                    .iter()
                    .find(|pane| pane.pane_id == hit.pane_id)
                    .and_then(|pane| pane.cwd.as_deref().or(pane.foreground_cwd.as_deref()))
                    .map(std::path::PathBuf::from),
                local,
            })
            .collect()
    }

    /// Chrome rects from the last composition that host links must not touch.
    pub(crate) fn link_covered(&self) -> &[Rect] {
        &self.hits.link_covered
    }
}
