use super::*;
use crate::detect::{Agent, AgentState};

pub(super) fn two() -> (Arc<Fake>, Process, Process) {
    let fake = Fake::new();
    let (a, b) = (Process::new(&fake), Process::new(&fake));
    (fake, a, b)
}

/// Makes the program in a pane an agent with a name.
pub(super) fn name_agent(process: &mut Process, pane: &str, name: &str) {
    let (at, pane) = process.app.parse_pane_id(pane).unwrap();
    let terminal = process.app.state.workspaces[at]
        .terminal_id(pane)
        .cloned()
        .unwrap();
    let agent = process.app.state.terminals.get_mut(&terminal).unwrap();
    agent.set_detected_state(Some(Agent::OpenCode), AgentState::Working);
    agent.set_agent_name(name.into());
}

/// One of 50 changes. Each makes something with a name of its own.
fn make(process: &mut Process, name: &str, number: usize) {
    let target = process.app.state.workspaces.last().map(|ws| ws.id.clone());
    match (number % 5, target) {
        (0, _) | (_, None) => {
            process.new_workspace(name);
        }
        (1, Some(workspace)) => process.new_tab(&workspace, name),
        (2, Some(workspace)) => process.split(&workspace, Direction::Horizontal, name),
        (3, Some(workspace)) => process.split(&workspace, Direction::Vertical, name),
        (_, Some(_)) => {
            let first = process.app.state.workspaces[0].id.clone();
            process.new_tab(&first, name);
        }
    }
}

#[test]
fn a_hundred_changes_of_two_processes_all_survive() {
    let runs = [1, 2, 3, 4, 5].map(hundred_changes);
    let moved: usize = runs.iter().sum();
    assert!(
        moved > 0,
        "some program was placed only when its change ran again"
    );
}

/// Returns how many panes got another id than their program knows.
fn hundred_changes(seed: u64) -> usize {
    let (fake, mut a, b) = two();
    fake.random.store(seed, Ordering::Relaxed);
    let b = Arc::new(Mutex::new((b, 0)));
    for number in 0..50 {
        // B works in the middle of A's change, at another place each time:
        // before or after A's reads and writes.
        let mut calls = fake.random() % 5;
        let (other, core) = (b.clone(), fake.clone());
        fake.on_call(move |_, _| {
            calls = calls.wrapping_sub(1);
            let (process, done) = &mut *other.lock().unwrap();
            if calls == 0 && *done < 50 {
                for _ in 0..1 + core.random() % 2 {
                    make(process, &format!("b{done}"), *done);
                    *done += 1;
                }
            }
        });
        make(&mut a, &format!("a{number}"), number);
        *fake.hook.lock().unwrap() = None;
    }
    let (b, done) = &mut *b.lock().unwrap();
    assert!(*done > 20, "B worked while A did: {done}");
    for number in *done..50 {
        make(b, &format!("b{number}"), number);
    }

    let layout = fake.layout();
    let text = serde_json::to_string(&layout).unwrap();
    for name in ["a", "b"] {
        for number in 0..50 {
            assert!(
                text.contains(&format!("\"{name}{number}\"")),
                "{name}{number}"
            );
        }
    }
    let started = fake.started.lock().unwrap().clone();
    assert_eq!(started.len(), 100, "every program was started once");
    assert_eq!(started.iter().collect::<HashSet<_>>().len(), 100);
    let named: HashSet<String> = layout.terminals().into_iter().map(str::to_owned).collect();
    assert_eq!(named, fake.alive());
    assert!(layout.pending.is_empty() && layout.closing.is_empty());
    // A program that knows an older id of its pane still finds it.
    for terminal in fake.live() {
        let pane = layout
            .panes()
            .find(|(_, _, _, pane)| pane.terminal.as_ref() == Some(&terminal.id));
        assert_eq!(terminal.labels["apollo.pane"], pane.unwrap().2);
    }
    for pane in &started {
        assert!(layout.pane_ids().contains(layout.resolve(pane)), "{pane}");
    }
    for process in [&mut a, b] {
        process.refresh();
        assert_eq!(process.shared.layout().0, layout);
        process.check();
    }
    layout.moved.len()
}

#[test]
fn a_program_is_started_once_even_when_the_change_runs_again() {
    let (fake, mut a, b) = two();
    let workspace = a.new_workspace("one");
    let b = Arc::new(Mutex::new(b));
    let (other, home) = (b.clone(), workspace.clone());
    let mut once = true;
    let core = fake.clone();
    fake.on_call(move |call, name| {
        // After A's program started, and before A writes its pane.
        let started = core.started.lock().unwrap().contains(&format!("{home}:p2"));
        if call == "set" && name == DOCUMENT && started && std::mem::take(&mut once) {
            let mut b = other.lock().unwrap();
            b.refresh();
            b.split(&home, Direction::Vertical, "from b");
        }
    });
    fake.log();
    a.split(&workspace, Direction::Horizontal, "from a");
    let layout = fake.layout();
    let labels: HashMap<&str, &str> = layout
        .panes()
        .filter_map(|(_, _, id, pane)| Some((pane.label.as_deref()?, id)))
        .collect();
    let (from_a, from_b) = (labels["from a"], labels["from b"]);
    assert_ne!(from_a, from_b);
    // A's program knows `w1:p2`, which was taken for it before it started.
    assert_eq!(from_b, format!("{workspace}:p3"));
    assert_eq!(from_a, format!("{workspace}:p4"));
    assert_eq!(layout.resolve(&format!("{workspace}:p2")), from_a);
    assert_eq!(fake.started.lock().unwrap().len(), 3);
    assert!(layout.pending.is_empty());
    assert!(!fake.log().iter().any(|line| line.starts_with("kill")));
    a.check();
    assert_eq!(
        a.pane(&format!("{workspace}:p2")),
        a.pane(from_a),
        "a hook with the old id finds the pane"
    );
}

