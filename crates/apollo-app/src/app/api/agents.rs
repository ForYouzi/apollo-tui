use std::time::Duration;

use bytes::Bytes;

use crate::api::schema::{
    AgentPromptParams, AgentReattachParams, AgentRenameParams, AgentSendKeysParams,
    AgentStartParams, AgentTarget, EventData, EventEnvelope, EventKind, PaneReadResult,
    ResponseResult, SplitDirection,
};
use crate::app::App;

use super::responses::{encode_error, encode_error_body, encode_success};

const AGENT_PROMPT_SUBMIT_DELAY: Duration = Duration::from_millis(300);

// Codex's Windows input reader does not surface bracketed paste. It detects the prompt as a
// "paste burst" and, while that burst is buffered, rewrites a following Enter into a newline
// instead of submitting. The burst only flushes after an idle timeout, so any size-based delay is
// a timing guess that fails when ConPTY delivery lags it. Codex flushes a buffered burst
// synchronously when it receives a non-character key, so appending one after the paste gives the
// submission a deterministic paste boundary regardless of prompt size or delivery speed.
#[cfg(windows)]
fn append_codex_paste_boundary(runtime: &crate::terminal::TerminalRuntime, text: &mut Vec<u8>) {
    let keys = match crate::app::api_helpers::encode_api_keys(runtime, &["right".to_string()]) {
        Ok(keys) => keys,
        Err(_) => {
            tracing::debug!("a key could not be encoded");
            return;
        }
    };
    if let Some(key) = keys.into_iter().find(|bytes| !bytes.is_empty()) {
        text.extend_from_slice(&key);
    }
}

impl App {
    pub(super) fn handle_agent_list(&mut self, id: String) -> String {
        self.reconcile_due_managed_agents(std::time::Instant::now());
        encode_success(
            id,
            ResponseResult::AgentList {
                agents: self.collect_agent_infos(),
                detached_agents: self.collect_detached_agent_infos(),
            },
        )
    }

    pub(super) fn handle_agent_list_scoped(
        &mut self,
        id: String,
        params: crate::api::schema::AgentListScopedParams,
    ) -> String {
        let workspace_index = match (params.workspace_id, params.caller_pane_id) {
            (Some(workspace), None) => self.parse_workspace_id(&workspace),
            (None, Some(pane)) => self.parse_pane_id(&pane).map(|(index, _)| index),
            _ => return encode_error(id, "invalid_params", "supply exactly one workspace or caller pane"),
        };
        let Some(workspace_index) = workspace_index else {
            return encode_error(id, "not_found", "workspace or caller pane no longer exists");
        };
        let workspace_id = self.public_workspace_id(workspace_index);
        self.reconcile_due_managed_agents(std::time::Instant::now());
        encode_success(id, ResponseResult::AgentList {
            agents: self.collect_agent_infos().into_iter()
                .filter(|agent| agent.workspace_id == workspace_id).collect(),
            detached_agents: self.collect_detached_agent_infos().into_iter()
                .filter(|agent| agent.origin_workspace_id.as_deref() == Some(workspace_id.as_str())).collect(),
        })
    }

    pub(super) fn handle_agent_resolve(&mut self, id: String, target: AgentTarget) -> String {
        self.reconcile_managed_agent_target(&target.target);
        let exact_aliases: Vec<_> = self.state.terminals.values()
            .filter(|terminal| terminal.agent_name.as_deref() == Some(target.target.as_str())
                && !super::super::terminal_targets::is_id(&target.target))
            .map(|terminal| terminal.id.clone()).collect();
        let terminal_id = match exact_aliases.as_slice() {
            [only] => only.to_string(),
            [] => match self.agent_info_for_target(&target.target) {
                Ok(agent) => agent.terminal_id,
                Err(error) => {
                    let mut error = self.agent_target_error_body(error);
                    error.code = if error.code == "agent_target_ambiguous" { "ambiguous_target" } else { "not_found" }.into();
                    return encode_error_body(id, error);
                }
            },
            _ => return encode_error(id, "ambiguous_target", "multiple agents own this alias"),
        };
        self.recognize_agent(&crate::terminal::TerminalId::from(terminal_id.as_str()));
        let Some(terminal) = self.state.terminals.get(terminal_id.as_str()) else {
            return encode_error(id, "session_unavailable", "agent terminal is unavailable");
        };
        let Some(identity) = terminal.verified_agent_identity(&self.agent_server_id) else {
            return encode_error(id, "session_unavailable", "no accepted live native session identity");
        };
        encode_success(id, ResponseResult::AgentResolved {
            identity, native_name: terminal.native_session_name().map(str::to_owned),
        })
    }

    pub(super) fn handle_agent_validate(&mut self, id: String, params: crate::api::schema::AgentValidateParams) -> String {
        self.reconcile_due_managed_agents(std::time::Instant::now());
        self.recognize_agent(&crate::terminal::TerminalId::from(params.identity.terminal_id.as_str()));
        let valid = self.state.terminals.get(params.identity.terminal_id.as_str())
            .and_then(|terminal| terminal.verified_agent_identity(&self.agent_server_id))
            .is_some_and(|identity| identity == params.identity);
        if !valid { return encode_error(id, "stale_identity", "recipient identity is no longer current"); }
        encode_success(id, ResponseResult::Ok {})
    }

    pub(super) fn handle_agent_report_session_name(&mut self, id: String, params: crate::api::schema::AgentReportSessionNameParams) -> String {
        self.reconcile_due_managed_agents(std::time::Instant::now());
        let terminal_id = crate::terminal::TerminalId::from(params.identity.terminal_id.as_str());
        if !self.state.terminals.contains_key(&terminal_id) {
            return encode_error(id, "stale_identity", "recipient terminal no longer exists");
        }
        self.recognize_agent(&terminal_id);
        let server = self.agent_server_id.clone();
        let mut reported = Ok(());
        self.change_agent(&terminal_id, |terminal| {
            reported = terminal.report_native_session_name(
                &params.identity, &server, params.seq, params.name.clone());
        });
        if let Err(code) = reported {
            return encode_error(id, code, "native session name report rejected");
        }
        encode_success(id, ResponseResult::Ok {})
    }

    pub(super) fn handle_agent_get(&mut self, id: String, target: AgentTarget) -> String {
        self.reconcile_managed_agent_target(&target.target);
        let agent = match self.agent_info_for_target(&target.target) {
            Ok(agent) => agent,
            Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
        };

        encode_success(id, ResponseResult::AgentInfo { agent })
    }

    pub(super) fn handle_agent_focus(&mut self, id: String, target: AgentTarget) -> String {
        let agent = match self.focus_agent_target(&target.target) {
            Ok(agent) => agent,
            Err(_) if self.child_target(&target.target).is_some() => {
                return self.answer_peek(id, &target.target);
            }
            Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
        };

        encode_success(id, ResponseResult::AgentInfo { agent })
    }

    /// An agent without a pane is shown over the tab.
    pub(super) fn answer_peek(&mut self, id: String, target: &str) -> String {
        let Some(child) = self.child_target(target) else {
            return agent_not_found(id, target);
        };
        match self.open_peek(&child) {
            Ok(agent) => encode_success(id, ResponseResult::AgentInfo { agent }),
            Err(why) => encode_error(id, "agent_not_shown", why),
        }
    }

    pub(super) fn handle_agent_rename(&mut self, id: String, params: AgentRenameParams) -> String {
        let renamed =
            self.change_names(|app| app.rename_agent_target(&params.target, params.name.clone()));
        let agent = match renamed {
            Ok(agent) => agent,
            Err(err) => return encode_error_body(id, self.agent_rename_error_body(err)),
        };

        encode_success(id, ResponseResult::AgentInfo { agent })
    }

    pub(super) fn handle_agent_start(&mut self, id: String, params: AgentStartParams) -> String {
        let (agent, argv) = match self.start_agent(params) {
            Ok(started) => started,
            Err(err) => return encode_error_body(id, self.agent_start_error_body(err)),
        };

        encode_success(id, ResponseResult::AgentStarted { agent, argv })
    }

    pub(crate) fn handle_deferred_agent_api_request(
        &mut self,
        request: crate::api::schema::Request,
        respond_to: std::sync::mpsc::Sender<String>,
    ) -> bool {
        let params = match request.method {
            crate::api::schema::Method::AgentPrompt(params) => params,
            crate::api::schema::Method::AgentMessage(params) => {
                let text = serde_json::json!({"text": params.text});
                self.ask_agent(request.id, &params.target, "terminal.send", text, respond_to);
                return true;
            }
            crate::api::schema::Method::AgentInterrupt(target) => {
                // Core says after this whether it saw an effect, which the status shows as well.
                let wait = serde_json::json!({"timeout": 1});
                self.ask_agent(request.id, &target.target, "terminal.interrupt", wait, respond_to);
                return true;
            }
            _ => return false,
        };
        let validated = match self.validate_agent_prompt(request.id, &params) {
            Ok(validated) => validated,
            Err(response) => {
                let _ = respond_to.send(response);
                return true;
            }
        };
        // Start the completion waiter before submitting, so a refused thread
        // fails the request while nothing has been sent yet.
        let (handoff_tx, handoff_rx) = std::sync::mpsc::channel::<(
            String,
            crate::api::schema::AgentInfo,
            std::sync::mpsc::Receiver<std::io::Result<()>>,
        )>();
        let waiter_respond_to = respond_to.clone();
        let spawned = crate::thread_spawn::spawn_named("apollo-agent-prompt", move || {
            let Ok((id, agent, completion)) = handoff_rx.recv() else {
                return;
            };
            let response = match completion.recv() {
                Ok(Ok(())) => encode_success(id, ResponseResult::AgentPrompted { agent }),
                Ok(Err(err)) if err.kind() == std::io::ErrorKind::TimedOut => {
                    encode_error(id, "timeout", err.to_string())
                }
                Ok(Err(err)) => encode_error(id, "agent_prompt_failed", err.to_string()),
                Err(_) => encode_error(id, "agent_prompt_failed", "pty actor closed"),
            };
            let _ = waiter_respond_to.send(response);
        });
        if let Err(err) = spawned {
            tracing::error!("cannot start a thread for a prompt: {}", crate::logging::known(&err));
            let _ = respond_to.send(encode_error(
                validated.id,
                "agent_prompt_failed",
                format!("could not start prompt completion waiter: {err}"),
            ));
            return true;
        }
        match self.submit_agent_prompt(validated, &params) {
            Ok(submission) => {
                let _ = handoff_tx.send(submission);
            }
            Err(response) => {
                let _ = respond_to.send(response);
            }
        }
        true
    }

    /// Lets core do something with an agent, with or without a pane.
    fn ask_agent(
        &mut self,
        id: String,
        target: &str,
        method: &'static str,
        mut params: serde_json::Value,
        respond_to: std::sync::mpsc::Sender<String>,
    ) {
        let detached = |at: usize| self.state.detached_terminals[at].terminal_id.clone();
        let without_pane = self
            .child_target(target)
            .or_else(|| self.resolve_detached_agent_index(target).ok().map(detached));
        let terminal = match without_pane {
            Some(id) => Ok(id.to_string()),
            None => self
                .resolve_agent_target(target)
                .map(|resolved| resolved.terminal_id)
                .map_err(|error| self.agent_target_error_body(error)),
        };
        let (core, terminal) = match (self.core(), terminal) {
            (Some(core), Ok(terminal)) => (core, terminal),
            (_, Err(error)) => return drop(respond_to.send(encode_error_body(id, error))),
            (None, _) => return drop(respond_to.send(agent_not_found(id, target))),
        };
        params["terminal"] = serde_json::json!(terminal);
        let (failed, request) = (respond_to.clone(), id.clone());
        let (done, answered) = std::sync::mpsc::channel();
        let asking = core.clone();
        let text = params["text"].as_str().map(str::to_owned);
        let started = crate::thread_spawn::spawn_named("apollo-core-ask", move || {
            let _ = done.send(asking.call_for(method, params, AGENT_ANSWERS));
        });
        let waiting = started.and_then(|_| {
            crate::thread_spawn::spawn_named("apollo-core-answer", move || {
                let answer = answered.recv_timeout(AT_ONCE).unwrap_or(Ok(serde_json::Value::Null));
                let late = answer.as_ref().is_ok_and(serde_json::Value::is_null);
                let _ = respond_to.send(match answer {
                    Ok(_) => encode_success(id, ResponseResult::Ok {}),
                    Err(error) if error.kind == "blocked" => {
                        encode_error(id, "agent_blocked", error.to_string())
                    }
                    Err(error) => encode_error(id, "agent_not_reached", error.to_string()),
                });
                let failed = late.then(|| answered.recv().ok()?.err()).flatten();
                if let Some((error, text)) = failed.zip(text) {
                    core.post("events.emit", not_sent(&error, text));
                }
            })
        });
        if let Err(error) = waiting {
            let _ = failed.send(encode_error(request, "agent_not_reached", error.to_string()));
        }
    }

