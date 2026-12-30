//! The client of apollo-core, the program that keeps terminals alive.
//!
//! `connection` speaks core's protocol over `apollo-core connect`, `find` looks for the program,
//! `terminal` is one attached terminal, `events` are the topics of other processes, and `sessions`
//! says which cores there are and ends what Apollo has in them. Core's API: its wiki page API, and
//! `apc schema`.

mod connection;
mod events;
mod find;
pub(crate) mod sessions;
mod terminal;

use std::sync::{Arc, OnceLock};

pub(crate) use connection::{Core, CoreError, Stream, Viewer, GENERATION};
pub(crate) use events::follow_topics;
pub(crate) use find::{find, start, INSTALL_COMMAND, SESSION_VARIABLE, SOCKET_VARIABLE};
pub(crate) use terminal::{run, Attach, CoreTerminal, Launch};

/// Whether Apollo runs on core. Until everything works, a variable switches it on.
pub(crate) fn enabled() -> bool {
    std::env::var_os("APOLLO_ON_CORE").is_some()
}

static CORE: OnceLock<Arc<Core>> = OnceLock::new();

/// Connects this process to the core of its session, which starts if none runs.
pub(crate) fn connect() -> Result<Arc<Core>, CoreError> {
    if let Some(core) = CORE.get() {
        return Ok(core.clone());
    }
    let core = Core::connect(find::command(None)?)?;
    Ok(CORE.get_or_init(|| core).clone())
}

/// The core this process runs on, once [`connect`] succeeded.
pub(crate) fn active() -> Option<&'static Arc<Core>> {
    CORE.get()
}