/// Both make a workspace, and the other one gets the id. What git said about the folder of the first
/// try must not stay with it: a worktree would count as open there.
#[test]
fn a_workspace_of_another_with_the_same_id_has_nothing_of_the_one_that_was_not_written() {
    let (fake, mut a, b) = two();
    let mut other = Some(b);
    fake.on_call(move |call, name| {
        if call == "set" && name == DOCUMENT {
            if let Some(mut b) = other.take() {
                b.new_workspace("theirs");
            }
        }
    });
    let mut seen = Vec::new();
    a.change(|process| {
        let labels = process.app.state.workspaces.iter();
        seen.push(labels.map(|ws| ws.cached_auto_label.clone()).collect::<Vec<_>>());
        let mut workspace = Workspace::test_new("mine");
        workspace.identity_cwd = "/src".into();
        workspace.cached_auto_label = "of my folder".into();
        let pane = workspace.tabs[0].root_pane;
        process.app.state.workspaces.push(workspace);
        let at = process.app.state.workspaces.len() - 1;
        let _ = process.fill(at, pane, "mine");
    })
    .unwrap();
    assert_eq!(seen, [vec![], vec!["src".to_owned()]]);
    assert_eq!(fake.layout().workspaces.len(), 2);
    a.check();
}

/// Two write between the first try, which starts a program, and the one that gets through, which
/// finds that somebody else made what it wanted.
#[test]
fn a_program_that_a_later_try_does_not_need_ends() {
    let (fake, mut a, _) = two();
    a.new_workspace("one");
    let core = fake.clone();
    let mut left = 2;
    fake.on_call(move |call, name| {
        let started = core.started.lock().unwrap().len() == 2;
        if call == "set" && name == DOCUMENT && started && left > 0 {
            left -= 1;
            core.put(DOCUMENT, core.doc(DOCUMENT).0);
        }
    });
    let mut runs = 0;
    a.change(|process| {
        runs += 1;
        if runs == 1 {
            let pane = process.app.state.workspaces[0].test_split(Direction::Horizontal);
            process.fill(0, pane, "x").unwrap();
        }
        process.app.state.workspaces[0].set_custom_name(format!("name {runs}"));
    })
    .unwrap();
    assert_eq!(runs, 3);
    let layout = fake.layout();
    assert_eq!(layout.terminals().len(), 1);
    assert_eq!(fake.alive().len(), 1, "nobody has the other one");
    assert!(layout.pending.is_empty() && layout.closing.is_empty());
    a.check();
}

#[test]
fn eight_conflicts_take_the_change_back() {
    let (fake, mut a, _) = two();
    let workspace = a.new_workspace("one");
    let before = fake.layout();
    let core = fake.clone();
    fake.on_call(move |call, name| {
        // Somebody who writes before every write.
        if call == "set" && name == DOCUMENT && core.started.lock().unwrap().len() > 1 {
            let (value, _) = core.doc(DOCUMENT);
            core.put(DOCUMENT, value);
        }
    });
    let mut runs = 0;
    let result = a.change(|process| {
        runs += 1;
        let pane = process.app.state.workspaces[0].test_split(Direction::Horizontal);
        if process.fill(0, pane, "x").is_err() {
            process.app.state.workspaces[0].close_pane(pane);
        }
        process
            .call(
                "workspace.rename",
                json!({"workspace_id": workspace, "label": "changed"}),
            )
            .to_string()
    });
    assert_eq!(result, Err(ChangeError::Busy));
    assert!(runs > 60, "it goes on for some seconds: {runs}");
    *fake.hook.lock().unwrap() = None;
    assert_eq!(fake.started.lock().unwrap().len(), 2, "started once");
    a.refresh();
    a.check();
    assert_eq!(a.app.state.workspaces[0].tabs[0].layout.pane_count(), 1);
    assert_eq!(
        a.app.state.workspaces[0].custom_name.as_deref(),
        Some("one")
    );
    let after = fake.layout();
    assert_eq!(after.workspaces[0].tabs, before.workspaces[0].tabs);
    // Nothing could be written, so the program runs and its entry waits for a repair.
    assert_eq!(fake.alive().len(), 2);
    assert_eq!(after.pending.len(), 1);
    fake.sleep_ms(60_000);
    a.repair();
    let layout = fake.layout();
    assert!(layout.pending.is_empty());
    let named: HashSet<String> = layout.terminals().into_iter().map(str::to_owned).collect();
    assert_eq!(named, fake.alive(), "it is not lost");
}

#[test]
fn a_new_pane_is_pending_before_its_program_starts() {
    let (fake, mut a, _) = two();
    let workspace = a.new_workspace("one");
    assert_eq!(
        fake.log(),
        [
            "write pending=1 closing=0",
            &format!("run {workspace}:p1"),
            "write pending=0 closing=0"
        ]
    );
    // A program that doesn't start leaves nothing behind.
    let failed = a
        .change(|process| {
            let pane = process.app.state.workspaces[0].test_split(Direction::Horizontal);
            let shared = process.shared.clone();
            let result = shared.start(&format!("{workspace}:p2"), "x", None, |_| {
                Err(io::Error::other("no such program"))
            });
            process.app.state.workspaces[0].close_pane(pane);
            result.is_err()
        })
        .unwrap();
    assert!(failed);
    let layout = fake.layout();
    assert!(layout.pending.is_empty());
    assert_eq!(layout.workspaces[0].next_pane, 3, "w1:p2 is used up");
    a.check();
    // Nor does one that started in a change that gave its pane up.
    a.change(|process| {
        process.start(&format!("{workspace}:p3"), "y").unwrap();
    })
    .unwrap();
    assert_eq!(fake.alive().len(), 1);
    assert!(fake.layout().pending.is_empty());
    assert!(a.start("w1:p9", "z").is_err(), "only inside a change");
}

