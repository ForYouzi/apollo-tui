//! The process that works for a window whose own engine is elsewhere. For another machine it runs
//! on this computer, and its core is the one there.

use std::io;

/// `--on <machine>`, or `--here` when the engine of the window itself has ended. A window of
/// v0.5.8 on another computer runs it through SSH without either.
pub(crate) fn run_remote_client_bridge(args: &[String]) -> io::Result<()> {
    let (ours, idle_timeout) = match args {
        [] => (false, false),
        [option]
            if option == "--idle-timeout-v1"
                && crate::platform::REMOTE_BRIDGE_IDLE_TIMEOUT_SUPPORTED =>
        {
            (false, true)
        }
        [option] if option == "--here" => (true, false),
        [option, machine] if option == "--on" => {
            work_on(machine)?;
            (true, false)
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "this command is for windows of Apollo only",
            ))
        }
    };
    crate::logging::started();
    crate::engine::start(crate::engine::Role::Window)?;

    let socket_path = crate::server::socket_paths::client_socket_path();
    let stream = crate::ipc::connect_local_stream(&socket_path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "cannot connect to the engine at {}: {err}",
                socket_path.display()
            ),
        )
    })?;

    if ours {
        // What came before this line is not for the window.
        println!("\n{}", super::attach::REMOTE_OUTPUT_READY_MARKER);
    }
    let result = crate::platform::forward_remote_bridge_stdio(stream, idle_timeout);
    crate::logging::ended("its window left");
    result
}

/// Lets this process work on the machine with this id.
fn work_on(id: &str) -> io::Result<()> {
    use crate::core::machines;
    let home = machines::home()?;
    let machine = machines::reached(&home, id)?;
    Ok(machines::work_on(&home, machine)?)
}

/// Ends this process, and says why to the one that started it.
pub(crate) fn end_lost(machine: &str) {
    eprintln!("the connection to {machine} is lost");
    std::process::exit(1);
}
