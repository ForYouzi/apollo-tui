//! The client of apollo-core, the program that keeps terminals alive.
//!
//! `connection` speaks core's protocol over `apollo-core connect`, `find` looks for the program,
//! `terminal` is one attached terminal, and `sessions` says which cores there are and ends what
//! Apollo has in them. Core's API: its wiki page API, and `apc schema`.

mod connection;
mod find;
mod kept;
pub(crate) mod machines;
pub(crate) mod sessions;
mod terminal;
mod typed;

use std::sync::{Arc, OnceLock};

pub(crate) use connection::{Asked, Core, CoreError, Stream, Viewer, GENERATION};
pub(crate) use find::{
    find, program_in_use, start, PROGRAM_VARIABLE, SESSION_VARIABLE,
    SOCKET_VARIABLE,
};
pub(crate) use typed::PAUSE;
pub(crate) use terminal::{
    end_own, home_will_do, kill, put, run, run_own, set_pane_shell, take_left_folder, type_steps,
    Attach, CoreTerminal, Launch, Part,
};

/// The program of core, for a command that has no call.
pub(crate) fn command() -> Result<std::process::Command, CoreError> {
    find::program(None)
}

static CORE: OnceLock<Arc<Core>> = OnceLock::new();

/// Connects this process to the core of its session, which starts if none runs.
pub(crate) fn connect() -> Result<Arc<Core>, CoreError> {
    if let Some(core) = CORE.get() {
        return Ok(core.clone());
    }
    let core = Core::connect(machines::command()?)?;
    match machines::elsewhere() {
        Some(machine) => machine.works_here(&core)?,
        None => crate::engine::is_on(core.id()),
    }
    crate::logging::rare(format_args!("connected to apollo-core"));
    Ok(CORE.get_or_init(|| core).clone())
}

/// Another connection to the same core, for commands that end when it closes.
pub(crate) fn connect_apart() -> Result<Arc<Core>, CoreError> {
    Core::connect(machines::command()?)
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
