//! The files that Apollo keeps: the installed plugins, and for `apollo import` those in which the
//! server of v0.5.8 saved a session.

mod io;
pub mod plugin_registry;
mod snapshot;

pub(crate) use self::io::read_saved;
#[cfg(test)]
pub(crate) use self::snapshot::parse_snapshot;
pub use self::snapshot::{
    DetachedAgentSnapshot, DirectionSnapshot, LayoutSnapshot, PaneSnapshot, SessionSnapshot,
    TabSnapshot, WorkspaceSnapshot,
};
