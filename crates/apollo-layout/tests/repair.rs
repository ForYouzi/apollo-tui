//! What a repair does. The tests are those that Apollo TUI had for its own layout.

use apollo_layout::ids::split_pane_id;
use apollo_layout::{missing_labels, Closing, Layout, LiveTerminal, Pane, Repaired, Seen, Tree};
use serde_json::json;

fn repair(layout: &Layout, live: &[LiveTerminal], now_ms: u64) -> Repaired {
    let seen = Seen {
        live: live.to_vec(),
        now_ms,
        gone: Vec::new(),
    };
    apollo_layout::repair(layout, &seen)
}

fn closing(since_ms: u64) -> Closing {
    serde_json::from_value(json!({ "since_ms": since_ms })).unwrap()
}

const NOW: u64 = 1_000_000;

fn live(id: &str, age_ms: u64, labels: &[(&str, &str)]) -> LiveTerminal {
    LiveTerminal {
        id: id.into(),
        created_ms: NOW - age_ms,
        cwd: "/there".into(),
        labels: labels
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
            .collect(),
    }
}

/// w1 has a tab with p1 (t1) beside p2 (t2), and a tab with p3 (t3).
fn layout() -> Layout {
    let pane = |terminal: &str| json!({ "terminal": terminal });
    Layout::read(json!({
        "schema": 1, "next_ws": 10,
        "workspaces": [{"id": "w1", "cwd": "/src", "next_tab": 3, "next_pane": 6, "tabs": [
            {"id": "w1:t1", "root": "w1:p1",
             "layout": {"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p2"}},
             "panes": {"w1:p1": pane("t1"), "w1:p2": pane("t2")}},
            {"id": "w1:t2", "root": "w1:p3", "layout": {"pane": "w1:p3"}, "panes": {"w1:p3": pane("t3")}}]}],
        "detached": [{"terminal": "t4", "pane": "w1:p4", "workspace": "w1", "tab_name": null, "since_ms": 1}],
        "moved": {"w9:p1": "w1:p1", "w9:p4": "w1:p4"}, "pending": {}, "closing": {}
    }))
    .unwrap()
}

fn all() -> Vec<LiveTerminal> {
    ["t1", "t2", "t3", "t4"]
        .iter()
        .map(|id| live(id, 100_000, &[("apollo.pane", "w1:p1")]))
        .collect()
}

fn pending(layout: &mut Layout, op: &str, pane: &str, age_ms: u64) {
    layout.pending.insert(
        op.into(),
        serde_json::from_value(json!({"pane": pane, "since_ms": NOW - age_ms})).unwrap(),
    );
}

#[test]
fn a_layout_that_fits_stays_as_it_is() {
    let mut others = all();
    others.push(live("t50", 100_000, &[]));
    others.push(live("t51", 100_000, &[("apollo.name", "x")]));
    others.push(live(
        "t52",
        100_000,
        &[("tui.popup", "1"), ("apollo.pane", "w1:p5")],
    ));
    others.push(live("t53", 100_000, &[("tui.helper", "1")]));
    let repaired = repair(&layout(), &others, NOW);
    assert_eq!(repaired.layout, layout());
    assert!(repaired.kill.is_empty());
}

#[test]
fn a_pane_without_a_terminal_is_removed() {
    let mut living = all();
    living.retain(|terminal| terminal.id != "t1");
    let repaired = repair(&layout(), &living, NOW).layout;
    let tab = &repaired.workspaces[0].tabs[0];
    assert_eq!(tab.layout.panes(), ["w1:p2"]);
    assert_eq!(tab.root, "w1:p2");
    assert!(!repaired.moved.contains_key("w9:p1"));
    assert!(repaired.closing.is_empty());

    living.retain(|terminal| terminal.id == "t2");
    let repaired = repair(&layout(), &living, NOW).layout;
    assert_eq!(repaired.workspaces[0].tabs.len(), 1);
    assert!(repaired.detached.is_empty() && repaired.moved.is_empty());

    let repaired = repair(&layout(), &[], NOW).layout;
    assert!(repaired.workspaces.is_empty());
    assert_eq!(repaired.next_ws, 10);
}

