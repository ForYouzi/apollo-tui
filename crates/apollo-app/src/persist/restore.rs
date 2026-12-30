use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use ratatui::layout::Direction;
use tokio::sync::{mpsc, Notify};
use tracing::{error, warn};

use crate::detect::AgentState;
use crate::events::AppEvent;
use crate::layout::{Node, PaneId, TileLayout};
use crate::pane::{PaneLaunchEnv, PaneState};
use crate::render_signal::RenderSignal;
use crate::terminal::{TerminalId, TerminalRuntime, TerminalState};
use crate::workspace::Workspace;

use super::snapshot::{
    PaneAgentResumeSnapshot, PaneAgentSessionSnapshot, PaneHistorySnapshot, TabHistorySnapshot,
    WorkspaceHistorySnapshot,
};
use super::{
    DirectionSnapshot, LayoutSnapshot, SessionHistorySnapshot, SessionSnapshot, TabSnapshot,
    WorkspaceSnapshot,
};

struct AgentRestoreState<'a> {
    enabled: bool,
    resumed_sessions: &'a mut HashSet<String>,
}

struct PaneRestoreStartup<'a> {
    restore_plan: Option<crate::agent_resume::AgentResumePlan>,
    initial_history_ansi: Option<&'a str>,
    duplicate_agent_session: bool,
    reserved_agent_session: Option<String>,
}

struct RestoreRuntimeContext<'a> {
    scrollback_limit_bytes: usize,
    shell_config: crate::pane::PaneShellConfig<'a>,
    resume_agents_on_restore: bool,
    events: mpsc::Sender<AppEvent>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
}

#[cfg(test)]
type RestoredSession = (
    Vec<Workspace>,
    HashMap<TerminalId, TerminalState>,
    HashMap<TerminalId, TerminalRuntime>,
);
pub(crate) type RestoredSessionWithDetached = (
    Vec<Workspace>,
    Vec<crate::app::state::DetachedTerminalState>,
    HashMap<TerminalId, TerminalState>,
    HashMap<TerminalId, TerminalRuntime>,
);
type RestoredWorkspace = (
    Workspace,
    Vec<TerminalState>,
    HashMap<TerminalId, TerminalRuntime>,
);
type RestoredTab = (
    crate::workspace::Tab,
    Vec<TerminalState>,
    HashMap<TerminalId, TerminalRuntime>,
    HashMap<PaneId, u32>,
);
type RestoreFailures<T> = (T, usize);

