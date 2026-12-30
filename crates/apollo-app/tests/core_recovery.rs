//! Terminals that lost their program come back, with the real program on a real core.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/core_world.rs"]
mod core_world;
#[path = "support/own_folders.rs"]
mod own_folders;

use core_world::World;

fn physical(path: &str) -> PathBuf {
    std::fs::canonicalize(Path::new(path)).unwrap()
}

#[test]
fn layout_names_and_folders_stay_after_a_crash_and_a_stop() {
    for clean in [false, true] {
        let Some(world) = World::new(if clean { "stop" } else { "crash" }) else {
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

        // Commands find everything, and leave the terminals to a window.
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
        let records = world.records();
        assert_eq!(records.len(), 3);
        assert!(
            records.iter().all(|record| record["waiting"] == true),
            "{records:#?}"
        );

        let _window = world.window();
        world.all_run(3);
        assert_eq!(world.layout(), before);
        for (pane, folder) in [(&first, "one"), (&second, "two"), (&third, "two")] {
            let record = world.record(&world.terminal(pane));
            assert_eq!(record["cwd"], world.folder(folder), "{record:#}");
        }
    }
}

#[test]
fn a_pane_comes_back_in_the_folder_where_its_shell_was() {
    let Some(world) = World::new("cd") else {
        return;
    };
    let pane = world.workspace("one");
    let terminal = world.terminal(&pane);
    let window = world.window();
    world.json(&["pane", "run", &pane, &format!("cd {}", world.folder("two"))]);
    world.until("the new folder is known", || {
        let cwd = world.pane(&pane)["cwd"].clone();
        cwd.as_str()
            .is_some_and(|cwd| physical(cwd) == physical(&world.folder("two")))
    });
    drop(window);
    world.crash();
    let _window = world.window();
    world.all_run(1);
    let cwd = world.record(&terminal)["cwd"].as_str().unwrap().to_owned();
    assert_eq!(physical(&cwd), physical(&world.folder("two")));
}

#[test]
fn a_pane_whose_folder_is_gone_waits_and_says_so() {
    let Some(world) = World::new("gone") else {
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
    window.shows("Saved directory is unavailable");
    assert_eq!(world.record(&gone)["waiting"], true);

    std::fs::create_dir(world.folder("two")).unwrap();
    let _second = world.window();
    world.all_run(2);
    assert_eq!(world.record(&gone)["cwd"], world.folder("two"));
    window.shows_no("Saved directory is unavailable");
}

#[test]
fn an_agent_goes_on_with_its_conversation_once() {
    let Some(world) = World::new("agent") else {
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
    let left = format!("tui.agent.{}", world.terminal(&old));
    let left = world.call("doc.get", json!({"name": left}))["value"].clone();
    assert_eq!(left["session"], Value::Null);
}

#[test]
fn the_shell_of_the_config_runs_the_agent_and_stays() {
    let Some(world) = World::new("shell") else {
        return;
    };
    world.configure("[terminal]\ndefault_shell = \"/bin/bash\"\nshell_mode = \"non_login\"\n");
    let agent = world.workspace("one");
    let plain = world.split(&agent, "two");
    world.conversation(&agent, "mine", 1000);
    world.crash();
    let _window = world.window();
    world.all_run(2);
    world.until("the agent runs", || !world.starts().is_empty());
    assert_eq!(
        world.record(&world.terminal(&plain))["argv"],
        json!(["/bin/bash"])
    );
    let terminal = world.terminal(&agent);
    world.call("terminal.interrupt", json!({"terminal": terminal}));
    world.until("the shell is there after the agent", || {
        let foreground = world.record(&terminal)["foreground"].clone();
        foreground["argv"] == json!(["/bin/bash"])
    });
}

#[test]
fn agents_stay_away_when_the_setting_is_off() {
    let Some(world) = World::new("off") else {
        return;
    };
    let pane = world.workspace("one");
    // Core knows the command from before.
    world.conversation(&pane, "mine", 1000);
    let terminal = world.terminal(&pane);
    let resume = json!({"terminal": terminal, "argv": ["claude", "--resume", "mine"]});
    world.call("terminal.resume", resume);
    world.configure("[session]\nresume_agents_on_restore = false\n");
    world.crash();
    let _window = world.window();
    world.all_run(1);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(world.starts(), Vec::<String>::new());
}

#[test]
fn an_open_window_brings_its_panes_back() {
    let Some(world) = World::new("open") else {
        return;
    };
    let first = world.workspace("one");
    world.split(&first, "two");
    let window = world.window();
    let before = world.layout();
    world.json(&["pane", "run", &first, "echo be''fore"]);
    window.shows("before");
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
        world.json(&["pane", "run", &first, "echo af''ter"]);
        world.until("the shell runs it", || {
            world.text(&terminal).contains("after")
        });
        window.shows("after");
        world.json(&["pane", "run", &first, "clear"]);
        window.shows_no("after");
    }
}

#[test]
fn a_command_brings_the_pane_back_that_it_uses() {
    let Some(world) = World::new("command") else {
        return;
    };
    let first = world.workspace("one");
    let second = world.split(&first, "two");
    world.crash();
    world.json(&["pane", "run", &second, "echo he''re"]);
    let (first, second) = (world.terminal(&first), world.terminal(&second));
    world.until("the command ran", || world.text(&second).contains("here"));
    assert_eq!(world.record(&first)["waiting"], true);
}

#[test]
fn twenty_panes_come_back_and_the_window_can_be_used_meanwhile() {
    let Some(world) = World::new("many") else {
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
    world.json(&["pane", "run", panes.last().unwrap(), "echo us''able"]);
    window.shows("usable");
    eprintln!("used after {:?}", started.elapsed());
    world.all_run(20);
}

#[test]
fn the_layout_follows_what_happened_behind_its_back() {
    let Some(world) = World::new("repair") else {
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
               "labels": {"tui.pane": "w1:p9", "tui.op": "op-late"}}),
    );
    let mut layout = world.layout();
    layout["workspaces"]
        .as_array_mut()
        .unwrap()
        .retain(|space| space["id"] == "w1");
    layout["closing"][&closed] = json!(1);
    layout["pending"]["op-late"] = json!({"pane": "w1:p9", "since_ms": 1});
    layout["later"] = json!("kept");
    world.put("tui.layout", layout);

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
