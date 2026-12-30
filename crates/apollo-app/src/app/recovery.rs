//! Brings back terminals whose program was lost: with the shell of this config or with the
//! conversation of its agent, in the pane's folder, and one after the other.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::on_core::Documents;
use super::App;
use crate::core::{Core, CoreError, Viewer};
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::shared::conversation::{decide, Candidate, Conversation, PREFIX};
use crate::terminal::TerminalId;

const NO_FOLDER: &str =
    "Saved directory is unavailable. Restore the directory and restart this session.";
/// How long core may take to start one program.
const START: Duration = Duration::from_secs(40);
/// How long to try again when core is busy, or another process brings the terminal back.
const PATIENCE: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_millis(100);

pub(super) struct Recovery {
    /// Terminals that wait, and whether it is their agent's turn.
    queue: Vec<(TerminalId, bool)>,
    /// One is being brought back.
    busy: Option<TerminalId>,
    /// Whether agents go on with their conversation. The thread that gives core their commands
    /// reads it too.
    resumes: Arc<AtomicBool>,
}

/// What came of a terminal that waited.
#[derive(Debug)]
pub(crate) enum Outcome {
    /// It has a program, from this process or another one.
    Runs,
    /// Its agent can go on. It waits for its turn.
    Agent(Box<Conversation>),
    /// It waits on, and this is why.
    Waits(String),
    /// Core doesn't have it any more.
    Gone,
}

/// How to start one terminal again.
struct Start {
    terminal: String,
    cwd: String,
    /// What a pane runs; `None` for the login shell.
    shell: Option<Vec<String>>,
    env: HashMap<String, String>,
    resumes: bool,
    /// Its agent's turn came.
    now: bool,
}

impl Recovery {
    pub(super) fn new(resumes: bool) -> Self {
        Self {
            queue: Vec::new(),
            busy: None,
            resumes: Arc::new(AtomicBool::new(resumes)),
        }
    }
}

impl App {
    /// Follows the terminals of core and what the agents in them say about their conversations.
    pub(super) fn follow_terminals(&mut self, core: &Arc<Core>) -> std::io::Result<()> {
        if crate::engine::role() == Some(Role::Command) {
            return Ok(());
        }
        let events = self.event_tx.clone();
        let (answer, _) = core.open("events.subscribe", json!({}), |answer, _| {
            Box::new(Terminals {
                roots: records(answer).filter_map(root).collect(),
                events,
            })
        })?;
        for (terminal, pid) in records(&answer).filter_map(root) {
            let record = records(&answer).find(|record| record["address"] == terminal.as_str());
            if let Some(cwd) = record.and_then(|record| folder(pid, &record["foreground"])) {
                self.terminal_moved(&TerminalId::from(terminal.as_str()), cwd);
            }
        }
        let Some(resumes) = self.recovery().map(|recovery| recovery.resumes.clone()) else {
            return Ok(());
        };
        let shell = self.pane_shell();
        let agents = Agents {
            core: core.clone(),
            shell,
            resumes,
        };
        let first = agents.clone();
        let (answer, _) = core.open(
            "events.subscribe",
            json!({"docs": [format!("{PREFIX}*")]}),
            |_, _| Box::new(agents),
        )?;
        crate::thread_spawn::spawn_named("apollo-agent-commands", move || {
            first.give_all(&answer["docs"]);
        })
        .map(drop)
    }

    pub(super) fn set_resumes_agents(&mut self, resumes: bool) {
        if let Some(recovery) = self.recovery() {
            recovery.resumes.store(resumes, Ordering::Relaxed);
        }
    }

    /// What a pane runs without a command; `None` for the login shell, and when there is none.
    fn pane_shell(&self) -> Option<Vec<String>> {
        let config =
            crate::pane::PaneShellConfig::new(&self.state.default_shell, self.state.shell_mode);
        crate::pane::shell_argv(config).unwrap_or_else(|error| {
            tracing::warn!(%error, "the shell of the config can't be used");
            None
        })
    }

