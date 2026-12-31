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

fn program(world: &World, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;

    let file = world.root.join("h/bin").join(name);
    std::fs::write(&file, script).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A window with `claude` in its only pane. Gives the pane and its terminal too.
fn desk(name: &str) -> Option<(World, Window, String, String)> {
    desk_with(name, "claude")
}

/// The same, with a `claude` that writes all it gets to `h/bytes`.
fn listening_desk(name: &str) -> Option<(World, Window, String, String)> {
    desk_with(name, "claude bytes")
}

fn desk_with(name: &str, line: &str) -> Option<(World, Window, String, String)> {
    let world = World::new(name)?;
    // A login shell could put another `claude` in front of the one below.
    world.configure(&format!(
        "onboarding = false\n[terminal]\nshell_mode = \"non_login\"\ndefault_shell = {:?}\n\
         [ui]\nsidebar_start_collapsed = false\n",
        world.root.join("h/bin/shell")
    ));
    let folder = world.root.join("h/bin");
    std::fs::create_dir_all(&folder).unwrap();
    for agent in ["claude", "codex"] {
        program(&world, agent, AGENT);
    }
    // It asks something first, once a test says so.
    let shell = "#!/bin/sh\n[ -f \"$HOME/asks-now\" ] && asks\nexec /bin/sh \"$@\"\n";
    program(&world, "shell", shell);
    let window = Window::open_known(&world);
    let pane = world.result(&["pane", "current"])["pane"].take();
    let text = |name: &str| pane[name].as_str().unwrap().to_owned();
    let (pane, terminal) = (text("pane_id"), text("terminal_id"));
    window.types(&format!("{line}\r"));
    wait_until("claude is known", || {
        world.run(&["agent", "get", &pane]).status.success()
    });
    Some((world, window, pane, terminal))
}

/// Lets the agent in the window start another one, and gives the terminal of that.
fn starts(world: &World, window: &Window, starter: &str, line: &str) -> String {
    new_child(world, starter, || window.types(&format!("start {line}\r")))
}

/// Starts a program as that agent would, whatever the agent does now.
fn started(world: &World, starter: &str, words: &[&str]) -> String {
    new_child(world, starter, || {
        let run = ["run", "--bg", "--no-notify", "--parent", starter];
        world.core(&[&run, words].concat());
    })
}

/// Puts a child in the box over the tab.
fn look_at(world: &World, window: &Window, child: &str) {
    assert!(world.run(&["agent", "focus", child]).status.success());
    window.wait_for("from ~ · ~ #1");
}

/// What the `claude` of a listening desk got.
fn heard(world: &World) -> String {
    let bytes = std::fs::read(world.root.join("h/bytes")).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn new_child(world: &World, starter: &str, start: impl FnOnce()) -> String {
    let known = children(world, starter);
    start();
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

/// Clicks on `text` in the list, or in the menu over it.
fn click(window: &Window, button: u8, text: &str) {
    let screen = window.screen();
    let at = screen.lines().enumerate().find_map(|(y, line)| {
        let (tab, row) = line.split_once('│')?;
        let x = tab.chars().count() + 1 + row.split_once(text)?.0.chars().count();
        Some((x + 1, y + 1))
    });
    let (x, y) = at.unwrap_or_else(|| panic!("no {text} on:\n{screen}"));
    let at = format!("\x1b[<{button};{x};{y}");
    window.types(&format!("{at}M{at}m"));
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
    // Its status can come a moment after its row.
    wait_until("its row says how it is", || {
        let rows = list(&window);
        rows.iter()
            .zip(rows.iter().skip(1))
            .any(|(row, below)| row.contains('↳') && below.contains("Idle"))
    });
    let rows = list(&window);
    let at = |text: &str| rows.iter().position(|row| row.contains(text));
    let (starter, below) = (at("~ #1").unwrap(), at("↳").unwrap());
    assert_eq!(below, starter + 2, "{rows:#?}");
    assert!(
        rows[below].contains("codex") && rows[below + 1].contains("Idle"),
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
    window.wait_for("Needs you");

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
    window.wait_for("codex · idle · from ~ · ~ #1");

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
    window.wait_without("from ~ · ~ #1");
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

/// Its own program is in front all the time, and is no agent at first. A report without a name is
/// about the agent that was seen there.
#[test]
fn a_child_that_becomes_an_agent_late_is_known_by_its_kind() {
    let Some((world, window, _, terminal)) = desk("child-late") else {
        return;
    };
    let child = started(&world, &terminal, &["sh", "-c", "sleep 3; exec codex"]);
    window.wait_for("↳");
    look_at(&world, &window, &child);
    window.wait_for("codex · idle");
    world.call(
        "terminal.report",
        json!({"terminal": child, "state": "blocked"}),
    );
    window.wait_for("codex · blocked");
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
    // Control mode goes on after every command.
    window.types("\x1b");
    window.wait_without("Control Mode");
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
fn a_child_with_a_tab_comes_back_after_a_stop() {
    let Some((world, window, _, terminal)) = desk("child-stop") else {
        return;
    };
    let child = started(&world, &terminal, &["codex"]);
    window.wait_for("↳");
    let keep = || world.terminal(&child)["keep"].take();
    assert_eq!(keep(), false);
    let kept = world.result(&["agent", "reattach", &child]);
    assert_eq!(keep(), true);
    // Under its starter it ends as before.
    let pane = kept["agent"]["pane_id"].as_str().unwrap();
    assert!(world.run(&["agent", "detach", pane]).status.success());
    wait_until("it is not kept any more", || keep() == false);
    assert!(world.run(&["agent", "reattach", &child]).status.success());

    assert!(world.run(&["server", "stop"]).status.success());
    let panes = world.result(&["pane", "list"]);
    let mut panes = panes["panes"].as_array().unwrap().iter();
    assert!(panes.any(|pane| pane["terminal_id"] == child.as_str()));
}

#[test]
fn an_agent_that_lost_its_starter_comes_back_after_a_stop() {
    let Some((world, window, pane, terminal)) = desk("orphan-stop") else {
        return;
    };
    let child = started(&world, &terminal, &["--outlive-parent", "codex"]);
    window.wait_for("↳");
    assert!(world.run(&["pane", "close", &pane]).status.success());
    window.wait_for("BACKGROUND");
    // Long before the next repair.
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(world.terminal(&child)["keep"], true);

    assert!(world.run(&["server", "stop"]).status.success());
    assert_eq!(world.state(&world.session), "stopped");
    let listed = world.result(&["agent", "list"]);
    assert!(
        world
            .try_call("terminal.get", json!({"terminal": child}))
            .is_ok(),
        "{listed}"
    );
}

#[test]
fn a_stop_takes_an_agent_without_a_pane_for_ours() {
    let Some((world, window, pane, terminal)) = desk("orphan-ours") else {
        return;
    };
    let child = started(&world, &terminal, &["--keep", "--outlive-parent", "codex"]);
    window.wait_for("↳");
    assert!(world.run(&["pane", "close", &pane]).status.success());
    window.wait_for("BACKGROUND");
    wait_until("its starter is forgotten", || {
        world
            .try_call("terminal.get", json!({"terminal": terminal}))
            .is_err()
    });
    let labels = world.terminal(&child)["labels"].take();
    assert!(labels["apollo.pane"].is_null(), "{labels}");
    let stopped = world.run(&["server", "stop"]);
    assert!(
        stopped.status.success() && stopped.stderr.is_empty(),
        "{stopped:?}"
    );
    assert_eq!(world.state(&world.session), "stopped");
}

/// What the desktop was asked to show.
fn told() -> Vec<String> {
    let mut asked = world::own_folders::asked_of_the_desktop();
    asked.retain(|line| line.starts_with("terminal-notifier") || line.starts_with("notify-send"));
    asked
}

#[test]
fn a_child_that_asks_calls_the_person_once() {
    let Some((world, first, pane, terminal)) = desk("child-asks") else {
        return;
    };
    let file = world.root.join("c/apollo/config.toml");
    let more = "\n[ui.toast]\ndelivery = \"system\"\ndelay_seconds = 0\n";
    let config = std::fs::read_to_string(&file)
        .or_else(|_| std::fs::read_to_string(world.root.join("c/apollo-dev/config.toml")));
    world.configure(&format!("{}{more}", config.unwrap()));
    assert!(world.run(&["server", "reload-config"]).status.success());
    let workspace = pane.split_once(':').unwrap().0;
    for args in [
        ["workspace", "rename", workspace, "shop"],
        ["tab", "rename", &format!("{workspace}:t1"), "login"],
    ] {
        assert!(world.run(&args).status.success());
    }
    let made = world.run(&["tab", "create", "--workspace", workspace, "--no-focus"]);
    assert!(made.status.success());
    let child = started(&world, &terminal, &["--name", "tests", "codex"]);
    first.wait_for("tests");
    let second = Window::open_known(&world);
    second.wait_for("tests");
    second.types("\x1b[O");
    first.types("\x1b[I");
    std::thread::sleep(std::time::Duration::from_secs(1));

    let tell = |state: &str| {
        world.call(
            "terminal.report",
            json!({"terminal": child, "state": state}),
        );
    };
    tell("working");
    tell("blocked");
    wait_until("the person is called", || !told().is_empty());
    // Time for a second one, and for its end, which is no news.
    tell("working");
    tell("done");
    std::thread::sleep(std::time::Duration::from_secs(3));
    let told = told();
    assert_eq!(told.len(), 1, "{told:#?}");
    for part in ["tests needs you", "shop", "login"] {
        assert!(told[0].contains(part), "{told:#?}");
    }
}

#[test]
fn only_a_person_is_asked_before_children_end() {
    let Some((world, window, pane, terminal)) = desk("child-ask-close") else {
        return;
    };
    let made = world.run(&["tab", "create", "--no-focus"]);
    assert!(made.status.success());
    let child = started(&world, &terminal, &["codex"]);
    window.wait_for("↳");
    world.call(
        "terminal.report",
        json!({"terminal": child, "state": "working"}),
    );
    wait_until("it works", || {
        let rows = list(&window);
        let mut pairs = rows.iter().zip(rows.iter().skip(1));
        pairs.any(|(row, below)| row.contains("↳") && below.contains("Working"))
    });
    window.types(&format!("{PREFIX}x"));
    window.wait_for("1 agent started here is not done and ends too.");
    window.types("\x1b");
    window.wait_without("ends too");
    assert!(!has_ended(&world, &terminal));

    assert!(world.run(&["pane", "close", &pane]).status.success());
    wait_until("both ended", || {
        has_ended(&world, &terminal) && has_ended(&world, &child)
    });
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
fn an_agent_without_a_pane_gets_its_name_in_the_window() {
    let Some((world, window, pane, terminal)) = desk("child-rename") else {
        return;
    };
    let child = started(&world, &terminal, &["--name", "given", "codex"]);
    let rename = |from: &str, name: &str| {
        window.wait_for(from);
        click(&window, 2, from);
        window.wait_for("Rename agent");
        click(&window, 0, "Rename agent");
        window.wait_for("rename agent");
        // The field has the name of now.
        window.types(&format!("{}{name}\r", "\x7f".repeat(12)));
        window.wait_without("rename agent");
    };
    let named = |name: &str| {
        wait_until(name, || list(&window).iter().any(|row| row.contains(name)));
    };
    rename("given", "tests");
    named("tests");
    // Without a name of its own it has the one of its starter again.
    rename("tests", "");
    named("given");

    assert!(world
        .run(&["workspace", "create", "--no-focus"])
        .status
        .success());
    assert!(world.run(&["agent", "detach", &pane]).status.success());
    window.wait_for("BACKGROUND");
    rename("claude", "boss");
    named("boss");
    assert!(!has_ended(&world, &child));

    // The same with the keys of the list.
    window.types(&format!("{PREFIX}w"));
    let is_selected = || {
        let rows = list(&window);
        rows.iter()
            .any(|row| row.contains('>') && row.contains("boss"))
    };
    for _ in 0..12 {
        if is_selected() {
            break;
        }
        window.types("\x1b[B");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert!(is_selected(), "{}", window.screen());
    window.types("r");
    window.wait_for("rename agent");
    window.types(&format!("{}chief\r", "\x7f".repeat(12)));
    named("chief");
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
    wait_until("it is in front", || {
        let agents = agents_listed(&world);
        let mut agents = agents.iter();
        agents.any(|agent| agent["agent"] == "codex" && agent["focused"] == true)
    });
    // As every key after the prefix, this one keeps the control mode.
    window.types("\x1b");
    window.wait_without("Control Mode");
    window.types("hello\r");
    window.wait_for("got: hello");
}

#[test]
fn the_box_of_an_agent_that_ended_keeps_the_keys_and_the_text() {
    let Some((world, window, _, terminal)) = listening_desk("child-box-ended") else {
        return;
    };
    let child = started(&world, &terminal, &["codex"]);
    window.wait_for("↳");
    look_at(&world, &window, &child);
    window.types("half a ");
    window.wait_for("half a");
    world.call("terminal.kill", json!({"terminal": child}));
    wait_until("it ended", || has_ended(&world, &child));
    window.wait_without("↳  codex");
    window.types("message\r");
    window.wait_for("half a message");
    window.wait_for("codex · ended");

    // A person presses the key twice, as nothing seems to happen.
    window.types("\x1b");
    window.wait_without("from ~ · ~ #1");
    window.types("\x1b");
    std::thread::sleep(std::time::Duration::from_millis(1200));
    window.types("now claude");
    wait_until("claude has the keys again", || {
        heard(&world).contains("now claude")
    });
    assert_eq!(heard(&world), "now claude");
}

#[test]
fn a_program_that_is_no_agent_any_more_gets_no_text_from_the_field() {
    let Some((world, window, _, terminal)) = listening_desk("child-box-shell") else {
        return;
    };
    let child = started(&world, &terminal, &["sh", "-c", "codex; exec sh"]);
    window.wait_for("↳");
    look_at(&world, &window, &child);
    world.call("terminal.send", json!({"terminal": child, "text": "quit"}));
    window.wait_without("codex · idle");
    window.types("echo fell\r");
    window.wait_for("echo fell");
    std::thread::sleep(std::time::Duration::from_secs(1));
    let screen = world.call("terminal.read", json!({"terminal": child}));
    assert!(
        !screen["text"].as_str().unwrap().contains("echo fell"),
        "{screen}"
    );
    window.types("\x1b");
    window.wait_without("from ~ · ~ #1");
    assert_eq!(heard(&world), "");
}

#[test]
fn a_message_goes_to_no_program_that_came_in_front_meanwhile() {
    let Some((world, window, _, terminal)) = desk("child-box-front") else {
        return;
    };
    let child = started(&world, &terminal, &["sh", "-ic", "codex; exec sh -i"]);
    window.wait_for("↳");
    look_at(&world, &window, &child);
    let of = |what: &str| world.call(what, json!({"terminal": child}));
    let agent = of("terminal.get")["foreground"]["pid"].to_string();
    window.types("echo fell\r");
    window.wait_for("sending");
    let ended = std::process::Command::new("kill")
        .args(["-9", &agent])
        .status();
    assert!(ended.unwrap().success());
    window.wait_without("sending");
    window.wait_for("echo fell");
    window.wait_for("not sent");
    let screen = of("terminal.read");
    let screen = screen["text"].as_str().unwrap();
    // What codex had not read yet stands on the line of the shell. Its Enter never comes there.
    assert!(
        !screen.lines().any(|line| line.trim() == "fell"),
        "{screen}"
    );
}

#[test]
fn a_message_waits_in_the_field_until_it_is_there() {
    let Some((world, window, _, terminal)) = desk("child-box-late") else {
        return;
    };
    let child = started(&world, &terminal, &["codex"]);
    window.wait_for("↳");
    look_at(&world, &window, &child);
    let other = Window::open_known(&world);
    // Core doesn't send while a person has something half written there.
    window.types("\t");
    window.wait_for("back to the text");
    window.types("a draft");
    window.wait_for("a draft");
    window.types("\t");
    window.wait_for("keys to the program");
    window.types("the secret message\r");
    window.wait_for("sending");
    std::thread::sleep(std::time::Duration::from_secs(2));
    window.wait_for("the secret message");

    world.call("terminal.kill", json!({"terminal": child}));
    window.wait_for("codex · ended");
    window.wait_for("the secret message");
    window.wait_without("sending");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!other.screen().contains("secret"), "{}", other.screen());
}

#[test]
fn an_agent_is_not_typed_into_a_question_of_the_shell() {
    let Some((world, window, ..)) = desk("start-asks") else {
        return;
    };
    let asks = "#!/bin/sh\nread -r answer\necho \"$answer\" > \"$HOME/answer\"\n";
    program(&world, "asks", asks);
    window.types(&format!("{PREFIX}C"));
    window.wait_for("NOT INSTALLED");
    // From now on each new shell asks something first.
    std::fs::write(world.root.join("h/asks-now"), "").unwrap();
    window.types("codex\r\x1b");
    window.wait_for("was not started");
    assert!(!world.root.join("h/answer").exists());
    assert_eq!(agents_listed(&world).len(), 1);
}

#[test]
fn a_child_of_an_agent_in_the_background_is_below_it_there() {
    let Some((world, window, pane, terminal)) = desk("child-behind") else {
        return;
    };
    started(&world, &terminal, &["codex"]);
    window.wait_for("↳");
    assert!(world
        .run(&["workspace", "create", "--no-focus"])
        .status
        .success());
    assert!(world.run(&["agent", "detach", &pane]).status.success());
    window.wait_for("BACKGROUND");
    let below = || {
        let rows = list(&window);
        let at = |text: &str| rows.iter().position(|row| row.contains(text));
        at("BACKGROUND").zip(at("claude")).zip(at("↳"))
    };
    wait_until("both are in the background", || {
        below().is_some_and(|((title, claude), child)| title < claude && claude < child)
    });
    window.types(&format!("{PREFIX}g"));
    window.wait_for("└─ ↳");
    window.types("\x1b[B");
    window.wait_for("background / from claude-code");
}

#[test]
fn a_refused_place_changes_nothing_for_a_child() {
    let Some((world, window, _, terminal)) = desk("child-refused") else {
        return;
    };
    let child = started(&world, &terminal, &["codex"]);
    window.wait_for("↳");
    let refused = world.run(&["agent", "reattach", &child, "--workspace", "nope"]);
    assert!(!refused.status.success());
    let record = world.call("terminal.get", json!({"terminal": child}));
    assert_eq!(record["die_with_parent"], true, "{record}");
    assert_eq!(record["labels"]["apollo.untied"], Value::Null, "{record}");
    std::thread::sleep(std::time::Duration::from_secs(1));
    let screen = window.screen();
    assert!(
        screen.contains('↳') && !screen.contains("BACKGROUND"),
        "{screen}"
    );
}

#[test]
fn a_child_is_found_by_the_name_that_its_starter_gave() {
    let Some((world, window, pane, terminal)) = desk("child-name") else {
        return;
    };
    let child = started(&world, &terminal, &["--name", "tests", "codex"]);
    window.wait_for("tests");
    let listed = world.result(&["agent", "list"]);
    let found = listed["children"].as_array().into_iter().flatten();
    let found: Vec<_> = found
        .map(|one| {
            (
                &one["agent"]["terminal_id"],
                &one["agent"]["name"],
                &one["starter"]["name"],
            )
        })
        .collect();
    assert_eq!(
        found,
        [(&json!(child), &json!("tests"), &json!("~ · ~ #1"))],
        "{listed}"
    );
    assert!(!world
        .run(&["agent", "rename", &pane, "tests"])
        .status
        .success());
    assert!(world.run(&["agent", "focus", "tests"]).status.success());
    window.wait_for("Message to tests");
    // With a tab of its own it keeps the name.
    assert!(world.run(&["agent", "reattach", "tests"]).status.success());
    let kept = world.result(&["agent", "get", "tests"]);
    assert_eq!(kept["agent"]["terminal_id"], child.as_str(), "{kept}");
}

#[test]
fn a_child_that_lost_its_starter_unseen_is_in_the_background_later() {
    let Some((world, window, _, terminal)) = desk("child-unseen") else {
        return;
    };
    let child = started(&world, &terminal, &["--outlive-parent", "codex"]);
    window.wait_for("↳");
    window.hang_up().end();
    // Nobody of Apollo runs when it happens.
    let all = world.call("terminal.list", json!({}));
    for helper in all["terminals"].as_array().unwrap() {
        if helper["name"]
            .as_str()
            .is_some_and(|name| name.starts_with("tui-helper"))
        {
            world.call("terminal.kill", json!({"terminal": helper["address"]}));
        }
    }
    world.call("terminal.kill", json!({"terminal": terminal}));
    wait_until("claude ended", || has_ended(&world, &terminal));
    assert!(!has_ended(&world, &child));
    let window = Window::open_known(&world);
    window.wait_for("BACKGROUND");
    window.wait_for("codex");
}
