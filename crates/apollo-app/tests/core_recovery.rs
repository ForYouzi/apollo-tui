//! Terminals that lost their program come back, with the real program on a real core.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/desk.rs"]
mod desk;
use desk::Desk;

fn physical(path: &str) -> PathBuf {
    std::fs::canonicalize(Path::new(path)).unwrap()
}

fn signal_kill(pid: &Value) {
    let pid = i32::try_from(pid.as_i64().unwrap()).unwrap();
    // SAFETY: only sends a signal, to a program of this test.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
}

/// How a new pane starts its shell: only on a Mac as after a login.
fn new_shell() -> Value {
    match cfg!(target_os = "macos") {
        true => json!(["/bin/sh", "-l"]),
        false => json!(["/bin/sh"]),
    }
}

#[test]
fn layout_names_and_folders_stay_after_a_crash_and_a_stop() {
    for clean in [false, true] {
        let Some(world) = Desk::new(if clean { "stop" } else { "crash" }) else {
            return;
        };
        let first = world.workspace("one");
        let second = world.split(&first, "two");
        world.json(&["pane", "rename", &second, "builder"]);
        world.json(&["workspace", "rename", "w1", "shop"]);
        let third = world.workspace("two");
        let before = world.layout();
        let list = world.json(&["pane", "list"]);
        if clean {
            world.stop();
        } else {
            world.crash();
        }

        // Commands find everything, and core brings the programs back without a window.
        for _ in 0..2 {
            let now = world.json(&["pane", "list"]);
            let names = |list: &Value| -> Vec<Value> {
                let panes = list["result"]["panes"].as_array().unwrap();
                let name = |pane: &Value| json!([pane["pane_id"], pane["label"], pane["cwd"]]);
                panes.iter().map(name).collect()
            };
            assert_eq!(names(&now), names(&list));
        }
        assert_eq!(world.layout(), before);
        world.all_run(3);
        let _window = world.window();
        assert_eq!(world.layout(), before);
        for (pane, folder) in [(&first, "one"), (&second, "two"), (&third, "two")] {
            let record = world.record(&world.terminal(pane));
            assert_eq!(record["cwd"], world.folder(folder), "{record:#}");
        }
    }
}

#[test]
fn a_pane_comes_back_in_the_folder_where_its_shell_was() {
    let Some(world) = Desk::new("cd") else {
        return;
    };
    let pane = world.workspace("one");
    let terminal = world.terminal(&pane);
    let window = world.window();
    world.types(&pane, &format!("cd {}", world.folder("two")));
    world.until("the new folder is known", || {
        let cwd = world.pane(&pane)["cwd"].clone();
        cwd.as_str()
            .is_some_and(|cwd| physical(cwd) == physical(&world.folder("two")))
    });
    drop(window);
    // Core looks at the folder once a second.
    std::thread::sleep(Duration::from_secs(2));
    world.crash();
    let _window = world.window();
    world.all_run(1);
    let cwd = world.record(&terminal)["cwd"].as_str().unwrap().to_owned();
    assert_eq!(physical(&cwd), physical(&world.folder("two")));
}

#[test]
fn a_pane_whose_folder_is_gone_waits_and_says_so() {
    let Some(world) = Desk::new("gone") else {
        return;
    };
    let gone = world.workspace("two");
    let other = world.workspace("one");
    world.crash();
    std::fs::remove_dir(world.folder("two")).unwrap();

    let window = world.window();
    let (gone, other) = (world.terminal(&gone), world.terminal(&other));
    world.until("the other pane runs", || {
        world.record(&other)["pid"].is_u64()
    });
    world.json(&["workspace", "focus", "w1"]);
    window.wait_for("Saved directory is unavailable");
    assert_eq!(world.record(&gone)["waiting"], true);

    // Core starts it by itself now.
    std::fs::create_dir(world.folder("two")).unwrap();
    world.all_run(2);
    assert_eq!(world.record(&gone)["cwd"], world.folder("two"));
    window.wait_without("Saved directory is unavailable");
}

