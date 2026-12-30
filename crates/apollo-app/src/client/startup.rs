use super::*;

/// Runs the thin client and enters the main event loop.
pub fn run_client(workspace: Option<String>) -> io::Result<()> {
    run_client_with_mode(None, None, "connecting to server", workspace)
}

/// The state that a terminal shown alone comes from is in this process.
pub(super) fn start_engine() -> io::Result<()> {
    if crate::core::in_use() {
        crate::engine::start(crate::engine::Role::Command)?;
    }
    Ok(())
}

#[cfg(unix)]
pub fn run_terminal_attach(terminal_id: String, takeover: bool) -> io::Result<()> {
    start_engine()?;
    run_client_with_mode(
        Some((terminal_id, takeover)),
        Some(AttachEscapeState::default()),
        "attaching to terminal",
        None,
    )
}

#[cfg(windows)]
pub fn run_terminal_attach(_terminal_id: String, _takeover: bool) -> io::Result<()> {
    debug_assert!(!crate::platform::capabilities().direct_terminal_attach);
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "direct terminal attach is not supported on Windows yet",
    ))
}
