//! The agents that this computer can start: the shell of a new pane says what it finds.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

use super::api::responses::{encode_error, encode_success};
use super::App;
use crate::api::schema::{AgentLaunchParams, ResponseResult};
use crate::detect::{agent_label, interactive_agent_executable, parse_agent_label, Agent};
use crate::events::AppEvent;
use crate::protocol::endpoint::InstalledAgents;

/// An interactive shell reads all settings of the person first.
const SHELL_TIME: Duration = Duration::from_secs(15);
/// How long a new pane has until its shell waits for a command.
const READY: Duration = Duration::from_secs(15);
const READY_AGAIN: Duration = Duration::from_millis(100);
/// Around the answers: a shell can print a greeting as well.
const FOUND: &str = "apollo-has:";
const COMPLETE: &str = "apollo-check-complete";

/// The line with which a shell says which of `commands` it finds.
fn question(commands: &[&str], windows: bool) -> String {
    if windows {
        let list = commands
            .iter()
            .map(|command| format!("'{command}'"))
            .collect::<Vec<_>>();
        return format!(
            "foreach($c in @({})){{ if(Get-Command $c -ErrorAction SilentlyContinue)\
             {{ \"{FOUND}$c\" }} }}; \"{COMPLETE}\"",
            list.join(",")
        );
    }
    // Names of commands only: nothing to quote, also for fish.
    let checks = commands
        .iter()
        .map(|command| format!("command -v {command} >/dev/null 2>&1 && echo {FOUND}{command}; "));
    format!("{}echo; echo {COMPLETE}", checks.collect::<String>())
}

/// The commands that a shell named, or none when it did not get to the end.
fn answer(said: &str) -> Option<Vec<&str>> {
    let mut lines = said.lines().map(str::trim);
    lines.any(|line| line == COMPLETE).then(|| {
        let found = said.split(FOUND).skip(1);
        found
            .filter_map(|rest| rest.split_whitespace().next())
            .collect()
    })
}

/// Runs a command without the terminal of this window, and gives what it prints.
fn said_by(mut command: Command) -> Option<String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let (mut child, mut session) = crate::platform::spawn_separate_session(&mut command).ok()?;
    let mut output = child.stdout.take()?;
    let (done, printed) = std::sync::mpsc::channel();
    let read = crate::thread_spawn::spawn_named("apollo-installed-agents", move || {
        let mut bytes = Vec::new();
        let _ = output.read_to_end(&mut bytes);
        let _ = done.send(String::from_utf8_lossy(&bytes).into_owned());
    });
    let said = read
        .ok()
        .and_then(|_| printed.recv_timeout(SHELL_TIME).ok());
    session.kill(&mut child);
    let _ = child.wait();
    said
}

/// The agents that a shell with these words finds.
fn installed(shell: &[String]) -> Option<Vec<String>> {
    let commands: Vec<&str> = Agent::ALL
        .iter()
        .map(|agent| interactive_agent_executable(*agent))
        .collect();
    let line = question(&commands, cfg!(windows));
    let ask = |program: &str, options: &[String], run: &str| {
        let mut command = Command::new(program);
        command.args(options).args([run, &line]);
        said_by(command)
    };
    let (program, options) = shell.split_first()?;
    let run = if cfg!(windows) { "-Command" } else { "-ic" };
    let said = ask(program, options, run)
        .filter(|said| answer(said).is_some())
        // A shell of another kind can't read the question.
        .or_else(|| {
            (!cfg!(windows))
                .then(|| ask("/bin/sh", &[], "-c"))
                .flatten()
        })?;
    let found = answer(&said)?;
    let is_there = |agent: &Agent| found.contains(&interactive_agent_executable(*agent));
    let agents = Agent::ALL.into_iter().filter(is_there);
    Some(agents.map(|agent| agent_label(agent).to_owned()).collect())
}

impl App {
    /// Asks the shell which agents it finds. The windows get the answer with the next facts.
    pub(super) fn find_installed_agents(&mut self, id: String) -> String {
        if self.finds_agents {
            return encode_success(id, ResponseResult::Ok {});
        }
        let shell = self
            .pane_shell()
            .unwrap_or_else(|| crate::pane::login_shell_argv(&self.state.default_shell));
        let events = self.event_tx.clone();
        let started = crate::thread_spawn::spawn_named("apollo-installed-agents", move || {
            let found = installed(&shell).map_or(InstalledAgents::Unknown, InstalledAgents::Found);
            let _ = events.blocking_send(AppEvent::InstalledAgentsFound(found));
        });
        match started {
            Ok(_) => {
                self.finds_agents = true;
                encode_success(id, ResponseResult::Ok {})
            }
            Err(error) => encode_error(id, "agents_unknown", error.to_string()),
        }
    }

    pub(super) fn installed_agents_found(&mut self, found: InstalledAgents) {
        self.finds_agents = false;
        self.installed_agents = Some(found);
    }

    /// Starts an agent in a new pane, as soon as the shell there waits for a command.
    pub(super) fn launch_agent(&self, id: String, params: AgentLaunchParams) -> String {
        let not_found = |id| encode_error(id, "agent_pane_not_found", "that pane is gone");
        let Some(agent) = parse_agent_label(&params.kind) else {
            return encode_error(id, "unsupported_agent_kind", "no such agent");
        };
        let terminal = self
            .parse_pane_id(&params.pane_id)
            .and_then(|(ws_idx, pane_id)| {
                self.state
                    .workspaces
                    .get(ws_idx)?
                    .terminal_id(pane_id)
                    .cloned()
            });
        let (Some(core), Some(terminal)) = (self.core(), terminal) else {
            return not_found(id);
        };
        let argv = [interactive_agent_executable(agent).to_owned()];
        let started = crate::thread_spawn::spawn_named("apollo-agent-launch", move || {
            let about = json!({"terminal": terminal.as_str()});
            let Ok(record) = core.call("terminal.get", about) else {
                return;
            };
            let Some(shell) = record["pid"].as_u64().and_then(|pid| pid.try_into().ok()) else {
                return;
            };
            let until = Instant::now() + READY;
            let ready = loop {
                let list = super::agent_watch::processes(&core, terminal.as_str());
                let ready = list.and_then(|list| list.idle_shell(shell));
                if ready.is_some() || Instant::now() >= until {
                    break ready;
                }
                std::thread::sleep(READY_AGAIN);
            };
            let command = ready
                .and_then(|shell| crate::platform::interactive_shell_command(&argv, &shell))
                .unwrap_or_else(|| argv[0].clone());
            let typed = crate::core::type_steps(
                &core,
                terminal.as_str(),
                command.as_bytes(),
                b"\r",
                Duration::ZERO,
                json!({}),
            );
            if let Ok(Err(error)) = typed.recv() {
                crate::logging::failing!(
                    "agent launch",
                    "an agent was not started: {}",
                    crate::logging::known(&error)
                );
            }
        });
        match started {
            Ok(_) => encode_success(id, ResponseResult::Ok {}),
            Err(error) => encode_error(id, "agent_not_started", error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_answers_between_its_own_words() {
        let line = question(&["sh", "no-such-program-here"], false);
        let said = said_by({
            let mut command = Command::new("/bin/sh");
            command.args(["-c", &format!("echo welcome; {line}")]);
            command
        });
        if cfg!(unix) {
            assert_eq!(answer(&said.unwrap()), Some(vec!["sh"]));
        }
        assert_eq!(
            answer("welcome\napollo-has:sh\n"),
            None,
            "it did not get to the end"
        );
    }
}