    /// Core says that this terminal waits.
    pub(super) fn terminal_lost(&mut self, terminal: TerminalId) {
        // A command leaves this to a window, which stays to see the end of it.
        if crate::engine::role() != Some(Role::Window) {
            return;
        }
        self.queue_recovery(terminal, false);
    }

    fn queue_recovery(&mut self, terminal: TerminalId, now: bool) {
        let Some(recovery) = self.recovery() else {
            return;
        };
        if recovery.busy.as_ref() != Some(&terminal)
            && !recovery.queue.iter().any(|(queued, _)| *queued == terminal)
        {
            recovery.queue.push((terminal, now));
        }
        self.recover_next();
    }

    /// The turn of an agent came: core starts it where its shell was.
    pub(super) fn recover_agent(&mut self, terminal: &TerminalId) {
        if let Some(state) = self.state.terminals.get_mut(terminal) {
            state.pending_agent_resume_plan = None;
            state.respawn_shell_on_exit = false;
        }
        self.queue_recovery(terminal.clone(), true);
    }

    fn recover_next(&mut self) {
        let shown = self.shown_terminals();
        let Some(recovery) = self.recovery().filter(|recovery| recovery.busy.is_none()) else {
            return;
        };
        // What a person looks at comes first.
        let at = recovery
            .queue
            .iter()
            .position(|(terminal, _)| shown.iter().any(|shown| shown == terminal.as_str()))
            .unwrap_or(0);
        if at >= recovery.queue.len() {
            return;
        }
        let (terminal, now) = recovery.queue.remove(at);
        let Some(start) = self.start_of(&terminal, now) else {
            return self.recover_next();
        };
        let (Some(core), Some(recovery)) = (self.core(), self.recovery()) else {
            return;
        };
        recovery.busy = Some(terminal.clone());
        let events = self.event_tx.clone();
        let started = crate::thread_spawn::spawn_named("apollo-recover", move || {
            let outcome = bring_back(&core, &start);
            let _ = events.blocking_send(AppEvent::Core(CoreNews::Recovered(terminal, outcome)));
        });
        if let Err(error) = started {
            tracing::warn!(%error, "could not bring a terminal back");
            if let Some(recovery) = self.recovery() {
                recovery.busy = None;
            }
        }
    }

    fn start_of(&mut self, terminal: &TerminalId, now: bool) -> Option<Start> {
        let pane_id = crate::shared::apply::pane_of_terminal(&self.state, terminal)?;
        let cwd = self
            .state
            .terminals
            .get(terminal)?
            .cwd
            .to_string_lossy()
            .into_owned();
        let env = self
            .launch_env_of(pane_id)
            .map(|env| env.identity_variables())
            .unwrap_or_default();
        Some(Start {
            terminal: terminal.to_string(),
            cwd,
            shell: self.pane_shell(),
            env: env
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
            resumes: self.recovery()?.resumes.load(Ordering::Relaxed),
            now,
        })
    }

    /// Takes over what came of a terminal, and goes on with the next one.
    pub(super) fn terminal_recovered(&mut self, terminal: &TerminalId, outcome: Outcome) {
        if let Some(recovery) = self.recovery() {
            recovery.busy = None;
        }
        self.take_outcome(terminal, outcome);
        self.recover_next();
    }

    fn take_outcome(&mut self, terminal: &TerminalId, outcome: Outcome) {
        let Some(pane_id) = crate::shared::apply::pane_of_terminal(&self.state, terminal) else {
            return;
        };
        let Some(state) = self.state.terminals.get_mut(terminal) else {
            return;
        };
        match outcome {
            Outcome::Runs => {
                state.pending_agent_resume_plan = None;
                if state.restore_error.take().is_some() {
                    state.revision = state.revision.saturating_add(1);
                }
                self.terminal_runtimes.remove(terminal);
                self.show_terminal(terminal, pane_id);
            }
            Outcome::Agent(conversation) => {
                if let Some(session) = conversation.session {
                    state.set_persisted_agent_session(session);
                }
                state.pending_agent_resume_plan = Some(conversation.plan);
                self.terminal_runtimes.remove(terminal);
            }
            Outcome::Waits(reason) => {
                state.restore_error = Some(reason);
                state.revision = state.revision.saturating_add(1);
                self.terminal_runtimes.remove(terminal);
            }
            Outcome::Gone => {
                if let Err(error) = self.repair_layout() {
                    tracing::warn!(%error, "a pane without a terminal stays");
                }
            }
        }
    }

