//! Agents on a real apollo-core, with no window open unless a test says so.

#![cfg(unix)]

#[path = "support/rogue.rs"]
mod rogue;
#[path = "support/slow_line.rs"]
mod slow_line;
#[path = "support/subscriber.rs"]
mod subscriber;
#[path = "support/world.rs"]
mod world;

use std::time::{Duration, Instant};

use rogue::Rogue;
use serde_json::{json, Value};
use slow_line::{line_goes_down, line_is_back, slow_line};
use subscriber::Subscriber;
use world::{wait_until, Window, World};

/// Says how it is by OSC 7501. `idle 0.3` is a prompt after which it works that long and is idle.
const AGENT: &str = r#"#!/bin/sh
app=$(basename "$0")
[ "$app" = claude ] && app=claude-code
say() { printf '\033]7501;state=%s:app=%s\007' "$1" "$app"; }
case "$1" in
  bytes) stty raw -echo; say idle; cat >> "$HOME/bytes" ;;
  stops)
    stty raw -echo; say working
    dd bs=1 count=1 2>/dev/null >"$HOME/stops"
    say idle; stty sane ;;
  '') say idle ;;
  *) say "$1" ;;
esac
while read -r state seconds; do
  [ "$state" = quit ] && exit
  say working
  sleep "${seconds:-0.2}"
  say "$state"
done
"#;

/// Says nothing: only its screen shows how it is.
const QUIET_AGENT: &str = r#"#!/bin/sh
while read -r word; do
  printf '\033[2J\033[H'
  case "$word" in
    working) echo 'thinking (esc to cancel)' ;;
    blocked) echo '│ Apply this change' ;;
    quit) exit ;;
  esac
done
"#;

/// Neither says nor shows anything.
const SILENT_AGENT: &str = "#!/bin/sh\nwhile read -r word; do [ \"$word\" = quit ] && exit; done\n";

fn world(name: &str) -> Option<World> {
    let world = World::new(name)?;
    for agent in ["claude", "codex", "copilot"] {
        program(&world, agent, AGENT);
    }
    program(&world, "gemini", QUIET_AGENT);
    Some(world)
}

