//! Lines of the command palette that no key has, in a real window on a real core.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use serde_json::Value;

#[path = "support/world.rs"]
mod world;

use world::{wait_until, Window, World};

/// Works until something is typed, and notes what that was.
const AGENT: &str = r#"#!/bin/sh
stty raw -echo
printf '\033]7501;state=working:app=claude-code\007'
cat > "$HOME/typed"
"#;

/// Finds a line and takes it.
fn choose(window: &Window, search: &str, line: &str) {
    window.types("\x11p");
    window.wait_for("Command palette");
    window.types(search);
    window.wait_for(line);
    // A line that is not drawn yet, or changed since, is not taken: the palette says so and stays.
    // Then a person presses Enter again.
    let is_open = || window.screen().contains("Command palette");
    let asked = Instant::now();
    while is_open() {
        assert!(
            asked.elapsed() < Duration::from_secs(20),
            "{line}:\n{}",
            window.screen()
        );
        window.types("\r");
        let drawn = Instant::now() + Duration::from_secs(1);
        while is_open() && Instant::now() < drawn {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn agents(world: &World, list: &str) -> Vec<Value> {
    let mut agents = world.result(&["agent", "list"]);
    serde_json::from_value(agents[list].take()).unwrap_or_default()
}

fn count(world: &World, what: &str) -> usize {
    let list = world.result(&[what, "list"]);
    list[format!("{what}s")].as_array().unwrap().len()
}

#[test]
fn an_agent_gets_a_name_stops_its_work_leaves_and_comes_back_from_the_palette() {
    let Some(world) = World::new("palette") else {
        return;
    };
    let bin = world.root.join("h/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("claude"), AGENT).unwrap();
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(bin.join("claude"), runs).unwrap();
    // A login shell could put another `claude` in front of this one.
    world.configure("onboarding = false\n[terminal]\nshell_mode = \"non_login\"\n");
    let mut window = Window::open_known(&world);

    choose(&window, "split vertical", "split vertical");
    wait_until("a second pane", || count(&world, "pane") == 2);
    choose(&window, "start agent", "Start an agent...");
    window.wait_for("Claude Code");
    window.types("\r");
    let works = || {
        let agents = agents(&world, "agents");
        agents.len() == 1 && agents[0]["agent_status"] == "working"
    };
    wait_until("the agent works", works);
    // The next lines are about the agent in front, whose tab the window shows a moment later.
    wait_until("the agent is in front", || {
        agents(&world, "agents")[0]["focused"] == true
    });

    choose(&window, "rename agent", "Rename agent");
    window.wait_for("Empty name clears the label");
    window.types("\x03night shift\r");
    window.wait_without("Empty name clears the label");
    wait_until("the agent has its name", || {
        agents(&world, "agents")[0]["name"] == "night shift"
    });

    choose(&window, "interrupt agent", "Interrupt agent");
    let typed = world.root.join("h/typed");
    wait_until("the key of the agent", || {
        std::fs::read(&typed).is_ok_and(|bytes| bytes == b"\x1b")
    });

    choose(&window, "agent to background", "Send agent to background");
    wait_until("it is in the background", || {
        agents(&world, "agents").is_empty() && agents(&world, "detached_agents").len() == 1
    });
    assert_eq!(count(&world, "pane"), 2);
    choose(&window, "bring back", "Bring back agent · night shift");
    wait_until("it is back", || agents(&world, "agents").len() == 1);
    assert!(agents(&world, "detached_agents").is_empty());

    // It came back in front, so the next lines are about its pane.
    let tabs = count(&world, "tab");
    choose(&window, "split vertical", "split vertical");
    wait_until("a pane beside it", || count(&world, "pane") == 4);
    choose(&window, "pane to new tab", "Move pane to new tab");
    wait_until("one more tab", || count(&world, "tab") == tabs + 1);
    choose(
        &window,
        "pane to new workspace",
        "Move pane to new workspace",
    );
    wait_until("one more workspace", || count(&world, "workspace") == 2);
    assert_eq!(count(&world, "pane"), 4, "none was closed");

    window = window.hang_up();
    window.end();
}
