use std::io;
use std::path::PathBuf;
use std::sync::{
    atomic::AtomicBool,
    Arc,
};
use std::time::{Duration, Instant};

use super::attach::SshStdioBridge;

pub(crate) struct SavedSshBridge {
    bridge: SshStdioBridge,
}

impl SavedSshBridge {
    /// Why its process ended, if it did.
    pub(crate) fn reported_failure(&self) -> Option<io::Error> {
        self.bridge.reported_failure()
    }
}

pub(crate) struct SavedSshStream {
    pub(crate) stream: crate::ipc::LocalStream,
    pub(crate) bridge: SavedSshBridge,
}

/// Connects this window to a machine that core knows. A process of its own on this computer works
/// on the machine, as one process works on one core.
pub(crate) fn connect_machine(id: &str, cancelled: Arc<AtomicBool>) -> io::Result<SavedSshStream> {
    validate_profile_path_id(id)?;
    connect_engine(id, vec!["--on".into(), id.into()], cancelled)
}

/// The same for this computer, when the engine of the window itself has ended.
pub(crate) fn connect_here(cancelled: Arc<AtomicBool>) -> io::Result<SavedSshStream> {
    const NO_MACHINE: &str = "00000000000000000000000000000000";
    connect_engine(NO_MACHINE, vec!["--here".into()], cancelled)
}

/// Starts a process that works at `place` when somebody connects to `path`.
pub(super) fn engine_bridge(
    place: Vec<String>,
    path: PathBuf,
    cancelled: Arc<AtomicBool>,
) -> io::Result<SshStdioBridge> {
    let program = std::env::current_exe()?;
    SshStdioBridge::start_program(
        move || {
            let mut command = std::process::Command::new(&program);
            command.arg("remote-client-bridge").args(&place);
            crate::platform::configure_background_command(&mut command);
            Ok(command)
        },
        path,
        cancelled,
    )
}

fn connect_engine(
    id: &str,
    place: Vec<String>,
    cancelled: Arc<AtomicBool>,
) -> io::Result<SavedSshStream> {
    let path = saved_bridge_path(id);
    let bridge = engine_bridge(place, path.clone(), Arc::clone(&cancelled))?;
    let stream = crate::ipc::connect_local_stream_cancellable(
        &path,
        &cancelled,
        Instant::now() + Duration::from_secs(5),
    )?;
    Ok(SavedSshStream {
        stream,
        bridge: SavedSshBridge { bridge },
    })
}

pub(crate) fn saved_ssh_failure_needs_attention(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::InvalidInput
            | io::ErrorKind::InvalidData
            | io::ErrorKind::NotFound
            | io::ErrorKind::PermissionDenied
            | io::ErrorKind::Unsupported
    ) {
        return true;
    }
    let message = error.to_string().to_ascii_lowercase();
    [
        "needs a login",
        "is too old; update it",
        "permission denied",
        "host key verification failed",
        "remote host identification has changed",
        "no matching host key",
        "unsupported remote platform",
        "protocol",
        "handshake",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

fn saved_bridge_path(profile_id: &str) -> PathBuf {
    let pid = std::process::id();
    let readable = format!("apollo-ssh-{pid}-{profile_id}.sock");
    let short = format!("apollo-s-{pid}-{}.sock", &profile_id[..16]);
    crate::platform::remote_bridge_endpoint_path(&readable, &short)
}

fn validate_profile_path_id(profile_id: &str) -> io::Result<()> {
    if profile_id.len() == 32
        && profile_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid SSH endpoint profile id",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_paths_use_profile_identity_not_target_or_session() {
        let first = saved_bridge_path("0123456789abcdef0123456789abcdef");
        let second = saved_bridge_path("fedcba9876543210fedcba9876543210");
        assert_ne!(first, second);
        assert!(!first.to_string_lossy().contains("example.com"));
        assert!(!first.to_string_lossy().contains("default"));
    }

    #[test]
    fn prompt_and_compatibility_failures_require_attention() {
        for message in [
            "Permission denied (publickey)",
            "Host key verification failed",
            "handshake rejected",
        ] {
            assert!(saved_ssh_failure_needs_attention(&io::Error::other(
                message
            )));
        }
        assert!(!saved_ssh_failure_needs_attention(&io::Error::new(
            io::ErrorKind::TimedOut,
            "network timed out"
        )));
    }
}
