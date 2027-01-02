//! A whole tab goes into another tab, and a pane moves one step.
use apollo_layout::{Intent, Refused, Side, What};

use super::change::two;
use super::*;

/// The programs of each tab from left to right, and from top to bottom.
fn tabs(process: &Process) -> Vec<Vec<String>> {
    let tabs = process.app.state.workspaces.iter().flat_map(|space| &space.tabs);
    let programs = |tab: &crate::workspace::Tab| {
        let ids = tab.layout.pane_ids();
        ids.iter().map(|id| tab.panes[id].attached_terminal_id.to_string()).collect()
    };
    tabs.map(programs).collect()
}

fn merge(tab: &str, into: What, before: bool) -> Intent {
    Intent::MergeTab { tab: tab.into(), into, split: Split::Right, ratio: 0.5, before }
}

impl Process {
    pub(super) fn intend(&mut self, intent: impl Fn(&Layout) -> Intent) -> Result<apollo_layout::Made, Refused> {
        let shared = self.shared.clone();
        self.here(|process| shared.intend(process, intent)).unwrap()
    }
}

#[test]
fn a_tab_goes_into_another_with_its_programs_and_both_processes_see_it() {
    let (fake, mut a, mut b) = two();
    let one = a.new_workspace("one");
    a.split(&one, Direction::Vertical, "below");
    a.new_tab(&one, "second");
    let two = a.new_workspace("two");
    b.refresh();
    assert_eq!(tabs(&b), [vec!["t1", "t2"], vec!["t3"], vec!["t4"]]);

    let tab = fake.layout().space(&one).unwrap().tabs[0].id.clone();
    let into = fake.layout().space(&one).unwrap().tabs[1].id.clone();
    b.intend(|_| merge(&tab, What::Tab(into.clone()), true)).unwrap();
    a.refresh();
    for process in [&a, &b] {
        assert_eq!(tabs(process), [vec!["t1", "t2", "t3"], vec!["t4"]]);
    }

    // Into another workspace: the panes get new ids, and the old ones find them.
    let old = fake.layout().space(&one).unwrap().tabs[0].root.clone();
    let there = fake.layout().space(&two).unwrap().tabs[0].root.clone();
    let made = a.intend(|_| merge(&into, What::Pane(there.clone()), false)).unwrap();
    b.refresh();
    for process in [&a, &b] {
        assert_eq!(tabs(process), [["t4", "t1", "t2", "t3"]]);
        let (_, by_old) = process.app.parse_pane_id(&old).unwrap();
        let (_, by_new) = process.app.parse_pane_id(fake.layout().resolve(&old)).unwrap();
        assert_eq!(by_old, by_new);
    }
    assert_eq!(made.workspace, Some(two));
    assert_eq!(fake.alive().len(), 4);
    assert!(fake.layout().closing.is_empty() && fake.wrong_kills().is_empty());
}

#[test]
fn a_step_past_what_only_the_app_shows_and_at_the_edge() {
    let (fake, mut a, mut b) = two();
    let one = a.new_workspace("one");
    a.split(&one, Direction::Horizontal, "right");
    let pane = fake.layout().space(&one).unwrap().tabs[0].root.clone();
    let step = |to| {
        let pane = pane.clone();
        move |_: &Layout| Intent::StepPane { pane: pane.clone(), to, unseen: Vec::new() }
    };
    assert_eq!(b.intend(step(Side::Left)), Err(Refused::Edge));
    b.intend(step(Side::Right)).unwrap();
    a.refresh();
    assert_eq!(tabs(&a), [["t2", "t1"]]);
    a.intend(step(Side::Up)).unwrap();
    b.refresh();
    assert_eq!(tabs(&b), [["t1", "t2"]]);
    assert_eq!(fake.alive().len(), 2);
}