/// The one that starts a program dies before the pane is written. The next one makes the pane from
/// what was noted.
#[test]
fn a_start_that_is_cut_off_keeps_what_was_known_of_it() {
    let (fake, mut a, mut b) = two();
    let workspace = a.new_workspace("one");
    b.refresh();
    let core = fake.clone();
    fake.on_call(move |call, name| {
        let runs = core.started.lock().unwrap().len() > 1;
        assert!(!(call == "set" && name == DOCUMENT && runs), "dead");
    });
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        a.change(|process| {
            let tab = process.app.state.workspaces[0].test_add_tab(Some("docs"));
            let pane = process.app.state.workspaces[0].tabs[tab].root_pane;
            process.shared.comes(|coming| {
                coming.to = Some(Spot::NewTab {
                    workspace: workspace.clone(),
                    name: None,
                    automatic: false,
                    asked_for: None,
                    at: None,
                });
                coming.name = Some("docs".into());
                coming.content.argv = Some(vec!["npm".into(), "start".into()]);
                coming.content.label = Some("server".into());
            });
            process.fill(0, pane, "x").is_ok()
        })
    }));
    assert!(died.is_err());
    *fake.hook.lock().unwrap_or_else(|hook| hook.into_inner()) = None;
    fake.sleep_ms(70_000);
    b.refresh();
    b.repair();
    let layout = fake.layout();
    assert!(layout.pending.is_empty());
    let tab = &layout.workspaces[0].tabs[1];
    assert_eq!(tab.name.as_deref(), Some("docs"));
    let pane = tab.panes.values().next().unwrap();
    assert_eq!(pane.label.as_deref(), Some("server"));
    assert_eq!(pane.argv.as_deref(), Some(&["npm".to_owned(), "start".to_owned()][..]));
    assert!(fake.alive().contains(pane.terminal.as_ref().unwrap()));
    b.check();
}

/// Another client starts a program in a tab that is closed meanwhile.
#[test]
fn what_starts_in_a_closed_tab_ends_as_soon_as_it_runs() {
    use crate::shared::layout::Pending;
    for (method, by) in [("tab.close", "tab_id"), ("workspace.close", "workspace_id")] {
        let (fake, mut a, _) = two();
        a.new_workspace("stays");
        let workspace = a.new_workspace("goes");
        a.new_tab(&workspace, "one");
        let (value, _) = fake.doc(DOCUMENT);
        let mut layout = Layout::read(value).unwrap();
        let space = layout.space(&workspace).unwrap().clone();
        let pending = |to: Spot| Pending {
            pane: format!("{workspace}:p9"),
            since_ms: fake.now_ms(),
            content: None,
            to: Some(to),
            by: None,
            closed: false,
            group: Value::Null,
            extra: Extra::default(),
        };
        let beside = |pane: &str| Spot::Beside {
            pane: pane.into(),
            split: Split::Right,
            ratio: 0.5,
            before: false,
        };
        layout.pending.insert("op-in".into(), pending(beside(&space.tabs[1].root)));
        layout.add_moved("w70:p1".into(), space.tabs[1].root.clone());
        layout.pending.insert("op-moved".into(), pending(beside("w70:p1")));
        layout.pending.insert("op-out".into(), pending(beside(&layout.workspaces[0].tabs[0].root.clone())));
        fake.put(DOCUMENT, serde_json::to_value(&layout).unwrap());
        a.refresh();
        let id = if by == "tab_id" { &space.tabs[1].id } else { &workspace };
        a.call(method, json!({by: id}));
        let pending = fake.layout().pending;
        assert!(pending["op-in"].closed && pending["op-moved"].closed, "{method}");
        assert!(!pending["op-out"].closed, "{method}");
    }
}

#[test]
fn a_closed_pane_is_written_before_its_program_ends() {
    let (fake, mut a, mut b) = two();
    let workspace = a.new_workspace("one");
    a.split(&workspace, Direction::Horizontal, "two");
    b.refresh();
    let ended = b.app.state.workspaces[0].tabs[0].layout.pane_ids()[0];
    let ended = b.app.state.workspaces[0]
        .terminal_id(ended)
        .cloned()
        .unwrap();
    fake.log();
    a.call("pane.close", json!({"pane_id": format!("{workspace}:p1")}));
    assert_eq!(
        fake.log(),
        [
            "write pending=0 closing=1",
            &format!("kill {ended}"),
            "write pending=0 closing=0"
        ]
    );
    let topics: Vec<String> = fake
        .emitted
        .lock()
        .unwrap()
        .iter()
        .map(|emit| emit.topic.clone())
        .collect();
    assert!(
        topics.iter().any(|topic| topic.contains("pane_closed")),
        "{topics:?}"
    );
    let applied = b.refresh();
    assert_eq!(applied.ended, [ended]);
    assert_eq!(applied.added, []);
    a.check();
    b.check();
}

#[test]
fn closing_the_last_pane_closes_its_tab_and_workspace_for_everybody() {
    let (fake, mut a, mut b) = two();
    let (one, two) = (a.new_workspace("one"), a.new_workspace("two"));
    a.new_tab(&two, "second");
    a.new_tab(&two, "third");
    b.refresh();
    b.call("tab.focus", json!({"tab_id": format!("{two}:t2")}));
    assert_eq!(b.focus(&two), format!("{two}:p2"));

    a.call("pane.close", json!({"pane_id": format!("{two}:p2")}));
    b.refresh();
    assert_eq!(
        b.focus(&two),
        format!("{two}:p1"),
        "the tab before it, as today"
    );
    a.call("pane.close", json!({"pane_id": format!("{two}:p1")}));
    b.refresh();
    assert_eq!(b.focus(&two), format!("{two}:p3"));
    let applied = {
        a.call("pane.close", json!({"pane_id": format!("{two}:p3")}));
        b.refresh()
    };
    assert_eq!(
        applied.events,
        [
            LayoutEvent::PaneClosed {
                pane: format!("{two}:p3"),
                workspace: two.clone()
            },
            LayoutEvent::TabClosed {
                tab: format!("{two}:t3"),
                workspace: two.clone()
            },
            LayoutEvent::WorkspaceClosed {
                workspace: two.clone()
            },
        ]
    );
    assert_eq!(b.app.state.active, Some(b.at(&one)));
    a.call("workspace.close", json!({"workspace_id": one}));
    b.refresh();
    for process in [&mut a, &mut b] {
        assert!(process.app.state.workspaces.is_empty());
        process.check();
    }
    assert!(fake.alive().is_empty());
    // Their numbers don't come back.
    assert_eq!(b.new_workspace("next"), "w3");
}

