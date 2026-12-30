//! Remote-host side of the SSH stdio bridge.

use std::io;

pub(crate) fn run_remote_client_bridge(args: &[String]) -> io::Result<()> {
    let idle_timeout = match args {
        [] => false,
        [option]
            if option == "--idle-timeout-v1"
                && crate::platform::REMOTE_BRIDGE_IDLE_TIMEOUT_SUPPORTED =>
        {
            true
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported remote client bridge option",
            ))
        }
    };
    // The window is on the other computer; everything behind it is here.
    crate::logging::started();
    crate::engine::start(crate::engine::Role::Window)?;

    let socket_path = crate::server::socket_paths::client_socket_path();
    let stream = crate::ipc::connect_local_stream(&socket_path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "failed to connect to remote Apollo client socket {}: {err}",
                socket_path.display()
            ),
        )
    })?;

    let result = crate::platform::forward_remote_bridge_stdio(stream, idle_timeout);
    crate::logging::ended("the window on the other computer left");
    result
}
