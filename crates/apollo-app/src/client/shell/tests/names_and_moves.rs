//! Names, moves and the pin of a workspace with parts on several machines: an old fact writes nothing,
//! and what means one machine never does something on another one.

use super::by_space::{apart, by_workspace, cut, gives, id, lines, seen_in, shop, written, Machine, GROUP};
use super::super::joining::Home;
use super::super::tab_place::{Beside, Moved, Place};
use super::*;
use crate::api::schema::PaneDirection;
use apollo_layout::{Intent, Layout};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn layouts(machines: &[Machine]) -> Vec<Layout> {
    let layout = |machine: &Machine| (*machine.facts().session_facts.unwrap().shared.unwrap().layout).clone();
    machines.iter().map(layout).collect()
}

fn changed(layout: &Layout, change: impl FnOnce(&mut Value)) -> Layout {
    let mut value = serde_json::to_value(layout).unwrap();
    change(&mut value);
    Layout::read(value).unwrap()
}

/// The workspace of this layout got this name, at this time.
fn named(layout: &Layout, name: &str, at: u64) -> Layout {
    changed(layout, |layout| {
        let space = &mut layout["workspaces"][0];
        space["name"] = name.into();
        space["group"]["name"] = name.into();
        space["group"]["named_ms"] = at.into();
    })
}

fn home(at: usize, id_there: &str) -> Home {
    (id(at), id_there.to_owned())
}

fn notice(shell: &ClientShellState) -> (String, String) {
    let notice = shell.visible_endpoint_notice.as_ref().expect("it says why");
    (notice.title.clone(), notice.body.clone())
}

#[test]
fn a_machine_that_is_away_names_nothing_until_it_is_back() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    shell.layout_writes.take_waiting();
    let mut now = layouts(&machines);
    now[1] = named(&now[1], "Market", 50);
    gives(&mut shell, &machines, now.clone());
    cut(&mut shell, 1, 1);
    shell.keep_names_equal();
    assert_eq!(shell.layout_writes.take_waiting(), []);

    // A program without marks gave another name here. Nobody knows which of both is the newer one.
    now[0] = changed(&now[0], |layout| layout["workspaces"][0]["name"] = "Store".into());
    gives(&mut shell, &machines, now.clone());
    cut(&mut shell, 1, 1);
    shell.keep_names_equal();
    assert_eq!(shell.layout_writes.take_waiting(), []);

    gives(&mut shell, &machines, now);
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Online);
    shell.keep_names_equal();
    let after = written(&mut shell, &machines);
    let names: Vec<_> = after.iter().map(|layout| layout.workspaces[0].name.as_deref().unwrap()).collect();
    assert_eq!(names, ["Market", "Shop", "Market"], "those that had the older one");
}

#[test]
fn a_name_for_a_group_is_only_for_parts_that_are_still_in_it() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    shell.layout_writes.take_waiting();
    let mut now = layouts(&machines);
    now[1] = named(&now[1], "Market", 50);
    gives(&mut shell, &machines, now);
    shell.keep_names_equal();
    let expected = shell.layout_writes.expected_groups();
    assert_eq!(expected.len(), 2);
    for at in [0, 2] {
        assert_eq!(expected[&id(at)]["w1"], GROUP);
    }
}

#[test]
fn a_join_of_a_workspace_without_a_name_gives_both_what_is_shown() {
    let machines = apart();
    let mut shell = by_workspace(&machines);
    let mut now = layouts(&machines);
    now[0] = changed(&now[0], |layout| layout["workspaces"][0]["name"] = Value::Null);
    gives(&mut shell, &machines, now.clone());
    shell.layout_writes.take_waiting();
    shell.join_spaces(&home(0, "w1"), &home(1, "w1"), &mut ClientShellInput::default());
    let parts = shell.layout_writes.take_waiting();
    assert_eq!(parts.len(), 2);
    for (_, intents) in parts {
        let [Intent::Group { group: Some(group), .. }] = &intents[..] else { panic!("{intents:?}") };
        assert_eq!(group.name.as_deref(), Some("Shop"));
    }
}

fn place(moved: Moved, into: Home, beside: Beside) -> Place {
    Place { moved, into, beside, side: PaneDirection::Right }
}

