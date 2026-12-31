//! Client-only labels from optional endpoint facts, shared by both sidebar views.
use super::*;
use crate::api::schema::TerminalCommandStatus;
use std::time::{Duration, Instant};

pub(in crate::client::shell) fn native_name<'a>(endpoint: &'a ClientShellEndpoint, pane_id: &str) -> &'a str {
    session_name(
        endpoint
            .facts
            .as_deref()
            .and_then(|facts| facts.agent_details.get(pane_id))
            .and_then(|details| details.native_name.as_deref()),
    )
}

/// The first reported name that is neither blank nor the row's own label.
fn reported<'a>(label: &str, candidates: &[Option<&'a str>]) -> Option<&'a str> {
    candidates
        .iter()
        .flatten()
        .copied()
        .find(|name| !name.trim().is_empty() && name.trim() != label.trim())
}

/// A reported name shown only when the native session name is missing.
pub(in crate::client::shell) fn agent_fallback<'a>(
    endpoint: &ClientShellEndpoint,
    agent: &'a crate::protocol::ClientShellAgent,
) -> Option<&'a str> {
    let native = endpoint
        .facts
        .as_deref()
        .and_then(|facts| facts.agent_details.get(&agent.pane_id))
        .and_then(|details| details.native_name.as_deref());
    native.is_none().then(|| {
        reported(
            short_name(endpoint.facts.as_deref(), agent),
            &[
                agent.title.as_deref(),
                agent.terminal_title_stripped.as_deref(),
                agent.terminal_title.as_deref(),
            ],
        )
    })?
}

pub(in crate::client::shell) fn agent_detail<'a>(
    endpoint: &'a ClientShellEndpoint,
    agent: &'a crate::protocol::ClientShellAgent,
) -> &'a str {
    agent_fallback(endpoint, agent).unwrap_or_else(|| native_name(endpoint, &agent.pane_id))
}

/// Detached agents carry no terminal titles, so only `title` can stand in.
pub(in crate::client::shell) fn detached_fallback(
    agent: &crate::api::schema::DetachedAgentInfo,
) -> Option<&str> {
    agent
        .native_session_name
        .is_none()
        .then(|| reported(detached_agent_label(agent), &[agent.title.as_deref()]))?
}

pub(in crate::client::shell) fn detached_detail(
    agent: &crate::api::schema::DetachedAgentInfo,
) -> &str {
    detached_fallback(agent)
        .unwrap_or_else(|| session_name(agent.native_session_name.as_deref()))
}

pub(in crate::client::shell) fn session_name(name: Option<&str>) -> &str {
    match name {
        None => "Session name unavailable",
        Some("") => "Unnamed session",
        Some(name) => name,
    }
}

pub(in crate::client::shell) fn detached_workspace<'a>(
    endpoint: &'a ClientShellEndpoint,
    agent: &crate::api::schema::DetachedAgentInfo,
) -> &'a str {
    endpoint
        .snapshot
        .as_deref()
        .and_then(|snapshot| {
            unique(snapshot.workspaces.iter().filter(|workspace| {
                Some(workspace.workspace_id.as_str()) == agent.origin_workspace_id.as_deref()
            }))
        })
        .map_or("Workspace unavailable", |workspace| {
            workspace.label.as_str()
        })
}

/// The name of a terminal without an agent, below its workspace.
pub(in crate::client::shell) fn terminal_name(
    endpoint: &ClientShellEndpoint,
    pane: &crate::protocol::ClientShellPane,
) -> String {
    if let Some(names) = names_of(endpoint.facts.as_deref(), &pane.pane_id) {
        return names.short.clone();
    }
    pane.label
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            pane.foreground_cwd
                .as_deref()
                .and_then(tab_look::folder_name)
        })
        .or_else(|| {
            pane.cwd
                .as_deref()
                .and_then(tab_look::folder_name)
        })
        .unwrap_or_else(|| pane.pane_id.clone())
}

#[derive(Clone)]
pub(in crate::client::shell) struct TerminalDetail {
    pub state: TerminalCommandStatus,
    pub text: String,
    elapsed: Duration,
    received_at: Option<Instant>,
}

impl TerminalDetail {
    pub(in crate::client::shell) fn from_endpoint(endpoint: &ClientShellEndpoint, pane_id: &str) -> Self {
        let command = endpoint
            .facts
            .as_deref()
            .and_then(|facts| facts.terminal_commands.get(pane_id));
        let unavailable = Self {
            state: TerminalCommandStatus::Unavailable,
            text: "Command unavailable".into(),
            elapsed: Duration::ZERO,
            received_at: None,
        };
        let Some(command) = command else {
            return unavailable;
        };
        let Some(executable) = command.executable.as_deref().filter(|s| !s.is_empty()) else {
            return unavailable;
        };
        let prefix = match command.state {
            TerminalCommandStatus::Running => "Running",
            TerminalCommandStatus::Last => "Last",
            TerminalCommandStatus::Unavailable => return unavailable,
        };
        Self {
            state: command.state,
            text: format!("{prefix}: {executable}"),
            elapsed: Duration::from_millis(command.elapsed_ms),
            received_at: endpoint.facts_received_at,
        }
    }

    pub(in crate::client::shell) fn age(&self, now: Instant) -> Option<(String, Option<Instant>)> {
        if self.state == TerminalCommandStatus::Unavailable {
            return None;
        }
        let advancing = self.state == TerminalCommandStatus::Running && self.received_at.is_some();
        let elapsed = if advancing {
            self.elapsed.saturating_add(
                self.received_at
                    .map_or(Duration::ZERO, |at| now.saturating_duration_since(at)),
            )
        } else {
            self.elapsed
        };
        let next = advancing.then(|| {
            let remainder = Duration::from_secs(elapsed.as_secs() % 60)
                + Duration::from_nanos(u64::from(elapsed.subsec_nanos()));
            now + (Duration::from_secs(60) - remainder)
        });
        Some((format!("{}m", elapsed.as_secs() / 60), next))
    }

    pub(in crate::client::shell) fn status(&self) -> AgentStatus {
        match self.state {
            TerminalCommandStatus::Running => AgentStatus::Working,
            TerminalCommandStatus::Last => AgentStatus::Idle,
            TerminalCommandStatus::Unavailable => AgentStatus::Unknown,
        }
    }
}
