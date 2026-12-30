//! The layout that Apollo TUI and the Apollo app share: the document `apollo.layout` in
//! apollo-core. Workspaces have tabs, a tab has a tree of splits, and a pane in it has a program
//! of core or something that only one of the two knows.
//!
//! Nothing here draws, waits or calls core. [`Intent`] is what a person did: it is data, so when
//! somebody else changed the document meanwhile, it is applied again to the new one. [`repair`]
//! brings the layout and the living programs together again. Both give a new [`Layout`] and the
//! programs to end, in this order: write the layout, then end them.
//!
//! A program is never ended or lost by a crash, a lost answer or a second writer: before one starts
//! its pane is in `pending`, before one ends it is in `closing`, and when one ended by itself its
//! place is in `ended`.

pub mod ids;
mod intent;
mod layout;
mod process;
mod repair;

pub use intent::{Done, Intent, Made, Refused, Spot, What};
pub use layout::*;
pub use process::{gone, process, Process};
pub use repair::*;