#[test]
fn a_moved_pane_has_a_new_id_and_the_old_one_finds_it() {
    let (fake, mut a, mut b) = two();
    let (one, two, three) = (
        a.new_workspace("one"),
        a.new_workspace("two"),
        a.new_workspace("three"),
    );
    a.split(&one, Direction::Horizontal, "guest");
    b.refresh();
    let raw = b.pane("w1:p2");
    let terminal = b.app.state.workspaces[0].terminal_id(raw).cloned().unwrap();
    let to = |workspace: &str| json!({"type": "tab", "tab_id": format!("{workspace}:t1"), "split": "down"});
    a.call(
        "pane.move",
        json!({"pane_id": "w1:p2", "destination": to(&two), "focus": false}),
    );
    let applied = b.refresh();
    assert_eq!((applied.added, applied.ended), (vec![], vec![]));
    assert!(applied.events.contains(&LayoutEvent::PaneMoved {
        previous_pane: "w1:p2".into(),
        previous_workspace: one.clone(),
        previous_tab: "w1:t1".into(),
        pane: "w2:p2".into(),
        created_workspace: None,
        created_tab: None,
        closed_workspace: None,
        closed_tab: None,
    }));
    b.publish(&applied.events);
    assert_eq!(
        b.take_emits().len(),
        applied.events.len(),
        "each has its event"
    );
    a.call(
        "pane.move",
        json!({"pane_id": "w1:p2", "destination": to(&three), "focus": false}),
    );
    b.refresh();
    for process in [&mut a, &mut b] {
        for id in ["w1:p2", "w2:p2", "w3:p2"] {
            assert_eq!(process.pane(id), process.pane("w3:p2"));
        }
        process.check();
    }
    assert_eq!(b.pane("w1:p2"), raw, "the pane stays the same here");
    let label = fake.terminals.lock().unwrap()[terminal.as_str()].labels["apollo.pane"].clone();
    assert_eq!(label, "w3:p2");
    assert_eq!(b.focus(&two), "w2:p1");

    // An old id is forgotten with its pane.
    a.call("pane.close", json!({"pane_id": "w1:p2"}));
    assert!(fake.layout().moved.is_empty());
    b.refresh();
    assert!(b.app.parse_pane_id("w1:p2").is_none());
    b.check();
}

/// The app writes there how large it draws a pane.
#[test]
fn a_pane_that_moves_or_trades_places_takes_what_the_app_wrote_on_its_leaf() {
    let (fake, mut a, _) = two();
    let (one, two) = (a.new_workspace("one"), a.new_workspace("two"));
    a.split(&one, Direction::Horizontal, "right");
    a.new_tab(&one, "second");
    let mut doc = fake.doc(DOCUMENT).0;
    let tab = &mut doc["workspaces"][0]["tabs"][0]["layout"];
    let (left, right) = (json!({"size": 200}), json!({"size": 90, "of_tomorrow": 1}));
    tab["first"]["app"] = left.clone();
    tab["second"]["app"] = right.clone();
    fake.put(DOCUMENT, doc);
    a.refresh();
    let leaves = || -> Vec<(String, Value)> {
        let doc = fake.doc(DOCUMENT).0;
        let mut found = Vec::new();
        for space in doc["workspaces"].as_array().unwrap() {
            for tab in space["tabs"].as_array().unwrap() {
                add_leaves(&tab["layout"], &mut found);
            }
        }
        found
    };
    let leaf = |id: &str, app: &Value| (id.to_owned(), app.clone());

    a.call(
        "pane.swap",
        json!({"source_pane_id": "w1:p1", "target_pane_id": "w1:p2"}),
    );
    assert_eq!(leaves(), [leaf("w1:p2", &right), leaf("w1:p1", &left)]);
    let to = |tab: &str| json!({"type": "tab", "tab_id": tab, "split": "down"});
    a.call(
        "pane.move",
        json!({"pane_id": "w1:p1", "destination": to("w1:t2"), "focus": false}),
    );
    assert_eq!(leaves(), [leaf("w1:p2", &right), leaf("w1:p1", &left)]);
    a.call(
        "pane.move",
        json!({"pane_id": "w1:p1", "destination": to(&format!("{two}:t1")), "focus": false}),
    );
    assert_eq!(leaves(), [leaf("w1:p2", &right), leaf("w2:p2", &left)]);
    a.call(
        "pane.move",
        json!({"pane_id": "w2:p2", "destination": {"type": "new_workspace"}, "focus": false}),
    );
    assert_eq!(leaves(), [leaf("w1:p2", &right), leaf("w3:p1", &left)]);
    a.check();
}

/// The panes on whose leaf the app wrote something, and what.
fn add_leaves(tree: &Value, found: &mut Vec<(String, Value)>) {
    if let Some(pane) = tree["pane"].as_str() {
        if !tree["app"].is_null() {
            found.push((pane.to_owned(), tree["app"].clone()));
        }
        return;
    }
    add_leaves(&tree["first"], found);
    add_leaves(&tree["second"], found);
}

