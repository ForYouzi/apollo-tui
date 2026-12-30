//! `apollo.log`: what windows, commands and the helper write there, with the real program on a
//! real core. `support/world.rs` says how a test gets one.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/world.rs"]
mod world;

use world::{wait_until, Window, World, PATIENCE};

/// In everything that no log may have.
const SECRET: &str = "xyzzy-geheim";

/// A line of the log: its level, who wrote it with its number, and its text.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    level: String,
    who: String,
    pid: u32,
    text: String,
}

/// Every process logs at this level, whatever the setting says.
fn set_level(world: &mut World, level: Option<&str>) {
    world.more.retain(|(name, _)| *name != "APOLLO_LOG");
    let level = level.map(|level| ("APOLLO_LOG", level.to_owned()));
    world.more.extend(level);
}

fn configure(world: &World, text: &str) {
    world.configure(&format!("onboarding = false\n{text}"));
}

fn log(world: &World) -> String {
    let name = if cfg!(debug_assertions) {
        "apollo-dev"
    } else {
        "apollo"
    };
    let log = world.root.join("s").join(name).join("apollo.log");
    std::fs::read_to_string(log).unwrap_or_default()
}

/// All lines, each in the one format there is.
fn entries(world: &World) -> Vec<Entry> {
    let log = log(world);
    // The last line can be on its way.
    let whole = log.rfind('\n').map_or("", |end| &log[..end]);
    whole.lines().map(entry).collect()
}

fn said(world: &World, who: &str, level: &str) -> Vec<String> {
    let mut entries = entries(world);
    entries.retain(|entry| entry.who == who && entry.level == level);
    entries.into_iter().map(|entry| entry.text).collect()
}

