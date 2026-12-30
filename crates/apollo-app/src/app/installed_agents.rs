//! The agents that the machine of this process can start: the shell of a new pane says what it finds.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use apollo_agents::Os;
use serde_json::json;

use super::api::responses::{encode_error, encode_success};
use super::App;
use crate::api::schema::{AgentLaunchParams, ResponseResult};
use crate::core::Core;
use crate::detect::{agent_label, parse_agent_label, Agent};
use crate::events::AppEvent;
use crate::place::{place, Run, POWERSHELL};
use crate::protocol::endpoint::InstalledAgents;

/// An interactive shell reads all settings of the person first.
const SHELL_TIME: Duration = Duration::from_secs(15);
/// How long a new pane has until its shell waits for a command.
const READY: Duration = Duration::from_secs(15);
const READY_AGAIN: Duration = Duration::from_millis(100);
/// Around the answers: a shell can print a greeting as well.
const FOUND: &str = "apollo-has:";
const COMPLETE: &str = "apollo-check-complete";

/// What to type for an agent on the machine of this process.
fn command_of(agent: Agent) -> &'static str {
    agent.command(Os::read(&place().facts().os))
}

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

/// How to put the question. On Unix the shell of the person reads their settings first. On Windows
/// every shell of theirs looks in the same `PATH`, and the words that start one can mean that it
/// stays, so the PowerShell of the system answers.
fn words<'a>(shell: &'a [String], line: &'a str, windows: bool) -> Vec<&'a str> {
    if windows {
        return [&POWERSHELL[..], &[line]].concat();
    }
    let shell = shell.iter().map(String::as_str);
    shell.chain(["-ic", line]).collect()
}

/// The agents that a shell with these words finds.
fn installed(shell: &[String]) -> Option<Vec<String>> {
    let windows = place().facts().is_windows();
    let commands: Vec<&str> = Agent::ALL
        .iter()
        .map(|agent| command_of(*agent))
        .collect();
    let line = question(&commands, windows);
    let ask = |words: &[&str]| {
        let run = Run {
            argv: words,
            limit: SHELL_TIME,
            as_in_panes: true,
            ..Run::default()
        };
        let said = String::from_utf8_lossy(&place().run(&run).ok()?.stdout).into_owned();
        answer(&said).map(|found| found.into_iter().map(str::to_owned).collect::<Vec<_>>())
    };
    let found = ask(&words(shell, &line, windows))
        // A shell of another kind can't read the question.
        .or_else(|| (!windows).then(|| ask(&["/bin/sh", "-c", &line])).flatten())?;
    let is_there = |agent: &Agent| {
        let command = command_of(*agent);
        found.iter().any(|found| found == command)
    };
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

    /// Starts an agent in a new pane, as soon as the shell there waits for a command. Nothing is
    /// typed when something else is in front.
    pub(super) fn launch_agent(
        &mut self,
        id: String,
        params: AgentLaunchParams,
        respond_to: Sender<String>,
    ) {
        let Some(agent) = parse_agent_label(&params.kind) else {
            let error = encode_error(id, "unsupported_agent_kind", "no such agent");
            return drop(respond_to.send(error));
        };
        let terminal = self
            .parse_pane_id(&params.pane_id)
            .and_then(|(ws_idx, pane_id)| {
                let workspace = self.state.workspaces.get(ws_idx)?;
                workspace.terminal_id(pane_id).cloned()
            });
        let (Some(core), Some(terminal)) = (self.core(), terminal) else {
            let error = encode_error(id, "agent_pane_not_found", "that pane is gone");
            return drop(respond_to.send(error));
        };
        let command = command_of(agent);
        let title = format!("{command} was not started");
        self.do_beside(id, title, respond_to, move || {
            let (shell, name) = idle_shell(&core, terminal.as_str())?;
            let line = typed(command, place().facts().is_windows(), &name);
            let typed = crate::core::type_steps(
                &core,
                terminal.as_str(),
                line.as_bytes(),
                b"\r",
                Duration::ZERO,
                json!({"if_front": shell}),
            );
            match typed.recv() {
                Ok(done) => done
                    .map(|_| ResponseResult::Ok {})
                    .map_err(|error| error.to_string()),
                Err(_) => Err("core did not answer".to_owned()),
            }
        });
    }
}

