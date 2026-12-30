//! The layout that all apollo processes share, a document in apollo-core.
//!
//! Every process has its own `AppState`. The document is the truth: `apply`
//! brings it into the state, `capture` writes the state back, and `sync` runs
//! a change with the version check.
//!
//! A program is never ended or lost by a crash, a lost answer or a second writer. These are
//! the states of a pane with its program. Each step is one write of the document, and
//! `tests/crash.rs` cuts every one of them short at each call to core.
//!
//! | From | To | Who | On disk before |
//! |---|---|---|---|
//! | nothing | pending | a change | the pane id is used up, and `pending` has it |
//! | pending | placed | the same change | the pane is there and `pending` has it no more, in one write |
//! | pending | placed | a repair, once its process is gone or after 60 s | the same; the label `apollo.op` tells which terminal it is |
//! | placed | held | who removes its worktree | `pending` has the pane, which stays; then its program ends |
//! | held | placed, closing | the same, or a repair after 60 s when its owner is gone | a new terminal in the pane, or the pane is gone |
//! | placed | placed elsewhere, detached | a change | the new place, with the same terminal |
//! | placed, detached | closing | a change | the pane is gone and `closing` has the terminal, in one write |
//! | closing | gone | who closed it, or a repair after 60 s | `closing` has it, and no pane does |
//! | gone | forgotten | who saw it end | core said that the terminal ended |
//! | placed | ended | who saw it end, or a repair | `ended` has its old place, in the same write; core keeps the terminal |
//! | ended | placed as before | a repair | core has the terminal again: it ended only because the computer shut down |
//! | ended | closing | a repair, after 60 s | core was asked and doesn't have it |
//! | placed | waiting, running | core started again | nothing: the pane keeps its place and terminal |
//! | without a place | placed | a repair, after 60 s | the label `apollo.pane` says that it is ours |
//!
//! When core started again during a change, its layout can be older than what a person saw.
//! Then the change ends no program that it started: a repair gives it a place.

pub(crate) mod agents;
pub(crate) mod apply;
pub(crate) mod capture;
pub(crate) mod clock;
pub(crate) mod conversation;
pub(crate) mod events;
pub(crate) use apollo_agents::names as given_names;
pub(crate) mod hooks;
pub(crate) mod layout;
pub(crate) mod lease;
pub(crate) mod metadata;
pub(crate) mod names;
pub(crate) mod records;
pub(crate) mod repair;
pub(crate) mod sync;
mod unseen;

#[cfg(test)]
mod tests;
