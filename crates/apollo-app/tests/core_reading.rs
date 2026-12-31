//! What a person and a script read from panes and type into them, with the real program on a real
//! core. Most of it runs without a window.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/world.rs"]
mod world;
use world::{wait_until, Window, World};

/// A world with one pane whose shell waits, and the ids of the pane and its terminal.
fn pane(name: &str) -> Option<(World, String, String)> {
    let world = World::new(name)?;
    let made = world.api("workspace.create", json!({"cwd": world.root}));
    let id = |name: &str| made["root_pane"][name].as_str().unwrap().to_owned();
    let (pane, terminal) = (id("pane_id"), id("terminal_id"));
    run(&world, &pane, "PS1='$ '; clear");
    wait_until("the shell waits", || read(&world, &pane) == "$\n");
    Some((world, pane, terminal))
}

fn run(world: &World, pane: &str, command: &str) {
    world.says(&["pane", "run", pane, command]);
}

fn read(world: &World, pane: &str) -> String {
    world.says(&["pane", "read", pane])
}

/// Waits for a line.
fn wait(world: &World, pane: &str, line: &str) {
    let line = format!("^{line}$");
    world.says(&[
        "pane",
        "wait-output",
        pane,
        "--regex",
        &line,
        "--timeout",
        "20000",
    ]);
}

#[test]
fn a_wrong_key_types_nothing_and_text_goes_in_with_its_keys() {
    let Some((world, pane, _)) = pane("keys") else {
        return;
    };
    let wrong = world.run(&["pane", "send-keys", &pane, "x", "y", "nokey"]);
    assert_eq!(wrong.status.code(), Some(1), "{wrong:?}");
    let code = world.api_fails(
        "pane.send_input",
        json!({"pane_id": pane, "text": "zzz", "keys": ["enter", "nokey"]}),
    );
    assert_eq!(code, "invalid_key");
    world.says(&["pane", "send-text", &pane, "echo a"]);
    world.says(&["pane", "send-keys", &pane, "space", "b", "enter"]);
    wait_until("the command ran", || {
        read(&world, &pane).contains("\na b\n")
    });
    let screen = read(&world, &pane);
    assert!(!screen.contains(['x', 'y', 'z']), "{screen}");

    // The modes of the program count: it asked for brackets around pasted text.
    let program = "clear; printf '\\033[?2004h'; head -n 2 | cat -v; printf '\\033[?2004l'";
    run(&world, &pane, program);
    std::thread::sleep(Duration::from_millis(500));
    run(&world, &pane, "one\ntwo");
    wait_until("the text arrived", || {
        read(&world, &pane).contains("^[[200~one\ntwo^[[201~\n$")
    });
}

#[test]
fn a_command_reads_styles_wide_characters_and_wrapped_lines() {
    let Some((world, pane, terminal)) = pane("read") else {
        return;
    };
    let before = size(&world, &terminal);
    let program = "clear; printf '\\033[31mred\\033[0m 世界\\n\\n\\n'; printf 'x%.0s' $(seq 1 200); echo; seq 1 100; echo e''nd";
    run(&world, &pane, program);
    wait(&world, &pane, "end");

    let read = |args: &[&str]| world.says(&[&["pane", "read", &pane], args].concat());
    let recent = read(&["--source", "recent", "--lines", "1000"]);
    assert!(recent.starts_with("red 世界\n\n\nxxx"), "{recent}");
    let unwrapped = read(&["--source", "recent-unwrapped", "--lines", "1000"]);
    assert!(unwrapped.contains(&"x".repeat(200)), "{unwrapped}");
    let styled = read(&["--source", "recent", "--lines", "1000", "--ansi"]);
    assert!(styled.contains("\u{1b}[38;5;1mred"), "{styled:?}");
    assert_eq!(read(&["--source", "recent"]).lines().count(), 80);
    assert_eq!(read(&["--lines", "3"]), "100\nend\n$\n");

    let cut = world.api(
        "pane.read",
        json!({"pane_id": pane, "source": "recent", "lines": 5}),
    );
    assert_eq!(cut["read"]["truncated"], true, "{cut}");
    let scroll = world.api("pane.get", json!({"pane_id": pane}));
    assert!(
        scroll["pane"]["scroll"]["max_offset_from_bottom"].as_u64() > Some(20),
        "{scroll}"
    );

    // Looking changes nothing about the terminal.
    assert_eq!(size(&world, &terminal), before);
}

