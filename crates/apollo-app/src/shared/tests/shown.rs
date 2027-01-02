//! A pane that shows a program of another machine has its place here like every other one, and the
//! document keeps what it shows.

use super::change::two;
use super::*;
use apollo_layout::Refused;
use crate::shared::layout::{Intent, Pane, Tree, What};

const VIEW: &str = "4be1c09a7d2f6635";

/// `one` has t1 beside the program of another machine, and the app's own files at the end.
fn mixed() -> (Arc<Fake>, Process, Process, String, String) {
    let (fake, mut a, mut b) = two();
    let one = a.new_workspace("one");
    let real = fake.layout().space(&one).unwrap().tabs[0].root.clone();
    let mut content = Pane::showing("c-2ab7", VIEW, 7);
    content.app.as_mut().unwrap()["shows"]["later"] = json!(1);
    content.app.as_mut().unwrap()["mine"] = json!("kept");
    let beside = |pane: &str| Spot::Beside { pane: pane.into(), split: Split::Right, ratio: 0.5, before: false };
    let show = Intent::Show { content: Box::new(content), to: beside(&real) };
    a.intend(|_| show.clone()).unwrap();
    let layout = fake.layout();
    let place = layout.panes().find(|(.., pane)| pane.shows().is_some()).unwrap().2.to_owned();
    let mut with_files = layout.clone();
    let files = Pane { app: Some(json!({"mod": "files"})), ..Pane::default() };
    with_files.reserve("w1:p9");
    let tab = &mut with_files.space_mut(&one).unwrap().tabs[0];
    let all = std::mem::replace(&mut tab.layout, Tree::leaf(String::new()));
    tab.layout = Tree::Split {
        split: Split::Right,
        ratio: 0.8,
        first: Box::new(all),
        second: Box::new(Tree::leaf("w1:p9".into())),
        extra: Extra::new(),
    };
    tab.panes.insert("w1:p9".into(), files);
    fake.put(DOCUMENT, serde_json::to_value(&with_files).unwrap());
    a.refresh();
    b.refresh();
    (fake, a, b, one, place)
}

fn shows(layout: &Layout, place: &str) -> Value {
    let pane = layout.panes().find(|(_, _, id, _)| *id == place).unwrap().3;
    assert_eq!(pane.terminal, None);
    pane.app.clone().unwrap()
}

#[test]
fn a_pane_of_another_machine_has_its_place_and_stays_as_it_was_written() {
    let (fake, mut a, b, one, place) = mixed();
    let said = json!({"shows": {"core": "c-2ab7", "view": VIEW, "since_ms": 7, "later": 1}, "mine": "kept"});
    for process in [&a, &b] {
        let tab = &process.app.state.workspaces[0].tabs[0];
        assert_eq!(tab.layout.pane_count(), 2, "the files of the app stay out");
        let (_, pane) = process.app.parse_pane_id(&place).unwrap();
        assert!(tab.panes[&pane].attached_terminal_id.is_showing());
    }
    // Nobody asks core about it.
    assert!(a.applied.iter().chain(&b.applied).all(|applied| {
        applied.added.iter().all(|(terminal, _)| !terminal.is_showing())
    }));

    // A change of the tab writes it again as it was, also with a new split and another one beside it.
    a.split(&one, Direction::Vertical, "below");
    assert_eq!(shows(&fake.layout(), &place), said);
    a.call("pane.focus", json!({"pane_id": place}));
    a.call("pane.zoom", json!({"pane_id": place, "mode": "on"}));
    a.call("pane.resize", json!({"pane_id": place, "direction": "left", "amount": 0.1}));
    let real = fake.layout().space(&one).unwrap().tabs[0].root.clone();
    a.call("pane.swap", json!({"source_pane_id": place, "target_pane_id": real}));
    let layout = fake.layout();
    assert_eq!(layout.space(&one).unwrap().tabs[0].layout.panes()[0], place);
    assert_eq!(shows(&layout, &place), said);
    assert!(layout.closing.is_empty() && fake.alive().len() == 2, "{:?}", layout.closing);
    a.check();
}

