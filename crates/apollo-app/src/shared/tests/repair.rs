use super::super::layout::split_pane_id;
use super::super::repair::repair;
use super::*;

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
        .map(|id| live(id, 100_000, &[("tui.pane", "w1:p1")]))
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
        &[("tui.popup", "1"), ("tui.pane", "w1:p5")],
    ));
    others.push(live("t53", 100_000, &[("tui.helper", "1")]));
    let repaired = repair(&layout(), &others, NOW);
    assert_eq!(repaired.layout, layout());
    assert_eq!(repaired.kill, []);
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
    living.push(live("t9", 10, &[("tui.pane", "w1:p3"), ("tui.op", "op-x")]));
    assert_eq!(repair(&old, &living, NOW).layout, old);

    // Its process died: the program takes the place of the one that is gone.
    pending(&mut old, "op-x", "w1:p3", 60_000);
    let repaired = repair(&old, &living, NOW).layout;
    assert_eq!(repaired.workspaces[0].tabs[1].panes["w1:p3"].terminal, "t9");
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
        &[("tui.pane", "w1:p5"), ("tui.op", "op-a")],
    ));
    assert_eq!(repair(&old, &living, NOW).layout, old, "still going on");

    let later = NOW + 1_000;
    let repaired = repair(&old, &living, later).layout;
    let tab = &repaired.workspaces[0].tabs[2];
    assert_eq!((tab.id.as_str(), tab.root.as_str()), ("w1:t3", "w1:p5"));
    assert_eq!(tab.panes["w1:p5"].terminal, "t5");
    assert!(repaired.pending.is_empty());
    assert_eq!(repaired.workspaces.len(), 1);

    // A workspace whose first pane was being made.
    living.push(live(
        "t6",
        59_000,
        &[("tui.pane", "w7:p1"), ("tui.op", "op-b")],
    ));
    let repaired = repair(&old, &living, later).layout;
    let space = repaired.space("w7").unwrap();
    assert_eq!((space.cwd.as_str(), space.next_pane), ("/there", 2));
    assert_eq!(repaired.next_ws, 10);
}

#[test]
fn a_terminal_in_closing_is_killed_after_a_minute() {
    let mut old = layout();
    old.closing.insert("t8".into(), NOW - 59_000);
    old.closing.insert("t9".into(), NOW - 59_000);
    let mut living = all();
    living.push(live("t8", 100_000, &[("tui.pane", "w1:p5")]));
    let repaired = repair(&old, &living, NOW);
    assert_eq!((repaired.layout, repaired.kill), (old.clone(), vec![]));

    let repaired = repair(&old, &living, NOW + 1_000);
    assert_eq!(repaired.kill, [TerminalId::from("t8")]);
    assert_eq!(repaired.layout.closing.keys().collect::<Vec<_>>(), ["t8"]);
    living.pop();
    let repaired = repair(&repaired.layout, &living, NOW + 1_000);
    assert!(repaired.layout.closing.is_empty() && repaired.kill.is_empty());
}

#[test]
fn a_terminal_of_somebody_else_is_never_killed() {
    let mut old = layout();
    old.closing.insert("t8".into(), NOW - 90_000);
    let mut living = all();
    living.push(live("t8", 100_000, &[("apollo.name", "somebody's agent")]));
    let repaired = repair(&old, &living, NOW);
    assert_eq!(repaired.kill, []);
    assert!(repaired.layout.closing.is_empty());
}

#[test]
fn a_terminal_that_nothing_names_gets_a_pane() {
    let mut living = all();
    living.push(live("t10", 59_999, &[("tui.pane", "w1:p5")]));
    assert_eq!(repair(&layout(), &living, NOW).layout, layout());

    living.push(live("t11", 90_000, &[("tui.pane", "w1:p5")]));
    // Its id belongs to another pane by now.
    living.push(live("t12", 80_000, &[("tui.pane", "w1:p2")]));
    living.push(live("t13", 70_000, &[("tui.pane", "nonsense")]));
    living.push(live(
        "t14",
        60_000,
        &[("tui.pane", "w1:pA"), ("tui.detached", "1")],
    ));
    let repaired = repair(&layout(), &living, NOW).layout;
    let place = |terminal: &str| {
        let pane = repaired
            .panes()
            .find(|(_, _, _, pane)| pane.terminal == terminal);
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
        live("t1", 100_000, &[("tui.pane", "w3:p1")]),
        live("t2", 100_000, &[("tui.pane", "w3:p4")]),
        live("t3", 100_000, &[("tui.pane", "wA:p1")]),
    ];
    let repaired = repair(&Layout::default(), &living, NOW).layout;
    let ids: Vec<&str> = repaired.panes().map(|(_, _, id, _)| id).collect();
    assert_eq!(ids, ["w3:p1", "w3:p4", "wA:p1"]);
    assert_eq!(repaired.next_ws, 11);
}