/// Restore workspaces from a snapshot. Each pane gets a fresh shell in its saved cwd.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn restore(
    snapshot: &SessionSnapshot,
    history: Option<&SessionHistorySnapshot>,
    rows: u16,
    cols: u16,
    scrollback_limit_bytes: usize,
    default_shell: &str,
    shell_mode: crate::config::ShellModeConfig,
    resume_agents_on_restore: bool,
    events: mpsc::Sender<AppEvent>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
) -> RestoredSession {
    let (workspaces, _detached, terminals, runtimes) = restore_with_detached(
        snapshot,
        history,
        rows,
        cols,
        scrollback_limit_bytes,
        default_shell,
        shell_mode,
        resume_agents_on_restore,
        events,
        render_notify,
        render_dirty,
    );
    (workspaces, terminals, runtimes)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn restore_with_detached(
    snapshot: &SessionSnapshot,
    history: Option<&SessionHistorySnapshot>,
    rows: u16,
    cols: u16,
    scrollback_limit_bytes: usize,
    default_shell: &str,
    shell_mode: crate::config::ShellModeConfig,
    resume_agents_on_restore: bool,
    events: mpsc::Sender<AppEvent>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
) -> RestoredSessionWithDetached {
    let mut imported_panes = HashMap::new();
    restore_with_imports(
        snapshot,
        history,
        rows,
        cols,
        scrollback_limit_bytes,
        crate::pane::PaneShellConfig::new(default_shell, shell_mode),
        resume_agents_on_restore,
        &mut imported_panes,
        events,
        render_notify,
        render_dirty,
    )
}

#[cfg(all(unix, test))]
#[allow(clippy::too_many_arguments)]
pub fn restore_handoff(
    snapshot: &SessionSnapshot,
    scrollback_limit_bytes: usize,
    default_shell: &str,
    shell_mode: crate::config::ShellModeConfig,
    imports: &mut HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
    events: mpsc::Sender<AppEvent>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
) -> std::io::Result<RestoredSession> {
    let (workspaces, _detached, terminals, runtimes) = restore_handoff_with_detached(
        snapshot,
        scrollback_limit_bytes,
        default_shell,
        shell_mode,
        imports,
        events,
        render_notify,
        render_dirty,
    )?;
    Ok((workspaces, terminals, runtimes))
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn restore_handoff_with_detached(
    snapshot: &SessionSnapshot,
    scrollback_limit_bytes: usize,
    default_shell: &str,
    shell_mode: crate::config::ShellModeConfig,
    imports: &mut HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
    events: mpsc::Sender<AppEvent>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
) -> std::io::Result<RestoredSessionWithDetached> {
    restore_with_imports_strict(
        snapshot,
        None,
        24,
        80,
        scrollback_limit_bytes,
        crate::pane::PaneShellConfig::new(default_shell, shell_mode),
        true,
        imports,
        events,
        render_notify,
        render_dirty,
    )
}

#[cfg(unix)]
pub(crate) fn handoff_pane_aliases_with_detached(
    snapshot: &SessionSnapshot,
    workspaces: &[Workspace],
    detached_terminals: &[crate::app::state::DetachedTerminalState],
) -> HashMap<u32, PaneId> {
    let mut aliases = HashMap::new();
    for (ws_snap, workspace) in snapshot.workspaces.iter().zip(workspaces) {
        for (tab_snap, tab) in ws_snap.tabs.iter().zip(&workspace.tabs) {
            let old_ids = collect_snapshot_pane_ids(&tab_snap.layout);
            let new_ids = tab.layout.pane_ids();
            for (old_id, new_id) in old_ids.into_iter().zip(new_ids) {
                if old_id != new_id.raw() {
                    aliases.insert(old_id, new_id);
                }
            }
        }
    }
    for (detached_snap, detached) in snapshot.detached_agents.iter().zip(detached_terminals) {
        if detached_snap.pane_id != detached.pane_id.raw() {
            aliases.insert(detached_snap.pane_id, detached.pane_id);
        }
    }
    aliases
}

#[cfg(unix)]
fn collect_snapshot_pane_ids(node: &LayoutSnapshot) -> Vec<u32> {
    let mut ids = Vec::new();
    collect_snapshot_ids_inner(node, &mut ids);
    ids
}

#[cfg(unix)]
fn collect_snapshot_ids_inner(node: &LayoutSnapshot, ids: &mut Vec<u32>) {
    match node {
        LayoutSnapshot::Pane(id) => ids.push(*id),
        LayoutSnapshot::Split { first, second, .. } => {
            collect_snapshot_ids_inner(first, ids);
            collect_snapshot_ids_inner(second, ids);
        }
    }
}

fn migrated_public_pane_numbers_by_old_raw(
    snap: &WorkspaceSnapshot,
    next_public_pane_number: &mut usize,
) -> HashMap<u32, usize> {
    let mut public_numbers = snap.public_pane_numbers.clone();
    for tab in &snap.tabs {
        let mut pane_ids = Vec::new();
        collect_layout_snapshot_pane_ids(&tab.layout, &mut pane_ids);
        for old_raw in pane_ids {
            public_numbers.entry(old_raw).or_insert_with(|| {
                let number = *next_public_pane_number;
                *next_public_pane_number += 1;
                number
            });
        }
    }
    public_numbers
}

fn collect_layout_snapshot_pane_ids(node: &LayoutSnapshot, ids: &mut Vec<u32>) {
    match node {
        LayoutSnapshot::Pane(id) => ids.push(*id),
        LayoutSnapshot::Split { first, second, .. } => {
            collect_layout_snapshot_pane_ids(first, ids);
            collect_layout_snapshot_pane_ids(second, ids);
        }
    }
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn restore_with_imports_strict(
    snapshot: &SessionSnapshot,
    history: Option<&SessionHistorySnapshot>,
    rows: u16,
    cols: u16,
    scrollback_limit_bytes: usize,
    shell_config: crate::pane::PaneShellConfig<'_>,
    resume_agents_on_restore: bool,
    imported_panes: &mut HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
    events: mpsc::Sender<AppEvent>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
) -> std::io::Result<RestoredSessionWithDetached> {
    let (restored, failed_imports) = restore_with_imports_and_failures(
        snapshot,
        history,
        rows,
        cols,
        scrollback_limit_bytes,
        shell_config,
        resume_agents_on_restore,
        imported_panes,
        events,
        render_notify,
        render_dirty,
    );
    if failed_imports > 0 {
        return Err(std::io::Error::other(format!(
            "handoff failed to restore {failed_imports} imported pane runtime(s)"
        )));
    }
    if !imported_panes.is_empty() {
        return Err(std::io::Error::other(format!(
            "handoff import did not consume {} pane runtime(s)",
            imported_panes.len()
        )));
    }
    Ok(restored)
}

#[allow(clippy::too_many_arguments)]
fn restore_with_imports(
    snapshot: &SessionSnapshot,
    history: Option<&SessionHistorySnapshot>,
    rows: u16,
    cols: u16,
    scrollback_limit_bytes: usize,
    shell_config: crate::pane::PaneShellConfig<'_>,
    resume_agents_on_restore: bool,
    imported_panes: &mut HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
    events: mpsc::Sender<AppEvent>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
) -> RestoredSessionWithDetached {
    restore_with_imports_and_failures(
        snapshot,
        history,
        rows,
        cols,
        scrollback_limit_bytes,
        shell_config,
        resume_agents_on_restore,
        imported_panes,
        events,
        render_notify,
        render_dirty,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
fn restore_with_imports_and_failures(
    snapshot: &SessionSnapshot,
    history: Option<&SessionHistorySnapshot>,
    rows: u16,
    cols: u16,
    scrollback_limit_bytes: usize,
    shell_config: crate::pane::PaneShellConfig<'_>,
    resume_agents_on_restore: bool,
    imported_panes: &mut HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
    events: mpsc::Sender<AppEvent>,
    render_notify: Arc<Notify>,
    render_dirty: Arc<RenderSignal>,
) -> RestoreFailures<RestoredSessionWithDetached> {
    let history = history.filter(|history| {
        let matches = history.layout_fingerprint.is_some()
            && history.layout_fingerprint == super::snapshot::layout_fingerprint(snapshot);
        if !matches {
            tracing::warn!("Ignoring pane history without a matching session layout");
        }
        matches
    });
    let mut workspaces = Vec::new();
    let mut detached_terminals = Vec::new();
    let mut terminals = HashMap::new();
    let mut terminal_runtimes = HashMap::new();
    let mut resumed_agent_sessions = HashSet::new();
    let mut failed_imports = 0;
    let runtime_context = RestoreRuntimeContext {
        scrollback_limit_bytes,
        shell_config,
        resume_agents_on_restore,
        events,
        render_notify,
        render_dirty,
    };
    for (idx, ws_snap) in snapshot.workspaces.iter().enumerate() {
        let (restored, workspace_failed_imports) = restore_workspace(
            ws_snap,
            history.and_then(|history| history.workspaces.get(idx)),
            rows,
            cols,
            &runtime_context,
            &mut resumed_agent_sessions,
            imported_panes,
        );
        failed_imports += workspace_failed_imports;
        if let Some((workspace, restored_terminals, restored_runtimes)) = restored {
            for terminal in restored_terminals {
                terminals.insert(terminal.id.clone(), terminal);
            }
            terminal_runtimes.extend(restored_runtimes);
            workspaces.push(workspace);
        }
    }
    for detached_snap in &snapshot.detached_agents {
        let (restored, detached_failed_imports) = restore_detached_agent(
            detached_snap,
            history.and_then(|history| history.detached_agents.get(&detached_snap.pane_id)),
            rows,
            cols,
            &runtime_context,
            &mut resumed_agent_sessions,
            imported_panes,
        );
        failed_imports += detached_failed_imports;
        if let Some((detached_state, terminal, runtime)) = restored {
            if let Some(runtime) = runtime {
                terminal_runtimes.insert(terminal.id.clone(), runtime);
            }
            terminals.insert(terminal.id.clone(), terminal);
            detached_terminals.push(detached_state);
        }
    }
    if crate::brand::IS_APOLLO_SERVER {
        // Arbitrate across the entire restore, including deferred and failed
        // spawns, before queued reports run. Traversal order is not authority.
        let mut counts: HashMap<String, (usize, usize)> = HashMap::new();
        for terminal in terminals.values() {
            if let Some(name) = terminal
                .dormant_alias_name()
                .or(terminal.agent_name.as_deref())
            {
                let (total, live) = counts.entry(name.to_owned()).or_default();
                *total += 1;
                *live += usize::from(terminal.agent_name.is_some());
            }
        }
        for terminal in terminals.values_mut() {
            if terminal
                .dormant_alias_name()
                .is_some_and(|name| counts[name].0 > 1)
            {
                terminal.discard_dormant_alias();
            } else if terminal.has_recovered_name()
                && terminal
                    .agent_name
                    .as_deref()
                    .is_some_and(|name| counts[name].1 > 1)
            {
                terminal.clear_agent_name();
            }
        }
    }
    for ws in &mut workspaces {
        for detached in &detached_terminals {
            for id in detached
                .origin_public_pane_id
                .iter()
                .chain(detached.origin_public_pane_id_aliases.iter())
            {
                if let Some((ws_id, pane_part)) = id.split_once(":p") {
                    if ws_id == ws.id {
                        if let Some(n) = crate::workspace::decode_public_number(pane_part) {
                            ws.next_public_pane_number =
                                ws.next_public_pane_number.max(n.saturating_add(1));
                        }
                    }
                }
            }
        }
    }
    crate::workspace::reserve_workspace_ids_with_detached(&workspaces, &detached_terminals);
    (
        (workspaces, detached_terminals, terminals, terminal_runtimes),
        failed_imports,
    )
}

fn restore_detached_agent(
    snap: &super::snapshot::DetachedAgentSnapshot,
    saved_history: Option<&PaneHistorySnapshot>,
    rows: u16,
    cols: u16,
    runtime_context: &RestoreRuntimeContext<'_>,
    resumed_agent_sessions: &mut HashSet<String>,
    imported_panes: &mut HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
) -> RestoreFailures<
    Option<(
        crate::app::state::DetachedTerminalState,
        TerminalState,
        Option<TerminalRuntime>,
    )>,
> {
    let pane_id = PaneId::alloc();
    let saved_pane = &snap.pane;
    let cwd = saved_pane.cwd.clone();
    let has_import = imported_panes.contains_key(&snap.pane_id);
    if !has_import && !cwd.is_dir() {
        let terminal = unavailable_restored_terminal(
            Some(saved_pane),
            cwd,
            "Saved directory is unavailable. Restore the directory and restart this session."
                .into(),
            false,
        );
        let detached = crate::app::state::DetachedTerminalState {
            terminal_id: terminal.id.clone(),
            pane_id,
            origin_public_pane_id: snap.origin_public_pane_id.clone(),
            origin_public_pane_id_aliases: snap.origin_public_pane_id_aliases.clone(),
            origin_workspace_id: snap.origin_workspace_id.clone(),
            origin_tab_label: snap.origin_tab_label.clone(),
            seen: snap.seen,
            detached_at_unix_ms: snap.detached_at_unix_ms,
        };
        return (Some((detached, terminal, None)), 0);
    }

    let saved_label = saved_pane.label.clone();
    let saved_agent_name = saved_pane
        .agent_name
        .clone()
        .filter(|name| crate::app::validate_agent_name(name).is_ok());
    let saved_managed_agent = saved_pane
        .managed_agent_kind
        .as_deref()
        .and_then(crate::detect::parse_canonical_agent_label);
    let saved_launch_argv = saved_pane.launch_argv.clone();
    let saved_agent_session = saved_pane.agent_session.as_ref();
    let saved_agent_resume = saved_reported_resume(saved_pane);
    let startup = {
        let mut agent_restore = AgentRestoreState {
            enabled: runtime_context.resume_agents_on_restore,
            resumed_sessions: resumed_agent_sessions,
        };
        pane_restore_startup(
            saved_agent_session,
            saved_agent_resume,
            &cwd,
            saved_history,
            &mut agent_restore,
        )
    };
    let restored_agent_resume = saved_agent_resume
        .filter(|_| !startup.duplicate_agent_session)
        .map(reported_resume_from_snapshot);
    let restored_agent_session =
        restored_terminal_agent_session(saved_agent_session, startup.duplicate_agent_session);
    let initial_restore_agent = startup
        .restore_plan
        .as_ref()
        .and_then(|plan| crate::detect::parse_agent_label(&plan.agent));
    let launch_env = snap
        .origin_public_pane_id
        .as_deref()
        .map(|public_pane_id| {
            let ws_id = snap
                .origin_workspace_id
                .clone()
                .unwrap_or_else(|| "detached".to_string());
            PaneLaunchEnv::from_extra(Vec::new()).with_identity(
                ws_id,
                "detached".to_string(),
                public_pane_id.to_string(),
            )
        })
        .unwrap_or_default();
    let imported_runtime = imported_panes.remove(&snap.pane_id);
    let was_imported = imported_runtime.is_some();
    #[cfg(unix)]
    let handoff_agent_state = imported_runtime
        .as_ref()
        .and_then(|imported| imported.state.agent_state.clone());
    #[cfg(unix)]
    let handoff_program_status = imported_runtime
        .as_ref()
        .and_then(|imported| imported.state.program_status.clone());
    let pending_native_agent_restore = if was_imported {
        None
    } else {
        startup.restore_plan.clone()
    };
    if let Some(plan) = pending_native_agent_restore {
        let terminal_id = TerminalId::alloc();
        let mut terminal = TerminalState::new(terminal_id.clone(), cwd)
            .with_pending_agent_resume_plan(plan);
        if let Some(label) = saved_label {
            terminal.set_manual_label(label);
        }
        if let Some(session) = restored_agent_session {
            terminal.set_persisted_agent_session(session);
        }
        if let Some(resume) = restored_agent_resume {
            terminal.restore_reported_resume(resume);
        }
        if let (Some(agent_name), Some(agent)) = (saved_agent_name, saved_managed_agent) {
            terminal.restore_managed_agent(agent_name, agent);
        }
        restore_alias(&mut terminal, Some(saved_pane), false);
        if let Some(agent) = initial_restore_agent
            .filter(|_| !(crate::brand::IS_APOLLO_SERVER && saved_managed_agent.is_none()))
        {
            let _ = terminal.set_detected_state_with_screen_signals_at(
                Some(agent),
                AgentState::Idle,
                false,
                false,
                false,
                false,
                std::time::Instant::now(),
            );
        }
        let detached = crate::app::state::DetachedTerminalState {
            terminal_id,
            pane_id,
            origin_public_pane_id: snap.origin_public_pane_id.clone(),
            origin_public_pane_id_aliases: snap.origin_public_pane_id_aliases.clone(),
            origin_workspace_id: snap.origin_workspace_id.clone(),
            origin_tab_label: snap.origin_tab_label.clone(),
            seen: snap.seen,
            detached_at_unix_ms: snap.detached_at_unix_ms,
        };
        return (Some((detached, terminal, None)), 0);
    }

    #[cfg(not(unix))]
    if imported_runtime.is_some() {
        return (None, 1);
    }

    let runtime_result = {
        #[cfg(unix)]
        if let Some(imported) = imported_runtime {
            TerminalRuntime::from_handoff_fd(
                crate::handoff_runtime::ImportedHandoffRuntime {
                    master_fd: imported.master_fd,
                    state: imported.state.with_pane_id(pane_id),
                },
                runtime_context.scrollback_limit_bytes,
                crate::terminal_theme::TerminalTheme::default(),
                None,
                runtime_context.events.clone(),
                runtime_context.render_notify.clone(),
                runtime_context.render_dirty.clone(),
            )
        } else {
            TerminalRuntime::spawn_with_initial_history(
                pane_id,
                rows,
                cols,
                cwd.clone(),
                runtime_context.scrollback_limit_bytes,
                crate::terminal_theme::TerminalTheme::default(),
                None,
                runtime_context.shell_config,
                &launch_env,
                startup.initial_history_ansi,
                runtime_context.events.clone(),
                runtime_context.render_notify.clone(),
                runtime_context.render_dirty.clone(),
            )
        }

        #[cfg(not(unix))]
        {
            TerminalRuntime::spawn_with_initial_history(
                pane_id,
                rows,
                cols,
                cwd.clone(),
                runtime_context.scrollback_limit_bytes,
                crate::terminal_theme::TerminalTheme::default(),
                None,
                runtime_context.shell_config,
                &launch_env,
                startup.initial_history_ansi,
                runtime_context.events.clone(),
                runtime_context.render_notify.clone(),
                runtime_context.render_dirty.clone(),
            )
        }
    };

    match runtime_result {
        Ok(runtime) => {
            let terminal_id = runtime.terminal_id();
            let mut terminal = TerminalState::new(terminal_id.clone(), cwd);
            if was_imported {
                if let Some(argv) = saved_launch_argv {
                    terminal = terminal.with_launch_argv(argv).with_respawn_shell_on_exit();
                }
            }
            if let Some(label) = saved_label {
                terminal.set_manual_label(label);
            }
            if let Some(session) = restored_agent_session {
                terminal.set_persisted_agent_session(session);
            }
            if let Some(resume) = restored_agent_resume {
                terminal.restore_reported_resume(resume);
            }
            match (saved_agent_name, saved_managed_agent) {
                (Some(agent_name), Some(agent)) if was_imported => {
                    terminal.restore_managed_agent(agent_name, agent)
                }
                (Some(agent_name), None) if was_imported && !crate::brand::IS_APOLLO_SERVER => {
                    terminal.set_agent_name(agent_name)
                }
                _ => {}
            }
            if !startup.duplicate_agent_session || was_imported {
                restore_alias(&mut terminal, Some(saved_pane), was_imported);
            }
            if let Some(agent) = initial_restore_agent.filter(|_| {
                was_imported || !crate::brand::IS_APOLLO_SERVER || saved_managed_agent.is_some()
            }) {
                let _ = terminal.set_detected_state_with_screen_signals_at(
                    Some(agent),
                    AgentState::Idle,
                    false,
                    false,
                    false,
                    false,
                    std::time::Instant::now(),
                );
            }
            #[cfg(unix)]
            if let Some(agent_state) = handoff_agent_state {
                terminal.restore_handoff_agent_state(agent_state);
            }
            #[cfg(unix)]
            if let Some(program_status) =
                handoff_program_status.filter(|_| crate::brand::IS_APOLLO_SERVER)
            {
                terminal.restore_handoff_program_status(program_status);
            }
            runtime.sync_detection_authority(&terminal);
            let detached = crate::app::state::DetachedTerminalState {
                terminal_id,
                pane_id,
                origin_public_pane_id: snap.origin_public_pane_id.clone(),
                origin_public_pane_id_aliases: snap.origin_public_pane_id_aliases.clone(),
                origin_workspace_id: snap.origin_workspace_id.clone(),
                origin_tab_label: snap.origin_tab_label.clone(),
                seen: snap.seen,
                detached_at_unix_ms: snap.detached_at_unix_ms,
            };
            (Some((detached, terminal, Some(runtime))), 0)
        }
        Err(e) => {
            if let Some(key) = startup.reserved_agent_session.as_deref() {
                resumed_agent_sessions.remove(key);
            }
            error!(
                pane_id = pane_id.raw(),
                err = %e,
                "failed to restore detached agent pane"
            );
            if was_imported {
                return (None, 1);
            }
            let terminal = unavailable_restored_terminal(
                Some(saved_pane),
                cwd,
                format!("Could not start the saved shell: {e}. Fix the shell configuration and restart this session."),
                crate::brand::IS_APOLLO_SERVER && startup.duplicate_agent_session,
            );
            let detached = crate::app::state::DetachedTerminalState {
                terminal_id: terminal.id.clone(),
                pane_id,
                origin_public_pane_id: snap.origin_public_pane_id.clone(),
                origin_public_pane_id_aliases: snap.origin_public_pane_id_aliases.clone(),
                origin_workspace_id: snap.origin_workspace_id.clone(),
                origin_tab_label: snap.origin_tab_label.clone(),
                seen: snap.seen,
                detached_at_unix_ms: snap.detached_at_unix_ms,
            };
            (Some((detached, terminal, None)), 0)
        }
    }
}

fn restore_workspace(
    snap: &WorkspaceSnapshot,
    history: Option<&WorkspaceHistorySnapshot>,
    rows: u16,
    cols: u16,
    runtime_context: &RestoreRuntimeContext<'_>,
    resumed_agent_sessions: &mut HashSet<String>,
    imported_panes: &mut HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
) -> RestoreFailures<Option<RestoredWorkspace>> {
    let mut tabs = Vec::new();
    let mut terminals = Vec::new();
    let mut terminal_runtimes = HashMap::new();
    let workspace_id = snap
        .id
        .clone()
        .unwrap_or_else(crate::workspace::generate_workspace_id);
    let mut next_public_pane_number = snap
        .public_pane_numbers
        .values()
        .copied()
        .max()
        .and_then(|max| max.checked_add(1))
        .unwrap_or(1)
        .max(snap.next_public_pane_number);
    let public_pane_numbers_by_old_raw =
        migrated_public_pane_numbers_by_old_raw(snap, &mut next_public_pane_number);
    let public_pane_ids_by_old_raw: HashMap<u32, String> = public_pane_numbers_by_old_raw
        .iter()
        .map(|(old_raw, public_number)| {
            (
                *old_raw,
                format!(
                    "{}:p{}",
                    workspace_id,
                    crate::workspace::encode_public_number(*public_number)
                ),
            )
        })
        .collect();
    let mut public_pane_numbers = HashMap::new();
    let mut next_public_tab_number = snap
        .public_tab_numbers
        .iter()
        .copied()
        .max()
        .and_then(|max| max.checked_add(1))
        .unwrap_or(1)
        .max(snap.next_public_tab_number);
    let mut failed_imports = 0;

    for (idx, tab_snap) in snap.tabs.iter().enumerate() {
        let tab_number = snap.public_tab_numbers.get(idx).copied().unwrap_or(idx + 1);
        let (restored_tab, tab_failed_imports) = restore_tab(
            tab_snap,
            history.and_then(|history| history.tabs.get(idx)),
            tab_number,
            &workspace_id,
            rows,
            cols,
            runtime_context,
            resumed_agent_sessions,
            imported_panes,
            &public_pane_ids_by_old_raw,
        );
        failed_imports += tab_failed_imports;
        let Some((mut tab, restored_terminals, restored_runtimes, reverse_id_map)) = restored_tab
        else {
            continue;
        };
        if let Some(public_tab_number) = snap.public_tab_numbers.get(idx).copied() {
            tab.number = public_tab_number;
        }
        next_public_tab_number = next_public_tab_number.max(tab.number + 1);
        for pane_id in tab.layout.pane_ids() {
            let public_number = public_pane_numbers_by_old_raw
                .get(
                    &reverse_id_map
                        .get(&pane_id)
                        .copied()
                        .unwrap_or(pane_id.raw()),
                )
                .copied()
                .unwrap_or_else(|| {
                    let number = next_public_pane_number;
                    next_public_pane_number += 1;
                    number
                });
            public_pane_numbers.insert(pane_id, public_number);
            next_public_pane_number = next_public_pane_number.max(public_number + 1);
        }
        terminals.extend(restored_terminals);
        terminal_runtimes.extend(restored_runtimes);
        tabs.push(tab);
    }

    if tabs.is_empty() {
        return (None, failed_imports);
    }

    (
        Some(Workspace {
            id: workspace_id,
            custom_name: snap.custom_name.clone(),
            identity_cwd: snap.identity_cwd.clone(),
            cached_identity_cwd: snap.identity_cwd.clone(),
            // Repository metadata is optional and may block on unavailable
            // storage. The app refreshes it after restoring the session.
            cached_auto_label: crate::workspace::fallback_label_from_cwd(&snap.identity_cwd),
            cached_git_status_key: snap.identity_cwd.clone(),
            cached_git_branch: None,
            cached_git_ahead_behind: None,
            cached_git_space: None,
            worktree_space: snap.worktree_space.clone(),
            metadata_tokens: crate::metadata_tokens::MetadataTokens::default(),
            metadata_token_sequences: HashMap::new(),
            public_pane_numbers,
            next_public_pane_number,
            next_public_tab_number,
            active_tab: snap.active_tab.min(tabs.len().saturating_sub(1)),
            tabs,
            #[cfg(test)]
            test_runtimes: HashMap::new(),
        })
        .map(|workspace| (workspace, terminals, terminal_runtimes)),
        failed_imports,
    )
}

fn restore_alias(
    terminal: &mut TerminalState,
    pane: Option<&super::snapshot::PaneSnapshot>,
    imported: bool,
) {
    let Some(pane) = pane.filter(|p| p.managed_agent_kind.is_none()) else {
        return;
    };
    if let Some(alias) = pane.unmanaged_alias.as_ref() {
        terminal.restore_unmanaged_alias(
            alias.clone(),
            imported && pane.agent_name.as_ref() == Some(&alias.name),
        );
    } else if crate::brand::IS_APOLLO_SERVER && imported {
        if let Some(name) = pane
            .agent_name
            .as_ref()
            .filter(|n| crate::app::validate_agent_name(n).is_ok())
        {
            terminal.restore_imported_legacy_name(name.clone());
        }
    }
}

fn unavailable_restored_terminal(
    pane: Option<&super::snapshot::PaneSnapshot>,
    cwd: PathBuf,
    reason: String,
    duplicate: bool,
) -> TerminalState {
    warn!(cwd = %cwd.display(), reason = %reason, "preserving unavailable restored pane");
    let mut terminal = TerminalState::new(TerminalId::alloc(), cwd);
    terminal.restore_error = Some(reason);
    if let Some(pane) = pane {
        terminal.manual_label = pane.label.clone();
        terminal.launch_argv = pane.launch_argv.clone();
        if let Some(session) =
            restored_terminal_agent_session(pane.agent_session.as_ref(), duplicate)
        {
            terminal.set_persisted_agent_session(session);
        }
        if let Some(resume) = saved_reported_resume(pane).filter(|_| !duplicate) {
            terminal.restore_reported_resume(reported_resume_from_snapshot(resume));
        }
        match (
            pane.agent_name
                .as_ref()
                .filter(|name| crate::app::validate_agent_name(name).is_ok()),
            pane.managed_agent_kind
                .as_deref()
                .and_then(crate::detect::parse_canonical_agent_label),
        ) {
            (Some(name), Some(agent)) => terminal.restore_managed_agent(name.clone(), agent),
            (Some(name), None) if !crate::brand::IS_APOLLO_SERVER => {
                terminal.set_agent_name(name.clone())
            }
            _ => {}
        }
        if !duplicate {
            restore_alias(&mut terminal, Some(pane), false);
        }
    }
    terminal
}

pub(crate) fn restored_worktree_space_membership(
    space: Option<crate::workspace::WorktreeSpaceMembership>,
) -> Option<crate::workspace::WorktreeSpaceMembership> {
    space.filter(|space| {
        crate::workspace::git_space_metadata(&space.checkout_path).is_none_or(|current| {
            // Discovery may find an ancestor repo, or fall back to a per-worktree
            // Git directory without objects when common-directory metadata is unreadable.
            current.checkout_key
                != crate::worktree::canonical_or_original(&space.checkout_path)
                    .display()
                    .to_string()
                || current.key == space.key
                || !std::path::Path::new(&current.key).join("objects").is_dir()
        })
    })
}

fn restore_tab(
    snap: &TabSnapshot,
    history: Option<&TabHistorySnapshot>,
    number: usize,
    workspace_id: &str,
    rows: u16,
    cols: u16,
    runtime_context: &RestoreRuntimeContext<'_>,
    resumed_agent_sessions: &mut HashSet<String>,
    imported_panes: &mut HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
    public_pane_ids_by_old_raw: &HashMap<u32, String>,
) -> RestoreFailures<Option<RestoredTab>> {
    let (node, id_map) = restore_node_remapped(&snap.layout);
    let reverse_id_map: HashMap<PaneId, u32> = id_map
        .iter()
        .map(|(&old_id, &new_id)| (new_id, old_id))
        .collect();
    let pane_ids = collect_pane_ids(&node);

    let mut panes = HashMap::new();
    let mut terminals = Vec::new();
    let mut terminal_runtimes = HashMap::new();
    let mut failed_imports = 0;
    for id in &pane_ids {
        let old_id = reverse_id_map.get(id);
        let saved_pane = old_id.and_then(|old_id| snap.panes.get(old_id));
        let saved_cwd = saved_pane
            .map(|p| p.cwd.clone())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| "/".into()));

        let cwd = saved_cwd;
        let has_import = old_id.is_some_and(|old_id| imported_panes.contains_key(old_id));
        if !has_import && !cwd.is_dir() {
            let terminal = unavailable_restored_terminal(
                saved_pane,
                cwd,
                "Saved directory is unavailable. Restore the directory and restart this session."
                    .into(),
                false,
            );
            panes.insert(*id, PaneState::new(terminal.id.clone()));
            terminals.push(terminal);
            continue;
        }

        let saved_label = saved_pane.and_then(|p| p.label.clone());
        let saved_agent_name = saved_pane
            .and_then(|p| p.agent_name.clone())
            .filter(|name| crate::app::validate_agent_name(name).is_ok());
        let saved_managed_agent = saved_pane
            .and_then(|pane| pane.managed_agent_kind.as_deref())
            .and_then(crate::detect::parse_canonical_agent_label);
        let saved_launch_argv = saved_pane.and_then(|p| p.launch_argv.clone());
        let saved_agent_session = saved_pane.and_then(|p| p.agent_session.as_ref());
        let saved_agent_resume = saved_pane.and_then(saved_reported_resume);
        let saved_history =
            old_id.and_then(|old_id| history.and_then(|history| history.panes.get(old_id)));
        let startup = {
            let mut agent_restore = AgentRestoreState {
                enabled: runtime_context.resume_agents_on_restore,
                resumed_sessions: resumed_agent_sessions,
            };
            pane_restore_startup(
                saved_agent_session,
                saved_agent_resume,
                &cwd,
                saved_history,
                &mut agent_restore,
            )
        };
        let restored_agent_resume = saved_agent_resume
            .filter(|_| !startup.duplicate_agent_session)
            .map(reported_resume_from_snapshot);
        let restored_agent_session =
            restored_terminal_agent_session(saved_agent_session, startup.duplicate_agent_session);
        let initial_restore_agent = startup
            .restore_plan
            .as_ref()
            .and_then(|plan| crate::detect::parse_agent_label(&plan.agent));

        let old_pane_id = reverse_id_map.get(id).copied();
        let public_pane_id = old_pane_id
            .and_then(|old_id| public_pane_ids_by_old_raw.get(&old_id))
            .map(String::as_str);
        let launch_env = public_pane_id
            .map(|pane_id| {
                PaneLaunchEnv::from_extra(Vec::new()).with_identity(
                    workspace_id.to_string(),
                    crate::workspace::public_tab_id_for_number(workspace_id, number),
                    pane_id.to_string(),
                )
            })
            .unwrap_or_default();
        let imported_runtime = old_pane_id.and_then(|old_id| imported_panes.remove(&old_id));
        let was_imported = imported_runtime.is_some();
        #[cfg(unix)]
        let handoff_agent_state = imported_runtime
            .as_ref()
            .and_then(|imported| imported.state.agent_state.clone());
        #[cfg(unix)]
        let handoff_program_status = imported_runtime
            .as_ref()
            .and_then(|imported| imported.state.program_status.clone());
        let pending_native_agent_restore = if was_imported {
            None
        } else {
            startup.restore_plan.clone()
        };
        if let Some(plan) = pending_native_agent_restore {
            let terminal_id = TerminalId::alloc();
            let mut terminal = TerminalState::new(terminal_id.clone(), cwd.clone())
                .with_pending_agent_resume_plan(plan);
            if let Some(label) = saved_label {
                terminal.set_manual_label(label);
            }
            if let Some(session) = restored_agent_session {
                terminal.set_persisted_agent_session(session);
            }
            if let Some(resume) = restored_agent_resume {
                terminal.restore_reported_resume(resume);
            }
            match (saved_agent_name, saved_managed_agent) {
                (Some(agent_name), Some(agent)) => {
                    terminal.restore_managed_agent(agent_name, agent)
                }
                (Some(_), None) => {}
                (None, _) => {}
            }
            restore_alias(&mut terminal, saved_pane, false);
            if let Some(agent) = initial_restore_agent
                .filter(|_| !(crate::brand::IS_APOLLO_SERVER && saved_managed_agent.is_none()))
            {
                let _ = terminal.set_detected_state_with_screen_signals_at(
                    Some(agent),
                    AgentState::Idle,
                    false,
                    false,
                    false,
                    false,
                    std::time::Instant::now(),
                );
            }
            panes.insert(*id, PaneState::new(terminal_id));
            terminals.push(terminal);
            continue;
        }

        #[cfg(not(unix))]
        if imported_runtime.is_some() {
            failed_imports += 1;
            continue;
        }

        let runtime_result = {
            #[cfg(unix)]
            if let Some(imported) = imported_runtime {
                TerminalRuntime::from_handoff_fd(
                    crate::handoff_runtime::ImportedHandoffRuntime {
                        master_fd: imported.master_fd,
                        state: imported.state.with_pane_id(*id),
                    },
                    runtime_context.scrollback_limit_bytes,
                    crate::terminal_theme::TerminalTheme::default(),
                    None,
                    runtime_context.events.clone(),
                    runtime_context.render_notify.clone(),
                    runtime_context.render_dirty.clone(),
                )
            } else {
                TerminalRuntime::spawn_with_initial_history(
                    *id,
                    rows,
                    cols,
                    cwd.clone(),
                    runtime_context.scrollback_limit_bytes,
                    crate::terminal_theme::TerminalTheme::default(),
                    None,
                    runtime_context.shell_config,
                    &launch_env,
                    startup.initial_history_ansi,
                    runtime_context.events.clone(),
                    runtime_context.render_notify.clone(),
                    runtime_context.render_dirty.clone(),
                )
            }

            #[cfg(not(unix))]
            {
                TerminalRuntime::spawn_with_initial_history(
                    *id,
                    rows,
                    cols,
                    cwd.clone(),
                    runtime_context.scrollback_limit_bytes,
                    crate::terminal_theme::TerminalTheme::default(),
                    None,
                    runtime_context.shell_config,
                    &launch_env,
                    startup.initial_history_ansi,
                    runtime_context.events.clone(),
                    runtime_context.render_notify.clone(),
                    runtime_context.render_dirty.clone(),
                )
            }
        };

        match runtime_result {
            Ok(runtime) => {
                let terminal_id = runtime.terminal_id();
                let mut terminal = TerminalState::new(terminal_id.clone(), cwd.clone());
                if was_imported {
                    if let Some(argv) = saved_launch_argv {
                        terminal = terminal.with_launch_argv(argv).with_respawn_shell_on_exit();
                    }
                }
                if let Some(label) = saved_label {
                    terminal.set_manual_label(label);
                }
                if let Some(session) = restored_agent_session {
                    terminal.set_persisted_agent_session(session);
                }
                if let Some(resume) = restored_agent_resume {
                    terminal.restore_reported_resume(resume);
                }
                match (saved_agent_name, saved_managed_agent) {
                    (Some(agent_name), Some(agent)) if was_imported => {
                        terminal.restore_managed_agent(agent_name, agent)
                    }
                    (Some(_), Some(_)) => {}
                    (Some(agent_name), None) if was_imported && !crate::brand::IS_APOLLO_SERVER => {
                        terminal.set_agent_name(agent_name)
                    }
                    (Some(_), None) => {}
                    (None, _) => {}
                }
                if !startup.duplicate_agent_session || was_imported {
                    restore_alias(&mut terminal, saved_pane, was_imported);
                }
                if let Some(agent) = initial_restore_agent.filter(|_| {
                    was_imported || !crate::brand::IS_APOLLO_SERVER || saved_managed_agent.is_some()
                }) {
                    let _ = terminal.set_detected_state_with_screen_signals_at(
                        Some(agent),
                        AgentState::Idle,
                        false,
                        false,
                        false,
                        false,
                        std::time::Instant::now(),
                    );
                }
                #[cfg(unix)]
                if let Some(agent_state) = handoff_agent_state {
                    terminal.restore_handoff_agent_state(agent_state);
                }
                #[cfg(unix)]
                if let Some(program_status) =
                    handoff_program_status.filter(|_| crate::brand::IS_APOLLO_SERVER)
                {
                    terminal.restore_handoff_program_status(program_status);
                }
                runtime.sync_detection_authority(&terminal);
                panes.insert(*id, PaneState::new(terminal_id.clone()));
                terminal_runtimes.insert(terminal_id, runtime);
                terminals.push(terminal);
            }
            Err(e) => {
                if let Some(key) = startup.reserved_agent_session.as_deref() {
                    resumed_agent_sessions.remove(key);
                }
                if was_imported {
                    failed_imports += 1;
                    error!(
                        tab = ?snap.custom_name,
                        pane_id = id.raw(),
                        err = %e,
                        "failed to restore imported pane"
                    );
                }
                error!(
                    tab = ?snap.custom_name,
                    pane_id = id.raw(),
                    err = %e,
                    "failed to restore pane"
                );
                if !was_imported {
                    let terminal = unavailable_restored_terminal(
                        saved_pane, cwd,
                        format!("Could not start the saved shell: {e}. Fix the shell configuration and restart this session."),
                        crate::brand::IS_APOLLO_SERVER && startup.duplicate_agent_session,
                    );
                    panes.insert(*id, PaneState::new(terminal.id.clone()));
                    terminals.push(terminal);
                }
            }
        }
    }

    if panes.is_empty() {
        warn!(
            tab = ?snap.custom_name,
            "no panes could be restored for tab, dropping it"
        );
        return (None, failed_imports);
    }

    let surviving: HashSet<PaneId> = panes.keys().copied().collect();
    let Some(node) = prune_restored_node(node, &surviving) else {
        warn!(
            tab = ?snap.custom_name,
            "restored tab lost all panes after pruning missing layout nodes"
        );
        return (None, failed_imports);
    };
    let pane_ids = collect_pane_ids(&node);
    let Some(focus) = resolve_restored_pane(snap.focused, &id_map, &surviving, &pane_ids) else {
        return (None, failed_imports);
    };
    let Some(root_pane) = resolve_restored_pane(snap.root_pane, &id_map, &surviving, &pane_ids)
    else {
        return (None, failed_imports);
    };
    let layout = TileLayout::from_saved(node, focus);

    (
        Some((
            crate::workspace::Tab {
                custom_name: snap.custom_name.clone(),
                number,
                root_pane,
                layout,
                panes,
                #[cfg(test)]
                runtimes: HashMap::new(),
                zoomed: snap.zoomed,
                events: runtime_context.events.clone(),
                render_notify: runtime_context.render_notify.clone(),
                render_dirty: runtime_context.render_dirty.clone(),
            },
            terminals,
            terminal_runtimes,
            reverse_id_map,
        )),
        failed_imports,
    )
}

fn pane_restore_startup<'a>(
    session: Option<&PaneAgentSessionSnapshot>,
    reported_resume: Option<&PaneAgentResumeSnapshot>,
    cwd: &std::path::Path,
    history: Option<&'a PaneHistorySnapshot>,
    agent_restore: &mut AgentRestoreState<'_>,
) -> PaneRestoreStartup<'a> {
    // Native agent resume owns the conversation history. If a pane has a
    // resumable agent session and resume is enabled, do not replay saved pane
    // presentation history into that terminal, even when this pane is a
    // duplicate suppressed by session de-duplication.
    let restore_plan = if !agent_restore.enabled {
        None
    } else if let Some(resume) = reported_resume {
        Some(reported_resume_from_snapshot(resume).plan(cwd))
    } else {
        session.and_then(|session| restore_plan_for_snapshot(session, true))
    };
    let has_native_agent_restore = restore_plan.is_some();
    // Reserve before spawning so later panes in the same restore pass cannot
    // launch the same native agent session. The caller rolls this reservation
    // back if runtime spawn fails before any agent process is started.
    let mut reserved_agent_session = None;
    let duplicate_agent_session = restore_plan.as_ref().is_some_and(|plan| {
        if agent_restore
            .resumed_sessions
            .insert(plan.dedupe_key.clone())
        {
            reserved_agent_session = Some(plan.dedupe_key.clone());
            false
        } else {
            true
        }
    });
    let restore_plan = if duplicate_agent_session {
        None
    } else {
        restore_plan
    };

    PaneRestoreStartup {
        restore_plan,
        initial_history_ansi: if has_native_agent_restore {
            None
        } else {
            history.map(|history| history.ansi.as_str())
        },
        duplicate_agent_session,
        reserved_agent_session,
    }
}

fn saved_reported_resume(pane: &super::snapshot::PaneSnapshot) -> Option<&PaneAgentResumeSnapshot> {
    pane.agent_resume
        .as_ref()
        .filter(|resume| crate::agent_resume::validate_resume_argv(&resume.argv).is_ok())
}

fn reported_resume_from_snapshot(
    resume: &PaneAgentResumeSnapshot,
) -> crate::agent_resume::ReportedAgentResume {
    crate::agent_resume::ReportedAgentResume {
        source: resume.source.clone(),
        agent: resume.agent.clone(),
        argv: resume.argv.clone(),
    }
}

fn restore_plan_for_snapshot(
    session: &PaneAgentSessionSnapshot,
    resume_agents_on_restore: bool,
) -> Option<crate::agent_resume::AgentResumePlan> {
    if !resume_agents_on_restore {
        return None;
    }
    let persisted = persisted_agent_session_from_snapshot(session)?;
    crate::agent_resume::plan(&session.source, &session.agent, &persisted.session_ref)
}

fn persisted_agent_session_from_snapshot(
    session: &PaneAgentSessionSnapshot,
) -> Option<crate::agent_resume::PersistedAgentSession> {
    crate::agent_resume::session_ref_from_snapshot(
        &session.source,
        &session.agent,
        session.kind,
        &session.value,
    )
}

fn restored_terminal_agent_session(
    session: Option<&PaneAgentSessionSnapshot>,
    duplicate_agent_session: bool,
) -> Option<crate::agent_resume::PersistedAgentSession> {
    if duplicate_agent_session {
        return None;
    }
    session.and_then(persisted_agent_session_from_snapshot)
}

#[cfg(test)]
fn take_restore_plan_for_snapshot(
    session: &PaneAgentSessionSnapshot,
    resume_agents_on_restore: bool,
    resumed_agent_sessions: &mut HashSet<String>,
) -> Option<crate::agent_resume::AgentResumePlan> {
    restore_plan_for_snapshot(session, resume_agents_on_restore)
        .filter(|plan| resumed_agent_sessions.insert(plan.dedupe_key.clone()))
}

pub(super) fn prune_restored_node(node: Node, surviving: &HashSet<PaneId>) -> Option<Node> {
    match node {
        Node::Pane(id) => surviving.contains(&id).then_some(Node::Pane(id)),
        Node::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let first = prune_restored_node(*first, surviving);
            let second = prune_restored_node(*second, surviving);
            match (first, second) {
                (Some(first), Some(second)) => Some(Node::Split {
                    direction,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (Some(remaining), None) | (None, Some(remaining)) => Some(remaining),
                (None, None) => None,
            }
        }
    }
}

pub(super) fn resolve_restored_pane(
    saved_old_id: Option<u32>,
    id_map: &HashMap<u32, PaneId>,
    surviving: &HashSet<PaneId>,
    pane_ids: &[PaneId],
) -> Option<PaneId> {
    saved_old_id
        .and_then(|old_id| id_map.get(&old_id).copied())
        .filter(|pane_id| surviving.contains(pane_id))
        .or_else(|| pane_ids.first().copied())
}

/// Restore a layout tree, remapping every pane ID to a fresh globally unique one.
/// Returns the new tree and a map of old_raw_id → new PaneId.
pub(super) fn restore_node_remapped(snap: &LayoutSnapshot) -> (Node, HashMap<u32, PaneId>) {
    let mut id_map = HashMap::new();
    let node = remap_inner(snap, &mut id_map);
    (node, id_map)
}

fn remap_inner(snap: &LayoutSnapshot, id_map: &mut HashMap<u32, PaneId>) -> Node {
    match snap {
        LayoutSnapshot::Pane(old_id) => {
            let new_id = PaneId::alloc();
            id_map.insert(*old_id, new_id);
            Node::Pane(new_id)
        }
        LayoutSnapshot::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let first_node = remap_inner(first, id_map);
            let second_node = remap_inner(second, id_map);
            let dir = match direction {
                DirectionSnapshot::Horizontal => Direction::Horizontal,
                DirectionSnapshot::Vertical => Direction::Vertical,
            };
            Node::Split {
                direction: dir,
                ratio: *ratio,
                first: Box::new(first_node),
                second: Box::new(second_node),
            }
        }
    }
}

pub(super) fn collect_pane_ids(node: &Node) -> Vec<PaneId> {
    let mut ids = Vec::new();
    collect_ids_inner(node, &mut ids);
    ids
}

fn collect_ids_inner(node: &Node, ids: &mut Vec<PaneId>) {
    match node {
        Node::Pane(id) => ids.push(*id),
        Node::Split { first, second, .. } => {
            collect_ids_inner(first, ids);
            collect_ids_inner(second, ids);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_session_path(name: &str) -> String {
        std::env::current_dir()
            .unwrap()
            .join(name)
            .display()
            .to_string()
    }

    #[cfg(windows)]
    fn test_restore_shell() -> &'static str {
        "C:\\Windows\\System32\\whoami.exe"
    }

    #[cfg(not(windows))]
    fn test_restore_shell() -> &'static str {
        "/bin/sh"
    }

    #[test]
    fn capture_and_restore_node_round_trip() {
        let node = Node::Split {
            direction: Direction::Horizontal,
            ratio: 0.5,
            first: Box::new(Node::Pane(PaneId::from_raw(0))),
            second: Box::new(Node::Split {
                direction: Direction::Vertical,
                ratio: 0.3,
                first: Box::new(Node::Pane(PaneId::from_raw(1))),
                second: Box::new(Node::Pane(PaneId::from_raw(2))),
            }),
        };

        let snap = super::super::snapshot::capture_node(&node);
        let (restored, id_map) = restore_node_remapped(&snap);

        assert_eq!(id_map.len(), 3);
        let ids = collect_pane_ids(&restored);
        assert_eq!(ids.len(), 3);
        let unique: std::collections::HashSet<u32> = ids.iter().map(|id| id.raw()).collect();
        assert_eq!(unique.len(), 3);
    }

    #[test]
    fn prune_restored_node_collapses_missing_branch() {
        let keep = PaneId::from_raw(11);
        let missing = PaneId::from_raw(12);
        let node = Node::Split {
            direction: Direction::Horizontal,
            ratio: 0.5,
            first: Box::new(Node::Pane(keep)),
            second: Box::new(Node::Pane(missing)),
        };
        let surviving = std::collections::HashSet::from([keep]);

        let pruned = prune_restored_node(node, &surviving).expect("remaining pane should survive");

        assert!(matches!(pruned, Node::Pane(id) if id == keep));
    }

    #[test]
    fn resolve_restored_pane_prefers_surviving_saved_id_and_falls_back_to_first_remaining() {
        let first = PaneId::from_raw(21);
        let second = PaneId::from_raw(22);
        let id_map = HashMap::from([(0_u32, first), (1_u32, second)]);
        let surviving = std::collections::HashSet::from([first]);
        let pane_ids = vec![first];

        assert_eq!(
            resolve_restored_pane(Some(0), &id_map, &surviving, &pane_ids),
            Some(first)
        );
        assert_eq!(
            resolve_restored_pane(Some(1), &id_map, &surviving, &pane_ids),
            Some(first)
        );
    }

    #[test]
    fn restored_worktree_space_membership_preserves_unavailable_checkout_and_rejects_replacement() {
        let root = std::env::temp_dir().join(format!(
            "apollo-restored-worktree-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join(".git/objects")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let ancestor = crate::workspace::git_space_metadata(&root).unwrap();
        let checkout = root.join("checkout");
        let membership = crate::workspace::WorktreeSpaceMembership {
            key: "original-repo-key".into(),
            label: "apollo".into(),
            repo_root: root.join("original-repo"),
            checkout_path: checkout.clone(),
            is_linked_worktree: true,
        };

        // Missing and leftover directories may discover an unrelated ancestor repo.
        assert_eq!(
            restored_worktree_space_membership(Some(membership.clone())),
            Some(membership.clone())
        );
        std::fs::create_dir_all(&checkout).unwrap();
        assert_eq!(
            restored_worktree_space_membership(Some(membership.clone())),
            Some(membership.clone())
        );

        // A real repository at the saved checkout path can prove replacement.
        std::fs::create_dir_all(checkout.join(".git/objects")).unwrap();
        std::fs::write(checkout.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(
            restored_worktree_space_membership(Some(membership.clone())),
            None
        );
        let current = crate::workspace::git_space_metadata(&checkout).unwrap();
        assert_ne!(current.key, ancestor.key);
        let matching = crate::workspace::WorktreeSpaceMembership {
            key: current.key,
            ..membership.clone()
        };
        assert_eq!(
            restored_worktree_space_membership(Some(matching.clone())),
            Some(matching)
        );

        // Partial linked-worktree metadata is not evidence of replacement.
        std::fs::remove_dir_all(checkout.join(".git")).unwrap();
        let git_dir = root.join(".git/worktrees/restored");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(
            checkout.join(".git"),
            format!("gitdir: {}\n", git_dir.display()),
        )
        .unwrap();
        let linked = crate::workspace::WorktreeSpaceMembership {
            key: ancestor.key,
            ..membership.clone()
        };
        assert_eq!(
            restored_worktree_space_membership(Some(linked.clone())),
            Some(linked)
        );
        std::fs::remove_dir_all(root).unwrap();
        assert!(crate::workspace::git_space_metadata(&checkout).is_none());
        assert_eq!(
            restored_worktree_space_membership(Some(membership.clone())),
            Some(membership)
        );
    }

    #[test]
    fn restore_plan_respects_opt_in_and_allowlist() {
        let pi_session_path = test_session_path("pi-session.jsonl");
        let session = super::super::snapshot::PaneAgentSessionSnapshot {
            source: "apollo:pi".into(),
            agent: "pi".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Path,
            value: pi_session_path.clone(),
        };

        assert!(restore_plan_for_snapshot(&session, false).is_none());
        assert_eq!(
            restore_plan_for_snapshot(&session, true).unwrap().argv,
            vec!["pi", "--session", pi_session_path.as_str()]
        );

        let unsupported_path = super::super::snapshot::PaneAgentSessionSnapshot {
            source: "apollo:claude".into(),
            agent: "claude".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Path,
            value: test_session_path("claude-session"),
        };
        assert!(restore_plan_for_snapshot(&unsupported_path, true).is_none());
    }

    #[test]
    fn restore_plan_selection_suppresses_duplicates() {
        let pi_session_path = test_session_path("pi-session.jsonl");
        let session = super::super::snapshot::PaneAgentSessionSnapshot {
            source: "apollo:pi".into(),
            agent: "pi".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Path,
            value: pi_session_path.clone(),
        };
        let mut resumed = HashSet::new();

        assert!(take_restore_plan_for_snapshot(&session, false, &mut resumed).is_none());
        assert!(resumed.is_empty());

        let first = take_restore_plan_for_snapshot(&session, true, &mut resumed)
            .expect("first restore should get a plan");
        assert_eq!(
            first.argv,
            vec!["pi", "--session", pi_session_path.as_str()]
        );
        assert!(take_restore_plan_for_snapshot(&session, true, &mut resumed).is_none());
    }

    #[test]
    fn pane_restore_startup_suppresses_history_for_native_agent_resume() {
        let session = super::super::snapshot::PaneAgentSessionSnapshot {
            source: "apollo:pi".into(),
            agent: "pi".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Path,
            value: test_session_path("pi-session.jsonl"),
        };
        let history = super::super::snapshot::PaneHistorySnapshot {
            ansi: "RESTORED_HISTORY\r\n".into(),
            lines: 1,
        };
        let mut resumed = HashSet::new();
        let mut agent_restore = AgentRestoreState {
            enabled: true,
            resumed_sessions: &mut resumed,
        };

        let startup = pane_restore_startup(
            Some(&session),
            None,
            std::path::Path::new("/a"),
            Some(&history),
            &mut agent_restore,
        );

        assert!(startup.restore_plan.is_some());
        assert!(startup.initial_history_ansi.is_none());
        assert!(!startup.duplicate_agent_session);
    }

    #[test]
    fn pane_restore_startup_suppresses_history_for_duplicate_native_agent_session() {
        let session = super::super::snapshot::PaneAgentSessionSnapshot {
            source: "apollo:pi".into(),
            agent: "pi".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Path,
            value: test_session_path("pi-session.jsonl"),
        };
        let history = super::super::snapshot::PaneHistorySnapshot {
            ansi: "RESTORED_HISTORY\r\n".into(),
            lines: 1,
        };
        let mut resumed = HashSet::new();
        let mut agent_restore = AgentRestoreState {
            enabled: true,
            resumed_sessions: &mut resumed,
        };

        let first = pane_restore_startup(
            Some(&session),
            None,
            std::path::Path::new("/a"),
            Some(&history),
            &mut agent_restore,
        );
        let duplicate = pane_restore_startup(
            Some(&session),
            None,
            std::path::Path::new("/a"),
            Some(&history),
            &mut agent_restore,
        );

        assert!(first.restore_plan.is_some());
        assert!(first.initial_history_ansi.is_none());
        assert!(duplicate.restore_plan.is_none());
        assert!(duplicate.initial_history_ansi.is_none());
        assert!(duplicate.duplicate_agent_session);
    }

    #[test]
    fn pane_restore_startup_prefers_reported_resume_argv() {
        let session = super::super::snapshot::PaneAgentSessionSnapshot {
            source: "apollo:pi".into(),
            agent: "pi".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Path,
            value: test_session_path("pi-session.jsonl"),
        };
        let resume = super::super::snapshot::PaneAgentResumeSnapshot {
            source: "apollo:pi".into(),
            agent: "pi".into(),
            argv: vec![
                "pi".into(),
                "--continue".into(),
                "--model".into(),
                "m".into(),
            ],
        };
        let history = super::super::snapshot::PaneHistorySnapshot {
            ansi: "RESTORED_HISTORY\r\n".into(),
            lines: 1,
        };
        let mut resumed = HashSet::new();
        let mut agent_restore = AgentRestoreState {
            enabled: true,
            resumed_sessions: &mut resumed,
        };

        let project_a = std::path::Path::new("/project-a");
        let project_b = std::path::Path::new("/project-b");
        let startup = pane_restore_startup(
            Some(&session),
            Some(&resume),
            project_a,
            Some(&history),
            &mut agent_restore,
        );
        let plan = startup.restore_plan.expect("reported resume plan");
        assert_eq!(plan.agent, "pi");
        assert_eq!(plan.argv, resume.argv);
        assert!(startup.initial_history_ansi.is_none());

        let custom = super::super::snapshot::PaneAgentResumeSnapshot {
            source: "prime-agent".into(),
            agent: "prime-agent".into(),
            argv: vec!["prime-agent".into(), "--continue".into()],
        };
        let first = pane_restore_startup(None, Some(&custom), project_a, None, &mut agent_restore);
        assert_eq!(first.restore_plan.unwrap().argv, custom.argv);
        let other_project =
            pane_restore_startup(None, Some(&custom), project_b, None, &mut agent_restore);
        assert!(other_project.restore_plan.is_some());
        let duplicate =
            pane_restore_startup(None, Some(&custom), project_a, None, &mut agent_restore);
        assert!(duplicate.restore_plan.is_none());
        assert!(duplicate.duplicate_agent_session);

        let mut resumed = HashSet::new();
        let mut disabled = AgentRestoreState {
            enabled: false,
            resumed_sessions: &mut resumed,
        };
        let startup = pane_restore_startup(
            None,
            Some(&custom),
            project_a,
            Some(&history),
            &mut disabled,
        );
        assert!(startup.restore_plan.is_none());
        assert_eq!(startup.initial_history_ansi, Some("RESTORED_HISTORY\r\n"));
    }

    #[test]
    fn pane_restore_startup_keeps_history_without_native_agent_resume() {
        let session = super::super::snapshot::PaneAgentSessionSnapshot {
            source: "apollo:pi".into(),
            agent: "pi".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Path,
            value: test_session_path("pi-session.jsonl"),
        };
        let history = super::super::snapshot::PaneHistorySnapshot {
            ansi: "RESTORED_HISTORY\r\n".into(),
            lines: 1,
        };
        let mut resumed = HashSet::new();
        let mut agent_restore = AgentRestoreState {
            enabled: false,
            resumed_sessions: &mut resumed,
        };

        let startup = pane_restore_startup(
            Some(&session),
            None,
            std::path::Path::new("/a"),
            Some(&history),
            &mut agent_restore,
        );

        assert!(startup.restore_plan.is_none());
        assert_eq!(startup.initial_history_ansi, Some("RESTORED_HISTORY\r\n"));
        assert!(!startup.duplicate_agent_session);
        assert!(resumed.is_empty());
    }

    #[test]
    fn restore_rehydrates_agent_session_metadata() {
        let session = super::super::snapshot::PaneAgentSessionSnapshot {
            source: "apollo:hermes".into(),
            agent: "hermes".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Id,
            value: "hermes-session".into(),
        };

        let preserved = restored_terminal_agent_session(Some(&session), false)
            .expect("restore should preserve metadata");
        assert_eq!(preserved.source, "apollo:hermes");
        assert_eq!(preserved.agent, "hermes");
        assert_eq!(preserved.session_ref.value, "hermes-session");
    }

    #[test]
    fn restore_does_not_rehydrate_duplicate_agent_session_metadata() {
        let session = super::super::snapshot::PaneAgentSessionSnapshot {
            source: "apollo:pi".into(),
            agent: "pi".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Path,
            value: test_session_path("pi-session.jsonl"),
        };
        let mut resumed = HashSet::new();
        assert!(take_restore_plan_for_snapshot(&session, true, &mut resumed).is_some());
        assert!(take_restore_plan_for_snapshot(&session, true, &mut resumed).is_none());

        assert!(restored_terminal_agent_session(Some(&session), true).is_none());
    }

    fn alias_restore(snapshot: &SessionSnapshot, resume: bool) -> RestoredSession {
        restore(
            snapshot,
            None,
            24,
            80,
            0,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            resume,
            mpsc::channel(32).0,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        )
    }

    fn alias_pane_snapshot(alias: Option<serde_json::Value>) -> SessionSnapshot {
        let (snapshot, _) = snapshot_with_saved_pane_history();
        let mut disk = serde_json::to_value(snapshot).unwrap();
        let pane = &mut disk["workspaces"][0]["tabs"][0]["panes"]["0"];
        pane["label"] = "shell label".into();
        pane["agent_name"] = "reviewer".into();
        if let Some(alias) = alias {
            pane["unmanaged_alias"] = alias;
        }
        serde_json::from_value(disk).unwrap()
    }

    fn alias_pi() -> serde_json::Value {
        serde_json::json!({"name":"reviewer", "owner":"pi"})
    }

    async fn alias_repair_missing_cwd(owned: bool) {
        let mut snapshot = alias_pane_snapshot(owned.then(alias_pi));
        let saved = snapshot.workspaces[0].tabs[0].panes.get_mut(&0).unwrap();
        let repaired = saved.cwd.clone();
        saved.cwd = repaired.join("__alias_missing_saved_directory__");
        assert!(!saved.cwd.exists());
        let (workspaces, terminals, runtimes) = alias_restore(&snapshot, false);
        assert!(runtimes.is_empty());
        let terminal = terminals.values().next().unwrap();
        assert!(terminal.restore_error.is_some());
        if crate::brand::IS_APOLLO_SERVER {
            assert!(!terminal.is_agent_terminal());
        }
        let mut saved =
            crate::persist::capture(&workspaces, &terminals, &runtimes.into(), Some(0), 0);
        let placeholder = saved.workspaces[0].tabs[0]
            .panes
            .values_mut()
            .next()
            .unwrap();
        if crate::brand::IS_APOLLO_SERVER {
            assert!(placeholder.agent_name.is_none());
        }
        assert_eq!(placeholder.label.as_deref(), Some("shell label"));
        placeholder.cwd = repaired;
        let saved = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        let (workspaces, terminals, runtimes) = alias_restore(&saved, false);
        assert_eq!(runtimes.len(), 1);
        let pane = workspaces[0].tabs[0].root_pane;
        let id = workspaces[0].terminal_id(pane).unwrap().clone();
        assert!(!terminals[&id].is_agent_terminal());
        let mut state = crate::app::AppState::test_new();
        state.workspaces = workspaces;
        state.active = Some(0);
        state.terminals = terminals;
        state.handle_app_event(AppEvent::HookStateReported {
            pane_id: pane,
            source: "reporter".into(),
            agent_label: "pi".into(),
            state: AgentState::Working,
            message: None,
            seq: Some(1),
            session_ref: None,
        });
        assert_eq!(
            state.terminals[&id].agent_name.as_deref(),
            (owned && crate::brand::IS_APOLLO_SERVER).then_some("reviewer")
        );
        state.assert_invariants_for_test();
    }

    #[tokio::test]
    async fn alias_legacy_name_never_recovers_after_placeholder_repair() {
        alias_repair_missing_cwd(false).await;
    }

    #[tokio::test]
    async fn alias_actual_pi_owner_recovers_after_placeholder_repair() {
        alias_repair_missing_cwd(true).await;
    }

    #[tokio::test]
    async fn alias_evidence_uses_incoming_kind_and_exact_ref_only_after_acceptance() {
        use crate::agent_resume::AgentSessionRef;
        let path = test_session_path("alias.jsonl");
        let saved_ref = AgentSessionRef::id(&path).unwrap();
        for (incoming_owner, incoming_ref, recovers) in [
            ("pi", AgentSessionRef::id(&path), true),
            ("pi", AgentSessionRef::id("different"), false),
            ("pi", AgentSessionRef::path(&path), false),
            ("codex", AgentSessionRef::id(&path), false),
        ] {
            let mut alias = alias_pi();
            alias["name"] = " QA / 审核 ".into();
            alias["session_ref"] = serde_json::to_value(&saved_ref).unwrap();
            let snapshot = alias_pane_snapshot(Some(alias));
            let (workspaces, terminals, _runtimes) = alias_restore(&snapshot, false);
            let pane = workspaces[0].tabs[0].root_pane;
            let id = workspaces[0].terminal_id(pane).unwrap().clone();
            let mut state = crate::app::AppState::test_new();
            state.workspaces = workspaces;
            state.terminals = terminals;
            let report = |agent: &str, reference: Option<AgentSessionRef>, seq| {
                AppEvent::HookStateReported {
                    pane_id: pane,
                    source: "reporter".into(),
                    agent_label: agent.into(),
                    state: AgentState::Working,
                    message: None,
                    seq: Some(seq),
                    session_ref: reference,
                }
            };
            state.handle_app_event(report("pi", None, 10));
            assert!(
                state.terminals[&id].agent_name.is_none(),
                "kind alone cannot prove a native session"
            );
            state.handle_app_event(report("codex", AgentSessionRef::id("old"), 9));
            state.handle_app_event(report("pi", Some(saved_ref.clone()), 8));
            assert!(
                state.terminals[&id].agent_name.is_none(),
                "stale reports cannot promote"
            );
            state.handle_app_event(report(incoming_owner, incoming_ref, 11));
            assert_eq!(
                state.terminals[&id].agent_name.as_deref(),
                (recovers && crate::brand::IS_APOLLO_SERVER).then_some(" QA / 审核 ")
            );
            if !recovers {
                assert!(
                    state.terminals[&id].unmanaged_alias().is_none(),
                    "contradiction must retire claim"
                );
            }
        }
    }

    #[tokio::test]
    async fn alias_accepted_session_without_visible_delta_promotes_exact_ref() {
        let mut alias = alias_pi();
        alias["owner"] = "codex".into();
        alias["session_ref"] = serde_json::json!({"kind":"id", "value":"keep"});
        let mut snapshot = alias_pane_snapshot(Some(alias));
        snapshot.workspaces[0].tabs[0]
            .panes
            .get_mut(&0)
            .unwrap()
            .agent_session = Some(PaneAgentSessionSnapshot {
            source: "apollo:codex".into(),
            agent: "codex".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Id,
            value: "keep".into(),
        });
        let (workspaces, terminals, _runtimes) = alias_restore(&snapshot, false);
        let pane = workspaces[0].tabs[0].root_pane;
        let id = workspaces[0].terminal_id(pane).unwrap().clone();
        let mut state = crate::app::AppState::test_new();
        state.workspaces = workspaces;
        state.terminals = terminals;
        state.handle_app_event(AppEvent::StateChanged {
            pane_id: pane,
            agent: Some(crate::detect::Agent::Codex),
            state: AgentState::Idle,
            visible_blocker: false,
            visible_working: false,
            process_exited: false,
            observed_at: std::time::Instant::now(),
        });
        assert!(
            state.terminals[&id].agent_name.is_none(),
            "screen state and disk ref are not proof"
        );
        let session = |ref_value: &str, seq| AppEvent::AgentSessionReported {
            pane_id: pane,
            source: "apollo:codex".into(),
            agent_label: "codex".into(),
            seq: Some(seq),
            session_ref: crate::agent_resume::AgentSessionRef::id(ref_value),
            session_start_source: None,
        };
        state.handle_app_event(session("unaccepted", 1));
        state.session_dirty = false;
        let updates = state.handle_app_event(session("keep", 2));
        assert_eq!(
            state.terminals[&id].agent_name.as_deref(),
            crate::brand::IS_APOLLO_SERVER.then_some("reviewer")
        );
        assert_eq!(!updates.is_empty(), crate::brand::IS_APOLLO_SERVER);
        assert_eq!(state.session_dirty, crate::brand::IS_APOLLO_SERVER);
    }

    #[tokio::test]
    async fn alias_duplicate_resume_never_acquires_the_suppressed_claim() {
        let original = alias_pane_snapshot(Some(alias_pi()));
        let mut disk = serde_json::to_value(original).unwrap();
        let tabs = disk["workspaces"][0]["tabs"].as_array_mut().unwrap();
        tabs[0]["panes"]["0"]["agent_resume"] =
            serde_json::json!({"source":"reporter", "agent":"pi", "argv":["pi","--continue"]});
        let mut duplicate = tabs[0].clone();
        let original = duplicate["panes"]
            .as_object_mut()
            .unwrap()
            .remove("0")
            .unwrap();
        duplicate["panes"]["1"] = original;
        duplicate["layout"] = serde_json::json!({"Pane":1});
        duplicate["panes"]["1"]["unmanaged_alias"]["name"] = "duplicate".into();
        duplicate["panes"]["1"]["agent_name"] = "duplicate".into();
        tabs.push(duplicate);
        let snapshot = serde_json::from_value(disk).unwrap();
        let (workspaces, terminals, runtimes) = alias_restore(&snapshot, true);
        let [first, second] = &workspaces[0].tabs[..] else {
            panic!("two tabs")
        };
        let owner = &terminals[first.terminal_id(first.root_pane).unwrap()];
        let duplicate = &terminals[second.terminal_id(second.root_pane).unwrap()];
        assert!(owner.pending_agent_resume_plan.is_some());
        assert!(duplicate.pending_agent_resume_plan.is_none());
        assert_eq!(runtimes.len(), 1);
        assert_eq!(
            owner.unmanaged_alias().is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
        if crate::brand::IS_APOLLO_SERVER {
            assert!(!owner.is_agent_terminal(), "resume argv is not live proof");
        }
        assert!(duplicate.unmanaged_alias().is_none());
    }

    #[tokio::test]
    async fn alias_all_conflicting_restored_claims_are_removed_before_reports() {
        let original = alias_pane_snapshot(Some(alias_pi()));
        let mut disk = serde_json::to_value(original).unwrap();
        let tabs = disk["workspaces"][0]["tabs"].as_array_mut().unwrap();
        for (number, role) in [(1, "deferred"), (2, "unavailable")] {
            let mut tab = tabs[0].clone();
            let mut pane = tab["panes"].as_object_mut().unwrap().remove("0").unwrap();
            if role == "deferred" {
                pane["agent_resume"] = serde_json::json!({"source":"reporter", "agent":"pi", "argv":["pi","--continue"]});
            } else {
                pane["cwd"] = serde_json::to_value(
                    std::env::current_dir()
                        .unwrap()
                        .join("__missing_alias_pane__"),
                )
                .unwrap();
            }
            tab["panes"][number.to_string()] = pane;
            tab["layout"] = serde_json::json!({"Pane":number});
            tabs.push(tab);
        }
        let (workspaces, terminals, _runtimes) =
            alias_restore(&serde_json::from_value(disk).unwrap(), true);
        assert_eq!(terminals.len(), 3);
        let first = workspaces[0].tabs[0].root_pane;
        let mut state = crate::app::AppState::test_new();
        state.workspaces = workspaces;
        state.terminals = terminals;
        assert!(state
            .terminals
            .values()
            .all(|t| t.unmanaged_alias().is_none()));
        state.handle_app_event(AppEvent::HookStateReported {
            pane_id: first,
            source: "reporter".into(),
            agent_label: "pi".into(),
            state: AgentState::Idle,
            message: None,
            seq: Some(1),
            session_ref: None,
        });
        assert!(state
            .terminals
            .values()
            .all(|t| t.agent_name.is_none() || !crate::brand::IS_APOLLO_SERVER));
    }

    #[tokio::test]
    async fn alias_process_proof_never_uses_background_screen_history_title_resume_or_exit() {
        let (workspaces, terminals, _runtimes) =
            alias_restore(&alias_pane_snapshot(Some(alias_pi())), false);
        let pane = workspaces[0].tabs[0].root_pane;
        let id = workspaces[0].terminal_id(pane).unwrap().clone();
        let mut state = crate::app::AppState::test_new();
        state.workspaces = workspaces;
        state.terminals = terminals;
        state
            .terminals
            .get_mut(&id)
            .unwrap()
            .set_terminal_title(Some("pi".into()));
        // StateChanged is also what a held background job can produce; only
        // AgentProcessDetected comes from a positive foreground acquisition.
        for process_exited in [false, true] {
            state.handle_app_event(AppEvent::StateChanged {
                pane_id: pane,
                agent: Some(crate::detect::Agent::Pi),
                state: AgentState::Working,
                visible_blocker: false,
                visible_working: true,
                process_exited,
                observed_at: std::time::Instant::now(),
            });
            assert!(state.terminals[&id].agent_name.is_none());
        }
        state.handle_app_event(AppEvent::AgentResumeReported {
            pane_id: pane,
            source: "reporter".into(),
            agent_label: "pi".into(),
            seq: Some(1),
            argv: vec!["pi".into()],
        });
        assert!(state.terminals[&id].agent_name.is_none());
        state.handle_app_event(AppEvent::AgentProcessDetected {
            pane_id: pane,
            agent: crate::detect::Agent::Pi,
            observed_at: std::time::Instant::now(),
        });
        assert_eq!(
            state.terminals[&id].agent_name.is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn alias_mixed_handoff_keeps_only_the_imported_active_name() {
        let mut disk = serde_json::to_value(alias_pane_snapshot(Some(alias_pi()))).unwrap();
        let tabs = disk["workspaces"][0]["tabs"].as_array_mut().unwrap();
        let mut second = tabs[0].clone();
        let mut pane = second["panes"]
            .as_object_mut()
            .unwrap()
            .remove("0")
            .unwrap();
        pane["agent_name"] = "other".into();
        pane["unmanaged_alias"]["name"] = "other".into();
        second["panes"]["1"] = pane;
        second["layout"] = serde_json::json!({"Pane":1});
        tabs.push(second);
        let snapshot = serde_json::from_value(disk).unwrap();
        let (ws, _, runtimes) = alias_restore(&snapshot, false);
        let first = &ws[0].tabs[0];
        let original = &runtimes[first.terminal_id(first.root_pane).unwrap()];
        original
            .pause_handoff_reader(std::time::Duration::from_secs(2))
            .unwrap();
        let mut imports = HashMap::from([(
            0,
            crate::handoff_runtime::ImportedHandoffRuntime {
                master_fd: original.duplicate_handoff_fd().unwrap(),
                state: original.handoff_runtime_state(0),
            },
        )]);
        let (ws, terminals, _imported) = restore_handoff(
            &snapshot,
            0,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            &mut imports,
            mpsc::channel(32).0,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        )
        .unwrap();
        let [first, second] = &ws[0].tabs[..] else {
            panic!("two tabs")
        };
        let a = &terminals[first.terminal_id(first.root_pane).unwrap()];
        let b = &terminals[second.terminal_id(second.root_pane).unwrap()];
        assert_eq!(a.agent_name.as_deref(), Some("reviewer"));
        assert!(!b.is_agent_terminal());
        assert_eq!(
            a.unmanaged_alias().map(|a| a.owner),
            crate::brand::IS_APOLLO_SERVER.then(|| "pi".into())
        );
        assert_eq!(
            b.dormant_alias_name(),
            crate::brand::IS_APOLLO_SERVER.then_some("other")
        );
    }

    #[cfg(unix)]
    fn alias_handoff_fixture(snapshot: &SessionSnapshot, num_imports: usize) -> RestoredSession {
        let (ws, _, runtimes) = alias_restore(snapshot, false);
        let mut imports = HashMap::new();
        for (index, tab) in ws[0].tabs.iter().enumerate().take(num_imports) {
            let runtime = &runtimes[tab.terminal_id(tab.root_pane).unwrap()];
            runtime
                .pause_handoff_reader(std::time::Duration::from_secs(2))
                .unwrap();
            imports.insert(
                index as u32,
                crate::handoff_runtime::ImportedHandoffRuntime {
                    master_fd: runtime.duplicate_handoff_fd().unwrap(),
                    state: runtime.handoff_runtime_state(index as u32),
                },
            );
        }
        restore_handoff(
            snapshot,
            0,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            &mut imports,
            mpsc::channel(32).0,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        )
        .unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn alias_audit_imported_live_claim_beats_dormant_but_two_live_claims_both_lose() {
        let mut disk = serde_json::to_value(alias_pane_snapshot(Some(alias_pi()))).unwrap();
        let tabs = disk["workspaces"][0]["tabs"].as_array_mut().unwrap();
        for n in 1..4 {
            let mut tab = tabs[0].clone();
            let pane = tab["panes"].as_object_mut().unwrap().remove("0").unwrap();
            tab["panes"][n.to_string()] = pane;
            tab["layout"] = serde_json::json!({"Pane":n});
            tabs.push(tab);
        }
        let snap = serde_json::from_value(disk).unwrap();
        for num_imports in [1, 2] {
            let (ws, terms, _rt) = alias_handoff_fixture(&snap, num_imports);
            for (index, tab) in ws[0].tabs.iter().enumerate() {
                let term = &terms[tab.terminal_id(tab.root_pane).unwrap()];
                assert_eq!(
                    term.agent_name.as_deref(),
                    (index < num_imports && (num_imports == 1 || !crate::brand::IS_APOLLO_SERVER))
                        .then_some("reviewer")
                );
                assert!(term.dormant_alias_name().is_none());
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn alias_audit_imported_legacy_name_retains_continuity_without_minting_disk_owner() {
        let snapshot = alias_pane_snapshot(None);
        let (ws, mut terms, rts) = alias_handoff_fixture(&snapshot, 1);
        let tab = &ws[0].tabs[0];
        let pane = tab.root_pane;
        let id = tab.terminal_id(pane).unwrap();
        assert_eq!(terms[id].agent_name.as_deref(), Some("reviewer"));
        terms.get_mut(id).unwrap().set_detected_agent_process_at(
            crate::detect::Agent::Pi,
            std::time::Instant::now(),
            true,
        );
        let captured = crate::persist::capture(&ws, &terms, &rts.into(), Some(0), 0);
        assert!(captured.workspaces[0].tabs[0].panes[&pane.raw()]
            .unmanaged_alias
            .is_none());
        let (ws, terms, _rt) = alias_restore(&captured, false);
        let tab = &ws[0].tabs[0];
        let pane = tab.root_pane;
        let id = tab.terminal_id(pane).unwrap().clone();
        assert!(!terms[&id].is_agent_terminal());
        let mut state = crate::app::AppState::test_new();
        state.workspaces = ws;
        state.terminals = terms;
        state.handle_app_event(AppEvent::HookStateReported {
            pane_id: pane,
            source: "reporter".into(),
            agent_label: "pi".into(),
            state: AgentState::Idle,
            message: None,
            seq: Some(1),
            session_ref: None,
        });
        assert!(state.terminals[&id].agent_name.is_none());
    }

    #[tokio::test]
    async fn alias_coerced_hook_ref_is_not_proof_and_retires_without_visible_event() {
        let expected = crate::agent_resume::AgentSessionRef::id("saved").unwrap();
        let mut alias = alias_pi();
        alias["session_ref"] = serde_json::to_value(&expected).unwrap();
        let (workspaces, terminals, _runtimes) =
            alias_restore(&alias_pane_snapshot(Some(alias)), false);
        let pane = workspaces[0].tabs[0].root_pane;
        let id = workspaces[0].terminal_id(pane).unwrap().clone();
        let mut state = crate::app::AppState::test_new();
        state.workspaces = workspaces;
        state.terminals = terminals;
        let report = |seq, reference| AppEvent::HookStateReported {
            pane_id: pane,
            source: "reporter".into(),
            agent_label: "pi".into(),
            state: AgentState::Working,
            message: None,
            seq: Some(seq),
            session_ref: reference,
        };
        state.handle_app_event(report(1, None));
        state
            .terminals
            .get_mut(&id)
            .unwrap()
            .set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
                source: "reporter".into(),
                agent: "pi".into(),
                session_ref: expected.clone(),
            });
        state.session_dirty = false;
        let updates =
            state.handle_app_event(report(2, crate::agent_resume::AgentSessionRef::id("other")));
        assert!(updates.is_empty());
        assert_eq!(state.session_dirty, crate::brand::IS_APOLLO_SERVER);
        assert!(
            state.terminals[&id].session_ref_is_current(&expected),
            "stock arbitration retained old ref"
        );
        assert!(state.terminals[&id].unmanaged_alias().is_none());
        state.handle_app_event(report(3, Some(expected)));
        assert!(state.terminals[&id].agent_name.is_none());
    }

    #[tokio::test]
    async fn alias_recovered_name_retires_on_accepted_contradiction_even_when_native_ref_is_retained(
    ) {
        let expected = crate::agent_resume::AgentSessionRef::id("saved").unwrap();
        let mut alias = alias_pi();
        alias["session_ref"] = serde_json::to_value(&expected).unwrap();
        let (ws, terms, _rt) = alias_restore(&alias_pane_snapshot(Some(alias)), false);
        let pane = ws[0].tabs[0].root_pane;
        let id = ws[0].terminal_id(pane).unwrap().clone();
        let mut state = crate::app::AppState::test_new();
        state.workspaces = ws;
        state.terminals = terms;
        let report = |seq, value| AppEvent::HookStateReported {
            pane_id: pane,
            source: "reporter".into(),
            agent_label: "pi".into(),
            state: AgentState::Working,
            message: None,
            seq: Some(seq),
            session_ref: crate::agent_resume::AgentSessionRef::id(value),
        };
        state.handle_app_event(report(2, "saved"));
        state.handle_app_event(report(1, "other"));
        assert_eq!(
            state.terminals[&id].agent_name.is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
        state.handle_app_event(report(3, "other"));
        assert!(state.terminals[&id].session_ref_is_current(&expected));
        assert!(state.terminals[&id].agent_name.is_none());
    }

    #[tokio::test]
    async fn alias_retired_restored_contradiction_never_seeds_a_later_explicit_rename() {
        for recovered in [false, true] {
            let expected = crate::agent_resume::AgentSessionRef::id("old").unwrap();
            let mut alias = alias_pi();
            alias["session_ref"] = serde_json::to_value(&expected).unwrap();
            let (ws, terms, _rt) = alias_restore(&alias_pane_snapshot(Some(alias)), false);
            let pane = ws[0].tabs[0].root_pane;
            let id = ws[0].terminal_id(pane).unwrap().clone();
            let mut state = crate::app::AppState::test_new();
            state.workspaces = ws;
            state.terminals = terms;
            state
                .terminals
                .get_mut(&id)
                .unwrap()
                .set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
                    source: "reporter".into(),
                    agent: "pi".into(),
                    session_ref: expected.clone(),
                });
            let hook = |seq, value| AppEvent::HookStateReported {
                pane_id: pane,
                source: "reporter".into(),
                agent_label: "pi".into(),
                state: AgentState::Working,
                message: None,
                seq: Some(seq),
                session_ref: crate::agent_resume::AgentSessionRef::id(value),
            };
            if recovered {
                state.handle_app_event(hook(1, "old"));
            }
            state.handle_app_event(hook(2, "other"));
            let terminal = state.terminals.get_mut(&id).unwrap();
            assert!(terminal.unmanaged_alias().is_none());
            assert!(terminal.agent_name.is_none());
            assert!(terminal.session_ref_is_current(&expected));
            terminal.set_agent_name("explicit".into());
            if crate::brand::IS_APOLLO_SERVER {
                assert_eq!(
                    terminal.unmanaged_alias().unwrap().session_ref,
                    recovered.then_some(expected)
                );
            }
        }
    }

    #[test]
    fn alias_disk_writer_commits_alias_only_changes_with_unchanged_history_hash() {
        let fork = alias_pane_snapshot(Some(alias_pi()));
        let mut stock = serde_json::to_value(&fork).unwrap();
        let pane = &mut stock["workspaces"][0]["tabs"][0]["panes"]["0"];
        pane.as_object_mut().unwrap().remove("unmanaged_alias");
        let stock: SessionSnapshot = serde_json::from_value(stock).unwrap();
        let path = std::env::temp_dir().join(format!("apollo-alias-{}.json", TerminalId::alloc()));
        for (snapshot, has_alias) in [(&fork, crate::brand::IS_APOLLO_SERVER), (&stock, false)] {
            super::super::io::save_to_path(&path, snapshot).unwrap();
            let disk: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let pane = &disk["workspaces"][0]["tabs"][0]["panes"]["0"];
            assert_eq!(pane.get("unmanaged_alias").is_some(), has_alias);
            assert_eq!(pane["agent_name"], "reviewer");
        }
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            super::super::snapshot::layout_fingerprint(&fork),
            super::super::snapshot::layout_fingerprint(&stock)
        );
    }

    #[tokio::test]
    async fn alias_actual_custom_owner_preserves_case_and_does_not_fall_back_to_saved_kind() {
        for (incoming, matches) in [("My Worker", true), ("my worker", false)] {
            let mut alias = alias_pi();
            alias["owner"] = "My Worker".into();
            let (workspaces, terminals, _runtimes) =
                alias_restore(&alias_pane_snapshot(Some(alias)), false);
            let pane = workspaces[0].tabs[0].root_pane;
            let id = workspaces[0].terminal_id(pane).unwrap().clone();
            let mut state = crate::app::AppState::test_new();
            state.workspaces = workspaces;
            state.terminals = terminals;
            state.handle_app_event(AppEvent::HookStateReported {
                pane_id: pane,
                source: "reporter".into(),
                agent_label: incoming.into(),
                state: AgentState::Working,
                message: None,
                seq: Some(1),
                session_ref: None,
            });
            assert_eq!(
                state.terminals[&id].agent_name.is_some(),
                matches && crate::brand::IS_APOLLO_SERVER
            );
            if let Some(alias) = state.terminals[&id].unmanaged_alias() {
                assert_eq!(alias.owner, "My Worker");
            }
        }
    }

    #[tokio::test]
    async fn alias_duplicate_resume_spawn_failure_cannot_resurrect_suppressed_claim() {
        let original = alias_pane_snapshot(Some(alias_pi()));
        let mut disk = serde_json::to_value(original).unwrap();
        let tabs = disk["workspaces"][0]["tabs"].as_array_mut().unwrap();
        tabs[0]["panes"]["0"]["agent_resume"] =
            serde_json::json!({"source":"reporter", "agent":"pi", "argv":["pi","--continue"]});
        let mut duplicate = tabs[0].clone();
        let mut pane = duplicate["panes"]
            .as_object_mut()
            .unwrap()
            .remove("0")
            .unwrap();
        pane["unmanaged_alias"]["name"] = "duplicate".into();
        pane["agent_name"] = "duplicate".into();
        duplicate["panes"]["1"] = pane;
        duplicate["layout"] = serde_json::json!({"Pane":1});
        tabs.push(duplicate);
        let (ws, terms, _rt) = restore(
            &serde_json::from_value(disk).unwrap(),
            None,
            24,
            80,
            0,
            "__alias_missing_shell__",
            crate::config::ShellModeConfig::NonLogin,
            true,
            mpsc::channel(32).0,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        );
        let duplicate = &ws[0].tabs[1];
        let term = &terms[duplicate.terminal_id(duplicate.root_pane).unwrap()];
        assert!(term.restore_error.is_some());
        assert!(term.unmanaged_alias().is_none());
        if crate::brand::IS_APOLLO_SERVER {
            assert!(term.reported_resume().is_none());
        }
    }

    #[test]
    fn alias_disk_validation_drops_whole_malformed_claim_not_layout() {
        for (field, invalid) in [
            ("owner", serde_json::json!("")),
            ("owner", serde_json::json!(" pi ")),
            ("owner", serde_json::json!("p\ni")),
            ("name", serde_json::json!("Invalid\nName")),
            (
                "session_ref",
                serde_json::json!({"kind":"future", "value":"x"}),
            ),
            ("session_ref", serde_json::json!({"kind":"id", "value":""})),
            (
                "session_ref",
                serde_json::json!({"kind":"path", "value":"relative"}),
            ),
            ("session_ref", serde_json::json!({"kind":"id"})),
        ] {
            let mut alias = alias_pi();
            alias[field] = invalid;
            let snapshot = alias_pane_snapshot(Some(alias.clone()));
            let pane = &snapshot.workspaces[0].tabs[0].panes[&0];
            assert!(
                serde_json::to_value(pane)
                    .unwrap()
                    .get("unmanaged_alias")
                    .is_none(),
                "{alias}"
            );
        }
    }

    #[test]
    fn alias_audit_disk_validation_null_wrong_owner_path_and_normalized_known_kind() {
        let path = test_session_path("really-absolute");
        for (alias, expected) in [
            (
                serde_json::json!({"name":"reviewer","owner":"pi","session_ref":null}),
                None,
            ),
            (
                serde_json::json!({"name":"reviewer","owner":"codex","session_ref":{"kind":"path","value":path}}),
                None,
            ),
            (
                serde_json::json!({"name":"reviewer","owner":"Claude-Code"}),
                Some("claude"),
            ),
        ] {
            let snap = alias_pane_snapshot(Some(alias));
            let pane = &snap.workspaces[0].tabs[0].panes[&0];
            assert_eq!(
                pane.unmanaged_alias.as_ref().map(|a| a.owner.as_str()),
                expected.filter(|_| crate::brand::IS_APOLLO_SERVER)
            );
        }
    }

    #[tokio::test]
    async fn alias_audit_saved_pi_scrollback_and_valid_legacy_name_are_not_owner_proof() {
        for recorded_owner in [true, false] {
            let snapshot = alias_pane_snapshot(recorded_owner.then(alias_pi));
            let (_, mut history) = snapshot_with_saved_pane_history();
            history.layout_fingerprint = super::super::snapshot::layout_fingerprint(&snapshot);
            let saved = history.workspaces[0].tabs[0].panes.get_mut(&0).unwrap();
            saved.ansi = "Pi previous working history\r\n".into();
            saved.lines = 1;
            let (ws, terms, rts) = restore(
                &snapshot,
                Some(&history),
                8,
                80,
                4096,
                test_restore_shell(),
                crate::config::ShellModeConfig::NonLogin,
                false,
                mpsc::channel(16).0,
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            );
            let tab = &ws[0].tabs[0];
            let pane = tab.root_pane;
            let id = tab.terminal_id(pane).unwrap().clone();
            assert!(rts[&id]
                .recent_unwrapped_text(8)
                .contains("Pi previous working history"));
            assert!(!terms[&id].is_agent_terminal());
            let mut state = crate::app::AppState::test_new();
            state.workspaces = ws;
            state.terminals = terms;
            state.handle_app_event(AppEvent::HookStateReported {
                pane_id: pane,
                source: "reporter".into(),
                agent_label: "pi".into(),
                state: AgentState::Idle,
                message: None,
                seq: Some(1),
                session_ref: None,
            });
            assert_eq!(
                state.terminals[&id].agent_name.is_some(),
                recorded_owner && crate::brand::IS_APOLLO_SERVER
            );
        }
    }

    #[tokio::test]
    async fn alias_audit_queued_process_observations_cannot_undo_newer_fallback_or_exit() {
        for exited in [false, true] {
            let (ws, terms, _rt) = alias_restore(&alias_pane_snapshot(Some(alias_pi())), false);
            let tab = &ws[0].tabs[0];
            let pane = tab.root_pane;
            let id = tab.terminal_id(pane).unwrap().clone();
            let mut state = crate::app::AppState::test_new();
            state.workspaces = ws;
            state.terminals = terms;
            let at = std::time::Instant::now();
            let newer = at + std::time::Duration::from_secs(5);
            state.handle_app_event(AppEvent::StateChanged {
                pane_id: pane,
                agent: Some(crate::detect::Agent::Pi),
                state: AgentState::Idle,
                visible_blocker: false,
                visible_working: false,
                process_exited: exited,
                observed_at: newer,
            });
            for delay in [1, 2] {
                state.handle_app_event(AppEvent::AgentProcessDetected {
                    pane_id: pane,
                    agent: crate::detect::Agent::Pi,
                    observed_at: at + std::time::Duration::from_secs(delay),
                });
                assert!(state.terminals[&id].agent_name.is_none());
            }
            state.handle_app_event(AppEvent::AgentProcessDetected {
                pane_id: pane,
                agent: crate::detect::Agent::Pi,
                observed_at: newer + std::time::Duration::from_secs(1),
            });
            assert_eq!(
                state.terminals[&id].agent_name.is_some(),
                crate::brand::IS_APOLLO_SERVER
            );
        }
    }

    #[tokio::test]
    async fn alias_audit_process_observed_before_suppression_cannot_acquire_even_without_fallback()
    {
        let (ws, terms, _rt) = alias_restore(&alias_pane_snapshot(Some(alias_pi())), false);
        let tab = &ws[0].tabs[0];
        let pane = tab.root_pane;
        let id = tab.terminal_id(pane).unwrap().clone();
        let mut state = crate::app::AppState::test_new();
        state.workspaces = ws;
        state.terminals = terms;
        let before = std::time::Instant::now();
        // An official sequenced hook from a not-yet-detected Pi is parked,
        // not accepted. The preceding queued probe cannot clear its fence.
        state.handle_app_event(AppEvent::HookStateReported {
            pane_id: pane,
            source: "apollo:pi".into(),
            agent_label: "pi".into(),
            state: AgentState::Working,
            message: None,
            seq: Some(1),
            session_ref: crate::agent_resume::AgentSessionRef::id("pending"),
        });
        state.handle_app_event(AppEvent::AgentProcessDetected {
            pane_id: pane,
            agent: crate::detect::Agent::Pi,
            observed_at: before,
        });
        assert!(state.terminals[&id].agent_name.is_none());
        state.handle_app_event(AppEvent::AgentProcessDetected {
            pane_id: pane,
            agent: crate::detect::Agent::Pi,
            observed_at: std::time::Instant::now(),
        });
        assert_eq!(
            state.terminals[&id].agent_name.is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
    }

    #[test]
    fn alias_disk_layout_hash_matches_stock_reader_without_extension() {
        let stock = alias_pane_snapshot(None);
        let fork = alias_pane_snapshot(Some(alias_pi()));
        assert_eq!(
            super::super::snapshot::layout_fingerprint(&stock),
            super::super::snapshot::layout_fingerprint(&fork)
        );
        let pane = serde_json::to_value(&fork.workspaces[0].tabs[0].panes[&0]).unwrap();
        assert_eq!(
            pane.get("unmanaged_alias").is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
    }

    #[tokio::test]
    async fn failed_cold_restore_preserves_panes_and_saved_directories() {
        for missing_shell in [false, true] {
            let mut snapshot: SessionSnapshot = serde_json::from_str(include_str!(
                "../../tests/fixtures/session/current-apollo-session.json"
            ))
            .unwrap();
            let cwd = std::env::current_dir().unwrap();
            let missing = cwd.join("__apollo_missing_restore_directory__");
            assert!(!missing.exists());
            for workspace in &mut snapshot.workspaces {
                workspace.identity_cwd = cwd.clone();
                for tab in &mut workspace.tabs {
                    for pane in tab.panes.values_mut() {
                        pane.cwd = cwd.clone();
                    }
                }
            }
            let membership = crate::workspace::WorktreeSpaceMembership {
                key: "saved-repo-key".into(),
                label: "saved-repo".into(),
                repo_root: cwd.clone(),
                checkout_path: missing.clone(),
                is_linked_worktree: true,
            };
            snapshot.workspaces[0].worktree_space = Some(membership.clone());
            let failed = snapshot.workspaces[0].tabs[0].panes.get_mut(&1).unwrap();
            failed.cwd = missing.clone();
            failed.label = Some("keep my pane".into());
            failed.agent_session = Some(super::super::snapshot::PaneAgentSessionSnapshot {
                source: "apollo:opencode".into(),
                agent: "opencode".into(),
                kind: crate::agent_resume::AgentSessionRefKind::Id,
                value: "keep-my-session".into(),
            });
            let (events, _rx) = mpsc::channel(32);
            let (workspaces, terminals, runtimes) = restore(
                &snapshot,
                None,
                24,
                80,
                0,
                if missing_shell {
                    "__apollo_missing_restore_shell__"
                } else {
                    test_restore_shell()
                },
                crate::config::ShellModeConfig::NonLogin,
                false,
                events,
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            );
            let runtimes = crate::terminal::TerminalRuntimeRegistry::from(runtimes);
            let captured = crate::persist::capture(&workspaces, &terminals, &runtimes, Some(0), 0);
            assert_eq!(
                captured.workspaces.len(),
                2,
                "a launch failure must not delete a workspace"
            );
            assert_eq!(captured.workspaces[0].tabs.len(), 2);
            assert_eq!(
                captured.workspaces[0].worktree_space,
                Some(membership),
                "an unavailable checkout must retain its saved repository group across restart"
            );
            let pane = captured.workspaces[0].tabs[0]
                .panes
                .values()
                .next()
                .unwrap();
            assert_eq!(
                pane.cwd, missing,
                "fallback cwd must not replace saved intent"
            );
            assert_eq!(pane.label.as_deref(), Some("keep my pane"));
            assert_eq!(
                pane.agent_session.as_ref().unwrap().value,
                "keep-my-session"
            );
            let root = workspaces[0].tabs[0].root_pane;
            let terminal_id = workspaces[0].tabs[0].terminal_id(root).unwrap();
            assert!(
                runtimes.get(terminal_id).is_none(),
                "do not open a replacement shell elsewhere"
            );
            let healthy = workspaces[1].tabs[0]
                .terminal_id(workspaces[1].tabs[0].root_pane)
                .unwrap();
            assert_eq!(runtimes.get(healthy).is_some(), !missing_shell);
            assert!(terminals[terminal_id].restore_error.is_some());
            let mut state = crate::app::AppState::test_new();
            state.workspaces = workspaces;
            state.terminals = terminals;
            state.active = Some(0);
            state.assert_invariants_for_test();
        }
    }

    #[tokio::test]
    async fn restore_carries_persisted_agent_session_metadata() {
        let cwd = std::env::current_dir().unwrap();
        let snapshot = SessionSnapshot {
            version: super::super::snapshot::SNAPSHOT_VERSION,
            workspaces: vec![WorkspaceSnapshot {
                id: Some("workspace".into()),
                custom_name: None,
                identity_cwd: cwd.clone(),
                worktree_space: None,
                public_pane_numbers: HashMap::new(),
                next_public_pane_number: 0,
                public_tab_numbers: Vec::new(),
                next_public_tab_number: 0,
                tabs: vec![TabSnapshot {
                    custom_name: None,
                    layout: LayoutSnapshot::Pane(0),
                    panes: HashMap::from([(
                        0,
                        super::super::snapshot::PaneSnapshot {
                            cwd,
                            label: Some("reviewer".into()),
                            agent_name: Some("reviewer".into()),
                            unmanaged_alias: None,
                            managed_agent_kind: Some("opencode".into()),
                            agent_session: Some(super::super::snapshot::PaneAgentSessionSnapshot {
                                source: "apollo:opencode".into(),
                                agent: "opencode".into(),
                                kind: crate::agent_resume::AgentSessionRefKind::Id,
                                value: "opencode-session".into(),
                            }),
                            agent_resume: None,
                            launch_argv: None,
                        },
                    )]),
                    zoomed: false,
                    focused: Some(0),
                    root_pane: Some(0),
                }],
                active_tab: 0,
            }],
            active: Some(0),
            selected: 0,
            sidebar_width: None,
            sidebar_section_split: None,
            collapsed_space_keys: Default::default(),
            detached_agents: Vec::new(),
        };
        let (events, _event_rx) = mpsc::channel(4);

        let (_workspaces, terminals, _runtimes) = restore(
            &snapshot,
            None,
            24,
            80,
            0,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            false,
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        );

        let terminal = terminals
            .values()
            .next()
            .expect("restored terminal should exist");
        assert!(
            !terminal.respawn_shell_on_exit,
            "agent sessions should not use native restore lifecycle when resume_agents_on_restore is disabled"
        );
        assert_eq!(terminal.agent_name, None);
        assert_eq!(terminal.manual_label.as_deref(), Some("reviewer"));
        let session = terminal
            .persisted_agent_session
            .as_ref()
            .expect("persisted agent session should survive restore");
        assert_eq!(session.source, "apollo:opencode");
        assert_eq!(session.agent, "opencode");
        assert_eq!(session.session_ref.value, "opencode-session");
    }

    #[tokio::test]
    async fn restore_preserves_public_id_mapping_after_pane_id_remap() {
        let cwd = std::env::current_dir().unwrap();
        let snapshot = SessionSnapshot {
            version: super::super::snapshot::SNAPSHOT_VERSION,
            workspaces: vec![WorkspaceSnapshot {
                id: Some("w1".into()),
                custom_name: None,
                identity_cwd: cwd.clone(),
                worktree_space: None,
                public_pane_numbers: HashMap::from([(10, 1), (20, 3)]),
                next_public_pane_number: 4,
                public_tab_numbers: vec![5],
                next_public_tab_number: 6,
                tabs: vec![TabSnapshot {
                    custom_name: None,
                    layout: LayoutSnapshot::Split {
                        direction: super::super::snapshot::DirectionSnapshot::Horizontal,
                        ratio: 0.5,
                        first: Box::new(LayoutSnapshot::Pane(10)),
                        second: Box::new(LayoutSnapshot::Pane(20)),
                    },
                    panes: HashMap::from([
                        (
                            10,
                            super::super::snapshot::PaneSnapshot {
                                cwd: cwd.clone(),
                                label: None,
                                agent_name: None,
                                unmanaged_alias: None,
                                managed_agent_kind: None,
                                agent_session: None,
                                agent_resume: None,
                                launch_argv: None,
                            },
                        ),
                        (
                            20,
                            super::super::snapshot::PaneSnapshot {
                                cwd: cwd.clone(),
                                label: None,
                                agent_name: None,
                                unmanaged_alias: None,
                                managed_agent_kind: None,
                                agent_session: None,
                                agent_resume: None,
                                launch_argv: None,
                            },
                        ),
                    ]),
                    zoomed: false,
                    focused: Some(10),
                    root_pane: Some(10),
                }],
                active_tab: 0,
            }],
            active: Some(0),
            selected: 0,
            sidebar_width: None,
            sidebar_section_split: None,
            collapsed_space_keys: Default::default(),
            detached_agents: Vec::new(),
        };
        let (events, _event_rx) = mpsc::channel(4);

        let (workspaces, _terminals, _runtimes) = restore(
            &snapshot,
            None,
            24,
            80,
            0,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            false,
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        );

        let workspace = workspaces.first().expect("workspace should restore");
        let mut public_numbers: Vec<_> = workspace.public_pane_numbers.values().copied().collect();
        public_numbers.sort_unstable();
        assert_eq!(public_numbers, vec![1, 3]);
        assert_eq!(workspace.next_public_pane_number, 4);
        assert_eq!(workspace.tabs[0].number, 5);
        assert_eq!(workspace.next_public_tab_number, 6);
    }

    #[tokio::test]
    async fn cold_restore_with_gapped_public_tab_numbers_drops_unmanaged_agent_name() {
        let cwd = std::env::current_dir().unwrap();
        let pane_snap = |id: &str| {
            (
                id.parse::<u32>().unwrap(),
                super::super::snapshot::PaneSnapshot {
                    cwd: cwd.clone(),
                    label: None,
                    agent_name: None,
                    unmanaged_alias: None,
                    managed_agent_kind: None,
                    agent_session: None,
                    agent_resume: None,
                    launch_argv: None,
                },
            )
        };
        let final_pane = super::super::snapshot::PaneSnapshot {
            cwd: cwd.clone(),
            label: Some("planner".into()),
            agent_name: Some("planner".into()),
            unmanaged_alias: None,
            managed_agent_kind: None,
            agent_session: Some(super::super::snapshot::PaneAgentSessionSnapshot {
                source: "apollo:codex".into(),
                agent: "codex".into(),
                kind: crate::agent_resume::AgentSessionRefKind::Id,
                value: "codex-session".into(),
            }),
            agent_resume: None,
            launch_argv: None,
        };
        let snapshot = SessionSnapshot {
            version: super::super::snapshot::SNAPSHOT_VERSION,
            workspaces: vec![WorkspaceSnapshot {
                id: Some("w1".into()),
                custom_name: None,
                identity_cwd: cwd.clone(),
                worktree_space: None,
                public_pane_numbers: HashMap::from([(10, 1), (11, 2), (12, 3), (13, 4)]),
                next_public_pane_number: 5,
                public_tab_numbers: vec![1, 3, 4, 5],
                next_public_tab_number: 6,
                tabs: vec![
                    TabSnapshot {
                        custom_name: None,
                        layout: LayoutSnapshot::Pane(10),
                        panes: HashMap::from([pane_snap("10")]),
                        zoomed: false,
                        focused: Some(10),
                        root_pane: Some(10),
                    },
                    TabSnapshot {
                        custom_name: None,
                        layout: LayoutSnapshot::Pane(11),
                        panes: HashMap::from([pane_snap("11")]),
                        zoomed: false,
                        focused: Some(11),
                        root_pane: Some(11),
                    },
                    TabSnapshot {
                        custom_name: None,
                        layout: LayoutSnapshot::Pane(12),
                        panes: HashMap::from([pane_snap("12")]),
                        zoomed: false,
                        focused: Some(12),
                        root_pane: Some(12),
                    },
                    TabSnapshot {
                        custom_name: None,
                        layout: LayoutSnapshot::Pane(13),
                        panes: HashMap::from([(13, final_pane)]),
                        zoomed: false,
                        focused: Some(13),
                        root_pane: Some(13),
                    },
                ],
                active_tab: 3,
            }],
            active: Some(0),
            selected: 0,
            sidebar_width: None,
            sidebar_section_split: None,
            collapsed_space_keys: Default::default(),
            detached_agents: Vec::new(),
        };
        let (events, _event_rx) = mpsc::channel(4);

        let (workspaces, terminals, _runtimes) = restore(
            &snapshot,
            None,
            24,
            80,
            0,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            false,
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        );

        let workspace = workspaces.first().expect("workspace should restore");
        assert_eq!(workspace.active_tab, 3);
        assert_eq!(workspace.tabs[3].number, 5);
        let agent_pane = workspace.tabs[3].root_pane;
        let terminal_id = &workspace.tabs[3].panes[&agent_pane].attached_terminal_id;
        assert!(terminals[terminal_id].agent_name.is_none());
        assert_eq!(terminals[terminal_id].managed_agent_kind(), None);
        assert!(workspace
            .pane_details(&terminals)
            .into_iter()
            .all(|detail| detail.pane_id != agent_pane));
    }

    #[test]
    fn legacy_restore_precomputes_missing_public_pane_numbers() {
        let cwd = std::env::current_dir().unwrap();
        let snapshot = WorkspaceSnapshot {
            id: Some("w1".into()),
            custom_name: None,
            identity_cwd: cwd,
            worktree_space: None,
            public_pane_numbers: HashMap::new(),
            next_public_pane_number: 0,
            public_tab_numbers: Vec::new(),
            next_public_tab_number: 0,
            tabs: vec![TabSnapshot {
                custom_name: None,
                layout: LayoutSnapshot::Split {
                    direction: super::super::snapshot::DirectionSnapshot::Horizontal,
                    ratio: 0.5,
                    first: Box::new(LayoutSnapshot::Pane(10)),
                    second: Box::new(LayoutSnapshot::Pane(20)),
                },
                panes: HashMap::new(),
                zoomed: false,
                focused: Some(10),
                root_pane: Some(10),
            }],
            active_tab: 0,
        };
        let mut next_public_pane_number = 1;

        let public_numbers =
            migrated_public_pane_numbers_by_old_raw(&snapshot, &mut next_public_pane_number);

        assert_eq!(public_numbers, HashMap::from([(10, 1), (20, 2)]));
        assert_eq!(next_public_pane_number, 3);
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn native_agent_restore_defers_runtime_launch() {
        let cwd = std::env::current_dir().unwrap();
        let snapshot = SessionSnapshot {
            version: super::super::snapshot::SNAPSHOT_VERSION,
            workspaces: vec![WorkspaceSnapshot {
                id: Some("workspace".into()),
                custom_name: None,
                identity_cwd: cwd.clone(),
                worktree_space: None,
                public_pane_numbers: HashMap::new(),
                next_public_pane_number: 0,
                public_tab_numbers: Vec::new(),
                next_public_tab_number: 0,
                tabs: vec![TabSnapshot {
                    custom_name: None,
                    layout: LayoutSnapshot::Pane(0),
                    panes: HashMap::from([(
                        0,
                        super::super::snapshot::PaneSnapshot {
                            cwd,
                            label: None,
                            agent_name: None,
                            unmanaged_alias: None,
                            managed_agent_kind: None,
                            agent_session: Some(super::super::snapshot::PaneAgentSessionSnapshot {
                                source: "apollo:codex".into(),
                                agent: "codex".into(),
                                kind: crate::agent_resume::AgentSessionRefKind::Id,
                                value: "codex-session".into(),
                            }),
                            agent_resume: None,
                            launch_argv: None,
                        },
                    )]),
                    zoomed: false,
                    focused: Some(0),
                    root_pane: Some(0),
                }],
                active_tab: 0,
            }],
            active: Some(0),
            selected: 0,
            sidebar_width: None,
            sidebar_section_split: None,
            collapsed_space_keys: Default::default(),
            detached_agents: Vec::new(),
        };
        let (events, _event_rx) = mpsc::channel(4);

        let (_workspaces, terminals, runtimes) = restore(
            &snapshot,
            None,
            24,
            80,
            0,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            true,
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        );

        let terminal = terminals
            .values()
            .next()
            .expect("native agent restore should create terminal state");
        assert!(
            terminal.pending_agent_resume_plan.is_some(),
            "restored native agent panes should defer resume until client terminal context is known"
        );
        assert!(
            !terminal.respawn_shell_on_exit,
            "deferred agent resume should not use native restore lifecycle before launch"
        );
        assert!(
            runtimes.is_empty(),
            "native agent restore should not spawn a fallback-size runtime during snapshot restore"
        );
        let mut imports = HashMap::new();
        let (_handoff_workspaces, handoff_terminals, handoff_runtimes) = restore_handoff(
            &snapshot,
            0,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            &mut imports,
            mpsc::channel(4).0,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        )
        .expect("handoff restore should preserve pending native agent resume");
        let handoff_terminal = handoff_terminals
            .values()
            .next()
            .expect("handoff restore should create terminal state");
        assert!(
            handoff_terminal.pending_agent_resume_plan.is_some(),
            "handoff restore should preserve pending native agent resume intent"
        );
        assert!(
            handoff_runtimes.is_empty(),
            "handoff restore should not replace pending native agent resume with a shell runtime"
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn live_handoff_preserves_hook_status_until_next_report() {
        for state_before_handoff in [AgentState::Working, AgentState::Blocked] {
            let (snapshot, _) = snapshot_with_saved_pane_history();
            let (events, _events_rx) = mpsc::channel(32);
            let (workspaces, mut terminals, runtimes) = restore(
                &snapshot,
                None,
                24,
                80,
                4096,
                test_restore_shell(),
                crate::config::ShellModeConfig::NonLogin,
                false,
                events.clone(),
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            );
            let terminal = terminals.values_mut().next().unwrap();
            terminal.set_detected_agent_process_at(
                crate::detect::Agent::Pi,
                std::time::Instant::now(),
                true,
            );
            terminal.set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
                source: "apollo:pi".into(),
                agent: "pi".into(),
                session_ref: crate::agent_resume::AgentSessionRef::path(
                    "/var/tmp/handoff-test.jsonl",
                )
                .unwrap(),
            });
            terminal.set_hook_authority_with_session_ref(
                "apollo:pi".into(),
                "pi".into(),
                state_before_handoff,
                None,
                Some(
                    crate::agent_resume::AgentSessionRef::path("/var/tmp/handoff-test.jsonl")
                        .unwrap(),
                ),
                Some(1),
            );
            assert_eq!(terminal.state, state_before_handoff);
            let runtimes = crate::terminal::TerminalRuntimeRegistry::from(runtimes);
            let snapshot = crate::persist::capture(&workspaces, &terminals, &runtimes, Some(0), 0);
            let pane_id = workspaces[0].tabs[0].panes.keys().next().copied().unwrap();
            let runtime = runtimes.values().next().unwrap();
            runtime
                .pause_handoff_reader(std::time::Duration::from_secs(2))
                .unwrap();
            let mut state = runtime.handoff_runtime_state(pane_id.raw());
            state.agent_state = terminals.values().next().unwrap().handoff_agent_state();
            let state = serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
            let mut imports = HashMap::from([(
                pane_id.raw(),
                crate::handoff_runtime::ImportedHandoffRuntime {
                    master_fd: runtime.duplicate_handoff_fd().unwrap(),
                    state,
                },
            )]);
            let (_, mut restored_terminals, restored_runtimes) = restore_handoff(
                &snapshot,
                4096,
                test_restore_shell(),
                crate::config::ShellModeConfig::NonLogin,
                &mut imports,
                events,
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            )
            .unwrap();
            drop(restored_runtimes);
            drop(runtimes);
            let terminal = restored_terminals.values_mut().next().unwrap();
            assert_eq!(terminal.state, state_before_handoff);
            terminal.set_detected_state(Some(crate::detect::Agent::Pi), AgentState::Idle);
            assert_eq!(
                terminal.state, state_before_handoff,
                "screen fallback must not erase the transferred hook status"
            );
            terminal.set_hook_authority_with_session_ref(
                "apollo:pi".into(),
                "pi".into(),
                AgentState::Idle,
                None,
                Some(
                    crate::agent_resume::AgentSessionRef::path("/var/tmp/handoff-test.jsonl")
                        .unwrap(),
                ),
                Some(2),
            );
            assert_eq!(
                terminal.state,
                AgentState::Idle,
                "the next hook report must take effect immediately"
            );
            assert_eq!(
                terminal.finish_agent_process_acquisition(),
                state_before_handoff == AgentState::Blocked
            );
        }
    }

    #[tokio::test]
    async fn restore_seeds_saved_pane_history_into_runtime() {
        let (snapshot, history) = snapshot_with_saved_pane_history();
        let (events, _events_rx) = mpsc::channel(8);
        let render_notify = Arc::new(Notify::new());
        let render_dirty = Arc::new(RenderSignal::new());

        let (_workspaces, _terminals, runtimes) = restore(
            &snapshot,
            Some(&history),
            5,
            40,
            4096,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            false,
            events,
            render_notify,
            render_dirty,
        );
        let runtime = runtimes
            .values()
            .next()
            .expect("restored runtime should exist");

        let restored_text = runtime.recent_unwrapped_text(10);
        assert!(
            restored_text.contains("RESTORED_HISTORY 👨‍👩‍👧 LINK"),
            "styled Unicode and hyperlink text should survive history replay"
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while runtime.cwd().is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = runtime.try_send_bytes(bytes::Bytes::from_static(b"exit\n"));
    }

    #[tokio::test]
    async fn restore_without_history_snapshot_keeps_pane_contents_empty() {
        let (snapshot, _history) = snapshot_with_saved_pane_history();
        let (events, _events_rx) = mpsc::channel(8);
        let render_notify = Arc::new(Notify::new());
        let render_dirty = Arc::new(RenderSignal::new());

        let (_workspaces, _terminals, runtimes) = restore(
            &snapshot,
            None,
            5,
            40,
            4096,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            false,
            events,
            render_notify,
            render_dirty,
        );
        let runtime = runtimes
            .values()
            .next()
            .expect("restored runtime should exist");

        assert!(
            !runtime
                .recent_unwrapped_text(10)
                .contains("RESTORED_HISTORY"),
            "pane history should not restore unless a history snapshot is supplied"
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while runtime.cwd().is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = runtime.try_send_bytes(bytes::Bytes::from_static(b"exit\n"));
    }

    #[tokio::test]
    async fn restore_rejects_history_from_another_layout_or_without_provenance() {
        for legacy in [false, true] {
            let (mut snapshot, history) = snapshot_with_saved_pane_history();
            let mut value = serde_json::to_value(history).unwrap();
            if legacy {
                value.as_object_mut().unwrap().remove("layout_fingerprint");
            } else {
                snapshot.workspaces[0].tabs[0]
                    .panes
                    .get_mut(&0)
                    .unwrap()
                    .cwd = std::env::temp_dir();
            }
            let history = serde_json::from_value(value).unwrap();
            let (events, _rx) = mpsc::channel(8);
            let (_, _, runtimes) = restore(
                &snapshot,
                Some(&history),
                5,
                80,
                4096,
                test_restore_shell(),
                crate::config::ShellModeConfig::NonLogin,
                false,
                events,
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            );
            let runtime = runtimes.values().next().unwrap();
            assert!(
                !runtime
                    .recent_unwrapped_text(10)
                    .contains("RESTORED_HISTORY"),
                "screen history must belong to the exact saved layout"
            );
            for (_, runtime) in runtimes {
                runtime.shutdown();
            }
        }
    }

    fn snapshot_with_saved_pane_history() -> (SessionSnapshot, SessionHistorySnapshot) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let mut panes = HashMap::new();
        panes.insert(
            0,
            super::super::snapshot::PaneSnapshot {
                cwd: cwd.clone(),
                label: None,
                agent_name: None,
                unmanaged_alias: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                launch_argv: None,
            },
        );
        let mut history = SessionHistorySnapshot {
            version: super::super::snapshot::SNAPSHOT_VERSION,
            layout_fingerprint: None,
            workspaces: vec![WorkspaceHistorySnapshot {
                tabs: vec![super::super::snapshot::TabHistorySnapshot {
                    panes: HashMap::from([(
                        0,
                        super::super::snapshot::PaneHistorySnapshot {
                            ansi: concat!(
                                "\x1b[31mRESTORED_HISTORY 👨‍👩‍👧\x1b[0m ",
                                "\x1b]8;;https://example.com\x1b\\LINK\x1b]8;;\x1b\\\r\n"
                            )
                            .to_string(),
                            lines: 1,
                        },
                    )]),
                }],
            }],
            detached_agents: HashMap::new(),
        };
        let snapshot = SessionSnapshot {
            version: super::super::snapshot::SNAPSHOT_VERSION,
            workspaces: vec![WorkspaceSnapshot {
                id: Some("workspace".into()),
                custom_name: None,
                identity_cwd: cwd,
                worktree_space: None,
                public_pane_numbers: HashMap::new(),
                next_public_pane_number: 0,
                public_tab_numbers: Vec::new(),
                next_public_tab_number: 0,
                tabs: vec![TabSnapshot {
                    custom_name: None,
                    layout: LayoutSnapshot::Pane(0),
                    panes,
                    zoomed: false,
                    focused: Some(0),
                    root_pane: Some(0),
                }],
                active_tab: 0,
            }],
            active: Some(0),
            selected: 0,
            sidebar_width: Some(26),
            sidebar_section_split: Some(0.5),
            collapsed_space_keys: Default::default(),
            detached_agents: Vec::new(),
        };
        history.layout_fingerprint = super::super::snapshot::layout_fingerprint(&snapshot);
        (snapshot, history)
    }

    #[tokio::test]
    async fn capture_and_restore_round_trips_detached_agents_with_empty_workspaces() {
        let dir = std::env::temp_dir();
        let pane_id = PaneId::alloc();
        let term_id = TerminalId::alloc();
        let mut terminal = TerminalState::new(term_id.clone(), dir.clone());
        terminal.set_manual_label("bg-pane".into());
        terminal.set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
            source: "apollo:opencode".into(),
            agent: "opencode".into(),
            session_ref: crate::agent_resume::AgentSessionRef::id("detached-session-1").unwrap(),
        });
        terminal.restore_managed_agent("bg-agent".into(), crate::detect::Agent::Claude);

        let detached = vec![crate::app::state::DetachedTerminalState {
            terminal_id: term_id.clone(),
            pane_id,
            origin_public_pane_id: Some("w1:p2".into()),
            origin_public_pane_id_aliases: Vec::new(),
            origin_workspace_id: Some("w1".into()),
            origin_tab_label: Some("review".into()),
            seen: false,
            detached_at_unix_ms: 1_700_000_000_000,
        }];
        let terminals = HashMap::from([(term_id, terminal)]);
        let runtimes = crate::terminal::TerminalRuntimeRegistry::new();

        let captured = crate::persist::capture_with_detached(
            &[],
            &detached,
            &terminals,
            &runtimes,
            None,
            0,
        );
        let json = serde_json::to_string(&captured).unwrap();
        assert!(json.contains("\"detached_agents\""));
        let parsed = super::super::snapshot::parse_snapshot(&json).unwrap();
        assert!(parsed.workspaces.is_empty());
        assert_eq!(parsed.detached_agents.len(), 1);
        assert_eq!(
            parsed.detached_agents[0].origin_public_pane_id.as_deref(),
            Some("w1:p2")
        );
        assert_eq!(
            parsed.detached_agents[0].origin_tab_label.as_deref(),
            Some("review")
        );
        assert!(!parsed.detached_agents[0].seen);

        let (events, _event_rx) = mpsc::channel(4);
        let (workspaces, restored_detached, restored_terminals, restored_runtimes) =
            restore_with_detached(
                &parsed,
                None,
                24,
                80,
                0,
                test_restore_shell(),
                crate::config::ShellModeConfig::NonLogin,
                false,
                events,
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            );
        assert!(workspaces.is_empty());
        assert_eq!(restored_detached.len(), 1);
        assert_eq!(
            restored_detached[0].origin_public_pane_id.as_deref(),
            Some("w1:p2")
        );
        assert_eq!(
            restored_detached[0].origin_workspace_id.as_deref(),
            Some("w1")
        );
        assert_eq!(restored_detached[0].detached_at_unix_ms, 1_700_000_000_000);
        let restored_term = restored_terminals
            .get(&restored_detached[0].terminal_id)
            .expect("detached terminal should exist");
        assert_eq!(restored_term.manual_label.as_deref(), Some("bg-pane"));
        assert_eq!(
            restored_term
                .persisted_agent_session
                .as_ref()
                .map(|s| s.session_ref.value.as_str()),
            Some("detached-session-1")
        );
        for (_, runtime) in restored_runtimes {
            runtime.shutdown();
        }
    }

    #[tokio::test]
    async fn restore_reserves_workspace_ids_and_pane_numbers_for_detached_agents() {
        let cwd = std::env::current_dir().unwrap();
        let snapshot = SessionSnapshot {
            version: super::super::snapshot::SNAPSHOT_VERSION,
            workspaces: vec![WorkspaceSnapshot {
                id: Some("w1".into()),
                custom_name: None,
                identity_cwd: cwd.clone(),
                worktree_space: None,
                public_pane_numbers: HashMap::from([(10, 1)]),
                next_public_pane_number: 2,
                public_tab_numbers: vec![1],
                next_public_tab_number: 2,
                tabs: vec![TabSnapshot {
                    custom_name: None,
                    layout: LayoutSnapshot::Pane(10),
                    panes: HashMap::from([(
                        10,
                        super::super::snapshot::PaneSnapshot {
                            cwd: cwd.clone(),
                            label: None,
                            agent_name: None,
                            unmanaged_alias: None,
                            managed_agent_kind: None,
                            agent_session: None,
                            agent_resume: None,
                            launch_argv: None,
                        },
                    )]),
                    zoomed: false,
                    focused: Some(10),
                    root_pane: Some(10),
                }],
                active_tab: 0,
            }],
            detached_agents: vec![
                super::super::snapshot::DetachedAgentSnapshot {
                    pane_id: 20,
                    origin_public_pane_id: Some("w1:p5".into()),
                    origin_public_pane_id_aliases: vec!["w1:p7".into(), "wA3:p1".into()],
                    origin_workspace_id: Some("w1".into()),
                    origin_tab_label: None,
                    seen: true,
                    detached_at_unix_ms: 1_700_000_000_001,
                    pane: super::super::snapshot::PaneSnapshot {
                        cwd: cwd.clone(),
                        label: None,
                        agent_name: None,
                        unmanaged_alias: None,
                        managed_agent_kind: None,
                        agent_session: None,
                        agent_resume: None,
                        launch_argv: None,
                    },
                },
                super::super::snapshot::DetachedAgentSnapshot {
                    pane_id: 21,
                    origin_public_pane_id: Some("wA1:p2".into()),
                    origin_public_pane_id_aliases: Vec::new(),
                    origin_workspace_id: Some("wA1".into()),
                    origin_tab_label: None,
                    seen: true,
                    detached_at_unix_ms: 1_700_000_000_002,
                    pane: super::super::snapshot::PaneSnapshot {
                        cwd,
                        label: None,
                        agent_name: None,
                        unmanaged_alias: None,
                        managed_agent_kind: None,
                        agent_session: None,
                        agent_resume: None,
                        launch_argv: None,
                    },
                },
            ],
            active: Some(0),
            selected: 0,
            sidebar_width: None,
            sidebar_section_split: None,
            collapsed_space_keys: Default::default(),
        };

        let (events, _rx) = mpsc::channel(8);
        let (workspaces, detached, _terminals, runtimes) = restore_with_detached(
            &snapshot,
            None,
            24,
            80,
            0,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            false,
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        );

        assert_eq!(workspaces.len(), 1);
        assert_eq!(detached.len(), 2);
        assert!(
            workspaces[0].next_public_pane_number >= 8,
            "open workspace w1 should reserve pane numbers past detached origin w1:p5 and alias w1:p7, got {}",
            workspaces[0].next_public_pane_number
        );
        let generated = crate::workspace::generate_workspace_id();
        assert!(
            crate::workspace::public_workspace_number(&generated)
                > crate::workspace::public_workspace_number("wA3"),
            "generated workspace id {generated} must exceed detached workspace/alias wA3"
        );
        for (_, runtime) in runtimes {
            runtime.shutdown();
        }
    }

    #[tokio::test]
    async fn capture_and_restore_preserves_detached_agent_scrollback_history() {
        let cwd = std::env::current_dir().unwrap();
        let pane_id = PaneId::alloc();
        let term_id = TerminalId::alloc();
        let terminal = TerminalState::new(term_id.clone(), cwd);
        let detached = vec![crate::app::state::DetachedTerminalState {
            terminal_id: term_id.clone(),
            pane_id,
            origin_public_pane_id: Some("w1:p1".into()),
            origin_public_pane_id_aliases: Vec::new(),
            origin_workspace_id: Some("w1".into()),
            origin_tab_label: Some("bg".into()),
            seen: true,
            detached_at_unix_ms: 1_700_000_000_000,
        }];
        let terminals = HashMap::from([(term_id.clone(), terminal)]);
        let mut runtimes = crate::terminal::TerminalRuntimeRegistry::new();
        runtimes.insert(
            term_id,
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(
                40,
                5,
                4096,
                b"DETACHED_SCROLLBACK_HISTORY\r\n",
            ),
        );

        let snapshot =
            crate::persist::capture_with_detached(&[], &detached, &terminals, &runtimes, None, 0);
        let history = crate::persist::capture_history_with_detached(
            &snapshot,
            &[],
            &detached,
            &runtimes,
        );
        assert!(
            history
                .detached_agents
                .get(&pane_id.raw())
                .is_some_and(|entry| entry.ansi.contains("DETACHED_SCROLLBACK_HISTORY")),
            "detached agent history should be captured by raw pane_id"
        );
        let history_json = serde_json::to_string(&history).unwrap();
        let parsed_history = super::super::snapshot::parse_history_snapshot(&history_json).unwrap();

        let (events, _rx) = mpsc::channel(8);
        let (workspaces, restored_detached, _restored_terminals, restored_runtimes) =
            restore_with_detached(
                &snapshot,
                Some(&parsed_history),
                5,
                40,
                4096,
                test_restore_shell(),
                crate::config::ShellModeConfig::NonLogin,
                false,
                events,
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            );

        assert!(workspaces.is_empty());
        assert_eq!(restored_detached.len(), 1);
        let restored_runtime = restored_runtimes
            .get(&restored_detached[0].terminal_id)
            .expect("restored detached runtime should exist");
        assert!(
            restored_runtime
                .recent_unwrapped_text(10)
                .contains("DETACHED_SCROLLBACK_HISTORY"),
            "restored detached agent runtime should replay saved scrollback history"
        );
        for (_, runtime) in restored_runtimes {
            runtime.shutdown();
        }
    }

    #[tokio::test]
    async fn restore_rejects_invalid_managed_agent_names() {
        let missing_dir =
            std::env::temp_dir().join(format!("apollo-missing-restore-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&missing_dir);
        let invalid_pane = |name: &str| super::super::snapshot::PaneSnapshot {
            cwd: missing_dir.clone(),
            label: None,
            agent_name: Some(name.into()),
            unmanaged_alias: None,
            managed_agent_kind: Some("claude".into()),
            launch_argv: None,
            agent_session: None,
            agent_resume: None,
        };
        let snapshot = SessionSnapshot {
            version: super::super::snapshot::SNAPSHOT_VERSION,
            workspaces: Vec::new(),
            detached_agents: vec![
                super::super::snapshot::DetachedAgentSnapshot {
                    pane_id: 1,
                    origin_public_pane_id: Some("w1:p1".into()),
                    origin_public_pane_id_aliases: Vec::new(),
                    origin_workspace_id: Some("w1".into()),
                    origin_tab_label: None,
                    seen: true,
                    detached_at_unix_ms: 1_700_000_000_000,
                    pane: invalid_pane("w2:p1"),
                },
                super::super::snapshot::DetachedAgentSnapshot {
                    pane_id: 2,
                    origin_public_pane_id: Some("w1:p2".into()),
                    origin_public_pane_id_aliases: Vec::new(),
                    origin_workspace_id: Some("w1".into()),
                    origin_tab_label: None,
                    seen: true,
                    detached_at_unix_ms: 1_700_000_000_001,
                    pane: invalid_pane("Invalid\nName"),
                },
                super::super::snapshot::DetachedAgentSnapshot {
                    pane_id: 3,
                    origin_public_pane_id: Some("w1:p3".into()),
                    origin_public_pane_id_aliases: Vec::new(),
                    origin_workspace_id: Some("w1".into()),
                    origin_tab_label: None,
                    seen: true,
                    detached_at_unix_ms: 1_700_000_000_002,
                    pane: invalid_pane("Valid Name"),
                },
            ],
            active: None,
            selected: 0,
            sidebar_width: None,
            sidebar_section_split: None,
            collapsed_space_keys: HashSet::new(),
        };

        let (events, _rx) = mpsc::channel(8);
        let (_workspaces, detached, terminals, runtimes) = restore_with_detached(
            &snapshot,
            None,
            24,
            80,
            4096,
            test_restore_shell(),
            crate::config::ShellModeConfig::NonLogin,
            false,
            events,
            Arc::new(Notify::new()),
            Arc::new(RenderSignal::new()),
        );
        assert_eq!(detached.len(), 3);
        assert_eq!(terminals[&detached[0].terminal_id].agent_name, None);
        assert_eq!(terminals[&detached[1].terminal_id].agent_name, None);
        assert_eq!(
            terminals[&detached[2].terminal_id].agent_name.as_deref(),
            Some("Valid Name")
        );
        for (_, runtime) in runtimes {
            runtime.shutdown();
        }
    }
}
