use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;

use super::{terminal_targets::TerminalTargetError, App};
use crate::api::schema::AgentStartParams;

const DEFAULT_AGENT_START_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const MAX_AGENT_START_TIMEOUT: Duration = Duration::from_secs(300);
pub(crate) const AGENT_START_SETTLE_DELAY: Duration = Duration::from_secs(3);
const INVALID_AGENT_TIMEOUT_MESSAGE: &str =
    "agent start timeout must be greater than 3000ms and at most 300000ms";

/// Labels round-trip without normalization; canonical pane IDs belong to the target resolver.
pub(crate) fn validate_agent_name(name: &str) -> Result<(), &'static str> {
    if name.len() > 1024 {
        return Err("Name exceeds 1024 UTF-8 bytes");
    }
    if name
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
    {
        return Err("Use a single line without control characters");
    }
    if name.trim().is_empty() {
        return Err("Name must contain non-whitespace text");
    }
    if crate::workspace::public_pane_workspace(name).is_some() {
        return Err("Name cannot be a pane ID (e.g. w1:p2)");
    }
    Ok(())
}

impl App {
    pub(super) fn handle_terminal_alias_event(
        &mut self,
        event: crate::events::AppEvent,
    ) -> Vec<super::actions::PaneStateUpdate> {
        if let crate::events::AppEvent::AgentProcessDetected {
            pane_id,
            agent,
            observed_at,
        } = &event
        {
            // Recheck only an attached, still-waiting candidate: a probe can
            // queue while its foreground job changes. Stock detection still
            // receives the event even when it cannot prove alias ownership.
            if crate::brand::IS_APOLLO_SERVER {
                let terminal_id = self
                    .find_pane(*pane_id)
                    .map(|(_, pane)| pane.attached_terminal_id.clone())
                    .or_else(|| {
                        self.state
                            .detached_terminals
                            .iter()
                            .find(|detached| detached.pane_id == *pane_id)
                            .map(|detached| detached.terminal_id.clone())
                    });
                if let Some(id) = terminal_id {
                    if self
                        .state
                        .terminals
                        .get(&id)
                        .is_some_and(|t| t.dormant_alias_name().is_some())
                    {
                        let confirmed = self
                            .terminal_runtimes
                            .get(&id)
                            .and_then(live_runtime_agent)
                            == Some(*agent);
                        return self.state.observe_agent_process(
                            *pane_id,
                            *agent,
                            *observed_at,
                            confirmed,
                        );
                    }
                }
            }
        }
        self.state.handle_app_event(event)
    }

    pub(super) fn collect_agent_infos(&self) -> Vec<crate::api::schema::AgentInfo> {
        self.state
            .workspaces
            .iter()
            .enumerate()
            .flat_map(|(ws_idx, ws)| {
                ws.tabs.iter().flat_map(move |tab| {
                    tab.layout
                        .pane_ids()
                        .into_iter()
                        .filter_map(move |pane_id| self.agent_info(ws_idx, pane_id))
                })
            })
            .collect()
    }

    pub(crate) fn collect_detached_agent_infos(&self) -> Vec<crate::api::schema::DetachedAgentInfo> {
        self.state
            .detached_terminals
            .iter()
            .filter_map(|detached| self.detached_agent_info(detached))
            .collect()
    }

    pub(crate) fn collect_detached_agent_infos_for_snapshot(
        &self,
    ) -> Vec<crate::api::schema::DetachedAgentInfo> {
        self.state
            .detached_terminals
            .iter()
            .filter_map(|detached| self.detached_agent_info_with_live_cwd(detached, false))
            .collect()
    }

    pub(super) fn detached_agent_info(
        &self,
        detached: &crate::app::state::DetachedTerminalState,
    ) -> Option<crate::api::schema::DetachedAgentInfo> {
        self.detached_agent_info_with_live_cwd(detached, true)
    }

