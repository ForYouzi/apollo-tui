//! Names, moves and the pin of a workspace with parts on several machines: an old fact writes nothing,
//! and what means one machine never does something on another one.

use super::by_space::{
    apart, bar, by_workspace, click, cut, drag, gives, id, lines, release, seen_in, shop, window, words, Machine, GROUP,
};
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

    // A person gives another name here: the machines that are there get it, and it is the newest one.
    now[0] = changed(&now[0], |layout| layout["workspaces"][0]["name"] = "Store".into());
    gives(&mut shell, &machines, now.clone());
    cut(&mut shell, 1, 1);
    shell.keep_names_equal();
    for (machine, intents) in shell.layout_writes.take_waiting() {
        assert_ne!(machine, id(1));
        let at = if machine == id(0) { 0 } else { 2 };
        now[at] = now[at].apply(&intents[0]).unwrap().layout;
    }
    let names = |now: &[Layout]| -> Vec<_> {
        now.iter().map(|layout| layout.workspaces[0].name.clone().unwrap()).collect()
    };
    assert_eq!(names(&now), ["Store", "Market", "Store"]);

    gives(&mut shell, &machines, now.clone());
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Online);
    shell.keep_names_equal();
    for (_, intents) in shell.layout_writes.take_waiting() {
        now[1] = now[1].apply(&intents[0]).unwrap().layout;
    }
    assert_eq!(names(&now), ["Store", "Store", "Store"]);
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
    let expected = shell.layout_writes.expected();
    assert_eq!(expected.len(), 2);
    for (groups, skips) in expected {
        assert_eq!(groups[0]["w1"].as_deref(), Some(GROUP));
        assert!(skips);
    }
}

#[test]
fn a_join_stops_when_one_of_them_is_in_another_group_by_then() {
    let mut machines = shop();
    machines[2].spaces[0].1 = None;
    let mut shell = by_workspace(&machines);
    shell.layout_writes.take_waiting();
    shell.join_spaces(&home(2, "w1"), &home(1, "w1"), &mut ClientShellInput::default());
    let [(groups, skips)] = &shell.layout_writes.expected()[..] else { panic!() };
    assert!(!skips);
    let expected: Vec<_> = groups.iter().map(|groups| groups["w1"].as_deref()).collect();
    let steps = shell.layout_writes.take_waiting();
    let steps: Vec<_> = steps.into_iter().map(|(machine, intents)| (machine, intents.len())).zip(expected).collect();
    // The two that were chosen first, and each step only while those before are still in it.
    let (joined, apart) = (Some(GROUP), None);
    assert_eq!(steps, [
        ((id(1), 0), joined),
        ((id(2), 1), apart),
        ((id(2), 0), joined),
        ((id(1), 1), joined),
        ((id(2), 0), joined),
        ((id(1), 0), joined),
        ((id(0), 1), joined),
    ]);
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
    let mut parts = shell.layout_writes.take_waiting();
    parts.retain(|(_, intents)| !intents.is_empty());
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

    // A tab that is held: the button is still down, and the hand goes on.
    let (machines, other) = (shop(), machines);
    for gone in [false, true] {
        let mut shell = by_workspace(&machines);
        let mut big = surface();
        big.panes[0].pane_id = "w1:p1".into();
        shell.set_pane_surface(big);
        bar(&mut shell);
        let (tab, ..) = shell.hits.far_tabs[2].clone();
        let pane = shell.hits.panes[0].rect;
        let point = (pane.right() - 1, pane.y + pane.height / 2);
        click(&mut shell, (tab.x + 4, tab.y));
        drag(&mut shell, point);
        assert!(shell.marked_place().is_some());
        if gone {
            shell.retire_endpoint(&id(2));
            shell.set_endpoint_status(&id(2), ClientEndpointStatus::Online);
        }
        shell.install_endpoint_snapshot(&id(2), 1, other[2].facts(), false);
        drag(&mut shell, point);
        assert!(shell.marked_place().is_none() && !shell.drags_a_program());
        let out = release(&mut shell, point);
        assert!(out.actions.is_empty() && shell.layout_writes.take_waiting().is_empty());
    }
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
    shell.resolve_launch_workspace(Instant::now())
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
    let out = shell.resolve_launch_workspace(Instant::now()).unwrap();
    assert!(matches!(&out.actions[..], [ClientShellAction::ActivateEndpoint { endpoint_id, target: Some(ClientEndpointFocusTarget::Workspace(one)), .. }]
        if *endpoint_id == id(1) && one == "w1"));
    assert!(shell.activate_endpoint_projection(&id(1)));
    lines(&mut shell);
    assert_eq!(shell.tree.pin.as_ref().map(|pin| &pin.endpoint_id), Some(&id(1)));

    let mut shell = by_workspace(&machines);
    assert!(launched(&mut shell, "nobody").err().unwrap().contains("No workspace named"));
}