#[test]
fn a_pane_that_gets_a_new_program_is_left_alone() {
    let mut old = layout();
    pending(&mut old, "op-x", "w1:p3", 59_999);
    let mut living = all();
    living.retain(|terminal| terminal.id != "t3");
    living.push(live(
        "t9",
        10,
        &[("apollo.pane", "w1:p3"), ("apollo.op", "op-x")],
    ));
    assert_eq!(repair(&old, &living, NOW).layout, old);

    // Its process died: the program takes the place of the one that is gone.
    pending(&mut old, "op-x", "w1:p3", 60_000);
    let repaired = repair(&old, &living, NOW).layout;
    assert_eq!(
        repaired.workspaces[0].tabs[1].panes["w1:p3"]
            .terminal
            .as_deref(),
        Some("t9")
    );
    assert!(repaired.pending.is_empty());
}

#[test]
fn a_new_pane_of_a_process_that_died_is_finished_or_removed() {
    let mut old = layout();
    pending(&mut old, "op-a", "w1:p5", 59_000);
    pending(&mut old, "op-b", "w7:p1", 59_000);
    let mut living = all();
    living.push(live(
        "t5",
        59_000,
        &[("apollo.pane", "w1:p5"), ("apollo.op", "op-a")],
    ));
    assert_eq!(repair(&old, &living, NOW).layout, old, "still going on");

    let later = NOW + 1_000;
    let repaired = repair(&old, &living, later).layout;
    let tab = &repaired.workspaces[0].tabs[2];
    assert_eq!((tab.id.as_str(), tab.root.as_str()), ("w1:t3", "w1:p5"));
    assert_eq!(tab.panes["w1:p5"].terminal.as_deref(), Some("t5"));
    assert!(repaired.pending.is_empty());
    assert_eq!(repaired.workspaces.len(), 1);

    // A workspace whose first pane was being made.
    living.push(live(
        "t6",
        59_000,
        &[("apollo.pane", "w7:p1"), ("apollo.op", "op-b")],
    ));
    let repaired = repair(&old, &living, later).layout;
    let space = repaired.space("w7").unwrap();
    assert_eq!((space.cwd.as_str(), space.next_pane), ("/there", 2));
    assert_eq!(repaired.next_ws, 10);
}

#[test]
fn a_terminal_in_closing_is_killed_after_a_minute() {
    let mut old = layout();
    old.closing.insert("t8".into(), closing(NOW - 59_000));
    old.closing.insert("t9".into(), closing(NOW - 59_000));
    let mut living = all();
    living.push(live("t8", 100_000, &[("apollo.pane", "w1:p5")]));
    let repaired = repair(&old, &living, NOW);
    assert_eq!((repaired.layout, repaired.kill), (old.clone(), vec![]));

    let repaired = repair(&old, &living, NOW + 1_000);
    assert_eq!(repaired.kill, ["t8"]);
    assert_eq!(repaired.layout.closing.keys().collect::<Vec<_>>(), ["t8"]);
    living.pop();
    let repaired = repair(&repaired.layout, &living, NOW + 1_000);
    assert!(repaired.layout.closing.is_empty() && repaired.kill.is_empty());
}

#[test]
fn a_terminal_of_somebody_else_is_never_killed() {
    let mut old = layout();
    old.closing.insert("t8".into(), closing(NOW - 90_000));
    let mut living = all();
    living.push(live("t8", 100_000, &[("apollo.name", "somebody's agent")]));
    let repaired = repair(&old, &living, NOW);
    assert!(repaired.kill.is_empty());
    assert!(repaired.layout.closing.is_empty());
}

