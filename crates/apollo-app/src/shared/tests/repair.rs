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
        .map(|id| live(id, 100_000, &[("apollo.pane", "w1:p1")]))
        .collect()
}

#[test]
fn one_process_repairs_and_the_other_follows() {
    let fake = Fake::new();
    let (mut a, mut b) = (Process::new(&fake), Process::new(&fake));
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
    let over = repair(&ended, &[], NOW + 60_000).layout;
    assert!(!over.remembers("t3") && !over.remembers_workspace("w1"));
}
