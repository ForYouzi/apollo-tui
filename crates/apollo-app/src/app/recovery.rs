//! Core brings back a terminal whose program was lost, in its last folder. Here it learns with
//! what: the shell of this config, or the conversation of the agent that runs there. A window
//! shows what comes back, and starts what core leaves to it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::App;
use crate::core::{Core, CoreError};
use crate::detect::processes::Processes;
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::place::place;
use crate::shared::conversation::{self, Candidate, Held};
use crate::terminal::TerminalId;

const NO_FOLDER: &str =
    "Saved directory is unavailable. Restore the directory and restart this session.";
/// How long core may take to start one program.
const START: Duration = Duration::from_secs(40);
/// How long to try again when core is busy, or another process brings the terminal back.
const PATIENCE: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_millis(100);
/// When everything about a change is there: the first message of a conversation is in its file, the
/// hook gave core its command, and core has forgotten the one of an agent that ended.
const SETTLED: Duration = Duration::from_secs(3);

pub(super) struct Recovery {
    /// Terminals to look at.
    queue: Vec<TerminalId>,
    /// One is being looked at.
    busy: Option<TerminalId>,
    /// Terminals that lost their program, until they have one again.
    lost: HashSet<TerminalId>,
    /// Hears what happens to the agents, and gives core their commands.
    agents: Option<Sender<News>>,
    /// Whether agents go on with their conversation.
    resumes: bool,
}

/// What the thread that gives core the commands of the agents looks at next.
enum News {
    All,
    /// The labels of a terminal changed.
    Labels(TerminalId),
    /// Its agent works, or its turn ended.
    Works(TerminalId),
    /// Another program is in front.
    Front(TerminalId),
    /// The setting changed.
    Resumes(bool),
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
            resumes,
        }
    }
}

impl App {
    /// Tells core from now on how each agent starts again, so that it is known also when nothing
    /// of Apollo runs.
    pub(super) fn follow_conversations(&mut self, core: &Arc<Core>) -> std::io::Result<()> {
        if crate::engine::role() == Some(Role::Command) {
            return Ok(());
        }
        let Some(resumes) = self.recovery().map(|recovery| recovery.resumes) else {
            return Ok(());
        };
        let (tell, news) = std::sync::mpsc::channel();
        let agents = Agents {
            core: core.clone(),
            shell: self.pane_shell(),
            clean_shell: self.clean_shell(),
            resumes,
            given: HashSet::new(),
            empty: HashSet::new(),
            looks: BTreeSet::new(),
        };
        crate::thread_spawn::spawn_named("apollo-agent-commands", move || agents.follow(&news))?;
        if let Some(recovery) = self.recovery() {
            recovery.agents = Some(tell);
        }
        self.tell_agents(News::All);
        Ok(())
    }

    fn tell_agents(&mut self, news: News) {
        if let Some(agents) = self
            .recovery()
            .and_then(|recovery| recovery.agents.as_ref())
        {
            let _ = agents.send(news);
        }
    }

    /// Core told about all its terminals anew.
    pub(super) fn follow_all_conversations(&mut self) {
        self.tell_agents(News::All);
    }

