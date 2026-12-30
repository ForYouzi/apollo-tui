//! Events: every process hears what any process did, once, with the real program on a real core.
#![cfg(unix)]

#[path = "support/subscriber.rs"]
mod subscriber;
#[path = "support/world.rs"]
mod world;

use serde_json::{json, Value};
use subscriber::Subscriber;
use world::{wait_until, Window, World};

/// Long enough for an event that comes twice to be seen.
const QUIET: std::time::Duration = std::time::Duration::from_millis(700);

/// Starts the control mode, which `Esc` ends.
const CONTROL: &str = "\x11";

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

/// Waits for these events, and for nothing more. Every subscriber must hear the same.
fn heard(what: &str, subscribers: &[Subscriber], expected: &str) -> Vec<Value> {
    let expected = sorted(expected.split_whitespace().map(str::to_owned).collect());
    let deadline = std::time::Instant::now() + world::PATIENCE;
    while subscribers
        .iter()
        .any(|one| one.names().len() < expected.len())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(QUIET);
    let all: Vec<_> = subscribers.iter().map(Subscriber::take).collect();
    for events in &all {
        let names = events
            .iter()
            .map(|event| event["event"].as_str().unwrap().to_owned());
        assert_eq!(sorted(names.collect()), expected, "{what}: {events:#?}");
    }
    let text = |events: &[Value]| sorted(events.iter().map(Value::to_string).collect());
    for other in &all[1..] {
        assert_eq!(text(&all[0]), text(other), "{what}");
    }
    all[0].clone()
}

const FOCUS: &str = "workspace_focused tab_focused pane_focused";

/// What v0.5.8 tells for the same calls.
fn every_change_is_told_once(world: &World, first: bool) {
    let folder = world.root.to_str().unwrap();
    let subscribers = [Subscriber::start(world, &[]), Subscriber::start(world, &[])];
    let step = |method: &str, params: Value, expected: &str| {
        let result = world.api(method, params);
        (result, heard(method, &subscribers, expected))
    };
    const MADE: &str = "workspace_created tab_created pane_created layout_updated";
    // The first workspace gets the focus unasked.
    let focus = if first { FOCUS } else { "" };
    let (made, events) = step(
        "workspace.create",
        json!({"cwd": folder, "label": "one"}),
        &format!("{MADE} {focus}"),
    );
    let one = made["workspace"]["workspace_id"].as_str().unwrap();
    let pane = made["root_pane"]["pane_id"].as_str().unwrap();
    let tab = made["tab"]["tab_id"].as_str().unwrap();
    let created = events
        .iter()
        .find(|event| event["event"] == "workspace_created")
        .unwrap();
    assert_eq!(created["data"]["workspace"], made["workspace"]);
    let (made, _) = step(
        "workspace.create",
        json!({"cwd": folder, "focus": true}),
        &format!("{MADE} {FOCUS}"),
    );
    let two = made["workspace"]["workspace_id"].as_str().unwrap();
    step(
        "workspace.rename",
        json!({"workspace_id": one, "label": "renamed"}),
        "workspace_renamed",
    );
    step("workspace.focus", json!({"workspace_id": one}), FOCUS);
    step(
        "workspace.report_metadata",
        json!({"workspace_id": one, "source": "test", "tokens": {"key": "value"}}),
        "workspace_metadata_updated",
    );
    let (made, _) = step(
        "tab.create",
        json!({"workspace_id": one, "label": "more"}),
        "tab_created pane_created layout_updated",
    );
    let more = made["tab"]["tab_id"].as_str().unwrap();
    step(
        "tab.move",
        json!({"tab_id": more, "insert_index": 0}),
        "tab_moved",
    );
    step(
        "tab.rename",
        json!({"tab_id": more, "label": "other"}),
        "tab_renamed",
    );
    step("tab.focus", json!({"tab_id": more}), FOCUS);
    step("tab.focus", json!({"tab_id": tab}), FOCUS);
    let (made, _) = step(
        "pane.split",
        json!({"target_pane_id": pane, "direction": "right"}),
        "pane_created layout_updated",
    );
    let split = made["pane"]["pane_id"].as_str().unwrap();
    step("pane.focus", json!({"pane_id": split}), FOCUS);
    step("pane.focus", json!({"pane_id": pane}), FOCUS);
    step(
        "layout.set_split_ratio",
        json!({"tab_id": tab, "path": [], "ratio": 0.3}),
        "layout_updated",
    );
    step(
        "pane.move",
        json!({"pane_id": split, "destination": {"type": "new_tab"}}),
        "tab_created pane_moved layout_updated layout_updated",
    );
    let (moved, _) = step(
        "pane.move",
        json!({"pane_id": split, "destination": {"type": "new_workspace"}}),
        "workspace_created tab_created tab_closed pane_moved layout_updated",
    );
    let ends = moved["move_result"]["pane"]["pane_id"].as_str().unwrap();
    let (_, events) = step(
        "pane.send_input",
        json!({"pane_id": ends, "text": "exit", "keys": ["enter"]}),
        "pane_exited",
    );
    assert_eq!(events[0]["data"]["pane_id"], ends);
    step(
        "layout.apply",
        json!({"workspace_id": one, "root": {"type": "pane"}}),
        "tab_created pane_created layout_updated",
    );
    step("pane.close", json!({"pane_id": pane}), "pane_closed");
    step("tab.close", json!({"tab_id": more}), "tab_closed");
    step(
        "workspace.close",
        json!({"workspace_id": two}),
        "workspace_closed",
    );
}

