//! What a person and a script read from panes and type into them, with the real program on a real
//! core. Most of it runs without a window.
#![cfg(unix)]

use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/core_world.rs"]
mod core_world;

use core_world::{wait_until, World};

macro_rules! world {
    ($name:literal) => {
        match World::new($name) {
            Some(world) => world,
            None => return,
        }
    };
}

#[test]
fn a_wrong_key_types_nothing_and_text_goes_in_with_its_keys() {
    let world = world!("keys");
    let (pane, _) = world.workspace();
    let wrong = world.run(&["pane", "send-keys", &pane, "x", "y", "nokey"]);
    assert_eq!(wrong.status.code(), Some(1), "{wrong:?}");
    let code = world.api_fails(
        "pane.send_input",
        json!({"pane_id": pane, "text": "zzz", "keys": ["enter", "nokey"]}),
    );
    assert_eq!(code, "invalid_key");
    world.says(&["pane", "send-text", &pane, "echo a"]);
    world.says(&["pane", "send-keys", &pane, "space", "b", "enter"]);
    wait_until("the command ran", || world.read(&pane).contains("\na b\n"));
    let screen = world.read(&pane);
    assert!(!screen.contains(['x', 'y', 'z']), "{screen}");

    // The modes of the program count: it asked for brackets around pasted text.
    let program = "clear; printf '\\033[?2004h'; head -n 2 | cat -v; printf '\\033[?2004l'";
    world.says(&["pane", "run", &pane, program]);
    std::thread::sleep(Duration::from_millis(500));
    world.says(&["pane", "run", &pane, "one\ntwo"]);
    wait_until("the text arrived", || {
        world.read(&pane).contains("^[[200~one\ntwo^[[201~\n$")
    });
}

#[test]
fn a_command_reads_styles_wide_characters_and_wrapped_lines() {
    let world = world!("read");
    let (pane, terminal) = world.workspace();
    let program = "clear; printf '\\033[31mred\\033[0m 世界\\n\\n\\n'; printf 'x%.0s' $(seq 1 200); echo; seq 1 100; echo e''nd";
    world.says(&["pane", "run", &pane, program]);
    world.says(&["pane", "wait-output", &pane, "--match", "end", "--timeout", "20000"]);

    let read = |args: &[&str]| world.says(&[&["pane", "read", &pane], args].concat());
    let recent = read(&["--source", "recent", "--lines", "1000"]);
    assert!(recent.starts_with("red 世界\n\n\nxxx"), "{recent}");
    let unwrapped = read(&["--source", "recent-unwrapped", "--lines", "1000"]);
    assert!(unwrapped.contains(&"x".repeat(200)), "{unwrapped}");
    let styled = read(&["--source", "recent", "--lines", "1000", "--ansi"]);
    assert!(styled.contains("\u{1b}[31mred"), "{styled:?}");
    assert_eq!(read(&["--source", "recent"]).lines().count(), 80);
    assert_eq!(read(&["--lines", "3"]), "100\nend\n$\n");

    let cut = world.api("pane.read", json!({"pane_id": pane, "source": "recent", "lines": 5}));
    assert_eq!(cut["read"]["truncated"], true, "{cut}");
    let scroll = world.api("pane.get", json!({"pane_id": pane}));
    assert!(scroll["pane"]["scroll"]["max_offset_from_bottom"].as_u64() > Some(20), "{scroll}");

    // Looking changes nothing about the terminal.
    let record = world.core(&["get", &terminal]);
    assert_eq!((&record["cols"], &record["rows"]), (&json!(120), &json!(40)), "{record}");
}

#[test]
fn waiting_finds_lines_that_are_there_and_that_come() {
    let world = world!("wait");
    let (pane, _) = world.workspace();
    let wait = |args: &[&str]| world.run(&[&["pane", "wait-output", &pane], args].concat());
    world.says(&["pane", "run", &pane, "echo fi''rst; sleep 2; echo sec''ond 42"]);
    let found = wait(&["--match", "second", "--timeout", "20000"]);
    assert!(found.status.success(), "{found:?}");
    let begun = Instant::now();
    let found = wait(&["--regex", "^second \\d+$", "--timeout", "20000"]);
    let answer: Value = serde_json::from_slice(&found.stdout).unwrap();
    assert_eq!(answer["result"]["matched_line"], "second 42");
    assert!(begun.elapsed() < Duration::from_secs(10), "it was there already");

    let broken = wait(&["--regex", "("]);
    assert_eq!(broken.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&broken.stderr).contains("invalid_regex"));
    let never = wait(&["--match", "never", "--timeout", "300"]);
    assert_eq!(never.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&never.stderr).contains("timeout"));
}