#[test]
fn waiting_finds_lines_that_are_there_and_that_come() {
    let Some((world, pane, _)) = pane("wait") else {
        return;
    };
    let wait_for = |args: &[&str]| world.run(&[&["pane", "wait-output", &pane], args].concat());
    run(&world, &pane, "echo fi''rst; sleep 2; echo sec''ond 42");
    let found = wait_for(&["--match", "second", "--timeout", "20000"]);
    assert!(found.status.success(), "{found:?}");
    let begun = Instant::now();
    let found = wait_for(&["--regex", "^second \\d+$", "--timeout", "20000"]);
    let answer: Value = serde_json::from_slice(&found.stdout).unwrap();
    assert_eq!(answer["result"]["matched_line"], "second 42");
    assert!(
        begun.elapsed() < Duration::from_secs(10),
        "it was there already"
    );

    let broken = wait_for(&["--regex", "("]);
    assert_eq!(broken.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&broken.stderr).contains("invalid_regex"));
    let never = wait_for(&["--match", "never", "--timeout", "300"]);
    assert_eq!(never.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&never.stderr).contains("timeout"));
}

#[test]
fn a_command_looks_through_a_screen_until_it_changes() {
    let Some((world, pane, _)) = pane("copy") else {
        return;
    };
    run(&world, &pane, "clear; echo some words, more Words");
    // With the prompt after it, or the screen still changes.
    wait_until("the shell waits again", || {
        read(&world, &pane) == "some words, more Words\n$\n"
    });
    let motion =
        json!({"pane_id": pane, "cursor": {"row": 0, "col": 0}, "motion": "next_word_start"});
    let moved = world.api("pane.copy_motion", motion);
    assert_eq!(moved["cursor"], json!({"row": 0, "col": 5}));
    let revision = &moved["content_revision"];

    // Each command is a process of its own, and still knows what the one before saw.
    let search = |query: &str| {
        json!({"pane_id": pane, "query": query, "direction": "forward",
               "cursor": {"row": 0, "col": 20}, "content_revision": revision})
    };
    let found = world.api("pane.copy_search", search("words"));
    assert_eq!(
        (&found["total"], &found["current"]),
        (&json!(2), &json!(0)),
        "it wraps: {found}"
    );
    let found = world.api("pane.copy_search", search("Words"));
    assert_eq!(found["total"], 1, "a capital letter counts: {found}");
    let long = "x".repeat(4097);
    assert_eq!(
        world.api_fails("pane.copy_search", search(&long)),
        "query_too_large"
    );
    let selection = json!({"pane_id": pane, "content_revision": revision,
                           "anchor": {"row": 0, "col": 5}, "cursor": {"row": 0, "col": 9}});
    let text = world.api("pane.selection.read", selection.clone());
    assert_eq!(text["text"], "words");

    run(&world, &pane, "echo new");
    wait(&world, &pane, "new");
    assert_eq!(
        world.api_fails("pane.selection.read", selection),
        "stale_content"
    );
    assert_eq!(
        world.api_fails("pane.copy_search", search("words")),
        "stale_content"
    );
    let scroll = json!({"pane_id": pane, "offset_from_bottom": 1});
    assert_eq!(world.api_fails("pane.scroll", scroll), "no_window");
    assert_eq!(
        world.api_fails("pane.edit_scrollback", json!({"pane_id": pane})),
        "no_window"
    );
}

