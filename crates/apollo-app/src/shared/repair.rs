//! Bring the layout and the living terminals together again. The rules are those of the crate
//! `apollo-layout`; what only this program has is here.

pub(crate) use apollo_layout::{
    is_old, label_changes, LiveTerminal, DETACHED_LABEL, LIMIT_MS, OP_LABEL, PANE_LABEL,
};

use super::layout::{Layout, Writer};
use crate::terminal::TerminalId;

/// A popup or overlay: only the window that opened it knows it.
pub(crate) const POPUP_LABEL: &str = "tui.popup";
/// That window, by `engine::mark`.
pub(crate) const WINDOW_LABEL: &str = "tui.window";
pub(crate) const HELPER_LABEL: &str = "tui.helper";

#[derive(Debug)]
pub(crate) struct Repaired {
    pub layout: Layout,
    /// Kill these. Each stays in `closing` until it is gone.
    pub kill: Vec<TerminalId>,
}

/// The terminals must have been listed after the layout was read. Otherwise a terminal that
/// started in between would look gone.
pub(crate) fn repair(layout: &Layout, live: &[LiveTerminal], now_ms: u64) -> Repaired {
    let pending = layout.pending.values().filter_map(|entry| entry.by.as_ref());
    let closing = layout.closing.values().filter_map(|entry| entry.by.as_ref());
    let seen = apollo_layout::Seen {
        live: live.to_vec(),
        now_ms,
        gone: pending.chain(closing).filter(|by| is_gone(by)).cloned().collect(),
    };
    let repaired = apollo_layout::repair(layout, &seen);
    let mut kill: Vec<_> = repaired.kill.iter().map(|id| TerminalId::from(id.as_str())).collect();
    // Their window was killed, so nobody can see or close them.
    let label = |terminal: &LiveTerminal, name| terminal.labels.get(name).cloned();
    kill.extend(
        live.iter()
            .filter(|terminal| label(terminal, POPUP_LABEL).is_some())
            .filter(|terminal| {
                label(terminal, WINDOW_LABEL).is_some_and(|window| !crate::engine::runs(&window))
            })
            .map(|terminal| TerminalId::from(terminal.id.as_str())),
    );
    Repaired {
        layout: repaired.layout,
        kill,
    }
}

/// Whether this process is surely gone, which only its own computer can tell.
fn is_gone(by: &Writer) -> bool {
    // Two clients can work the time out in two ways.
    let same = |started: u64| started.abs_diff(by.started_ms) <= 2_000;
    crate::engine::computer() == Some(by.computer.as_str())
        && !crate::platform::process_started_ms(by.pid).is_some_and(same)
}

/// Whether there is nothing to repair.
pub(crate) fn fits(layout: &Layout, live: &[LiveTerminal], now_ms: u64) -> bool {
    let repaired = repair(layout, live, now_ms);
    repaired.layout == *layout && repaired.kill.is_empty()
}
