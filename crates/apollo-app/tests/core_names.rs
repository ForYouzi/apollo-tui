//! The names of agents, tabs and workspaces, on a real apollo-core: this program shows what core tells.

#![cfg(unix)]

#[path = "support/subscriber.rs"]
mod subscriber;
#[path = "support/world.rs"]
mod world;

use serde_json::Value;
use world::{wait_until, Window, World};

/// Says that it is an agent, and takes `title <words>` as the title of its session.
const AGENT: &str = r#"#!/bin/sh
printf '\033]7501;state=working:app=claude-code\007'
while read -r word rest; do
  [ "$word" = title ] && printf '\033]0;%s\007' "$rest"
done
"#;

fn world_with_an_agent(name: &str) -> Option<(World, Window, String, String)> {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new(name)?;
    world.configure(
        "onboarding = false\nlog = \"debug\"\n[terminal]\nshell_mode = \"non_login\"\ndefault_shell = \"/bin/sh\"\n\
         [ui]\nsidebar_start_collapsed = false\nsidebar_width = 50\n",
    );
    let folder = world.root.join("h/bin");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("claude"), AGENT).unwrap();
    let may_run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(folder.join("claude"), may_run).unwrap();
    std::fs::create_dir_all(world.root.join("h/storefront")).unwrap();
    let window = Window::open_known(&world);
    let pane = world.result(&["pane", "current"])["pane"].take();
    let text = |name: &str| pane[name].as_str().unwrap().to_owned();
    let (pane, terminal) = (text("pane_id"), text("terminal_id"));
    let agent = folder.join("claude");
    window.types(&format!(
        "cd {:?} && {agent:?}\r",
        world.root.join("h/storefront")
    ));
    wait_until("the agent is known", || {
        world.run(&["agent", "get", &pane]).status.success()
    });
    Some((world, window, pane, terminal))
}

/// Every log below a folder.
fn logs(folder: &std::path::Path) -> Vec<(std::path::PathBuf, String)> {
    let entries = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path());
    let found = entries.flat_map(|path| match path {
        path if path.is_dir() => logs(&path),
        path if path.extension().is_some_and(|kind| kind == "log") => {
            let text = std::fs::read_to_string(&path).unwrap();
            vec![(path, text)]
        }
        _ => Vec::new(),
    });
    found.collect()
}

/// The names that this program and core give, until both are as they should be.
fn same_everywhere(world: &World, terminal: &str, agent: &str, tab: &str, workspace: &str) {
    let first = |name: &str, list: &str| {
        let answer = world.result(&[name, "list", "--json"]);
        answer[list][0].clone()
    };
    let shown = |agent: &Value| agent["names"]["agent"].clone();
    wait_until(&format!("{agent} | {tab} | {workspace}"), || {
        let names = world.terminal(terminal)["names"].clone();
        let here = [
            shown(&first("agent", "agents")),
            first("tab", "tabs")["label"].clone(),
            first("workspace", "workspaces")["label"].clone(),
        ];
        let there = [&names["agent"], &names["tab"], &names["workspace"]];
        here == [agent, tab, workspace] && there == [agent, tab, workspace]
    });
}

#[test]
fn the_names_of_core_are_shown_from_the_start_and_after_every_change() {
    let Some((world, window, pane, terminal)) = world_with_an_agent("names") else {
        return;
    };
    let at = |agent: &str, tab: &str, workspace: &str| {
        same_everywhere(&world, &terminal, agent, tab, workspace);
    };
    at("storefront · storefront #1", "storefront #1", "storefront");
    window.types("title Fix the login\r");
    at("storefront · Fix the login", "Fix the login", "storefront");
    // Below the heading of its workspace the sidebar leaves that out.
    window.wait_for("Fix the login");
    window.wait_for("Working · <1m");
    window.wait_without("storefront · Fix the login");

    let workspace = pane.split(':').next().unwrap();
    world.result(&["workspace", "rename", workspace, "Shop"]);
    at("Shop · Fix the login", "Fix the login", "Shop");
    world.result(&["agent", "rename", &pane, "reviewer"]);
    at("reviewer", "reviewer", "Shop");
    let lists = world.says(&["agent", "list"]);
    assert!(lists.contains("reviewer"), "{lists}");
    window.wait_for("reviewer");
    // A command takes the name that a person gave, and no other.
    assert!(world.run(&["agent", "get", "reviewer"]).status.success());
    world.result(&["agent", "rename", &pane, "--clear"]);
    at("Shop · Fix the login", "Fix the login", "Shop");
    world.fails(&["agent", "get", "Fix the login"]);
    // With its workspace the agent has another name too, but nothing happened to its pane.
    let events = subscriber::Subscriber::start(&world, &[]);
    world.result(&["workspace", "rename", workspace, "Store"]);
    at("Store · Fix the login", "Fix the login", "Store");
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert_eq!(events.names(), ["workspace_renamed"]);
    world.result(&["workspace", "rename", workspace, "Shop"]);
    window.types("title Measure it\r");
    at("Shop · Measure it", "Measure it", "Shop");
    // A title is the text of a program, and in no log.
    let logs = logs(&world.root.join("s"));
    assert!(!logs.is_empty());
    for (file, text) in logs {
        assert!(
            !text.contains("Fix the login") && !text.contains("Measure it"),
            "{file:?}"
        );
    }
}