    /// Runs every check that can reject a prompt without touching the pane.
    fn validate_agent_prompt(
        &self,
        id: String,
        params: &AgentPromptParams,
    ) -> Result<ValidatedAgentPrompt, String> {
        if params.text.is_empty() {
            return Err(encode_error(
                id,
                "empty_agent_prompt",
                "agent prompt must not be empty",
            ));
        }
        let resolved = match self.resolve_agent_target(&params.target) {
            Ok(resolved) => resolved,
            Err(err) => return Err(encode_error_body(id, self.agent_target_error_body(err))),
        };
        let Some(terminal_id) = self
            .state
            .workspaces
            .get(resolved.ws_idx)
            .and_then(|workspace| workspace.terminal_id(resolved.pane_id))
            .cloned()
        else {
            return Err(agent_not_found(id, &params.target));
        };
        let Some(terminal) = self.state.terminals.get(&terminal_id) else {
            return Err(agent_not_found(id, &params.target));
        };
        let only_for = params.wait.as_ref().and_then(|wait| wait.only_for.as_ref());
        if only_for.is_some_and(|expected| {
            expected.terminal_id != terminal_id.as_str()
                || (expected.agent.is_some()
                    && expected.agent.as_deref() != terminal.effective_agent_label())
        }) {
            return Err(encode_error(
                id,
                "agent_not_running",
                "agent is no longer running in the target pane",
            ));
        }
        if terminal.state == crate::detect::AgentState::Blocked && !self.has_failed(&terminal_id) {
            return Err(encode_error(
                id,
                "agent_blocked",
                format!(
                    "agent {} is blocked and requires interactive input",
                    params.target
                ),
            ));
        }
        let Some(expected_agent) = terminal.effective_known_agent() else {
            return Err(agent_not_ready(id, &params.target));
        };
        if terminal.managed_agent_launch_pending() {
            return Err(agent_not_ready(id, &params.target));
        }
        let Some(runtime) = self.lookup_runtime_sender(resolved.ws_idx, resolved.pane_id) else {
            return Err(agent_not_found(id, &params.target));
        };
        if !self.hosts_agent(&terminal_id, runtime, expected_agent) {
            return Err(encode_error(
                id,
                "agent_not_ready",
                format!(
                    "agent {} is no longer the pane foreground process",
                    params.target
                ),
            ));
        }
        let Some(agent) = self.agent_info(resolved.ws_idx, resolved.pane_id) else {
            return Err(agent_not_found(id, &params.target));
        };
        Ok(ValidatedAgentPrompt {
            id,
            ws_idx: resolved.ws_idx,
            pane_id: resolved.pane_id,
            terminal_id,
            expected_agent,
            agent,
        })
    }

    fn submit_agent_prompt(
        &mut self,
        validated: ValidatedAgentPrompt,
        params: &AgentPromptParams,
    ) -> Result<
        (
            String,
            crate::api::schema::AgentInfo,
            std::sync::mpsc::Receiver<std::io::Result<()>>,
        ),
        String,
    > {
        let ValidatedAgentPrompt {
            id,
            ws_idx,
            pane_id,
            terminal_id,
            expected_agent,
            agent,
        } = validated;
        let Some(runtime) = self.lookup_runtime_sender(ws_idx, pane_id) else {
            return Err(agent_not_found(id, &params.target));
        };
        #[cfg(windows)]
        let submit_deadline = params
            .wait
            .as_ref()
            .and_then(|wait| wait.submission_deadline);
        #[cfg(not(windows))]
        let submit_deadline = None;
        let mut focus = Vec::new();
        if expected_agent == crate::detect::Agent::GithubCopilot {
            // Copilot ignores synthetic Enter after focus loss until it receives focus gained.
            focus = match crate::ghostty::encode_focus(crate::ghostty::FocusEvent::Gained) {
                Ok(focus) => focus.to_vec(),
                Err(err) => {
                    return Err(encode_error(id, "agent_prompt_failed", err.to_string()));
                }
            };
        }
        if self.on_core.is_none() && !focus.is_empty() {
            let focus = std::mem::take(&mut focus);
            if let Err(err) = runtime.try_send_bytes(Bytes::from(focus)) {
                return Err(encode_error(id, "agent_prompt_failed", err.to_string()));
            }
        }
        let (text, enter) =
            crate::app::api_helpers::encode_api_submission_parts(runtime, &params.text);
        #[cfg(windows)]
        let text = if expected_agent == crate::detect::Agent::Codex {
            let mut text = text;
            append_codex_paste_boundary(runtime, &mut text);
            text
        } else {
            text
        };
        if let Some((core, front)) = self.core_and_front(&terminal_id) {
            // As one piece, and only while the agent is there and not blocked.
            let steps = [focus, text.to_vec()].concat();
            let completion = crate::core::type_steps(
                &core,
                terminal_id.as_str(),
                &steps,
                &enter,
                AGENT_PROMPT_SUBMIT_DELAY,
                serde_json::json!({"if_front": front, "if_not_blocked": true}),
            );
            return Ok((id, agent, completion));
        }
        let completion = runtime
            .queue_user_input_submission(
                Bytes::from(text),
                Bytes::from(enter),
                AGENT_PROMPT_SUBMIT_DELAY,
                submit_deadline,
            )
            .map_err(|err| encode_error(id.clone(), "agent_prompt_failed", err.to_string()))?;
        Ok((id, agent, completion))
    }

    pub(super) fn handle_agent_read(
        &mut self,
        id: String,
        params: crate::api::schema::AgentReadParams,
    ) -> String {
        let resolved = match self.resolve_agent_target(&params.target) {
            Ok(resolved) => resolved,
            Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
        };
        let Some((pane, workspace_id)) = self.lookup_runtime(resolved.ws_idx, resolved.pane_id)
        else {
            return agent_not_found(id, &params.target);
        };
        let snapshot = crate::app::api_helpers::read_terminal_snapshot(
            pane,
            params.source,
            params.format,
            params.lines,
        );

        encode_success(
            id,
            ResponseResult::PaneRead {
                read: PaneReadResult {
                    pane_id: self
                        .public_pane_id(resolved.ws_idx, resolved.pane_id)
                        .unwrap_or_else(|| params.target.clone()),
                    workspace_id,
                    tab_id: self
                        .public_tab_id(resolved.ws_idx, resolved.tab_idx)
                        .unwrap(),
                    source: params.source,
                    format: params.format,
                    text: snapshot.text,
                    revision: 0,
                    truncated: snapshot.truncated,
                },
            },
        )
    }

    pub(super) fn handle_agent_explain(&mut self, id: String, target: AgentTarget) -> String {
        let resolved = match self.resolve_agent_target(&target.target) {
            Ok(resolved) => resolved,
            Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
        };
        let Some((pane, _workspace_id)) = self.lookup_runtime(resolved.ws_idx, resolved.pane_id)
        else {
            return agent_not_found(id, &target.target);
        };
        let Some(terminal_id) = self
            .state
            .workspaces
            .get(resolved.ws_idx)
            .and_then(|workspace| workspace.terminal_id(resolved.pane_id))
        else {
            return agent_not_found(id, &target.target);
        };
        let Some(terminal) = self.state.terminals.get(terminal_id) else {
            return agent_not_found(id, &target.target);
        };
        if terminal.full_lifecycle_hook_authority_active() {
            let explain = serde_json::json!({
                "agent": terminal.effective_agent_label().unwrap_or("unknown"),
                "state": crate::detect::manifest::agent_state_label(terminal.state),
                "manifest_source": null,
                "manifest_version": null,
                "cached_remote_version": null,
                "local_override_shadowing_remote": false,
                "remote_update_status": null,
                "remote_update_error": null,
                "matched_rule": null,
                "visible_idle": false,
                "visible_blocker": false,
                "visible_working": false,
                "screen_detection_skipped": true,
                "screen_detection_skip_reason": "full_lifecycle_hook_authority",
                "skip_state_update": false,
                "skipped_update_reason": null,
                "fallback_reason": null,
                "warning": null,
                "evaluated_rules": [],
            });
            return encode_success(id, ResponseResult::AgentExplain { explain });
        }
        let Some(agent) = terminal.effective_known_agent().or(terminal.detected_agent) else {
            return encode_error(
                id,
                "agent_explain_unavailable",
                format!(
                    "agent target {} does not have a detected agent label",
                    target.target
                ),
            );
        };

        let screen = pane.detection_text();
        let osc_title = pane.agent_osc_title();
        let osc_progress = pane.agent_osc_progress();
        let explain = crate::detect::manifest::explain_with_input(
            agent,
            crate::detect::manifest::DetectionInput {
                screen: &screen,
                osc_title: &osc_title,
                osc_progress: &osc_progress,
            },
        );
        let value = crate::detect::manifest::explain_to_json_value(&explain);

        encode_success(id, ResponseResult::AgentExplain { explain: value })
    }

    pub(super) fn handle_agent_send_keys(
        &mut self,
        id: String,
        params: AgentSendKeysParams,
    ) -> String {
        let resolved = match self.resolve_agent_target(&params.target) {
            Ok(resolved) => resolved,
            Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
        };
        let Some(terminal_id) = self
            .state
            .workspaces
            .get(resolved.ws_idx)
            .and_then(|workspace| workspace.terminal_id(resolved.pane_id))
            .cloned()
        else {
            return agent_not_found(id, &params.target);
        };
        let Some(expected_agent) = self
            .state
            .terminals
            .get(&terminal_id)
            .and_then(|terminal| terminal.effective_known_agent())
        else {
            return agent_not_ready(id, &params.target);
        };
        let Some(runtime) = self.lookup_runtime_sender(resolved.ws_idx, resolved.pane_id) else {
            return agent_not_found(id, &params.target);
        };
        if !self.hosts_agent(&terminal_id, runtime, expected_agent) {
            return agent_not_ready(id, &params.target);
        }
        let encoded = match super::super::api_helpers::encode_api_keys(runtime, &params.keys) {
            Ok(encoded) => encoded,
            Err(key) => {
                return encode_error(id, "invalid_key", format!("unsupported key {key}"));
            }
        };
        let bytes: Vec<u8> = encoded.into_iter().flatten().collect();
        if let Err(err) = runtime.try_send_bytes(Bytes::from(bytes)) {
            return encode_error(id, "agent_send_keys_failed", err.to_string());
        }

        encode_success(id, ResponseResult::Ok {})
    }