#[test]
fn swap_resize_reorder_and_rename_reach_the_other_process() {
    let (_, mut a, mut b) = two();
    let (one, two, three) = (
        a.new_workspace("one"),
        a.new_workspace("two"),
        a.new_workspace("three"),
    );
    a.split(&one, Direction::Horizontal, "right");
    a.new_tab(&one, "second");
    b.refresh();
    let raw = (b.pane("w1:p1"), b.pane("w1:p2"));
    let order = |process: &Process| -> Vec<String> {
        let workspaces = process.app.state.workspaces.iter();
        workspaces.map(|workspace| workspace.id.clone()).collect()
    };
    a.call(
        "pane.swap",
        json!({"source_pane_id": "w1:p1", "target_pane_id": "w1:p2"}),
    );
    a.call(
        "layout.set_split_ratio",
        json!({"tab_id": "w1:t1", "path": [], "ratio": 0.7}),
    );
    a.call("tab.move", json!({"tab_id": "w1:t1", "insert_index": 2}));
    a.call(
        "workspace.move",
        json!({"workspace_id": one, "insert_index": 3}),
    );
    assert_eq!(order(&a), [two.clone(), three.clone(), one.clone()]);
    a.call(
        "workspace.move_block",
        json!({"workspace_ids": [&one, &two], "before_workspace_id": &three}),
    );
    a.call(
        "workspace.rename",
        json!({"workspace_id": one, "label": "first"}),
    );
    a.call("tab.rename", json!({"tab_id": "w1:t1", "label": "main"}));
    a.call("pane.rename", json!({"pane_id": "w1:p1", "label": "shell"}));
    a.call(
        "pane.input.set",
        json!({"pane_id": "w1:p1", "right_click": "pane"}),
    );
    let applied = b.refresh();
    assert_eq!((applied.added, applied.ended), (vec![], vec![]));
    b.publish(&applied.events);
    assert_eq!(
        b.take_emits().len(),
        applied.events.len(),
        "each has its event"
    );

    assert_eq!(order(&b), [one, two, three]);
    let workspace = &b.app.state.workspaces[0];
    assert_eq!(workspace.custom_name.as_deref(), Some("first"));
    assert_eq!(
        workspace
            .tabs
            .iter()
            .map(|tab| tab.number)
            .collect::<Vec<_>>(),
        [2, 1]
    );
    let tab = &workspace.tabs[1];
    assert_eq!(tab.custom_name.as_deref(), Some("main"));
    assert_eq!(tab.layout.pane_ids(), [raw.1, raw.0]);
    assert!(matches!(tab.layout.root(), crate::layout::Node::Split { ratio, .. } if *ratio == 0.7));
    assert!(tab.panes[&raw.0].right_click_passthrough);
    let terminal = &b.app.state.terminals[&tab.panes[&raw.0].attached_terminal_id];
    assert_eq!(terminal.manual_label.as_deref(), Some("shell"));
    a.check();
    b.check();
}

#[test]
fn an_agent_is_detached_and_reattached_for_everybody() {
    let (fake, mut a, mut b) = two();
    let workspace = a.new_workspace("one");
    a.split(&workspace, Direction::Horizontal, "bot");
    b.refresh();
    let raw = b.pane("w1:p2");
    let terminal = b.app.state.workspaces[0].terminal_id(raw).cloned().unwrap();
    let agent = a.app.state.terminals.get_mut(&terminal).unwrap();
    agent.set_detected_state(Some(Agent::OpenCode), AgentState::Working);
    agent.set_agent_name("bot".into());
    a.call("agent.detach", json!({"target": "bot"}));
    let applied = b.refresh();
    assert_eq!(
        (applied.added, applied.ended),
        (vec![], vec![]),
        "it runs on"
    );
    for process in [&mut a, &mut b] {
        let detached = &process.app.state.detached_terminals[0];
        assert_eq!(detached.terminal_id, terminal);
        assert_eq!(detached.origin_public_pane_id.as_deref(), Some("w1:p2"));
        assert_eq!(
            process.app.state.workspaces[0].tabs[0].layout.pane_count(),
            1
        );
        process.check();
    }
    assert_eq!(b.app.state.detached_terminals[0].pane_id, raw);
    let labels = fake.terminals.lock().unwrap()[terminal.as_str()]
        .labels
        .clone();
    assert_eq!(labels["apollo.detached"], "1");

    a.call(
        "agent.reattach",
        json!({"target": "w1:p2", "tab_id": "w1:t1", "split": "down", "focus": true}),
    );
    b.refresh();
    let labels = fake.terminals.lock().unwrap()[terminal.as_str()]
        .labels
        .clone();
    assert!(!labels.contains_key("apollo.detached"));
    for process in [&mut a, &mut b] {
        assert!(process.app.state.detached_terminals.is_empty());
        assert_eq!(process.pane("w1:p2"), process.pane("w1:p3"));
        process.check();
    }
    assert_eq!(b.pane("w1:p3"), raw);
    assert_eq!(
        b.focus(&workspace),
        "w1:p1",
        "the focus of this window stays"
    );

    a.call("agent.detach", json!({"target": "bot"}));
    a.call("agent.stop", json!({"target": "w1:p2"}));
    assert_eq!(b.refresh().ended, [terminal]);
    assert_eq!(fake.alive().len(), 1);
    b.check();
}