#[test]
fn a_command_finds_links_until_they_scroll_away() {
    let Some((world, pane, _)) = pane("links") else {
        return;
    };
    let link = "printf '\\033]8;;https://example.org/hidden\\007click\\033]8;;\\007 https://example.org/plain\\n'";
    run(&world, &pane, &format!("clear; {link}"));
    wait(&world, &pane, "click .*");
    let at =
        |col: u16| json!({"pane_id": pane, "col": col, "viewport_row": 0, "offset_from_bottom": 0});
    let hidden = world.api("pane.link.activate", at(2));
    assert_eq!(hidden["url"], "https://example.org/hidden");
    let plain = world.api("pane.link.activate", at(10));
    assert_eq!(
        (&plain["url"], &plain["handled"]),
        (&json!("https://example.org/plain"), &json!(false))
    );
    let regions = world.api("pane.link.resolve", at(10));
    assert_eq!(
        regions["regions"].as_array().map(Vec::len),
        Some(1),
        "{regions}"
    );

    std::fs::create_dir_all(world.root.join("h/proj")).unwrap();
    run(&world, &pane, "clear; cd; echo proj/ gone/");
    wait(&world, &pane, "proj/ gone/");
    let path = world.api("pane.path.at", at(1));
    let folder = path["folder"].as_str().unwrap_or_default();
    assert!(folder.trim_end_matches('/').ends_with("h/proj"), "{path}");
    assert_eq!(path["regions"][0]["end_col"], 4);
    assert_eq!(world.api("pane.path.at", at(7))["regions"], json!([]));

    run(&world, &pane, "seq 1 60");
    wait(&world, &pane, "60");
    assert_eq!(world.api("pane.link.activate", at(2))["url"], Value::Null);
}

#[test]
fn clearing_empties_every_window_but_keeps_a_typed_command() {
    let Some((world, pane, _)) = pane("clear") else {
        return;
    };
    run(&world, &pane, "seq 1000 1100");
    wait(&world, &pane, "1100");
    let windows = [Window::open(&world, &[]), Window::open(&world, &[])];
    windows.iter().for_each(|window| window.wait_for("1100"));
    world.says(&["pane", "send-text", &pane, "half a com"]);
    windows
        .iter()
        .for_each(|window| window.wait_for("half a com"));

    world.api("pane.clear", json!({"pane_id": pane}));
    for window in &windows {
        window.wait_without("1100");
        window.wait_for("$ half a com");
    }
    let read = world.says(&[
        "pane", "read", &pane, "--source", "recent", "--lines", "1000",
    ]);
    assert_eq!(read, "$ half a com\n");
    let late = Window::open(&world, &[]);
    late.wait_for("$ half a com");
    assert!(!late.screen().contains("1100"));
}

#[test]
fn a_pane_tells_its_processes_and_folders() {
    let Some((world, pane, _)) = pane("procs") else {
        return;
    };
    let idle = world.api("pane.process_info", json!({"pane_id": pane}));
    let shell = idle["process_info"]["shell_pid"].clone();
    assert_eq!(idle["process_info"]["foreground_process_group_id"], shell);

    run(&world, &pane, "cd /usr && sleep 60 | cat | tail");
    let names = || {
        let info = world.api("pane.process_info", json!({"pane_id": pane}));
        let processes = info["process_info"]["foreground_processes"].clone();
        let processes = processes.as_array().unwrap();
        let mut names: Vec<_> = processes
            .iter()
            .map(|process| {
                let (name, cwd) = (&process["name"], &process["cwd"]);
                format!("{} in {}", name.as_str().unwrap(), cwd.as_str().unwrap())
            })
            .collect();
        names.sort();
        names
    };
    let pipeline = ["cat in /usr", "sleep in /usr", "tail in /usr"];
    wait_until("the pipeline runs", || names() == pipeline);
    let info = world.api("pane.get", json!({"pane_id": pane}));
    assert_eq!(info["pane"]["foreground_cwd"], "/usr");

    // A shell on another machine tells its folder too. That isn't one of here.
    world.says(&["pane", "send-keys", &pane, "ctrl+c"]);
    let elsewhere = "printf '\\033]7;file://other/srv/there\\007'; echo to''ld";
    run(&world, &pane, elsewhere);
    wait(&world, &pane, "told");
    let info = world.api("pane.get", json!({"pane_id": pane}));
    assert_eq!(info["pane"]["cwd"], "/usr", "{info}");
    let here = "printf '\\033]7;file:///usr/share\\007'; echo aga''in";
    run(&world, &pane, here);
    wait(&world, &pane, "again");
    let info = world.api("pane.get", json!({"pane_id": pane}));
    assert_eq!(info["pane"]["cwd"], "/usr/share", "{info}");
}