#[test]
fn which_workspace_a_window_starts_with_does_not_depend_on_who_answers_first() {
    // No `Shop` here, and two on other machines that nobody joined.
    let mut machines = apart();
    (machines[0].spaces[0].0, machines[1].spaces[0].0, machines[2].spaces[0].0) = ("Home", "Shop", "Shop");
    for late in [1, 2] {
        let mut shell = by_workspace(&machines);
        shell.set_endpoint_status(&id(late), ClientEndpointStatus::Connecting);
        assert!(launched(&mut shell, "Shop").unwrap().actions.is_empty());
        shell.set_endpoint_status(&id(late), ClientEndpointStatus::Online);
        let refused = shell.resolve_launch_workspace(Instant::now()).err().unwrap();
        assert!(refused.contains("Ambiguous"), "{refused}");
    }
    // One of them doesn't answer in time: then it is the one that did.
    let mut shell = by_workspace(&machines);
    shell.set_endpoint_status(&id(2), ClientEndpointStatus::Connecting);
    assert!(launched(&mut shell, "Shop").unwrap().actions.is_empty());
    let later = Instant::now() + Duration::from_secs(9);
    assert!(!shell.launch_is_due(Instant::now()) && shell.launch_is_due(later));
    let out = shell.resolve_launch_workspace(later).unwrap();
    assert!(matches!(&out.actions[..], [ClientShellAction::ActivateEndpoint { endpoint_id, .. }] if *endpoint_id == id(1)));
}

#[test]
fn a_machine_that_is_away_says_no_name_for_a_start() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    let mut now = layouts(&machines);
    now[1] = named(&now[1], "Market", 50);
    gives(&mut shell, &machines, now);
    cut(&mut shell, 1, 1);
    shell.set_launch_workspace("Market".into());
    let out = shell.resolve_launch_workspace(Instant::now() + Duration::from_secs(9)).unwrap();
    assert!(out.actions.is_empty() && shell.tree.pin.is_none() && shell.tree.pending_pin.is_none());
}

#[test]
fn by_machine_the_list_of_one_workspace_has_what_the_keys_go_to() {
    let mut shell = window("", &shop());
    lines(&mut shell);
    launched(&mut shell, "Shop").unwrap();
    let shown = words(&mut shell);
    for name in ["Fix the login", "Orders API", "api logs", "Rank products"] {
        assert!(shown.iter().any(|line| line.contains(name)), "{name}: {shown:?}");
    }
    assert!(!shown.iter().any(|line| line.contains("Write the guide")), "{shown:?}");
    for machine in ["devbox", "trainer"] {
        assert!(shown.iter().any(|line| line.contains(machine)), "{machine}: {shown:?}");
    }
    let rows: HashSet<_> = shell.tree.roster.rows.iter().filter_map(|row| match &row.pane()?.id.target {
        ClientNavigatorTarget::Pane { endpoint_id, pane_id } => Some((endpoint_id.clone(), pane_id.clone())),
        _ => None,
    }).collect();
    let keys: HashSet<_> = shell.sidebar_cycle_targets(true).into_iter().collect();
    assert_eq!(rows, keys);

    // The navigator says which machine each row is on.
    shell.open_navigator_overlay();
    let Some(ClientShellOverlay::Navigator(navigator)) = &shell.overlay else { panic!() };
    let rows = render::client_navigator_rows(&shell.endpoints, &shell.active_endpoint_id, navigator);
    let machines: Vec<_> = rows.iter().filter(|row| row.depth == 0).map(|row| row.label.as_str()).collect();
    assert_eq!(machines.len(), 3, "{machines:?}");
}