#[test]
fn an_agent_that_loses_its_pane_keeps_every_field_and_gives_it_back() {
    let (fake, mut a, mut b) = two();
    let workspace = a.new_workspace("one");
    a.split(&workspace, Direction::Horizontal, "right");
    let mut layout = fake.doc(DOCUMENT).0;
    let pane = &mut layout["workspaces"][0]["tabs"][0]["panes"]["w1:p2"];
    let mut full = json!({
        "terminal": pane["terminal"], "number": 2, "label": "bot", "right_click": "pane",
        "plugin": {"plugin_id": "review", "entrypoint": "main", "of_tomorrow": 3},
        "app": {"mod": "chat"}, "cwd": "/there", "argv": ["claude"],
        "resume": {"argv": ["claude", "--resume"]}, "of_tomorrow": [1]
    });
    *pane = full.clone();
    fake.put(DOCUMENT, layout);
    a.refresh();
    b.refresh();
    let written = |id: &str| {
        let mut layout = fake.doc(DOCUMENT).0;
        layout["workspaces"][0]["tabs"][0]["panes"][id].take()
    };
    name_agent(&mut a, "w1:p2", "bot");
    a.call("agent.detach", json!({"target": "bot"}));
    let has = |entry: &Value, full: &Value| {
        for (name, value) in full.as_object().unwrap() {
            assert_eq!(&entry[name], value, "{name}: {entry:#}");
        }
    };
    // Its number is free now.
    full.as_object_mut().unwrap().remove("number");
    has(&fake.doc(DOCUMENT).0["detached"][0], &full);

    // The other process gives it a pane, and says the same when it writes again.
    b.refresh();
    name_agent_without_pane(&mut b, "bot");
    let to = json!({"target": "bot", "tab_id": "w1:t1", "split": "down", "focus": true});
    b.call("agent.reattach", to);
    has(&written("w1:p3"), &full);
    a.refresh();
    for process in [&mut a, &mut b] {
        process.call("tab.rename", json!({"tab_id": "w1:t1", "label": "again"}));
        has(&written("w1:p3"), &full);
        process.refresh();
        process.check();
    }
    b.refresh();
    for process in [&a, &b] {
        let pane = process.pane("w1:p3");
        let state = &process.app.state;
        assert!(state.workspaces[0].pane_state(pane).unwrap().right_click_passthrough);
        assert_eq!(state.plugin_panes[&pane].plugin_id, "review");
    }
}

fn name_agent_without_pane(process: &mut Process, name: &str) {
    let terminal = process.app.state.detached_terminals[0].terminal_id.clone();
    let agent = process.app.state.terminals.get_mut(&terminal).unwrap();
    agent.set_detected_state(Some(Agent::OpenCode), AgentState::Working);
    agent.set_agent_name(name.into());
}

#[test]
fn focus_and_zoom_belong_to_each_window() {
    let (fake, mut a, mut b) = two();
    let (one, two) = (a.new_workspace("one"), a.new_workspace("two"));
    a.split(&one, Direction::Horizontal, "right");
    a.new_tab(&one, "second");
    b.refresh();
    b.call("pane.focus", json!({"pane_id": "w1:p2"}));
    b.call("pane.zoom", json!({"pane_id": "w1:p2", "mode": "on"}));
    let version = fake.doc(DOCUMENT).1;
    a.call("workspace.focus", json!({"workspace_id": two}));
    b.call("pane.focus", json!({"pane_id": "w1:p2"}));
    let (layout, _) = b.shared.layout();
    assert_eq!(fake.layout(), layout);

    a.new_workspace("three");
    a.call(
        "workspace.move",
        json!({"workspace_id": two, "insert_index": 0}),
    );
    a.call("pane.rename", json!({"pane_id": "w1:p1", "label": "x"}));
    a.new_tab(&one, "third");
    b.refresh();
    assert!(fake.doc(DOCUMENT).1 > version);
    assert_eq!(b.app.state.active, Some(b.at(&one)));
    assert_eq!(b.focus(&one), "w1:p2");
    assert!(b.app.state.workspaces[b.at(&one)].tabs[0].zoomed);
    assert_eq!(a.app.state.active, Some(a.at(&two)));
    // Another pane in the zoomed tab doesn't end the zoom; the zoomed one does.
    let at = a.at(&one);
    a.app.state.workspaces[at].active_tab = 0;
    a.split(&one, Direction::Vertical, "low");
    b.refresh();
    assert!(b.app.state.workspaces[b.at(&one)].tabs[0].zoomed);
    a.call("pane.close", json!({"pane_id": "w1:p2"}));
    b.refresh();
    let tab = &b.app.state.workspaces[b.at(&one)].tabs[0];
    assert!(!tab.zoomed);
    assert_eq!(tab.layout.pane_count(), 2);
    a.check();
    b.check();
}

#[test]
fn an_overlay_stays_out_of_the_layout_and_in_its_window() {
    let (fake, mut a, mut b) = two();
    let workspace = a.new_workspace("one");
    b.refresh();
    // The change only takes the id of the overlay's pane.
    let overlay = b
        .change(|process| {
            let pane = process.app.state.workspaces[0].test_split(Direction::Horizontal);
            process.app.state.ensure_test_terminals();
            process.app.state.workspaces[0].tabs[0].zoomed = true;
            process.hidden = HashSet::from([pane]);
            pane
        })
        .unwrap();
    let layout = fake.layout();
    assert_eq!(layout.panes().count(), 1);
    assert_eq!(layout.workspaces[0].next_pane, 3);
    assert!(layout.closing.is_empty());

    a.split(&workspace, Direction::Vertical, "low");
    b.refresh();
    let tab = &b.app.state.workspaces[0].tabs[0];
    assert_eq!(tab.layout.focused(), overlay);
    assert!(tab.zoomed);
    assert_eq!(tab.layout.pane_count(), 3);
    b.check();
    let terminal = b.app.state.workspaces[0]
        .terminal_id(overlay)
        .cloned()
        .unwrap();
    a.call("workspace.close", json!({"workspace_id": workspace}));
    assert!(b.refresh().ended.contains(&terminal));
    b.check();
}