#[test]
fn an_agent_goes_on_with_its_conversation_once() {
    let Some(world) = Desk::new("agent") else {
        return;
    };
    let old = world.workspace("one");
    let new = world.split(&old, "two");
    let plain = world.split(&new, "one");
    world.conversation(&old, "same", 1000);
    world.conversation(&new, "same", 2000);
    world.crash();

    // Two windows and a command decide at the same time.
    std::thread::scope(|scope| {
        let windows = [(); 2].map(|()| scope.spawn(|| world.window()));
        scope.spawn(|| world.json(&["pane", "list"]));
        let _windows = windows.map(|window| window.join().unwrap());
        world.all_run(3);
        world.until("the agent runs", || !world.starts().is_empty());
        std::thread::sleep(Duration::from_secs(1));
    });
    let folder = physical(&world.folder("two"));
    assert_eq!(
        world.starts(),
        [format!("--resume same in {}", folder.display())]
    );
    assert!(world
        .text(&world.terminal(&new))
        .contains("agent --resume same"));
    assert!(!world.text(&world.terminal(&plain)).contains("agent"));
}

#[test]
fn an_agent_that_ended_just_before_its_shell_goes_on_and_one_that_ended_before_does_not() {
    let Some(world) = Desk::new("last") else {
        return;
    };
    world.agent("echo \"$* in $(pwd -P)\" >>\"$HOME/starts\"\nwhile read -r word; do :; done\n");
    let left = world.workspace("one");
    let cut = world.split(&left, "two");
    let document = |pane: &str| {
        let name = format!("tui.agent.{}", world.terminal(pane));
        world.call("doc.get", json!({"name": name}))["value"].take()
    };
    for (pane, session) in [(&left, "left"), (&cut, "cut")] {
        world.types(pane, "claude");
        world.until("the agent is known", || document(pane)["kind"] == "claude");
        let args = [
            &["pane", "report-agent-session", pane][..],
            &["--source", "apollo:claude", "--agent", "claude"],
            &["--agent-session-id", session],
            &["--session-start-source", "startup"],
        ];
        assert!(world.run(&args.concat()).status.success());
        world.until("its options are noted", || world.way_back(pane).is_object());
    }
    // Core knows it a moment after the label.
    std::thread::sleep(Duration::from_secs(1));
    let ends = |pane: &str| signal_kill(&document(pane)["owner"]["pid"]);
    // A person left this one: its shell lives on.
    ends(&left);
    world.until("its end is known", || document(&left)["kind"].is_null());
    std::thread::sleep(Duration::from_secs(5));
    ends(&cut);
    std::thread::sleep(Duration::from_millis(500));
    world.stop();

    let _window = world.window();
    world.all_run(2);
    world.until("the agent runs again", || world.starts().len() == 3);
    std::thread::sleep(Duration::from_secs(1));
    let folder = physical(&world.folder("two"));
    assert_eq!(
        world.starts()[2..],
        [format!("--resume cut in {}", folder.display())]
    );
}

#[test]
fn a_new_conversation_comes_back_from_its_first_message_on() {
    let Some(world) = Desk::new("first") else {
        return;
    };
    world.agent("echo \"$* in $(pwd -P)\" >>\"$HOME/starts\"\nwhile read -r word; do :; done\n");
    let talks = world.workspace("one");
    let silent = world.split(&talks, "two");
    let _window = world.window();
    // What the hook of Claude Code says of a conversation without a message.
    let is_new = |pane: &str, pid: &Value| {
        let labels = json!({"apollo.conversation-new": pid});
        let terminal = world.terminal(pane);
        world.call(
            "terminal.label",
            json!({"terminal": terminal, "labels": labels}),
        );
    };
    for (pane, session) in [(&talks, "first"), (&silent, "second")] {
        world.types(pane, "claude");
        world.until("the agent is known", || {
            world.run(&["agent", "get", pane]).status.success()
        });
        let args = [
            &["pane", "report-agent-session", pane][..],
            &["--source", "apollo:claude", "--agent", "claude"],
            &["--agent-session-id", session],
            &["--session-start-source", "startup"],
        ];
        assert!(world.run(&args.concat()).status.success());
        world.until("its options are noted", || world.way_back(pane).is_object());
        let labels = world.record(&world.terminal(pane))["labels"].take();
        is_new(pane, &labels["apollo.conversation-pid"]);
    }
    std::thread::sleep(Duration::from_secs(1));
    // The first message.
    is_new(&talks, &json!(""));
    std::thread::sleep(Duration::from_secs(1));
    // Core lives on, so nobody connects to it and looks at everything again.
    for pane in [&talks, &silent] {
        signal_kill(&world.record(&world.terminal(pane))["pid"]);
    }
    world.until("both agents run again", || world.starts().len() >= 4);
    std::thread::sleep(Duration::from_secs(1));
    let mut again = world.starts().split_off(2);
    again.sort();
    let (one, two) = (world.folder("one"), world.folder("two"));
    let resumed = format!("--resume first in {one}");
    assert_eq!(again, [format!(" in {two}"), resumed]);
}