    /// Another process brought a terminal back that this one gave up on.
    pub(super) fn terminal_restarted(&mut self, terminal: &TerminalId) {
        let mine = self.recovery().and_then(|recovery| recovery.busy.as_ref()) == Some(terminal);
        if !mine
            && self.state.terminals.contains_key(terminal)
            && self.terminal_runtimes.get(terminal).is_none()
            && crate::engine::role() == Some(Role::Window)
        {
            self.take_outcome(terminal, Outcome::Runs);
        }
    }

    /// The shell of a terminal is in this folder now.
    pub(super) fn terminal_moved(&mut self, terminal: &TerminalId, cwd: std::path::PathBuf) {
        let Some(state) = self.state.terminals.get_mut(terminal) else {
            return;
        };
        // The shell may have told the same folder by another path.
        if state.cwd != cwd && std::fs::canonicalize(&state.cwd).ok().as_ref() != Some(&cwd) {
            state.cwd = cwd;
            self.note_state_change();
        }
    }

    /// Brings the terminal that a command uses back at once: its program has to be there.
    pub(crate) fn recover_for_command(&mut self, method: &crate::api::schema::Method) {
        use crate::api::schema::Method;
        let pane = match method {
            Method::PaneSendText(params) => &params.pane_id,
            Method::PaneSendInput(params) => &params.pane_id,
            Method::PaneSendKeys(params) => &params.pane_id,
            Method::PaneClear(params) => &params.pane_id,
            Method::PaneRead(params) => &params.pane_id,
            Method::PaneWaitForOutput(params) => &params.pane_id,
            _ => return,
        };
        let terminal = self
            .parse_pane_id(pane)
            .and_then(|(at, pane_id)| self.state.workspaces.get(at)?.terminal_id(pane_id).cloned());
        let Some(terminal) = terminal.filter(|id| self.terminal_runtimes.get(id).is_none()) else {
            return;
        };
        let (Some(core), Some(start)) = (self.core(), self.start_of(&terminal, true)) else {
            return;
        };
        let outcome = bring_back(&core, &start);
        self.take_outcome(&terminal, outcome);
    }
}

/// Starts the program of a waiting terminal, unless an agent has to wait for its turn.
fn bring_back(core: &Arc<Core>, start: &Start) -> Outcome {
    let conversation = if start.resumes {
        agree_patiently(core, &start.terminal)
    } else {
        forget(core, &start.terminal);
        None
    };
    let mut params = json!({"terminal": start.terminal, "cwd": start.cwd, "env": start.env});
    match conversation {
        Some(conversation) if !start.now => return Outcome::Agent(Box::new(conversation)),
        Some(conversation) => {
            let given = core.call(
                "terminal.resume",
                resume_params(&start.terminal, &conversation, start.shell.as_deref()),
            );
            match given {
                Ok(_) => params["screen"] = json!(false),
                Err(error) => {
                    tracing::warn!(%error, terminal = start.terminal, "an agent is not resumed");
                    params["argv"] = json!(start.shell);
                }
            }
        }
        None => params["argv"] = json!(start.shell),
    }
    if params["argv"].is_null() {
        params.as_object_mut().map(|params| params.remove("argv"));
    }
    match recover(core, &params) {
        Ok(()) => Outcome::Runs,
        Err(error) if matches!(error.kind.as_str(), "not_found" | "finished") => Outcome::Gone,
        Err(error) if error.data["cause"] == "no_folder" => Outcome::Waits(NO_FOLDER.to_owned()),
        Err(error) => Outcome::Waits(format!(
            "Could not start the saved shell: {error}. Fix the shell configuration and restart this session."
        )),
    }
}