/// What to type in this shell for an agent. `cmd` looks in the current folder first, which can be a
/// project of somebody else with a program of this name.
fn typed(command: &str, windows: bool, shell: &str) -> String {
    let shell = shell.to_ascii_lowercase();
    if !windows || shell.trim_end_matches(".exe") != "cmd" {
        return command.to_owned();
    }
    let (name, value) = crate::platform::ONLY_IN_PATH;
    format!(r#"%ComSpec% /d /c "set {name}={value}&{command}""#)
}

/// Waits until the shell of a new pane takes a command, and gives its process and name.
fn idle_shell(core: &Core, terminal: &str) -> Result<(u32, String), String> {
    let record = core.call("terminal.get", json!({"terminal": terminal}));
    let record = record.map_err(|error| error.to_string())?;
    let shell = record["pid"].as_u64().and_then(|pid| pid.try_into().ok());
    let shell: u32 = shell.ok_or("the shell of its pane ended")?;
    let until = Instant::now() + READY;
    loop {
        let list = super::agent_watch::processes(core, terminal);
        if let Some(name) = list.and_then(|list| list.idle_shell(shell)) {
            return Ok((shell, name));
        }
        if Instant::now() >= until {
            return Err("the shell of its pane is busy with something else".to_owned());
        }
        std::thread::sleep(READY_AGAIN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_never_starts_an_agent_of_the_current_folder() {
        for (windows, shell) in [
            (true, "powershell.exe"),
            (true, "pwsh.exe"),
            (true, "bash.exe"),
            (false, "zsh"),
            (false, "cmd"),
        ] {
            assert_eq!(typed("claude", windows, shell), "claude", "{shell}");
        }
        for shell in ["cmd.exe", "CMD.EXE", "cmd"] {
            let line = typed("claude", true, shell);
            let wanted = r#"%ComSpec% /d /c "set NoDefaultCurrentDirectoryInExePath=1&claude""#;
            assert_eq!(line, wanted);
        }
    }

    /// The real `cmd` reads that line as it is meant.
    #[cfg(windows)]
    #[test]
    fn cmd_reads_what_is_typed_for_an_agent() {
        use std::os::windows::process::CommandExt as _;

        let project = std::env::temp_dir().join(format!("apollo-typed-{}", std::process::id()));
        std::fs::create_dir_all(&project).unwrap();
        for name in ["claude.cmd", "whoami.cmd"] {
            std::fs::write(project.join(name), "@echo from the project\r\n").unwrap();
        }
        let run = |command: &str| {
            let mut cmd = std::process::Command::new("cmd.exe");
            cmd.args(["/d", "/s", "/c"]);
            cmd.raw_arg(format!("\"{}\"", typed(command, true, "cmd.exe")));
            let ended = cmd.current_dir(&project).output().unwrap();
            String::from_utf8_lossy(&ended.stdout).into_owned()
        };
        assert!(!run("claude").contains("from the project"));
        let name = run("whoami");
        assert!(name.contains('\\') && !name.contains("from the project"), "{name}");
        std::fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn on_windows_one_shell_answers_for_all_and_ends() {
        let of = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>();
        let pane = ["powershell.exe", "-NoExit", "-Command", "function prompt {}"];
        for shell in [&pane[..], &["cmd.exe"], &["bash.exe", "-l"], &["pwsh.exe"]] {
            let shell = of(shell);
            let asked = words(&shell, "question", true);
            assert_eq!(asked[0], "powershell.exe");
            assert_eq!(asked[asked.len() - 2..], ["-Command", "question"]);
            assert_eq!(asked.iter().filter(|word| **word == "-Command").count(), 1);
            assert!(!asked.contains(&"-NoExit"), "{asked:?}");
        }
        let zsh = of(&["/bin/zsh", "-l"]);
        assert_eq!(words(&zsh, "question", false), ["/bin/zsh", "-l", "-ic", "question"]);
    }

    /// The real PowerShell finds an agent that npm put there, and ends by itself.
    #[cfg(windows)]
    #[test]
    fn powershell_finds_an_agent_in_the_path() {
        let folder = std::env::temp_dir().join(format!("apollo-has-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("claude.cmd"), "@echo never started\r\n").unwrap();
        let path = std::env::var("PATH").unwrap();
        let path = format!("{};{path}", folder.display());
        let line = question(&["claude", "apollo-no-such-agent"], true);
        let shell = ["cmd.exe".to_owned()];
        let run = Run {
            argv: &words(&shell, &line, true),
            env: &[("PATH", &path)],
            limit: Duration::from_secs(60),
            ..Run::default()
        };
        let ended = place().run(&run).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let said = String::from_utf8_lossy(&ended.stdout);
        assert_eq!(answer(&said), Some(vec!["claude"]), "{ended:?}");
        assert!(ended.succeeded());
    }

    #[test]
    fn the_shell_answers_between_its_own_words() {
        let line = question(&["claude", "agent"], false);
        assert!(line.starts_with("command -v claude >/dev/null 2>&1 && echo apollo-has:claude; "));
        let said = "welcome\napollo-has:agent\n\napollo-check-complete\n";
        assert_eq!(answer(said), Some(vec!["agent"]));
        assert_eq!(
            answer("welcome\napollo-has:agent\n"),
            None,
            "it did not get to the end"
        );
    }
}