/// The shell stays in its folder and starts the agent in another one. Then Apollo is stopped, and
/// core goes on for somebody else: the next window starts the pane.
#[test]
fn an_agent_comes_back_in_its_own_folder_after_a_stop() {
    let Some(world) = Desk::new("sub") else {
        return;
    };
    world.agent("echo \"$* in $(pwd -P)\" >>\"$HOME/starts\"\nwhile :; do sleep 1; done\n");
    let pane = world.workspace("one");
    let _other = world.start_other();
    world.types(&pane, &format!("(cd {} && claude)", world.folder("two")));
    world.until("the agent is known", || {
        world.run(&["agent", "get", &pane]).status.success()
    });
    let report = ["pane", "report-agent-session", &pane, "--agent", "claude"];
    let session = ["--source", "apollo:claude", "--agent-session-id", "mine"];
    let output = world.run(&[&report[..], &session].concat());
    assert!(output.status.success(), "{output:?}");
    world.until("its options are noted", || {
        world.way_back(&pane).is_object()
    });
    // Core has its command soon after that.
    std::thread::sleep(Duration::from_secs(5));
    let folder = physical(&world.folder("two"));
    let known = world.pane(&pane)["cwd"].clone();
    let known = known.as_str().map(physical);
    assert_ne!(known.as_deref(), Some(&*folder), "that of its shell");

    assert!(world.run(&["server", "stop"]).status.success());
    let terminal = world.terminal(&pane);
    assert_eq!(world.record(&terminal)["waiting"], true, "core runs on");
    let _window = world.window();
    world.until("the agent runs again", || world.starts().len() > 1);
    assert_eq!(
        world.starts()[1],
        format!("--resume mine in {}", folder.display())
    );
}

#[test]
fn an_agent_that_was_closed_while_nobody_looked_stays_away() {
    let Some(world) = Desk::new("away") else {
        return;
    };
    let pane = world.workspace("one");
    let terminal = world.terminal(&pane);
    // The agent of the labels ran before core started the program that the terminal has now, and
    // core forgot its command.
    world.told(&pane, "closed", &json!(1), 1000);
    // The next one that looks at the agents starts now.
    let all = world.call("terminal.list", json!({}))["terminals"].take();
    let helper = all
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["address"] != *terminal);
    signal_kill(&helper.unwrap()["pid"]);
    world.until("another one looks", || {
        let all = world.call("terminal.list", json!({}))["terminals"].take();
        let mut all = all.as_array().unwrap().iter();
        all.any(|one| one["address"] != *terminal && one["pid"].is_u64())
    });
    std::thread::sleep(Duration::from_secs(5));
    world.crash();
    world.all_run(1);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(world.starts(), Vec::<String>::new());
}

#[test]
fn a_pane_that_gave_its_conversation_up_gets_a_shell_whatever_core_still_knows() {
    let Some(world) = Desk::new("lost") else {
        return;
    };
    world.agents_return(true);
    let old = world.workspace("one");
    let new = world.split(&old, "two");
    world.conversation(&old, "same", 1000);
    world.conversation(&new, "same", 2000);
    // Nobody looks at them any more for what their labels said.
    std::thread::sleep(Duration::from_secs(5));
    // The hook of the older one had the last word.
    let loser = world.terminal(&old);
    let resume = json!({"terminal": loser, "argv": ["claude", "--resume", "same"],
        "key": "claude/same"});
    world.call("terminal.resume", resume);
    let log = world.log();
    let _window = world.window();
    world.all_run(2);
    // For the window, the conversation goes to the newer one.
    world.comes_back(&old, false, &log);
    world.comes_back(&new, true, &log);
    world.crash();
    world.all_run(2);
    world.until("the agent runs", || !world.starts().is_empty());
    std::thread::sleep(Duration::from_secs(1));
    let folder = physical(&world.folder("two"));
    assert_eq!(
        world.starts(),
        [format!("--resume same in {}", folder.display())]
    );
    let shell = world.record(&loser)["argv"].clone();
    assert_eq!(shell, new_shell());
}