#[test]
fn what_moves_from_a_machine_that_was_removed_moves_nothing_here() {
    let moves = [
        (Moved::Tab(home(2, "w1:t2")), Beside::Tab),
        (Moved::Pane(home(2, "w1:p2")), Beside::Pane("w1:p1".into())),
    ];
    for (moved, beside) in moves {
        let mut shell = by_workspace(&shop());
        lines(&mut shell);
        shell.endpoints.retain(|endpoint| endpoint.endpoint_id != id(2));
        let mut out = ClientShellInput::default();
        // A tab and a pane here have the same ids.
        shell.put(place(moved, home(0, "w1:t1"), beside), &mut out);
        assert!(out.actions.is_empty() && out.requests.is_empty());
        assert_eq!(shell.layout_writes.take_waiting(), []);
        assert_eq!(notice(&shell), ("Not moved".into(), "Its machine is not there any more.".into()));
    }
}

#[test]
fn a_machine_that_says_no_layout_moves_nothing_here() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let facts = shell.endpoints[2].facts.as_mut().unwrap();
    std::sync::Arc::make_mut(facts).shared = None;
    let mut out = ClientShellInput::default();
    shell.put(place(Moved::Tab(home(2, "w1:t2")), home(0, "w1:t1"), Beside::Tab), &mut out);
    assert!(out.actions.is_empty() && shell.layout_writes.take_waiting().is_empty());
    assert!(notice(&shell).1.contains("trainer has an older Apollo"), "{:?}", notice(&shell));
}

#[test]
fn a_place_goes_when_another_core_answers_for_its_machine() {
    let mut machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    let waits = |shell: &mut ClientShellState| {
        shell.open_place(Moved::Tab(home(2, "w1:t1")), home(0, "w1:t1"), &mut ClientShellInput::default());
    };
    waits(&mut shell);
    gives(&mut shell, &machines, layouts(&machines));
    assert!(matches!(shell.overlay, Some(ClientShellOverlay::Place(_))), "the same core");
    machines[2].core = "core-other";
    gives(&mut shell, &machines, layouts(&machines));
    assert!(shell.overlay.is_none());
    assert_eq!(notice(&shell).1, "Another computer answers there now.");
}

/// `Orders API` of devbox is seen beside `Fix the login` here.
fn mixed(machines: &[Machine]) -> Vec<Layout> {
    let view = |core: &str, space: Option<&str>| {
        json!({"core": core, "view": "0000000000000001", "since_ms": 1, "space": space})
    };
    let mut now = layouts(machines);
    now[0] = changed(&now[0], |layout| {
        let tab = &mut layout["workspaces"][0]["tabs"][0];
        tab["panes"]["w1:p8"] = json!({"app": {"shows": view("core-dev", None)}});
        tab["layout"] = json!({"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p8"}});
    });
    now[1] = changed(&now[1], |layout| {
        layout["workspaces"][0]["tabs"][0]["panes"]["w1:p1"]["shown"] = view("core-here", Some("w1"));
    });
    now
}

#[test]
fn a_mixed_tab_does_not_go_to_the_machine_that_runs_one_of_its_programs() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    gives(&mut shell, &machines, mixed(&machines));
    lines(&mut shell);
    shell.layout_writes.take_waiting();
    let goes = |shell: &mut ClientShellState, at: usize| {
        let moved = Moved::Tab(home(0, "w1:t1"));
        shell.put(place(moved, home(at, "w1:t1"), Beside::Tab), &mut ClientShellInput::default());
    };
    goes(&mut shell, 1);
    assert_eq!(shell.layout_writes.take_waiting(), []);
    let why = "Orders API in this tab runs on devbox itself. Move its pane there first.";
    assert_eq!(notice(&shell), ("Not moved".into(), why.into()));
    // To a third one it goes.
    goes(&mut shell, 2);
    let mut now = mixed(&machines);
    for (machine, intents) in shell.layout_writes.take_waiting() {
        let at = (0..3).find(|at| id(*at) == machine).unwrap();
        for intent in &intents {
            now[at] = now[at].apply(intent).unwrap().layout;
        }
    }
    assert!(seen_in(&machines, &now).iter().all(|(_, (at, _))| *at == 2));
}