    pub(super) fn set_resumes_agents(&mut self, resumes: bool) {
        let Some(recovery) = self.recovery() else {
            return;
        };
        if std::mem::replace(&mut recovery.resumes, resumes) != resumes {
            // Core has to know it for the agents that run.
            self.tell_agents(News::Resumes(resumes));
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
            resumes: self.recovery()?.resumes,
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
        match kind {
            "labels" => self.tell_agents(News::Labels(terminal.clone())),
            "status" | "turn" => self.tell_agents(News::Works(terminal.clone())),
            "foreground" => self.tell_agents(News::Front(terminal.clone())),
            _ => {}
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
        let record = self
            .on_core
            .as_ref()
            .and_then(|on| on.agents.record(terminal.as_str()));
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
    let mut params = json!({"terminal": start.terminal, "cwd": start.cwd, "env": start.env});
    let goes_on = if start.resumes {
        agree_patiently(core, &start.terminal)
    } else {
        GoesOn::WithShell
    };
    let command = match &goes_on {
        GoesOn::AsCoreKnows => None,
        GoesOn::With(held) => resume_params(&start.terminal, held, start.shell.as_deref()),
        GoesOn::WithShell => {
            // Core may still know the command of an agent for the next time.
            give_shell(core, &start.terminal, &start.clean_shell);
            params["argv"] = json!(start.clean_shell);
            None
        }
    };
    if let Some(command) = command {
        match core.call("terminal.resume", command) {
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

/// The live terminals of this core: address, record and what each one says about its agent.
fn conversations(core: &Core) -> Result<Vec<(String, Value, Option<Held>)>, CoreError> {
    let mut list = core.call("terminal.list", json!({}))?;
    let Value::Array(records) = list["terminals"].take() else {
        return Ok(Vec::new());
    };
    Ok(records
        .into_iter()
        .filter(|record| record["state"] == "live")
        .filter_map(|record| {
            let terminal = crate::shared::records::address(&record["address"])?;
            let labels = serde_json::from_value(record["labels"].clone()).unwrap_or_default();
            let held = conversation::held(&labels, record["cwd"].as_str().unwrap_or_default());
            Some((terminal, record, held))
        })
        .collect())
}

fn processes(core: &Core, terminal: &str) -> Result<Processes, CoreError> {
    core.call("terminal.processes", json!({"terminal": terminal}))
        .map(|answer| Processes::read(&answer))
}

/// The terminals that have this conversation. A label of an agent that ended says nothing any
/// more, unless the terminal lost its program with it.
fn who_has(
    core: &Core,
    all: &[(String, Value, Option<Held>)],
    key: &str,
) -> Result<Vec<Candidate>, CoreError> {
    let mut having = Vec::new();
    for (terminal, record, held) in all {
        let Some(held) = held.as_ref().filter(|held| held.key == key) else {
            continue;
        };
        let runs = record["pid"].is_u64();
        if runs && !processes(core, terminal)?.lives(held.pid) {
            continue;
        }
        having.push(Candidate {
            terminal: terminal.clone(),
            runs,
            held: held.clone(),
        });
    }
    Ok(having)
}

/// What a terminal without a program goes on with.
enum GoesOn {
    /// Core got the command when its program ran, and knows whether its agent ended since.
    AsCoreKnows,
    /// Nobody could tell core: an import made it.
    With(Held),
    WithShell,
}

fn agree(core: &Core, terminal: &str) -> Result<GoesOn, CoreError> {
    let all = conversations(core)?;
    let held = all.iter().find(|(one, ..)| one == terminal);
    let Some(held) = held
        .and_then(|(.., held)| held.as_ref())
        .filter(|held| held.pid == conversation::NOBODY.pid)
    else {
        return Ok(GoesOn::AsCoreKnows);
    };
    let having = who_has(core, &all, &held.key)?;
    let keeps = conversation::keeper(&having).is_some_and(|keeper| keeper.terminal == terminal);
    Ok(if keeps && held.argv.is_some() {
        GoesOn::With(begin_anew_when_empty(held.clone()).0)
    } else {
        GoesOn::WithShell
    })
}

/// Takes the conversation out of the command when it has no message yet, and says whether it did.
fn begin_anew_when_empty(mut held: Held) -> (Held, bool) {
    let empty = if !place().is_here() {
        conversation::leave_out_empty(&mut held, &place().facts().home, has_message_there)
    } else if let Some(home) = std::env::home_dir() {
        conversation::leave_out_empty(&mut held, &home, conversation::has_message)
    } else {
        false
    };
    (held, empty)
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

/// The same, also when core goes away meanwhile: without an answer the conversation would be lost.
fn agree_patiently(core: &Core, terminal: &str) -> GoesOn {
    let until = Instant::now() + PATIENCE;
    loop {
        match agree(core, terminal) {
            Ok(goes_on) => return goes_on,
            Err(_) if Instant::now() >= until => {
                tracing::debug!(
                    "the conversation of {} is not known",
                    crate::logging::terminal(terminal)
                );
                return GoesOn::AsCoreKnows;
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
/// runs the agent and stays when it ends; else the login shell does. `None`: it can't come back.
fn resume_params(terminal: &str, held: &Held, shell: Option<&[String]>) -> Option<Value> {
    let argv = held.argv.as_ref()?;
    // Core gives one terminal at most a command with this key, whoever asks.
    let key = &held.key;
    Some(match shell.filter(|_| !place().facts().is_windows()) {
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
    })
}

/// Gives core the command of each conversation. The hook of an agent does the same, but knows no
/// shell of the config, and not every agent has one.
struct Agents {
    core: Arc<Core>,
    shell: Option<Vec<String>>,
    clean_shell: Vec<String>,
    resumes: bool,
    /// The terminals that got the command of an agent from here.
    given: HashSet<String>,
    /// The terminals whose command begins another conversation: theirs had no message yet.
    empty: HashSet<String>,
    /// When to look at which terminal. The flag says that everything has settled by then.
    looks: BTreeSet<(Instant, String, bool)>,
}

impl Agents {
    fn follow(mut self, news: &Receiver<News>) {
        loop {
            let next = self.looks.first().map(|(at, ..)| *at);
            let heard = match next {
                Some(at) => news.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => news.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match heard {
                Ok(news) => self.hear(news),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some((_, terminal, settled)) = self.looks.pop_first() {
                        self.look(&terminal, settled);
                    }
                }
            }
        }
    }

    fn hear(&mut self, news: News) {
        match news {
            News::All => self.look_at_all(),
            News::Resumes(resumes) => {
                self.resumes = resumes;
                self.look_at_all();
            }
            // Its hook gives core the command too, without the shell of the config.
            News::Labels(terminal) => {
                self.look_now(terminal.as_str());
                self.look_later(terminal.as_str());
            }
            // The first message changes no label. But its agent works.
            News::Works(terminal) if self.empty.contains(terminal.as_str()) => {
                self.look_now(terminal.as_str());
                self.look_later(terminal.as_str());
            }
            // Its agent may be over.
            News::Front(terminal) if self.given.contains(terminal.as_str()) => {
                self.look_later(terminal.as_str());
            }
            News::Works(_) | News::Front(_) => {}
        }
    }

    fn look_now(&mut self, terminal: &str) {
        self.looks
            .retain(|(_, known, settled)| known != terminal || *settled);
        self.looks
            .insert((Instant::now(), terminal.to_owned(), false));
    }

    fn look_later(&mut self, terminal: &str) {
        self.looks
            .retain(|(_, known, settled)| known != terminal || !*settled);
        self.looks
            .insert((Instant::now() + SETTLED, terminal.to_owned(), true));
    }

    fn look_at_all(&mut self) {
        // When core is away, its connection comes back with all terminals.
        for (terminal, _, held) in conversations(&self.core).unwrap_or_default() {
            if held.is_some() {
                self.look_now(&terminal);
            }
        }
    }

    fn look(&mut self, terminal: &str, settled: bool) {
        if let Err(error) = self.give(terminal, settled) {
            tracing::debug!(
                "core may not know how to resume {}: {}",
                crate::logging::terminal(terminal),
                crate::logging::known(&error)
            );
        }
    }

    fn give(&mut self, terminal: &str, settled: bool) -> Result<(), CoreError> {
        let all = conversations(&self.core)?;
        let Some((_, record, held)) = all.iter().find(|(one, ..)| one == terminal) else {
            self.given.remove(terminal);
            self.empty.remove(terminal);
            return Ok(());
        };
        if !record["pid"].is_u64() {
            // Core brings it back with what it knows. That can be more than the labels say: whether
            // its agent ended before.
            return Ok(());
        }
        let Some(held) = held else {
            if self.given.contains(terminal) {
                self.give_shell(terminal);
            }
            return Ok(());
        };
        let known = processes(&self.core, terminal)?;
        if !known.lives(held.pid) {
            // The agent ended. Core forgets its command in a moment, but not when the computer
            // shuts down. One that runs now goes on with it, and its hook tells that soon.
            if !settled {
                self.look_later(terminal);
            } else if self.given.contains(terminal)
                && known.has_agent(&crate::detect::Here) == Some(false)
            {
                self.give_shell(terminal);
            }
            return Ok(());
        }
        if !self.resumes {
            self.give_shell(terminal);
            return Ok(());
        }
        let having = who_has(&self.core, &all, &held.key)?;
        let Some(keeper) = conversation::keeper(&having) else {
            return Ok(());
        };
        for other in &having {
            if other.terminal != keeper.terminal {
                self.give_shell(&other.terminal);
            }
        }
        self.give_command(keeper)
    }

    fn give_command(&mut self, keeper: &Candidate) -> Result<(), CoreError> {
        let terminal = keeper.terminal.as_str();
        let (held, empty) = begin_anew_when_empty(keeper.held.clone());
        let Some(mut params) = resume_params(terminal, &held, self.shell.as_deref()) else {
            self.give_shell(terminal);
            return Ok(());
        };
        // Core forgets the command when this process ends.
        params["pid"] = json!(held.pid);
        match self.core.call("terminal.resume", params) {
            Ok(_) => {
                self.given.insert(terminal.to_owned());
                if empty {
                    self.empty.insert(terminal.to_owned());
                } else {
                    self.empty.remove(terminal);
                }
            }
            Err(error) if error.kind == "invalid_params" && has_program(&self.core, terminal) => {
                // It ended meanwhile.
                self.look_later(terminal);
            }
            Err(error) => {
                // An earlier command must not come instead.
                self.give_shell(terminal);
                return Err(error);
            }
        }
        Ok(())
    }

    fn give_shell(&mut self, terminal: &str) {
        self.given.remove(terminal);
        self.empty.remove(terminal);
        give_shell(&self.core, terminal, &self.clean_shell);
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
        assert_eq!(
            (has_message("one"), has_message("two")),
            (Some(false), Some(true))
        );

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
