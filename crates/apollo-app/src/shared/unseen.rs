//! Panes that only the Apollo app can show, such as its files. The state never has them: it gets a
//! layout without them, and they are put back where they were before it is written.
//!
//! A pane that shows a program of another machine is in the state. There it has an id of its own in
//! place of a program, which is taken away again before it is written.

use std::collections::{BTreeMap, HashSet};

use super::layout::{Layout, Pane, Tab, Tree};
use crate::terminal::TerminalId;

fn is_unseen(pane: &Pane) -> bool {
    pane.terminal.is_none() && pane.shows().is_none()
}

fn is_seen(tab: &Tab, id: &str) -> bool {
    tab.panes.get(id).is_some_and(|pane| !is_unseen(pane))
}

fn is_showing(program: &str) -> bool {
    TerminalId::from(program).is_showing()
}

/// The panes of a state no longer name what they show as if it was a program of this machine.
pub(super) fn without_shown(layout: &mut Layout) {
    for tab in layout.workspaces.iter_mut().flat_map(|space| &mut space.tabs) {
        for pane in tab.panes.values_mut() {
            pane.terminal.take_if(|program| is_showing(program));
        }
    }
}

/// The layout with programs only, and with the places of those of other machines. Tabs and workspaces
/// without one are left out.
pub(super) fn seen(layout: &Layout) -> Layout {
    let mut seen = layout.clone();
    for tab in seen.workspaces.iter_mut().flat_map(|space| &mut space.tabs) {
        for pane in tab.panes.values_mut() {
            if let Some(shows) = pane.shows() {
                pane.terminal = Some(TerminalId::showing(&shows).to_string());
            }
        }
    }
    seen.workspaces.retain_mut(|space| {
        space.tabs.retain_mut(|tab| {
            let all = tab.clone();
            tab.retain(|id| is_seen(&all, id))
        });
        !space.tabs.is_empty()
    });
    seen
}

/// Puts the panes of `last` that `next` can't have back, but for the tabs and workspaces in
/// `closed`: those a person closed as a whole.
pub(super) fn put_back(last: &Layout, next: &mut Layout, closed: &HashSet<String>) {
    for (space_at, space) in last.workspaces.iter().enumerate() {
        for (tab_at, tab) in space.tabs.iter().enumerate() {
            let unseen: BTreeMap<String, Pane> = tab
                .panes
                .iter()
                .filter(|(_, pane)| is_unseen(pane))
                .map(|(id, pane)| (id.clone(), pane.clone()))
                .collect();
            if unseen.is_empty() || closed.contains(&tab.id) || closed.contains(&space.id) {
                continue;
            }
            if next.space(&space.id).is_none() {
                let before = |id: &String| last.workspaces[..space_at].iter().any(|one| one.id == *id);
                let at = next.workspaces.iter().rposition(|one| before(&one.id));
                let empty = apollo_layout::Space {
                    tabs: Vec::new(),
                    ..space.clone()
                };
                next.workspaces.insert(at.map_or(0, |at| at + 1), empty);
            }
            let Some(target) = next.space_mut(&space.id) else {
                continue;
            };
            match target.tabs.iter_mut().find(|one| one.id == tab.id) {
                Some(target) => {
                    let new = std::mem::replace(&mut target.layout, Tree::leaf(String::new()));
                    target.layout = weave(&tab.layout, new, &unseen);
                    if unseen.contains_key(&tab.root) {
                        target.root.clone_from(&tab.root);
                    }
                    target.panes.extend(unseen);
                }
                None => {
                    let mut only = tab.clone();
                    only.retain(|id| unseen.contains_key(id));
                    let before = |id: &String| space.tabs[..tab_at].iter().any(|one| one.id == *id);
                    let at = target.tabs.iter().rposition(|one| before(&one.id));
                    target.tabs.insert(at.map_or(0, |at| at + 1), only);
                }
            }
        }
    }
}

/// `new` with the unseen parts of `old`, each beside what it was beside.
fn weave(old: &Tree, new: Tree, unseen: &BTreeMap<String, Pane>) -> Tree {
    let Tree::Split {
        split,
        ratio,
        first,
        second,
        extra,
    } = old
    else {
        return new;
    };
    let all_unseen = |tree: &Tree| tree.panes().iter().all(|id| unseen.contains_key(*id));
    let (part, neighbour, before) = match (all_unseen(first), all_unseen(second)) {
        (true, false) => (first, second, true),
        (false, true) => (second, first, false),
        _ => return weave(second, weave(first, new, unseen), unseen),
    };
    let mut new = weave(neighbour, new, unseen);
    let beside: Vec<String> = {
        let there = new.panes();
        let mut all = neighbour.panes();
        all.retain(|id| there.contains(id));
        all.into_iter().map(str::to_owned).collect()
    };
    let new_split = |old: Tree| {
        let (old, part) = (Box::new(old), part.clone());
        let (first, second) = if before { (part, old) } else { (old, part) };
        Tree::Split {
            split: *split,
            ratio: *ratio,
            first,
            second,
            extra: extra.clone(),
        }
    };
    let spot = smallest(&mut new, &beside);
    let old = std::mem::replace(spot, Tree::leaf(String::new()));
    *spot = new_split(old);
    new
}