#[test]
fn a_terminal_that_nothing_names_gets_a_pane() {
    let mut living = all();
    living.push(live("t10", 59_999, &[("apollo.pane", "w1:p5")]));
    assert_eq!(repair(&layout(), &living, NOW).layout, layout());

    living.push(live("t11", 90_000, &[("apollo.pane", "w1:p5")]));
    // Its id belongs to another pane by now.
    living.push(live("t12", 80_000, &[("apollo.pane", "w1:p2")]));
    living.push(live("t13", 70_000, &[("apollo.pane", "nonsense")]));
    living.push(live(
        "t14",
        60_000,
        &[("apollo.pane", "w1:pA"), ("apollo.detached", "1")],
    ));
    let repaired = repair(&layout(), &living, NOW).layout;
    let place = |terminal: &str| {
        let pane = repaired.panes().find(|(_, _, _, pane)| pane.has(terminal));
        pane.map(|(_, _, id, _)| id.to_owned())
    };
    assert_eq!(place("t11").as_deref(), Some("w1:p5"));
    assert_eq!(place("t12").as_deref(), Some("w1:p6"));
    let new = place("t13").unwrap();
    assert_eq!(split_pane_id(&new), Some(("wA", 1)));
    assert_eq!(repaired.detached[1].pane.as_deref(), Some("w1:pA"));
    assert_eq!(repaired.workspaces[0].next_pane, 11);
    assert_eq!(place("t10"), None);
    let again = repair(&repaired, &living, NOW).layout;
    assert_eq!(again, repaired);
    assert_eq!(
        Layout::read(serde_json::to_value(&repaired).unwrap()),
        Ok(repaired)
    );
}

#[test]
fn everything_comes_back_when_the_document_was_lost() {
    let living = vec![
        live("t1", 100_000, &[("apollo.pane", "w3:p1")]),
        live("t2", 100_000, &[("apollo.pane", "w3:p4")]),
        live("t3", 100_000, &[("apollo.pane", "wA:p1")]),
    ];
    let repaired = repair(&Layout::default(), &living, NOW).layout;
    let ids: Vec<&str> = repaired.panes().map(|(_, _, id, _)| id).collect();
    assert_eq!(ids, ["w3:p1", "w3:p4", "wA:p1"]);
    assert_eq!(repaired.next_ws, 11);
}

/// w1 with p1 beside p2 over p3 in one tab, and a second tab with p4; then w2.
fn two_workspaces() -> Layout {
    let pane = |terminal: &str| json!({"terminal": terminal});
    Layout::read(json!({
        "schema": 1, "next_ws": 3,
        "workspaces": [
            {"id": "w1", "name": "shop", "cwd": "/src", "next_tab": 3, "next_pane": 5, "tabs": [
                {"id": "w1:t1", "name": "main", "root": "w1:p1", "layout": {"split": "right", "ratio": 0.3,
                    "first": {"pane": "w1:p1"},
                    "second": {"split": "down", "ratio": 0.6, "first": {"pane": "w1:p2"}, "second": {"pane": "w1:p3"}}},
                 "panes": {"w1:p1": pane("t1"), "w1:p2": pane("t2"), "w1:p3": pane("t3")}},
                {"id": "w1:t2", "root": "w1:p4", "layout": {"pane": "w1:p4"}, "panes": {"w1:p4": pane("t4")}}]},
            {"id": "w2", "cwd": "/two", "next_tab": 2, "next_pane": 2, "tabs": [
                {"id": "w2:t1", "root": "w2:p1", "layout": {"pane": "w2:p1"}, "panes": {"w2:p1": pane("t5")}}]}],
        "detached": [{"terminal": "t6", "pane": "w1:p9", "workspace": "w1", "since_ms": 1}],
    }))
    .unwrap()
}