    fn detached_agent_info_with_live_cwd(
        &self,
        detached: &crate::app::state::DetachedTerminalState,
        query_live_cwd: bool,
    ) -> Option<crate::api::schema::DetachedAgentInfo> {
        let terminal = self.state.terminals.get(&detached.terminal_id)?;
        let presentation = terminal.effective_presentation();
        let cwd = if query_live_cwd {
            self.terminal_runtimes
                .get(&detached.terminal_id)
                .and_then(|rt| rt.cwd())
                .unwrap_or_else(|| terminal.cwd.clone())
                .display()
                .to_string()
        } else {
            terminal.cwd.display().to_string()
        };
        let status = super::api_helpers::pane_agent_status(terminal.state, detached.seen);
        Some(crate::api::schema::DetachedAgentInfo {
            terminal_id: terminal.id.to_string(),
            name: terminal.agent_name.clone(),
            agent: terminal.effective_agent_label().map(str::to_string),
            display_agent: presentation.display_agent,
            title: presentation.title,
            agent_status: agent_status_str(status).to_string(),
            cwd,
            origin_workspace_id: detached.origin_workspace_id.clone(),
            origin_tab_label: detached.origin_tab_label.clone(),
            origin_pane_id: detached.origin_public_pane_id.clone(),
            agent_session: super::creation::terminal_agent_session_info(terminal),
            native_session_name: terminal.native_session_name().map(str::to_owned),
            detached_at_unix_ms: detached.detached_at_unix_ms,
        })
    }

    pub(super) fn resolve_detached_agent_index(
        &self,
        target: &str,
    ) -> Result<usize, crate::api::schema::ErrorBody> {
        let exact_terminal: Vec<usize> = self
            .state
            .detached_terminals
            .iter()
            .enumerate()
            .filter(|(_, detached)| detached.terminal_id.as_str() == target)
            .map(|(idx, _)| idx)
            .collect();
        if exact_terminal.len() == 1 {
            return Ok(exact_terminal[0]);
        }

        let name_matches: Vec<usize> = self
            .state
            .detached_terminals
            .iter()
            .enumerate()
            .filter(|(_, detached)| {
                !super::terminal_targets::is_id(target)
                    && self
                        .state
                        .terminals
                        .get(&detached.terminal_id)
                        .is_some_and(|terminal| terminal.agent_name.as_deref() == Some(target))
            })
            .map(|(idx, _)| idx)
            .collect();
        if name_matches.len() == 1 {
            return Ok(name_matches[0]);
        }
        if name_matches.len() > 1 {
            return Err(self.detached_target_ambiguous_error(target, &name_matches));
        }

        let pane_matches: Vec<usize> = self
            .state
            .detached_terminals
            .iter()
            .enumerate()
            .filter(|(_, detached)| {
                detached.origin_public_pane_id.as_deref() == Some(target)
                    || detached
                        .origin_public_pane_id_aliases
                        .iter()
                        .any(|alias| alias == target)
            })
            .map(|(idx, _)| idx)
            .collect();
        if pane_matches.len() == 1 {
            return Ok(pane_matches[0]);
        }
        if pane_matches.len() > 1 {
            return Err(self.detached_target_ambiguous_error(target, &pane_matches));
        }

        Err(crate::api::schema::ErrorBody {
            code: "agent_not_found".into(),
            message: format!("detached agent target {target} not found"),
        })
    }

    /// Puts the id of the agent that a request means now in the place of its name: a change can
    /// run again after others gave the name to another agent. An error is the answer.
    pub(super) fn bind_target(
        &self,
        mut request: crate::api::schema::Request,
    ) -> Result<crate::api::schema::Request, String> {
        use crate::api::schema::Method;

        let detached = |target: &str| match self.resolve_detached_agent_index(target) {
            Ok(at) => Ok(self.state.detached_terminals[at].terminal_id.to_string()),
            Err(error) => self
                .child_target(target)
                .map(|id| id.to_string())
                .ok_or(error),
        };
        let bound = match &mut request.method {
            Method::AgentStop(params) => detached(&params.target).map(|id| params.target = id),
            Method::AgentReattach(params) => detached(&params.target).map(|id| params.target = id),
            Method::AgentDetach(params) => self
                .resolve_agent_target(&params.target)
                .map(|target| {
                    if let Some(id) = self.public_pane_id(target.ws_idx, target.pane_id) {
                        params.target = id;
                    }
                })
                .map_err(|error| self.agent_target_error_body(error)),
            _ => Ok(()),
        };
        match bound {
            Ok(()) => Ok(request),
            Err(error) => Err(super::api::responses::encode_error_body(request.id, error)),
        }
    }

