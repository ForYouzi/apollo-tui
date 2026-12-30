//! The client of apollo-core, the program that keeps terminals alive.
//!
//! `connection` speaks core's protocol over `apollo-core connect`, `find` looks for the program,
//! `terminal` is one attached terminal, and `sessions` says which cores there are and ends what
//! Apollo has in them. Core's API: its wiki page API, and `apc schema`.

mod connection;
mod find;
pub(crate) mod sessions;
mod terminal;
mod typed;

use std::sync::{Arc, OnceLock};

pub(crate) use connection::{Core, CoreError, Stream, Viewer, GENERATION};
pub(crate) use find::{
    find, install_command, program_in_use, start, PROGRAM_VARIABLE, SESSION_VARIABLE,
    SOCKET_VARIABLE,
};
pub(crate) use terminal::{
    end_own, kill, put, run, run_own, type_steps, Attach, CoreTerminal, Launch, Part,
};

static CORE: OnceLock<Arc<Core>> = OnceLock::new();

/// Connects this process to the core of its session, which starts if none runs.
pub(crate) fn connect() -> Result<Arc<Core>, CoreError> {
    if let Some(core) = CORE.get() {
        return Ok(core.clone());
    }
    let core = Core::connect(find::command(None)?)?;
    crate::logging::rare(format_args!("connected to apollo-core"));
    Ok(CORE.get_or_init(|| core).clone())
}

/// Another connection to the same core, for commands that end when it closes.
pub(crate) fn connect_apart() -> Result<Arc<Core>, CoreError> {
    Core::connect(find::command(None)?)
}

/// Whether this process runs on core. The server of before stays behind a variable until nothing
/// needs it any more.
pub(crate) fn in_use() -> bool {
    std::env::var_os("APOLLO_OLD_SERVER").is_none()
}

/// The core this process runs on, once [`connect`] succeeded.
pub(crate) fn active() -> Option<&'static Arc<Core>> {
    CORE.get()
}