#[test]
fn one_process_repairs_and_the_other_follows() {
    let fake = Fake::new();
    let (mut a, mut b) = (Process::new(&fake, "a"), Process::new(&fake, "b"));
    let workspace = a.new_workspace("one");
    a.split(&workspace, Direction::Horizontal, "two");
    b.refresh();
    let gone = b.app.state.workspaces[0]
        .terminal_id(b.pane("w1:p2"))
        .cloned();
    fake.terminals
        .lock()
        .unwrap()
        .remove(gone.as_ref().unwrap().as_str());
    fake.emitted.lock().unwrap().clear();
    fake.log();
    a.repair();
    assert_eq!(fake.log(), ["write pending=0 closing=0"]);
    let topics: Vec<String> = fake
        .emitted
        .lock()
        .unwrap()
        .iter()
        .map(|emit| emit.topic.clone())
        .collect();
    assert_eq!(topics.len(), 2, "{topics:?}");
    b.repair();
    assert_eq!(
        fake.log(),
        Vec::<String>::new(),
        "the second finds nothing to do"
    );
    for process in [&mut a, &mut b] {
        let ended = process
            .applied
            .iter()
            .flat_map(|applied| applied.ended.clone());
        assert_eq!(ended.collect::<Vec<_>>(), [gone.clone().unwrap()]);
        process.check();
    }

    // A process that died between its start and its write.
    let op = {
        let mut layout = fake.layout();
        layout.reserve("w1:p3");
        layout.pending.insert(
            "op-w1_3ap3".into(),
            serde_json::from_value(json!({"pane": "w1:p3", "since_ms": fake.now_ms()})).unwrap(),
        );
        fake.put(DOCUMENT, serde_json::to_value(&layout).unwrap());
        "op-w1_3ap3"
    };
    let terminal = fake.run("w1:p3", op);
    a.repair();
    assert_eq!(fake.layout().pending.len(), 1);
    fake.sleep_ms(60_000);
    a.repair();
    assert!(fake.layout().pending.is_empty());
    let added = &a.applied.last().unwrap().added;
    assert_eq!(added[0].0, terminal);
    assert_eq!(added[0].1, a.pane("w1:p3"));
    a.check();
}

#[test]
fn a_popup_ends_when_its_window_is_gone() {
    let mut living = all();
    let here = crate::engine::mark();
    living.push(live("t50", 0, &[("tui.popup", "1"), ("tui.window", &here)]));
    living.push(live(
        "t51",
        0,
        &[("tui.popup", "1"), ("tui.window", "4000000-1")],
    ));
    living.push(live("t52", 0, &[("tui.window", "4000000-1")]));
    let repaired = repair(&layout(), &living, NOW);
    assert_eq!(repaired.layout, layout());
    assert_eq!(repaired.kill, [TerminalId::from("t51")]);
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
            .map(|id| live(id, 100_000, &[("tui.pane", "w1:p1")]))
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
        assert_eq!(back.kill, []);
    }
}

#[test]
fn a_program_that_ended_is_forgotten_after_a_while() {
    let left = [live("t2", 100_000, &[("tui.pane", "w1:p2")])];
    let begun = repair(&two_workspaces(), &left, NOW).layout;
    assert_eq!(begun.ended.len(), 5);
    let soon = repair(&begun, &left, NOW + 9_999);
    assert_eq!((soon.layout, soon.kill), (begun.clone(), vec![]));
    let later = repair(&begun, &left, NOW + 10_000);
    assert!(later.layout.ended.is_empty());
    assert_eq!(later.kill.len(), 5, "core can forget them");
    assert_eq!(later.layout.closing.len(), 5);
}

#[test]
fn a_pane_comes_back_beside_what_changed_since() {
    let every = |ids: &[&str]| -> Vec<LiveTerminal> {
        ids.iter()
            .map(|id| live(id, 100_000, &[("tui.pane", "w1:p1")]))
            .collect()
    };
    let begun = two_workspaces();
    let mut layout = repair(&begun, &every(&["t1", "t2", "t4", "t5", "t6"]), NOW).layout;
    // Somebody opens a pane where the one was that ended.
    let tab = &mut layout.workspaces[0].tabs[0];
    tab.panes
        .insert("w1:p5".into(), super::super::layout::Pane::new("t7".into()));
    let tree = std::mem::replace(
        &mut tab.layout,
        super::super::layout::Tree::leaf(String::new()),
    );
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
fn what_is_known_about_an_agent_waits_for_a_terminal_that_can_come_back() {
    use super::super::conversation::{self, Candidate};
    use super::super::given_names::{Names, Running};

    let shell = |kind, session| Running {
        terminal: "t3",
        kind,
        session,
        label: Some("reviewer"),
    };
    let claude = shell(Some("claude"), Some("s1"));
    let mut names = Names::default();
    names.give("reviewer", claude, None);
    let store = Fake::new();
    store
        .set(
            &conversation::document("t3"),
            json!({"terminal": "t3", "kind": "claude",
                   "session": {"kind": "id", "value": "s1", "source": "apollo:claude", "agent": "claude"},
                   "owner": {"pid": 7, "started_ms": 5},
                   "options": {"session": "s1", "started_ms": 5, "argv": ["claude"]}}),
            0,
            &[],
        )
        .unwrap();

    // The computer shuts down, and the shells end before core. Nobody runs in them now.
    let ended = repair(&layout(), &[], NOW).layout;
    assert!(ended.workspaces.is_empty());
    assert!(ended.remembers("t3") && ended.remembers("t4") && ended.remembers_workspace("w1"));
    names.tidy(&[shell(None, None)], NOW);
    names.drop_terminals(|terminal| ended.remembers(terminal));

    // Core has the terminal again, and it waits.
    let back = repair(&ended, &all(), NOW + 86_400_000).layout;
    assert!(back.remembers("t3"));
    let waits = Candidate {
        terminal: "t3".into(),
        runs: false,
        cwd: "/src".into(),
    };
    let decision = conversation::decide(store.as_ref(), "t3", &[waits]).unwrap();
    assert_eq!(decision.keeps.unwrap().plan.argv, ["claude", "--resume", "s1"]);
    assert_eq!(names.shown("t3", Some("claude"), Some("s1"), NOW), Some("reviewer"));

    // Without core's word for it, all of that is over after a while.
    let over = repair(&ended, &[], NOW + 10_000).layout;
    assert!(!over.remembers("t3") && !over.remembers_workspace("w1"));
}