/// The smallest part of the tree that has all these panes.
fn smallest<'a>(tree: &'a mut Tree, panes: &[String]) -> &'a mut Tree {
    let has_all = |tree: &Tree| {
        let there = tree.panes();
        !panes.is_empty() && panes.iter().all(|id| there.contains(&id.as_str()))
    };
    let side = match &*tree {
        Tree::Split { first, .. } if has_all(first) => 0,
        Tree::Split { second, .. } if has_all(second) => 1,
        _ => return tree,
    };
    match tree {
        Tree::Split { first, second, .. } => {
            smallest(if side == 0 { first } else { second }, panes)
        }
        tree => tree,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    /// A tab with files beside p1 over p2, and changes beside p3; a tab with files only; and a
    /// workspace with files only.
    fn layout() -> Layout {
        let pane = |terminal: &str| json!({"terminal": terminal});
        let files = || json!({"app": {"mod": "files", "props": {"path": "/x"}}});
        let leaf = |id: &str| json!({ "pane": id });
        let split = |way: &str, ratio: f64, first: Value, second: Value| {
            json!({"split": way, "ratio": ratio, "first": first, "second": second})
        };
        Layout::read(json!({"schema": 1, "next_ws": 4, "workspaces": [
            {"id": "w1", "cwd": "/a", "next_tab": 4, "next_pane": 9, "tabs": [
                {"id": "w1:t1", "root": "w1:p4",
                 "layout": split("right", 0.2, leaf("w1:p4"),
                    split("down", 0.6, split("right", 0.5, leaf("w1:p1"), leaf("w1:p2")),
                        split("right", 0.7, leaf("w1:p3"), leaf("w1:p5")))),
                 "panes": {"w1:p1": pane("t1"), "w1:p2": pane("t2"), "w1:p3": pane("t3"),
                           "w1:p4": files(), "w1:p5": files()}},
                {"id": "w1:t2", "root": "w1:p6", "layout": leaf("w1:p6"), "panes": {"w1:p6": files()}},
                {"id": "w1:t3", "root": "w1:p7", "layout": leaf("w1:p7"), "panes": {"w1:p7": pane("t7")}}]},
            {"id": "w2", "cwd": "/b", "next_tab": 2, "next_pane": 2, "tabs": [
                {"id": "w2:t1", "root": "w2:p1", "layout": leaf("w2:p1"), "panes": {"w2:p1": files()}}]},
            {"id": "w3", "cwd": "/c", "next_tab": 2, "next_pane": 2, "tabs": [
                {"id": "w3:t1", "root": "w3:p1", "layout": leaf("w3:p1"), "panes": {"w3:p1": pane("t8")}}]}]}))
        .unwrap()
    }

    fn back(next: &mut Layout, closed: &[&str]) {
        let closed = closed.iter().map(|id| (*id).to_owned()).collect();
        put_back(&layout(), next, &closed);
    }

    #[test]
    fn what_nobody_changed_stays_as_it_was() {
        let mut next = seen(&layout());
        let ids: Vec<_> = next.panes().map(|(_, _, id, _)| id.to_owned()).collect();
        assert_eq!(ids, ["w1:p1", "w1:p2", "w1:p3", "w1:p7", "w3:p1"]);
        assert_eq!(next.workspaces.len(), 2);
        back(&mut next, &[]);
        assert_eq!(next, layout());
    }

    #[test]
    fn each_unseen_pane_stays_beside_what_is_left_of_its_neighbours() {
        let mut next = seen(&layout());
        next.remove_pane("w1:p3");
        next.remove_pane("w1:p1");
        back(&mut next, &[]);
        let tab = &next.workspaces[0].tabs[0];
        // p5 was beside p3 alone, so it goes to the end of all.
        assert_eq!(tab.layout.panes(), ["w1:p4", "w1:p2", "w1:p5"]);
        assert_eq!(tab.panes.len(), 3);
        assert_eq!(Layout::read(json!(next)).unwrap(), next);
    }

    #[test]
    fn a_tab_that_lost_its_last_program_keeps_them_and_a_closed_one_does_not() {
        let mut next = seen(&layout());
        for id in ["w1:p1", "w1:p2", "w1:p3", "w1:p7", "w3:p1"] {
            next.remove_pane(id);
        }
        assert!(next.workspaces.is_empty());
        let mut all_closed = next.clone();
        back(&mut next, &[]);
        let tabs = |layout: &Layout| -> Vec<String> {
            let tabs = layout.workspaces.iter().flat_map(|space| &space.tabs);
            tabs.map(|tab| tab.id.clone()).collect()
        };
        assert_eq!(tabs(&next), ["w1:t1", "w1:t2", "w2:t1"]);
        assert_eq!(next.workspaces[0].tabs[0].layout.panes(), ["w1:p4", "w1:p5"]);
        back(&mut all_closed, &["w1:t1", "w2"]);
        assert_eq!(tabs(&all_closed), ["w1:t2"]);
    }
}