#[test]
fn what_looks_left_behind_goes_only_when_all_layouts_were_read_again() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    // What devbox said last is older than what this computer says.
    let now = mixed(&machines);
    let late = vec![now[0].clone(), layouts(&machines).remove(1), now[2].clone()];
    gives(&mut shell, &machines, late.clone());
    shell.layout_writes.take_waiting();
    let start = Instant::now();
    let read = |layouts: &[Layout]| {
        let shared = machines.iter().zip(layouts).enumerate().take(2).map(|(at, (machine, layout))| {
            let mut shared = machine.facts().session_facts.unwrap().shared.unwrap();
            shared.layout = std::sync::Arc::new(layout.clone());
            (id(at), shared)
        });
        shared.collect::<Vec<_>>()
    };
    for minute in 0..3 {
        shell.tidy_layouts(start + Duration::from_secs(60 * minute), |_| true);
        let asked = shell.layout_writes.take_waiting();
        if minute == 0 {
            assert_eq!(asked, [(id(0), vec![]), (id(1), vec![])], "both are read, and nothing goes yet");
        } else {
            assert_eq!(asked, [], "it waits for that");
        }
    }
    shell.tidy_read(read(&now));
    assert_eq!(shell.layout_writes.take_waiting(), []);

    shell.tidy_layouts(start + Duration::from_secs(600), |_| true);
    shell.layout_writes.take_waiting();
    shell.tidy_read(read(&late));
    let gone = Intent::Hide { view: "0000000000000001".into() };
    assert_eq!(shell.layout_writes.take_waiting(), [(id(0), vec![gone])]);
}

/// Starts with `apollo --workspace <selector>`.
fn launched(shell: &mut ClientShellState, selector: &str) -> Result<ClientShellInput, String> {
    shell.set_launch_workspace(selector.into());
    shell.resolve_launch_workspace()
}

#[test]
fn a_window_for_one_workspace_has_all_its_parts() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    launched(&mut shell, "Shop").unwrap();
    assert!(shell.tree.pin.is_some());
    let tab = |tab: &str| ClientEndpointFocusTarget::Tab(tab.into());
    assert!(shell.pin_allows_target(&id(1), &tab("w1:t1")));
    assert!(shell.pin_allows_target(&id(2), &ClientEndpointFocusTarget::Pane("w1:p1".into())));
    assert!(!shell.pin_allows_target(&id(0), &tab("w2:t1")), "Docs");
    let agents: Vec<_> = shell.sidebar_cycle_targets(false).into_iter().map(|(machine, _)| machine).collect();
    assert!([id(0), id(1), id(2)].iter().all(|machine| agents.contains(machine)), "{agents:?}");

    // The person goes to the part on devbox, and the window is still about Shop.
    let mut out = ClientShellInput::default();
    assert!(shell.focus_or_activate(id(1), tab("w1:t1"), &mut out));
    assert!(shell.activate_endpoint_projection(&id(1)));
    lines(&mut shell);
    assert_eq!(shell.tree.pin.as_ref().map(|pin| &pin.endpoint_id), Some(&id(1)));
    assert!(shell.pin_allows_target(&id(0), &tab("w1:t2")));
}

#[test]
fn a_workspace_that_is_only_on_another_machine_is_found_when_that_answers() {
    let mut machines = apart();
    machines[1].spaces[0].0 = "Build farm";
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Connecting);
    assert!(launched(&mut shell, "Build farm").unwrap().actions.is_empty());
    assert!(shell.awaiting_workspace(), "devbox did not answer yet");
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Online);
    let out = shell.resolve_launch_workspace().unwrap();
    assert!(matches!(&out.actions[..], [ClientShellAction::ActivateEndpoint { endpoint_id, target: Some(ClientEndpointFocusTarget::Workspace(one)), .. }]
        if *endpoint_id == id(1) && one == "w1"));
    assert!(shell.activate_endpoint_projection(&id(1)));
    lines(&mut shell);
    assert_eq!(shell.tree.pin.as_ref().map(|pin| &pin.endpoint_id), Some(&id(1)));

    let mut shell = by_workspace(&machines);
    assert!(launched(&mut shell, "nobody").err().unwrap().contains("No workspace named"));
}
