//! Internal app events delivered via channel.
//!
//! Background tasks (PTY child watchers, future hook listeners, etc.) send
//! events to the main loop through this channel. No polling needed.

use std::time::Instant;

use crate::app::{RepositoryLease, WorktreeSubject};
use crate::detect::{Agent, AgentState, ProgramStatus};
use crate::layout::PaneId;
use crate::workspace::{GitStatusCacheEntry, WorkspaceGitStatus};

#[derive(Debug)]
pub struct ApiWorktreeAddRequest {
    pub id: String,
    pub operation_id: u64,
    pub checkout_key: std::path::PathBuf,
    pub source_workspace_id: Option<String>,
    pub source_existing_membership: Option<crate::workspace::WorktreeSpaceMembership>,
    pub source_checkout_path: std::path::PathBuf,
    pub source_repo_root: std::path::PathBuf,
    pub repo_key: String,
    pub repo_name: String,
    pub label: Option<String>,
    pub focus: bool,
    pub respond_to: std::sync::mpsc::Sender<String>,
    pub(crate) lease: Option<RepositoryLease>,
}

#[derive(Debug)]
pub struct WorktreeAddResult {
    pub path: std::path::PathBuf,
    pub api_request: Option<ApiWorktreeAddRequest>,
    pub result: Result<(), String>,
}

#[derive(Debug)]
pub struct ApiWorktreeRemoveRequest {
    pub id: String,
    pub operation_id: u64,
    pub checkout_key: std::path::PathBuf,
    /// The panes that go with the checkout.
    pub panes: Vec<crate::layout::PaneId>,
    /// Those of them whose programs ended before.
    pub shutdown_panes: Vec<crate::layout::PaneId>,
    pub respond_to: std::sync::mpsc::Sender<String>,
    pub(crate) lease: Option<RepositoryLease>,
}

/// A request to add or remove a worktree, whose turn it is.
#[derive(Debug)]
pub struct WorktreeTurn {
    pub request: crate::api::schema::Request,
    pub respond_to: std::sync::mpsc::Sender<String>,
    pub(crate) about: WorktreeSubject,
    pub(crate) lease: RepositoryLease,
}

#[derive(Debug)]
pub struct WorktreeRemoveResult {
    pub workspace_id: String,
    pub path: std::path::PathBuf,
    pub workspace: Option<Box<crate::api::schema::WorkspaceInfo>>,
    pub worktree: Option<Box<crate::api::schema::WorktreeInfo>>,
    pub forced: bool,
    pub api_request: Option<ApiWorktreeRemoveRequest>,
    pub result: Result<(), String>,
}