#[test]
fn a_pin_is_not_for_another_core_with_the_same_ids() {
    let mut machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    launched(&mut shell, "Shop").unwrap();
    assert!(shell.tree.pin.is_some());
    machines[0].core = "core-other";
    let mut facts = machines[0].facts();
    facts.core.revision += 1;
    shell.install_endpoint_snapshot(&id(0), 1, facts, true);
    assert!(shell.tree.pin.is_none());
}

/// Engines that only hear: what goes to them comes back from `send_layout_writes`.
fn engines() -> crate::client::endpoint::EndpointRegistry {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry, EndpointTransport};
    struct Hears;
    impl EndpointTransport for Hears {
        fn send(&mut self, _: &crate::protocol::ClientMessage) -> std::io::Result<()> {
            Ok(())
        }
    }
    let can = EndpointNegotiation::new(Vec::new(), vec!["layout_write".into()]);
    let mut engines = EndpointRegistry::empty();
    for at in 0..3 {
        engines.insert(id(at), Hears, 1, can.clone(), at == 0);
    }
    engines
}

type Write = crate::protocol::endpoint::EndpointLayoutWrite;

fn sent(shell: &mut ClientShellState, engines: &crate::client::endpoint::EndpointRegistry, now: Instant) -> Vec<(ClientEndpointId, Write)> {
    let (messages, _) = shell.send_layout_writes(engines, now);
    let writes = messages.into_iter().map(|(machine, message)| match message {
        ClientMessage::EndpointControl { data, .. } => (machine, serde_json::from_str(&data).unwrap()),
        other => panic!("{other:?}"),
    });
    writes.collect()
}

fn is_written(shell: &mut ClientShellState, (machine, write): &(ClientEndpointId, Write)) {
    let boot_id = write.boot_id.clone();
    let written = crate::protocol::endpoint::EndpointLayoutWritten { boot_id, id: write.id, made: Vec::new(), layout: None, error: None };
    shell.receive_layout_written(machine, 1, written);
}

#[test]
fn what_waits_for_another_write_is_not_for_another_core() {
    let (mut machines, engines) = (shop(), engines());
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    let now = Instant::now();
    shell.layout_writes.take_waiting();
    let moved = Moved::Pane(home(1, "w1:p1"));
    shell.put(place(moved, home(0, "w1:t1"), Beside::Pane("w1:p1".into())), &mut ClientShellInput::default());
    let first = sent(&mut shell, &engines, now);
    let [one] = &first[..] else { panic!("{first:?}") };
    assert_eq!((&one.0, one.1.core.as_deref()), (&id(0), Some("core-here")));
    machines[1].core = "core-other";
    let mut facts = machines[1].facts();
    facts.core.revision += 1;
    shell.install_endpoint_snapshot(&id(1), 1, facts, false);
    is_written(&mut shell, one);
    assert!(sent(&mut shell, &engines, now).is_empty(), "nothing is switched there");
    assert_eq!(notice(&shell), ("Not moved".into(), "Another computer answers there now.".into()));
}

