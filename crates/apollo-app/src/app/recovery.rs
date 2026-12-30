//! Core brings back a terminal whose program was lost, in its last folder. Here it learns with
//! what: the shell of this config, or the conversation of the agent that runs there. A window
//! shows what comes back, and starts what core leaves to it.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::on_core::{Documents, Lines};
use super::App;
use crate::agent_resume::options;
use crate::core::{Core, CoreError, Viewer};
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::place::place;
use crate::shared::conversation::{self, decide, without_options, Candidate, Conversation, PREFIX};
use crate::shared::sync::{SetError, Store};
use crate::terminal::TerminalId;

const NO_FOLDER: &str =
    "Saved directory is unavailable. Restore the directory and restart this session.";
/// How long core may take to start one program.
const START: Duration = Duration::from_secs(40);
/// How long to try again when core is busy, or another process brings the terminal back.
const PATIENCE: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_millis(100);
const LONGEST_KEY: usize = 256;
/// When the first message of a conversation is surely in its file, after its agent began to work.
const WRITTEN: Duration = Duration::from_secs(2);

pub(super) struct Recovery {
    /// Terminals to look at.
    queue: Vec<TerminalId>,
    /// One is being looked at.
    busy: Option<TerminalId>,
    /// Terminals that lost their program, until they have one again.
    lost: HashSet<TerminalId>,
    agents: Option<Agents>,
    /// Whether agents go on with their conversation. The thread that gives core their commands
    /// reads it too.
    resumes: Arc<AtomicBool>,
}

/// What came of a terminal that lost its program.
#[derive(Debug)]
pub(crate) enum Outcome {
    /// It has a program, from this process or another one.
    Runs,
    /// Core starts one in a moment, and tells it.
    Later,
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
    /// The same with the login shell said in full: without a program, core starts the last
    /// command that it was given for this terminal.
    clean_shell: Vec<String>,
    env: HashMap<String, String>,
    resumes: bool,
    /// A command waits for the program.
    now: bool,
}

impl Recovery {
    pub(super) fn new(resumes: bool) -> Self {
        Self {
            queue: Vec::new(),
            busy: None,
            lost: HashSet::new(),
            agents: None,
            resumes: Arc::new(AtomicBool::new(resumes)),
        }
    }
}

pub(super) fn about_conversations() -> Value {
    json!({"docs": [format!("{PREFIX}*")]})
}

impl App {
    /// Follows what the agents say about their conversations.
    pub(super) fn follow_conversations(&mut self, core: &Arc<Core>) -> std::io::Result<()> {
        if crate::engine::role() == Some(Role::Command) {
            return Ok(());
        }
        let Some(resumes) = self.recovery().map(|recovery| recovery.resumes.clone()) else {
            return Ok(());
        };
        let shell = self.pane_shell();
        let agents = Agents {
            core: core.clone(),
            clean_shell: self.clean_shell(),
            shell,
            resumes,
            given: Arc::default(),
            empty: Arc::default(),
            lines: Lines::default(),
        };
        let first = agents.clone();
        if let Some(recovery) = self.recovery() {
            recovery.agents = Some(agents.clone());
        }
        let (answer, _) = core.open(
            "events.subscribe",
            about_conversations(),
            |_, _| Box::new(agents),
        )?;
        crate::thread_spawn::spawn_named("apollo-agent-commands", move || {
            first.give_all(&answer["docs"]);
        })
        .map(drop)
    }

    pub(super) fn set_resumes_agents(&mut self, resumes: bool) {
        let Some(recovery) = self.recovery() else {
            return;
        };
        if recovery.resumes.swap(resumes, Ordering::Relaxed) == resumes {
            return;
        }
        // Core has to know it for the agents that run.
        let Some(agents) = recovery.agents.clone() else {
            return;
        };
        let started = crate::thread_spawn::spawn_named("apollo-agent-commands", move || {
            let known = agents.core.call("doc.list", json!({"prefix": PREFIX}));
            agents.give_all(&known.unwrap_or_default()["docs"]);
        });
        if let Err(error) = started {
            tracing::error!(
                "cannot start a thread to tell core about agents: {}",
                crate::logging::known(&error)
            );
        }
    }