/// Makes many calls of core on one connection.
fn calls(world: &World, calls: impl IntoIterator<Item = (&'static str, Value)>) {
    let mut connection = world
        .command(world.core.join("apollo-core"), &["connect"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut requests = connection.stdin.take().unwrap();
    let mut answers = BufReader::new(connection.stdout.take().unwrap()).lines();
    for (method, params) in calls {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(requests, "{request}").unwrap();
        let answer: Value = serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap();
        assert!(answer["error"].is_null(), "{method}: {answer}");
    }
    drop(requests);
    connection.wait().unwrap();
}

/// Types a line, and again if the shell was not there yet, until the screen has `text`.
fn enter(window: &Window, line: &str, text: &str) {
    let deadline = Instant::now() + PATIENCE;
    while !window.screen().contains(text) {
        let screen = window.screen();
        assert!(
            Instant::now() < deadline,
            "no {text:?} after {line:?}:\n{screen}"
        );
        window.types(&format!("{line}\r"));
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn entry(line: &str) -> Entry {
    let entry = (|| {
        let shape: String = line
            .get(..25)?
            .chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect();
        let (level, rest) = line.get(25..)?.split_at_checked(6)?;
        let (who, text) = rest.split_once("]: ")?;
        let (who, pid) = who.split_once('[')?;
        let pid = pid.parse().ok()?;
        let good = shape == "0000-00-00T00:00:00.000Z "
            && ["error ", "info  ", "debug "].contains(&level)
            && ["tui", "cmd", "helper"].contains(&who)
            && !text.is_empty()
            && !text.contains(char::is_control);
        good.then(|| Entry {
            level: level.trim_end().to_owned(),
            who: who.to_owned(),
            pid,
            text: text.to_owned(),
        })
    })();
    entry.unwrap_or_else(|| panic!("not a line of the log: {line:?}"))
}

/// Everybody reads the settings again, as after `apollo server reload-config`.
fn read_settings() -> (&'static str, Value) {
    (
        "events.emit",
        json!({"topic": "tui.config", "data": {"from": "test"}}),
    )
}

/// Before the folders of the test go: a window that ends writes into them.
fn close(window: Window) {
    window.hang_up().end();
}

fn open(world: &World) -> Window {
    let window = Window::open(world, &[]);
    enter(&window, "echo re''ady", "ready");
    window
}

/// Adds a machine, which is a second session of core here, and then cuts it off: from then on its
/// `ssh` says a secret and fails.
fn save_machine_out_of_reach(world: &World, label: &str) {
    // First in the PATH of every test.
    let bin = world.root.join("h/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let (ssh, lines) = (bin.join("ssh"), world.root.join("lines"));
    let script = format!(
        r#"#!/bin/sh
while [ $# -gt 0 ]; do
    case "$1" in
        -G) exit 0 ;;
        -O) exit 255 ;;
        -[BbcDEeFIiJLlmoPpQRSWw]) shift 2 ;;
        -*) shift ;;
        {SECRET}) shift; break ;;
    esac
done
echo $$ >>'{}'
exec /bin/sh -c "$*"
"#,
        lines.display()
    );
    let allow = std::fs::Permissions::from_mode(0o700);
    std::fs::write(&ssh, script).unwrap();
    std::fs::set_permissions(&ssh, allow.clone()).unwrap();
    world.core(&["server", "start"]);
    let add = [
        "machine",
        "add",
        SECRET,
        "--label",
        label,
        "--remote-session",
        "acc-far",
    ];
    let added = world.run(&add);
    assert!(added.status.success(), "{added:?}");

    let script = format!("#!/bin/sh\necho 'ssh: {SECRET}: Connection refused' >&2\nexit 255\n");
    std::fs::write(&ssh, script).unwrap();
    std::fs::set_permissions(ssh, allow).unwrap();
    for pid in std::fs::read_to_string(lines).unwrap().lines() {
        // SAFETY: a connection of this test.
        unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
    }
}

#[test]
fn what_nobody_may_read_is_in_no_log_even_at_debug() {
    let Some(mut world) = World::new("lsecret") else {
        return;
    };
    set_level(&mut world, Some("debug"));
    save_machine_out_of_reach(&world, "office");
    let window = open(&world);

    // Typed, printed, a title, the clipboard, and the arguments of a program.
    let copied = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(SECRET)
    };
    enter(
        &window,
        &format!("printf '%s=%s\\n' {SECRET} typed"),
        &format!("{SECRET}=typed"),
    );
    enter(
        &window,
        &format!("printf '\\033]0;{SECRET}\\007\\033]52;c;{copied}\\007'; echo o''k"),
        "ok",
    );
    let folder = world.root.to_str().unwrap();
    let made = world.json(&["workspace", "create", "--cwd", folder, "--label", "shop"]);
    let pane = made["result"]["root_pane"]["pane_id"].as_str().unwrap();
    let program = format!("sh -c 'exit 3' {SECRET}");
    assert!(world.run(&["pane", "run", pane, &program]).status.success());
    // A prompt, a message, and what a call has.
    let edges = json!({"pane_id": SECRET}).to_string();
    for wrong in [
        &["agent", "prompt", SECRET, SECRET][..],
        &["agent", "start", SECRET, "--", SECRET],
        &["api", "call", "pane.edges", &edges],
        &["api", "call", SECRET],
        &["machine", "add", SECRET, "--label", "shed"],
    ] {
        assert!(!world.run(wrong).status.success(), "{wrong:?}");
    }
    world.run(&["notification", "show", SECRET, "--body", SECRET]);
    // Damaged settings, and news that nobody understands.
    configure(
        &world,
        &format!("[theme]\nname = \"{SECRET}\"\n[ui]\naccent = \"{SECRET}\"\n"),
    );
    calls(&world, [read_settings()]);
    let mistake = |text: &str| {
        let mut entries = entries(&world).into_iter();
        entries.any(|entry| entry.text.contains(text))
    };
    wait_until("a mistake", || mistake("config.toml has"));
    configure(&world, &format!("{SECRET} = = {SECRET}\n"));
    let event = json!({"topic": "tui.event", "data": {"from": "x", "event": {"event": SECRET}}});
    let ask = json!({"topic": "tui.ask", "data": {"window": SECRET, "request": SECRET}});
    calls(
        &world,
        [
            read_settings(),
            ("events.emit", event),
            ("events.emit", ask),
        ],
    );
    wait_until("a broken file", || mistake("config.toml isn't valid"));
    wait_until("the machine", || mistake("machine \"office\""));
    std::thread::sleep(Duration::from_millis(500));

    close(window);
    let log = log(&world);
    assert!(!said(&world, "cmd", "debug").is_empty(), "{log}");
    for secret in [SECRET, copied.as_str(), "exit 3"] {
        let found: Vec<_> = log.lines().filter(|line| line.contains(secret)).collect();
        assert!(found.is_empty(), "{found:#?}");
    }
}

#[test]
fn a_hundred_failures_in_a_row_are_one_error_and_one_line_when_they_are_over() {
    let Some(mut world) = World::new("lrow") else {
        return;
    };
    set_level(&mut world, Some("debug"));
    let window = open(&world);
    let count = |level: &str, text: &str| {
        let mut said = said(&world, "tui", level);
        said.retain(|said| said == text);
        said.len()
    };
    configure(&world, "[theme\n");
    let mistake = "config.toml isn't valid at line 2";
    // A few at a time: core leaves out news for a program that is slow.
    wait_until("a hundred failures", || {
        calls(&world, (0..10).map(|_| read_settings()));
        count("debug", mistake) + count("error", mistake) >= 100
    });
    assert_eq!(count("error", mistake), 1);
    configure(&world, "");
    calls(&world, (0..3).map(|_| read_settings()));
    let over = "config.toml has no mistakes any more";
    wait_until("it is over", || count("info", over) > 0);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count("info", over), 1);
    close(window);
}