#[test]
fn an_agent_comes_back_with_the_options_it_was_started_with() {
    let Some(world) = Desk::new("options") else {
        return;
    };
    world.agent("echo \"$* in $(pwd -P)\" >>\"$HOME/starts\"\nwhile :; do sleep 1; done\n");
    let kept = world.workspace("one");
    let unknown = world.split(&kept, "two");
    let _window = world.window();
    let start = |pane: &str, line: &str, session: &str| {
        world.types(pane, line);
        world.until("the agent is known", || {
            world.run(&["agent", "get", pane]).status.success()
        });
        let source = ["--source", "apollo:claude", "--agent", "claude"];
        let report = [
            &["pane", "report-agent-session", pane][..],
            &source,
            &["--agent-session-id", session],
        ];
        let output = world.run(&report.concat());
        assert!(output.status.success(), "{output:?}");
        world.until("its options are noted", || world.way_back(pane).is_object());
        world.way_back(pane)["argv"].take()
    };
    let line = "claude --permission-mode plan --add-dir /a --verbose 'the first message'";
    let options = [
        "claude",
        "--permission-mode",
        "plan",
        "--add-dir",
        "/a",
        "--verbose",
        "--resume",
        "{conversation}",
    ];
    assert_eq!(start(&kept, line, "mine"), json!(options));
    let line = "claude --disallowedTools Bash --new-option";
    assert_eq!(start(&unknown, line, "other"), json!([]));
    assert_eq!(world.starts().len(), 2);

    world.crash();
    world.until("the agent runs again", || world.starts().len() > 2);
    world.all_run(2);
    std::thread::sleep(Duration::from_secs(1));
    let folder = physical(&world.folder("one"));
    let again = "--permission-mode plan --add-dir /a --verbose --resume mine";
    assert_eq!(
        world.starts()[2..],
        [format!("{again} in {}", folder.display())]
    );
    let shell = world.record(&world.terminal(&unknown))["argv"].clone();
    assert_eq!(shell, new_shell());
}

#[test]
fn the_shell_of_the_config_runs_the_agent_and_stays() {
    // The second one can't read a line of `sh`. Not every system has it.
    for shell in ["/bin/bash", "/bin/tcsh"] {
        if Path::new(shell).exists() {
            the_agent_runs_in(shell);
        }
    }
}

fn the_agent_runs_in(shell: &str) {
    let name = format!("shell-{}", shell.rsplit('/').next().unwrap());
    let Some(world) = Desk::new(&name) else {
        return;
    };
    world.configure(&format!(
        "onboarding = false\n[terminal]\ndefault_shell = \"{shell}\"\nshell_mode = \"non_login\"\n"
    ));
    let agent = world.workspace("one");
    let plain = world.split(&agent, "two");
    world.conversation(&agent, "mine", 1000);
    // What the hook gives core knows no shell of the config. So core gets it once more.
    std::thread::sleep(Duration::from_secs(5));
    world.crash();
    let _window = world.window();
    world.all_run(2);
    world.until("the agent runs", || !world.starts().is_empty());
    // It can call itself `-bin/tcsh`.
    let is_front = |terminal: &str| {
        let argv = world.record(terminal)["foreground"]["argv"].take();
        let program = argv[0].as_str().and_then(|path| path.rsplit('/').next());
        let is_for_agent = argv
            .as_array()
            .is_some_and(|argv| argv.contains(&json!("-c")));
        !is_for_agent && program == shell.rsplit('/').next()
    };
    let plain = world.terminal(&plain);
    world.until("the shell runs", || is_front(&plain));
    let terminal = world.terminal(&agent);
    world.call("terminal.interrupt", json!({"terminal": terminal}));
    world.until("the shell is there after the agent", || is_front(&terminal));
}

impl Desk {
    fn agents_return(&self, returns: bool) {
        self.configure(&format!(
            "onboarding = false\nlog = \"debug\"\n[session]\nresume_agents_on_restore = {returns}\n"
        ));
    }

