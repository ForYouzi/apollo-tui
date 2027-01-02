//! A whole tab goes into another tab, and a pane goes one step or beside another one, on a real core.
#![cfg(unix)]

use serde_json::{json, Value};

#[path = "support/world.rs"]
mod world;

use world::{wait_until, Window, World};

fn text(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_else(|| panic!("{value}"))
        .to_owned()
}

/// The tab of this pane as `(one | other)` side by side and `(one / other)` below each other.
fn splits(world: &World, pane: &str) -> String {
    fn tell(node: &Value) -> String {
        if let Some(pane) = node["pane_id"].as_str() {
            return pane.to_owned();
        }
        let sign = if node["direction"] == "right" {
            '|'
        } else {
            '/'
        };
        format!(
            "({} {sign} {})",
            tell(&node["first"]),
            tell(&node["second"])
        )
    }
    tell(&world.api("layout.export", json!({"pane_id": pane}))["layout"]["root"])
}

fn split(world: &World, pane: &str, direction: &str) -> String {
    let made = world.api(
        "pane.split",
        json!({"target_pane_id": pane, "direction": direction}),
    );
    text(&made["pane"]["pane_id"])
}

fn terminal(world: &World, pane: &str) -> String {
    text(&world.api("pane.get", json!({"pane_id": pane}))["pane"]["terminal_id"])
}

/// A workspace: its id, its tab and its pane.
fn workspace(world: &World, label: &str) -> (String, String, String) {
    let cwd = world.root.to_str().unwrap();
    let made = world.api("workspace.create", json!({"cwd": cwd, "label": label}));
    let id = |of: &str, name: &str| text(&made[of][name]);
    (
        id("workspace", "workspace_id"),
        id("tab", "tab_id"),
        id("root_pane", "pane_id"),
    )
}

fn alive(world: &World) -> usize {
    let programs = world.programs(&world.session);
    programs
        .iter()
        .filter(|program| program["state"] == "live")
        .count()
}