/// Runs `apollo terminal session` with a pipe to type into, and gives the lines it prints.
struct Session {
    child: std::process::Child,
    lines: std::sync::mpsc::Receiver<Value>,
    /// Every picture has only what changed since the one before.
    shown: Vec<u8>,
}

impl Session {
    fn start(world: &World, args: &[&str]) -> Self {
        let size = ["--cols", "80", "--rows", "20"];
        let mut child = world
            .apollo(&[&["terminal", "session"], args, &size].concat())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (line, lines) = std::sync::mpsc::channel();
        let output = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for text in output.lines().map_while(Result::ok) {
                let _ = line.send(serde_json::from_str(&text).unwrap());
            }
        });
        Self {
            child,
            lines,
            shown: Vec::new(),
        }
    }

    fn send(&mut self, command: &Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{command}").unwrap();
    }

    /// Waits until this text is on the screen.
    fn wait_for(&mut self, text: &str) {
        use base64::Engine as _;
        while !world::terminal_screen::text(&self.shown, 80, 20).contains(text) {
            let frame = self.lines.recv_timeout(Duration::from_secs(20)).unwrap();
            assert_eq!(frame["type"], "terminal.frame", "{frame}");
            assert_eq!(
                (&frame["width"], &frame["height"]),
                (&json!(80), &json!(20))
            );
            let bytes = frame["bytes"].as_str().unwrap();
            self.shown.extend(
                base64::engine::general_purpose::STANDARD
                    .decode(bytes)
                    .unwrap(),
            );
        }
    }

    /// Why it ended.
    fn end(&mut self) -> String {
        let reason = loop {
            let line = self.lines.recv_timeout(Duration::from_secs(20)).unwrap();
            if line["type"] == "terminal.closed" {
                break line["reason"].as_str().unwrap().to_owned();
            }
        };
        assert!(self.child.wait().unwrap().success());
        reason
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn size(world: &World, terminal: &str) -> (u64, u64) {
    let record = world.terminal(terminal);
    let number = |name: &str| record[name].as_u64().unwrap();
    (number("cols"), number("rows"))
}

#[test]
fn one_process_at_a_time_controls_a_terminal_and_others_look() {
    let Some((world, pane, terminal)) = pane("held") else {
        return;
    };
    let before = size(&world, &terminal);
    run(&world, &pane, "echo to se''e");
    let mut looks = Session::start(&world, &["observe", &terminal]);
    looks.wait_for("to see");
    assert_eq!(size(&world, &terminal), before, "looking changes nothing");

    let mut first = Session::start(&world, &["control", &terminal]);
    first.wait_for("to see");
    assert_eq!(size(&world, &terminal), (80, 20));
    first.send(&json!({"type": "terminal.input", "text": "echo by fi''rst\r"}));
    first.wait_for("by first");
    looks.wait_for("by first");

    let taken = format!("terminal attach failed: terminal {terminal} already has an attached client; retry with --takeover");
    assert_eq!(Session::start(&world, &["control", &terminal]).end(), taken);
    let mut second = Session::start(&world, &["control", &terminal, "--takeover"]);
    second.wait_for("by first");
    assert_eq!(first.end(), "terminal attach taken over");
    second.send(&json!({"type": "terminal.input", "text": "echo by sec''ond\r"}));
    second.wait_for("by second");

    // One that crashed keeps nobody out.
    second.child.kill().unwrap();
    second.child.wait().unwrap();
    let mut third = Session::start(&world, &["control", &terminal]);
    third.wait_for("by second");
    third.send(&json!({"type": "terminal.release"}));
    assert_eq!(third.end(), "detached");
    let mut last = Session::start(&world, &["control", &terminal]);
    last.wait_for("by second");
}

#[test]
fn a_terminal_shown_alone_gives_its_size_back_when_it_is_left() {
    let Some((world, _, terminal)) = pane("alone") else {
        return;
    };
    let before = size(&world, &terminal);
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let in_window = |world: &World| size(world, &terminal).0 > 80;
    wait_until("the window gives the size", || {
        size(&world, &terminal) != before && in_window(&world)
    });
    let shown = size(&world, &terminal);

    let mut alone = Window::sized(&world, &["terminal", "attach", &terminal], (60, 15));
    alone.wait_for("$");
    wait_until("it has the size of the small terminal", || {
        size(&world, &terminal) == (60, 15)
    });
    alone.types("echo al''one\r");
    alone.wait_for("alone");
    window.wait_for("alone");
    std::thread::sleep(Duration::from_secs(6));
    assert_eq!(size(&world, &terminal), (60, 15), "the window waits");
    // Ctrl+B and Q leave it.
    alone.types("\x02");
    alone.types("q");
    assert!(alone.end().success());
    wait_until("the window has its size again", || {
        size(&world, &terminal) == shown
    });
}

#[test]
fn the_window_that_is_used_gives_the_size() {
    let Some((world, _, terminal)) = pane("sizes") else {
        return;
    };
    let large = Window::sized(&world, &[], (140, 40));
    large.wait_for("$");
    wait_until("the first window gives the size", || {
        size(&world, &terminal).0 > 120
    });
    let of_large = size(&world, &terminal);
    let mut small = Window::sized(&world, &[], (90, 20));
    small.wait_for("$");
    large.types("echo from lar''ge\r");
    small.wait_for("from large");
    assert_eq!(
        size(&world, &terminal),
        of_large,
        "opening a window is no use of it"
    );

    small.types("echo from sma''ll\r");
    large.wait_for("from small");
    let of_small = size(&world, &terminal);
    assert!(of_small.0 < 90 && of_small.1 < 20, "{of_small:?}");
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(size(&world, &terminal), of_small, "back and forth");
    }
    large.types("x");
    wait_until("the other one is used", || {
        size(&world, &terminal) == of_large
    });

    // Who is left has the size to himself.
    small.types("y");
    wait_until("the small one again", || {
        size(&world, &terminal) == of_small
    });
    small.types("\x11d");
    assert!(small.end().success());
    wait_until("the large one is left", || {
        size(&world, &terminal) == of_large
    });
}

