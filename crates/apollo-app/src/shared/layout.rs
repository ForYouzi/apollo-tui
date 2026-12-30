//! The document `apollo.layout`, which the Apollo app shares. Its format and its rules are the crate
//! `apollo-layout`; here is what the state of this program needs of it.

pub(crate) use apollo_layout::ids::{pane_number, split_pane_id, tab_number};
pub(crate) use apollo_layout::{
    Closing, Detached, Extra, Layout, Pane, Pending, Plugin, Space, Split, Tab, Tree, Worktree,
    Writer, DOCUMENT,
};

/// The program of a pane. The state only gets panes that have one.
pub(crate) fn program(pane: &Pane) -> &str {
    pane.terminal.as_deref().unwrap_or_default()
}
