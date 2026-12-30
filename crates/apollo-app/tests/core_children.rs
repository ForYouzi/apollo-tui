//! Agents that an agent started, on a real apollo-core.

#![cfg(unix)]

#[path = "support/world.rs"]
mod world;

use serde_json::{json, Value};
use world::{wait_until, Window, World};

/// Says how it is by OSC 7501, and what it got. `start codex` starts another agent.
const AGENT: &str = r#"#!/bin/sh
app=$(basename "$0")
[ "$app" = claude ] && app=claude-code
say() { printf '\033]7501;state=%s:app=%s\007' "$1" "$app"; }
say idle
[ "$1" = bytes ] && { stty raw -echo; exec cat >> "$HOME/bytes"; }
while read -r word rest; do
  case "$word" in
    start) apc run --bg $rest >/dev/null 2>&1 ;;
    quit) exit ;;
    working | blocked | idle) say "$word" ;;
    *) echo "got: $word $rest" ;;
  esac
done
"#;

const PREFIX: &str = "\x11";

/// A window with `claude` in its only pane. Gives the pane and its terminal too.
fn desk(name: &str) -> Option<(World, Window, String, String)> {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new(name)?;
    // A login shell could put another `claude` in front of the one below.
    world.configure(
        "onboarding = false\n[terminal]\nshell_mode = \"non_login\"\n\
         [ui]\nsidebar_start_collapsed = false\n",
    );
    let folder = world.root.join("h/bin");
    std::fs::create_dir_all(&folder).unwrap();
    for agent in ["claude", "codex"] {
        std::fs::write(folder.join(agent), AGENT).unwrap();
        let all = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(folder.join(agent), all).unwrap();
    }
    let window = Window::open_known(&world);
    let pane = world.result(&["pane", "current"])["pane"].take();
    let text = |name: &str| pane[name].as_str().unwrap().to_owned();
    let (pane, terminal) = (text("pane_id"), text("terminal_id"));
    window.types("claude\r");
    wait_until("claude is known", || {
        world.run(&["agent", "get", &pane]).status.success()
    });
    Some((world, window, pane, terminal))
}

/// Lets the agent in the window start another one, and gives the terminal of that.
fn starts(world: &World, window: &Window, starter: &str, line: &str) -> String {
    let known = children(world, starter);
    window.types(&format!("start {line}\r"));
    let mut new = None;
    wait_until("another agent runs", || {
        new = children(world, starter)
            .into_iter()
            .find(|id| !known.contains(id));
        new.is_some()
    });
    new.unwrap()
}

fn children(world: &World, starter: &str) -> Vec<String> {
    let all = world.call("terminal.list", json!({}));
    let all = all["terminals"].as_array().into_iter().flatten();
    all.filter(|terminal| terminal["parent"] == starter && terminal["state"] == "live")
        .map(|terminal| terminal["address"].as_str().unwrap().to_owned())
        .collect()
}

fn has_ended(world: &World, terminal: &str) -> bool {
    let record = world.try_call("terminal.get", json!({"terminal": terminal}));
    record.map_or(true, |record| record["state"] == "finished")
}

/// The rows of the list, without the panes at the left of it.
fn list(window: &Window) -> Vec<String> {
    let screen = window.screen();
    let rows = screen.lines().filter_map(|line| line.split_once('│'));
    rows.map(|(_, row)| row.trim_end().to_owned()).collect()
}

