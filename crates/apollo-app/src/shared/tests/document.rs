use super::super::apply::{apply, restore_view, view, View};
use super::super::capture::capture;
use super::super::events::{difference, LayoutEvent};
use apollo_layout::ReadError;

use super::super::layout::{Layout, Tree};
use super::*;

const EXAMPLE: &str = r#"
{"schema": 1, "next_ws": 3,
 "workspaces": [{"id": "w1", "name": null, "cwd": "/src/app", "worktree": null, "next_tab": 2, "next_pane": 3,
   "tabs": [{"id": "w1:t1", "name": null, "root": "w1:p1",
     "layout": {"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p2"}},
     "panes": {"w1:p1": {"terminal": "t7", "number": 1, "label": null, "right_click": "apollo", "plugin": null}}}]}],
 "detached": [{"terminal": "t9", "pane": "w1:p4", "workspace": "w1", "tab_name": null, "since_ms": 0}],
 "moved": {"w1:p2": "w2:p1"},
 "pending": {"op-5f2c": {"pane": "w1:p5", "since_ms": 0}},
 "closing": {"t8": {"since_ms": 0}}}
"#;

fn pane(terminal: &str, number: usize) -> Value {
    json!({"terminal": terminal, "number": number, "label": null, "right_click": "apollo", "plugin": null})
}

/// A layout with everything in it, and a field `later` that nobody knows in
/// every struct.
fn rich() -> Value {
    json!({
        "schema": 1, "next_ws": 12, "later": {"a": [1, 2]},
        "workspaces": [
            {"id": "w3", "name": "api", "cwd": "/src/api", "next_tab": 9, "next_pane": 42, "later": 1,
             "worktree": {"key": "k", "label": "api", "repo_root": "/src/api", "checkout_path": "/src/api",
                          "is_linked_worktree": false, "later": 2},
             "tabs": [
                {"id": "w3:t4", "name": "logs", "root": "w3:p2", "later": 3,
                 "layout": {"split": "right", "ratio": 0.3, "later": 4,
                    "first": {"pane": "w3:p7", "later": 5},
                    "second": {"split": "down", "ratio": 0.75,
                               "first": {"pane": "w3:p2"}, "second": {"pane": "w3:p9"}}},
                 "panes": {
                    "w3:p7": pane("t1", 1),
                    "w3:p2": {"terminal": "t2", "number": 2, "label": "tail", "right_click": "pane", "later": 6,
                              "plugin": {"plugin_id": "p", "entrypoint": "e", "later": 7}},
                    "w3:p9": {"terminal": "t3", "number": 3, "label": null, "right_click": "apollo", "plugin": null,
                              "cwd": "/tmp/x", "argv": ["just", "dev"]}}},
                {"id": "w3:t1", "name": null, "root": "w3:p1",
                 "layout": {"pane": "w3:p1"}, "panes": {"w3:p1": pane("t4", 4)}}]},
            {"id": "w1", "name": null, "cwd": "/src/app", "worktree": null, "next_tab": 2, "next_pane": 3,
             "tabs": [{"id": "w1:t1", "name": null, "root": "w1:p1",
                       "layout": {"pane": "w1:p1"}, "panes": {"w1:p1": pane("t5", 1)}}]}],
        "detached": [
            {"terminal": "t9", "pane": "w3:p5", "workspace": "w3", "tab_name": "old", "since_ms": 77,
             "label": "bot", "cwd": "/src/bot", "argv": ["bot"], "later": 8},
            {"terminal": "t10", "pane": null, "workspace": null, "tab_name": null, "since_ms": 0}],
        "moved": {"w1:p2": "w3:p7", "w2:p1": "w3:p5", "w2:p2": "w1:p2"},
        "pending": {"op-1": {"pane": "w3:p19", "since_ms": 5, "later": 9}},
        "closing": {"t8": {"since_ms": 3}}
    })
}

fn state_with(doc: &Value) -> (Process, Layout) {
    let fake = Fake::new();
    fake.put(DOCUMENT, doc.clone());
    fake.next_terminal.store(100, Ordering::Relaxed);
    let process = Process::new(&fake);
    let layout = fake.layout();
    (process, layout)
}