#[derive(Debug)]
pub struct WorktreeReadResult {
    // Keep the slot until completion is consumed, including time queued on the app loop.
    pub(crate) _permit: tokio::sync::OwnedSemaphorePermit,
    pub(crate) client_local: bool,
    pub(crate) request: crate::api::schema::Request,
    pub(crate) source_workspace_id: Option<String>,
    pub(crate) source_cwd: Option<std::path::PathBuf>,
    pub(crate) result: Result<WorktreeReadData, (String, String)>,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

#[derive(Debug)]
pub(crate) struct WorktreeReadData {
    pub source_checkout_path: std::path::PathBuf,
    pub source_repo_root: std::path::PathBuf,
    pub repo_key: String,
    pub repo_name: String,
    pub entries: Vec<crate::worktree::ExistingWorktree>,
}

/// What this process hears from core.
#[derive(Debug)]
pub(crate) enum CoreNews {
    /// The shared layout has another version.
    Layout,
    /// Another shared document has another version: its name.
    Document(String),
    /// The document about a window: its name, and what core has under it.
    Window(String, Box<serde_json::Value>),
    /// A terminal changed: its address, what happened, and core's data about it.
    Terminal(String, String, Box<serde_json::Value>),
    /// The processes of a terminal, or none when core couldn't tell.
    Processes(
        crate::terminal::TerminalId,
        Option<crate::detect::processes::Processes>,
    ),
    /// The records of all terminals, after some news were lost.
    Terminals(Box<serde_json::Value>),
    /// Some news were lost.
    Missed,
    /// The machine of this process is out of reach for some time already.
    Away,
    /// Nobody told what this version of the layout means.
    Silent(u64),
    /// The connection was lost and is back, perhaps to a core that started again.
    Reconnected,
    /// An event for the subscribers of all processes.
    Event(Box<serde_json::Value>),
    /// Another process asks a window for something.
    Ask(Box<serde_json::Value>),
    /// A window answers.
    Reply(Box<serde_json::Value>),
    /// Another process tells all others something: the topic, and its data.
    Told(String, Box<serde_json::Value>),
    /// A terminal that this process ended is gone.
    Gone(crate::terminal::TerminalId),
    /// The program of this terminal, which a pane or a detached agent has, is over.
    Ended(crate::terminal::TerminalId),
    /// The program of this terminal was lost; the terminal waits.
    Lost(crate::terminal::TerminalId),
    /// What came of a terminal that waited.
    Recovered(crate::terminal::TerminalId, crate::app::recovery::Outcome),
}

/// An event from a background task to the main loop.
#[derive(Debug)]
pub enum AppEvent {
    /// Core told something.
    Core(CoreNews),
    /// A pane's child process exited.
    PaneDied {
        pane_id: PaneId,
        exit_reason: crate::platform::ChildExitReason,
    },
    /// A worktree-removal runtime could not be restored normally.
    WorktreeRuntimeRestoreFailed { pane_id: PaneId, operation_id: u64 },
    /// Process detection identified an agent before its screen state was confirmed.
    AgentProcessDetected {
        pane_id: PaneId,
        agent: Agent,
        observed_at: Instant,
    },
    /// An existing process probe observed a changed foreground executable or shell.
    TerminalCommandObserved {
        pane_id: PaneId,
        observation: crate::terminal::command::CommandObservation,
        observed_at: Instant,
    },
    /// The current Codex input screen is visible during managed startup.
    CodexPromptObserved { pane_id: PaneId, ready: bool },
    /// Fallback detector state changed in a pane.
    StateChanged {
        pane_id: PaneId,
        agent: Option<Agent>,
        state: AgentState,
        visible_blocker: bool,
        visible_working: bool,
        process_exited: bool,
        observed_at: Instant,
    },
    /// The pane program reported a root status or relinquished status authority.
    ProgramStatusChanged {
        pane_id: PaneId,
        status: Option<ProgramStatus>,
        live_background_agent: Option<Agent>,
        observed_at: Instant,
    },
    /// Hook-authoritative agent state was reported for a pane.
    HookStateReported {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        state: AgentState,
        message: Option<String>,
        seq: Option<u64>,
        session_ref: Option<crate::agent_resume::AgentSessionRef>,
    },
    /// Agent session identity was reported without state authority.
    AgentSessionReported {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        seq: Option<u64>,
        session_ref: Option<crate::agent_resume::AgentSessionRef>,
        session_start_source: Option<String>,
    },
    /// A reporter supplied the command that resumes its own session.
    AgentResumeReported {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        seq: Option<u64>,
        argv: Vec<String>,
    },
    /// A pane held by a self-reported agent is back at its idle shell.
    ReportedAgentShellReturned {
        pane_id: PaneId,
        live_background_agent: Option<Agent>,
        observed_at: std::time::Instant,
    },
    /// Display-only agent metadata was reported for a pane.
    HookMetadataReported {
        pane_id: PaneId,
        source: String,
        agent_label: Option<String>,
        applies_to_source: Option<String>,
        title: Option<String>,
        display_agent: Option<String>,
        state_labels: std::collections::HashMap<String, String>,
        clear_title: bool,
        clear_display_agent: bool,
        clear_state_labels: bool,
        seq: Option<u64>,
        ttl: Option<std::time::Duration>,
    },
    /// Hook authority was explicitly cleared for a pane.
    HookAuthorityCleared {
        pane_id: PaneId,
        source: Option<String>,
        seq: Option<u64>,
    },
    /// The current detected agent gracefully released this pane back to the shell.
    HookAgentReleased {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        known_agent: Option<Agent>,
        seq: Option<u64>,
    },
    /// A new version is available through the active installation manager.
    UpdateReady {
        version: String,
        install_command: String,
    },
    /// Remote agent detection manifest update check finished.
    AgentDetectionManifestsUpdated {
        updated: Vec<crate::detect::manifest_update::ManifestUpdateCommit>,
        activated: Vec<crate::detect::Agent>,
        status: crate::detect::manifest_update::ManifestUpdateStatus,
    },
    /// A pane child emitted one or more executable BEL characters.
    /// The host-facing process forwards them to its outer terminal.
    TerminalBell { count: u16 },
    /// A pane child emitted a valid OSC 52 clipboard write. The main loop
    /// re-emits it through apollo's own clipboard writer.
    ClipboardWrite { content: Vec<u8> },
    /// A pane child reported its shell current directory through terminal
    /// metadata such as OSC 7.
    TerminalCwdReported {
        pane_id: PaneId,
        cwd: std::path::PathBuf,
    },
    /// Background git status refresh completed for workspaces.
    GitStatusRefreshed {
        results: Vec<WorkspaceGitStatus>,
        cache_updates: Vec<(std::path::PathBuf, GitStatusCacheEntry)>,
    },
    /// Background validation of a saved membership after session restore.
    RestoredWorktreeSpaceChecked {
        workspace_id: String,
        expected: crate::workspace::WorktreeSpaceMembership,
        valid: bool,
    },
    /// A configured tab bar status command finished.
    TabBarCommandFinished {
        generation: u64,
        segment_index: usize,
        result: Result<Option<String>, String>,
    },
    /// How it is with the hooks of the agents on the other machine.
    HooksSeen(Vec<crate::integration::IntegrationRecommendation>),
    /// Git was asked about what a request to add or remove a worktree needs.
    WorktreeAsked(Box<(crate::api::schema::Request, std::sync::mpsc::Sender<String>)>),
    /// No other process works on the repository now.
    WorktreeTurn(Box<WorktreeTurn>),
    /// Background `git worktree add` completed.
    WorktreeAddFinished(Box<WorktreeAddResult>),
    /// Background `git worktree remove` completed.
    WorktreeRemoveFinished(Box<WorktreeRemoveResult>),
    /// Background worktree discovery completed for an API list/open request.
    WorktreeReadFinished(Box<WorktreeReadResult>),
    /// The shell said which agents it finds.
    InstalledAgentsFound(crate::protocol::endpoint::InstalledAgents),
    MessageAnswered(crate::app::asked_agents::MessageAnswer),
    /// Something that this window asked for did not work.
    NotDone { title: String, why: String },
}