#[test]
fn a_command_looks_through_a_screen_until_it_changes() {
    let world = world!("copy");
    let (pane, _) = world.workspace();
    world.says(&["pane", "run", &pane, "clear; echo some words, more Words"]);
    world.says(&["pane", "wait-output", &pane, "--match", "more Words", "--timeout", "20000"]);
    let motion = json!({"pane_id": pane, "cursor": {"row": 0, "col": 0}, "motion": "next_word_start"});
    let moved = world.api("pane.copy_motion", motion);
    assert_eq!(moved["cursor"], json!({"row": 0, "col": 5}));
    let revision = &moved["content_revision"];

    // Each command is a process of its own, and still knows what the one before saw.
    let search = |query: &str| {
        json!({"pane_id": pane, "query": query, "direction": "forward",
               "cursor": {"row": 0, "col": 20}, "content_revision": revision})
    };
    let found = world.api("pane.copy_search", search("words"));
    assert_eq!((&found["total"], &found["current"]), (&json!(2), &json!(0)), "it wraps: {found}");
    let found = world.api("pane.copy_search", search("Words"));
    assert_eq!(found["total"], 1, "a capital letter counts: {found}");
    let long = "x".repeat(4097);
    assert_eq!(world.api_fails("pane.copy_search", search(&long)), "query_too_large");
    let selection = json!({"pane_id": pane, "content_revision": revision,
                           "anchor": {"row": 0, "col": 5}, "cursor": {"row": 0, "col": 9}});
    let text = world.api("pane.selection.read", selection.clone());
    assert_eq!(text["text"], "words");

    world.says(&["pane", "run", &pane, "echo new"]);
    world.says(&["pane", "wait-output", &pane, "--regex", "^new$", "--timeout", "20000"]);
    assert_eq!(world.api_fails("pane.selection.read", selection), "stale_content");
    assert_eq!(world.api_fails("pane.copy_search", search("words")), "stale_content");
    let scroll = json!({"pane_id": pane, "offset_from_bottom": 1});
    assert_eq!(world.api_fails("pane.scroll", scroll), "no_window");
    assert_eq!(world.api_fails("pane.edit_scrollback", json!({"pane_id": pane})), "no_window");
}

#[test]
fn a_command_finds_links_until_they_scroll_away() {
    let world = world!("links");
    let (pane, _) = world.workspace();
    let link = "printf '\\033]8;;https://example.org/hidden\\007click\\033]8;;\\007 https://example.org/plain\\n'";
    world.says(&["pane", "run", &pane, &format!("clear; {link}")]);
    world.says(&["pane", "wait-output", &pane, "--match", "click", "--timeout", "20000"]);
    let at = |col: u16| json!({"pane_id": pane, "col": col, "viewport_row": 0, "offset_from_bottom": 0});
    let hidden = world.api("pane.link.activate", at(2));
    assert_eq!(hidden["url"], "https://example.org/hidden");
    let plain = world.api("pane.link.activate", at(10));
    assert_eq!((&plain["url"], &plain["handled"]), (&json!("https://example.org/plain"), &json!(false)));
    let regions = world.api("pane.link.resolve", at(10));
    assert_eq!(regions["regions"].as_array().map(Vec::len), Some(1), "{regions}");

    world.says(&["pane", "run", &pane, "seq 1 60"]);
    world.says(&["pane", "wait-output", &pane, "--regex", "^60$", "--timeout", "20000"]);
    assert_eq!(world.api("pane.link.activate", at(2))["url"], Value::Null);
}

#[test]
fn clearing_empties_every_window_but_keeps_a_typed_command() {
    let world = world!("clear");
    let (pane, _) = world.workspace();
    world.says(&["pane", "run", &pane, "seq 1000 1100"]);
    world.says(&["pane", "wait-output", &pane, "--match", "1100", "--timeout", "20000"]);
    let windows = [world.window(&[], 100, 30), world.window(&[], 100, 30)];
    windows.iter().for_each(|window| window.wait_for("1100"));
    world.says(&["pane", "send-text", &pane, "half a com"]);
    windows.iter().for_each(|window| window.wait_for("half a com"));

    world.api("pane.clear", json!({"pane_id": pane}));
    for window in &windows {
        window.wait_without("1100");
        window.wait_for("$ half a com");
    }
    let read = world.says(&["pane", "read", &pane, "--source", "recent", "--lines", "1000"]);
    assert_eq!(read, "$ half a com\n");
    let late = world.window(&[], 100, 30);
    late.wait_for("$ half a com");
    assert!(!late.screen().contains("1100"));
}

#[test]
fn a_pane_tells_its_processes_and_folders() {
    let world = world!("procs");
    let (pane, _) = world.workspace();
    let idle = world.api("pane.process_info", json!({"pane_id": pane}));
    let shell = idle["process_info"]["shell_pid"].clone();
    assert_eq!(idle["process_info"]["foreground_process_group_id"], shell);

    world.says(&["pane", "run", &pane, "cd /usr && sleep 60 | cat | tail"]);
    let names = || {
        let info = world.api("pane.process_info", json!({"pane_id": pane}));
        let processes = info["process_info"]["foreground_processes"].clone();
        let processes = processes.as_array().unwrap();
        let mut names: Vec<_> = processes
            .iter()
            .map(|process| {
                assert_eq!(process["cwd"], "/usr", "{info}");
                process["name"].as_str().unwrap().to_owned()
            })
            .collect();
        names.sort();
        names
    };
    wait_until("the pipeline runs", || names() == ["cat", "sleep", "tail"]);
    let info = world.api("pane.get", json!({"pane_id": pane}));
    assert_eq!(info["pane"]["foreground_cwd"], "/usr");

    // A shell on another machine tells its folder too. That isn't one of here.
    world.says(&["pane", "send-keys", &pane, "ctrl+c"]);
    let elsewhere = "printf '\\033]7;file://other/srv/there\\007'; echo to''ld";
    world.says(&["pane", "run", &pane, elsewhere]);
    world.says(&["pane", "wait-output", &pane, "--match", "told", "--timeout", "20000"]);
    let info = world.api("pane.get", json!({"pane_id": pane}));
    assert_eq!(info["pane"]["cwd"], "/usr", "{info}");
    let here = "printf '\\033]7;file:///usr/share\\007'; echo aga''in";
    world.says(&["pane", "run", &pane, here]);
    world.says(&["pane", "wait-output", &pane, "--match", "again", "--timeout", "20000"]);
    let info = world.api("pane.get", json!({"pane_id": pane}));
    assert_eq!(info["pane"]["cwd"], "/usr/share", "{info}");
}