    fn detached_target_ambiguous_error(
        &self,
        target: &str,
        indices: &[usize],
    ) -> crate::api::schema::ErrorBody {
        let candidates = indices
            .iter()
            .filter_map(|&idx| self.state.detached_terminals.get(idx))
            .filter_map(|detached| self.detached_agent_info(detached))
            .map(|info| {
                format!(
                    "terminal_id={} name={} origin_pane_id={} cwd={} status={}",
                    info.terminal_id,
                    info.name.as_deref().unwrap_or("-"),
                    info.origin_pane_id.as_deref().unwrap_or("-"),
                    info.cwd,
                    info.agent_status,
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        crate::api::schema::ErrorBody {
            code: "agent_target_ambiguous".into(),
            message: format!("detached agent target {target} is ambiguous; candidates: {candidates}"),
        }
    }

    pub(super) fn reconcile_managed_agent_target(&mut self, target: &str) {
        if let Ok(resolved) = self.resolve_agent_target(target) {
            let Some(terminal_id) = self
                .state
                .workspaces
                .get(resolved.ws_idx)
                .and_then(|workspace| workspace.terminal_id(resolved.pane_id))
                .cloned()
            else {
                return;
            };
            if self.on_core.is_some() {
                return self.settle_launch(&terminal_id);
            }
            let changed = self
                .state
                .terminals
                .get_mut(&terminal_id)
                .is_some_and(|terminal| terminal.reconcile_managed_agent_at(Instant::now(), false));
            if changed {
                self.state.mark_session_dirty();
                self.schedule_session_save();
                self.emit_pane_updated(resolved.ws_idx, resolved.pane_id);
            }
            return;
        }
        if let Ok(detached_idx) = self.resolve_detached_agent_index(target) {
            let terminal_id = self.state.detached_terminals[detached_idx]
                .terminal_id
                .clone();
            if self.on_core.is_some() {
                return self.settle_launch(&terminal_id);
            }
            let changed = self
                .state
                .terminals
                .get_mut(&terminal_id)
                .is_some_and(|terminal| terminal.reconcile_managed_agent_at(Instant::now(), false));
            if changed {
                self.state.mark_session_dirty();
                self.schedule_session_save();
            }
        }
    }

    pub(super) fn agent_info_for_target(
        &self,
        target: &str,
    ) -> Result<crate::api::schema::AgentInfo, TerminalTargetError> {
        let resolved = self.resolve_agent_target(target)?;
        self.agent_info(resolved.ws_idx, resolved.pane_id)
            .ok_or_else(|| TerminalTargetError::NotFound {
                target: target.to_string(),
            })
    }

    pub(super) fn focus_agent_target(
        &mut self,
        target: &str,
    ) -> Result<crate::api::schema::AgentInfo, TerminalTargetError> {
        let resolved = self.resolve_agent_target(target)?;
        self.state
            .focus_pane_in_workspace(resolved.ws_idx, resolved.pane_id);
        self.state.mark_active_tab_seen();
        self.state.mode = crate::app::Mode::Terminal;
        self.agent_info(resolved.ws_idx, resolved.pane_id)
            .ok_or_else(|| TerminalTargetError::NotFound {
                target: target.to_string(),
            })
    }

    pub(super) fn rename_agent_target(
        &mut self,
        target: &str,
        name: Option<String>,
    ) -> Result<crate::api::schema::AgentInfo, AgentRenameError> {
        // One without a pane has only its terminal.
        let (terminal_id, pane) = match self.resolve_agent_target(target) {
            Ok(resolved) => (resolved.terminal_id, Some((resolved.ws_idx, resolved.pane_id))),
            Err(error) => {
                let child = self.child_target(target);
                (child.ok_or(AgentRenameError::Target(error))?.to_string(), None)
            }
        };
        if let Some(value) = name.as_deref() {
            validate_agent_name(value).map_err(AgentRenameError::InvalidName)?;
            let conflicts = self.agent_name_conflicts(value, &terminal_id);
            if !conflicts.is_empty() {
                return Err(AgentRenameError::DuplicateName {
                    name: value.to_string(),
                    candidates: conflicts,
                });
            }
        }

        let Some(terminal) = self.state.terminals.get_mut(terminal_id.as_str()) else {
            return Err(AgentRenameError::Target(TerminalTargetError::NotFound {
                target: target.to_string(),
            }));
        };
        if terminal.managed_agent_launch_pending() {
            return Err(AgentRenameError::PendingLaunch);
        }
        if terminal.effective_agent_label().is_none() {
            return Err(AgentRenameError::NotAgent);
        }
        let visible_change = terminal.agent_name != name;
        match &name {
            Some(name) => terminal.set_agent_name(name.clone()),
            None => terminal.clear_agent_name(),
        }
        if let Some(name) = name.as_deref() {
            self.retire_restored_aliases(name);
        }
        self.state.mark_session_dirty();
        self.schedule_session_save();
        let info = match pane {
            Some((ws_idx, pane_id)) => {
                if visible_change || !crate::brand::IS_APOLLO_SERVER {
                    self.emit_pane_updated(ws_idx, pane_id);
                }
                self.agent_info(ws_idx, pane_id)
            }
            None => self.child_info(&crate::terminal::TerminalId::of_core(&terminal_id)),
        };
        info.ok_or_else(|| {
            AgentRenameError::Target(TerminalTargetError::NotFound {
                target: target.to_string(),
            })
        })
    }

    pub(super) fn start_agent(
        &mut self,
        params: AgentStartParams,
    ) -> Result<(crate::api::schema::AgentInfo, Vec<String>), AgentStartError> {
        let name = params.name;
        validate_agent_name(&name).map_err(AgentStartError::InvalidName)?;
        let Some(kind) = crate::detect::parse_agent_label(&params.kind) else {
            return Err(AgentStartError::UnsupportedKind(params.kind));
        };
        if params
            .args
            .iter()
            .any(|arg| arg.chars().any(char::is_control))
        {
            return Err(AgentStartError::InvalidArgument);
        }
        let persisted_agent_session =
            crate::agent_resume::persisted_session_from_launch_args(kind, &params.args);
        let conflicts = self.agent_name_conflicts(&name, "");
        if !conflicts.is_empty() {
            return Err(AgentStartError::DuplicateName {
                name,
                candidates: conflicts,
            });
        }
        let Some((ws_idx, pane_id)) = self.parse_current_public_pane_id(&params.pane_id) else {
            return Err(AgentStartError::TargetNotFound(params.pane_id));
        };
        let terminal_id = self
            .state
            .workspaces
            .get(ws_idx)
            .and_then(|workspace| workspace.terminal_id(pane_id))
            .cloned()
            .ok_or_else(|| AgentStartError::TargetNotFound(params.pane_id.clone()))?;
        let terminal = self
            .state
            .terminals
            .get(&terminal_id)
            .ok_or_else(|| AgentStartError::TargetNotFound(params.pane_id.clone()))?;
        if terminal.is_agent_terminal() || terminal.managed_agent_kind().is_some() {
            return Err(AgentStartError::TargetBusy(params.pane_id));
        }
        let runtime = self
            .terminal_runtimes
            .get(&terminal_id)
            .ok_or_else(|| AgentStartError::TargetUnavailable(params.pane_id.clone()))?;
        let shell_name = self
            .idle_shell(&terminal_id, runtime)
            .ok_or_else(|| AgentStartError::TargetBusy(params.pane_id.clone()))?;

        let mut argv = vec![crate::detect::interactive_agent_executable(kind).to_string()];
        argv.extend(params.args);
        let command = crate::platform::interactive_shell_command(&argv, &shell_name)
            .ok_or(AgentStartError::InvalidArgument)?;
        let bytes = crate::app::api_helpers::encode_api_submission(runtime, &command);
        let timeout = Duration::from_millis(
            params
                .timeout_ms
                .unwrap_or(DEFAULT_AGENT_START_TIMEOUT.as_millis() as u64),
        );
        if timeout <= AGENT_START_SETTLE_DELAY || timeout > MAX_AGENT_START_TIMEOUT {
            return Err(AgentStartError::InvalidTimeout);
        }

        runtime
            .validate_input_submission(&bytes)
            .map_err(|err| AgentStartError::InputFailed(err.to_string()))?;

        let now = Instant::now();
        let begin = |terminal: &mut crate::terminal::TerminalState| {
            terminal.begin_managed_agent(
                name.clone(),
                kind,
                now,
                AGENT_START_SETTLE_DELAY,
                timeout,
            );
        };
        if self.on_core.is_some() {
            self.reserve_name(&terminal_id, &name, begin)?;
            self.change_agent(&terminal_id, |terminal| {
                begin(terminal);
                if let Some(session) = &persisted_agent_session {
                    terminal.set_managed_agent_launch_session(session.clone());
                }
            });
            let typed = self
                .terminal_runtimes
                .get(&terminal_id)
                .ok_or_else(|| "the terminal is gone".to_owned())
                .and_then(|runtime| {
                    let bytes = Bytes::from(bytes);
                    runtime.try_send_bytes(bytes).map_err(|error| error.to_string())
                });
            if let Err(error) = typed {
                self.change_agent(&terminal_id, crate::terminal::TerminalState::end_agent);
                self.free_name(&terminal_id);
                return Err(AgentStartError::InputFailed(error));
            }
            let agent = self
                .agent_info(ws_idx, pane_id)
                .ok_or(AgentStartError::TargetUnavailable(params.pane_id))?;
            return Ok((agent, argv));
        }
        let terminal = self
            .state
            .terminals
            .get_mut(&terminal_id)
            .ok_or_else(|| AgentStartError::TargetUnavailable(params.pane_id.clone()))?;
        if !crate::brand::IS_APOLLO_SERVER {
            begin(terminal);
        }
        if let Err(err) = runtime.try_send_bytes(Bytes::from(bytes)) {
            if !crate::brand::IS_APOLLO_SERVER {
                terminal.clear_agent_name();
            }
            return Err(AgentStartError::InputFailed(err.to_string()));
        }
        if crate::brand::IS_APOLLO_SERVER {
            begin(terminal);
        }
        if let Some(session) = persisted_agent_session {
            terminal.set_managed_agent_launch_session(session);
        }
        self.retire_restored_aliases(&name);
        self.state.mark_session_dirty();
        self.schedule_session_save();

        let agent = self
            .agent_info(ws_idx, pane_id)
            .ok_or(AgentStartError::TargetUnavailable(params.pane_id))?;
        Ok((agent, argv))
    }

    /// Gives an agent its name before it starts, so that nobody else takes it.
    fn reserve_name(
        &mut self,
        id: &crate::terminal::TerminalId,
        name: &str,
        begin: impl Fn(&mut crate::terminal::TerminalState),
    ) -> Result<(), AgentStartError> {
        let candidates = self.change_names(|app| {
            let candidates = app.agent_name_conflicts(name, id.as_str());
            if let Some(terminal) = app.state.terminals.get_mut(id) {
                if candidates.is_empty() {
                    begin(terminal);
                }
            }
            candidates
        });
        if candidates.is_empty() {
            return Ok(());
        }
        Err(AgentStartError::DuplicateName {
            name: name.to_owned(),
            candidates,
        })
    }

    /// The name of the shell in a terminal, when it waits for a command.
    fn idle_shell(
        &self,
        id: &crate::terminal::TerminalId,
        runtime: &crate::terminal::TerminalRuntime,
    ) -> Option<String> {
        let Some(core) = self.core() else {
            return available_shell_name(runtime);
        };
        let shell = self.on_core.as_ref()?.agents.record(id.as_str())?.pid?;
        super::agent_watch::processes(&core, id.as_str())?.idle_shell(shell)
    }

    /// Whether this agent has the terminal now.
    pub(super) fn hosts_agent(
        &self,
        id: &crate::terminal::TerminalId,
        runtime: &crate::terminal::TerminalRuntime,
        expected: crate::detect::Agent,
    ) -> bool {
        use crate::detect::processes::Sight;

        let Some(core) = self.core() else {
            return runtime_hosts_agent(runtime, expected);
        };
        super::agent_watch::processes(&core, id.as_str()).is_some_and(|processes| {
            matches!(processes.look_for(None), Sight::InFront(agent, _) if agent == expected)
        })
    }

    pub(super) fn agent_start_error_body(
        &self,
        err: AgentStartError,
    ) -> crate::api::schema::ErrorBody {
        match err {
            AgentStartError::InvalidName(message) => crate::api::schema::ErrorBody {
                code: "invalid_agent_name".into(),
                message: message.into(),
            },
            AgentStartError::UnsupportedKind(kind) => crate::api::schema::ErrorBody {
                code: "unsupported_agent_kind".into(),
                message: format!("unsupported interactive agent kind {kind}"),
            },
            AgentStartError::InvalidArgument => crate::api::schema::ErrorBody {
                code: "invalid_agent_argument".into(),
                message: "agent arguments cannot be encoded safely for the target shell".into(),
            },
            AgentStartError::InvalidTimeout => crate::api::schema::ErrorBody {
                code: "invalid_agent_timeout".into(),
                message: INVALID_AGENT_TIMEOUT_MESSAGE.into(),
            },
            AgentStartError::TargetNotFound(target) => crate::api::schema::ErrorBody {
                code: "agent_pane_not_found".into(),
                message: format!("agent target pane {target} not found"),
            },
            AgentStartError::TargetBusy(target) => crate::api::schema::ErrorBody {
                code: "agent_pane_busy".into(),
                message: format!("agent target pane {target} is not an available shell"),
            },
            AgentStartError::TargetUnavailable(target) => crate::api::schema::ErrorBody {
                code: "agent_pane_unavailable".into(),
                message: format!("agent target pane {target} has no live terminal"),
            },
            AgentStartError::InputFailed(message) => crate::api::schema::ErrorBody {
                code: "agent_start_input_failed".into(),
                message,
            },
            AgentStartError::DuplicateName { name, candidates } => crate::api::schema::ErrorBody {
                code: "agent_name_taken".into(),
                message: format!(
                    "agent name {name} is already used; candidates: {}",
                    candidates
                        .into_iter()
                        .map(|candidate| format!(
                            "terminal_id={} pane_id={} workspace_id={} tab_id={} cwd={} status={:?}",
                            candidate.terminal_id,
                            candidate.pane_id,
                            candidate.workspace_id,
                            candidate.tab_id,
                            candidate.cwd.unwrap_or_else(|| "unknown".into()),
                            candidate.agent_status,
                        ))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            },
        }
    }

    pub(super) fn agent_target_error_body(
        &self,
        err: TerminalTargetError,
    ) -> crate::api::schema::ErrorBody {
        match err {
            TerminalTargetError::NotFound { target } => crate::api::schema::ErrorBody {
                code: "agent_not_found".into(),
                message: format!("agent target {target} not found"),
            },
            TerminalTargetError::Ambiguous { target, candidates } => {
                crate::api::schema::ErrorBody {
                    code: "agent_target_ambiguous".into(),
                    message: format!(
                        "agent target {target} is ambiguous; candidates: {}",
                        candidates
                            .into_iter()
                            .map(|candidate| format!(
                                "terminal_id={} pane_id={} workspace_id={} tab_id={} cwd={} status={:?}",
                                candidate.terminal_id,
                                candidate.pane_id,
                                candidate.workspace_id,
                                candidate.tab_id,
                                candidate.cwd.unwrap_or_else(|| "unknown".into()),
                                candidate.agent_status,
                            ))
                            .collect::<Vec<_>>()
                            .join("; ")
                    ),
                }
            }
        }
    }

    pub(super) fn agent_rename_error_body(
        &self,
        err: AgentRenameError,
    ) -> crate::api::schema::ErrorBody {
        match err {
            AgentRenameError::Target(err) => self.agent_target_error_body(err),
            AgentRenameError::InvalidName(message) => crate::api::schema::ErrorBody {
                code: "invalid_agent_name".into(),
                message: message.into(),
            },
            AgentRenameError::NotAgent => crate::api::schema::ErrorBody {
                code: "agent_not_found".into(),
                message: "agent target does not currently host an agent".into(),
            },
            AgentRenameError::PendingLaunch => crate::api::schema::ErrorBody {
                code: "agent_launch_pending".into(),
                message: "agent name cannot change while startup is pending".into(),
            },
            AgentRenameError::DuplicateName { name, candidates } => crate::api::schema::ErrorBody {
                code: "agent_name_taken".into(),
                message: format!(
                    "agent name {name} is already used; candidates: {}",
                    candidates
                        .into_iter()
                        .map(|candidate| format!(
                            "terminal_id={} pane_id={} workspace_id={} tab_id={} cwd={} status={:?}",
                            candidate.terminal_id,
                            candidate.pane_id,
                            candidate.workspace_id,
                            candidate.tab_id,
                            candidate.cwd.unwrap_or_else(|| "unknown".into()),
                            candidate.agent_status,
                        ))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            },
        }
    }

    pub(super) fn agent_info(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
    ) -> Option<crate::api::schema::AgentInfo> {
        let ws = self.state.workspaces.get(ws_idx)?;
        let pane_state = ws.pane_state(pane_id)?;
        let terminal = self.state.terminals.get(&pane_state.attached_terminal_id)?;
        if !terminal.is_agent_terminal() {
            return None;
        }
        let pane = self.pane_metadata(ws_idx, pane_id)?;
        let name = terminal.agent_name.clone();
        Some(crate::api::schema::AgentInfo {
            terminal_id: pane.terminal_id,
            name: name.or_else(|| self.name_from_starter(&terminal.id)),
            agent: pane.agent,
            title: pane.title,
            terminal_title: pane.terminal_title,
            terminal_title_stripped: pane.terminal_title_stripped,
            display_agent: pane.display_agent,
            agent_status: pane.agent_status,
            screen_detection_skipped: terminal.full_lifecycle_hook_authority_active(),
            state_labels: pane.state_labels,
            tokens: pane.tokens,
            agent_session: pane.agent_session,
            native_session_name: terminal.native_session_name().map(str::to_owned),
            identity: terminal.verified_agent_identity(&self.agent_server_id),
            workspace_id: pane.workspace_id,
            tab_id: pane.tab_id,
            pane_id: pane.pane_id,
            focused: pane.focused,
            launch_pending: terminal.managed_agent_launch_pending(),
            interactive_ready: terminal.managed_agent_interactive_ready(),
            state_change_seq: terminal.last_agent_state_change_seq.unwrap_or(0),
            completion_seq: terminal.last_agent_completion_seq,
            cwd: pane.cwd,
            foreground_cwd: pane.foreground_cwd,
            revision: pane.revision,
        })
    }

    fn agent_name_conflicts(
        &self,
        name: &str,
        except_terminal_id: &str,
    ) -> Vec<crate::api::schema::AgentInfo> {
        let mut conflicts = Vec::new();
        for (ws_idx, ws) in self.state.workspaces.iter().enumerate() {
            for tab in &ws.tabs {
                for (&pane, state) in &tab.panes {
                    let Some(term) = self.state.terminals.get(&state.attached_terminal_id) else {
                        continue;
                    };
                    if term.id.as_str() != except_terminal_id
                        && term.agent_name.as_deref() == Some(name)
                        && !term.has_recovered_name()
                    {
                        if let Some(info) = self.agent_info(ws_idx, pane) {
                            conflicts.push(info);
                        }
                    }
                }
            }
        }
        for detached in &self.state.detached_terminals {
            let Some(term) = self.state.terminals.get(&detached.terminal_id) else {
                continue;
            };
            if term.id.as_str() != except_terminal_id
                && term.agent_name.as_deref() == Some(name)
                && !term.has_recovered_name()
            {
                let home = detached.origin_workspace_id.clone();
                let mut info =
                    self.info_without_pane(term, home.unwrap_or_else(|| "detached".into()));
                info.agent_status = super::api_helpers::pane_agent_status(term.state, detached.seen);
                info.tab_id = "detached".into();
                info.pane_id = detached
                    .origin_public_pane_id
                    .clone()
                    .unwrap_or_else(|| "detached".into());
                conflicts.push(info);
            }
        }
        for child in &self.state.children {
            let terminal = self.state.terminals.get(&child.terminal_id);
            let has_name = terminal.is_some_and(|terminal| {
                terminal.agent_name.as_deref() == Some(name) && !terminal.has_recovered_name()
            });
            if has_name && child.terminal_id.as_str() != except_terminal_id {
                conflicts.extend(self.child_info(&child.terminal_id));
            }
        }
        conflicts
    }

    /// What is known about an agent that no pane shows. Its terminal stands in for the pane.
    pub(super) fn info_without_pane(
        &self,
        term: &crate::terminal::TerminalState,
        workspace_id: String,
    ) -> crate::api::schema::AgentInfo {
        let presentation = term.effective_presentation();
        let cwd = self
            .terminal_runtimes
            .get(&term.id)
            .and_then(|rt| rt.cwd())
            .unwrap_or_else(|| term.cwd.clone())
            .display()
            .to_string();
        crate::api::schema::AgentInfo {
            terminal_id: term.id.to_string(),
            name: term.agent_name.clone(),
            agent: term.effective_agent_label().map(str::to_string),
            title: presentation.title,
            terminal_title: term.terminal_title.clone(),
            terminal_title_stripped: term.terminal_title_stripped(),
            display_agent: presentation.display_agent,
            agent_status: super::api_helpers::pane_agent_status(term.state, true),
            screen_detection_skipped: term.full_lifecycle_hook_authority_active(),
            state_labels: presentation.state_labels,
            tokens: term.metadata_tokens.values(),
            agent_session: super::creation::terminal_agent_session_info(term),
            native_session_name: term.native_session_name().map(str::to_owned),
            identity: term.verified_agent_identity(&self.agent_server_id),
            workspace_id,
            tab_id: String::new(),
            pane_id: term.id.to_string(),
            focused: false,
            launch_pending: term.managed_agent_launch_pending(),
            interactive_ready: term.managed_agent_interactive_ready(),
            state_change_seq: term.last_agent_state_change_seq.unwrap_or(0),
            completion_seq: term.last_agent_completion_seq,
            cwd: Some(cwd),
            foreground_cwd: None,
            revision: term.revision,
        }
    }

    /// Commit an explicit claim only after the rename or launch succeeds.
    fn retire_restored_aliases(&mut self, name: &str) {
        if !crate::brand::IS_APOLLO_SERVER {
            return;
        }
        let mut changed = Vec::new();
        for (ws_idx, ws) in self.state.workspaces.iter().enumerate() {
            for tab in &ws.tabs {
                for (&pane, state) in &tab.panes {
                    let Some(term) = self.state.terminals.get_mut(&state.attached_terminal_id)
                    else {
                        continue;
                    };
                    if term.dormant_alias_name() == Some(name) {
                        term.discard_dormant_alias();
                    } else if term.has_recovered_name() && term.agent_name.as_deref() == Some(name)
                    {
                        term.clear_agent_name();
                        changed.push((ws_idx, pane));
                    }
                }
            }
        }
        for detached in &self.state.detached_terminals {
            let Some(term) = self.state.terminals.get_mut(&detached.terminal_id) else {
                continue;
            };
            if term.dormant_alias_name() == Some(name) {
                term.discard_dormant_alias();
            } else if term.has_recovered_name() && term.agent_name.as_deref() == Some(name) {
                term.clear_agent_name();
            }
        }
        for child in &self.state.children {
            if let Some(term) = self.state.terminals.get_mut(&child.terminal_id) {
                if term.has_recovered_name() && term.agent_name.as_deref() == Some(name) {
                    term.clear_agent_name();
                }
            }
        }
        for (ws_idx, pane) in changed {
            self.emit_pane_updated(ws_idx, pane);
        }
    }
}

pub(crate) fn agent_status_str(status: crate::api::schema::AgentStatus) -> &'static str {
    match status {
        crate::api::schema::AgentStatus::Idle => "idle",
        crate::api::schema::AgentStatus::Working => "working",
        crate::api::schema::AgentStatus::Blocked => "blocked",
        crate::api::schema::AgentStatus::Done => "done",
        crate::api::schema::AgentStatus::Unknown => "unknown",
    }
}

/// How far the clock of core is ahead of the one here. Core can be on another computer.
static CORE_IS_AHEAD_MS: AtomicI64 = AtomicI64::new(0);

/// Core said what time it is. Less than a second can be the way of the answer.
pub(crate) fn follow_clock_of_core(now_ms: u64) {
    let ahead = now_ms as i64 - local_unix_ms() as i64;
    let ahead = if ahead.abs() < 1_000 { 0 } else { ahead };
    CORE_IS_AHEAD_MS.store(ahead, Ordering::Relaxed);
}

fn local_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// The time by the clock of core, as in every document.
pub(crate) fn current_unix_ms() -> u64 {
    local_unix_ms().saturating_add_signed(CORE_IS_AHEAD_MS.load(Ordering::Relaxed))
}

fn available_shell_name(runtime: &crate::terminal::TerminalRuntime) -> Option<String> {
    #[cfg(test)]
    if runtime.child_pid().is_none() {
        return Some("sh".into());
    }
    crate::platform::available_pane_shell(runtime.child_pid()?)
}

pub(super) fn runtime_hosts_agent(
    runtime: &crate::terminal::TerminalRuntime,
    expected: crate::detect::Agent,
) -> bool {
    #[cfg(test)]
    if runtime.child_pid().is_none() {
        return true;
    }
    live_runtime_agent(runtime) == Some(expected)
}

fn live_runtime_agent(runtime: &crate::terminal::TerminalRuntime) -> Option<crate::detect::Agent> {
    let job = crate::detect::foreground_job(runtime.child_pid()?)?;
    crate::detect::identify_agent_in_job(&job)
        .map(|(agent, _)| agent)
        .or_else(|| {
            job.processes
                .iter()
                .find_map(|process| crate::platform::process_agent_hint(process.pid))
        })
}

pub(super) enum AgentStartError {
    InvalidName(&'static str),
    UnsupportedKind(String),
    InvalidArgument,
    InvalidTimeout,
    TargetNotFound(String),
    TargetBusy(String),
    TargetUnavailable(String),
    InputFailed(String),
    DuplicateName {
        name: String,
        candidates: Vec<crate::api::schema::AgentInfo>,
    },
}

pub(super) enum AgentRenameError {
    Target(TerminalTargetError),
    InvalidName(&'static str),
    NotAgent,
    PendingLaunch,
    DuplicateName {
        name: String,
        candidates: Vec<crate::api::schema::AgentInfo>,
    },
}

#[cfg(test)]
mod tests {
    use super::validate_agent_name;

    #[test]
    fn agent_names_accept_exact_single_line_labels() {
        for name in [
            "Agent Hello",
            "  研发 / Q&A  ",
            "🚀 v2.1",
            "--clear",
            "Review #1",
            "a:b",
            "w:p",
            "w1:p",
            "w:p1",
            "term_ab",
            "w1:p2 notes",
            &"é".repeat(512),
        ] {
            assert!(
                validate_agent_name(name).is_ok(),
                "expected {name:?} to be valid"
            );
        }
        for name in [
            "",
            "   ",
            "\t",
            "a\nb",
            "a\u{85}b",
            "a\u{2028}b",
            "a\u{2029}b",
            "w1:p2",
            "wA:pZ",
            &format!("{}x", "é".repeat(512)),
        ] {
            assert!(
                validate_agent_name(name).is_err(),
                "expected {name:?} to be invalid"
            );
        }
    }
}
