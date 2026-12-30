use super::*;

/// Where background work reports to the event loop.
pub(in crate::client) type ClientEndpointEvents = tokio::sync::mpsc::Sender<ClientLoopEvent>;

/// Internal events for the client event loop.
pub(super) enum ClientLoopEvent {
    /// Keys that waited for what they are for.
    TypedAhead(Vec<crate::raw_input::RawInputEvent>),
    #[cfg(unix)]
    StdinInput(Vec<u8>),
    #[cfg(unix)]
    PixelMouse(Vec<u8>, crate::input::mouse::HostGeometry),
    #[cfg(unix)]
    DirectGraphicsResponse(direct_graphics::Response),
    #[cfg(windows)]
    StdinEvents(Vec<crate::protocol::ClientInputEvent>),
    #[cfg(windows)]
    NotificationActivated(shell::ClientSystemNotificationTarget),
    Resize(u16, u16, u32, u32, bool),
    TerminalUnavailable(io::Error),
    ServerMessage {
        endpoint_id: endpoint::ClientEndpointId,
        generation: u64,
        message: Box<ServerMessage>,
    },
    ServerDisconnected {
        endpoint_id: endpoint::ClientEndpointId,
        generation: u64,
    },
    EndpointSupervisor(endpoint::EndpointSupervisorEvent),
    EndpointCatalog(Result<Vec<endpoint::SavedSshEndpoint>, String>),
    /// Core has a line to this machine again.
    MachineConnected(endpoint::ProfileId),
    HostPower(crate::platform::HostPowerEvent),
    ActivateEndpoint {
        expected: Option<shell::NavigatorStamp>,
        endpoint_id: endpoint::ClientEndpointId,
        target: Option<shell::ClientEndpointFocusTarget>,
        /// A superseded handoff deliberately starts a fresh target-on epoch even when source and
        /// latest target have the same identity after restoration.
        force: bool,
    },
    /// Path existence answers from the `apollo-link-stat` worker.
    HostLinkPaths(Vec<(std::path::PathBuf, bool)>),
    /// Whether the focused pane's folder may go to the host (`host_cwd`).
    HostCwd(super::host_cwd::HostCwdAnswer),
    /// Adding, signing in to or removing a machine from the command palette.
    Machine(super::machine_setup::MachineEvent),
    Timer,
}