#[test]
fn a_layout_that_is_only_read_holds_up_nothing() {
    let (machines, engines) = (shop(), engines());
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    shell.layout_writes.take_waiting();
    let mut now = mixed(&machines);
    now[1] = layouts(&machines).remove(1);
    gives(&mut shell, &machines, now.clone());
    let start = Instant::now() + Duration::from_secs(600);
    let reads = sent(&mut shell, &engines, start);
    assert!(!reads.is_empty() && reads.iter().all(|(_, write)| write.intents.is_empty()), "{reads:?}");
    now[2] = named(&now[2], "Market", 50);
    gives(&mut shell, &machines, now);
    let names = sent(&mut shell, &engines, start);
    let machines: Vec<_> = names.iter().map(|(machine, _)| machine.clone()).collect();
    assert_eq!(machines, [id(0), id(1)], "{names:?}");
}

#[test]
fn a_tab_that_is_held_over_another_machine_goes_nowhere_when_that_is_another_one() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    bar(&mut shell);
    let (held, ..) = shell.hits.far_tabs[2].clone();
    let (over, ..) = shell.hits.far_tabs[0].clone();
    click(&mut shell, (held.x + 4, held.y));
    drag(&mut shell, (held.x + 4, held.y + 3));
    drag(&mut shell, (over.x + 4, over.y));
    assert!(shell.drags_a_program() && shell.marked_place().is_none());
    let mut other = shop();
    other[1].core = "core-other";
    shell.install_endpoint_snapshot(&id(1), 1, other[1].facts(), false);
    assert!(!shell.drags_a_program());
    let mut out = ClientShellInput::default();
    shell.tick_held_tab(Instant::now() + Duration::from_secs(2), &mut out);
    assert!(out.actions.is_empty());
}

#[test]
fn a_pin_has_the_parts_that_its_workspace_has_now() {
    let machines = apart();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    launched(&mut shell, "Shop").unwrap();
    let there = ClientEndpointFocusTarget::Tab("w1:t1".into());
    assert!(!shell.pin_allows_target(&id(1), &there), "nobody joined them yet");
    let joined = layouts(&shop());
    gives(&mut shell, &shop(), joined.clone());
    lines(&mut shell);
    assert!(shell.pin_allows_target(&id(1), &there));
    let helper = ClientEndpointFocusTarget::Pane("far-Load test".into());
    assert!(shell.pin_allows_target(&id(1), &helper), "its starter is in Shop");
    assert!(shell.tree.rows.iter().any(|row| matches!(&row.id.target,
        ClientNavigatorTarget::Workspace { endpoint_id, .. } if *endpoint_id == id(1))), "also where all is managed");

    // The engine there answers, but not its core.
    std::sync::Arc::make_mut(shell.endpoints[1].facts.as_mut().unwrap()).line_lost = true;
    assert!(!shell.pin_allows_target(&id(1), &there));
    let mut left = joined;
    left[0] = changed(&left[0], |layout| layout["workspaces"][0]["group"] = Value::Null);
    gives(&mut shell, &shop(), left);
    assert!(!shell.pin_allows_target(&id(1), &there), "it left the others");
}

#[test]
fn names_are_compared_when_a_machine_is_back_with_what_it_said_before() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    shell.layout_writes.has_news = false;
    shell.install_endpoint_snapshot(&id(1), 1, machines[1].facts(), false);
    assert!(!shell.layout_writes.has_news);
    shell.install_endpoint_snapshot(&id(1), 2, machines[1].facts(), false);
    assert!(shell.layout_writes.has_news);
}

#[test]
fn the_only_pane_goes_to_a_tab_of_another_machine() {
    let mut machines = shop();
    machines[0].spaces.truncate(1);
    machines[0].spaces[0].2.truncate(1);
    let can_go = |shell: &mut ClientShellState| {
        lines(shell);
        let rows = shell.palette_rows(&super::super::command_palette::CommandPalette::default());
        let row = rows.iter().find(|row| row.label == "Move pane...").unwrap();
        row.disabled
    };
    let mut shell = by_workspace(&machines);
    assert_eq!(can_go(&mut shell), None);
    for at in [1, 2] {
        cut(&mut shell, at, 1);
    }
    assert_eq!(can_go(&mut shell), Some("no other pane or tab"));
}