#[test]
fn a_command_without_a_window_tells_every_process_once() {
    let Some(world) = World::new("alone") else {
        return;
    };
    every_change_is_told_once(&world, true);
}

#[test]
fn a_command_beside_two_windows_tells_every_process_once() {
    let Some(world) = World::new("wins") else {
        return;
    };
    let _one = Window::open_known(&world);
    let _two = Window::open_known(&world);
    every_change_is_told_once(&world, false);
}

#[test]
fn what_a_person_does_in_a_window_is_told_once() {
    let Some(world) = World::new("keys") else {
        return;
    };
    world.api("workspace.create", json!({"cwd": world.root}));
    let first = Window::open_known(&world);
    let _second = Window::open_known(&world);
    let subscribers = [
        Subscriber::start(&world, &[]),
        Subscriber::start(&world, &[]),
    ];
    // Both windows open the only tab, and only one of them goes to the new one.
    first.types(&format!("{CONTROL}c"));
    let events = heard(
        "a new tab",
        &subscribers,
        &format!("tab_created pane_created layout_updated {FOCUS}"),
    );
    let tab = |name: &str| {
        let event = events.iter().find(|event| event["event"] == name).unwrap();
        let data = &event["data"];
        let id = data["tab_id"].as_str();
        id.or_else(|| data["tab"]["tab_id"].as_str()).unwrap()
    };
    assert_eq!(tab("tab_created"), tab("tab_focused"));
    // Where the focus falls when something ends is not told.
    // Nothing may be typed right behind the escape, or both are one key.
    first.wait_for("Control Mode");
    first.types("\x1b");
    first.wait_without("Control Mode");
    first.types("exit\r");
    heard("the end of its shell", &subscribers, "pane_exited");
}

/// Keeps a process from running until this is dropped.
struct Stopped(i32);

impl Stopped {
    fn new(pid: u32) -> Self {
        // SAFETY: the process was started by this test and nobody waited for it.
        unsafe { libc::kill(pid as i32, libc::SIGSTOP) };
        Self(pid as i32)
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { libc::kill(self.0, libc::SIGCONT) };
    }
}

