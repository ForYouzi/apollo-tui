use std::io;
use std::path::{Path, PathBuf};

/// The socket of the engine that a window shows, if that is not its own: `--remote` sets it.
pub const CLIENT_SOCKET_PATH_ENV_VAR: &str = "APOLLO_CLIENT_SOCKET_PATH";

/// Socket permission mode (owner read/write only).
const SOCKET_PERMISSION_MODE: u32 = 0o600;

/// Where the client of this process finds the engine that it shows.
pub fn client_socket_path() -> PathBuf {
    if let Some(folder) = crate::engine::folder() {
        return folder.join("apollo-client.sock");
    }
    std::env::var_os(CLIENT_SOCKET_PATH_ENV_VAR).map_or_else(session_socket_path, PathBuf::from)
}

/// The same for every process of a session. What a window remembers has its name from it.
pub(crate) fn session_socket_path() -> PathBuf {
    crate::session::data_dir_for(crate::session::active_name().as_deref())
        .join("apollo-client.sock")
}

/// Prepares a socket path for binding: creates parent directories,
/// removes stale socket files where no server is listening, and rejects live
/// sockets that are already in use.
pub(crate) fn prepare_socket_path(path: &Path) -> io::Result<()> {
    crate::ipc::prepare_socket_path(path, |path| {
        format!(
            "apollo server is already running (socket busy at {})",
            path.display()
        )
    })
}

/// Restricts socket file permissions to owner-only (0o600).
pub(crate) fn restrict_socket_permissions(path: &Path) -> io::Result<()> {
    crate::ipc::restrict_socket_permissions(path, SOCKET_PERMISSION_MODE)
}