    /// The shell of a pane with every word, for core.
    pub(super) fn clean_shell(&self) -> Vec<String> {
        self.pane_shell()
            .unwrap_or_else(|| crate::pane::login_shell_argv(&self.state.default_shell))
    }

    /// What a pane runs without a command; `None` for the login shell, and when there is none.
    pub(super) fn pane_shell(&self) -> Option<Vec<String>> {
        let config =
            crate::pane::PaneShellConfig::new(&self.state.default_shell, self.state.shell_mode);
        crate::pane::shell_argv(config).unwrap_or_else(|error| {
            crate::logging::failing!(
                "shell",
                "the shell of the settings can't be used: {}",
                crate::logging::known(&error)
            );
            None
        })
    }

    /// This terminal has no program, or got another one.
    pub(super) fn terminal_lost(&mut self, terminal: TerminalId) {
        // A command leaves this to a window, which stays to see the end of it.
        if crate::engine::role() != Some(Role::Window) {
            return;
        }
        let Some(recovery) = self.recovery() else {
            return;
        };
        recovery.lost.insert(terminal.clone());
        // Also when it is being looked at: that can have been too early.
        if !recovery.queue.contains(&terminal) {
            recovery.queue.push(terminal);
        }
        self.recover_next();
    }

    fn recover_next(&mut self) {
        let shown = self.terminals_in_front();
        let Some(recovery) = self.recovery().filter(|recovery| recovery.busy.is_none()) else {
            return;
        };
        // What a person looks at comes first.
        let at = recovery
            .queue
            .iter()
            .position(|terminal| shown.contains(terminal))
            .unwrap_or(0);
        if at >= recovery.queue.len() {
            return;
        }
        let terminal = recovery.queue.remove(at);
        let Some(start) = self.start_of(&terminal, false) else {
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
            tracing::error!(
                "cannot start a thread to bring a terminal back: {}",
                crate::logging::known(&error)
            );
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
            clean_shell: self.clean_shell(),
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
        if let (Some(recovery), Outcome::Runs | Outcome::Gone) = (self.recovery(), &outcome) {
            recovery.lost.remove(terminal);
        }
        let Some(pane_id) = crate::shared::apply::pane_of_terminal(&self.state, terminal) else {
            return;
        };
        let Some(state) = self.state.terminals.get_mut(terminal) else {
            return;
        };
        match outcome {
            Outcome::Later => {}
            Outcome::Runs => {
                if state.restore_error.take().is_some() {
                    state.revision = state.revision.saturating_add(1);
                }
                self.terminal_runtimes.remove(terminal);
                self.follow_at_once(terminal);
                self.show_terminal(terminal, pane_id);
            }
            Outcome::Waits(reason) => {
                state.restore_error = Some(reason);
                state.revision = state.revision.saturating_add(1);
                self.terminal_runtimes.remove(terminal);
            }
            Outcome::Gone => {
                if let Err(error) = self.repair_layout() {
                    crate::logging::failing!(
                        "layout",
                        "a pane without a terminal stays: {}",
                        crate::logging::known(&error)
                    );
                }
            }
        }
    }

    /// Core told something about a terminal.
    pub(super) fn follow_program(&mut self, terminal: &TerminalId, kind: &str) {
        if matches!(kind, "created" | "restarted" | "foreground") {
            self.follow_folder(terminal);
        }
        if matches!(kind, "status" | "turn") {
            if let Some(agents) = self.recovery().and_then(|recovery| recovery.agents.as_ref()) {
                agents.look_for_message(terminal);
            }
        }
        // It has a program again, or core says what it waits for.
        let lost = self
            .recovery()
            .is_some_and(|recovery| recovery.lost.contains(terminal));
        let shown = self.terminal_runtimes.get(terminal).is_some();
        if lost && matches!(kind, "restarted" | "waiting" | "foreground")
            || !shown && kind == "restarted"
        {
            self.terminal_lost(terminal.clone());
        }
    }

    pub(super) fn follow_folders(&mut self) {
        let terminals: Vec<TerminalId> = self.state.terminals.keys().cloned().collect();
        for terminal in terminals {
            self.follow_folder(&terminal);
        }
    }

    /// Keeps the folder of a terminal for the next time it is brought back.
    fn follow_folder(&mut self, terminal: &TerminalId) {
        let record = self.on_core.as_ref().and_then(|on| on.agents.record(terminal.as_str()));
        if let (Some(record), Some(runtime)) = (record, self.terminal_runtimes.get(terminal)) {
            runtime.take_folders(record);
        }
        if crate::engine::role() == Some(Role::Command) {
            return;
        }
        // Only its own program says where it is, usually a shell: others come and go.
        let cwd = self.on_core.as_ref().and_then(|on| {
            let record = on.agents.record(terminal.as_str())?;
            let front = record.front.as_ref()?;
            (Some(front.pid) == record.pid && !front.cwd.is_empty()).then(|| front.cwd.clone())
        });
        let (Some(cwd), Some(state)) = (cwd, self.state.terminals.get_mut(terminal)) else {
            return;
        };
        let cwd = std::path::PathBuf::from(cwd);
        // The shell may have told the same folder by another path.
        if state.cwd != cwd && place().real_path(&state.cwd) != cwd {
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

/// Looks at a terminal without a program. Core starts most of them by itself, but not one that
/// `terminal.park` made wait.
fn bring_back(core: &Arc<Core>, start: &Start) -> Outcome {
    let until = Instant::now() + PATIENCE;
    loop {
        let record = match core.call("terminal.get", json!({"terminal": start.terminal})) {
            Ok(record) => record,
            Err(error) if error.kind == "not_found" => return Outcome::Gone,
            Err(_) if Instant::now() < until => {
                std::thread::sleep(PAUSE);
                continue;
            }
            Err(_) => return Outcome::Later,
        };
        if record["pid"].is_u64() {
            return Outcome::Runs;
        }
        if record["state"] == "finished" {
            return Outcome::Gone;
        }
        if record["missing_folder"].is_string() {
            return Outcome::Waits(NO_FOLDER.to_owned());
        }
        if record["waiting"] == true {
            return recover_parked(core, start);
        }
        if !start.now || Instant::now() >= until {
            return Outcome::Later;
        }
        std::thread::sleep(PAUSE);
    }
}

fn recover_parked(core: &Arc<Core>, start: &Start) -> Outcome {
    let conversation = if start.resumes {
        agree_patiently(core, &start.terminal, &start.clean_shell)
    } else {
        None
    };
    let mut params = json!({"terminal": start.terminal, "cwd": start.cwd, "env": start.env});
    match conversation {
        Some(conversation) => {
            let given = core.call(
                "terminal.resume",
                resume_params(&start.terminal, &conversation, start.shell.as_deref()),
            );
            match given {
                Ok(_) => params["screen"] = json!(false),
                Err(error) => {
                    crate::logging::core_failed!(
                        error,
                        "the agent of {} is not resumed",
                        crate::logging::terminal(&start.terminal)
                    );
                    params["argv"] = json!(start.clean_shell);
                }
            }
        }
        None => {
            // Core may still know the command of a conversation that another terminal has now.
            give_shell(core, &start.terminal, &start.clean_shell);
            params["argv"] = json!(start.clean_shell);
        }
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

fn has_program(core: &Core, terminal: &str) -> bool {
    core.call("terminal.get", json!({"terminal": terminal}))
        .is_ok_and(|record| record["pid"].is_u64())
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
            "refused" if has_program(core, params["terminal"].as_str().unwrap_or_default()) => {
                return Ok(());
            }
            "refused" | "unavailable" | "lost" | "timeout" => true,
            _ => error.data["started"] == "unknown",
        };
        if !again || Instant::now() >= until {
            return Err(error);
        }
        std::thread::sleep(PAUSE);
    }
}

/// The conversation that this terminal goes on with, if no other one has it.
/// `shell` is what the others get.
fn agree(
    core: &Arc<Core>,
    terminal: &str,
    shell: &[String],
) -> Result<Option<Conversation>, String> {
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
                runs: record["pid"].is_u64(),
                cwd: record["cwd"].as_str().unwrap_or_default().to_owned(),
            })
        })
        .filter(|candidate| {
            let name = crate::shared::conversation::document(&candidate.terminal);
            with_document.contains(&name.as_str())
        })
        .collect();
    let decision = decide(&Documents::new(core.clone()), terminal, &candidates)?;
    for lost in &decision.lost {
        give_shell(core, lost, shell);
    }
    let mut keeps = decision.keeps;
    // In another folder it can have messages, and a new one there would have other rights.
    if let Some(conversation) = keeps.as_mut().filter(|keeps| keeps.folder) {
        let plan = &mut conversation.plan;
        if !place().is_here() {
            conversation.empty = options::leave_out_empty(plan, &place().facts().home, has_message_there);
        } else if let Some(home) = std::env::home_dir() {
            conversation.empty = options::leave_out_empty(plan, &home, options::has_message);
        }
    }
    Ok(keeps)
}

