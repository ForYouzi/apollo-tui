//! A workspace with parts on several machines, on a real core.
#![cfg(unix)]

use serde_json::{json, Value};

#[path = "support/world.rs"]
mod world;

use world::World;

const GROUP: &str = "g-4be1c09a7d2f6635";

fn layout(world: &World) -> Value {
    world.call("doc.get", json!({"name": "apollo.layout"}))["value"].clone()
}

fn part(cwd: &str) -> Value {
    json!({"group_id": GROUP, "name": "Shop", "named_ms": 7, "cwd": cwd})
}

#[test]
fn a_part_has_its_mark_with_its_first_program() {
    let Some(world) = World::new("part") else {
        return;
    };
    // `~` is the home folder of that machine.
    std::fs::create_dir_all(world.root.join("h/shop")).unwrap();
    let refused = world.api_fails("workspace.add_part", part("~/nowhere"));
    assert_eq!(refused, "folder_not_found");
    let programs = || {
        world
            .programs(&world.session)
            .iter()
            .filter(|one| one["state"] == "live")
            .count()
    };
    let before = programs();

    let made = world.api("workspace.add_part", part("~/shop"));
    assert_eq!(made["workspace"]["label"], "Shop", "{made}");
    let id = made["workspace"]["workspace_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let shared = layout(&world);
    let spaces = shared["workspaces"].as_array().unwrap();
    let space = spaces
        .iter()
        .find(|space| space["id"] == id.as_str())
        .unwrap();
    assert_eq!(space["group"]["id"], GROUP);
    assert_eq!(
        (&space["group"]["name"], &space["group"]["named_ms"]),
        (&json!("Shop"), &json!(7))
    );
    assert!(
        space["cwd"].as_str().unwrap().ends_with("/h/shop"),
        "{space}"
    );
    assert_eq!(programs(), before + 1);

    // Somebody else was faster: it is a tab of the part that is there.
    let again = world.api("workspace.add_part", part("~/shop"));
    assert_eq!(again["tab"]["workspace_id"], id.as_str(), "{again}");
    let shared = layout(&world);
    let marked = shared["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|space| !space["group"].is_null());
    assert_eq!(marked.count(), 1);
}
