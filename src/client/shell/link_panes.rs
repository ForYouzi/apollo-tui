//! Pane context for apollo host links: each visible pane's text rect, its own
//! cwd, and whether its paths may link on this machine.

use super::*;
use crate::client::host_links::LinkPane;

impl ClientShellState {
    /// Panes from the last composition. Paths link only when the active
    /// endpoint is Local, this is not a remote-client/bridge process (the
    /// keybinding source is `Local` exactly when stock remote detection,
    /// `is_remote_client_process`, is false), and the pane does not look like
    /// a remote shell. The stock wire carries no foreground command or title
    /// for plain panes, so that last check reads the manual label and, for
    /// agent panes, the agent's titles and names.
    pub(crate) fn link_panes(&self) -> Vec<LinkPane> {
        let panes = self
            .snapshot
            .as_deref()
            .map(|snapshot| snapshot.panes.as_slice())
            .unwrap_or_default();
        self.hits
            .panes
            .iter()
            .map(|hit| {
                let pane = panes.iter().find(|pane| pane.pane_id == hit.pane_id);
                LinkPane {
                    inner: hit.inner_rect,
                    cwd: pane.and_then(pane_cwd),
                    local: self.pane_is_local(&hit.pane_id),
                }
            })
            .collect()
    }

    /// Whether pane `pane_id` runs on this machine: the active endpoint is
    /// Local, this is not a remote-client/bridge process (the keybinding
    /// source is `Local` exactly when stock remote detection is false), and
    /// the pane does not look like a remote shell by its manual label or, for
    /// agent panes, the agent's titles and names. Path links and the host
    /// cwd (OSC 7) share this one rule.
    fn pane_is_local(&self, pane_id: &str) -> bool {
        if !(self.active_endpoint_id.is_local()
            && self.config.keybinding_source == ClientShellKeybindingSource::Local)
        {
            return false;
        }
        let Some(snapshot) = self.snapshot.as_deref() else {
            return true;
        };
        let pane = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id);
        let agent = snapshot
            .agents
            .iter()
            .find(|agent| agent.pane_id == pane_id);
        let mut names = pane
            .and_then(|pane| pane.label.as_deref())
            .into_iter()
            .chain(agent.into_iter().flat_map(|agent| {
                [
                    agent.title.as_deref(),
                    agent.terminal_title.as_deref(),
                    agent.terminal_title_stripped.as_deref(),
                    agent.name.as_deref(),
                    agent.display_agent.as_deref(),
                    agent.agent.as_deref(),
                ]
                .into_iter()
                .flatten()
            }));
        !names.any(looks_like_remote_shell)
    }

    /// The focused pane's folder when it is on this machine (the same rule
    /// as path links), for the host's OSC 7. A plain pane running `ssh` has
    /// no label to match; its folder stays the local one it started in,
    /// because the stock server drops an OSC 7 that names another host
    /// (`pane/osc.rs` `parse_file_uri_cwd`) or a folder missing on this
    /// machine (`pane.rs` `usable_reported_cwd`).
    pub(crate) fn focused_local_cwd(&self) -> Option<std::path::PathBuf> {
        let snapshot = self.snapshot.as_deref()?;
        let focused = snapshot.focused_pane_id.as_deref()?;
        if !self.pane_is_local(focused) {
            return None;
        }
        let pane = snapshot.panes.iter().find(|pane| pane.pane_id == focused)?;
        pane_cwd(pane).filter(|path| path.is_absolute())
    }

    /// Chrome rects from the last composition that host links must not touch.
    pub(crate) fn link_covered(&self) -> &[Rect] {
        &self.hits.link_covered
    }

    /// See `ShellHitMap::link_popup`.
    pub(crate) fn link_popup(&self) -> Option<(usize, Rect)> {
        self.hits.link_popup
    }
}

fn pane_cwd(pane: &crate::protocol::ClientShellPane) -> Option<std::path::PathBuf> {
    pane.cwd
        .as_deref()
        .or(pane.foreground_cwd.as_deref())
        .map(std::path::PathBuf::from)
}

/// Remote shell clients: a pane running one prints the far machine's paths.
const REMOTE_SHELLS: [&str; 4] = ["ssh", "mosh", "et", "sshpass"];

/// True when `text` names a remote shell as a whole word (`ssh host`,
/// `SSH host`, `ssh.exe`, `demo@host: mosh`), not as part of one
/// (`ssh-agent`, `sshd_config.txt`).
fn looks_like_remote_shell(text: &str) -> bool {
    // `.` splits too, so `ssh.exe` and `ssh.` give `ssh` while `ssh-agent`
    // and `sshd_config.txt` stay whole words. Case does not matter.
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_')))
        .any(|word| {
            REMOTE_SHELLS
                .iter()
                .any(|shell| word.eq_ignore_ascii_case(shell))
        })
}
