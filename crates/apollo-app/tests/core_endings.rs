//! What is left when the computer, core or the terminal around a window ends, on a real core.
#![cfg(unix)]

use std::io::Read;
use std::time::Duration;

use serde_json::{json, Value};

#[path = "support/desk.rs"]
mod desk;
use desk::Desk;

fn signal(pid: impl TryInto<i32>, signal: i32) {
    let Ok(pid) = pid.try_into() else {
        panic!("no process number");
    };
    // SAFETY: only sends a signal, to a process of this test.
    unsafe { libc::kill(pid, signal) };
}

fn lives(pid: u64) -> bool {
    // SAFETY: signal 0 only asks.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

/// An agent that tells its conversation as the hook of a real one does, a moment after its start,
/// and notes how it was started. Without `--resume` it begins a new one.
const AGENT: &str = r#"
echo "$* in $(pwd -P)" >>"$HOME/starts"
how=startup talk=talk-$APOLLO_PANE_ID
[ "$1" = --resume ] && how=resume talk=$2
printf '\033]7501;state=idle:app=claude-code\007'
sleep 1
apollo pane report-agent-session "$APOLLO_PANE_ID" --source apollo:claude --agent claude \
    --agent-session-id "$talk" --session-start-source "$how" --seq "$(date +%s)" >>"$HOME/hook" 2>&1
echo "agent $talk"
while read -r word; do :; done
"#;

const PLUGIN: &str = r#"id = "example.panes"
name = "Panes"
version = "0.1.0"
min_apollo_version = "0.2.0"

[[panes]]
id = "beside"
title = "Beside"
placement = "split"
command = ["sh", "-c", "echo this is beside; exec cat"]
"#;

/// How many programs the arrangement has: six panes and an agent without one.
const PROGRAMS: usize = 7;

/// Everything a person can arrange, in one session: workspaces, tabs, splits with a ratio, names,
/// folders, a zoomed pane, an agent in a pane, one without a pane, and the pane of a plugin.
struct Arrangement {
    world: Desk,
    window: Option<desk::Window>,
    /// What a person sees of it.
    before: Value,
    /// The process of every terminal.
    programs: Vec<(Value, Value)>,
}

impl Arrangement {
    /// `None` without a core to test with, or without this shell.
    fn new(name: &str, shell: &str) -> Option<Self> {
        if !std::path::Path::new(shell).exists() {
            eprintln!("not tested: there is no {shell} here");
            return None;
        }
        let world = Desk::new(name)?;
        world.configure(&format!(
            "onboarding = false\n[terminal]\ndefault_shell = \"{shell}\"\n"
        ));
        std::fs::write(world.root.join("h/.zshrc"), "PS1='$ '\n").unwrap();
        world.agent(AGENT);
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_apollo"), world.core.join("apollo"))
            .unwrap();
        // A copy, which an update can replace.
        let core = world.core.join("apollo-core");
        let program = std::fs::canonicalize(&core).unwrap();
        std::fs::remove_file(&core).unwrap();
        std::fs::copy(program, &core).unwrap();
        let plugin = world.root.join("plugin");
        std::fs::create_dir(&plugin).unwrap();
        std::fs::write(plugin.join("apollo-plugin.toml"), PLUGIN).unwrap();

        let (one, two) = (world.folder("one"), world.folder("two"));
        let does = |args: &[&str]| world.json(args);
        does(&["workspace", "create", "--cwd", &one, "--label", "shop"]);
        does(&[
            "pane",
            "split",
            "w1:p1",
            "--direction",
            "right",
            "--ratio",
            "0.3",
            "--cwd",
            &two,
        ]);
        does(&[
            "pane",
            "split",
            "w1:p2",
            "--direction",
            "down",
            "--cwd",
            &one,
        ]);
        does(&["pane", "rename", "w1:p2", "builder"]);
        does(&["tab", "rename", "w1:t1", "code"]);
        does(&[
            "tab",
            "create",
            "--workspace",
            "w1",
            "--cwd",
            &two,
            "--label",
            "logs",
        ]);
        does(&["plugin", "link", plugin.to_str().unwrap()]);
        let beside = json!({"plugin_id": "example.panes", "entrypoint": "beside",
            "target_pane_id": "w1:p4"});
        does(&["api", "call", "plugin.pane.open", &beside.to_string()]);
        does(&["workspace", "create", "--cwd", &two, "--label", "lab"]);
        does(&[
            "pane",
            "split",
            "w2:p1",
            "--direction",
            "down",
            "--cwd",
            &one,
        ]);
        for (name, pane) in [("front", "w2:p1"), ("back", "w2:p2")] {
            let terminal = world.terminal(pane);
            world.until("the shell waits", || world.text(&terminal).contains('$'));
            world.json(&["agent", "start", name, "--kind", "claude", "--pane", pane]);
        }
        let mut all = Self {
            world,
            window: None,
            before: Value::Null,
            programs: Vec::new(),
        };
        all.world.until("both agents told their conversation", || {
            let agents = all.world.json(&["agent", "list"])["result"]["agents"].take();
            let agents = agents.as_array().unwrap();
            agents.len() == 2 && agents.iter().all(|one| one["agent_session"].is_object())
        });
        all.world.json(&["agent", "detach", "back"]);
        all.window = Some(all.opened());
        all.world.json(&["workspace", "focus", "w1"]);
        all.world.json(&["pane", "zoom", "w1:p2", "--on"]);
        all.world.json(&["tab", "focus", "w1:t2"]);
        all.window().wait_for("this is beside");
        all.world.all_run(PROGRAMS);
        all.before = all.seen();
        assert_eq!(all.before["layouts"][0]["zoomed"], true, "{}", all.before);
        all.programs = all.running();
        Some(all)
    }

    fn opened(&self) -> desk::Window {
        let window = self.world.window();
        window.wait_for("$");
        window
    }

    fn window(&self) -> &desk::Window {
        self.window.as_ref().unwrap()
    }

    fn running(&self) -> Vec<(Value, Value)> {
        let records = self.world.records();
        let mut running: Vec<_> = records
            .iter()
            .filter(|record| record["pid"].is_u64())
            .map(|record| (record["address"].clone(), record["pid"].clone()))
            .collect();
        running.sort_by_key(|(terminal, _)| terminal.to_string());
        running
    }

    /// What commands say about it, without what changes by itself.
    fn seen(&self) -> Value {
        let result = |args: &[&str]| self.world.json(args)["result"].take();
        let keep = |list: &Value, fields: &[&str]| -> Vec<Value> {
            let one = |one: &Value| -> Value {
                fields
                    .iter()
                    .map(|field| ((*field).to_owned(), one[*field].clone()))
                    .collect::<serde_json::Map<_, _>>()
                    .into()
            };
            list.as_array().unwrap().iter().map(one).collect()
        };
        let tabs = result(&["tab", "list"])["tabs"].take();
        let layouts: Vec<Value> = tabs
            .as_array()
            .unwrap()
            .iter()
            .map(|tab| {
                let tab = json!({"tab_id": tab["tab_id"]}).to_string();
                result(&["api", "call", "layout.export", &tab])["layout"].take()
            })
            .collect();
        let agents = result(&["agent", "list"]);
        let shown = [
            "workspace_id",
            "label",
            "number",
            "focused",
            "active_tab_id",
        ];
        let plugin = self.world.pane("w1:p5")["plugin"].clone();
        json!({
            "workspaces": keep(&result(&["workspace", "list"])["workspaces"], &shown),
            "tabs": keep(&tabs, &["tab_id", "label", "number", "focused"]),
            "layouts": layouts,
            "panes": keep(&result(&["pane", "list"])["panes"],
                &["pane_id", "tab_id", "terminal_id", "label", "cwd", "focused"]),
            "agents": keep(&agents["agents"],
                &["name", "agent", "agent_session", "pane_id", "terminal_id", "cwd"]),
            "without a pane": keep(&agents["detached_agents"],
                &["name", "agent", "agent_session", "origin_pane_id", "terminal_id", "cwd"]),
            "plugin": plugin,
        })
    }

    /// Waits until everything is as it was, or says what is not.
    fn is_as_before(&self, when: &str) {
        let end = std::time::Instant::now() + Duration::from_secs(40);
        loop {
            let now = self.seen();
            if now == self.before {
                return;
            }
            if std::time::Instant::now() < end {
                std::thread::sleep(Duration::from_millis(300));
                continue;
            }
            for (what, before) in self.before.as_object().unwrap() {
                if now[what] != *before {
                    eprintln!("{what} before: {before:#}\n{what} now: {:#}", now[what]);
                }
            }
            let hook = std::fs::read_to_string(self.world.folder("hook")).unwrap_or_default();
            panic!("{when}: not as before; the hooks said: {hook}");
        }
    }

    /// Checks the window that was open, if one still is, and then a new one.
    fn check(mut self, programs_live_on: bool) {
        if self.window.is_some() {
            self.is_as_before("in the open window");
        }
        self.window = None;
        self.window = Some(self.opened());
        // One that a person ended has no program any more.
        self.world.until("every program runs", || {
            self.running().len() == self.programs.len()
        });
        self.is_as_before("in a new window");

        let (one, two) = (self.world.folder("one"), self.world.folder("two"));
        let first = [format!(" in {two}"), format!(" in {one}")];
        let mut again = Vec::new();
        if programs_live_on {
            assert_eq!(self.running(), self.programs, "every program is the same");
        } else {
            again.push(format!("--resume talk-w2:p1 in {two}"));
            again.push(format!("--resume talk-w2:p2 in {one}"));
        }
        std::thread::sleep(Duration::from_secs(2));
        let starts = self.world.starts();
        assert_eq!(starts[..2], first);
        let mut resumed = starts[2..].to_vec();
        resumed.sort();
        assert_eq!(resumed, again, "every agent goes on once, in its folder");
    }

    fn close_window(&mut self) {
        let mut window = self.window.take().unwrap();
        window.types("\x11d");
        self.world
            .until("the window ends", || window.ended().is_some());
    }
}

#[test]
fn everything_is_there_when_a_window_closed_and_another_opens() {
    let Some(mut all) = Arrangement::new("again", "/bin/sh") else {
        return;
    };
    all.close_window();
    all.check(true);
}

#[test]
fn everything_is_there_after_a_restart_of_core() {
    let Some(all) = Arrangement::new("rest", "/bin/sh") else {
        return;
    };
    let (core, holders) = all.world.processes();
    all.world.core(&["server", "restart"]);
    let now = all.world.processes();
    assert!(now.0 != core && now.1 == holders, "{now:?}");
    all.check(true);
}

/// Another file takes the place of the program, as every way to install one does it, and the core
/// from before hands over to it.
fn update_core(world: &Desk) {
    let (core, holders) = world.processes();
    let program = world.core.join("apollo-core");
    let new = world.core.join("new-core");
    std::fs::copy(&program, &new).unwrap();
    std::fs::rename(&new, &program).unwrap();
    world.core(&["server", "restart"]);
    let now = world.processes();
    assert!(now.0 != core && now.1 == holders, "{now:?}");
}

#[test]
fn everything_is_there_after_an_update_of_core() {
    let Some(all) = Arrangement::new("upd", "/bin/sh") else {
        return;
    };
    update_core(&all.world);
    all.check(true);
}

#[test]
fn everything_is_there_when_an_updated_core_was_killed() {
    let Some(all) = Arrangement::new("updk", "/bin/sh") else {
        return;
    };
    update_core(&all.world);
    all.world.crash();
    all.check(false);
}

#[test]
fn everything_is_there_after_core_was_stopped() {
    let Some(mut all) = Arrangement::new("stop", "/bin/sh") else {
        return;
    };
    all.close_window();
    all.world.stop();
    all.check(false);
}

#[test]
fn everything_is_there_after_core_and_its_holder_were_killed() {
    let Some(all) = Arrangement::new("kill", "/bin/sh") else {
        return;
    };
    all.world.crash();
    all.check(false);
}

/// The programs in the panes end first, as when a computer shuts down, then core.
fn everything_is_there_after_a_shutdown(name: &str, shell: &str) {
    after_a_shutdown(name, shell, Duration::ZERO);
}

/// `pause` is between the ends of two programs.
fn after_a_shutdown(name: &str, shell: &str, pause: Duration) {
    if let Some(all) = Arrangement::new(name, shell) {
        all.shuts_down(pause);
    }
}

impl Arrangement {
    fn shuts_down(mut self, pause: Duration) {
        let (core, mut below) = self.world.processes();
        below.push(core);
        let programs: Vec<u64> = self
            .programs
            .iter()
            .flat_map(|(_, pid)| family(pid.as_u64().unwrap()))
            .collect();
        for pid in &programs {
            signal(*pid, libc::SIGTERM);
            signal(*pid, libc::SIGHUP);
            std::thread::sleep(pause);
        }
        signal(self.window().child.process_id().unwrap(), libc::SIGHUP);
        self.world.until("the programs end", || {
            programs.iter().all(|pid| !lives(*pid))
        });
        std::thread::sleep(Duration::from_millis(500));
        for end in [libc::SIGTERM, libc::SIGKILL] {
            for pid in &below {
                signal(*pid, end);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        self.window = None;
        self.check(false);
    }
}

/// The last thing that a person does is to end a pane beside the zoomed one. It stays away, and the
/// rest comes back as it was after that.
#[test]
fn a_pane_that_a_person_ended_just_before_a_shutdown_stays_away() {
    for (name, line) in [("offx", "exit 0"), ("offc", "")] {
        let Some(mut all) = Arrangement::new(name, "/bin/zsh") else {
            return;
        };
        if line.is_empty() {
            all.world.json(&["pane", "close", "w1:p3"]);
        } else {
            all.world.types("w1:p3", line);
        }
        all.world.until("the pane is gone", || {
            let tabs = &all.world.layout()["workspaces"][0]["tabs"];
            tabs[0]["panes"].get("w1:p3").is_none()
        });
        all.world.json(&["pane", "zoom", "w1:p2", "--on"]);
        all.world.json(&["tab", "focus", "w1:t2"]);
        all.before = all.seen();
        assert_eq!(all.before["layouts"][0]["zoomed"], true, "{}", all.before);
        all.programs = all.running();
        all.shuts_down(Duration::from_millis(100));
    }
}

#[test]
fn everything_is_there_after_a_shutdown_with_bash() {
    everything_is_there_after_a_shutdown("offb", "/bin/bash");
}

#[test]
fn everything_is_there_after_a_shutdown_with_dash() {
    everything_is_there_after_a_shutdown("offd", "/bin/dash");
}

/// This shell ends with an exit code when its terminal goes, as if a person had typed `exit`.
#[test]
fn everything_is_there_after_a_shutdown_with_zsh() {
    everything_is_there_after_a_shutdown("offz", "/bin/zsh");
}

/// The window sees each of them end, first the pane beside the zoomed one.
#[test]
fn everything_is_there_after_a_slow_shutdown() {
    after_a_shutdown("offs", "/bin/zsh", Duration::from_millis(300));
}

/// Every process below `root`, and itself.
fn family(root: u64) -> Vec<u64> {
    let output = std::process::Command::new("ps")
        .args(["-ax", "-o", "pid=,ppid="])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let all: Vec<Vec<u64>> = text
        .lines()
        .map(|line| {
            line.split_whitespace()
                .map(|number| number.parse().unwrap())
                .collect()
        })
        .collect();
    let mut family = vec![root];
    let mut at = 0;
    while at < family.len() {
        let parent = family[at];
        family.extend(all.iter().filter(|one| one[1] == parent).map(|one| one[0]));
        at += 1;
    }
    family
}

#[test]
fn a_window_whose_terminal_and_core_go_at_once_leaves_no_process() {
    let Some(world) = Desk::new("both") else {
        return;
    };
    let pane = world.workspace("one");
    world.types(&pane, "kept=ali''ve");
    let shell = world.record(&world.terminal(&pane))["pid"]
        .as_u64()
        .unwrap();

    // A terminal that this test alone holds: it is gone when the test drops it.
    let pair = portable_pty::native_pty_system()
        .openpty(portable_pty::PtySize {
            rows: 30,
            cols: 120,
            ..Default::default()
        })
        .unwrap();
    let mut command = portable_pty::CommandBuilder::new(env!("CARGO_BIN_EXE_apollo"));
    command.env_clear();
    for (name, value) in world.environment() {
        command.env(name, value);
    }
    command.cwd(&world.root);
    let mut window = pair.slave.spawn_command(command).unwrap();
    drop(pair.slave);
    let mut output = pair.master.try_clone_reader().unwrap();
    let (mut shown, mut bytes) = (Vec::new(), [0; 4096]);
    while !String::from_utf8_lossy(&shown).contains("kept=") {
        let count = output.read(&mut bytes).unwrap();
        assert_ne!(count, 0, "{}", String::from_utf8_lossy(&shown));
        shown.extend_from_slice(&bytes[..count]);
    }
    let pid = window.process_id().unwrap();
    let ours = family(u64::from(pid));
    let (core, holders) = world.processes();

    // It stands still, so that it finds both gone when it goes on.
    signal(pid, libc::SIGSTOP);
    signal(core, libc::SIGKILL);
    drop(output);
    drop(pair.master);
    signal(pid, libc::SIGCONT);
    let mut status = None;
    world.until("the window ends", || {
        status = window.try_wait().unwrap();
        status.is_some()
    });
    assert!(status.unwrap().success());
    world.until("nothing of it stays", || {
        ours.iter().all(|pid| !lives(*pid))
    });

    assert!(lives(shell), "the programs live on");
    assert_eq!(world.processes().1, holders);
    let window = world.window();
    window.wait_for("$");
    window.types("echo still-$kept\r");
    window.wait_for("still-alive");
    let terminal = world.terminal(&pane);
    assert_eq!(world.record(&terminal)["pid"], shell);
}

#[test]
fn a_session_that_stops_gives_the_terminal_of_its_window_back() {
    let Some(world) = Desk::new("ended") else {
        return;
    };
    let mut window = world.window();
    window.wait_for("$");
    assert!(window.shows("\x1b[?1000h"), "it takes the mouse");
    let start = window.shown.lock().unwrap().len();
    assert!(world.run(&["server", "stop"]).status.success());
    let mut status = None;
    world.until("the window ends", || {
        status = window.ended();
        status.is_some()
    });
    let sent = || String::from_utf8_lossy(&window.shown.lock().unwrap()[start..]).into_owned();
    world.until("it says why", || sent().contains("server shut down"));
    let sent = sent();
    let said = sent.find("server shut down").unwrap();
    for off in ["\x1b[?1000l", "\x1b[?1003l", "\x1b[?2004l", "\x1b[?1049l"] {
        let at = sent
            .rfind(off)
            .unwrap_or_else(|| panic!("no {off:?} in {sent:?}"));
        assert!(at < said, "it says it on the screen that stays: {sent:?}");
    }
    assert!(!sent[said..].contains("\x1b[?1000h"), "{sent:?}");
}