#[test]
fn the_example_of_the_specification_is_read_and_written_as_it_is() {
    let value: Value = serde_json::from_str(EXAMPLE).unwrap();
    let layout: Layout = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&layout).unwrap(), value);
    // A pane in the tree that has no entry is left out, and no counter gives
    // an id that is named.
    let layout = Layout::read(value).unwrap();
    assert_eq!(layout.workspaces[0].tabs[0].layout.panes(), ["w1:p1"]);
    assert_eq!(layout.workspaces[0].next_pane, 6);
}

#[test]
fn a_layout_that_was_applied_is_captured_the_same() {
    let (mut process, layout) = state_with(&rich());
    process.check();
    assert_eq!(serde_json::to_value(&layout).unwrap(), rich());
    let state = &process.app.state;
    assert_eq!(state.workspaces[0].id, "w3");
    assert_eq!(state.workspaces[0].tabs[0].number, 4);
    assert_eq!(state.workspaces[0].tabs[0].layout.pane_count(), 3);
    assert_eq!(state.detached_terminals.len(), 2);
    assert_eq!(
        state.detached_terminals[0].origin_public_pane_id_aliases,
        ["w2:p1"]
    );
    assert_eq!(process.pane("w2:p2"), process.pane("w3:p7"));
    let plugin = &state.plugin_panes[&process.pane("w3:p2")];
    assert_eq!((plugin.plugin_id.as_str(), plugin.entrypoint.as_str()), ("p", "e"));
    let terminal = &state.terminals["t9"];
    assert_eq!(terminal.manual_label.as_deref(), Some("bot"));
    assert_eq!(terminal.cwd, std::path::Path::new("/src/bot"));
    // Workspaces made from now on have numbers of their own.
    let id = process.here(|_| crate::workspace::generate_workspace_id());
    assert_eq!(id, "wC");
}

/// Core names such a tab, and an agent that loses its pane there does not come back to a name that
/// nobody gave.
#[test]
fn a_tab_name_that_a_client_made_up_stays_in_the_layout_and_is_no_name_here() {
    let mut doc: Value = serde_json::from_str(EXAMPLE).unwrap();
    doc["workspaces"][0]["tabs"][0]["name"] = json!("zsh");
    doc["workspaces"][0]["tabs"][0]["automatic"] = json!(true);
    let (mut process, before) = state_with(&doc);
    process.check();
    assert_eq!(process.app.state.workspaces[0].tabs[0].custom_name, None);
    let tab = |process: &Process| {
        let layout = capture(&process.app.state, &before, &HashSet::new(), 0);
        let tab = &layout.workspaces[0].tabs[0];
        (tab.name.clone(), tab.automatic)
    };
    assert_eq!(tab(&process), (Some("zsh".into()), true));
    process.app.state.workspaces[0].tabs[0].custom_name = Some("zsh".into());
    assert_eq!(tab(&process), (Some("zsh".into()), false), "now a person gave it");
}

#[test]
fn applying_a_layout_twice_changes_nothing() {
    let (mut process, layout) = state_with(&rich());
    let raw = |state: &AppState| -> Vec<(String, u32)> {
        let mut raw: Vec<_> = state
            .workspaces
            .iter()
            .flat_map(|workspace| {
                workspace.public_pane_numbers.iter().map(|(pane, number)| {
                    (public_pane_id_for_number(&workspace.id, *number), pane.raw())
                })
            })
            .collect();
        raw.sort();
        raw
    };
    let before = (raw(&process.app.state), view(&process.app.state));
    let channels = process.channels();
    let applied = apply(
        &mut process.app.state,
        Some(&layout),
        &layout,
        &HashSet::new(),
        None,
        &channels,
    );
    assert_eq!(applied, Applied::default());
    assert_eq!((raw(&process.app.state), view(&process.app.state)), before);
    process.check();
}