#[test]
fn a_subscriber_that_lost_its_connection_hears_what_changed_meanwhile() {
    let Some(world) = World::new("lost") else {
        return;
    };
    let folder = world.root.to_str().unwrap();
    let create = |label: &str| {
        let made = world.api("workspace.create", json!({"cwd": folder, "label": label}));
        made["workspace"]["workspace_id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (kept, closed) = (create("kept"), create("closed"));
    let lost = Subscriber::start(&world, &[]);
    let other = Subscriber::start(&world, &[]);
    world.api(
        "workspace.rename",
        json!({"workspace_id": kept, "label": "before"}),
    );
    wait_until("the first change is heard", || {
        lost.names() == ["workspace_renamed"] && other.names() == ["workspace_renamed"]
    });
    lost.take();

    let stopped = Stopped::new(lost.id());
    // Its connection is a process that it started.
    let line = std::process::Command::new("pkill")
        .args(["-KILL", "-P", &lost.id().to_string(), "apollo-core"])
        .status()
        .unwrap();
    assert!(line.success(), "no connection to cut");
    let new = create("new");
    world.api(
        "workspace.rename",
        json!({"workspace_id": kept, "label": "after"}),
    );
    world.api("workspace.close", json!({"workspace_id": closed}));
    // It is over before anybody can hear it.
    let short = create("short");
    world.api("workspace.close", json!({"workspace_id": short}));
    drop(stopped);

    wait_until("the changes are heard", || lost.names().len() >= 6);
    world.api(
        "workspace.rename",
        json!({"workspace_id": new, "label": "live"}),
    );
    wait_until("it hears again", || {
        lost.names()
            .iter()
            .filter(|name| *name == "workspace_renamed")
            .count()
            == 2
    });
    std::thread::sleep(QUIET);
    let events = lost.take();
    let about = |name: &str| -> Vec<&str> {
        let data = events.iter().filter(|event| event["event"] == name);
        data.map(|event| {
            let data = &event["data"];
            let id = data["workspace_id"].as_str();
            id.or_else(|| data["workspace"]["workspace_id"].as_str())
                .unwrap()
        })
        .collect()
    };
    assert_eq!(about("workspace_created"), [new.as_str()], "{events:#?}");
    assert_eq!(about("workspace_closed"), [closed.as_str()], "{events:#?}");
    assert_eq!(about("workspace_renamed"), [kept.as_str(), new.as_str()]);
    // The other one lost nothing, and hears nothing twice because of it.
    let mut names = other.names();
    names.retain(|name| name == "workspace_created" || name == "workspace_closed");
    assert_eq!(names.len(), 4);
}

#[test]
fn output_scrolling_and_the_end_of_a_program_are_told() {
    let Some(world) = World::new("out") else {
        return;
    };
    let made = world.api("workspace.create", json!({"cwd": world.root}));
    let pane = made["root_pane"]["pane_id"].as_str().unwrap();
    let split = world.api(
        "pane.split",
        json!({"target_pane_id": pane, "direction": "right"}),
    );
    let split = split["pane"]["pane_id"].as_str().unwrap();
    let regex = json!({"type": "regex", "value": "^out-[0-9]+$"});
    let subscriptions = [
        json!({"type": "pane.output_matched", "pane_id": pane, "source": "recent", "match": regex}),
        json!({"type": "pane.exited"}),
        json!({"type": "layout.updated"}),
    ];
    let subscribers = [
        Subscriber::start(&world, &subscriptions),
        Subscriber::start(&world, &subscriptions),
    ];
    let send = |pane: &str, text: &str| {
        let keys = json!({"pane_id": pane, "text": text, "keys": ["enter"]});
        world.api("pane.send_input", keys);
    };
    send(split, "echo out-1");
    send(pane, "echo out-$((40 + 2))");
    let events = heard("the output", &subscribers, "pane.output_matched");
    assert_eq!(events[0]["data"]["pane_id"], pane);
    assert_eq!(events[0]["data"]["matched_line"], "out-42");
    send(split, "exit");
    let events = heard("the end", &subscribers, "pane_exited layout_updated");
    assert_eq!(events[0]["data"]["pane_id"], split);

    let window = Window::open_known(&world);
    let scroll = [json!({"type": "pane.scroll_changed", "pane_id": pane})];
    let subscribers = [Subscriber::start(&world, &scroll)];
    send(pane, "seq 1 200");
    wait_until("the output is there", || {
        let read = world.api("pane.read", json!({"pane_id": pane, "source": "recent"}));
        read["read"]["text"].as_str().unwrap().contains("\n200\n")
    });
    std::thread::sleep(QUIET);
    subscribers[0].take();
    world.api(
        "pane.scroll",
        json!({"pane_id": pane, "offset_from_bottom": 7}),
    );
    let events = heard("the scrolling", &subscribers, "pane.scroll_changed");
    assert_eq!(
        events[0]["data"]["scroll"]["offset_from_bottom"], 7,
        "{events:#?}"
    );
    drop(window);
}

#[test]
fn events_wait_answers_with_the_status_that_another_process_reports() {
    let Some(world) = World::new("wait") else {
        return;
    };
    let made = world.api("workspace.create", json!({"cwd": world.root}));
    let pane = made["root_pane"]["pane_id"].as_str().unwrap();
    let _window = Window::open_known(&world);
    let subscription = json!({"type": "pane.agent_status_changed", "pane_id": pane,
                              "agent_status": "working"});
    let subscribers = [Subscriber::start(&world, &[subscription])];
    let wait = |status: &str, timeout_ms: u64| {
        let params = json!({"timeout_ms": timeout_ms, "match_event": {
            "event": "pane_agent_status_changed", "pane_id": pane, "agent_status": status}});
        let mut command = world.apollo(&["api", "call", "events.wait", &params.to_string()]);
        command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let waits = wait("working", 30_000);
    let report = |state: &str, seq: u64| {
        world.api(
            "pane.report_agent",
            json!({"pane_id": pane, "source": "test",
            "agent": "claude", "state": state, "seq": seq}),
        );
    };
    report("idle", 1);
    report("working", 2);
    let answer = waits.wait_with_output().unwrap();
    assert!(answer.status.success(), "{answer:?}");
    let answer: Value = serde_json::from_slice(&answer.stdout).unwrap();
    let event = &answer["result"]["event"];
    assert_eq!(event["data"]["agent_status"], "working", "{answer}");
    let events = heard("the status", &subscribers, "pane.agent_status_changed");
    assert_eq!(events[0]["data"]["pane_id"], pane);

    let answer = wait("blocked", 200).wait_with_output().unwrap();
    assert_eq!(answer.status.code(), Some(1));
    let said = String::from_utf8(answer.stderr).unwrap();
    assert!(said.contains("\"timeout\""), "{said}");
}

#[test]
fn a_time_that_is_over_is_told_once_though_every_process_sees_it() {
    let Some(world) = World::new("ttl") else {
        return;
    };
    let windows = [Window::open(&world, &[]), Window::open(&world, &[])];
    windows.iter().for_each(|window| window.wait_for("$"));
    let list = world.result(&["workspace", "list"]);
    let workspace = list["workspaces"][0]["workspace_id"].as_str().unwrap();
    let subscribers = [
        Subscriber::start(&world, &[]),
        Subscriber::start(&world, &[]),
    ];
    world.api(
        "workspace.report_metadata",
        json!({
            "workspace_id": workspace, "source": "user:test",
            "tokens": {"build": "green"}, "ttl_ms": 2000,
        }),
    );
    heard("the token", &subscribers, "workspace_metadata_updated");
    heard("its end", &subscribers, "workspace_metadata_updated");
}