fn agents_listed(world: &World) -> Vec<Value> {
    world.result(&["agent", "list"])["agents"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn an_agent_that_an_agent_started_is_listed_below_it_and_ends_with_it() {
    let Some((world, window, pane, terminal)) = desk("child-list") else {
        return;
    };
    let child = starts(&world, &window, &terminal, "codex");
    window.wait_for("↳");
    let rows = list(&window);
    let at = |text: &str| rows.iter().position(|row| row.contains(text));
    let (starter, below) = (at("claude").unwrap(), at("↳").unwrap());
    assert_eq!(below, starter + 2, "{rows:#?}");
    assert!(
        rows[below].contains("codex") && rows[below].contains("idle"),
        "{rows:#?}"
    );
    // A command over the tabs of one window of the app belongs to that window.
    starts(&world, &window, &terminal, "--label apollo.popup=1 codex");
    let other = starts(&world, &window, &terminal, "codex");
    wait_until("the other one is listed too", || {
        window.screen().matches('↳').count() == 2
    });
    assert!(world.run(&["agent", "stop", &other]).status.success());
    wait_until("only the first is left", || {
        window.screen().matches('↳').count() == 1
    });
    assert_eq!(
        agents_listed(&world).len(),
        1,
        "commands know only agents with a pane"
    );

    world.call(
        "terminal.report",
        json!({"terminal": child, "state": "blocked"}),
    );
    window.wait_for("! blocked");

    assert!(world.run(&["pane", "close", &pane]).status.success());
    wait_until("the child ended too", || has_ended(&world, &child));
    window.wait_without("↳");
}

#[test]
fn a_child_goes_on_in_the_background_when_it_outlives_its_starter() {
    let Some((world, window, pane, terminal)) = desk("child-orphan") else {
        return;
    };
    let child = starts(&world, &window, &terminal, "--outlive-parent codex");
    window.wait_for("↳");
    assert!(world.run(&["pane", "close", &pane]).status.success());
    window.wait_for("BACKGROUND");
    window.wait_without("↳");
    let listed = world.result(&["agent", "list"]);
    assert_eq!(
        listed["detached_agents"][0]["terminal_id"],
        child.as_str(),
        "{listed}"
    );
    assert!(!has_ended(&world, &child));
}

#[test]
fn a_person_writes_to_a_child_without_leaving_the_tab() {
    let Some((world, window, _, terminal)) = desk("child-peek") else {
        return;
    };
    let child = starts(&world, &window, &terminal, "codex");
    window.wait_for("↳");
    assert!(world.run(&["agent", "focus", &child]).status.success());
    window.wait_for("Message to codex");
    window.wait_for("codex · idle · from claude");

    window.types("run the tests\r");
    window.wait_for("got: run the tests");
    window.types("\t");
    window.wait_for("back to the text");
    window.types("by keys\r");
    window.wait_for("got: by keys");
    window.types("\t");
    window.wait_for("keys to the program");

    // What was not sent stays, also when the box closes.
    window.types("for later\x1b");
    window.wait_without("from claude");
    assert!(world.run(&["agent", "focus", &child]).status.success());
    window.wait_for("for later");

    // A question comes first: the text waits.
    world.call(
        "terminal.report",
        json!({"terminal": child, "state": "blocked"}),
    );
    window.wait_for("codex · blocked");
    window.types("\r");
    window.wait_for("to answer with keys");
    window.wait_for("for later");
}

#[test]
fn a_child_can_be_kept_as_a_tab_and_sent_back() {
    let Some((world, window, _, terminal)) = desk("child-keep") else {
        return;
    };
    let child = starts(&world, &window, &terminal, "codex");
    window.wait_for("↳");
    assert!(world.run(&["agent", "focus", &child]).status.success());
    window.wait_for("Message to codex");
    window.types(&format!("{PREFIX}t"));
    window.wait_without("↳");
    let record = || world.call("terminal.get", json!({"terminal": child}));
    wait_until("it has a pane", || agents_listed(&world).len() == 2);
    assert_eq!(record()["die_with_parent"], false);
    assert_eq!(record()["labels"]["apollo.untied"], "1");
    window.types("in its tab\r");
    window.wait_for("got: in its tab");

    let agents = agents_listed(&world);
    let kept = agents
        .iter()
        .find(|agent| agent["terminal_id"] == child.as_str())
        .unwrap();
    let kept = kept["pane_id"].as_str().unwrap();
    assert!(world.run(&["agent", "detach", kept]).status.success());
    window.wait_for("↳");
    window.wait_without("BACKGROUND");
    wait_until("it ends with its starter again", || {
        record()["die_with_parent"] == true
    });
    assert_eq!(record()["labels"]["apollo.untied"], Value::Null);
    assert_eq!(
        record()["labels"]["apollo.pane"],
        Value::Null,
        "nobody gives it a pane again"
    );
}

#[test]
fn a_child_can_be_interrupted_named_and_ended() {
    let Some((world, window, _, terminal)) = desk("child-end") else {
        return;
    };
    let child = starts(&world, &window, &terminal, "codex bytes");
    window.wait_for("↳");
    world.api("agent.interrupt", json!({"target": child}));
    let bytes = world.root.join("h/bytes");
    wait_until("it got the key that stops it", || {
        std::fs::read(&bytes).is_ok_and(|bytes| bytes.contains(&0x1b))
    });
    assert!(world
        .run(&["agent", "rename", &child, "tests"])
        .status
        .success());
    window.wait_for("↳");
    wait_until("the list has its name", || {
        list(&window)
            .iter()
            .any(|row| row.contains("↳") && row.contains("tests"))
    });
    assert!(world.run(&["agent", "stop", &child]).status.success());
    wait_until("it ended", || has_ended(&world, &child));
    window.wait_without("↳");
}

#[test]
fn an_agent_starts_from_the_list_of_the_installed_ones() {
    let Some((world, window, ..)) = desk("start-list") else {
        return;
    };
    window.types(&format!("{PREFIX}C"));
    window.wait_for("INSTALLED");
    window.wait_for("NOT INSTALLED");
    window.types("codex");
    window.wait_without("Claude Code");
    window.types("\r");
    wait_until("it runs in a tab of its own", || {
        agents_listed(&world).len() == 2
    });
    window.wait_without("NOT INSTALLED");
    let agents = agents_listed(&world);
    let started = agents
        .iter()
        .find(|agent| agent["agent"] == "codex")
        .unwrap();
    assert_eq!(started["focused"], true, "{started}");
    // As every key after the prefix, this one keeps the control mode.
    window.types("\x1b");
    window.wait_without("Control Mode");
    window.types("hello\r");
    window.wait_for("got: hello");
}