#[test]
fn unknown_fields_survive_a_change() {
    let (mut process, _) = state_with(&rich());
    process.split("w3", Direction::Vertical, "new");
    process.call(
        "pane.move",
        json!({"pane_id": "w3:p2", "destination": {"type": "new_tab", "workspace_id": "w1"}, "focus": false}),
    );
    process.call("tab.rename", json!({"tab_id": "w3:t4", "label": "x"}));
    let layout = process.fake.layout();
    let later = |extra: &super::super::layout::Extra| extra.get("later").cloned();
    assert_eq!(later(&layout.extra), Some(json!({"a": [1, 2]})));
    let space = layout.space("w3").unwrap();
    assert_eq!(later(&space.extra), Some(json!(1)));
    assert_eq!(later(&space.worktree.as_ref().unwrap().extra), Some(json!(2)));
    assert_eq!(later(&space.tabs[0].extra), Some(json!(3)));
    let Tree::Split { first, extra, .. } = &space.tabs[0].layout else {
        panic!("the tab is still split");
    };
    assert_eq!(later(extra), Some(json!(4)));
    let Tree::Pane { extra, .. } = &**first else {
        panic!("w3:p7 is still a leaf");
    };
    assert_eq!(later(extra), Some(json!(5)));
    let moved = layout.panes().find(|(_, _, _, pane)| pane.has("t2")).unwrap();
    assert_eq!(moved.2, "w1:p3", "w1:p2 was used once");
    assert_eq!(later(&moved.3.extra), Some(json!(6)));
    assert_eq!(moved.3.right_click, "pane");
    assert_eq!(later(&moved.3.plugin.as_ref().unwrap().extra), Some(json!(7)));
    assert_eq!(later(&layout.detached[0].extra), Some(json!(8)));
    assert_eq!(later(&layout.pending["op-1"].extra), Some(json!(9)));
    let closing = layout.closing.iter().map(|(id, entry)| (id.as_str(), entry.since_ms));
    assert_eq!(closing.collect::<Vec<_>>(), [("t8", 3)]);
    process.check();
}

#[test]
fn a_newer_or_broken_layout_is_not_used() {
    let newer = json!({"schema": 2, "workspaces": "something else"});
    assert_eq!(Layout::read(newer.clone()), Err(ReadError::Newer(2)));
    assert!(matches!(
        Layout::read(json!({"schema": 1, "workspaces": 5})),
        Err(ReadError::Broken(_))
    ));
    assert_eq!(Layout::read(Value::Null), Ok(Layout::default()));

    let fake = Fake::new();
    let mut process = Process::new(&fake);
    process.new_workspace("one");
    fake.put(DOCUMENT, newer.clone());
    let result = process.change(|process| process.app.state.workspaces.clear());
    assert!(matches!(result, Err(ChangeError::Unreadable(_))));
    assert_eq!(fake.doc(DOCUMENT).0, newer, "nothing was written");
    assert_eq!(process.app.state.workspaces.len(), 1);
}

#[test]
fn what_does_not_fit_together_is_left_out() {
    let mut doc = rich();
    let tab = &mut doc["workspaces"][0]["tabs"][0];
    tab["root"] = json!("w3:p99");
    tab["panes"]["w3:p44"] = pane("t44", 5);
    tab["panes"]["w3:p7"]["terminal"] = json!("t2");
    doc["workspaces"][1]["tabs"][0]["panes"] = json!({});
    doc["workspaces"][0]["next_pane"] = json!(1);
    doc["detached"][1]["terminal"] = json!("t9");
    let (mut process, layout) = state_with(&doc);
    assert_eq!(layout.workspaces.len(), 1);
    let tab = &layout.workspaces[0].tabs[0];
    assert_eq!(tab.layout.panes(), ["w3:p7", "w3:p9"]);
    assert_eq!(tab.root, "w3:p7");
    assert_eq!(layout.workspaces[0].next_pane, 42);
    assert_eq!(layout.detached.len(), 1);
    process.check();
}

