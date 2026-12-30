//! What is left when the computer, core or the terminal around a window ends, on a real core.
#![cfg(unix)]

use std::io::Read;
use std::time::Duration;

use serde_json::json;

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

/// Core and the process that holds its programs.
fn core_and_holder(world: &Desk) -> [u64; 2] {
    let status = world.call("server.status", json!({}));
    [&status["pid"], &status["holder"]["pid"]].map(|pid| pid.as_u64().unwrap())
}

/// An agent that runs until its terminal goes, and notes how it was started.
const AGENT: &str = r#"#!/bin/sh
echo "$* in $(pwd -P)" >>"$HOME/starts"
echo "agent $*"
while read -r word; do :; done
"#;

/// The programs of the panes end first, as when a computer shuts down.
fn the_layout_survives_a_shutdown(name: &str, shell: &str, open: bool) {
    let Some(world) = Desk::new(name) else {
        return;
    };
    world.configure(&format!(
        "onboarding = false\n[terminal]\ndefault_shell = \"{shell}\"\n"
    ));
    std::fs::write(world.root.join("h/.zshrc"), "PS1='$ '\n").unwrap();
    std::fs::write(world.core.join("claude"), AGENT).unwrap();
    let first = world.workspace("one");
    let second = world.split(&first, "two");
    world.json(&["pane", "rename", &second, "builder"]);
    world.json(&["workspace", "rename", "w1", "shop"]);
    let agent = world.workspace("two");
    world.all_run(3);
    world.types(&agent, "claude");
    world.until("the agent is known", || {
        world.run(&["agent", "get", &agent]).status.success()
    });
    let session = [
        "pane",
        "report-agent-session",
        &agent,
        "--source",
        "apollo:claude",
        "--agent",
        "claude",
        "--agent-session-id",
        "mine",
        "--session-start-source",
        "startup",
        "--seq",
        "1",
    ];
    assert!(world.run(&session).status.success());
    let window = open.then(|| {
        let window = world.window();
        window.wait_for("$");
        window
    });
    let before = world.layout();

    let programs: Vec<u64> = world
        .records()
        .iter()
        .map(|record| record["pid"].as_u64().unwrap())
        .collect();
    let below = core_and_holder(&world);
    std::thread::sleep(Duration::from_secs(1));
    for pid in &programs {
        signal(*pid, libc::SIGTERM);
        signal(*pid, libc::SIGHUP);
    }
    if let Some(window) = &window {
        signal(window.child.process_id().unwrap(), libc::SIGHUP);
    }
    world.until("the shells end", || programs.iter().all(|pid| !lives(*pid)));
    std::thread::sleep(Duration::from_millis(500));
    for end in [libc::SIGTERM, libc::SIGKILL] {
        for pid in below {
            signal(pid, end);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    drop(window);

    // The computer starts again.
    let list = world.json(&["pane", "list"]);
    assert_eq!(
        list["result"]["panes"].as_array().unwrap().len(),
        3,
        "{shell}, open: {open}: {list}"
    );
    assert_eq!(world.layout(), before, "{shell}, open: {open}");
    let _window = world.window();
    world.all_run(3);
    assert_eq!(world.layout(), before);
    assert_eq!(
        world.record(&world.terminal(&second))["cwd"],
        world.folder("two")
    );
    world.until("the agent goes on", || world.starts().len() > 1);
    std::thread::sleep(Duration::from_secs(1));
    let folder = world.folder("two");
    assert_eq!(
        world.starts(),
        [
            format!(" in {folder}"),
            format!("--resume mine in {folder}")
        ]
    );
}

#[test]
fn the_layout_is_there_after_the_computer_was_shut_down() {
    the_layout_survives_a_shutdown("off", "/bin/sh", false);
    the_layout_survives_a_shutdown("offopen", "/bin/sh", true);
}

/// This shell ends with an exit code when its terminal goes, as if a person had typed `exit`.
#[test]
#[ignore = "needs the next core"]
fn the_layout_is_there_after_a_shutdown_that_ended_zsh_first() {
    if !std::path::Path::new("/bin/zsh").exists() {
        return;
    }
    the_layout_survives_a_shutdown("offz", "/bin/zsh", false);
    the_layout_survives_a_shutdown("offzopen", "/bin/zsh", true);
}

/// Every process below `root`, and itself.
fn family(root: u32) -> Vec<u64> {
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
    let mut family = vec![u64::from(root)];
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
    let ours = family(pid);
    let [core, holder] = core_and_holder(&world);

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

    assert!(lives(shell) && lives(holder), "the programs live on");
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