    fn log(&self) -> String {
        let name = if cfg!(debug_assertions) {
            "apollo-dev"
        } else {
            "apollo"
        };
        let log = self.root.join("s").join(name).join("apollo.log");
        std::fs::read_to_string(log).unwrap_or_default()
    }

    /// Waits until core got another command for a pane than its `log` told before. Core itself
    /// doesn't say which one it has.
    fn comes_back(&self, pane: &str, with_agent: bool, log: &str) {
        let terminal = format!(" {}", self.terminal(pane));
        let what = match with_agent {
            true => " comes back with its agent",
            false => " comes back with a shell",
        };
        self.until("core knows how the pane comes back", || {
            let now = self.log();
            let mut lines = now[log.len()..].lines();
            lines.any(|line| {
                let before = line.strip_suffix(what);
                // The terminal can have names after it.
                before.is_some_and(|line| {
                    line.ends_with(&terminal) || line.contains(&format!("{terminal} ("))
                })
            })
        });
    }

    fn reload(&self) {
        let output = self.run(&["server", "reload-config"]);
        assert!(output.status.success(), "{output:?}");
    }
}

/// The helper starts with one setting, then the file has the other one, and `told` says so.
fn agents_go_by_the_setting_of_now<T>(name: &str, told: impl Fn(&Desk) -> T) {
    for returns in [false, true] {
        let Some(world) = Desk::new(&format!("{name}-{returns}")) else {
            return;
        };
        world.agents_return(!returns);
        let pane = world.workspace("one");
        world.conversation(&pane, "mine", 1000);
        world.comes_back(&pane, !returns, "");
        let log = world.log();
        world.agents_return(returns);
        let _window = told(&world);
        world.comes_back(&pane, returns, &log);
        // So long that somebody with the setting of before would have given his command again.
        std::thread::sleep(Duration::from_secs(4));
        world.crash();
        world.all_run(1);
        if returns {
            world.until("the agent runs", || !world.starts().is_empty());
        }
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(world.starts().len(), usize::from(returns), "{returns}");
    }
}

#[test]
fn a_helper_and_a_window_go_by_the_setting_of_now() {
    agents_go_by_the_setting_of_now("window", |world| {
        let window = world.window();
        window.wait_for("$");
        window
    });
}

#[test]
fn a_helper_goes_by_the_setting_that_is_read_again() {
    agents_go_by_the_setting_of_now("reload", Desk::reload);
}

#[test]
fn a_helper_goes_by_a_changed_setting_though_nobody_says_so() {
    agents_go_by_the_setting_of_now("alone", |_| ());
}

#[test]
fn a_running_agent_says_whether_it_comes_back() {
    let Some(world) = Desk::new("says") else {
        return;
    };
    world.agent("echo \"$*\" >>\"$HOME/starts\"\nwhile :; do sleep 1; done\n");
    world.agents_return(true);
    let pane = world.workspace("one");
    world.types(&pane, "claude --verbose");
    world.until("the agent is known", || {
        world.run(&["agent", "get", &pane]).status.success()
    });
    let report = ["pane", "report-agent-session", &pane, "--agent", "claude"];
    let session = ["--source", "apollo:claude", "--agent-session-id", "mine"];
    let output = world.run(&[&report[..], &session].concat());
    assert!(output.status.success(), "{output:?}");
    let command = json!(["claude", "--verbose", "--resume", "{conversation}"]);
    world.comes_back(&pane, true, "");
    // Its hook gives core nothing while the label has no command.
    let none = json!([]);
    for (returns, says) in [(false, &none), (true, &command), (false, &none)] {
        let log = world.log();
        world.agents_return(returns);
        world.reload();
        world.until("its terminal says it", || {
            world.way_back(&pane)["argv"] == *says
        });
        // Else the next round could take the word of this one for its own.
        world.comes_back(&pane, returns, &log);
    }
    world.crash();
    world.all_run(1);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(world.starts(), ["--verbose"]);
}

#[test]
fn an_open_window_brings_its_panes_back() {
    let Some(world) = Desk::new("open") else {
        return;
    };
    let first = world.workspace("one");
    world.split(&first, "two");
    let window = world.window();
    let before = world.layout();
    world.types(&first, "echo be''fore");
    window.wait_for("before");
    for clean in [false, true, false] {
        if clean {
            world.stop();
        } else {
            world.crash();
        }
        world.all_run(2);
        assert_eq!(world.layout()["workspaces"], before["workspaces"]);
        let terminal = world.terminal(&first);
        world.until("the shell reads", || world.text(&terminal).contains('$'));
        world.types(&first, "echo af''ter");
        world.until("the shell runs it", || {
            world.text(&terminal).contains("after")
        });
        window.wait_for("after");
        world.types(&first, "clear");
        window.wait_without("after");
    }
}