#[test]
fn a_window_knows_its_hidden_panes_and_shows_them_at_once() {
    let Some((world, first, _)) = pane("hidden") else {
        return;
    };
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let made = world.api("tab.create", json!({"focus": false}));
    let id = |name: &str| made["root_pane"][name].as_str().unwrap().to_owned();
    let (second, terminal) = (id("pane_id"), id("terminal_id"));
    run(&world, &second, "echo in sec''ond");
    // Longer than a window goes on following what it doesn't show.
    std::thread::sleep(Duration::from_secs(13));
    run(
        &world,
        &second,
        "printf '\\033]0;new title\\007'; echo not se''en yet",
    );
    wait(&world, &second, "not seen yet");
    window.types("\x11\x1b[C");
    window.wait_for("not seen yet");
    window.types("\x1b[D");
    window.wait_without("not seen yet");
    assert_eq!(
        size(&world, &terminal),
        size(
            &world,
            world.api("pane.get", json!({"pane_id": first}))["pane"]["terminal_id"]
                .as_str()
                .unwrap()
        )
    );

    // One that ends while nobody looks goes from the layout.
    std::thread::sleep(Duration::from_secs(12));
    run(&world, &second, "exit");
    wait_until("the pane is gone", || {
        world.api("pane.list", json!({}))["panes"]
            .as_array()
            .unwrap()
            .len()
            == 1
    });
}

/// The memory that only this process has, in KiB.
#[cfg(target_os = "macos")]
fn own_memory(pid: u32) -> u64 {
    // SAFETY: the system fills the structure that the flavor is for.
    let info = unsafe {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
        let to = info.as_mut_ptr().cast();
        assert_eq!(
            libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V2, to),
            0
        );
        info.assume_init()
    };
    info.ri_phys_footprint / 1024
}

