//! Session persistence — save/restore workspaces, layouts, and working directories.
//!
//! Stored at `~/.config/apollo/session.json`.
//! Optional pane screen history is stored separately at `session-history.json`.
//! Installed plugins are persisted separately, see `plugin_registry`.

mod io;
pub mod plugin_registry;
mod restore;
mod snapshot;
mod writer;

pub(crate) use self::io::{load_with_provenance, read_saved};
#[cfg(test)]
pub(crate) use self::snapshot::parse_snapshot;
pub use self::io::{clear_history, load_history};
#[cfg(test)]
pub use self::io::load;
#[cfg(test)]
pub use self::restore::restore;
#[cfg(unix)]
pub(crate) use self::restore::{handoff_pane_aliases_with_detached, restore_handoff_with_detached};
pub(crate) use self::restore::{restore_with_detached, restored_worktree_space_membership};
#[cfg(test)]
pub use self::snapshot::capture;
pub(crate) use self::snapshot::{capture_history_with_detached, capture_with_detached};
pub use self::snapshot::{
    DetachedAgentSnapshot, DirectionSnapshot, LayoutSnapshot, PaneSnapshot,
    SessionHistorySnapshot, SessionSnapshot, TabSnapshot, WorkspaceSnapshot,
};
pub(crate) use self::writer::SessionWriter;