/// Calls `terminal.recover` until the terminal has a program, whoever started it, or can't get one.
fn recover(core: &Core, params: &Value) -> Result<(), CoreError> {
    let until = Instant::now() + PATIENCE;
    loop {
        let error = match core.call_for("terminal.recover", params.clone(), START) {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        let again = match error.kind.as_str() {
            "refused" => {
                let record = core.call("terminal.get", json!({"terminal": params["terminal"]}));
                if record.is_ok_and(|record| record["pid"].is_u64()) {
                    return Ok(());
                }
                true
            }
            "unavailable" | "lost" | "timeout" => true,
            _ => error.data["started"] == "unknown",
        };
        if !again || Instant::now() >= until {
            return Err(error);
        }
        std::thread::sleep(PAUSE);
    }
}

/// The conversation that this terminal goes on with, if no other one has it.
fn agree(core: &Arc<Core>, terminal: &str) -> Result<Option<Conversation>, String> {
    let list = core
        .call("terminal.list", json!({}))
        .map_err(|error| error.to_string())?;
    let docs = core
        .call("doc.list", json!({"prefix": PREFIX}))
        .map_err(|error| error.to_string())?;
    let with_document: Vec<&str> = docs["docs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|doc| doc["name"].as_str())
        .collect();
    let candidates: Vec<Candidate> = list["terminals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| record["state"] == "live")
        .filter_map(|record| {
            Some(Candidate {
                terminal: record["address"].as_str()?.to_owned(),
                runs: record["waiting"] != true,
                cwd: record["cwd"].as_str().unwrap_or_default().to_owned(),
            })
        })
        .filter(|candidate| {
            let name = crate::shared::conversation::document(&candidate.terminal);
            with_document.contains(&name.as_str())
        })
        .collect();
    let decision = decide(&Documents(core.clone()), terminal, &candidates)?;
    for lost in &decision.lost {
        forget(core, lost);
    }
    Ok(decision.keeps)
}

/// The same, also when core goes away meanwhile: without an answer the conversation would be lost.
fn agree_patiently(core: &Arc<Core>, terminal: &str) -> Option<Conversation> {
    let until = Instant::now() + PATIENCE;
    loop {
        match agree(core, terminal) {
            Ok(conversation) => return conversation,
            Err(error) if Instant::now() >= until => {
                tracing::warn!(%error, terminal, "a conversation is not known");
                return None;
            }
            Err(_) => std::thread::sleep(PAUSE),
        }
    }
}

fn forget(core: &Core, terminal: &str) {
    if let Err(error) = core.call(
        "terminal.resume",
        json!({"terminal": terminal, "argv": null}),
    ) {
        tracing::debug!(%error, terminal, "core keeps no command to resume");
    }
}

/// The parameters of `terminal.resume` for a conversation. With a shell of the config, that one
/// runs the agent and stays when it ends; else the login shell does.
fn resume_params(terminal: &str, conversation: &Conversation, shell: Option<&[String]>) -> Value {
    let argv = &conversation.plan.argv;
    match shell.filter(|_| cfg!(unix)) {
        Some(shell) => {
            let quoted = super::agent_resume::shell_command_from_argv;
            let line = format!(
                "{}; exec {}",
                quoted(argv).unwrap_or_default(),
                quoted(shell).unwrap_or_default()
            );
            let argv: Vec<&str> = shell
                .iter()
                .map(String::as_str)
                .chain(["-i", "-c", line.as_str()])
                .collect();
            json!({"terminal": terminal, "argv": argv, "how": "direct"})
        }
        None => json!({"terminal": terminal, "argv": argv, "how": "shell"}),
    }
}

/// Follows what programs run in the terminals of core.
struct Terminals {
    /// The program of each terminal itself, usually its shell.
    roots: HashMap<String, u64>,
    events: tokio::sync::mpsc::Sender<AppEvent>,
}

/// The terminals in a snapshot.
fn records(snapshot: &Value) -> impl Iterator<Item = &Value> {
    snapshot["terminals"].as_array().into_iter().flatten()
}

fn root(record: &Value) -> Option<(String, u64)> {
    Some((
        record["address"].as_str()?.to_owned(),
        record["pid"].as_u64()?,
    ))
}

/// Where a terminal is. Only its own program says so: others come and go.
fn folder(root: u64, foreground: &Value) -> Option<std::path::PathBuf> {
    let cwd = foreground["cwd"].as_str()?;
    (foreground["pid"].as_u64() == Some(root)).then(|| cwd.into())
}

impl Terminals {
    fn meet(&mut self, snapshot: &Value) {
        self.roots.clear();
        for record in records(snapshot) {
            self.follow(record);
        }
    }

    fn follow(&mut self, record: &Value) {
        if let Some((terminal, pid)) = root(record) {
            self.roots.insert(terminal.clone(), pid);
            self.moved(&terminal, &record["foreground"]);
        }
    }

    fn moved(&self, terminal: &str, foreground: &Value) {
        let cwd = self
            .roots
            .get(terminal)
            .and_then(|root| folder(*root, foreground));
        if let Some(cwd) = cwd {
            self.tell(CoreNews::Folder(TerminalId::from(terminal), cwd));
        }
    }

    fn tell(&self, news: CoreNews) {
        let _ = self.events.blocking_send(AppEvent::Core(news));
    }
}

impl Viewer for Terminals {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        for line in bytes.split(|byte| *byte == b'\n') {
            let Ok(message) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let event = &message["params"];
            if message["method"] == "missed" {
                self.meet(event);
                continue;
            }
            let Some(terminal) = event["terminal"].as_str() else {
                continue;
            };
            match event["type"].as_str() {
                Some("created") => self.follow(&event["data"]),
                Some("restarted") => {
                    self.follow(&event["data"]);
                    self.tell(CoreNews::Restarted(TerminalId::from(terminal)));
                }
                Some("foreground") => self.moved(terminal, &event["data"]),
                Some("finished" | "removed") => drop(self.roots.remove(terminal)),
                _ => {}
            }
        }
        Vec::new()
    }

    fn reopened(&mut self, answer: &Value) {
        self.meet(answer);
    }
}

/// Gives core the command of each conversation, so that it is known also when nothing of Apollo
/// runs.
#[derive(Clone)]
struct Agents {
    core: Arc<Core>,
    shell: Option<Vec<String>>,
    resumes: Arc<AtomicBool>,
}

impl Agents {
    fn give_all(&self, docs: &Value) {
        for doc in docs.as_array().into_iter().flatten() {
            self.give(doc["name"].as_str().unwrap_or_default());
        }
    }

    fn give(&self, document: &str) {
        // The part of the name is the id itself for every id that core gives.
        let Some(terminal) = document.strip_prefix(PREFIX) else {
            return;
        };
        let conversation = if self.resumes.load(Ordering::Relaxed) {
            agree(&self.core, terminal)
        } else {
            Ok(None)
        };
        let mut params = match conversation {
            Ok(Some(conversation)) => resume_params(terminal, &conversation, self.shell.as_deref()),
            Ok(None) => return forget(&self.core, terminal),
            Err(error) => {
                tracing::warn!(%error, terminal, "a conversation is not known");
                return;
            }
        };
        let owner = self
            .core
            .call("doc.get", json!({"name": document}))
            .map(|doc| doc["value"]["owner"]["pid"].clone())
            .unwrap_or_default();
        // Core forgets the command when this process ends.
        if owner.is_u64() {
            params["pid"] = owner;
        }
        let mut given = self.core.call("terminal.resume", params.clone());
        if given
            .as_ref()
            .is_err_and(|error| error.kind == "invalid_params")
        {
            params["pid"] = Value::Null;
            given = self.core.call("terminal.resume", params);
        }
        if let Err(error) = given {
            tracing::info!(%error, terminal, "core keeps no command to resume");
        }
    }
}

impl Viewer for Agents {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        for line in bytes.split(|byte| *byte == b'\n') {
            let Ok(message) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let event = &message["params"];
            if message["method"] == "missed" {
                self.give_all(&event["docs"]);
            } else if event["type"] == "doc" {
                self.give(event["data"]["name"].as_str().unwrap_or_default());
            }
        }
        Vec::new()
    }

    fn reopened(&mut self, answer: &Value) {
        self.give_all(&answer["docs"]);
    }
}