#[test]
fn two_windows_show_the_terminal_that_one_of_them_brought_back() {
    let Some(world) = Desk::new("both") else {
        return;
    };
    let pane = world.workspace("one");
    let terminal = world.terminal(&pane);
    let windows = [world.window(), world.window()];
    world.types(&pane, "echo be''fore");
    windows.iter().for_each(|window| window.wait_for("before"));
    for round in 0..3 {
        // Both lose it at the same time, and core lets only one of them start it.
        world.crash();
        world.all_run(1);
        world.until("the shell reads", || world.text(&terminal).contains('$'));
        world.types(&pane, &format!("echo round''{round}"));
        for window in &windows {
            window.wait_for(&format!("round{round}"));
            window.wait_without("before");
        }
    }
}

#[test]
fn a_command_brings_the_pane_back_that_it_uses() {
    let Some(world) = Desk::new("command") else {
        return;
    };
    let first = world.workspace("one");
    let second = world.split(&first, "two");
    world.crash();
    world.types(&second, "echo he''re");
    let (first, second) = (world.terminal(&first), world.terminal(&second));
    world.until("the command ran", || world.text(&second).contains("here"));
    world.until("the other one runs too", || {
        world.record(&first)["pid"].is_u64()
    });
}

#[test]
fn twenty_panes_come_back_and_the_window_can_be_used_meanwhile() {
    let Some(world) = Desk::new("many") else {
        return;
    };
    let mut panes = Vec::new();
    for _ in 0..20 {
        panes.push(world.workspace("one"));
    }
    world.json(&[
        "workspace",
        "focus",
        panes.last().unwrap().split(':').next().unwrap(),
    ]);
    world.crash();
    let window = world.window();
    let shown = world.terminal(panes.last().unwrap());
    world.until("the pane in front runs", || {
        world.record(&shown)["pid"].is_u64()
    });
    let started = Instant::now();
    world.types(panes.last().unwrap(), "echo us''able");
    window.wait_for("usable");
    eprintln!("used after {:?}", started.elapsed());
    world.all_run(20);
}

#[test]
fn the_layout_follows_what_happened_behind_its_back() {
    let Some(world) = Desk::new("repair") else {
        return;
    };
    let kept = world.workspace("one");
    let killed = world.split(&kept, "two");
    let closing = world.workspace("two");
    let (killed, closed) = (world.terminal(&killed), world.terminal(&closing));
    world.call("terminal.kill", json!({"terminal": killed}));

    // A process ended in the middle of a close, and one in the middle of a new pane.
    let started = world.call(
        "terminal.run",
        json!({"argv": ["/bin/sh"], "keep": true, "recovery": "manual", "no_parent": true,
               "labels": {"apollo.pane": "w1:p9", "apollo.op": "op-late"}}),
    );
    // The helper can take the pane of the killed program away at any moment.
    world.change("apollo.layout", |layout| {
        layout["workspaces"]
            .as_array_mut()
            .unwrap()
            .retain(|space| space["id"] == "w1");
        layout["closing"][&closed] = json!({"since_ms": 1});
        layout["pending"]["op-late"] = json!({"pane": "w1:p9", "since_ms": 1});
        layout["later"] = json!("kept");
    });

    let list = world.json(&["pane", "list"]);
    let panes: Vec<_> = list["result"]["panes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pane| pane["pane_id"].clone())
        .collect();
    assert_eq!(panes, [json!(kept), json!("w1:p9")]);
    assert_eq!(world.pane("w1:p9")["terminal"], started["address"]);
    let layout = world.layout();
    assert_eq!(
        (&layout["pending"], &layout["later"]),
        (&json!({}), &json!("kept"))
    );
    world.until("the closed terminal ends", || {
        !world
            .records()
            .iter()
            .any(|record| record["address"] == closed.as_str() && record["state"] == "live")
    });
    world.json(&["pane", "list"]);
    assert_eq!(world.layout()["closing"], json!({}));
}