/// Core can lose its last writes in a crash, and then the next pane gets an id again.
#[test]
fn a_close_that_waited_takes_nothing_that_somebody_else_has_under_the_same_id() {
    type Open = fn(&mut Process, &str, &str);
    let cases: [(Value, Open); 2] = [
        (
            json!({"id": "r", "method": "pane.close", "params": {"pane_id": "w1:p2"}}),
            |process, workspace, name| process.split(workspace, Direction::Horizontal, name),
        ),
        (
            json!({"id": "r", "method": "tab.close", "params": {"tab_id": "w1:t2"}}),
            |process, workspace, name| process.new_tab(workspace, name),
        ),
    ];
    for (request, open) in cases {
        let (fake, mut a, mut b) = two();
        let workspace = a.new_workspace("one");
        let before = fake.doc(DOCUMENT).0;
        open(&mut a, &workspace, "mine");
        fake.put(DOCUMENT, before);
        fake.connection.fetch_add(1, Ordering::Relaxed);
        b.refresh();
        open(&mut b, &workspace, "theirs");
        let theirs = fake.layout();
        assert!(theirs.pane_ids().contains("w1:p2"));

        let request: crate::api::schema::Request = serde_json::from_value(request).unwrap();
        let asked = a.app.closes(&request.method);
        let answer = a.change(|process| {
            let app = &mut process.app;
            app.answer_close(asked.as_ref(), request.clone(), |app, request| {
                app.handle_api_request(request)
            })
        });
        let answer = answer.unwrap();
        assert!(answer.contains("not_found"), "{answer}");
        assert_eq!(fake.layout(), theirs);
        assert_eq!(a.shared.layout().0, theirs);
        assert_eq!(fake.wrong_kills(), [] as [String; 0]);

        // It is asked again for what is there now.
        let asked = a.app.closes(&request.method);
        let answer = a.change(|process| {
            let app = &mut process.app;
            app.answer_close(asked.as_ref(), request.clone(), |app, request| {
                app.handle_api_request(request)
            })
        });
        assert!(!answer.unwrap().contains("not_found"));
        assert_eq!(fake.layout().panes().count(), 1);
    }
}

/// Over a line that takes time, the next key would wait for each layout that is read again.
#[test]
fn what_a_process_wrote_itself_is_no_news_for_it() {
    let (fake, mut a, mut b) = two();
    a.new_workspace("one");
    let (version, connection) = (fake.doc(DOCUMENT).1, 0);
    let versions = 1..=version;
    assert!(versions.clone().all(|version| a.shared.has(version, connection)));
    assert!(!a.shared.has(version + 1, connection));
    assert!(!versions.clone().any(|version| b.shared.has(version, connection)));
    b.refresh();
    assert!(b.shared.has(version, connection));
    // Core started again: what was counted before says nothing.
    assert!(!versions.clone().any(|version| a.shared.has(version, connection + 1)));
}

#[test]
fn a_change_that_changes_nothing_writes_nothing() {
    let (fake, mut a, _) = two();
    a.new_workspace("one");
    fake.log();
    let nested = a
        .change(|process| {
            let count = process.app.state.workspaces.len();
            process
                .change(|process| process.app.state.workspaces.len())
                .unwrap()
                + count
        })
        .unwrap();
    assert_eq!(nested, 2);
    assert_eq!(fake.log(), Vec::<String>::new());
}

#[test]
fn a_write_whose_answer_was_lost_is_done_and_done_once() {
    let (fake, mut a, _) = two();
    let workspace = a.new_workspace("one");
    let core = fake.clone();
    fake.on_call(move |call, name| {
        let layout = core.layout();
        // The last write of the split: its program runs already.
        if call == "set" && name == DOCUMENT && !layout.pending.is_empty() {
            core.lose_answer.store(true, Ordering::Relaxed);
        }
    });
    let result = a.change(|process| {
        let pane = process.app.state.workspaces[0].test_split(Direction::Horizontal);
        process.fill(0, pane, "x").unwrap();
    });
    *fake.hook.lock().unwrap() = None;
    assert!(result.is_ok(), "its mark is in the layout");
    let layout = fake.layout();
    assert_eq!(layout.workspaces[0].tabs[0].panes.len(), 2);
    let named: HashSet<String> = layout.terminals().into_iter().map(str::to_owned).collect();
    assert_eq!(named, fake.alive(), "nothing was killed");
    a.refresh();
    a.check();
    assert_eq!(
        a.app.state.workspaces[0].tabs[0].layout.pane_count(),
        2,
        "{workspace}"
    );
}

/// A splits while B, who thinks that A is gone, does something before A's last write.
fn split_while_away(meanwhile: impl Fn(&Arc<Fake>, &mut Process) + Send + 'static) -> Arc<Fake> {
    let (fake, mut a, b) = two();
    a.new_workspace("one");
    let (core, b) = (fake.clone(), Mutex::new(b));
    let mut once = true;
    fake.on_call(move |call, name| {
        let runs = core.started.lock().unwrap().len() > 1;
        if call == "set" && name == DOCUMENT && runs && std::mem::take(&mut once) {
            // A slept for longer than anybody waits for it.
            core.sleep_ms(70_000);
            let mut b = b.lock().unwrap();
            b.refresh();
            b.repair();
            meanwhile(&core, &mut b);
        }
    });
    let result = a.change(|process| {
        let pane = process.app.state.workspaces[0].test_split(Direction::Horizontal);
        process.fill(0, pane, "x").is_ok()
    });
    *fake.hook.lock().unwrap() = None;
    assert_eq!(result, Err(ChangeError::Busy));
    assert_eq!(fake.started.lock().unwrap().len(), 2, "it was started once");
    a.refresh();
    a.check();
    fake
}

#[test]
fn a_program_that_a_repair_placed_meanwhile_is_not_ended_or_started_again() {
    let fake = split_while_away(|_, _| {});
    let layout = fake.layout();
    let placed: Vec<_> = layout
        .panes()
        .map(|(_, _, _, pane)| pane.terminal.clone())
        .collect();
    assert_eq!(placed.len(), 2, "one pane for each program");
    assert_eq!(placed.into_iter().flatten().collect::<HashSet<_>>(), fake.alive());
    assert!(fake.log().iter().all(|line| !line.starts_with("kill")));
}