#[test]
fn the_level_changes_while_a_window_runs_and_the_variable_is_for_one_start() {
    let Some(mut world) = World::new("llevel") else {
        return;
    };
    configure(&world, "log = \"error\"\n");
    let mut window = open(&world);
    assert_eq!(log(&world), "", "nothing failed");
    let says_more = |world: &World| {
        let before = said(world, "tui", "debug").len();
        calls(world, [read_settings()]);
        std::thread::sleep(Duration::from_millis(500));
        said(world, "tui", "debug").len() > before
    };
    assert!(!says_more(&world));
    configure(&world, "log = \"debug\"\n");
    assert!(says_more(&world), "without a new start");
    configure(&world, "log = \"loud\"\n");
    assert!(!says_more(&world) && !says_more(&world));
    let mut wrong = said(&world, "tui", "error");
    wrong.retain(|text| text.contains("loud") || text.contains("the setting log"));
    assert_eq!(
        wrong,
        ["the setting log must be error, info or debug; it counts as info"]
    );
    window.wait_for("config.toml");

    // A program in a pane doesn't get the variable of the window that started core.
    configure(&world, "");
    assert!(world.run(&["server", "stop"]).status.success());
    window.end();
    set_level(&mut world, Some("debug"));
    let window = open(&world);
    enter(&window, "echo level=${APOLLO_LOG-none}", "level=none");
    configure(&world, "log = \"error\"\n");
    assert!(says_more(&world), "the variable wins");
    close(window);
}

