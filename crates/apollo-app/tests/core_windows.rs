//! Windows and commands at the same time, with the real program on a real core.
#![cfg(unix)]

use serde_json::Value;

#[path = "support/world.rs"]
mod world;
use world::{wait_until, Window, World};

/// The leader key of control mode, which `esc` leaves.
const CONTROL: &str = "\x11";

fn names(world: &World, list: &str, field: &str) -> Vec<String> {
    let listed = world.result(&[list, "list", "--json"]);
    listed[format!("{list}s")]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one[field].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// The folder with the sockets inside a window's process.
fn folders_of_windows() -> Vec<std::path::PathBuf> {
    std::fs::read_dir("/tmp")
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("apollo.sock").exists())
        .collect()
}

#[test]
fn two_windows_and_a_command_share_the_layout() {
    let Some(world) = World::new("two") else {
        return;
    };
    let mut first = Window::open(&world, &[]);
    first.wait_for("$");
    let mut second = Window::open(&world, &[]);
    second.wait_for("$");
    assert_eq!(
        names(&world, "workspace", "workspace_id").len(),
        1,
        "the second made none"
    );

    // What one types, the other shows.
    first.types("echo one-$((40+2))\r");
    first.wait_for("one-42");
    second.wait_for("one-42");

    // What a command changes, both show.
    let root = world.root.to_str().unwrap().to_owned();
    world.json(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "shop",
        "--no-focus",
    ]);
    world.json(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "lab",
        "--no-focus",
    ]);
    for window in [&first, &second] {
        window.types(&format!("{CONTROL}w"));
        window.wait_for("shop");
        window.wait_for("lab");
        window.types("\x1b");
        window.wait_without("shop");
    }

    // Many changes at once, none lost.
    std::thread::scope(|scope| {
        for name in ["a", "b", "c", "d"] {
            let (world, root) = (&world, &root);
            scope.spawn(move || {
                for number in 0..5 {
                    let label = format!("{name}{number}");
                    world.json(&["workspace", "create", "--cwd", root, "--label", &label]);
                }
            });
        }
    });
    let labels = names(&world, "workspace", "label");
    for name in ["a", "b", "c", "d"] {
        for number in 0..5 {
            assert!(labels.contains(&format!("{name}{number}")), "{labels:?}");
        }
    }
    let mut ids = names(&world, "workspace", "workspace_id");
    assert_eq!(ids.len(), 23);
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 23, "an id was used twice");

    // One window ends and takes no program with it.
    let before = world.core(&["ls"])["terminals"].as_array().unwrap().len();
    assert_eq!(before, 23);
    first.types(&format!("{CONTROL}d"));
    assert!(first.end().success());
    assert_eq!(
        world.core(&["ls"])["terminals"].as_array().unwrap().len(),
        before
    );
    second.types("echo two-$((40+2))\r");
    second.wait_for("two-42");
    second.child.kill().unwrap();
    second.end();
    assert_eq!(
        world.core(&["ls"])["terminals"].as_array().unwrap().len(),
        before
    );
}

#[test]
fn a_command_moves_the_window_used_last_and_no_other() {
    let Some(world) = World::new("focus") else {
        return;
    };
    let first = Window::open(&world, &[]);
    first.wait_for("$");
    first.types("echo home-$((40+2))\r");
    first.wait_for("home-42");
    let second = Window::open(&world, &[]);
    second.wait_for("home-42");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    second.types("\r");

    let root = world.root.to_str().unwrap().to_owned();
    let made = world.result(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "new",
        "--focus",
    ]);
    second.wait_without("home-42");
    assert!(first.screen().contains("home-42"), "{}", first.screen());

    // A command sees what that window looks at.
    let current = world.result(&["pane", "current"]);
    assert_eq!(current["pane"]["pane_id"], made["root_pane"]["pane_id"]);

    let home = world.result(&["workspace", "list", "--json"])["workspaces"][0].clone();
    world.json(&["workspace", "focus", home["workspace_id"].as_str().unwrap()]);
    second.wait_for("home-42");
}

#[test]
fn closing_and_ending_a_pane_reaches_every_window() {
    let Some(world) = World::new("close") else {
        return;
    };
    let first = Window::open(&world, &[]);
    first.wait_for("$");
    let second = Window::open(&world, &[]);
    second.wait_for("$");
    let root = world.root.to_str().unwrap().to_owned();
    let shop = world.result(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "shop",
        "--no-focus",
    ]);
    let lab = world.result(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "lab",
        "--no-focus",
    ]);
    let id = |made: &Value, part: &str, field: &str| made[part][field].as_str().unwrap().to_owned();
    let terminal = id(&shop, "root_pane", "terminal_id");

    world.json(&[
        "workspace",
        "close",
        &id(&shop, "workspace", "workspace_id"),
    ]);
    assert!(!names(&world, "workspace", "label").contains(&"shop".into()));
    wait_until("its program ended", || {
        let list = world.core(&["ls", "--all"]);
        !list["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|one| one["address"] == *terminal)
    });

    // A shell that ends takes its workspace along, once, though two windows see it.
    world.run(&[
        "pane",
        "send-text",
        &id(&lab, "root_pane", "pane_id"),
        "exit\n",
    ]);
    wait_until("the workspace is gone", || {
        !names(&world, "workspace", "label").contains(&"lab".into())
    });
    assert_eq!(names(&world, "workspace", "label").len(), 1);
}

#[test]
fn a_window_survives_the_death_of_core() {
    let Some(world) = World::new("death") else {
        return;
    };
    let mut window = Window::open(&world, &[]);
    window.wait_for("$");
    window.types("echo before-$((40+2))\r");
    window.wait_for("before-42");
    let status = world.call("server.status", serde_json::json!({}));
    let core = status["pid"].as_i64().unwrap();
    // SAFETY: the core that this test started.
    unsafe { libc::kill(core as i32, libc::SIGKILL) };
    wait_until("core is back with the pane", || {
        window.types("echo after-$((40+2))\r");
        std::thread::sleep(std::time::Duration::from_millis(300));
        window.screen().contains("after-42")
    });
    assert_eq!(names(&world, "workspace", "workspace_id").len(), 1);
    window.types(&format!("{CONTROL}d"));
    assert!(window.end().success());
}

#[test]
fn a_window_whose_terminal_goes_leaves_nothing_behind() {
    let Some(world) = World::new("hangup") else {
        return;
    };
    let before = folders_of_windows();
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let new: Vec<_> = folders_of_windows()
        .into_iter()
        .filter(|folder| !before.contains(folder))
        .collect();
    let Window { mut child, .. } = window.hang_up();
    wait_until("the window ends", || child.try_wait().unwrap().is_some());
    assert!(!new.is_empty());
    let pid = child.process_id();
    assert!(
        new.iter().any(|folder| !folder.exists()),
        "{new:?} of {pid:?} is still there"
    );
    assert_eq!(
        world.core(&["ls"])["terminals"].as_array().unwrap().len(),
        1
    );
}