#[test]
fn a_tab_goes_into_another_tab_and_its_programs_run_on() {
    let Some(world) = World::new("join") else {
        return;
    };
    let (shop, first, a) = workspace(&world, "Shop");
    let b = split(&world, &a, "right");
    let made = world.api("tab.create", json!({"workspace_id": shop, "label": "logs"}));
    let (second, c) = (
        text(&made["tab"]["tab_id"]),
        text(&made["root_pane"]["pane_id"]),
    );
    let programs = [&a, &b, &c].map(|pane| terminal(&world, pane));

    // With a name of its own, a tab with one pane gives that to the pane.
    let joined = world.result(&[
        "tab",
        "join",
        &second,
        "--into",
        &first,
        "--target-pane",
        &b,
        "--side",
        "up",
    ]);
    assert_eq!(joined["join"]["previous_tab_id"], second.as_str());
    assert!(joined["join"]["closed_workspace_id"].is_null());
    assert_eq!(splits(&world, &a), format!("({a} | ({c} / {b}))"));
    let moved = world.api("pane.get", json!({"pane_id": c}));
    assert_eq!(moved["pane"]["label"], "logs");
    assert_eq!([&a, &b, &c].map(|pane| terminal(&world, pane)), programs);

    // The last tab of a workspace takes it along, and the old ids of the panes go on to work.
    let (docs, guide, d) = workspace(&world, "Docs");
    let joined = world.result(&["tab", "join", &first, "--into", &guide, "--side", "left"]);
    assert_eq!(joined["join"]["closed_workspace_id"], shop.as_str());
    let shown = splits(&world, &d);
    assert!(
        shown.starts_with("((") && shown.ends_with(&format!("| {d})")),
        "{shown}"
    );
    for (pane, program) in [&a, &b, &c].into_iter().zip(&programs) {
        let found = world.api("pane.get", json!({"pane_id": pane}));
        assert_eq!(found["pane"]["terminal_id"], program.as_str());
        assert_eq!(found["pane"]["workspace_id"], docs.as_str());
    }
    assert_eq!(
        world.result(&["tab", "list"])["tabs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(alive(&world), 4);

    let itself = json!({"tab_id": guide, "into_tab_id": guide});
    assert_eq!(world.api_fails("tab.join", itself), "tab_join_refused");
    let gone = json!({"tab_id": first, "into_tab_id": guide});
    assert_eq!(world.api_fails("tab.join", gone), "tab_not_found");
}

#[test]
fn a_pane_moves_by_steps_and_beside_any_other_pane() {
    let Some(world) = World::new("step") else {
        return;
    };
    let (_, _, a) = workspace(&world, "Shop");
    let step = |pane: &str, to: &str| {
        let went = world.result(&["pane", "move", pane, "--direction", to]);
        went["move_result"].clone()
    };
    let alone = step(&a, "left");
    assert_eq!(
        (&alone["changed"], &alone["reason"]),
        (&json!(false), &json!("only_pane"))
    );

    let b = split(&world, &a, "right");
    let programs = [&a, &b].map(|pane| terminal(&world, pane));
    assert_eq!(step(&b, "down")["changed"], true);
    assert_eq!(splits(&world, &a), format!("({a} / {b})"));
    let edge = step(&b, "down");
    assert_eq!(
        (&edge["changed"], &edge["reason"]),
        (&json!(false), &json!("edge"))
    );
    step(&b, "left");
    assert_eq!(splits(&world, &a), format!("({b} | {a})"));

    // A zoomed tab shows the move.
    world.api("pane.zoom", json!({"pane_id": b, "mode": "on"}));
    step(&b, "right");
    assert_eq!(splits(&world, &a), format!("({a} | {b})"));
    let tab = world.api("pane.layout", json!({"pane_id": a}));
    assert_eq!(tab["layout"]["zoomed"], false);

    // Beside a pane of another workspace.
    let (docs, _, c) = workspace(&world, "Docs");
    let went = world.result(&["pane", "move", &b, "--direction", "left", "--beside", &c]);
    let now = text(&went["move_result"]["pane"]["pane_id"]);
    assert_eq!(went["move_result"]["pane"]["workspace_id"], docs.as_str());
    assert_eq!(splits(&world, &c), format!("({now} | {c})"));
    assert_eq!([&a, &b].map(|pane| terminal(&world, pane)), programs);
    assert_eq!(alive(&world), 3);
    let itself = json!({"pane_id": a, "direction": "left", "beside_pane_id": a});
    assert_eq!(
        world.api_fails("pane.step", itself),
        "target_pane_not_found"
    );
}

#[test]
fn a_person_moves_a_tab_and_a_pane_with_the_keys() {
    let Some(world) = World::new("keys-move") else {
        return;
    };
    let (shop, first, a) = workspace(&world, "Shop");
    let made = world.api(
        "tab.create",
        json!({"workspace_id": shop, "label": "logs", "focus": true}),
    );
    let c = text(&made["root_pane"]["pane_id"]);
    let window = Window::open_known(&world);
    window.types("\x11T");
    window.wait_for("Move this tab into");
    // The list takes Enter once it was drawn.
    wait_until("the place is marked", || {
        if window.screen().contains("Move this tab into") {
            window.types("\r");
        }
        window.screen().contains("goes here, at the right of")
    });
    window.types("\x1b[D");
    window.wait_for("goes here, at the left of");
    window.types("\r");
    wait_until("the tab is in the other one", || {
        world.result(&["tab", "list"])["tabs"]
            .as_array()
            .unwrap()
            .len()
            == 1
    });
    assert_eq!(splits(&world, &a), format!("({c} | {a})"));
    assert_eq!(
        text(&world.api("pane.get", json!({"pane_id": c}))["pane"]["tab_id"]),
        first
    );

    // It has the focus, so the next key moves it.
    window.types("\x11\x1bj");
    wait_until("the pane is below the other one", || {
        splits(&world, &a) == format!("({a} / {c})")
    });
    window.types("\x11\x1bj");
    window.wait_for("Already at the bottom");
    assert_eq!(alive(&world), 2);
}
