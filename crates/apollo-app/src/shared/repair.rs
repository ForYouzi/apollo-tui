//! Bring the layout and the living terminals together again. The rules are those of the crate
//! `apollo-layout`; what only this program has is here.

pub(crate) use apollo_layout::{
    is_old, label_changes, leaving_labels, missing_labels, sent_back_labels, start_labels, Labels, LiveTerminal, BY_LABEL, DETACHED_LABEL, FOR_SPACE_LABEL, LIMIT_MS, OP_LABEL, PANE_LABEL,
};

use serde_json::Value;

use super::layout::Layout;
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
    let seen = apollo_layout::Seen {
        live: live.to_vec(),
        now_ms,
        gone: crate::engine::computer()
            .map(|computer| apollo_layout::gone(layout, computer))
            .unwrap_or_default(),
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

/// Whether there is nothing to repair.
pub(crate) fn fits(layout: &Layout, live: &[LiveTerminal], now_ms: u64) -> bool {
    let repaired = repair(layout, live, now_ms);
    repaired.layout == *layout && repaired.kill.is_empty()
}

/// Those of `all`, as core lists them, that have a place and would end with whoever started them,
/// or not come back with core: whoever gave them the place died before it kept them.
pub(crate) fn not_kept<'a>(layout: &Layout, all: &'a Value) -> Vec<&'a str> {
    let named = layout.terminals();
    let all = all.as_array().into_iter().flatten();
    all.filter(|record| record["state"] == "live")
        .filter(|record| record["keep"] != true || record["die_with_parent"] == true)
        .filter_map(|record| record["address"].as_str())
        .filter(|terminal| named.contains(terminal))
        .collect()
}

/// Whether somebody starts a program right now. A repair counts the same way: what is old, or of a
/// process that is gone, is no start any more.
pub(crate) fn is_starting(layout: &Layout, now_ms: u64) -> bool {
    let starts = layout.pending.values().filter(|entry| entry.content.is_some());
    let mut young = starts.filter(|entry| !is_old(entry.since_ms, now_ms)).peekable();
    if young.peek().is_none() {
        return false;
    }
    let gone = crate::engine::computer()
        .map(|computer| apollo_layout::gone(layout, computer))
        .unwrap_or_default();
    young.any(|entry| entry.by.as_ref().is_none_or(|by| !gone.contains(by)))
}