    pub(super) fn handle_agent_detach(&mut self, id: String, target: AgentTarget) -> String {
        let resolved = match self.resolve_agent_target(&target.target) {
            Ok(resolved) => resolved,
            Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
        };
        let ws_idx = resolved.ws_idx;
        let tab_idx = resolved.tab_idx;
        let pane_id = resolved.pane_id;
        let Some(public_pane_id) = self.public_pane_id(ws_idx, pane_id) else {
            return agent_not_found(id, &target.target);
        };
        let workspace_id = self.public_workspace_id(ws_idx);
        let tab_id = self.public_tab_id(ws_idx, tab_idx);
        let tab_label = self
            .state
            .workspaces
            .get(ws_idx)
            .and_then(|ws| ws.tabs.get(tab_idx))
            .and_then(|tab| tab.custom_name.clone());
        let Some((terminal_id, seen, pane_count_in_tab)) = self
            .state
            .workspaces
            .get(ws_idx)
            .and_then(|ws| {
                let pane = ws.pane_state(pane_id)?;
                let pane_count = ws.tabs.get(tab_idx)?.layout.pane_count();
                Some((pane.attached_terminal_id.clone(), pane.seen, pane_count))
            })
        else {
            return agent_not_found(id, &target.target);
        };

        let closes_workspace = self.state.close_pane_would_close_workspace(ws_idx, pane_id);
        if closes_workspace {
            if let Err(response) = self.require_restored_group_close_ready(
                &id,
                &self.state.workspace_close_indices(ws_idx),
            ) {
                return response;
            }
            if self.state.confirm_implicit_worktree_group_close(ws_idx) {
                return encode_error(
                    id,
                    "confirmation_required",
                    "detaching this agent would close a worktree group",
                );
            }
        }

        let layout_update_target = self.layout_update_target_after_pane_removal(ws_idx, pane_id);
        let workspace_snapshot = self.workspace_info(ws_idx);
        let mut origin_public_pane_id_aliases: Vec<String> = self
            .state
            .public_pane_id_aliases
            .iter()
            .filter(|(alias, &aliased_pane)| {
                aliased_pane == pane_id && alias.as_str() != public_pane_id.as_str()
            })
            .map(|(alias, _)| alias.clone())
            .collect();
        origin_public_pane_id_aliases.sort();
        origin_public_pane_id_aliases.dedup();
        let detached = crate::app::state::DetachedTerminalState {
            terminal_id,
            pane_id,
            origin_public_pane_id: Some(public_pane_id.clone()),
            origin_public_pane_id_aliases,
            origin_workspace_id: Some(workspace_id.clone()),
            origin_tab_label: tab_label,
            seen,
            detached_at_unix_ms: crate::app::agents::current_unix_ms(),
        };
        if !self.release_child(&detached.terminal_id) {
            self.state.detached_terminals.push(detached.clone());
        }
        let Some(agent) = self.detached_agent_info(&detached) else {
            self.state
                .detached_terminals
                .retain(|entry| entry.terminal_id != detached.terminal_id);
            return agent_not_found(id, &target.target);
        };

        let should_close_workspace = {
            let Some(ws) = self.state.workspaces.get_mut(ws_idx) else {
                return agent_not_found(id, &target.target);
            };
            ws.remove_pane(pane_id)
        };
        self.state.clear_removed_pane_references([pane_id]);
        if should_close_workspace {
            self.state.selected = ws_idx;
            self.state.close_selected_workspace();
            self.shutdown_detached_terminal_runtimes();
            self.schedule_session_save();
            self.emit_event(EventEnvelope {
                event: EventKind::PaneClosed,
                data: EventData::PaneClosed {
                    pane_id: public_pane_id,
                    workspace_id: workspace_id.clone(),
                },
            });
            if let Some(tab_id) = tab_id {
                self.emit_event(EventEnvelope {
                    event: EventKind::TabClosed,
                    data: EventData::TabClosed {
                        tab_id,
                        workspace_id: workspace_id.clone(),
                    },
                });
            }
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceClosed,
                data: EventData::WorkspaceClosed {
                    workspace_id,
                    workspace: Some(workspace_snapshot),
                },
            });
        } else {
            self.state.mark_session_dirty();
            self.schedule_session_save();
            self.emit_event(EventEnvelope {
                event: EventKind::PaneClosed,
                data: EventData::PaneClosed {
                    pane_id: public_pane_id,
                    workspace_id: workspace_id.clone(),
                },
            });
            if pane_count_in_tab <= 1 {
                if let Some(tab_id) = tab_id {
                    self.emit_event(EventEnvelope {
                        event: EventKind::TabClosed,
                        data: EventData::TabClosed {
                            tab_id,
                            workspace_id,
                        },
                    });
                }
            } else if let Some((ws_idx, tab_idx)) = layout_update_target {
                self.emit_layout_updated_event(ws_idx, tab_idx);
            }
        }

        encode_success(id, ResponseResult::DetachedAgentInfo { agent })
    }

    pub(super) fn handle_agent_reattach(
        &mut self,
        id: String,
        params: AgentReattachParams,
    ) -> String {
        if let Some(child) = self.child_target(&params.target) {
            self.adopt_child(&child);
        }
        let detached_idx = match self.resolve_detached_agent_index(&params.target) {
            Ok(idx) => idx,
            Err(err) => return encode_error_body(id, err),
        };

        enum ReattachDestination {
            SplitTab {
                ws_idx: usize,
                tab_idx: usize,
                direction: ratatui::layout::Direction,
            },
            NewTab {
                ws_idx: usize,
            },
            NewWorkspace,
        }

        let destination = if let Some(tab_id) = params.tab_id.as_deref() {
            let Some((ws_idx, tab_idx)) = self.parse_tab_id(tab_id) else {
                return encode_error(id, "tab_not_found", format!("tab {tab_id} not found"));
            };
            if let Some(workspace_id) = params.workspace_id.as_deref() {
                let Some(requested_ws_idx) = self.parse_workspace_id(workspace_id) else {
                    return encode_error(
                        id,
                        "workspace_not_found",
                        format!("workspace {workspace_id} not found"),
                    );
                };
                if requested_ws_idx != ws_idx {
                    return encode_error(
                        id,
                        "tab_not_found",
                        format!("tab {tab_id} is not in workspace {workspace_id}"),
                    );
                }
            }
            let direction = match params.split.unwrap_or(SplitDirection::Right) {
                SplitDirection::Right => ratatui::layout::Direction::Horizontal,
                SplitDirection::Down => ratatui::layout::Direction::Vertical,
            };
            ReattachDestination::SplitTab {
                ws_idx,
                tab_idx,
                direction,
            }
        } else if let Some(workspace_id) = params.workspace_id.as_deref() {
            let Some(ws_idx) = self.parse_workspace_id(workspace_id) else {
                return encode_error(
                    id,
                    "workspace_not_found",
                    format!("workspace {workspace_id} not found"),
                );
            };
            ReattachDestination::NewTab { ws_idx }
        } else {
            let origin_ws_idx = self.state.detached_terminals[detached_idx]
                .origin_workspace_id
                .as_deref()
                .and_then(|ws_id| self.parse_workspace_id(ws_id));
            let target_ws_idx = origin_ws_idx
                .or_else(|| {
                    self.state
                        .active
                        .filter(|&idx| idx < self.state.workspaces.len())
                })
                .or_else(|| (!self.state.workspaces.is_empty()).then_some(0));
            match target_ws_idx {
                Some(ws_idx) => ReattachDestination::NewTab { ws_idx },
                None => ReattachDestination::NewWorkspace,
            }
        };

        let previous_focus = self.state.current_pane_focus_target();
        let detached = self.state.detached_terminals.remove(detached_idx);
        let mut pane_state = crate::pane::PaneState::new(detached.terminal_id.clone());
        pane_state.seen = detached.seen;
        let moved = crate::workspace::MovedPane {
            pane_id: detached.pane_id,
            pane_state,
        };

        let mut created_workspace = false;
        let mut created_tab = false;
        let (target_ws_idx, target_tab_idx) = match destination {
            ReattachDestination::SplitTab {
                ws_idx,
                tab_idx,
                direction,
            } => {
                let target_pane_id = self.state.workspaces[ws_idx].tabs[tab_idx].layout.focused();
                if self.state.workspaces[ws_idx]
                    .insert_moved_pane_into_tab(
                        tab_idx,
                        target_pane_id,
                        moved,
                        direction,
                        0.5,
                        params.focus,
                    )
                    .is_err()
                {
                    self.state.detached_terminals.insert(detached_idx, detached);
                    return encode_error(
                        id,
                        "agent_reattach_failed",
                        "target tab could not be split",
                    );
                }
                (ws_idx, tab_idx)
            }
            ReattachDestination::NewTab { ws_idx } => {
                let label = params.tab_label.or_else(|| detached.origin_tab_label.clone());
                let tab_idx = self.state.workspaces[ws_idx].create_tab_from_existing_pane(
                    moved,
                    label,
                    self.event_tx.clone(),
                    self.render_notify.clone(),
                    self.render_dirty.clone(),
                );
                created_tab = true;
                (ws_idx, tab_idx)
            }
            ReattachDestination::NewWorkspace => {
                let identity_cwd = self
                    .terminal_runtimes
                    .get(&detached.terminal_id)
                    .and_then(|rt| rt.cwd())
                    .or_else(|| {
                        self.state
                            .terminals
                            .get(&detached.terminal_id)
                            .map(|terminal| terminal.cwd.clone())
                    })
                    .unwrap_or_else(|| crate::place::place().start_folder());
                let label = params.tab_label.or_else(|| detached.origin_tab_label.clone());
                let workspace = crate::workspace::Workspace::from_existing_pane(
                    None,
                    label,
                    identity_cwd,
                    moved,
                    self.event_tx.clone(),
                    self.render_notify.clone(),
                    self.render_dirty.clone(),
                );
                self.state.workspaces.push(workspace);
                created_workspace = true;
                created_tab = true;
                (self.state.workspaces.len() - 1, 0)
            }
        };

        let current_public_id = self.public_pane_id(target_ws_idx, detached.pane_id);
        for alias in detached
            .origin_public_pane_id
            .into_iter()
            .chain(detached.origin_public_pane_id_aliases)
        {
            if Some(alias.as_str()) != current_public_id.as_deref() {
                self.state
                    .public_pane_id_aliases
                    .insert(alias, detached.pane_id);
            }
        }
        self.state.remove_alias_shadowed_by_new_pane(detached.pane_id);

        if params.focus || self.state.active.is_none() {
            self.state
                .switch_workspace_tab(target_ws_idx, target_tab_idx);
            self.state.workspaces[target_ws_idx].tabs[target_tab_idx]
                .layout
                .focus_pane(detached.pane_id);
            self.state
                .record_pane_focus_change(previous_focus, target_ws_idx, detached.pane_id);
            self.state.mode = crate::app::Mode::Terminal;
        }

        self.state.mark_session_dirty();
        self.schedule_session_save();

        if created_workspace {
            self.emit_workspace_open_events(target_ws_idx);
        } else if created_tab {
            self.emit_tab_created_events(target_ws_idx, target_tab_idx);
        } else {
            if let Some(pane) = self.pane_info(target_ws_idx, detached.pane_id) {
                self.emit_event(EventEnvelope {
                    event: EventKind::PaneCreated,
                    data: EventData::PaneCreated { pane },
                });
            }
            self.emit_layout_updated_event(target_ws_idx, target_tab_idx);
        }

        let agent = match self.agent_info(target_ws_idx, detached.pane_id) {
            Some(agent) => agent,
            None => {
                let Some(pane) = self.pane_metadata(target_ws_idx, detached.pane_id) else {
                    return encode_error(
                        id,
                        "agent_reattach_failed",
                        "reattached pane is unavailable",
                    );
                };
                let terminal = self.state.terminals.get(&detached.terminal_id);
                crate::api::schema::AgentInfo {
                    terminal_id: pane.terminal_id,
                    name: terminal.and_then(|t| t.agent_name.clone()),
                    agent: pane.agent,
                    title: pane.title,
                    terminal_title: pane.terminal_title,
                    terminal_title_stripped: pane.terminal_title_stripped,
                    display_agent: pane.display_agent,
                    agent_status: pane.agent_status,
                    screen_detection_skipped: terminal
                        .is_some_and(|t| t.full_lifecycle_hook_authority_active()),
                    state_labels: pane.state_labels,
                    tokens: pane.tokens,
                    agent_session: pane.agent_session,
                    native_session_name: terminal.and_then(|t| t.native_session_name().map(str::to_owned)),
                    identity: terminal.and_then(|t| t.verified_agent_identity(&self.agent_server_id)),
                    workspace_id: pane.workspace_id,
                    tab_id: pane.tab_id,
                    pane_id: pane.pane_id,
                    focused: pane.focused,
                    launch_pending: terminal
                        .is_some_and(|t| t.managed_agent_launch_pending()),
                    interactive_ready: terminal
                        .is_some_and(|t| t.managed_agent_interactive_ready()),
                    state_change_seq: terminal
                        .and_then(|t| t.last_agent_state_change_seq)
                        .unwrap_or(0),
                    completion_seq: terminal.and_then(|t| t.last_agent_completion_seq),
                    cwd: pane.cwd,
                    foreground_cwd: pane.foreground_cwd,
                    revision: pane.revision,
                }
            }
        };

        encode_success(id, ResponseResult::AgentInfo { agent })
    }

    pub(super) fn handle_agent_stop(&mut self, id: String, target: AgentTarget) -> String {
        if let Some(child) = self.child_target(&target.target) {
            crate::shared::sync::Host::kill(self, &child);
            return encode_success(id, ResponseResult::Ok {});
        }
        let detached_idx = match self.resolve_detached_agent_index(&target.target) {
            Ok(idx) => idx,
            Err(err) => return encode_error_body(id, err),
        };
        let detached = self.state.detached_terminals.remove(detached_idx);
        self.state
            .pane_id_aliases
            .retain(|_, alias| *alias != detached.pane_id);
        self.state
            .public_pane_id_aliases
            .retain(|_, alias| *alias != detached.pane_id);
        self.state.terminals.remove(&detached.terminal_id);
        self.shutdown_terminal_runtime(detached.terminal_id);
        self.state.mark_session_dirty();
        self.schedule_session_save();

        encode_success(id, ResponseResult::Ok {})
    }
}

/// Core waits at most a minute for a person who types in the same terminal.
const AGENT_ANSWERS: Duration = Duration::from_secs(90);

/// Other requests of the same window wait for the answer to this one. After this it counts as
/// taken over.
const AT_ONCE: Duration = Duration::from_millis(500);

/// A message for every window: a text that seemed to be on its way did not get there.
fn not_sent(error: &crate::core::CoreError, text: String) -> serde_json::Value {
    let message = crate::protocol::SemanticNotification {
        kind: crate::protocol::SemanticNotificationKind::Custom,
        title: format!("Message not sent: {error}"),
        body: Some(text),
        sound: None,
        agent: None,
        workspace_id: None,
        tab_id: None,
        pane_id: None,
        position: None,
    };
    let topic = crate::app::on_core::NOTIFY_TOPIC;
    serde_json::json!({"topic": topic, "data": {"from": null, "about": message}})
}

struct ValidatedAgentPrompt {
    id: String,
    ws_idx: usize,
    pane_id: crate::layout::PaneId,
    terminal_id: crate::terminal::TerminalId,
    expected_agent: crate::detect::Agent,
    agent: crate::api::schema::AgentInfo,
}

fn agent_not_ready(id: String, target: &str) -> String {
    encode_error(
        id,
        "agent_not_ready",
        format!("agent {target} is not an active named agent"),
    )
}

