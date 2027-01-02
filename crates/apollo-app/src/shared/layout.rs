//! The document `apollo.layout`, which the Apollo app shares. Its format and its rules are the crate
//! `apollo-layout`; here is what the state of this program needs of it.

pub(crate) use apollo_layout::ids::{pane_number, tab_number};
#[cfg(test)]
pub(crate) use apollo_layout::{Intent, What};
pub(crate) use apollo_layout::{
    Closing, Detached, Extra, Layout, Pane, Pending, Plugin, Space, Split, Spot, Tab, Tree, Worktree,
    Writer, DOCUMENT,
};

/// The program of a pane, or what it shows. The state only gets panes that have either, see
/// `unseen`.
pub(crate) fn program(pane: &Pane) -> &str {
    pane.terminal.as_deref().unwrap_or_default()
}