fn program(world: &World, name: &str, text: &str) {
    use std::os::unix::fs::PermissionsExt;

    let folder = world.root.join("h/bin");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join(name);
    std::fs::write(&file, text).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A new workspace: its pane, and the terminal in it.
fn pane(world: &World) -> (String, String) {
    let made = world.result(&["workspace", "create", "--cwd", world.root.to_str().unwrap()]);
    let text = |name: &str| made["root_pane"][name].as_str().unwrap().to_owned();
    (text("pane_id"), text("terminal_id"))
}

/// Runs `line` in a pane, and waits until the agent in it is known.
fn run(world: &World, pane: &str, line: &str) {
    types(world, pane, line);
    let until = Instant::now() + Duration::from_secs(20);
    while !world.run(&["agent", "get", pane]).status.success() {
        if Instant::now() > until {
            let terminal = world.result(&["pane", "get", pane])["pane"]["terminal_id"].take();
            let terminal = terminal.as_str().unwrap();
            panic!("{line} is no agent. {}", world.about_terminal(terminal));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn works(world: &World, args: &[&str]) {
    let output = world.run(args);
    assert!(output.status.success(), "{args:?}: {output:?}");
}

fn types(world: &World, pane: &str, line: &str) {
    works(world, &["pane", "run", pane, line]);
}

fn agent(world: &World, target: &str) -> Value {
    world.result(&["agent", "get", target])["agent"].take()
}

fn status(world: &World, target: &str) -> String {
    agent(world, target)["agent_status"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn wait_for_status(world: &World, target: &str, wanted: &str) {
    wait_until(&format!("{target} is {wanted}"), || {
        status(world, target) == wanted
    });
}

/// The code of the error that a command must answer.
fn refused(world: &World, args: &[&str]) -> String {
    let (_, said) = world.fails(args);
    let answer: Value = serde_json::from_str(&said).unwrap_or_else(|_| panic!("{args:?}: {said}"));
    answer["error"]["code"].as_str().unwrap().to_owned()
}

/// The conversation on the label of a terminal.
fn conversation(world: &World, terminal: &str) -> Value {
    let mut record = world.call("terminal.get", json!({"terminal": terminal}));
    record["labels"]["apollo.conversation"].take()
}

fn document(world: &World, terminal: &str) -> Value {
    world.call("doc.get", json!({"name": format!("tui.agent.{terminal}")}))["value"].take()
}

/// It said it before anybody followed its terminal, and says it only once.
#[test]
fn the_progress_that_an_agent_told_before_counts() {
    let Some(world) = world("progress") else {
        return;
    };
    let text = "#!/bin/sh\nprintf '\\033]9;4;1;-1\\007'\nwhile read -r word; do :; done\n";
    program(&world, "grok", text);
    let (pane, terminal) = pane(&world);
    run(&world, &pane, "grok");
    wait_until("core knows it", || {
        world.terminal(&terminal)["progress"]["raw"] == "4;1;-1"
    });
    wait_for_status(&world, &pane, "working");
}

/// Core reads the screen of one that tells nothing. No process of Apollo has to run for that.
#[test]
fn a_person_can_ask_who_says_how_an_agent_is() {
    let Some(world) = world("explain") else {
        return;
    };
    let (first, terminal) = pane(&world);
    let (second, _) = pane(&world);
    run(&world, &first, "gemini");
    types(&world, &first, "blocked");
    wait_until("core reads its screen", || {
        world.terminal(&terminal)["status"]["state"] == "blocked"
    });
    let programs = world.programs(&world.session);
    assert_eq!(programs.len(), 2, "only the two shells run: {programs:?}");
    let explain = |pane: &str| world.json(&["agent", "explain", pane, "--json"]);
    let why = explain(&first);
    assert_eq!(
        (&why["agent"], &why["state"], &why["state_by"]),
        (&json!("gemini"), &json!("blocked"), &json!("screen"))
    );
    assert!(
        why["since_ms"].as_u64() > Some(0) && why["pid"].is_u64(),
        "{why}"
    );
    let said = world.says(&["agent", "explain", &first]);
    assert_eq!(
        said,
        "agent: gemini\nstate: blocked\ntold by: apollo-core, which reads its screen\nfor: <1m\n"
    );

    run(&world, &second, "claude");
    wait_for_status(&world, &second, "idle");
    assert_eq!(explain(&second)["state_by"], "agent");

    // Core forgets what a hook says about a plain shell.
    let (third, terminal) = pane(&world);
    let report = [
        "pane",
        "report-agent",
        &third,
        "--source",
        "someone",
        "--agent",
        "pi",
    ];
    works(&world, &[&report[..], &["--state", "working"]].concat());
    wait_until("core forgot it", || {
        world.terminal(&terminal)["status"].is_null()
    });
    let why = explain(&third);
    assert_eq!(
        (&why["state"], &why["state_by"], &why["source"]),
        (&json!("working"), &json!("hook"), &json!("someone"))
    );
}

/// The one that listens is the only program of Apollo that runs.
#[test]
fn who_listens_hears_of_agents_that_ran_before_and_of_new_ones() {
    let Some(world) = world("listen") else { return };
    let (first, terminal) = pane(&world);
    let (second, _) = pane(&world);
    let core = |terminal: &str, line: &str| {
        world.core(&["send", terminal, line]);
    };
    core(&terminal, "gemini");
    wait_until("core sees it", || {
        world.terminal(&terminal)["agent"]["kind"] == "gemini"
    });
    assert!(
        document(&world, &terminal).is_null(),
        "nobody wrote it down"
    );
    let wanted = [
        json!({"type": "pane.agent_status_changed", "pane_id": first, "agent_status": "blocked"}),
        json!({"type": "pane.agent_detected"}),
    ];
    let subscriber = Subscriber::start(&world, &wanted);
    let heard = std::cell::RefCell::new(Vec::new());
    let hears = |what: &str, pane: &str| {
        wait_until(what, || {
            let mut heard = heard.borrow_mut();
            heard.extend(subscriber.take());
            let is = |event: &Value| event["event"] == what && event["data"]["pane_id"] == pane;
            heard.iter().any(is)
        });
    };
    wait_until("it is written down", || {
        document(&world, &terminal)["kind"] == "gemini"
    });
    core(&terminal, "blocked");
    hears("pane.agent_status_changed", &first);
    let other = world.result(&["pane", "get", &second])["pane"]["terminal_id"].take();
    core(other.as_str().unwrap(), "codex");
    hears("pane_agent_detected", &second);
}

#[test]
fn a_command_waits_for_an_agent_that_only_shows_how_it_is() {
    let Some(world) = world("quiet") else { return };
    let (pane, _) = pane(&world);
    run(&world, &pane, "gemini");
    for state in ["working", "blocked"] {
        types(&world, &pane, state);
        let args = [
            "agent",
            "wait",
            &pane,
            "--until",
            state,
            "--timeout",
            "15000",
        ];
        assert_eq!(world.result(&args)["agent"]["agent_status"], state);
    }
}

#[test]
fn a_name_is_back_with_its_agent() {
    let Some(world) = world("names") else { return };
    let (first, terminal) = pane(&world);
    let (second, _) = pane(&world);
    run(&world, &first, "claude");
    run(&world, &second, "codex");
    world.json(&["agent", "rename", &first, "审查员 1"]);
    assert_eq!(
        refused(&world, &["agent", "rename", &second, "审查员 1"]),
        "agent_name_taken"
    );
    let labels = || world.terminal(&terminal)["labels"].clone();
    assert_eq!(labels()["apollo.name"], "审查员 1");
    assert_eq!(labels()["apollo.name-kind"], "claude");

    types(&world, &first, "quit");
    wait_until("claude ended", || {
        !world.run(&["agent", "get", &first]).status.success()
    });
    run(&world, &first, "codex");
    assert_eq!(agent(&world, &first)["name"], Value::Null);
    assert_eq!(
        labels()["apollo.name"],
        "审查员 1",
        "the label stays for later"
    );
    types(&world, &first, "quit");
    wait_until("codex ended", || {
        !world.run(&["agent", "get", &first]).status.success()
    });
    run(&world, &first, "claude");
    assert_eq!(agent(&world, "审查员 1")["pane_id"], first.as_str());

    // Another client gives it another name.
    world.call(
        "terminal.label",
        json!({"terminal": terminal, "labels": {"apollo.name": "writer", "apollo.name-kind": "claude"}}),
    );
    wait_until("the name of the other client", || {
        agent(&world, &first)["name"] == "writer"
    });
    world.json(&["agent", "rename", &first, "--clear"]);
    assert_eq!(agent(&world, &first)["name"], Value::Null);
    wait_until("the label is gone", || labels()["apollo.name"].is_null());
}

#[test]
fn of_two_agents_that_get_one_name_at_once_one_has_it() {
    let Some(world) = world("race") else { return };
    let panes = [pane(&world).0, pane(&world).0, pane(&world).0];
    panes.iter().for_each(|pane| run(&world, pane, "claude"));
    let renames: Vec<_> = panes
        .iter()
        .map(|pane| {
            let mut command = world.apollo(&["agent", "rename", pane, "one"]);
            command
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            command.spawn().unwrap()
        })
        .collect();
    let won = renames
        .into_iter()
        .filter_map(|mut rename| rename.wait().unwrap().success().then_some(()))
        .count();
    assert_eq!(won, 1);
    let agents = world.result(&["agent", "list"]);
    let named = agents["agents"].as_array().unwrap().iter();
    assert_eq!(named.filter(|agent| agent["name"] == "one").count(), 1);
}

#[test]
fn a_name_without_its_label_gets_it() {
    let Some(world) = world("half") else { return };
    let (pane, terminal) = pane(&world);
    run(&world, &pane, "claude");
    // The process that gave the name died before it wrote the label.
    let names = world.call("doc.get", json!({"name": "apollo.names"}));
    world.call(
        "doc.set",
        json!({"name": "apollo.names", "version": names["version"],
               "value": {"live": {"reviewer": {"terminal": terminal, "kind": "claude"}}}}),
    );
    assert_eq!(agent(&world, "reviewer")["pane_id"], pane.as_str());
    assert_eq!(
        world.terminal(&terminal)["labels"]["apollo.name"],
        "reviewer"
    );
}

#[test]
fn a_wrapped_and_a_suspended_agent_stay_the_same() {
    let Some(world) = world("wrap") else { return };
    // No system has a program of this name, which its shell could find first.
    program(&world, "own-launcher", "#!/bin/sh\n\"$@\"\n");
    let (pane, terminal) = pane(&world);
    run(&world, &pane, "own-launcher claude");
    assert_eq!(agent(&world, &pane)["agent"], "claude");
    types(&world, &pane, "quit");
    wait_until("it ended", || {
        !world.run(&["agent", "get", &pane]).status.success()
    });

    run(&world, &pane, "claude");
    let owner = || {
        // Without a window, the next command writes down what core says.
        agent(&world, &pane);
        document(&world, &terminal)["owner"]["pid"].as_u64()
    };
    wait_until("its process is known", || owner().is_some());
    let owner = owner().unwrap();
    works(&world, &["pane", "send-keys", &pane, "ctrl+z"]);
    wait_until("it is suspended", || {
        world.terminal(&terminal)["suspended"] == true
    });
    assert_eq!(status(&world, &pane), "idle");
    assert_eq!(
        refused(&world, &["agent", "prompt", &pane, "hello"]),
        "agent_not_ready"
    );
    types(&world, &pane, "fg");
    wait_until("it runs again", || {
        world.terminal(&terminal)["suspended"] != true
    });
    assert_eq!(document(&world, &terminal)["owner"]["pid"], owner);

    // SAFETY: the agent that this test started.
    unsafe { libc::kill(owner as i32, libc::SIGKILL) };
    wait_until("it is gone", || {
        !world.run(&["agent", "get", &pane]).status.success()
    });
    assert!(document(&world, &terminal)["kind"].is_null());
}

/// The command that the settings of an agent have for its hook, without what it is told.
fn hook_of(world: &World, name: &str, settings: &str) -> String {
    let settings = world.root.join("h").join(settings);
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    works(world, &["integration", "install", name]);
    let text = std::fs::read_to_string(settings).unwrap();
    let start = text.find("bash '").unwrap();
    let end = text[start..].find("' ").unwrap() + 1;
    text[start..start + end].to_owned()
}

/// Runs its hook as the real agent does: `session one` opens a conversation, and any other word
/// is a state.
fn with_hook(world: &World, name: &str, hook: &str) {
    let body = world.root.join(format!("{name}.body"));
    let text = format!(
        "while read -r word id; do
  [ \"$word\" = quit ] && exit
  printf '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"%s\"}}' \"$id\" | {hook} \"$word\"
done
"
    );
    std::fs::write(&body, text).unwrap();
    // A shell is no agent for its hook.
    let start = format!(
        "#!/bin/bash\nexec -a {name} bash '{}' \"$@\"\n",
        body.display()
    );
    program(world, name, &start);
}

#[test]
fn a_window_writes_the_hook_of_an_older_apollo_again() {
    let Some(world) = world("old-hook") else {
        return;
    };
    hook_of(&world, "claude", ".claude/settings.json");
    let script = world.root.join("h/.claude/hooks/apollo-agent-state.sh");
    let new = std::fs::read_to_string(&script).unwrap();
    let mark = "APOLLO_INTEGRATION_VERSION=";
    let line = new.lines().find(|line| line.contains(mark)).unwrap();
    let old = new.replacen(line, &format!("# {mark}1"), 1);
    std::fs::write(&script, &old).unwrap();
    works(&world, &["agent", "list"]);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        std::fs::read_to_string(&script).unwrap(),
        old,
        "a command writes none"
    );

    world.configure("onboarding = false\n[ui]\nsidebar_start_collapsed = false\n");
    let window = Window::open_known(&world);
    wait_until("the hook is new", || {
        std::fs::read_to_string(&script).unwrap() == new
    });
    // The window saw at its start that something is old, and doesn't say so any more.
    window.wait_for(" menu");
    window.wait_without("● menu");
    std::thread::sleep(Duration::from_secs(1));
    assert!(!window.screen().contains("● menu"), "{}", window.screen());
    let codex = world.root.join("h/.codex");
    assert!(!codex.exists(), "nothing else is installed");
    drop(window);

    // Without its line in the settings the person has to do it.
    std::fs::write(&script, &old).unwrap();
    std::fs::write(world.root.join("h/.claude/settings.json"), "{}\n").unwrap();
    let window = Window::open_known(&world);
    window.wait_for("● menu");
    std::thread::sleep(Duration::from_secs(1));
    window.wait_for("● menu");
    assert_eq!(std::fs::read_to_string(&script).unwrap(), old);

    let folder = if cfg!(debug_assertions) {
        "apollo-dev"
    } else {
        "apollo"
    };
    let log =
        std::fs::read_to_string(world.root.join("s").join(folder).join("apollo.log")).unwrap();
    let told = log
        .lines()
        .filter(|line| line.contains("renewed the hooks of claude"));
    let told: Vec<_> = told.collect();
    assert!(matches!(told[..], [one] if one.contains(" info ")), "{log}");
}

#[test]
fn a_hook_that_only_talks_to_core_is_heard_with_no_window_open() {
    let Some(world) = world("hooks") else { return };
    let claude = hook_of(&world, "claude", ".claude/settings.json");
    let kimi = hook_of(&world, "kimi", ".kimi-code/config.toml");
    for (name, hook) in [("claude", claude), ("kimi", kimi)] {
        with_hook(&world, name, &hook);
        let (pane, terminal) = pane(&world);
        run(&world, &pane, name);
        for id in ["one", "two"] {
            types(&world, &pane, &format!("session {id}"));
            let until = Instant::now() + Duration::from_secs(20);
            while agent(&world, &pane)["agent_session"]["value"] != id {
                let about = || world.about_terminal(&terminal);
                assert!(Instant::now() < until, "{name} {id}: {}", about());
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let known = document(&world, &terminal);
        assert_eq!(conversation(&world, &terminal), format!("{name}/two"));
        assert_eq!(known["about"], format!("{name}/two"));
        assert!(known["session"].is_null(), "only the label has it: {known}");
        assert_eq!(known["incarnation"], 2);
        if name == "kimi" {
            for state in ["working", "blocked", "working"] {
                types(&world, &pane, state);
                wait_for_status(&world, &pane, state);
            }
        }
        // The label stays, but it is about a process that is gone.
        types(&world, &pane, "quit");
        wait_until("it ended", || {
            !world.run(&["agent", "get", &pane]).status.success()
        });
        run(&world, &pane, name);
        assert!(agent(&world, &pane)["agent_session"].is_null());
    }
}

/// What the terminal of a pane says about how its agent starts again.
fn way_back(world: &World, terminal: &str) -> Value {
    let record = world.call("terminal.get", json!({"terminal": terminal}));
    let label = record["labels"]["apollo.resume"].as_str().unwrap_or("null");
    serde_json::from_str(label).unwrap()
}

/// A window writes it, and no hook has to be there.
#[test]
fn a_terminal_says_how_its_agent_starts_again() {
    let Some(world) = world("back") else { return };
    let hook = hook_of(&world, "claude", ".claude/settings.json");
    with_hook(&world, "claude", &hook);
    let (first, terminal) = pane(&world);
    let window = Window::open_known(&world);
    run(&world, &first, "claude --model opus --permission-mode plan");
    // Its hook tells the folder of its settings: not every process shows it.
    types(&world, &first, "session one");
    wait_until("its way back is known", || {
        !way_back(&world, &terminal).is_null()
    });
    let label = way_back(&world, &terminal);
    let argv = [
        "claude",
        "--model",
        "opus",
        "--permission-mode",
        "plan",
        "--resume",
    ];
    let argv = [&argv[..], &["{conversation}"]].concat();
    assert_eq!(
        (&label["agent"], &label["argv"]),
        (&json!("claude"), &json!(argv))
    );
    assert_eq!(label["pid"], document(&world, &terminal)["owner"]["pid"]);
    // A later one says it again, for itself.
    types(&world, &first, "quit");
    wait_until("it ended", || {
        !world.run(&["agent", "get", &first]).status.success()
    });
    run(&world, &first, "claude --model sonnet");
    types(&world, &first, "session two");
    wait_until("the way back of the next one is known", || {
        way_back(&world, &terminal)["argv"][2] == "sonnet"
    });

    // A person who wants a shell gets one, also from core alone.
    world.configure("onboarding = false\n[session]\nresume_agents_on_restore = false\n");
    drop(window);
    works(&world, &["server", "stop"]);
    let (second, terminal) = pane(&world);
    let _window = Window::open_known(&world);
    run(&world, &second, "claude --model opus");
    wait_until("it says that it does not come back", || {
        way_back(&world, &terminal)["argv"] == json!([])
    });
}

fn send(world: &World, pane: &str, report: &Value, seq: u64) {
    let mut args = vec![
        "pane".to_owned(),
        report["command"].as_str().unwrap().into(),
        pane.into(),
    ];
    for (name, value) in report["options"].as_object().unwrap() {
        args.extend([format!("--{name}"), value.as_str().unwrap().into()]);
    }
    if report["options"]["session-start-source"] != "select" {
        args.extend(["--seq".to_owned(), seq.to_string()]);
    }
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    works(world, &args);
}

#[test]
fn metadata_has_an_order_and_an_end() {
    let Some(world) = world("meta") else { return };
    let (pane, _) = pane(&world);
    let report = |token: &str, more: &[&str]| {
        let args = [
            &[
                "pane",
                "report-metadata",
                &pane,
                "--source",
                "test",
                "--token",
                token,
            ],
            more,
        ];
        works(&world, &args.concat());
    };
    let tokens = || world.result(&["pane", "get", &pane])["pane"]["tokens"].take();
    report("model=big", &["--seq", "5"]);
    report("model=old", &["--seq", "4"]);
    assert_eq!(tokens(), json!({"model": "big"}));
    report("short=yes", &["--seq", "6", "--ttl-ms", "1500"]);
    assert_eq!(tokens(), json!({"model": "big", "short": "yes"}));
    std::thread::sleep(Duration::from_millis(1600));
    assert_eq!(tokens(), json!({"model": "big"}));
}

#[test]
fn an_agent_starts_only_in_an_idle_shell_and_keeps_its_name_only_when_it_is_ready() {
    let Some(world) = world("start") else { return };
    let (first, _) = pane(&world);
    let (second, _) = pane(&world);
    let start = |name: &str, pane: &str, more: &[&str]| -> Vec<String> {
        let args = [
            &["agent", "start", name, "--kind", "claude", "--pane", pane],
            more,
        ]
        .concat();
        args.into_iter().map(str::to_owned).collect()
    };
    let refused =
        |args: Vec<String>| refused(&world, &args.iter().map(String::as_str).collect::<Vec<_>>());
    let args = start("reviewer", &first, &[]);
    let started = world.result(&args.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(started["agent"]["name"], "reviewer");
    assert_eq!(started["agent"]["interactive_ready"], true);
    assert_eq!(refused(start("other", &first, &[])), "agent_pane_busy");
    assert_eq!(refused(start("reviewer", &second, &[])), "agent_name_taken");

    assert_eq!(
        refused(start("asker", &second, &["--", "blocked"])),
        "agent_not_ready"
    );
    assert_eq!(agent(&world, &second)["name"], Value::Null);
    works(&world, &["pane", "send-keys", &second, "ctrl+c"]);
    wait_until("it ended", || {
        !world.run(&["agent", "get", &second]).status.success()
    });

    let slow = ["--timeout", "4000", "--", "working"];
    assert_eq!(refused(start("asker", &second, &slow)), "timeout");
    assert_eq!(agent(&world, &second)["name"], Value::Null);
    world.json(&["agent", "rename", &first, "asker"]);

    // A shell that marks its prompt shows what a person has typed there.
    let (third, _) = pane(&world);
    // Not every `sh` knows \033 in a prompt.
    let marked = r#"PS1="$(printf '\033]133;A\007ready> \033]133;B\007')""#;
    types(&world, &third, marked);
    let screen = || world.says(&["pane", "read", &third]);
    // What comes before the prompt stands before it on the screen.
    wait_until("the new prompt", || {
        screen().lines().any(|line| line.starts_with("ready>"))
    });
    works(&world, &["pane", "send-text", &third, "rm -rf build "]);
    wait_until("the unfinished line", || {
        screen().contains("ready> rm -rf build")
    });
    assert_eq!(refused(start("typed", &third, &[])), "agent_pane_busy");
    assert!(!screen().contains("build claude"));
}

/// What Apollo types would be the answer.
#[test]
fn an_agent_does_not_start_in_a_shell_that_asks_something() {
    let Some(world) = world("asks") else { return };
    let start = |pane: &str| {
        let args = ["agent", "start", "new", "--kind", "claude", "--pane", pane];
        refused(&world, &args)
    };
    let shown = |pane: &str| world.says(&["pane", "read", pane]);
    let asks = |pane: &str, line: &str| {
        types(&world, pane, line);
        wait_until("the question", || {
            shown(pane).lines().any(|line| line.starts_with("sure?"))
        });
        assert_eq!(start(pane), "agent_pane_busy", "{line}");
        assert!(!shown(pane).contains("claude"), "{}", shown(pane));
    };

    // The program of the pane is a script.
    let script = world.root.join("ask.sh");
    std::fs::write(&script, "printf 'sure? '\nread -r answer\n").unwrap();
    let (first, _) = pane(&world);
    asks(&first, &format!("exec sh '{}'", script.display()));

    // The shell asks by itself, for a line and for one key.
    let (second, _) = pane(&world);
    types(&world, &second, "PS1='plain> ' exec bash --norc");
    let waits = || shown(&second).trim_end().ends_with("plain>");
    wait_until("the other shell is there", waits);
    asks(&second, "printf 'sure? '; read -r answer");
    works(&world, &["pane", "send-keys", &second, "ctrl+c"]);
    wait_until("its prompt is back", waits);
    types(&world, &second, "clear");
    wait_until("the screen is empty", || !shown(&second).contains("sure"));
    asks(&second, "printf 'sure? '; read -r -n 1 answer");
    works(&world, &["pane", "send-keys", &second, "ctrl+c"]);
    wait_until("its prompt is back", waits);

    // At its prompt it starts one.
    let args = [
        "agent", "start", "new", "--kind", "claude", "--pane", &second,
    ];
    assert_eq!(world.result(&args)["agent"]["name"], "new");
}

/// The change of the layout runs again then, but a shell must not get the command again.
#[test]
fn an_agent_starts_once_when_the_layout_changes_meanwhile() {
    let Some(world) = world("again") else { return };
    let panes: Vec<_> = (0..5).map(|_| pane(&world).0).collect();
    let mut rogue = Rogue::start(&world);
    for (at, pane) in panes.iter().enumerate() {
        let name = format!("agent-{at}");
        let started = world.result(&["agent", "start", &name, "--kind", "claude", "--pane", pane]);
        assert_eq!(started["agent"]["name"], name.as_str(), "{started}");
    }
    assert!(rogue.stop() > 0);
}

/// A program that gets whole lines from the system would lose the end of a longer one.
#[test]
fn a_line_that_a_program_cannot_read_whole_is_refused_and_not_typed() {
    let Some(world) = world("long") else { return };
    let (pane, _) = pane(&world);
    let long = "x".repeat(5000);
    let says = |args: &[&str]| {
        let (code, said) = world.fails(args);
        let answer: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(code, 1, "{said}");
        let message = answer["error"]["message"].as_str().unwrap();
        assert!(message.contains("bytes"), "{message}");
        answer["error"]["code"].as_str().unwrap().to_owned()
    };
    let start = [
        "agent", "start", "reviewer", "--kind", "claude", "--pane", &pane,
    ];

    // This shell leaves its line to the system.
    types(&world, &pane, "PS1='plain> ' exec bash --norc --noediting");
    let shown = || String::from_utf8(world.run(&["pane", "read", &pane]).stdout).unwrap();
    wait_until("the other shell is there", || {
        shown().trim_end().ends_with("plain>")
    });
    let started = says(&[&start[..], &["--", &long]].concat());
    assert_eq!(started, "agent_start_input_failed");
    assert!(!world.run(&["agent", "get", &pane]).status.success());

    types(&world, &pane, "cat");
    assert_eq!(says(&["pane", "run", &pane, &long]), "pane_send_failed");
    assert_eq!(
        says(&["pane", "send-text", &pane, &long]),
        "pane_send_failed"
    );
    assert!(!shown().contains("xx"), "{}", shown());
    works(&world, &["pane", "send-keys", &pane, "ctrl+d"]);

    // Nothing is left of it: the name is free, and the shell has an empty line.
    let started = world.result(&start);
    assert_eq!(started["agent"]["name"], "reviewer");
}

#[test]
fn a_prompt_is_typed_as_each_agent_needs_it_and_waits_for_its_turn() {
    let Some(world) = world("prompt") else { return };
    let (pane, _) = pane(&world);
    run(&world, &pane, "claude");
    let prompt = |text: &str, more: &[&str]| {
        let args = [
            &[
                "agent",
                "prompt",
                &pane,
                text,
                "--wait",
                "--timeout",
                "15000",
            ],
            more,
        ];
        world.result(&args.concat())["agent"]["agent_status"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // It is in the tab that the next window opens with.
    assert_eq!(prompt("idle 1", &[]), "idle");
    // After an error it needs a person, and takes the next message.
    assert_eq!(prompt("error 1", &["--until", "blocked"]), "blocked");
    assert_eq!(prompt("blocked 1", &["--until", "blocked"]), "blocked");
    assert_eq!(
        refused(&world, &["agent", "prompt", &pane, "more"]),
        "agent_blocked"
    );
    let wait = |state: &'static str| ["agent", "wait", &pane, "--until", state, "--timeout", "700"];
    assert_eq!(
        world.result(&wait("blocked"))["agent"]["agent_status"],
        "blocked"
    );
    assert_eq!(refused(&world, &wait("working")), "timeout");
    types(&world, &pane, "quit");

    for (name, bytes) in [("codex", "hi\r"), ("copilot", "\x1b[Ihi\r")] {
        let (pane, _) = self::pane(&world);
        run(&world, &pane, &format!("{name} bytes"));
        wait_for_status(&world, &pane, "idle");
        world.json(&["agent", "prompt", &pane, "hi"]);
        let file = world.root.join("h/bytes");
        wait_until("the prompt", || {
            std::fs::read(&file).is_ok_and(|typed| typed.ends_with(b"\r"))
        });
        assert_eq!(std::fs::read_to_string(&file).unwrap(), bytes, "{name}");
        std::fs::remove_file(&file).unwrap();
    }
}

#[test]
fn an_agent_in_the_background_goes_on_and_comes_back() {
    let Some(world) = world("back") else { return };
    let (first, _) = pane(&world);
    let (second, terminal) = pane(&world);
    program(&world, "pi", SILENT_AGENT);
    run(&world, &second, "pi");
    world.json(&["agent", "rename", &second, "worker"]);
    let session = json!({"command": "report-agent-session",
        "options": {"source": "apollo:pi", "agent": "pi", "agent-session-id": "p1",
                    "session-start-source": "startup"}});
    send(&world, &second, &session, 1);
    world.json(&["agent", "detach", "worker"]);
    let state = |state: &str| {
        json!({"command": "report-agent", "options":
        {"source": "apollo:pi", "agent": "pi", "agent-session-id": "p1", "state": state}})
    };
    send(&world, &second, &state("working"), 2);
    send(&world, &second, &state("idle"), 3);
    let detached = || {
        let agents = world.result(&["agent", "list"]);
        agents["detached_agents"]
            .get(0)
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(detached()["name"], "worker");
    assert_eq!(detached()["agent_status"], "done");

    let tab = world.result(&["pane", "get", &first])["pane"]["tab_id"].take();
    let tab = tab.as_str().unwrap();
    world.json(&[
        "agent", "reattach", "worker", "--tab", tab, "--split", "right",
    ]);
    assert_eq!(agent(&world, "worker")["terminal_id"], terminal.as_str());
    assert_eq!(conversation(&world, &terminal), "pi/p1");
    world.json(&["agent", "detach", "worker"]);
    world.json(&["agent", "stop", "worker"]);
    assert!(detached().is_null());
}

#[test]
fn an_agent_is_interrupted_with_the_key_it_knows() {
    let Some(world) = world("stop") else { return };
    let typed = |file: &str| std::fs::read(world.root.join("h").join(file)).unwrap_or_default();
    let is_there = |file: &str| world.root.join("h").join(file).exists();
    let interrupt = |target: &str| world.result(&["agent", "interrupt", target])["outcome"].take();

    let (works_now, _) = pane(&world);
    run(&world, &works_now, "claude stops");
    wait_for_status(&world, &works_now, "working");
    // Its file is there when nothing but its key ends the wait.
    wait_until("it listens", || is_there("stops"));
    assert_eq!(interrupt(&works_now), "stopped");
    assert_eq!(typed("stops"), b"\x1b");

    // Also one that has nothing to do gets its key, and one that never says how it is.
    let (idle, _) = pane(&world);
    run(&world, &idle, "claude bytes");
    wait_until("it listens", || is_there("bytes"));
    assert_eq!(interrupt(&idle), "unknown");
    wait_until("the key of an idle agent", || typed("bytes") == b"\x1b");
    let (silent, _) = pane(&world);
    program(
        &world,
        "pi",
        "#!/bin/sh\nstty raw -echo\ncat >\"$HOME/pi\"\n",
    );
    run(&world, &silent, "pi");
    wait_until("it listens", || is_there("pi"));
    assert_eq!(interrupt(&silent), "unknown");
    wait_until("the key of a silent agent", || typed("pi") == b"\x1b");
}

#[test]
fn a_job_after_an_agent_is_stopped_as_a_job() {
    let Some(world) = world("stop-job") else {
        return;
    };
    let (pane, terminal) = pane(&world);
    run(&world, &pane, "claude");
    types(&world, &pane, "quit");
    wait_until("the agent is gone", || {
        !world.run(&["agent", "get", &pane]).status.success()
    });
    program(
        &world,
        "job",
        "#!/bin/sh\ntrap 'echo ctrl+c >>\"$HOME/job\"' INT\n: >\"$HOME/job\"\n\
         while :; do sleep 0.1; done\n",
    );
    types(&world, &pane, "job");
    let job = world.root.join("h/job");
    wait_until("it listens", || job.exists());

    assert_eq!(
        refused(&world, &["agent", "interrupt", &pane]),
        "agent_not_found"
    );
    assert_eq!(std::fs::read_to_string(&job).unwrap(), "");
    let done = world.call(
        "terminal.interrupt",
        json!({"terminal": terminal, "timeout": 1}),
    );
    assert_eq!(done["key"], "ctrl+c", "{done}");
    wait_until("the key of a job", || {
        std::fs::read_to_string(&job).unwrap() == "ctrl+c\n"
    });
}

#[test]
fn a_pin_of_another_app_stays_with_its_agent() {
    let Some(world) = world("pin") else { return };
    let (pane, terminal) = pane(&world);
    run(&world, &pane, "claude");
    let label = json!({"terminal": terminal, "labels": {"apollo.pinned": "1"}});
    world.call("terminal.label", label);
    let pinned = |world: &World| {
        let agents = world.call("terminal.list", json!({"all": true}));
        let agents = agents["terminals"].as_array().unwrap().iter();
        agents
            .filter(|one| one["labels"]["apollo.pinned"] == "1")
            .count()
    };

    world.json(&["agent", "rename", &pane, "worker"]);
    assert_eq!(pinned(&world), 1);
    world.json(&["agent", "detach", "worker"]);
    world.json(&["agent", "reattach", "worker"]);
    assert_eq!(pinned(&world), 1);
    world.json(&["agent", "rename", "worker", "--clear"]);
    works(&world, &["server", "stop"]);
    world.json(&["workspace", "list"]);
    assert_eq!(pinned(&world), 1, "a stop and a start");
}

#[test]
fn an_identity_ends_with_the_process_of_the_agent() {
    let Some(world) = world("ident") else { return };
    let (pane, _) = pane(&world);
    program(&world, "pi", SILENT_AGENT);
    run(&world, &pane, "pi");
    let session = json!({"command": "report-agent-session",
        "options": {"source": "apollo:pi", "agent": "pi", "agent-session-id": "p1",
                    "session-start-source": "startup"}});
    send(&world, &pane, &session, 1);
    let identity = world.result(&["agent", "resolve", &pane])["identity"].take();
    assert_eq!(identity["session_value"], "p1");
    assert_eq!(
        identity["server_id"],
        world.call("server.status", json!({}))["core"]["id"]
    );
    let validate = json!({"identity": identity}).to_string();
    let args = ["api", "call", "agent.validate", validate.as_str()];
    works(&world, &args);
    types(&world, &pane, "quit");
    wait_until("it ended", || {
        !world.run(&["agent", "get", &pane]).status.success()
    });
    run(&world, &pane, "pi");
    assert!(world.fails(&args).1.contains("stale_identity"));
}

#[test]
fn of_two_windows_one_leads_and_one_rings() {
    let Some(world) = world("two") else { return };
    let (pane, terminal) = pane(&world);
    let windows = [Window::open(&world, &[]), Window::open(&world, &[])];
    windows.iter().for_each(|window| window.wait_for("$"));
    let shown = |window: &Window| window.shown.lock().unwrap().len();
    windows[0].types("\x1b[O");
    windows[1].types("\x1b[I");
    std::thread::sleep(Duration::from_millis(1500));

    let before = windows.each_ref().map(shown);
    types(&world, &pane, r"printf '\033]52;c;aGVsbG8=\a'");
    std::thread::sleep(Duration::from_millis(1500));
    let copies = |at: usize| {
        let shown = windows[at].shown.lock().unwrap();
        shown[before[at]..]
            .windows(5)
            .filter(|part| *part == b"\x1b]52;")
            .count()
    };
    assert_eq!([copies(0), copies(1)], [0, 1]);

    // One window keeps what is known about the agents. When it is gone, the other one does.
    let lease =
        || world.call("doc.get", json!({"name": "tui.lease.windows"}))["value"]["holder"].take();
    wait_until("one leads", || lease().is_string());
    let holder = lease();
    let pid = holder.as_str().unwrap().split_once('-').unwrap().0;
    // SAFETY: a window of this test.
    unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
    wait_until("the other one leads", || lease() != holder);
    types(&world, &pane, "gemini");
    wait_until("it writes down the agent", || {
        document(&world, &terminal)["kind"] == "gemini"
    });
}

#[test]
fn only_what_a_person_can_see_counts_as_seen() {
    let Some(world) = world("seen") else { return };
    let (first, _) = pane(&world);
    let split = world.result(&["pane", "split", &first, "--direction", "right"]);
    let agent = split["pane"]["pane_id"].as_str().unwrap().to_owned();
    let terminal = split["pane"]["terminal_id"].as_str().unwrap();
    run(&world, &agent, "claude");
    let window = Window::open_known(&world);
    window.types("\x1b[I");
    world.json(&["pane", "zoom", &first, "--on"]);
    std::thread::sleep(Duration::from_millis(500));

    // The other pane hides it.
    types(&world, &agent, "idle 0.3");
    wait_for_status(&world, &agent, "done");
    world.json(&["pane", "zoom", &first, "--off"]);
    wait_for_status(&world, &agent, "idle");

    // Its terminal is not in front of anybody.
    window.types("\x1b[O");
    std::thread::sleep(Duration::from_millis(500));
    types(&world, &agent, "idle 0.3");
    wait_for_status(&world, &agent, "done");
    window.types("\x1b[I");
    wait_for_status(&world, &agent, "idle");

    // Somebody marks it as unread elsewhere. A look that goes on doesn't undo it, a new one does.
    let turn = world.terminal(terminal)["turn"].as_u64().unwrap();
    let unread = json!({"apollo.seen": (turn - 1).to_string()});
    world.call(
        "terminal.label",
        json!({"terminal": terminal, "labels": unread}),
    );
    wait_for_status(&world, &agent, "done");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(status(&world, &agent), "done");
    window.types("\x1b[O");
    std::thread::sleep(Duration::from_millis(500));
    window.types("\x1b[I");
    wait_for_status(&world, &agent, "idle");
}

#[test]
fn a_name_goes_with_its_pane_and_through_new_conversations() {
    let Some(world) = world("move") else { return };
    let (first, terminal) = pane(&world);
    let (second, _) = pane(&world);
    run(&world, &first, "codex");
    world.json(&["agent", "rename", &first, "reviewer"]);
    assert_eq!(
        refused(&world, &["agent", "rename", &first, "w1:p7"]),
        "invalid_agent_name"
    );
    let session = |id: &str, start: &str| {
        json!({"command": "report-agent-session", "options":
        {"source": "apollo:codex", "agent": "codex", "agent-session-id": id,
         "session-start-source": start}})
    };
    for (seq, (id, start)) in [("c1", "startup"), ("c2", "clear"), ("c3", "compact")]
        .iter()
        .enumerate()
    {
        send(&world, &first, &session(id, start), seq as u64 + 1);
        assert_eq!(conversation(&world, &terminal), format!("codex/{id}"));
        assert_eq!(agent(&world, "reviewer")["terminal_id"], terminal.as_str());
    }
    let tab = world.result(&["pane", "get", &second])["pane"]["tab_id"].take();
    world.json(&[
        "pane",
        "move",
        &first,
        "--tab",
        tab.as_str().unwrap(),
        "--split",
        "right",
    ]);
    let moved = agent(&world, "reviewer");
    assert_ne!(moved["pane_id"], first.as_str());
    assert_eq!(moved["terminal_id"], terminal.as_str());
}

#[test]
fn a_command_that_waits_hears_when_the_agent_is_gone() {
    let Some(world) = world("gone") else { return };
    let (first, _) = pane(&world);
    pane(&world);
    run(&world, &first, "claude");
    let mut wait = world.apollo(&["agent", "wait", &first, "--until", "blocked"]);
    wait.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let wait = wait.spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    world.json(&["pane", "close", &first]);
    let said = wait.wait_with_output().unwrap();
    assert!(!said.status.success());
    assert!(
        String::from_utf8_lossy(&said.stderr).contains("agent_not_running"),
        "{said:?}"
    );
}

#[test]
fn closing_a_tab_can_keep_its_agents() {
    let Some(world) = world("keep") else { return };
    let (first, terminal) = pane(&world);
    pane(&world);
    let other = world.result(&["pane", "split", &first, "--direction", "right"])["pane"].take();
    run(&world, &first, "claude");
    let tab = other["tab_id"].as_str().unwrap();
    world.json(&["tab", "close", tab, "--keep-agents"]);
    let detached = world.result(&["agent", "list"])["detached_agents"].take();
    assert_eq!(detached[0]["terminal_id"], terminal.as_str());
    let shell = other["terminal_id"].as_str().unwrap();
    let live = world.core(&["ls"])["terminals"].to_string();
    assert!(
        live.contains(&format!("{terminal:?}")) && !live.contains(&format!("{shell:?}")),
        "{live}"
    );
}

#[test]
fn closing_a_tab_keeps_an_agent_that_nobody_has_seen_yet() {
    let Some(world) = world("late") else { return };
    let (first, terminal) = pane(&world);
    pane(&world);
    let tab = world.result(&["pane", "get", &first])["pane"]["tab_id"].take();
    // Somebody leads and does nothing.
    let lease = "tui.lease.windows";
    let version = || world.call("doc.get", json!({"name": lease}))["version"].clone();
    wait_until("nobody else has the lease", || {
        let far = std::time::SystemTime::UNIX_EPOCH
            .elapsed()
            .unwrap()
            .as_millis() as u64
            + 60_000;
        let value = json!({"holder": "somebody", "epoch": 99, "expires_ms": far});
        let _ = world.try_call(
            "doc.set",
            json!({"name": lease, "version": version(), "value": value, "ephemeral": true}),
        );
        // Whoever had it notices.
        std::thread::sleep(Duration::from_millis(1000));
        world.call("doc.get", json!({"name": lease}))["value"]["holder"] == "somebody"
    });
    types(&world, &first, "claude");
    wait_until("it runs", || {
        world.terminal(&terminal)["foreground"]["pid"] != world.terminal(&terminal)["pid"]
    });
    assert!(
        document(&world, &terminal)["kind"].is_null(),
        "nobody saw it"
    );

    let closed = world.result(&["tab", "close", tab.as_str().unwrap(), "--keep-agents"]);
    assert_eq!(
        closed["detached_agents"][0]["terminal_id"],
        terminal.as_str(),
        "{closed}"
    );
    assert_eq!(closed["detached_agents"][0]["agent"], "claude");
    assert_eq!(world.terminal(&terminal)["state"], "live");
}

#[test]
fn a_late_stop_ends_no_other_agent() {
    let Some(world) = world("stop") else { return };
    let (first, terminal) = pane(&world);
    let (second, other) = pane(&world);
    let (third, _) = pane(&world);
    run(&world, &first, "claude");
    run(&world, &second, "codex");
    world.json(&["agent", "rename", &second, &terminal]);
    world.json(&["agent", "detach", &first]);
    world.json(&["agent", "detach", &second]);
    // Somebody takes the first one back before the stop comes.
    let tab = world.result(&["pane", "get", &third])["pane"]["tab_id"].take();
    let tab = tab.as_str().unwrap();
    world.json(&[
        "agent", "reattach", &terminal, "--tab", tab, "--split", "right",
    ]);
    assert_eq!(
        refused(&world, &["agent", "stop", &terminal]),
        "agent_not_found"
    );
    for terminal in [&terminal, &other] {
        assert_eq!(world.terminal(terminal)["state"], "live");
    }
    world.json(&["agent", "stop", &other]);
}

#[test]
fn a_reported_agent_stays_in_a_plain_shell_and_goes_with_its_process() {
    let Some(world) = world("report") else { return };
    let (pane, terminal) = pane(&world);
    let report = |state: &str| {
        let args = ["--source", "someone", "--agent", "pi", "--state", state];
        works(
            &world,
            &[&["pane", "report-agent", &pane], &args[..]].concat(),
        );
    };
    report("working");
    // Core forgets the state of a shell that is in front.
    wait_until("core forgot it", || {
        world.terminal(&terminal)["status"].is_null()
    });
    assert_eq!(status(&world, &pane), "working");
    world.json(&["agent", "rename", &pane, "worker"]);
    // It takes that back: then nobody knows, but the name stays.
    let clear = json!({"pane_id": pane, "source": "someone"}).to_string();
    works(
        &world,
        &["api", "call", "pane.clear_agent_authority", &clear],
    );
    assert_eq!(status(&world, "worker"), "unknown");
    report("blocked");
    assert_eq!(status(&world, "worker"), "blocked");

    // The agent itself runs there now, says how it is, and crashes.
    program(&world, "pi", AGENT);
    run(&world, &pane, "pi working");
    wait_for_status(&world, &pane, "working");
    wait_until("its process is known", || {
        // Without a window, the next command writes down what core says.
        agent(&world, &pane);
        document(&world, &terminal)["owner"]["pid"].is_u64()
    });
    let pid = document(&world, &terminal)["owner"]["pid"]
        .as_u64()
        .unwrap();
    // SAFETY: the agent that this test started.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    wait_until("it is gone", || {
        !world.run(&["agent", "get", &pane]).status.success()
    });
}

#[test]
fn a_command_that_goes_to_an_agent_has_seen_its_work() {
    let Some(world) = world("focus") else { return };
    pane(&world);
    // Behind the first one, which the next window opens with.
    let (second, _) = pane(&world);
    run(&world, &second, "claude");
    types(&world, &second, "idle 1");
    wait_for_status(&world, &second, "done");
    let agent = world.result(&["agent", "focus", &second]);
    assert_eq!(agent["agent"]["focused"], true);
    assert_eq!(status(&world, &second), "idle");
}

#[test]
fn an_agent_stays_as_it_is_when_its_window_closes_and_another_opens() {
    let Some(world) = world("stay") else { return };
    world.configure("onboarding = false\n[ui]\nsidebar_start_collapsed = false\n");
    program(&world, "pi", SILENT_AGENT);
    let mut window = Window::open(&world, &[]);
    window.wait_for("$");
    window.types("pi\r");
    let pane = world.result(&["pane", "list"])["panes"][0].take();
    let (pane, terminal) = (
        pane["pane_id"].as_str().unwrap().to_owned(),
        pane["terminal_id"].as_str().unwrap().to_owned(),
    );
    wait_until("the agent is known", || {
        world.run(&["agent", "get", &pane]).status.success()
    });
    world.json(&["agent", "rename", &pane, "worker"]);
    let session = json!({"command": "report-agent-session",
        "options": {"source": "apollo:pi", "agent": "pi", "agent-session-id": "p1",
                    "session-start-source": "startup"}});
    send(&world, &pane, &session, 1);
    let report = |state: &str, seq: u64| {
        let report = json!({"command": "report-agent", "options":
            {"source": "apollo:pi", "agent": "pi", "agent-session-id": "p1", "state": state}});
        send(&world, &pane, &report, seq);
    };
    report("working", 2);
    assert_eq!(status(&world, "worker"), "working");
    window.wait_for("worker");
    let before = document(&world, &terminal);

    let same = || {
        assert_eq!(status(&world, "worker"), "working");
        let now = document(&world, &terminal);
        for field in ["kind", "incarnation", "about", "owner"] {
            assert_eq!(now[field], before[field], "{field} of {now}");
        }
    };
    window.types("\x11d");
    assert!(window.end().success());
    same();
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    window.wait_for("worker");
    same();

    report("blocked", 3);
    assert_eq!(status(&world, "worker"), "blocked");
    // The same program still reads what a person types.
    window.types("quit\r");
    wait_until("it ended", || {
        !world.run(&["agent", "get", &pane]).status.success()
    });
}

/// What the desktop was asked to show about agents.
fn told() -> Vec<String> {
    let mut asked = world::own_folders::asked_of_the_desktop();
    asked.retain(|line| line.starts_with("terminal-notifier") || line.starts_with("notify-send"));
    asked
}

#[test]
fn a_person_is_told_once_when_an_agent_asks_and_when_it_is_done() {
    let Some(world) = world("told") else { return };
    world.configure(
        "onboarding = false\n[ui.toast]\ndelivery = \"system\"\ndelay_seconds = 0\n[ui.sound]\nenabled = true\n",
    );
    let (hidden, _) = pane(&world);
    works(&world, &["workspace", "rename", "w1", "shop"]);
    pane(&world);
    run(&world, &hidden, "claude");
    let first = Window::open_known(&world);
    works(&world, &["workspace", "focus", "w2"]);
    first.wait_for("$");
    let mut told_before = 0;
    let mut one_more = |what: &str| {
        wait_until(&format!("told that it {what}"), || {
            told().len() > told_before
        });
        // Time for a second one, which must not come.
        std::thread::sleep(Duration::from_secs(2));
        let told = told();
        assert_eq!(told.len(), told_before + 1, "{told:#?}");
        let line = &told[told_before];
        assert!(line.contains("#1") && line.contains("shop"), "{line}");
        told_before += 1;
        line.clone()
    };
    types(&world, &hidden, "blocked 1");
    let asks = one_more("asks");
    types(&world, &hidden, "idle 1");
    let done = one_more("is done");
    assert_ne!(asks, done);

    let second = Window::open_known(&world);
    works(&world, &["workspace", "focus", "w2"]);
    second.wait_for("$");
    first.types("\x1b[O");
    second.types("\x1b[I");
    std::thread::sleep(Duration::from_secs(1));
    types(&world, &hidden, "blocked 1");
    assert_eq!(one_more("asks again"), asks);
    types(&world, &hidden, "idle 1");
    assert_eq!(one_more("is done again"), done);
}

/// When a line drops, all windows lose core and come back one after the other. The first one is
/// alone for a moment, and must not call the person for all.
#[test]
fn what_a_window_finds_when_it_is_back_waits_until_the_others_are_back() {
    let Some(mut world) = world("again") else {
        return;
    };
    slow_line(&mut world, Duration::ZERO);
    world.configure("onboarding = false\n[ui.toast]\ndelivery = \"system\"\ndelay_seconds = 0\n");
    let (hidden, _) = pane(&world);
    pane(&world);
    run(&world, &hidden, "claude");
    let window = Window::open_known(&world);
    works(&world, &["workspace", "focus", "w2"]);
    window.wait_for("$");
    let client = window.child.process_id().unwrap();
    let while_away = |line: &str, status: &str| {
        line_goes_down(&world, client);
        types(&world, &hidden, line);
        wait_for_status(&world, &hidden, status);
        line_is_back(&world, client);
        (Instant::now(), told().len())
    };
    // A window of the app that has the focus, or that closed.
    let other = |is_open: bool| {
        let name = "apollo.window.another";
        let version = world.call("doc.get", json!({"name": name}))["version"].take();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.unwrap().as_millis() as u64;
        let value = json!({"shows": [], "focused": true, "used_ms": now, "rings": true,
                           "expires_ms": now + 60_000});
        let value = if is_open { value } else { Value::Null };
        world.call(
            "doc.set",
            json!({"name": name, "version": version, "value": value, "ephemeral": true}),
        );
    };
    let goes_on = |status: &str| {
        let before = told().len();
        types(&world, &hidden, &format!("{status} 1"));
        let begun = Instant::now();
        wait_until("told at once", || told().len() > before);
        let took = begun.elapsed();
        assert!(took < Duration::from_millis(2_500), "{took:?}");
    };

    // The other one is back a moment later, and calls the person itself.
    let (_, before) = while_away("blocked 1", "blocked");
    std::thread::sleep(Duration::from_millis(700));
    other(true);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(told().len(), before, "{:#?}", told());
    other(false);

    // Over a line that stands nothing waits.
    goes_on("idle");

    // Alone it calls the person itself, and once.
    let (back, before) = while_away("blocked 1", "blocked");
    wait_until("told that it asks", || told().len() > before);
    let took = back.elapsed();
    assert!(took > Duration::from_millis(1_800), "{took:?}");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(told().len(), before + 1, "{:#?}", told());

    // It went on meanwhile.
    let (_, before) = while_away("idle 1", "done");
    std::thread::sleep(Duration::from_millis(300));
    types(&world, &hidden, "idle 5");
    std::thread::sleep(Duration::from_millis(3_500));
    assert_eq!(told().len(), before, "{:#?}", told());
    wait_until("told that it is done", || told().len() > before);

    // A person looks at it.
    let (_, before) = while_away("blocked 1", "blocked");
    works(&world, &["workspace", "focus", "w1"]);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(told().len(), before, "{:#?}", told());
}

/// The other window says that it does nothing for this agent, so it can't be the one that rings.
#[test]
fn a_window_that_is_silent_for_an_agent_leaves_it_to_the_other_one() {
    let Some(world) = world("silent") else { return };
    let sounds = |claude: &str| {
        world.configure(&format!(
            "onboarding = false\n[ui.toast]\ndelivery = \"apollo\"\ndelay_seconds = 0\n\
             [ui.sound]\nenabled = true\n[ui.sound.agents]\nclaude = \"{claude}\"\n"
        ));
    };
    let rang = || {
        let mut asked = world::own_folders::asked_of_the_desktop();
        asked.retain(|line| line.starts_with("afplay") || line.starts_with("paplay"));
        asked.len()
    };
    sounds("off");
    let (hidden, _) = pane(&world);
    pane(&world);
    run(&world, &hidden, "claude");
    let silent = Window::open_known(&world);
    works(&world, &["workspace", "focus", "w2"]);
    silent.wait_for("$");
    let off_for = |window: &Window| {
        let start = format!("apollo.window.{}-", window.child.process_id().unwrap());
        let list = world.call("doc.list", json!({"prefix": start}));
        let name = &list["docs"][0]["name"];
        world.call("doc.get", json!({"name": name}))["value"]["off_for"].take()
    };
    let is_off = |window: &Window| {
        let kinds = off_for(window);
        kinds
            .as_array()
            .is_some_and(|kinds| kinds.contains(&json!("claude")))
    };
    assert!(is_off(&silent), "{}", off_for(&silent));

    // Alone, it stays silent.
    types(&world, &hidden, "blocked 1");
    wait_for_status(&world, &hidden, "blocked");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(rang(), 0);
    types(&world, &hidden, "idle 1");

    sounds("on");
    let rings = Window::open_known(&world);
    works(&world, &["workspace", "focus", "w2"]);
    rings.wait_for("$");
    assert!(!is_off(&rings), "{}", off_for(&rings));
    // The silent one has the focus, so it would be the one that acts.
    rings.types("\x1b[O");
    silent.types("\x1b[I");
    std::thread::sleep(Duration::from_secs(2));
    let before = rang();
    types(&world, &hidden, "blocked 1");
    wait_until("the other one rings", || rang() > before);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(rang(), before + 1);
}

#[test]
fn a_person_is_told_about_what_has_no_pane() {
    let Some(world) = world("behind") else { return };
    world.configure("onboarding = false\n[ui.toast]\ndelivery = \"system\"\ndelay_seconds = 0\n");
    let (first, _) = pane(&world);
    works(&world, &["workspace", "rename", "w1", "shop"]);
    let split = world.result(&["pane", "split", &first, "--direction", "right"]);
    let agent = split["pane"]["pane_id"].as_str().unwrap();
    let terminal = split["pane"]["terminal_id"].as_str().unwrap();
    run(&world, agent, "claude");
    let window = Window::open_known(&world);
    window.wait_for("$");
    let mut told_before = 0;
    let mut one_more = |what: &str, parts: &[&str]| {
        wait_until(what, || told().len() > told_before);
        std::thread::sleep(Duration::from_secs(1));
        let told = told();
        assert_eq!(told.len(), told_before + 1, "{told:#?}");
        let line = &told[told_before];
        assert!(parts.iter().all(|part| line.contains(part)), "{line}");
        told_before += 1;
    };

    works(&world, &["agent", "detach", agent]);
    let types = |line: &str| {
        let params = json!({"terminal": terminal, "text": line, "force": true});
        world.call("terminal.send", params);
    };
    types("idle 0.5");
    one_more(
        "it is done",
        &["claude-code finished", "shop", "background"],
    );
    types("blocked 0.5");
    one_more(
        "it asks",
        &["claude-code needs attention", "shop", "background"],
    );

    // A program that ends with an error as soon as it was started, and one that works first.
    let start = |script: &str| {
        let root = json!({"type": "pane", "command": ["sh", "-c", script]});
        world.api("layout.apply", json!({"tab_label": "job", "root": root}));
    };
    start("echo starting; echo no such port; exit 3");
    one_more("it failed", &["exit code 3", "starting · no such port"]);
    start("sleep 2.5; exit 3");
    start("exit 0");
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(told().len(), told_before, "{:#?}", told());
}

#[test]
fn a_program_that_fails_at_once_says_why_although_notifications_are_off() {
    let Some(world) = world("fails") else { return };
    pane(&world);
    let window = Window::open_known(&world);
    window.wait_for("$");
    let root = json!({"type": "pane", "command": ["sh", "-c", "echo no such port; exit 3"]});
    world.api("layout.apply", json!({"tab_label": "job", "root": root}));
    window.wait_for("failed: exit code 3");
    window.wait_for("no such port");
    assert_eq!(told(), [""; 0]);
}

/// Shows 300 lines on the full screen, scrolls them with the mouse wheel, and notes that it did.
const FULL_SCREEN: &str = r#"#!/usr/bin/env python3
import os, re, signal, sys, tty
rows = below = 0
def draw(*_):
    global rows
    rows = os.get_terminal_size().lines
    last = 300 - below
    lines = "\r\n".join("line %03d" % n for n in range(last - rows + 1, last + 1))
    os.write(1, ("\x1b[2J\x1b[H" + lines).encode())
tty.setraw(0)
if "claude" in sys.argv[0]:
    os.write(1, b"\x1b]7501;state=idle:app=claude-code\x07")
os.write(1, b"\x1b[?1049h\x1b[?1000h\x1b[?1006h")
signal.signal(signal.SIGWINCH, draw)
draw()
while True:
    wheel = re.findall(rb"\x1b\[<(6[45]);", os.read(0, 4096))
    for way in wheel:
        below = max(0, min(300 - rows, below + (3 if way == b"64" else -3)))
    if wheel:
        open(os.environ["HOME"] + "/scrolled", "a").write("x")
    draw()
"#;

#[test]
fn a_full_screen_agent_is_read_by_one_after_the_other() {
    let Some(world) = world("scroll") else { return };
    reads_a_full_screen(&world, "claude");
}

/// Only its screen says how it is.
#[test]
fn a_full_screen_agent_that_tells_nothing_is_read_too() {
    let Some(world) = world("quiet") else { return };
    reads_a_full_screen(&world, "gemini");
}

fn reads_a_full_screen(world: &World, name: &str) {
    program(world, name, FULL_SCREEN);
    let (id, terminal) = pane(world);
    run(world, &id, name);
    wait_for_status(world, &id, "idle");
    let shows = |line: &str| {
        let read = world.call(
            "terminal.read",
            json!({"terminal": terminal, "scroll": "never"}),
        );
        read["text"].as_str().unwrap().contains(line)
    };
    wait_until("it draws", || shows("line 300"));
    let want: String = (181..=300)
        .map(|line| format!("line {line:03}\n"))
        .collect();
    let read =
        |source: &str| world.says(&["agent", "read", &id, "--lines", "120", "--source", source]);
    for source in ["recent", "recent_unwrapped", "recent"] {
        let both = std::thread::scope(|scope| {
            let readers = [(); 2].map(|()| scope.spawn(|| read(source)));
            readers.map(|reader| reader.join().unwrap())
        });
        for text in both {
            assert_eq!(text.trim_end(), want.trim_end(), "{source}");
        }
        assert!(shows("line 300"), "its view is back");
        // So that core reads it again.
        world.call(
            "terminal.send",
            json!({"terminal": terminal, "text": "x", "force": true}),
        );
        std::thread::sleep(Duration::from_millis(300));
    }

    let whole = |lines: u32| {
        let asked = json!({"target": id, "source": "recent", "lines": lines, "format": "text"});
        let read = world.api("agent.read", asked)["read"].take();
        let count = read["text"].as_str().unwrap().lines().count();
        (count, read["truncated"] == true)
    };
    assert_eq!(whole(299), (299, true));
    assert_eq!(whole(300), (300, false));
    assert_eq!(whole(1000), (300, false));

    // Whoever is attached to it keeps his view.
    let mut attached = Window::open(world, &["agent", "attach", &id]);
    attached.wait_for("line 300");
    let scrolled = world.root.join("h/scrolled");
    std::fs::remove_file(&scrolled).unwrap();
    let text = read("recent");
    assert!(
        text.contains("line 300") && !text.contains("line 200"),
        "{text}"
    );
    assert!(!scrolled.exists());
    attached.types("\x02");
    attached.types("q");
    assert!(attached.end().success());
}

/// Tells its conversation as the hook of a real one does, right at its start.
const QUICK_AGENT: &str = r#"#!/bin/sh
printf '\033]7501;state=idle:app=claude-code\007'
apollo pane report-agent-session "$APOLLO_PANE_ID" --source apollo:claude --agent claude \
    --agent-session-id "of-$APOLLO_PANE_ID" --session-start-source startup --seq 1
while read -r word; do :; done
"#;

#[test]
fn an_agent_whose_hook_speaks_at_once_starts_and_keeps_its_conversation() {
    let Some(world) = world("quick") else { return };
    program(&world, "claude", QUICK_AGENT);
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_apollo"),
        world.root.join("h/bin/apollo"),
    )
    .unwrap();
    let panes: Vec<_> = (0..24).map(|_| pane(&world).0).collect();
    let start = |(number, pane): (usize, &String)| {
        let name = format!("worker{number}");
        let started = world.run(&["agent", "start", &name, "--kind", "claude", "--pane", pane]);
        let said = String::from_utf8(started.stderr).unwrap();
        (!started.status.success()).then(|| format!("{pane}: {said}"))
    };
    // Some at the same time, as when a person starts a team.
    let mut wrong: Vec<String> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..4)
            .map(|part| {
                let mine: Vec<_> = panes.iter().enumerate().skip(part).step_by(4).collect();
                scope.spawn(|| mine.into_iter().filter_map(start).collect::<Vec<_>>())
            })
            .collect();
        all.into_iter()
            .flat_map(|one| one.join().unwrap())
            .collect()
    });
    std::thread::sleep(Duration::from_secs(1));
    for pane in &panes {
        let session = agent(&world, pane)["agent_session"]["value"].take();
        if session != format!("of-{pane}") {
            wrong.push(format!("{pane}: its conversation is {session}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