#[cfg(target_os = "macos")]
#[test]
fn a_hidden_pane_costs_a_window_no_copy_of_its_screen() {
    const HIDDEN: u64 = 30;
    let Some((world, ..)) = pane("cheap") else {
        return;
    };
    let memory_of_a_window = || {
        let window = Window::sized(&world, &[], (160, 45));
        window.wait_for("$");
        // It follows each pane for a second, so that its program draws for the size of the window.
        std::thread::sleep(Duration::from_secs(5));
        own_memory(window.child.process_id().unwrap())
    };
    let before = memory_of_a_window();
    for _ in 0..HIDDEN {
        world.api("tab.create", json!({"focus": false}));
    }
    let each = memory_of_a_window().saturating_sub(before) / HIDDEN;
    println!("a hidden pane costs the window {each} KiB");
    // The rows of a screen of 160 by 45 cells take 650 KiB.
    assert!(each < 400, "{each} KiB");
}

/// `apollo-core` that refuses to show terminals while the file `refuse` is there. The rest goes
/// to the real one.
const REFUSING: &str = r#"#!/usr/bin/env python3
import json, os, struct, subprocess, sys, threading
real, folder = "REAL", "FOLDER"
if sys.argv[1:] != ["connect"]:
    os.execv(real, [real] + sys.argv[1:])
core = subprocess.Popen([real, "connect"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
person, answers, lock = sys.stdin.buffer, sys.stdout.buffer, threading.Lock()
open(folder + "/connection", "w").write(str(os.getpid()))
def tell(data):
    with lock:
        answers.write(data)
        answers.flush()
def frame(source):
    head = source.read(9)
    if len(head) < 9:
        os._exit(0)
    channel, kind, size = struct.unpack("<IBI", head)
    return channel, head, source.read(size)
def back():
    tell(core.stdout.readline())
    while True:
        _, head, data = frame(core.stdout)
        tell(head + data)
threading.Thread(target=back).start()
core.stdin.write(person.readline())
core.stdin.flush()
while True:
    channel, head, data = frame(person)
    call = json.loads(data) if channel == 0 else {}
    if call.get("method") in ("terminal.attach", "terminal.get") and os.path.exists(folder + "/refuse"):
        error = {"code": -32000, "message": "not now", "data": {"kind": "unavailable"}}
        answer = json.dumps({"jsonrpc": "2.0", "id": call["id"], "error": error}).encode()
        tell(struct.pack("<IBI", 0, 0, len(answer)) + answer)
        continue
    core.stdin.write(head + data)
    core.stdin.flush()
"#;

#[test]
fn a_pane_that_could_not_be_shown_comes_back() {
    let Some((mut world, pane, _)) = pane("again") else {
        return;
    };
    run(&world, &pane, "echo sti''ll here");
    wait(&world, &pane, "still here");
    let folder = world.root.join("bin");
    std::fs::create_dir(&folder).unwrap();
    let script = REFUSING
        .replace("REAL", world.core.join("apollo-core").to_str().unwrap())
        .replace("FOLDER", folder.to_str().unwrap());
    std::fs::write(folder.join("apollo-core"), script).unwrap();
    let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(folder.join("apollo-core"), runs).unwrap();
    let real = std::mem::replace(&mut world.core, folder.clone());

    std::fs::write(folder.join("refuse"), "").unwrap();
    let window = Window::open(&world, &[]);
    wait_until("the window is there", || !window.screen().trim().is_empty());
    std::thread::sleep(Duration::from_secs(2));
    assert!(!window.screen().contains("still here"));
    // The connection breaks too, and the next one refuses as well.
    let connection = std::fs::read_to_string(folder.join("connection")).unwrap();
    // SAFETY: the process is the one between this window and core.
    unsafe { libc::kill(connection.parse().unwrap(), libc::SIGKILL) };
    std::thread::sleep(Duration::from_secs(2));
    std::fs::remove_file(folder.join("refuse")).unwrap();
    window.wait_for("still here");
    window.types("echo it wo''rks\r");
    window.wait_for("it works");
    world.core = real;
}