#[test]
fn an_everyday_session_is_a_few_lines() {
    let Some(world) = World::new("lday") else {
        return;
    };
    save_machine_out_of_reach(&world, "buero");
    let mut window = open(&world);
    let folder = world.root.to_str().unwrap();
    let made = world.json(&["workspace", "create", "--cwd", folder, "--label", "店面"]);
    let pane = made["result"]["root_pane"]["pane_id"].as_str().unwrap();
    let terminal = made["result"]["root_pane"]["terminal_id"].as_str().unwrap();
    world.json(&["pane", "rename", pane, "server"]);
    world.core(&["label", terminal, "apollo.name=Fix login"]);
    for quiet in [
        &["pane", "run", pane, "true"][..],
        &["pane", "close", pane],
        &["server", "reload-config"],
    ] {
        assert!(world.run(quiet).status.success(), "{quiet:?}");
    }
    let away = |entry: &Entry| entry.text.starts_with("machine \"buero\" is out of reach");
    wait_until("the machine is away", || entries(&world).iter().any(away));
    // The keys that detach.
    window.types("\x11d");
    window.end();

    let entries = entries(&world);
    let window: Vec<_> = entries.iter().filter(|entry| entry.who == "tui").collect();
    assert!(window.len() <= 6, "{entries:#?}");
    assert!(entries.len() <= 10, "{entries:#?}");
    let first = &window[0].text;
    assert!(first.starts_with("started, apollo "), "{entries:#?}");
    assert!(first.ends_with(&world.session), "{entries:#?}");
    let last = &window[window.len() - 1].text;
    assert_eq!(last, "ended: a person left", "{entries:#?}");
    assert!(entries.iter().all(|entry| entry.level != "debug"));
    let told = entries.iter().filter(|entry| away(entry)).count();
    assert_eq!(told, 1, "{entries:#?}");
}

#[test]
fn a_window_says_that_core_is_lost_and_back_and_who_stopped_the_session() {
    let Some(world) = World::new("lstop") else {
        return;
    };
    // They have a connection of their own, which is no news.
    configure(
        &world,
        "[ui]\ntab_bar_right = [{ type = \"command\", command = \"echo a''pill\", interval_seconds = 1 }]\n",
    );
    let mut window = open(&world);
    window.wait_for("apill");
    let other = open(&world);
    let (pid, closed) = (window.child.process_id(), other.child.process_id());
    close(other);
    let said_by = |who: Option<u32>| {
        let mut entries = entries(&world);
        entries.retain(|entry| Some(entry.pid) == who);
        let info = entries.iter().all(|entry| entry.level == "info");
        assert!(info, "{entries:#?}");
        entries.into_iter().map(|entry| entry.text).collect()
    };
    let texts: Vec<String> = said_by(closed);
    let ended = "ended: the computer, its terminal or another program ended it";
    assert_eq!(texts[1..], ["connected to apollo-core", ended]);

    let core = world.call("server.status", json!({}))["pid"].as_i64();
    // SAFETY: the core of this test only.
    unsafe { libc::kill(core.unwrap() as i32, libc::SIGKILL) };
    let back = "connected to apollo-core again";
    wait_until("core is back", || {
        said_by(pid).iter().any(|text| text == back)
    });
    assert!(world.run(&["server", "stop"]).status.success());
    window.end();

    let stopped = entries(&world).into_iter().find(|entry| entry.who == "cmd");
    let stopped = stopped.expect("a line of the command");
    assert_eq!(stopped.text, format!("stops session {}", world.session));
    assert_eq!(
        said_by(pid)[1..],
        [
            "connected to apollo-core".to_owned(),
            "lost apollo-core, tries to connect again".to_owned(),
            back.to_owned(),
            format!("cmd[{}] stopped the session", stopped.pid),
            "ended: the session was stopped".to_owned(),
        ]
    );
}

#[test]
fn a_topic_that_stops_a_session_gives_the_log_no_text() {
    let Some(world) = World::new("ltold") else {
        return;
    };
    let mut window = open(&world);
    let told = json!({"topic": "tui.stop", "data": {"by": SECRET}});
    calls(&world, [("events.emit", told)]);
    window.end();
    let said = said(&world, "tui", "info");
    assert!(said.contains(&"another program stopped the session".to_owned()));
    assert!(!log(&world).contains(SECRET));
}