#[test]
fn only_the_newest_thousand_moves_are_kept() {
    let mut layout = Layout::default();
    layout.moved.insert("w1:p1".into(), "w2:p1".into());
    for number in 1..=1200 {
        layout.add_moved(format!("w9:p{number}"), "w2:p1".into());
    }
    assert_eq!(layout.moved.len(), 1000);
    assert!(!layout.moved.contains_key("w1:p1"));
    assert!(!layout.moved.contains_key("w9:p200"));
    assert!(layout.moved.contains_key("w9:p201"));
    let read = Layout::read(serde_json::to_value(&layout).unwrap()).unwrap();
    assert_eq!(read.moved_order, layout.moved_order);
}

#[test]
fn moves_in_a_circle_end() {
    let mut layout = Layout::default();
    layout.moved.insert("w1:p1".into(), "w1:p2".into());
    layout.moved.insert("w1:p2".into(), "w1:p1".into());
    assert!(["w1:p1", "w1:p2"].contains(&layout.resolve("w1:p1")));
}

#[test]
fn the_place_of_a_window_comes_back_by_ids() {
    let (mut process, _) = state_with(&rich());
    let state = &mut process.app.state;
    let logs = state.workspaces[0].tabs[0].layout.pane_ids()[2];
    state.focus_pane_in_workspace(0, logs);
    state.workspaces[0].tabs[0].zoomed = true;
    let place = view(state);
    let file = serde_json::to_string(&place).unwrap();
    assert!(!file.contains("t3"), "a place names no terminal");

    let (mut other, _) = state_with(&rich());
    restore_view(&mut other.app.state, &serde_json::from_str(&file).unwrap());
    assert_eq!(view(&other.app.state), place);
    assert_eq!(other.focus("w3"), "w3:p9");
    restore_view(
        &mut other.app.state,
        &View {
            workspace: Some("w77".into()),
            tabs: vec!["w3:t99".into()],
            ..View::default()
        },
    );
    other.check();
}

#[test]
fn a_difference_has_the_names_of_today() {
    let old = Layout::read(rich()).unwrap();
    let mut doc = rich();
    doc["workspaces"][0]["tabs"][1]["name"] = json!("two");
    doc["workspaces"][0]["tabs"].as_array_mut().unwrap().reverse();
    doc["workspaces"][1]["name"] = json!("app");
    doc["workspaces"][1]["tabs"][0]["panes"] = json!({"w1:p1": pane("t5", 1), "w1:p3": pane("t20", 2)});
    doc["workspaces"][1]["tabs"][0]["layout"] = json!({"split": "down", "ratio": 0.5,
        "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p3"}});
    doc["workspaces"].as_array_mut().unwrap().reverse();
    let new = Layout::read(doc).unwrap();
    assert_eq!(difference(&old, &old), []);
    assert_eq!(
        difference(&old, &new),
        [
            LayoutEvent::PaneCreated { pane: "w1:p3".into() },
            LayoutEvent::WorkspaceRenamed { workspace: "w1".into() },
            LayoutEvent::TabRenamed { tab: "w3:t1".into() },
            LayoutEvent::TabMoved { tab: "w3:t4".into(), insert_index: 2 },
            LayoutEvent::WorkspaceMoved { workspace: "w3".into(), insert_index: 2 },
            LayoutEvent::LayoutUpdated { tab: "w1:t1".into() },
        ]
    );
}

#[test]
fn a_folder_seen_here_is_kept_until_the_document_changes_it() {
    let (mut process, layout) = state_with(&rich());
    let terminals = &mut process.app.state.terminals;
    terminals.get_mut("t1").unwrap().cwd = "/seen/here".into();
    let captured = capture(&process.app.state, &layout, &HashSet::new(), 0);
    let mut others = layout.clone();
    others.pane_mut("w3:p9").unwrap().cwd = Some("/seen/there".into());
    let channels = process.channels();
    apply(
        &mut process.app.state,
        Some(&layout),
        &others,
        &HashSet::new(),
        None,
        &channels,
    );
    let cwd = |id: &str| process.app.state.terminals[id].cwd.display().to_string();
    assert_eq!(cwd("t1"), "/seen/here");
    assert_eq!(cwd("t3"), "/seen/there");
    let entry = captured.panes().find(|(_, _, id, _)| *id == "w3:p7").unwrap();
    assert_eq!(entry.3.cwd.as_deref(), Some("/seen/here"));
}
