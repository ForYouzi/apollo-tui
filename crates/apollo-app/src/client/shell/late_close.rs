//! A close that comes too late: what it was for is gone already, and another view is in front.

use std::time::{Duration, Instant};

use super::ClientShellState;
use crate::api::schema::Method;
use crate::protocol::ClientShellSnapshot;

/// How long a person may not have noticed yet that the view in front went away.
const LATE: Duration = Duration::from_secs(1);
/// How long the answer to a close of the person can take.
const OWN: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub(super) struct LateClose {
    /// When the person last closed something here.
    asked: Option<Instant>,
    /// When the view in front went away by itself, and the pane that has the focus since.
    left: Option<(Instant, Option<String>)>,
}

impl LateClose {
    pub(super) fn asks_now(&mut self) {
        self.asked = Some(Instant::now());
    }
}

impl ClientShellState {
    pub(super) fn note_own_close(&mut self, method: &Method) {
        if matches!(
            method,
            Method::PaneClose(_)
                | Method::TabClose(_)
                | Method::TabDetachClose(_)
                | Method::AgentDetach(_)
                | Method::WorkspaceClose(_)
                | Method::PopupClose(_)
                | Method::PluginPaneClose(_)
        ) {
            self.late_close.asked = Some(Instant::now());
        }
    }

    /// Compares the panes with those of `next`, which comes on the screen.
    pub(super) fn note_left_pane(&mut self, next: &ClientShellSnapshot) {
        let Some(now) = self.snapshot.as_deref() else { return };
        let gone = now.boot_id == next.boot_id
            && now.focused_pane_id.as_ref().is_some_and(|front| {
                next.panes.iter().all(|pane| pane.pane_id != *front)
            });
        if gone {
            self.note_left_view(next.focused_pane_id.clone());
        }
    }

    pub(super) fn note_left_view(&mut self, front: Option<String>) {
        let own = self.late_close.asked.take();
        if own.is_none_or(|asked| asked.elapsed() > OWN) {
            self.late_close.left = Some((Instant::now(), front));
        }
    }

    pub(super) fn close_is_late(&self) -> bool {
        let front = self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_pane_id.as_ref());
        self.late_close
            .left
            .as_ref()
            .is_some_and(|(at, pane)| at.elapsed() < LATE && pane.as_ref() == front)
    }
}