#[test]
fn all_panes_come_back_as_they_were_when_the_shells_ended_before_core() {
    let living = |ids: &[&str]| -> Vec<LiveTerminal> {
        ids.iter()
            .map(|id| live(id, 100_000, &[("apollo.pane", "w1:p1")]))
            .collect()
    };
    let every = ["t1", "t2", "t3", "t4", "t5", "t6"];
    for order in [
        every,
        ["t6", "t5", "t4", "t3", "t2", "t1"],
        ["t3", "t1", "t5", "t2", "t6", "t4"],
    ] {
        let begun = two_workspaces();
        let mut layout = begun.clone();
        let mut left = every.to_vec();
        for (step, ended) in order.iter().enumerate() {
            left.retain(|terminal| terminal != ended);
            layout = repair(&layout, &living(&left), NOW + step as u64).layout;
        }
        assert!(layout.workspaces.is_empty() && layout.detached.is_empty());
        assert_eq!(layout.ended.len(), 6);
        // It goes through the document, and the computer is off for a week.
        let layout = Layout::read(serde_json::to_value(&layout).unwrap()).unwrap();
        let back = repair(&layout, &living(&every), NOW + 7 * 86_400_000);
        assert_eq!(back.layout, begun, "{order:?}");
        assert!(back.kill.is_empty());
    }
}

#[test]
fn a_program_that_ended_is_forgotten_after_a_while() {
    let left = [live("t2", 100_000, &[("apollo.pane", "w1:p2")])];
    let begun = repair(&two_workspaces(), &left, NOW).layout;
    assert_eq!(begun.ended.len(), 5);
    let soon = repair(&begun, &left, NOW + 59_999);
    assert_eq!((soon.layout, soon.kill), (begun.clone(), vec![]));
    let later = repair(&begun, &left, NOW + 60_000);
    assert!(later.layout.ended.is_empty());
    assert_eq!(later.kill.len(), 5, "core can forget them");
    assert_eq!(later.layout.closing.len(), 5);
}

#[test]
fn a_pane_comes_back_beside_what_changed_since() {
    let every = |ids: &[&str]| -> Vec<LiveTerminal> {
        ids.iter()
            .map(|id| live(id, 100_000, &[("apollo.pane", "w1:p1")]))
            .collect()
    };
    let begun = two_workspaces();
    let mut layout = repair(&begun, &every(&["t1", "t2", "t4", "t5", "t6"]), NOW).layout;
    // Somebody opens a pane where the one was that ended.
    let tab = &mut layout.workspaces[0].tabs[0];
    tab.panes.insert("w1:p5".into(), Pane::new("t7".into()));
    let tree = std::mem::replace(&mut tab.layout, Tree::leaf(String::new()));
    tab.layout = serde_json::from_value(json!({"split": "down", "ratio": 0.5,
        "first": serde_json::to_value(&tree).unwrap(), "second": {"pane": "w1:p5"}}))
    .unwrap();
    layout.reserve("w1:p5");
    let back = repair(
        &layout,
        &every(&["t1", "t2", "t3", "t4", "t5", "t6", "t7"]),
        NOW + 5,
    )
    .layout;
    let mut panes = back.workspaces[0].tabs[0].layout.panes();
    panes.sort_unstable();
    assert_eq!(panes, ["w1:p1", "w1:p2", "w1:p3", "w1:p5"]);
    assert_eq!(Layout::read(serde_json::to_value(&back).unwrap()), Ok(back));
}

#[test]
fn a_program_gets_the_labels_that_its_writer_did_not_give() {
    let layout = layout();
    let mut living = all();
    let missing = missing_labels(&layout, &living);
    assert_eq!(missing.len(), 4);
    for (terminal, labels) in missing {
        let terminal = living.iter_mut().find(|one| one.id == terminal).unwrap();
        for (name, value) in labels {
            match value {
                Some(value) => terminal.labels.insert(name.into(), value),
                None => terminal.labels.remove(name),
            };
        }
    }
    assert_eq!(living[1].labels["apollo.pane"], "w1:p2");
    assert_eq!(living[3].labels["apollo.detached"], "1");
    living.push(live("t9", 0, &[("apollo.pane", "w1:p7")]));
    assert_eq!(missing_labels(&layout, &living), []);
}