fn agent_not_found(id: String, target: &str) -> String {
    encode_error(
        id,
        "agent_not_found",
        format!("agent target {target} not found"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::schema::{AgentStatus, SuccessResponse},
        app::Mode,
        config::Config,
        detect::{Agent, AgentState},
        workspace::Workspace,
    };

    fn app_with_agent() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![Workspace::test_new("agent")];
        app.state.ensure_test_terminals();
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.mode = Mode::Terminal;
        app
    }

    #[tokio::test]
    async fn v022_agent_list_scoped_requires_exactly_one_valid_scope() {
        let mut app = app_with_agent();
        let workspace_id = app.state.workspaces[0].id.clone();
        let request = serde_json::from_value(serde_json::json!({
            "id": "scoped", "method": "agent.list_scoped",
            "params": {"workspace_id": workspace_id}
        }));
        assert!(request.is_ok(), "scoped list method must be supported: {request:?}");
        let response: serde_json::Value = serde_json::from_str(
            &app.handle_api_request(request.unwrap())
        ).unwrap();
        assert_eq!(response["result"]["agents"], serde_json::json!([]));
        for params in [
            serde_json::json!({}),
            serde_json::json!({"workspace_id": workspace_id, "caller_pane_id": "w1:p1"}),
        ] {
            let request = serde_json::from_value(serde_json::json!({
                "id": "invalid", "method": "agent.list_scoped", "params": params
            })).unwrap();
            let response: serde_json::Value = serde_json::from_str(
                &app.handle_api_request(request)
            ).unwrap();
            assert_eq!(response["error"]["code"], "invalid_params");
        }
        let request = serde_json::from_value(serde_json::json!({
            "id": "missing", "method": "agent.list_scoped",
            "params": {"workspace_id": "missing-workspace"}
        })).unwrap();
        let response: serde_json::Value = serde_json::from_str(
            &app.handle_api_request(request)
        ).unwrap();
        assert_eq!(response["error"]["code"], "not_found");
    }

    #[tokio::test]
    async fn v022_scoped_list_filters_current_pane_and_never_uses_active_workspace() {
        let mut app = app_with_agent();
        app.state.workspaces.push(Workspace::test_new("second"));
        app.state.ensure_test_terminals();
        for (index, label) in [(0, "One"), (1, "Two")] {
            let pane = app.state.workspaces[index].tabs[0].root_pane;
            let terminal_id = app.state.workspaces[index].pane_state(pane).unwrap().attached_terminal_id.clone();
            let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
            terminal.set_detected_state(Some(Agent::Pi), AgentState::Working);
            terminal.set_agent_name(label.into());
        }
        app.state.active = Some(0);
        let second_pane = app.state.workspaces[1].tabs[0].root_pane;
        let caller = app.public_pane_id(1, second_pane).unwrap();
        for params in [
            crate::api::schema::AgentListScopedParams { workspace_id: Some(app.public_workspace_id(1)), caller_pane_id: None },
            crate::api::schema::AgentListScopedParams { workspace_id: None, caller_pane_id: Some(caller) },
        ] {
            let result: serde_json::Value = serde_json::from_str(&app.handle_agent_list_scoped("scope".into(), params)).unwrap();
            let agents = result["result"]["agents"].as_array().unwrap();
            assert_eq!(agents.len(), 1);
            assert_eq!(agents[0]["name"], "Two");
        }
        let all: serde_json::Value = serde_json::from_str(&app.handle_agent_list("all".into())).unwrap();
        assert_eq!(all["result"]["agents"].as_array().unwrap().len(), 2);
        let old_caller = app.public_pane_id(1, second_pane).unwrap();
        let target_pane = app.state.workspaces[0].tabs[0].root_pane;
        let moved: serde_json::Value = serde_json::from_str(&app.handle_pane_move("move".into(), crate::api::schema::PaneMoveParams {
            pane_id: old_caller.clone(),
            destination: crate::api::schema::PaneMoveDestination::Tab {
                tab_id: app.public_tab_id(0, 0).unwrap(), target_pane_id: app.public_pane_id(0, target_pane),
                split: SplitDirection::Down, ratio: None,
            }, focus: false,
        })).unwrap();
        assert!(moved.get("error").is_none(), "{moved}");
        let result: serde_json::Value = serde_json::from_str(&app.handle_agent_list_scoped("moved-caller".into(), crate::api::schema::AgentListScopedParams {
            workspace_id: None, caller_pane_id: Some(old_caller),
        })).unwrap();
        assert_eq!(result["result"]["agents"].as_array().unwrap().len(), 2, "caller follows live pane, not inherited workspace");
    }

    #[tokio::test]
    async fn v022_identity_api_rejects_restored_or_foreign_session() {
        if !crate::brand::IS_APOLLO_SERVER { return; }
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let public = app.public_pane_id(0, pane_id).unwrap();
        let terminal_id = app.state.workspaces[0].pane_state(pane_id).unwrap().attached_terminal_id.clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_detected_state(Some(Agent::Claude), AgentState::Idle);
        terminal.set_agent_name("Builder".into());
        let resolve = |app: &mut App| -> serde_json::Value {
            serde_json::from_str(&app.handle_agent_resolve("resolve".into(), AgentTarget { target: "Builder".into() })).unwrap()
        };
        assert_eq!(resolve(&mut app)["error"]["code"], "session_unavailable");
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_agent_session_ref_for_session_start("apollo:claude".into(), "claude".into(),
            crate::agent_resume::AgentSessionRef::id("native"), Some(1), Some("startup".into()));
        let resolved = resolve(&mut app);
        let identity: crate::api::schema::AgentIdentity = serde_json::from_value(resolved["result"]["identity"].clone()).unwrap();
        let mut forged = identity.clone();
        forged.server_id.push_str("-other");
        let response: serde_json::Value = serde_json::from_str(&app.handle_agent_validate("invalid".into(),
            crate::api::schema::AgentValidateParams { identity: forged })).unwrap();
        assert_eq!(response["error"]["code"], "stale_identity");
        assert!(app.rename_agent_target(&public, Some("Renamed".into())).is_ok());
        let response: serde_json::Value = serde_json::from_str(&app.handle_agent_validate("still-current".into(),
            crate::api::schema::AgentValidateParams { identity: identity.clone() })).unwrap();
        assert!(response.get("error").is_none());
        assert!(resolve(&mut app).get("error").is_some(), "old alias must not resolve");
        let report = app.handle_agent_report_session_name("title".into(), crate::api::schema::AgentReportSessionNameParams {
            identity, seq: 1, name: Some("Native session".into()),
        });
        assert!(serde_json::from_str::<serde_json::Value>(&report).unwrap().get("error").is_none());
        let info = app.agent_info_for_target("Renamed").unwrap();
        assert_eq!(info.name.as_deref(), Some("Renamed"));
        assert_eq!(info.native_session_name.as_deref(), Some("Native session"));
    }

    #[tokio::test]
    async fn v022_identity_audit_validate_rejects_each_changed_tuple_field_independently() {
        if !crate::brand::IS_APOLLO_SERVER {
            return;
        }
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].terminal_id(pane_id).unwrap().clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_detected_state(Some(Agent::Claude), AgentState::Idle);
        assert!(terminal.set_agent_session_ref_for_session_start(
            "apollo:claude".into(), "claude".into(),
            crate::agent_resume::AgentSessionRef::id("accepted-session"), Some(1), Some("startup".into()),
        ).is_some());
        let identity = terminal.verified_agent_identity(&app.agent_server_id).unwrap();
        terminal.report_native_session_name(&identity, &app.agent_server_id, 1, Some("Current title".into())).unwrap();
        let original = serde_json::to_value(&identity).unwrap();
        assert_eq!(original.as_object().unwrap().len(), 6);
        for (field, replacement) in [
            ("server_id", serde_json::json!(format!("{}-foreign", identity.server_id))),
            ("terminal_id", serde_json::json!("missing-terminal")),
            ("incarnation", serde_json::json!(identity.incarnation + 1)),
            ("agent", serde_json::json!("copilot")),
            ("session_kind", serde_json::json!("path")),
            ("session_value", serde_json::json!("different-session")),
        ] {
            let mut changed = original.clone();
            changed[field] = replacement;
            assert_ne!(changed[field], original[field], "{field}");
            for (key, value) in original.as_object().unwrap() {
                if key != field {
                    assert_eq!(changed.get(key), Some(value), "{field} also changed {key}");
                }
            }
            let request = serde_json::from_value(serde_json::json!({
                "id": field, "method": "agent.validate", "params": {"identity": changed},
            })).unwrap();
            let response: serde_json::Value = serde_json::from_str(&app.handle_api_request(request)).unwrap();
            assert_eq!(response["id"], field);
            assert_eq!(response["error"]["code"], "stale_identity", "{field}: {response}");
            assert!(response.get("result").is_none(), "{field}: {response}");
            let terminal = &app.state.terminals[&terminal_id];
            assert_eq!(terminal.verified_agent_identity(&app.agent_server_id), Some(identity.clone()), "{field}");
            assert_eq!(terminal.native_session_name(), Some("Current title"), "{field}");
            let valid = serde_json::from_value(serde_json::json!({
                "id": "current", "method": "agent.validate", "params": {"identity": identity},
            })).unwrap();
            let response: SuccessResponse = serde_json::from_str(&app.handle_api_request(valid)).unwrap();
            assert!(matches!(response.result, ResponseResult::Ok {}), "{field}");
        }
    }

    #[tokio::test]
    async fn v022_identity_audit_ambiguous_alias_fails_but_each_pane_id_resolves_exactly() {
        if !crate::brand::IS_APOLLO_SERVER {
            return;
        }
        let mut app = app_with_agent();
        app.state.workspaces.push(Workspace::test_new("second"));
        app.state.ensure_test_terminals();
        let mut expected = Vec::new();
        for index in 0..2 {
            let pane_id = app.state.workspaces[index].tabs[0].root_pane;
            let public_id = app.public_pane_id(index, pane_id).unwrap();
            let terminal_id = app.state.workspaces[index].terminal_id(pane_id).unwrap().clone();
            let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
            terminal.set_detected_state(Some(Agent::Claude), AgentState::Idle);
            assert!(terminal.set_agent_session_ref_for_session_start(
                "apollo:claude".into(), "claude".into(),
                crate::agent_resume::AgentSessionRef::id(format!("native-{index}")), Some(1), Some("startup".into()),
            ).is_some());
            // Deliberately bypass rename validation to model ambiguous restored/corrupt state.
            terminal.set_agent_name("duplicate".into());
            let identity = terminal.verified_agent_identity(&app.agent_server_id).unwrap();
            let title = format!("Native {index}");
            terminal.report_native_session_name(&identity, &app.agent_server_id, 1, Some(title.clone())).unwrap();
            expected.push((public_id, identity, title));
        }
        assert_ne!(expected[0].1.terminal_id, expected[1].1.terminal_id);
        for active in [0, 1] {
            app.state.active = Some(active);
            let request = serde_json::from_value(serde_json::json!({
                "id": "ambiguous", "method": "agent.resolve", "params": {"target": "duplicate"},
            })).unwrap();
            let response: serde_json::Value = serde_json::from_str(&app.handle_api_request(request)).unwrap();
            assert_eq!(response["error"]["code"], "ambiguous_target", "active={active}: {response}");
            assert!(response.get("result").is_none());
            for (pane_id, identity, title) in &expected {
                let request = serde_json::from_value(serde_json::json!({
                    "id": "pane", "method": "agent.resolve", "params": {"target": pane_id},
                })).unwrap();
                let response: SuccessResponse = serde_json::from_str(&app.handle_api_request(request)).unwrap();
                let ResponseResult::AgentResolved { identity: actual, native_name } = response.result else {
                    panic!("expected pane-ID identity resolution");
                };
                assert_eq!(&actual, identity, "active={active}, pane={pane_id}");
                assert_eq!(native_name.as_ref(), Some(title));
            }
        }
    }

    #[tokio::test]
    async fn v022_identity_audit_scoped_list_matches_detached_origin_not_active_or_unknown() {
        let mut app = app_with_agent();
        app.state.workspaces.push(Workspace::test_new("foreign"));
        app.state.ensure_test_terminals();
        let workspace_ids = [app.public_workspace_id(0), app.public_workspace_id(1)];
        let mut detached_ids = Vec::new();
        for (index, origin) in [Some(workspace_ids[0].clone()), Some(workspace_ids[1].clone()), None].into_iter().enumerate() {
            let terminal_id = crate::terminal::TerminalId::alloc();
            let mut terminal = crate::terminal::TerminalState::new(terminal_id.clone(), std::env::temp_dir());
            terminal.set_detected_state(Some(Agent::Pi), AgentState::Working);
            terminal.set_agent_name(format!("detached-{index}"));
            app.state.terminals.insert(terminal_id.clone(), terminal);
            app.state.detached_terminals.push(crate::app::state::DetachedTerminalState {
                terminal_id: terminal_id.clone(), pane_id: crate::layout::PaneId::alloc(),
                origin_public_pane_id: None, origin_public_pane_id_aliases: Vec::new(),
                origin_workspace_id: origin, origin_tab_label: None, seen: true, detached_at_unix_ms: 0,
            });
            detached_ids.push(terminal_id.to_string());
        }
        for (index, workspace_id) in workspace_ids.iter().enumerate() {
            app.state.active = Some(1 - index);
            let pane_id = app.state.workspaces[index].tabs[0].root_pane;
            let caller = app.public_pane_id(index, pane_id).unwrap();
            for params in [
                serde_json::json!({"workspace_id": workspace_id}),
                serde_json::json!({"caller_pane_id": caller}),
            ] {
                let request = serde_json::from_value(serde_json::json!({
                    "id": "scoped", "method": "agent.list_scoped", "params": params,
                })).unwrap();
                let response: SuccessResponse = serde_json::from_str(&app.handle_api_request(request)).unwrap();
                let ResponseResult::AgentList { agents, detached_agents } = response.result else {
                    panic!("expected scoped agent list");
                };
                assert!(agents.is_empty());
                assert_eq!(detached_agents.len(), 1);
                assert_eq!(detached_agents[0].terminal_id, detached_ids[index]);
                assert_eq!(detached_agents[0].name.as_deref(), Some(format!("detached-{index}").as_str()));
                assert_eq!(detached_agents[0].origin_workspace_id.as_deref(), Some(workspace_id.as_str()));
            }
        }
        let response: SuccessResponse = serde_json::from_str(&app.handle_agent_list("global".into())).unwrap();
        let ResponseResult::AgentList { agents, detached_agents } = response.result else {
            panic!("expected global agent list");
        };
        assert!(agents.is_empty());
        assert_eq!(detached_agents.iter().map(|agent| agent.terminal_id.clone()).collect::<Vec<_>>(), detached_ids);
        assert_eq!(detached_agents[2].origin_workspace_id, None);
    }

    fn start_deferred_agent_prompt(
        app: &mut App,
        id: &str,
        params: AgentPromptParams,
    ) -> std::sync::mpsc::Receiver<String> {
        let (respond_to, response_rx) = std::sync::mpsc::channel();
        assert!(app.handle_deferred_agent_api_request(
            crate::api::schema::Request {
                id: id.into(),
                method: crate::api::schema::Method::AgentPrompt(params),
            },
            respond_to,
        ));
        response_rx
    }

    fn run_deferred_agent_prompt(app: &mut App, id: &str, params: AgentPromptParams) -> String {
        start_deferred_agent_prompt(app, id, params)
            .recv_timeout(Duration::from_secs(1))
            .expect("agent prompt responds after submission")
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_codex_prompt_flushes_paste_burst_before_enter() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_agent_name("reviewer".into());
        terminal.set_detected_state(Some(Agent::Codex), AgentState::Idle);
        let (runtime, mut rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        app.state.insert_test_runtime(pane_id, runtime);

        let response = run_deferred_agent_prompt(
            &mut app,
            "req",
            AgentPromptParams {
                target: "reviewer".into(),
                text: "A != B".into(),
                wait: None,
            },
        );
        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert!(matches!(
            success.result,
            ResponseResult::AgentPrompted { .. }
        ));
        // The non-character key must precede Enter so Codex commits the paste burst first.
        assert_eq!(rx.try_recv().unwrap(), Bytes::from_static(b"A != B\x1b[C"));
        assert_eq!(rx.try_recv().unwrap(), Bytes::from_static(b"\r"));
    }

    #[tokio::test]
    async fn a_false_process_exit_makes_a_named_live_agent_unreachable_by_name() {
        // Reproduces the registration loss reported on #3225 by rszrszrsz:
        // a live agent pane with an assigned name stops resolving by that name
        // while its process keeps running, and renaming is the only recovery.
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let observed_at = std::time::Instant::now();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_detected_state(Some(Agent::Pi), AgentState::Working);
        terminal.set_agent_name("reviewer".into());

        let found = app.handle_agent_get(
            "req:before".into(),
            AgentTarget {
                target: "reviewer".into(),
            },
        );
        assert!(
            serde_json::from_str::<SuccessResponse>(&found).is_ok(),
            "the assigned name must resolve while the agent is running: {found}"
        );

        // One process-exit observation, then the same agent is observed alive
        // again on the next probe - the process never actually went away.
        app.handle_internal_event(crate::events::AppEvent::StateChanged {
            pane_id,
            agent: Some(Agent::Pi),
            state: AgentState::Idle,
            visible_blocker: false,
            visible_working: false,
            process_exited: true,
            observed_at,
        });
        app.handle_internal_event(crate::events::AppEvent::AgentProcessDetected {
            pane_id,
            agent: Agent::Pi,
            observed_at: observed_at + std::time::Duration::from_secs(1),
        });

        let terminal = &app.state.terminals[&terminal_id];
        assert_eq!(
            terminal.detected_agent,
            Some(Agent::Pi),
            "the agent process is still there"
        );

        let after = app.handle_agent_get(
            "req:after".into(),
            AgentTarget {
                target: "reviewer".into(),
            },
        );
        assert!(
            serde_json::from_str::<SuccessResponse>(&after).is_ok(),
            "a live agent must stay reachable by its assigned name: {after}"
        );
    }

    #[tokio::test]
    async fn agent_prompt_sends_text_then_delays_enter() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_agent_name("reviewer".into());
        terminal.set_detected_state(Some(Agent::OpenCode), AgentState::Working);
        let (runtime, mut rx) =
            crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
                80, 24, 0, b"", 2,
            );
        runtime.test_process_pty_bytes(b"\x1b[?2004h");
        app.state.insert_test_runtime(pane_id, runtime);

        let public_pane_id = app.public_pane_id(0, pane_id).unwrap();
        let bracketed_started = std::time::Instant::now();
        let response_rx = start_deferred_agent_prompt(
            &mut app,
            "req",
            AgentPromptParams {
                target: public_pane_id,
                text: "A != B".into(),
                wait: None,
            },
        );
        assert!(response_rx.try_recv().is_err());
        let response = response_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("agent prompt responds after submission");
        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::AgentPrompted { agent, .. } = success.result else {
            panic!("expected prompted response");
        };
        assert_eq!(agent.name.as_deref(), Some("reviewer"));
        assert_eq!(
            rx.try_recv().unwrap(),
            Bytes::from_static(b"\x1b[200~A != B\x1b[201~")
        );
        assert_eq!(rx.try_recv().unwrap(), Bytes::from_static(b"\r"));
        assert!(bracketed_started.elapsed() >= AGENT_PROMPT_SUBMIT_DELAY);

        app.lookup_runtime_sender(0, pane_id)
            .unwrap()
            .test_process_pty_bytes(b"\x1b[?2004l");
        let raw_started = std::time::Instant::now();
        let raw = run_deferred_agent_prompt(
            &mut app,
            "req-raw",
            AgentPromptParams {
                target: "reviewer".into(),
                text: "A != B".into(),
                wait: None,
            },
        );
        let raw: SuccessResponse = serde_json::from_str(&raw).unwrap();
        assert!(matches!(raw.result, ResponseResult::AgentPrompted { .. }));
        assert_eq!(rx.try_recv().unwrap(), Bytes::from_static(b"A != B"));
        assert_eq!(rx.try_recv().unwrap(), Bytes::from_static(b"\r"));
        assert!(raw_started.elapsed() >= AGENT_PROMPT_SUBMIT_DELAY);

        let rejected = run_deferred_agent_prompt(
            &mut app,
            "req-label",
            AgentPromptParams {
                target: "opencode".into(),
                text: "wrong target".into(),
                wait: None,
            },
        );
        let error: crate::api::schema::ErrorResponse = serde_json::from_str(&rejected).unwrap();
        assert_eq!(error.error.code, "agent_not_found");
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn agent_prompt_waiter_spawn_failure_fails_before_submitting() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_agent_name("reviewer".into());
        terminal.set_detected_state(Some(Agent::OpenCode), AgentState::Idle);
        let (runtime, mut rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        app.state.insert_test_runtime(pane_id, runtime);

        crate::thread_spawn::test_hook::fail_next_spawns(1);
        let response = run_deferred_agent_prompt(
            &mut app,
            "req",
            AgentPromptParams {
                target: "reviewer".into(),
                text: "hello".into(),
                wait: None,
            },
        );

        let error: crate::api::schema::ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "agent_prompt_failed");
        std::thread::sleep(AGENT_PROMPT_SUBMIT_DELAY * 2);
        assert!(rx.try_recv().is_err(), "a failed prompt must not be sent");
    }

    #[tokio::test]
    async fn agent_prompt_validation_errors_win_over_waiter_spawn_failure() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_agent_name("reviewer".into());
        terminal.set_detected_state(Some(Agent::OpenCode), AgentState::Idle);
        let (runtime, mut rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        app.state.insert_test_runtime(pane_id, runtime);

        for (target, text, code) in [
            ("reviewer", "", "empty_agent_prompt"),
            ("missing", "hello", "agent_not_found"),
        ] {
            crate::thread_spawn::test_hook::fail_next_spawns(1);
            let response = run_deferred_agent_prompt(
                &mut app,
                "req",
                AgentPromptParams {
                    target: target.into(),
                    text: text.into(),
                    wait: None,
                },
            );

            let error: crate::api::schema::ErrorResponse = serde_json::from_str(&response).unwrap();
            assert_eq!(error.error.code, code);
            assert!(
                crate::thread_spawn::spawn_named("probe", || {}).is_err(),
                "a rejected prompt must not start a waiter thread"
            );
        }
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn agent_prompt_rejects_blocked_agent_without_writing() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_agent_name("reviewer".into());
        terminal.set_detected_state(Some(Agent::GithubCopilot), AgentState::Blocked);
        let (runtime, mut rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        app.state.insert_test_runtime(pane_id, runtime);

        let response = run_deferred_agent_prompt(
            &mut app,
            "req",
            AgentPromptParams {
                target: "reviewer".into(),
                text: "unrelated prompt".into(),
                wait: None,
            },
        );

        let error: crate::api::schema::ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "agent_blocked");
        assert!(
            tokio::time::timeout(
                AGENT_PROMPT_SUBMIT_DELAY + Duration::from_millis(100),
                rx.recv()
            )
            .await
            .is_err(),
            "blocked prompt wrote or scheduled terminal input"
        );
    }

    #[tokio::test]
    async fn agent_prompt_focuses_copilot_before_submitting() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_agent_name("reviewer".into());
        terminal.set_detected_state(Some(Agent::GithubCopilot), AgentState::Idle);
        let (runtime, mut rx) =
            crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
                80, 24, 0, b"", 3,
            );
        runtime.test_process_pty_bytes(b"\x1b[?2004h");
        app.state.insert_test_runtime(pane_id, runtime);

        let response = run_deferred_agent_prompt(
            &mut app,
            "req",
            AgentPromptParams {
                target: "reviewer".into(),
                text: "A != B".into(),
                wait: None,
            },
        );
        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert!(matches!(
            success.result,
            ResponseResult::AgentPrompted { .. }
        ));
        assert_eq!(rx.try_recv().unwrap(), Bytes::from_static(b"\x1b[I"));
        assert_eq!(
            rx.try_recv().unwrap(),
            Bytes::from_static(b"\x1b[200~A != B\x1b[201~")
        );
        assert_eq!(rx.try_recv().unwrap(), Bytes::from_static(b"\r"));
    }

    #[tokio::test]
    async fn agent_send_keys_validates_every_key_before_writing() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_agent_name("reviewer".into());
        terminal.set_detected_state(Some(Agent::Pi), AgentState::Idle);
        let (runtime, mut rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        app.state.insert_test_runtime(pane_id, runtime);

        let rejected = app.handle_agent_send_keys(
            "req-invalid".into(),
            AgentSendKeysParams {
                target: "reviewer".into(),
                keys: vec!["enter".into(), "not-a-key".into()],
            },
        );
        let error: crate::api::schema::ErrorResponse = serde_json::from_str(&rejected).unwrap();
        assert_eq!(error.error.code, "invalid_key");
        assert!(rx.try_recv().is_err());

        let sent = app.handle_agent_send_keys(
            "req-valid".into(),
            AgentSendKeysParams {
                target: "reviewer".into(),
                keys: vec!["up".into(), "enter".into()],
            },
        );
        let success: SuccessResponse = serde_json::from_str(&sent).unwrap();
        assert!(matches!(success.result, ResponseResult::Ok {}));
        assert_eq!(rx.try_recv().unwrap(), Bytes::from_static(b"\x1b[A\r"));
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn agent_prompt_rejects_managed_agent_while_startup_is_pending() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        let now = std::time::Instant::now();
        terminal.begin_managed_agent(
            "reviewer".into(),
            Agent::OpenCode,
            now,
            std::time::Duration::from_secs(3),
            std::time::Duration::from_secs(10),
        );
        terminal.set_detected_state(Some(Agent::OpenCode), AgentState::Idle);
        let (runtime, mut rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        app.state.insert_test_runtime(pane_id, runtime);

        let response = run_deferred_agent_prompt(
            &mut app,
            "req-pending",
            AgentPromptParams {
                target: "reviewer".into(),
                text: "A != B".into(),
                wait: None,
            },
        );
        let error: crate::api::schema::ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "agent_not_ready");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn agent_focus_marks_already_focused_done_agent_seen() {
        let mut app = app_with_agent();
        app.state.outer_terminal_focus = Some(false);

        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        app.state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .set_detected_state(Some(Agent::Pi), AgentState::Idle);
        app.state.workspaces[0].tabs[0]
            .panes
            .get_mut(&pane_id)
            .unwrap()
            .seen = false;
        app.state.workspaces[0].tabs[0].layout.focus_pane(pane_id);

        let response = app.handle_agent_focus(
            "req".into(),
            AgentTarget {
                target: app.public_pane_id(0, pane_id).unwrap(),
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::AgentInfo { agent } = success.result else {
            panic!("expected agent info response");
        };
        assert_eq!(agent.agent_status, AgentStatus::Idle);
    }

    // Build through the disk and public API boundaries, not private claim fields.
    fn alias_app(native_ref: bool) -> (App, crate::layout::PaneId, crate::layout::PaneId) {
        let mut app = app_with_agent();
        app.state.workspaces.push(Workspace::test_new("second"));
        app.state.ensure_test_terminals();
        let snap = crate::persist::capture(
            &app.state.workspaces,
            &app.state.terminals,
            &app.terminal_runtimes,
            Some(0),
            0,
        );
        let mut disk = serde_json::to_value(snap).unwrap();
        let first = disk["workspaces"][0]["tabs"][0]["panes"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        first["unmanaged_alias"] = serde_json::json!({"name":"reviewer", "owner":"pi"});
        if native_ref {
            first["unmanaged_alias"]["session_ref"] =
                serde_json::json!({"kind":"id", "value":"keep"});
        }
        first["label"] = "pane label".into();
        let snapshot = serde_json::from_value(disk).unwrap();
        let (workspaces, terminals, runtimes) = crate::persist::restore(
            &snapshot,
            None,
            24,
            80,
            0,
            "",
            crate::config::ShellModeConfig::NonLogin,
            false,
            app.event_tx.clone(),
            app.render_notify.clone(),
            app.render_dirty.clone(),
        );
        app.state.workspaces = workspaces;
        app.state.terminals = terminals;
        app.terminal_runtimes = runtimes.into();
        let a = app.state.workspaces[0].tabs[0].root_pane;
        let b = app.state.workspaces[1].tabs[0].root_pane;
        (app, a, b)
    }

    fn alias_report(app: &mut App, pane_id: crate::layout::PaneId, seq: u64) {
        app.handle_internal_event(crate::events::AppEvent::HookStateReported {
            pane_id,
            source: "test".into(),
            agent_label: "pi".into(),
            state: AgentState::Working,
            message: None,
            seq: Some(seq),
            session_ref: None,
        });
    }

    #[tokio::test]
    async fn alias_explicit_rename_wins_both_orders_and_clear_does_not_resurrect() {
        for recover_first in [false, true] {
            let (mut app, a, b) = alias_app(false);
            let pa = app.public_pane_id(0, a).unwrap();
            let pb = app.public_pane_id(1, b).unwrap();
            assert!(app.collect_agent_infos().is_empty());
            assert!(app.agent_info_for_target(&pa).is_err());
            assert!(app.agent_info_for_target("reviewer").is_err());
            if recover_first {
                alias_report(&mut app, a, 1);
                assert_eq!(
                    app.agent_info_for_target(&pa).unwrap().name.is_some(),
                    crate::brand::IS_APOLLO_SERVER
                );
            }
            alias_report(&mut app, b, 1);
            assert!(app
                .rename_agent_target(&pb, Some("reviewer".into()))
                .is_ok());
            if !recover_first {
                alias_report(&mut app, a, 1);
            }
            assert_eq!(app.agent_info_for_target("reviewer").unwrap().pane_id, pb);
            assert!(app.agent_info_for_target(&pa).unwrap().name.is_none());
            assert!(
                app.rename_agent_target(&pa, Some("reviewer".into()))
                    .is_err(),
                "explicit duplicates are errors"
            );
            assert!(app.rename_agent_target(&pb, None).is_ok());
            alias_report(&mut app, a, 2);
            assert!(app.agent_info_for_target("reviewer").is_err());
            app.state.assert_invariants_for_test();
        }
    }

    #[tokio::test]
    async fn alias_start_wins_both_orders_only_after_submission() {
        for recover_first in [false, true] {
            let (mut app, a, b) = alias_app(false);
            if recover_first {
                alias_report(&mut app, a, 1);
            }
            let id = app.state.workspaces[1].terminal_id(b).unwrap().clone();
            let pb = app.public_pane_id(1, b).unwrap();
            let params = || AgentStartParams {
                pane_id: pb.clone(),
                name: "reviewer".into(),
                kind: "pi".into(),
                args: vec![],
                timeout_ms: None,
            };
            let (runtime, receiver) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
            app.terminal_runtimes.insert(id.clone(), runtime);
            drop(receiver);
            assert!(app.start_agent(params()).is_err());
            let owner = app.state.workspaces[0].terminal_id(a).unwrap();
            assert_eq!(
                app.state.terminals[owner].unmanaged_alias().is_some(),
                crate::brand::IS_APOLLO_SERVER
            );
            let (runtime, mut receiver) =
                crate::terminal::TerminalRuntime::test_with_channel(80, 24);
            app.terminal_runtimes.insert(id, runtime);
            assert!(app.start_agent(params()).is_ok());
            assert!(receiver.try_recv().is_ok());
            if !recover_first {
                alias_report(&mut app, a, 1);
            }
            assert_eq!(app.agent_info_for_target("reviewer").unwrap().pane_id, pb);
            app.state.assert_invariants_for_test();
        }
    }

    #[tokio::test]
    async fn alias_clear_waiting_owner_survives_save_restore_and_does_not_clear_label() {
        let (mut app, a, _) = alias_app(true);
        let pa = app.public_pane_id(0, a).unwrap();
        assert!(
            app.rename_agent_target(&pa, None).is_err(),
            "pure shell remains untargetable"
        );
        alias_report(&mut app, a, 1);
        assert!(app.agent_info_for_target(&pa).unwrap().name.is_none());
        let id = app.state.workspaces[0].terminal_id(a).unwrap().clone();
        assert_eq!(
            app.state.terminals[&id].unmanaged_alias().is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
        assert!(app
            .rename_agent_target(&pa, Some("bad\nname".into()))
            .is_err());
        assert_eq!(
            app.state.terminals[&id].unmanaged_alias().is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
        let last = app
            .event_hub
            .events_after(0)
            .last()
            .map_or(0, |(seq, _)| *seq);
        app.state.session_dirty = false;
        assert!(app.rename_agent_target(&pa, None).is_ok());
        assert!(app.state.session_dirty);
        if crate::brand::IS_APOLLO_SERVER {
            assert!(!app
                .event_hub
                .events_after(last)
                .iter()
                .any(|(_, e)| matches!(e.event, crate::api::schema::EventKind::PaneUpdated)));
        }
        let snapshot = crate::persist::capture(
            &app.state.workspaces,
            &app.state.terminals,
            &app.terminal_runtimes,
            Some(0),
            0,
        );
        let disk = serde_json::to_value(&snapshot).unwrap();
        let pane = &disk["workspaces"][0]["tabs"][0]["panes"][a.raw().to_string()];
        assert!(pane.get("unmanaged_alias").is_none());
        assert_eq!(pane["label"], "pane label");
        let (ws, terms, runtimes) = crate::persist::restore(
            &serde_json::from_value(disk).unwrap(),
            None,
            24,
            80,
            0,
            "",
            crate::config::ShellModeConfig::NonLogin,
            false,
            app.event_tx.clone(),
            app.render_notify.clone(),
            app.render_dirty.clone(),
        );
        app.state.workspaces = ws;
        app.state.terminals = terms;
        app.terminal_runtimes = runtimes.into();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        app.handle_internal_event(crate::events::AppEvent::HookStateReported {
            pane_id,
            source: "test".into(),
            agent_label: "pi".into(),
            state: AgentState::Working,
            message: None,
            seq: Some(2),
            session_ref: crate::agent_resume::AgentSessionRef::id("keep"),
        });
        assert!(app.agent_info_for_target("reviewer").is_err());
    }

    #[tokio::test]
    async fn alias_recycled_public_pane_id_does_not_move_claim_to_another_terminal() {
        let (mut app, a, b) = alias_app(false);
        let old = app.public_pane_id(0, a).unwrap();
        let (left, right) = app.state.workspaces.split_at_mut(1);
        std::mem::swap(&mut left[0].id, &mut right[0].id);
        assert_eq!(app.parse_current_public_pane_id(&old), Some((1, b)));
        alias_report(&mut app, b, 1);
        assert!(app.agent_info_for_target(&old).unwrap().name.is_none());
        alias_report(&mut app, a, 1);
        let name = app.agent_info_for_target("reviewer");
        if crate::brand::IS_APOLLO_SERVER {
            assert_eq!(
                name.unwrap().terminal_id,
                app.state.workspaces[0].terminal_id(a).unwrap().to_string()
            );
        } else {
            assert!(name.is_err());
        }
        app.state.assert_invariants_for_test();
    }

    #[tokio::test]
    async fn alias_spurious_foreground_event_on_shell_does_not_claim_or_retire() {
        let (mut app, a, _) = alias_app(false);
        let id = app.state.workspaces[0].terminal_id(a).unwrap().clone();
        for agent in [Agent::Codex, Agent::Pi] {
            app.handle_internal_event(crate::events::AppEvent::AgentProcessDetected {
                pane_id: a,
                agent,
                observed_at: std::time::Instant::now(),
            });
            assert_eq!(
                app.state.terminals[&id].dormant_alias_name(),
                crate::brand::IS_APOLLO_SERVER.then_some("reviewer")
            );
            assert!(app.state.terminals[&id].agent_name.is_none());
        }
        alias_report(&mut app, a, 1);
        assert_eq!(
            app.state.terminals[&id].agent_name.is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
    }

    #[tokio::test]
    async fn alias_background_screen_alone_never_exposes_a_restored_shell() {
        let (mut app, a, _) = alias_app(false);
        app.handle_internal_event(crate::events::AppEvent::StateChanged {
            pane_id: a,
            agent: Some(Agent::Pi),
            state: AgentState::Working,
            visible_blocker: false,
            visible_working: true,
            process_exited: false,
            observed_at: std::time::Instant::now(),
        });
        let target = app.public_pane_id(0, a).unwrap();
        assert_eq!(
            app.agent_info_for_target(&target).is_err(),
            crate::brand::IS_APOLLO_SERVER
        );
        assert_eq!(
            app.collect_agent_infos().is_empty(),
            crate::brand::IS_APOLLO_SERVER
        );
        alias_report(&mut app, a, 1);
        assert_eq!(
            app.agent_info_for_target(&target).unwrap().name.is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
    }

    #[tokio::test]
    async fn alias_explicit_rename_ignores_repeated_coerced_and_missing_refs_until_affirmed() {
        let (mut app, pane, _) = alias_app(false);
        let id = app.state.workspaces[0].terminal_id(pane).unwrap().clone();
        let target = app.public_pane_id(0, pane).unwrap();
        let old = crate::agent_resume::AgentSessionRef::id("old").unwrap();
        app.state
            .terminals
            .get_mut(&id)
            .unwrap()
            .set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
                source: "reporter".into(),
                agent: "pi".into(),
                session_ref: old.clone(),
            });
        app.state
            .handle_app_event(crate::events::AppEvent::AgentProcessDetected {
                pane_id: pane,
                agent: Agent::Pi,
                observed_at: std::time::Instant::now(),
            });
        assert!(app
            .rename_agent_target(&target, Some("mine".into()))
            .is_ok());
        let saved = |app: &App| {
            let snap = crate::persist::capture(
                &app.state.workspaces,
                &app.state.terminals,
                &app.terminal_runtimes,
                Some(0),
                0,
            );
            serde_json::to_value(&snap.workspaces[0].tabs[0].panes[&pane.raw()]).unwrap()
        };
        let hook = |seq, value: Option<&str>| crate::events::AppEvent::HookStateReported {
            pane_id: pane,
            source: "reporter".into(),
            agent_label: "pi".into(),
            state: AgentState::Working,
            message: None,
            seq: Some(seq),
            session_ref: value.and_then(crate::agent_resume::AgentSessionRef::id),
        };
        // Internal arbitration accepts the state but retains old rather than new.
        for seq in [2, 3] {
            app.handle_internal_event(hook(seq, Some("new")));
            assert!(app.state.terminals[&id].session_ref_is_current(&old));
            let disk = saved(&app);
            assert_eq!(disk["agent_name"], "mine");
            assert!(disk["unmanaged_alias"].get("session_ref").is_none());
        }
        app.handle_internal_event(hook(1, Some("old")));
        app.handle_internal_event(hook(4, None));
        assert!(app
            .rename_agent_target(&target, Some("again".into()))
            .is_ok());
        assert!(saved(&app)["unmanaged_alias"].get("session_ref").is_none());
        app.state.session_dirty = false;
        app.handle_internal_event(crate::events::AppEvent::AgentSessionReported {
            pane_id: pane,
            source: "apollo:pi".into(),
            agent_label: "pi".into(),
            seq: Some(5),
            session_ref: crate::agent_resume::AgentSessionRef::id("new"),
            session_start_source: Some("new".into()),
        });
        let disk = saved(&app);
        assert_eq!(disk["agent_session"]["value"], "new");
        if crate::brand::IS_APOLLO_SERVER {
            assert_eq!(disk["agent_name"], "again");
            assert_eq!(
                disk["unmanaged_alias"]["session_ref"],
                serde_json::json!({"kind":"id","value":"new"})
            );
        } else {
            assert!(disk.get("unmanaged_alias").is_none());
        }
        assert!(app.state.session_dirty);
    }

    #[tokio::test]
    async fn alias_explicit_name_rebinds_only_on_confirmed_session_start() {
        let (mut app, pane, _) = alias_app(false);
        let target = app.public_pane_id(0, pane).unwrap();
        app.state
            .handle_app_event(crate::events::AppEvent::AgentProcessDetected {
                pane_id: pane,
                agent: Agent::Pi,
                observed_at: std::time::Instant::now(),
            });
        let session_start = |seq, value| crate::events::AppEvent::AgentSessionReported {
            pane_id: pane,
            source: "apollo:pi".into(),
            agent_label: "pi".into(),
            seq: Some(seq),
            session_ref: crate::agent_resume::AgentSessionRef::id(value),
            session_start_source: Some("new".into()),
        };
        let saved = |app: &App| {
            let snap = crate::persist::capture(
                &app.state.workspaces,
                &app.state.terminals,
                &app.terminal_runtimes,
                Some(0),
                0,
            );
            serde_json::to_value(&snap.workspaces[0].tabs[0].panes[&pane.raw()]).unwrap()
        };
        app.handle_internal_event(session_start(1, "A"));
        if crate::brand::IS_APOLLO_SERVER {
            assert_eq!(
                saved(&app)["unmanaged_alias"]["session_ref"],
                serde_json::json!({"kind":"id","value":"A"})
            );
        }
        assert!(app
            .rename_agent_target(&target, Some("explicit".into()))
            .is_ok());
        app.handle_internal_event(crate::events::AppEvent::HookStateReported {
            pane_id: pane,
            source: "apollo:pi".into(),
            agent_label: "pi".into(),
            state: AgentState::Working,
            message: None,
            seq: Some(2),
            session_ref: crate::agent_resume::AgentSessionRef::id("B"),
        });
        let snapshot = saved(&app);
        assert_eq!(snapshot["agent_name"], "explicit");
        assert_eq!(snapshot["agent_session"]["value"], "A");
        app.state.session_dirty = false;
        app.handle_internal_event(session_start(3, "B"));
        let snapshot = saved(&app);
        assert_eq!(snapshot["agent_session"]["value"], "B");
        assert_eq!(snapshot["agent_name"], "explicit");
        if crate::brand::IS_APOLLO_SERVER {
            assert_eq!(
                snapshot["unmanaged_alias"]["session_ref"],
                serde_json::json!({"kind":"id","value":"B"})
            );
        } else {
            assert!(snapshot.get("unmanaged_alias").is_none());
        }
        assert!(app.state.session_dirty);
    }

    #[tokio::test]
    async fn alias_explicit_live_owner_keeps_arbitrated_ref_through_rerename() {
        let (mut app, pane, _) = alias_app(false);
        let target = app.public_pane_id(0, pane).unwrap();
        let id = app.state.workspaces[0].terminal_id(pane).unwrap().clone();
        // Internal arbitration contract, not an external reporter fixture:
        // full-lifecycle Pi may reject B before it even reaches coercion.
        let hook = |seq, value, state| crate::events::AppEvent::HookStateReported {
            pane_id: pane,
            source: "reporter".into(),
            agent_label: "pi".into(),
            state,
            message: None,
            seq: Some(seq),
            session_ref: crate::agent_resume::AgentSessionRef::id(value),
        };
        app.handle_internal_event(hook(2, "A", AgentState::Idle));
        assert!(app
            .rename_agent_target(&target, Some("explicit".into()))
            .is_ok());
        app.handle_internal_event(hook(1, "stale", AgentState::Blocked));
        assert_eq!(app.state.terminals[&id].state, AgentState::Idle);
        app.handle_internal_event(hook(3, "B", AgentState::Idle));
        app.handle_internal_event(hook(4, "B", AgentState::Working));
        assert_eq!(
            app.state.terminals[&id].state,
            AgentState::Working,
            "report accepted, not rejected"
        );
        for name in ["explicit", "again"] {
            if name == "again" {
                assert!(app.rename_agent_target(&target, Some(name.into())).is_ok());
            }
            let snap = crate::persist::capture(
                &app.state.workspaces,
                &app.state.terminals,
                &app.terminal_runtimes,
                Some(0),
                0,
            );
            let saved =
                serde_json::to_value(&snap.workspaces[0].tabs[0].panes[&pane.raw()]).unwrap();
            assert_eq!(saved["agent_session"]["value"], "A");
            assert_eq!(saved["agent_name"], name);
            if crate::brand::IS_APOLLO_SERVER {
                assert_eq!(
                    saved["unmanaged_alias"]["session_ref"],
                    serde_json::json!({"kind":"id","value":"A"})
                );
            } else {
                assert!(saved.get("unmanaged_alias").is_none());
            }
        }
    }

    #[tokio::test]
    async fn alias_audit_failed_submission_preserves_fork_claim_and_stock_rollback() {
        let (mut app, pane, _) = alias_app(false);
        let id = app.state.workspaces[0].terminal_id(pane).unwrap().clone();
        let target = app.public_pane_id(0, pane).unwrap();
        let session = crate::agent_resume::PersistedAgentSession {
            source: "apollo:codex".into(),
            agent: "codex".into(),
            session_ref: crate::agent_resume::AgentSessionRef::id("baseline").unwrap(),
        };
        app.state
            .terminals
            .get_mut(&id)
            .unwrap()
            .set_managed_agent_launch_session(session);
        let (runtime, rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        app.terminal_runtimes.insert(id.clone(), runtime);
        drop(rx);
        assert!(app
            .start_agent(AgentStartParams {
                pane_id: target,
                name: "new".into(),
                kind: "pi".into(),
                args: vec![],
                timeout_ms: None
            })
            .is_err());
        let terminal = &app.state.terminals[&id];
        assert_eq!(
            terminal.persisted_agent_session.is_some(),
            crate::brand::IS_APOLLO_SERVER
        );
        assert_eq!(
            terminal.dormant_alias_name(),
            crate::brand::IS_APOLLO_SERVER.then_some("reviewer")
        );
        assert!(terminal.managed_agent_kind().is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn alias_audit_real_sessionless_foreground_pi_recovers_without_hooks() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0.join("pi"));
                let _ = std::fs::remove_dir(&self.0);
            }
        }
        let path = std::env::temp_dir().join(format!(
            "apollo-alias-pi-{}",
            crate::terminal::TerminalId::alloc()
        ));
        std::fs::create_dir(&path).unwrap();
        let fixture = Fixture(path);
        let pi = fixture.0.join("pi");
        // Some coreutils builds dispatch by argv[0], so renaming sleep to pi makes it exit.
        std::fs::write(&pi, "#!/bin/sh\nIFS= read -r line\n").unwrap();
        let (mut app, pane, _) = alias_app(false);
        let id = app.state.workspaces[0].terminal_id(pane).unwrap().clone();
        let command = crate::platform::interactive_shell_command(
            &["/bin/sh".into(), pi.to_string_lossy().into_owned()],
            "sh",
        )
        .unwrap();
        app.terminal_runtimes
            .get(&id)
            .unwrap()
            .try_send_bytes(Bytes::from(format!("{command}\r")))
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let event = app.event_rx.recv().await.unwrap();
                let foreground_pi = matches!(event, crate::events::AppEvent::AgentProcessDetected {
                    agent: Agent::Pi, pane_id, ..
                } if pane_id == pane);
                app.handle_internal_event(event);
                if foreground_pi {
                    break;
                }
            }
        })
        .await
        .expect("detector identifies fixture's foreground process");
        let agent = app.agent_info(0, pane).unwrap();
        assert_eq!(agent.agent.as_deref(), Some("pi"));
        assert_eq!(
            agent.name.as_deref(),
            crate::brand::IS_APOLLO_SERVER.then_some("reviewer")
        );
        assert!(agent.agent_session.is_none());
    }

    #[tokio::test]
    async fn alias_audit_two_dormant_disk_saves_keep_all_agent_targets_invisible() {
        let (mut app, mut pane, _) = alias_app(false);
        let path = std::env::temp_dir().join(format!(
            "apollo-alias-cycle-{}.json",
            crate::terminal::TerminalId::alloc()
        ));
        for _ in 0..2 {
            let public = app.public_pane_id(0, pane).unwrap();
            assert!(app.collect_agent_infos().is_empty());
            assert!(app.agent_info_for_target(&public).is_err());
            assert!(app.agent_info_for_target("reviewer").is_err());
            let snap = crate::persist::capture(
                &app.state.workspaces,
                &app.state.terminals,
                &app.terminal_runtimes,
                Some(0),
                0,
            );
            std::fs::write(&path, serde_json::to_vec(&snap).unwrap()).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            let disk: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let saved = &disk["workspaces"][0]["tabs"][0]["panes"][pane.raw().to_string()];
            assert!(saved.get("agent_name").is_none());
            assert_eq!(
                saved.get("unmanaged_alias").is_some(),
                crate::brand::IS_APOLLO_SERVER
            );
            let (ws, terms, rts) = crate::persist::restore(
                &serde_json::from_slice(&bytes).unwrap(),
                None,
                24,
                80,
                0,
                "",
                crate::config::ShellModeConfig::NonLogin,
                false,
                app.event_tx.clone(),
                app.render_notify.clone(),
                app.render_dirty.clone(),
            );
            app.state.workspaces = ws;
            app.state.terminals = terms;
            app.terminal_runtimes = rts.into();
            pane = app.state.workspaces[0].tabs[0].root_pane;
        }
        alias_report(&mut app, pane, 1);
        assert_eq!(
            app.agent_info_for_target("reviewer").is_ok(),
            crate::brand::IS_APOLLO_SERVER
        );
    }

    #[tokio::test]
    async fn free_form_names_keep_exact_identity_on_rename_and_clear() {
        let (mut app, a, b) = alias_app(false);
        alias_report(&mut app, a, 1);
        alias_report(&mut app, b, 1);
        let pa = app.public_pane_id(0, a).unwrap();
        let pb = app.public_pane_id(1, b).unwrap();
        let name = "  Agent Hello / 研发  ";
        assert!(app.rename_agent_target(&pa, Some(name.into())).is_ok());
        assert_eq!(app.agent_info_for_target(name).unwrap().pane_id, pa);
        assert!(app.agent_info_for_target(name.trim()).is_err());
        let duplicate = app.handle_agent_rename(
            "dup".into(),
            AgentRenameParams {
                target: pb.clone(),
                name: Some(name.into()),
            },
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&duplicate).unwrap()["error"]["code"],
            "agent_name_taken"
        );
        let lower = name.to_lowercase();
        assert!(app.rename_agent_target(&pb, Some(lower.clone())).is_ok());
        assert!(app.rename_agent_target(name, None).is_ok());
        assert!(app.agent_info_for_target(name).is_err());
        assert_eq!(app.agent_info_for_target(&lower).unwrap().pane_id, pb);
    }

    #[test]
    fn agent_rename_does_not_replace_the_pane_label() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_manual_label("shell-pane".into());
        terminal.set_detected_state(Some(Agent::Pi), AgentState::Idle);
        let target = app.public_pane_id(0, pane_id).unwrap();

        for name in [Some("reviewer".to_string()), None] {
            let response = app.handle_agent_rename(
                "req".into(),
                AgentRenameParams {
                    target: target.clone(),
                    name,
                },
            );
            let success: SuccessResponse = serde_json::from_str(&response).unwrap();
            assert!(matches!(success.result, ResponseResult::AgentInfo { .. }));
            assert_eq!(
                app.state.terminals[&terminal_id].manual_label.as_deref(),
                Some("shell-pane")
            );
        }
    }

    #[test]
    fn agent_detach_reattach_split_empty_server_and_stop_lifecycle() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let term_id = app.state.workspaces[0]
            .terminal_id(pane_id)
            .cloned()
            .unwrap();
        {
            let term = app.state.terminals.get_mut(&term_id).unwrap();
            term.set_detected_state(Some(Agent::Claude), AgentState::Working);
            term.set_agent_name("worker-1".into());
        }
        let origin_pane_id = app.public_pane_id(0, pane_id).unwrap();

        // Detach the sole pane — closes workspace while keeping agent alive.
        let detach_resp = app.handle_agent_detach(
            "detach".into(),
            AgentTarget {
                target: "worker-1".into(),
            },
        );
        let detach_ok: SuccessResponse = serde_json::from_str(&detach_resp).unwrap();
        let ResponseResult::DetachedAgentInfo { agent } = detach_ok.result else {
            panic!("expected DetachedAgentInfo");
        };
        assert_eq!(agent.terminal_id, term_id.to_string());
        assert_eq!(agent.name.as_deref(), Some("worker-1"));
        assert!(app.state.workspaces.is_empty());
        assert_eq!(app.state.detached_terminals.len(), 1);
        app.state.assert_invariants_for_test();

        // agent.list includes detached_agents.
        let list_resp = app.handle_agent_list("list".into());
        let list_ok: SuccessResponse = serde_json::from_str(&list_resp).unwrap();
        let ResponseResult::AgentList {
            agents,
            detached_agents,
        } = list_ok.result
        else {
            panic!("expected AgentList");
        };
        assert!(agents.is_empty());
        assert_eq!(detached_agents.len(), 1);
        assert_eq!(detached_agents[0].terminal_id, term_id.to_string());

        // Reattach into empty server creates a workspace and preserves origin pane alias.
        let reattach_resp = app.handle_agent_reattach(
            "reattach".into(),
            AgentReattachParams {
                target: "worker-1".into(),
                workspace_id: None,
                tab_id: None,
                tab_label: Some("restored".into()),
                split: None,
                focus: true,
            },
        );
        let reattach_ok: SuccessResponse = serde_json::from_str(&reattach_resp).unwrap();
        let ResponseResult::AgentInfo { agent: reattached } = reattach_ok.result else {
            panic!("expected AgentInfo");
        };
        assert_eq!(reattached.terminal_id, term_id.to_string());
        assert_eq!(app.state.workspaces.len(), 1);
        assert!(app.state.detached_terminals.is_empty());
        assert_eq!(
            app.parse_pane_id(&origin_pane_id).map(|(_, p)| p),
            Some(pane_id)
        );
        app.state.assert_invariants_for_test();

        // Add a second tab, detach again, then reattach as a split into that tab.
        app.state.workspaces[0].test_add_tab(Some("target-tab"));
        app.state.ensure_test_terminals();
        let target_tab_id = app.public_tab_id(0, 1).unwrap();
        let detach2 = app.handle_agent_detach(
            "detach2".into(),
            AgentTarget {
                target: "worker-1".into(),
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&detach2).is_ok());
        app.state.assert_invariants_for_test();

        let reattach_split = app.handle_agent_reattach(
            "reattach-split".into(),
            AgentReattachParams {
                target: term_id.to_string(),
                workspace_id: None,
                tab_id: Some(target_tab_id),
                tab_label: None,
                split: Some(SplitDirection::Down),
                focus: true,
            },
        );
        let split_ok: SuccessResponse = serde_json::from_str(&reattach_split).unwrap();
        assert!(matches!(split_ok.result, ResponseResult::AgentInfo { .. }));
        assert_eq!(app.state.workspaces[0].tabs[0].panes.len(), 2);
        app.state.assert_invariants_for_test();

        // Detach once more and stop.
        let detach3 = app.handle_agent_detach(
            "detach3".into(),
            AgentTarget {
                target: "worker-1".into(),
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&detach3).is_ok());
        let stop_resp = app.handle_agent_stop(
            "stop".into(),
            AgentTarget {
                target: "worker-1".into(),
            },
        );
        let stop_ok: SuccessResponse = serde_json::from_str(&stop_resp).unwrap();
        assert_eq!(stop_ok.result, ResponseResult::Ok {});
        assert!(app.state.detached_terminals.is_empty());
        assert!(!app.state.terminals.contains_key(&term_id));
        app.state.assert_invariants_for_test();
    }

    #[test]
    fn detached_agent_receives_hooks_blocks_duplicate_names_and_cleans_up_on_exit() {
        let mut app = app_with_agent();
        app.state.workspaces[0].test_add_tab(Some("other"));
        app.state.ensure_test_terminals();
        let pane_a = app.state.workspaces[0].tabs[0].root_pane;
        let pane_b = app.state.workspaces[0].tabs[1].root_pane;
        let term_a = app.state.workspaces[0]
            .terminal_id(pane_a)
            .cloned()
            .unwrap();
        let term_b = app.state.workspaces[0]
            .terminal_id(pane_b)
            .cloned()
            .unwrap();
        {
            let term = app.state.terminals.get_mut(&term_a).unwrap();
            term.set_detected_state(Some(Agent::OpenCode), AgentState::Working);
            term.set_agent_name("keeper".into());
        }
        {
            let term = app.state.terminals.get_mut(&term_b).unwrap();
            term.set_detected_state(Some(Agent::Codex), AgentState::Idle);
        }
        let origin_pane_a = app.public_pane_id(0, pane_a).unwrap();
        let public_pane_b = app.public_pane_id(0, pane_b).unwrap();

        let detach_resp = app.handle_agent_detach(
            "detach".into(),
            AgentTarget {
                target: "keeper".into(),
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&detach_resp).is_ok());

        // Renaming another agent to a detached agent's name must fail with agent_name_taken.
        let dup_resp = app.handle_agent_rename(
            "dup".into(),
            AgentRenameParams {
                target: public_pane_b,
                name: Some("keeper".into()),
            },
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&dup_resp).unwrap()["error"]["code"],
            "agent_name_taken"
        );

        // Hook session + state reports using origin_pane_id update the detached terminal.
        let session_resp = app.handle_pane_report_agent_session(
            "hook-session".into(),
            crate::api::schema::PaneReportAgentSessionParams {
                pane_id: origin_pane_a.clone(),
                source: "apollo:opencode".into(),
                agent: "opencode".into(),
                seq: Some(1),
                agent_session_id: Some("sess-42".into()),
                agent_session_path: None,
                session_start_source: Some("startup".into()),
                resume_argv: None,
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&session_resp).is_ok());

        let hook_resp = app.handle_pane_report_agent(
            "hook".into(),
            crate::api::schema::PaneReportAgentParams {
                pane_id: origin_pane_a,
                source: "apollo:opencode".into(),
                agent: "opencode".into(),
                state: crate::api::schema::PaneAgentState::Blocked,
                message: Some("approval needed".into()),
                seq: Some(2),
                agent_session_id: Some("sess-42".into()),
                agent_session_path: None,
                resume_argv: None,
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&hook_resp).is_ok());
        let detached = app.collect_detached_agent_infos();
        assert_eq!(detached.len(), 1);
        assert_eq!(detached[0].agent_status, "blocked");
        assert_eq!(
            detached[0]
                .agent_session
                .as_ref()
                .map(|s| s.value.as_str()),
            Some("sess-42")
        );

        // PaneDied removes the detached agent cleanly.
        app.handle_internal_event(crate::events::AppEvent::PaneDied {
            pane_id: pane_a,
            exit_reason: crate::platform::ChildExitReason::Exited,
        });
        assert!(app.state.detached_terminals.is_empty());
        assert!(!app.state.terminals.contains_key(&term_a));
        assert!(app.state.session_dirty);
        app.state.assert_invariants_for_test();
    }

    #[test]
    fn detached_agent_expires_metadata_and_tokens_without_busy_loop() {
        let mut app = app_with_agent();
        app.state.workspaces[0].test_add_tab(Some("other"));
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let term_id = app.state.workspaces[0]
            .terminal_id(pane_id)
            .cloned()
            .unwrap();
        {
            let term = app.state.terminals.get_mut(&term_id).unwrap();
            term.set_detected_state(Some(Agent::Claude), AgentState::Working);
            term.set_agent_name("expirer".into());
        }
        let public_pane_id = app.public_pane_id(0, pane_id).unwrap();

        let report_resp = app.handle_pane_report_metadata(
            "meta".into(),
            crate::api::schema::PaneReportMetadataParams {
                pane_id: public_pane_id,
                source: "user:test".into(),
                agent: None,
                applies_to_source: None,
                title: Some("ephemeral-title".into()),
                display_agent: None,
                state_labels: std::collections::HashMap::new(),
                tokens: std::collections::HashMap::from([("badge".into(), Some("v1".into()))]),
                clear_title: false,
                clear_display_agent: false,
                clear_state_labels: false,
                seq: Some(1),
                ttl_ms: Some(60_000),
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&report_resp).is_ok());
        assert!(app.state.next_agent_metadata_expiry().is_some());
        assert_eq!(
            app.state.terminals[&term_id].effective_title().as_deref(),
            Some("ephemeral-title")
        );
        assert_eq!(
            app.state.terminals[&term_id]
                .metadata_tokens
                .values()
                .get("badge")
                .map(String::as_str),
            Some("v1")
        );

        let detach_resp = app.handle_agent_detach(
            "detach".into(),
            AgentTarget {
                target: "expirer".into(),
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&detach_resp).is_ok());

        let mut steps = 0;
        while let Some(deadline) = app.state.next_agent_metadata_expiry() {
            steps += 1;
            assert!(
                steps <= 2,
                "expired metadata and tokens on detached terminals must not busy-loop"
            );
            app.expire_metadata_at(deadline, deadline);
        }
        assert!(steps >= 1, "detached terminal should have a pending expiry");
        assert_eq!(app.state.next_agent_metadata_expiry(), None);
        assert_eq!(app.agent_metadata_deadline, None);
        assert!(app.state.terminals[&term_id]
            .metadata_tokens
            .values()
            .is_empty());
        assert_eq!(app.state.terminals[&term_id].effective_title(), None);

        let reattach_resp = app.handle_agent_reattach(
            "reattach".into(),
            AgentReattachParams {
                target: "expirer".into(),
                workspace_id: None,
                tab_id: None,
                tab_label: None,
                split: None,
                focus: true,
            },
        );
        let reattach_ok: SuccessResponse = serde_json::from_str(&reattach_resp).unwrap();
        let ResponseResult::AgentInfo { agent } = reattach_ok.result else {
            panic!("expected AgentInfo");
        };
        assert!(agent.tokens.is_empty());
        assert_eq!(agent.title, None);
        app.state.assert_invariants_for_test();
    }

    #[test]
    fn detached_agent_preserves_public_pane_id_aliases_across_reattach_and_redetach() {
        let mut app = app_with_agent();
        app.state.workspaces.push(Workspace::test_new("second"));
        app.state.ensure_test_terminals();
        let pane_a = app.state.workspaces[0].tabs[0].root_pane;
        let term_a = app.state.workspaces[0]
            .terminal_id(pane_a)
            .cloned()
            .unwrap();
        {
            let term = app.state.terminals.get_mut(&term_a).unwrap();
            term.set_detected_state(Some(Agent::OpenCode), AgentState::Working);
            term.set_agent_name("nomad".into());
        }
        let original_pane_id = app.public_pane_id(0, pane_a).unwrap();
        let second_workspace_id = app.public_workspace_id(1);

        // First detach closes the first workspace.
        let detach1 = app.handle_agent_detach(
            "detach1".into(),
            AgentTarget {
                target: "nomad".into(),
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&detach1).is_ok());

        // Reattach into the second workspace so the pane gets a new public pane ID.
        let reattach1 = app.handle_agent_reattach(
            "reattach1".into(),
            AgentReattachParams {
                target: "nomad".into(),
                workspace_id: Some(second_workspace_id),
                tab_id: None,
                tab_label: None,
                split: None,
                focus: true,
            },
        );
        let reattach1_ok: SuccessResponse = serde_json::from_str(&reattach1).unwrap();
        let ResponseResult::AgentInfo { agent: reattached } = reattach1_ok.result else {
            panic!("expected AgentInfo");
        };
        assert_ne!(reattached.pane_id, original_pane_id);
        let second_pane_id = reattached.pane_id.clone();

        // Detach a second time — must preserve the original pane ID in aliases.
        let detach2 = app.handle_agent_detach(
            "detach2".into(),
            AgentTarget {
                target: "nomad".into(),
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&detach2).is_ok());
        assert_eq!(
            app.state.detached_terminals[0].origin_public_pane_id.as_deref(),
            Some(second_pane_id.as_str())
        );
        assert_eq!(
            app.state.detached_terminals[0].origin_public_pane_id_aliases,
            vec![original_pane_id.clone()]
        );

        // pane.report_agent with the ORIGINAL pane ID still targets the detached agent.
        let hook_resp = app.handle_pane_report_agent(
            "hook-original".into(),
            crate::api::schema::PaneReportAgentParams {
                pane_id: original_pane_id.clone(),
                source: "custom:opencode".into(),
                agent: "opencode".into(),
                state: crate::api::schema::PaneAgentState::Blocked,
                message: Some("needs input".into()),
                seq: Some(1),
                agent_session_id: None,
                agent_session_path: None,
                resume_argv: None,
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&hook_resp).is_ok());
        let detached = app.collect_detached_agent_infos();
        assert_eq!(detached.len(), 1);
        assert_eq!(detached[0].agent_status, "blocked");

        // Reattaching again restores both aliases into public_pane_id_aliases.
        let reattach2 = app.handle_agent_reattach(
            "reattach2".into(),
            AgentReattachParams {
                target: original_pane_id.clone(),
                workspace_id: None,
                tab_id: None,
                tab_label: None,
                split: None,
                focus: true,
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&reattach2).is_ok());
        assert_eq!(
            app.parse_pane_id(&original_pane_id).map(|(_, p)| p),
            Some(pane_a)
        );
        assert_eq!(
            app.parse_pane_id(&second_pane_id).map(|(_, p)| p),
            Some(pane_a)
        );
        app.state.assert_invariants_for_test();
    }

    #[test]
    fn detached_pending_managed_agent_reconciles_at_deadline_without_busy_loop() {
        let mut app = app_with_agent();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let term_id = app.state.workspaces[0]
            .terminal_id(pane_id)
            .cloned()
            .unwrap();
        let now = std::time::Instant::now();
        {
            let term = app.state.terminals.get_mut(&term_id).unwrap();
            term.begin_managed_agent(
                "pending-bg".into(),
                Agent::Claude,
                now,
                std::time::Duration::from_secs(3),
                std::time::Duration::from_secs(4),
            );
        }

        let detach_resp = app.handle_agent_detach(
            "detach-pending".into(),
            AgentTarget {
                target: "pending-bg".into(),
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&detach_resp).is_ok());
        assert_eq!(app.state.detached_terminals.len(), 1);
        let settle_deadline = app
            .state
            .next_managed_agent_deadline()
            .expect("detached pending launch should have a settle deadline");

        assert!(
            app.reconcile_due_managed_agents(settle_deadline + std::time::Duration::from_millis(1))
        );
        let timeout_deadline = app
            .state
            .next_managed_agent_deadline()
            .expect("detached pending launch should advance to timeout deadline");
        assert!(timeout_deadline > settle_deadline);

        assert!(
            app.reconcile_due_managed_agents(timeout_deadline + std::time::Duration::from_millis(1))
        );
        assert_eq!(app.state.next_managed_agent_deadline(), None);
        assert_eq!(app.state.terminals[&term_id].agent_name, None);
        assert!(app.state.terminals[&term_id].managed_agent_kind().is_none());
        assert!(
            !app.reconcile_due_managed_agents(timeout_deadline + std::time::Duration::from_secs(1))
        );
    }

    #[test]
    fn reattaching_unrenamed_tab_does_not_create_custom_label() {
        let mut app = app_with_agent();
        app.state.workspaces.push(Workspace::test_new("other"));
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let term_id = app.state.workspaces[0]
            .terminal_id(pane_id)
            .cloned()
            .unwrap();
        {
            let term = app.state.terminals.get_mut(&term_id).unwrap();
            term.set_detected_state(Some(Agent::Claude), AgentState::Working);
            term.set_agent_name("Agent Hello".into());
        }
        assert_eq!(app.state.workspaces[0].tabs[0].custom_name, None);
        let tab_id = app.public_tab_id(0, 0).unwrap();

        let detach_resp = app.handle_tab_detach_close(
            "detach-unrenamed".into(),
            crate::api::schema::TabDetachCloseParams {
                tab_id,
                all_panes: false,
                close_group: false,
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&detach_resp).is_ok());
        assert_eq!(app.state.detached_terminals[0].origin_tab_label, None);

        let reattach_resp = app.handle_agent_reattach(
            "reattach-unrenamed".into(),
            AgentReattachParams {
                target: "Agent Hello".into(),
                workspace_id: None,
                tab_id: None,
                tab_label: None,
                split: None,
                focus: true,
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&reattach_resp).is_ok());
        let active_ws = app.state.active.expect("active workspace");
        let active_tab = app.state.workspaces[active_ws].active_tab;
        assert_eq!(
            app.state.workspaces[active_ws].tabs[active_tab].custom_name,
            None
        );

        // A manually renamed tab preserves its custom_name across detach/reattach.
        app.state.workspaces[active_ws].tabs[active_tab].custom_name = Some("custom-tab".into());
        let detach_custom = app.handle_agent_detach(
            "detach-custom".into(),
            AgentTarget {
                target: "Agent Hello".into(),
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&detach_custom).is_ok());
        assert_eq!(
            app.state.detached_terminals[0].origin_tab_label.as_deref(),
            Some("custom-tab")
        );
        let reattach_custom = app.handle_agent_reattach(
            "reattach-custom".into(),
            AgentReattachParams {
                target: "Agent Hello".into(),
                workspace_id: None,
                tab_id: None,
                tab_label: None,
                split: None,
                focus: true,
            },
        );
        assert!(serde_json::from_str::<SuccessResponse>(&reattach_custom).is_ok());
        let active_ws = app.state.active.expect("active workspace");
        let active_tab = app.state.workspaces[active_ws].active_tab;
        assert_eq!(
            app.state.workspaces[active_ws].tabs[active_tab]
                .custom_name
                .as_deref(),
            Some("custom-tab")
        );
    }
}