/// Whether a conversation of Claude Code has a message of the person, on another machine. `None`:
/// it can't be read.
fn has_message_there(folder: &std::path::Path, id: &str) -> Option<bool> {
    // Whatever can't be looked into ends it: the message can be there.
    const LOOK: &str = r#"
        ls "$1/projects" >/dev/null 2>&1 || exit 1
        for project in "$1"/projects/*/; do
            [ -d "$project" ] || continue
            [ -x "$project" ] || exit 1
            file=$project$2.jsonl
            [ -e "$file" ] || continue
            [ -f "$file" ] || exit 1
            grep -Eq '"type": ?"user"' "$file" 2>/dev/null
            case $? in 0) echo yes; exit;; 1) ;; *) exit 1;; esac
        done
        echo no"#;
    if place().facts().is_windows() {
        return None;
    }
    let folder = folder.to_string_lossy();
    let ended = place().run(&crate::place::Run {
        argv: &["/bin/sh", "-c", LOOK, "sh", &folder, id],
        limit: Duration::from_secs(20),
        ..Default::default()
    });
    let ended = ended.ok().filter(crate::place::Ended::succeeded)?;
    Some(ended.text() == "yes")
}

/// Notes with what options the agent of a document was started, as long as it runs: nobody can
/// tell later.
fn note_options(core: &Arc<Core>, terminal: &str, document: &str) -> Result<(), String> {
    let store = Documents::new(core.clone());
    let (mut value, version) = store.get(document)?;
    let Some((agent, pid, started_ms)) = without_options(&value) else {
        return Ok(());
    };
    let processes = core
        .call("terminal.processes", json!({"terminal": terminal}))
        .map_err(|error| error.to_string())?;
    let processes: Vec<(u64, bool, Vec<String>)> = processes["processes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|process| {
            let known = process["pid"] == pid && process["started_ms"] == started_ms;
            let argv = serde_json::from_value(process["argv"].clone()).ok()?;
            Some((process["pid"].as_u64()?, known, argv))
        })
        .collect();
    let Some(known) = processes.iter().find(|(_, known, _)| *known) else {
        return Err("its process can't be read".into());
    };
    // The one that is known can be a launcher, such as `npx claude`: then its child tells more.
    let mut agents = processes
        .iter()
        .filter(|(_, _, argv)| options::runs(agent, argv));
    let one = agents.next().filter(|_| agents.next().is_none());
    let runs = options::runs(agent, &known.2);
    let (pid, _, argv) = if runs { known } else { one.unwrap_or(known) };
    let folder = options::folder_variable(agent)
        .zip(u32::try_from(*pid).ok())
        .and_then(|(name, pid)| place().process_variable(pid, name, argv));
    let start = options::start_again(agent, argv, folder.as_deref());
    conversation::note_options(&mut value, start, folder.is_some());
    match store.set(document, value, version, &[]) {
        // Who wrote meanwhile brings the document here again.
        Ok(_) | Err(SetError::Conflict) => Ok(()),
        Err(SetError::Failed(why)) => Err(why),
    }
}

/// The same, also when core goes away meanwhile: without an answer the conversation would be lost.
fn agree_patiently(core: &Arc<Core>, terminal: &str, shell: &[String]) -> Option<Conversation> {
    let until = Instant::now() + PATIENCE;
    loop {
        match agree(core, terminal, shell) {
            Ok(conversation) => return conversation,
            Err(_) if Instant::now() >= until => {
                tracing::debug!(
                    "the conversation of {} is not known",
                    crate::logging::terminal(terminal)
                );
                return None;
            }
            Err(_) => std::thread::sleep(PAUSE),
        }
    }
}

/// Tells core to start this shell when the terminal is lost.
fn give_shell(core: &Core, terminal: &str, shell: &[String]) {
    let params = json!({"terminal": terminal, "argv": shell, "how": "direct"});
    if let Err(error) = core.call("terminal.resume", params) {
        tracing::debug!(
            "core keeps the old command to resume {}: {}",
            crate::logging::terminal(terminal),
            crate::logging::known(&error)
        );
    }
}

/// The parameters of `terminal.resume` for a conversation. With a shell of the config, that one
/// runs the agent and stays when it ends; else the login shell does.
fn resume_params(terminal: &str, conversation: &Conversation, shell: Option<&[String]>) -> Value {
    let argv = &conversation.plan.argv;
    // Core gives one terminal at most a command with this key, whoever asks.
    let key = conversation
        .session
        .as_ref()
        .map(|session| format!("{}/{}", session.agent, session.session_ref.value))
        .filter(|key| key.len() <= LONGEST_KEY);
    match shell.filter(|_| !place().facts().is_windows()) {
        Some(shell) => {
            let quoted = super::agent_resume::shell_command_from_argv;
            // Without the trap, zsh and newer bash give up the whole line when Ctrl+C ends the
            // agent. A program that they start doesn't inherit it.
            let line = format!(
                "trap : INT; {}; exec {}",
                quoted(argv).unwrap_or_default(),
                quoted(shell).unwrap_or_default()
            );
            let argv: Vec<&str> = shell
                .iter()
                .map(String::as_str)
                .chain(["-i", "-c", line.as_str()])
                .collect();
            json!({"terminal": terminal, "argv": argv, "how": "direct", "key": key})
        }
        None => json!({"terminal": terminal, "argv": argv, "how": "shell", "key": key}),
    }
}

/// Gives core the command of each conversation, so that it is known also when nothing of Apollo
/// runs.
#[derive(Clone)]
struct Agents {
    core: Arc<Core>,
    shell: Option<Vec<String>>,
    clean_shell: Vec<String>,
    resumes: Arc<AtomicBool>,
    /// The terminals that got a command from here. Another command is the program's own.
    given: Arc<Mutex<HashSet<String>>>,
    /// The terminals whose command begins another conversation: theirs had no message yet.
    empty: Arc<Mutex<HashSet<String>>>,
    lines: Lines,
}

impl Agents {
    fn give_all(&self, docs: &Value) {
        for doc in docs.as_array().into_iter().flatten() {
            self.give(doc["name"].as_str().unwrap_or_default());
        }
    }

    /// The first message changes no document. But its agent works, and core tells that.
    fn look_for_message(&self, terminal: &TerminalId) {
        if !self.empty().remove(terminal.as_str()) {
            return;
        }
        let agents = self.clone();
        let terminal = terminal.to_string();
        let started = crate::thread_spawn::spawn_named("apollo-first-message", move || {
            let document = conversation::document(&terminal);
            agents.give(&document);
            std::thread::sleep(WRITTEN);
            if agents.empty().contains(&terminal) {
                agents.give(&document);
            }
        });
        if let Err(error) = started {
            tracing::error!(
                "cannot start a thread to look for a message: {}",
                crate::logging::known(&error)
            );
        }
    }

    fn give(&self, document: &str) {
        // The part of the name is the id itself for every id that core gives.
        let Some(terminal) = document.strip_prefix(PREFIX) else {
            return;
        };
        let conversation = if self.resumes.load(Ordering::Relaxed) {
            if note_options(&self.core, terminal, document).is_err() {
                tracing::debug!(
                    "the options of the agent in {} are not known",
                    crate::logging::terminal(terminal)
                );
            }
            agree(&self.core, terminal, &self.clean_shell)
        } else {
            // Whoever ran here before may have given the command of an agent.
            self.given().insert(terminal.to_owned());
            Ok(None)
        };
        let (mut params, empty) = match conversation {
            Ok(Some(conversation)) => (
                resume_params(terminal, &conversation, self.shell.as_deref()),
                conversation.empty,
            ),
            Ok(None) => {
                if self.given().remove(terminal) {
                    give_shell(&self.core, terminal, &self.clean_shell);
                }
                return;
            }
            Err(_) => {
                tracing::debug!(
                    "the conversation of {} is not known",
                    crate::logging::terminal(terminal)
                );
                return;
            }
        };
        let store = Documents::new(self.core.clone());
        let (mut value, version) = store.get(document).unwrap_or_default();
        // Core forgets the command when this process ends.
        let owner = &value["owner"]["pid"];
        if owner.is_u64() {
            params["pid"] = owner.clone();
        } else if self.is_from_before(terminal, &value["ended"]["owner"]) {
            give_shell(&self.core, terminal, &self.clean_shell);
            if let Some(ended) = value["ended"].as_object_mut() {
                ended.retain(|field, _| !["session", "resume", "owner"].contains(&field.as_str()));
            }
            // Who wrote meanwhile brings the document here again.
            if let Err(SetError::Failed(_)) = store.set(document, value, version, &[]) {
                tracing::debug!(
                    "{} keeps the conversation of an agent that ended",
                    crate::logging::terminal(terminal)
                );
            }
            return;
        }
        let mut given = self.core.call("terminal.resume", params.clone());
        if given
            .as_ref()
            .is_err_and(|error| error.kind == "invalid_params")
        {
            if has_program(&self.core, terminal) {
                // The agent ended, or core started it again and its hook tells about it in a
                // moment. Until then, what core knows is right.
                self.given().insert(terminal.to_owned());
                return;
            }
            params["pid"] = Value::Null;
            given = self.core.call("terminal.resume", params);
        }
        match given {
            Ok(_) => {
                self.given().insert(terminal.to_owned());
                if empty {
                    self.empty().insert(terminal.to_owned());
                } else {
                    self.empty().remove(terminal);
                }
            }
            Err(error) => {
                tracing::debug!(
                    "core has no command to resume {}: {}",
                    crate::logging::terminal(terminal),
                    crate::logging::known(&error)
                );
                // An earlier one must not come instead.
                give_shell(&self.core, terminal, &self.clean_shell);
            }
        }
    }

    /// Whether an agent ran before the program that the terminal has now. Nobody saw how that one
    /// went on, so it doesn't come back in place of what runs there.
    fn is_from_before(&self, terminal: &str, owner: &Value) -> bool {
        let Some(agent) = owner["started_ms"].as_u64() else {
            return false;
        };
        let ask = |method| self.core.call(method, json!({"terminal": terminal})).ok();
        let program = ask("terminal.get").map(|record| record["pid"].clone());
        let Some(program) = program.filter(Value::is_u64) else {
            return false;
        };
        ask("terminal.processes").is_some_and(|known| {
            known["processes"].as_array().into_iter().flatten().any(|process| {
                process["pid"] == program
                    && process["started_ms"].as_u64().is_some_and(|started| started > agent)
            })
        })
    }

    fn given(&self) -> MutexGuard<'_, HashSet<String>> {
        self.given.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn empty(&self) -> MutexGuard<'_, HashSet<String>> {
        self.empty.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Viewer for Agents {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        for message in self.lines.feed(bytes) {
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
        self.lines = Lines::default();
        self.give_all(&answer["docs"]);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::place::there_tests::Machine;

    #[test]
    fn a_conversation_there_is_empty_only_when_all_can_be_read() {
        let Some(machine) = Machine::work_there("empty") else {
            return;
        };
        let folder = machine.root.join("h/it's .claude");
        let has_message = |id: &str| has_message_there(&folder, id);
        assert_eq!(has_message("one"), None, "there is no such folder");
        let projects = folder.join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        assert_eq!(has_message("one"), Some(false));
        for (project, id, kind) in [("a", "one", "summary"), ("b", "two", "user")] {
            std::fs::create_dir(projects.join(project)).unwrap();
            let file = projects.join(project).join(format!("{id}.jsonl"));
            std::fs::write(file, format!("{{\"type\":\"{kind}\"}}\n")).unwrap();
        }
        assert_eq!((has_message("one"), has_message("two")), (Some(false), Some(true)));

        let allow = |path: &std::path::Path, mode| {
            std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
        };
        for path in [projects.join("a/one.jsonl"), projects.join("b"), projects] {
            let before = std::fs::metadata(&path).unwrap().permissions().mode();
            allow(&path, 0);
            let seen = has_message("one");
            allow(&path, before);
            assert_eq!(seen, None, "{path:?}");
        }
    }
}