/// The mark of a workspace that has parts on other machines. This version only keeps it.
#[test]
fn the_mark_of_a_workspace_stays_and_a_start_in_it_has_it() {
    let (fake, mut a, _) = two();
    let shop = a.new_workspace("shop");
    let (value, _) = fake.doc(DOCUMENT);
    let mut layout = Layout::read(value).unwrap();
    let mark = serde_json::json!({"id": "g-4be1c09a7d2f6635", "name": "Shop", "named_ms": 7, "later": 1});
    layout.space_mut(&shop).unwrap().group = mark.clone();
    fake.put(DOCUMENT, serde_json::to_value(&layout).unwrap());
    a.refresh();

    let begun = Arc::new(Mutex::new(Vec::new()));
    let (seen, core) = (begun.clone(), fake.clone());
    fake.on_call(move |_, _| {
        let pending = core.layout().pending;
        seen.lock().unwrap().extend(pending.into_values().map(|entry| entry.group));
    });
    a.new_tab(&shop, "logs");
    a.split(&shop, Direction::Horizontal, "beside");
    *fake.hook.lock().unwrap() = None;
    let begun = begun.lock().unwrap();
    assert!(begun.len() >= 2 && begun.iter().all(|group| *group == mark), "{begun:?}");
    assert_eq!(fake.layout().space(&shop).unwrap().group, mark);
}

#[test]
fn a_mark_is_only_for_a_part_that_is_where_the_window_saw_it() {
    use crate::protocol::endpoint::EndpointLayoutWrite;
    const SHOP: &str = "g-4be1c09a7d2f6635";
    let (fake, mut a, mut b) = two();
    let one = a.new_workspace("one");
    let group = |name: &str, at: u64| {
        let group = json!({"id": SHOP, "name": name, "named_ms": at});
        Intent::Group { workspace: one.clone(), group: serde_json::from_value(group).unwrap() }
    };
    a.intend(|_| group("Shop", 1)).unwrap();
    b.refresh();
    let write = |process: &mut Process, name: &str, at: u64, skips: bool| {
        let groups = [(one.clone(), Some(SHOP.to_owned()))].into();
        let intents = vec![group(name, at)];
        let wanted = EndpointLayoutWrite { boot_id: String::new(), id: 1, intents, keep_agents: None, approved: None, core: None, groups, skips };
        let shared = process.shared.clone();
        process.here(|process| {
            shared.intend_all(process, |_, layout| {
                Ok(crate::shared::sync::as_seen(layout, &wanted)?.into_iter().cloned().collect())
            })
        }).unwrap()
    };
    assert_eq!(write(&mut a, "Market", 2, true).unwrap().len(), 1);
    assert_eq!(fake.layout().space(&one).unwrap().name.as_deref(), Some("Market"));

    // A new name by a person is the newest one, also without a window that sees all machines.
    b.refresh();
    b.call("workspace.rename", json!({"workspace_id": one, "label": "Bazaar"}));
    let mark = fake.layout().space(&one).unwrap().group().unwrap();
    assert_eq!(mark.name.as_deref(), Some("Bazaar"));
    assert!(mark.named_ms > 2, "{mark:?}");

    // Another window takes the part out while this write is on its way.
    a.refresh();
    let (b, left) = (Mutex::new(b), one.clone());
    fake.on_call(move |call, _| {
        if call == "set" {
            b.lock().unwrap().intend(|_| Intent::Group { workspace: left.clone(), group: None }).unwrap();
        }
    });
    let late = mark.named_ms + 1;
    assert_eq!(write(&mut a, "Store", late, true).unwrap(), [], "a name is not for it");
    assert_eq!(write(&mut a, "Store", late, false), Err((0, Refused::Changed)), "and a join stops");
    let layout = fake.layout();
    assert!(layout.space(&one).unwrap().group().is_none(), "{layout:?}");
    assert_eq!(layout.space(&one).unwrap().name.as_deref(), Some("Bazaar"));
}

#[test]
fn what_starts_in_a_tab_that_keeps_its_agents_goes_on() {
    for (method, ends) in [("tab.detach_close", false), ("tab.close", true)] {
        let (fake, mut a, _b) = two();
        let one = a.new_workspace("one");
        a.new_tab(&one, "second");
        let tab = fake.layout().space(&one).unwrap().tabs[0].clone();
        let begin = json!({
            "do": "begin", "op": "op-1", "content": {"number": 0}, "by": {"computer": "here", "pid": 1, "started_ms": 1},
            "to": {"beside": {"pane": tab.root, "split": "right", "ratio": 0.5}}, "now_ms": 1_000_000,
        });
        let begin: Intent = serde_json::from_value(begin).unwrap();
        a.intend(|_| begin.clone()).unwrap();
        a.call(method, json!({"tab_id": tab.id}));
        let layout = fake.layout();
        assert!(layout.space(&one).unwrap().tabs.iter().all(|one| one.id != tab.id));
        assert_eq!(layout.pending["op-1"].closed, ends, "{method}");
    }
}