#[test]
fn a_program_that_is_being_closed_gets_no_pane_again() {
    let fake = split_while_away(|core, b| {
        // B closes it and dies before the program ended.
        let layout = core.layout();
        let id = layout.pane_ids().into_iter().max().unwrap().to_owned();
        let terminal = layout
            .panes()
            .find(|(_, _, pane, _)| *pane == id)
            .unwrap()
            .3
            .terminal
            .clone()
            .unwrap();
        b.change(|process| {
            process.app.handle_api_request(
                serde_json::from_value(
                    json!({"id": "r", "method": "pane.close", "params": {"pane_id": id}}),
                )
                .unwrap(),
            )
        })
        .unwrap();
        let live = LiveTerminal {
            id: terminal.clone(),
            ..LiveTerminal::default()
        };
        core.terminals
            .lock()
            .unwrap()
            .insert(terminal.clone(), live);
        let mut layout = core.layout();
        layout.closing.insert(
            terminal,
            serde_json::from_value(json!({"since_ms": core.now_ms()})).unwrap(),
        );
        core.put(DOCUMENT, serde_json::to_value(&layout).unwrap());
    });
    let layout = fake.layout();
    assert_eq!(layout.panes().count(), 1);
    assert_eq!(layout.closing.len(), 1, "a repair ends it");
}

#[test]
fn a_program_that_may_run_is_found_by_its_label() {
    let (fake, mut a, _) = two();
    let workspace = a.new_workspace("one");
    let core = fake.clone();
    let failed = a
        .change(|process| {
            let shared = process.shared.clone();
            let pane = process.app.state.workspaces[0].test_split(Direction::Horizontal);
            let result = shared.start(&format!("{workspace}:p2"), "x", None, |labels| {
                core.run_with(labels);
                Err(crate::core::CoreError::unanswered("terminal.run").into())
            });
            process.app.state.workspaces[0].close_pane(pane);
            result.is_err()
        })
        .unwrap();
    assert!(failed);
    assert_eq!(fake.layout().pending.len(), 1, "nobody knows yet");
    assert!(a.shared.unsettled_since().is_some());
    fake.sleep_ms(60_000);
    a.repair();
    let layout = fake.layout();
    assert!(layout.pending.is_empty());
    let named: HashSet<String> = layout.terminals().into_iter().map(str::to_owned).collect();
    assert_eq!(named, fake.alive());
}

#[test]
fn the_same_version_after_a_new_connection_is_another_layout() {
    let (fake, mut a, mut b) = two();
    a.new_workspace("one");
    let (saved, version) = fake.doc(DOCUMENT);
    a.new_workspace("lost with core");
    let last = fake.doc(DOCUMENT).1;
    // Core starts again from its backup, and B is the first to write.
    fake.docs
        .lock()
        .unwrap()
        .insert(DOCUMENT.into(), (saved, version));
    fake.connection.fetch_add(1, Ordering::Relaxed);
    b.new_workspace("from b");
    assert_eq!(fake.doc(DOCUMENT).1, last, "the versions say nothing");
    a.new_workspace("from a");
    let names: Vec<_> = fake
        .layout()
        .workspaces
        .iter()
        .map(|space| space.name.clone().unwrap())
        .collect();
    assert_eq!(names, ["one", "from b", "from a"]);
}

#[test]
fn the_id_of_a_pane_whose_start_was_unclear_is_not_used_again() {
    let (fake, mut a, _) = two();
    a.new_workspace("one");
    let next = |process: &Process| {
        let workspace = &process.app.state.workspaces[0];
        public_pane_id_for_number(&workspace.id, workspace.next_public_pane_number)
    };
    let mut start = |unclear: bool| {
        // As the app does it: the number goes up only when the program runs.
        a.change(|process| {
            let pane = next(process);
            let core = process.fake.clone();
            let started = process.shared.clone().start(&pane, "x", None, |labels| {
                let terminal = core.run_with(labels);
                if unclear {
                    return Err(crate::core::CoreError::unanswered("terminal.run").into());
                }
                Ok(terminal)
            });
            assert_eq!(started.is_err(), unclear);
            if unclear {
                let again = process.shared.clone().start(&pane, "y", None, |_| unreachable!());
                assert!(again.is_err(), "in the same change neither");
            }
        })
        .unwrap();
    };
    start(true);
    start(false);
    let started = fake.started.lock().unwrap().clone();
    assert_eq!(started, ["w1:p1", "w1:p2", "w1:p3"]);
}

#[test]
fn events_are_taken_back_surely_unless_an_answer_was_lost() {
    let (fake, mut a, _) = two();
    a.new_workspace("one");
    let mut rename = |name: &str| {
        a.taken_back.clear();
        let renamed = a.change(|process| {
            process.app.state.workspaces[0].custom_name = Some(name.into());
        });
        (renamed.is_ok(), a.taken_back.clone())
    };
    // Somebody else writes first, once.
    let core = fake.clone();
    let mut left = 1;
    fake.on_call(move |call, name| {
        if (call, name) == ("set", DOCUMENT) && left > 0 {
            left -= 1;
            core.put(DOCUMENT, core.doc(DOCUMENT).0);
        }
    });
    assert_eq!(rename("two"), (true, vec![true, true]));
    fake.on_call(|_, _| {});
    fake.lose_answer.store(true, Ordering::Relaxed);
    assert_eq!(rename("three"), (true, vec![true]), "its mark is there");
    // The version was not known after that, so the next change reads first.
    assert_eq!(rename("after"), (true, vec![true, true]));
    // Without another answer nobody knows.
    fake.fail_at(&[(0, Fault::LosesAnswer), (0, Fault::Fails)], |_| {});
    assert_eq!(rename("four"), (false, vec![true, false]));
    assert_eq!(fake.clear_faults(), 0);
    let name = fake.layout().workspaces[0].name.clone();
    assert_eq!(name.as_deref(), Some("four"), "but it was written");
}