#[test]
fn a_closed_place_goes_and_no_program_ends() {
    let (fake, mut a, mut b, one, place) = mixed();
    a.call("pane.close", json!({"pane_id": place}));
    b.refresh();
    let layout = fake.layout();
    assert!(layout.panes().all(|(.., pane)| pane.shows().is_none()));
    assert_eq!(layout.space(&one).unwrap().tabs[0].panes.len(), 2, "t1 and the files");
    assert!(layout.closing.is_empty() && fake.alive().len() == 1);
    assert!(!fake.log().iter().any(|line| line.starts_with("kill")));
    assert_eq!(b.app.state.workspaces[0].tabs[0].layout.pane_count(), 1);
}

#[test]
fn a_tab_with_only_such_a_pane_is_there_and_goes_with_its_view() {
    let (fake, mut a, mut b, one, place) = mixed();
    let to = Spot::NewTab { workspace: one.clone(), at: None, asked_for: None, name: None, automatic: false };
    b.intend(|_| Intent::MovePane { pane: place.clone(), to: to.clone() }).unwrap();
    let view = |process: &Process| {
        let tab = process.app.state.workspaces[0].tabs.get(1)?;
        Some(tab.panes.values().next().unwrap().attached_terminal_id.is_showing())
    };
    let before = b.app.parse_pane_id(&place).unwrap().1;
    a.refresh();
    assert_eq!(view(&a), Some(true));
    assert_eq!(b.app.parse_pane_id(&place).unwrap().1, before, "the same pane for a window");
    a.intend(|_| Intent::Hide { view: VIEW.into() }).unwrap();
    b.refresh();
    assert_eq!((view(&a), view(&b)), (None, None));
    // Another machine shows all that is in a tab: several panes at once.
    let of = [("x", "aa.1"), ("y", "aa.2")].map(|(id, view)| {
        let pane = Pane::showing("c-3", view, 9);
        (id.to_owned(), pane.shows().unwrap())
    });
    let layout = Tree::Split {
        split: Split::Down,
        ratio: 0.3,
        first: Box::new(Tree::leaf("x".into())),
        second: Box::new(Tree::leaf("y".into())),
        extra: Extra::new(),
    };
    let tab = fake.layout().space(&one).unwrap().tabs[0].id.clone();
    let show = Intent::ShowTab { layout, of: of.into(), into: What::Tab(tab), split: Split::Right, ratio: 0.5, before: true };
    b.intend(|_| show.clone()).unwrap();
    a.refresh();
    let tab = &a.app.state.workspaces[0].tabs[0];
    let showing = tab.panes.values().filter(|pane| pane.attached_terminal_id.is_showing());
    assert_eq!((showing.count(), tab.layout.pane_count()), (2, 3));
}

#[test]
fn several_intents_are_one_write_or_none() {
    let (fake, a, _b, one, place) = mixed();
    let renamed = |name: &str| Intent::Rename { what: What::Pane(place.clone()), name: Some(name.into()) };
    let write = |mut a: Process, intents: Vec<Intent>| {
        let shared = a.shared.clone();
        let made = a.here(|process| shared.intend_all(process, |_, _| Ok(intents.clone()))).unwrap();
        (a, made)
    };
    let (before, writes) = (fake.layout(), || fake.log().iter().filter(|line| line.contains("set")).count());
    let count = writes();
    let (a, refused) = write(a, vec![renamed("first"), Intent::Hide { view: "nobody".into() }]);
    assert!(matches!(refused, Err((1, Refused::NotFound(_)))), "{refused:?}");
    assert_eq!(fake.layout(), before);
    assert_eq!(writes(), count);
    let tab = before.space(&one).unwrap().tabs[0].id.clone();
    let name = Intent::Rename { what: What::Tab(tab), name: Some("both".into()) };
    let (_, made) = write(a, vec![renamed("second"), name]);
    assert_eq!(made.unwrap().len(), 2);
    let after = fake.layout();
    let tab = &after.space(&one).unwrap().tabs[0];
    assert_eq!((tab.name.as_deref(), tab.panes[&place].label.as_deref()), (Some("both"), Some("second")));
}
