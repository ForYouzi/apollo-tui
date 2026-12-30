//! What the difference between two layouts means, under today's event names.

use std::collections::{HashMap, HashSet};

use super::layout::{Layout, Pane, Space, Tab};

/// An event with ids of the newer layout, or of the older one for what went.
/// `App::emit_layout_events` turns it into the event that a subscriber gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LayoutEvent {
    PaneClosed {
        pane: String,
        workspace: String,
    },
    TabClosed {
        tab: String,
        workspace: String,
    },
    WorkspaceClosed {
        workspace: String,
    },
    WorkspaceCreated {
        workspace: String,
    },
    TabCreated {
        tab: String,
    },
    PaneCreated {
        pane: String,
    },
    PaneMoved {
        previous_pane: String,
        previous_workspace: String,
        previous_tab: String,
        pane: String,
        created_workspace: Option<String>,
        created_tab: Option<String>,
        closed_workspace: Option<String>,
        closed_tab: Option<String>,
    },
    PaneUpdated {
        pane: String,
    },
    WorkspaceRenamed {
        workspace: String,
    },
    WorkspaceUpdated {
        workspace: String,
    },
    TabRenamed {
        tab: String,
    },
    WorkspaceMoved {
        workspace: String,
        insert_index: usize,
    },
    WorkspaceReordered {
        workspaces: Vec<String>,
    },
    TabMoved {
        tab: String,
        insert_index: usize,
    },
    LayoutUpdated {
        tab: String,
    },
}

type Place<'a> = (&'a Space, &'a Tab, &'a str, &'a Pane);

fn tabs(layout: &Layout) -> impl Iterator<Item = (&Space, &Tab)> {
    layout
        .workspaces
        .iter()
        .flat_map(|space| space.tabs.iter().map(move |tab| (space, tab)))
}

pub(crate) fn difference(old: &Layout, new: &Layout) -> Vec<LayoutEvent> {
    let mut events = Vec::new();
    let old_panes: HashMap<&str, Place> = old.panes().map(|place| (place.2, place)).collect();
    let new_panes: HashMap<&str, Place> = new.panes().map(|place| (place.2, place)).collect();
    let old_terminals: HashMap<&str, Place> = old
        .panes()
        .map(|place| (place.3.terminal.as_str(), place))
        .collect();
    let new_terminals: HashSet<&str> = new
        .panes()
        .map(|(_, _, _, pane)| pane.terminal.as_str())
        .collect();
    let old_tabs: HashMap<&str, &Tab> = tabs(old).map(|(_, tab)| (tab.id.as_str(), tab)).collect();
    let new_tabs: HashSet<&str> = tabs(new).map(|(_, tab)| tab.id.as_str()).collect();

    for (space, tab) in tabs(old) {
        for pane in tab.layout.panes() {
            let moved = new_terminals.contains(tab.panes[pane].terminal.as_str());
            if !moved && !new_panes.contains_key(pane) {
                events.push(LayoutEvent::PaneClosed {
                    pane: pane.to_owned(),
                    workspace: space.id.clone(),
                });
            }
        }
        if !new_tabs.contains(tab.id.as_str()) {
            events.push(LayoutEvent::TabClosed {
                tab: tab.id.clone(),
                workspace: space.id.clone(),
            });
        }
    }
    for space in &old.workspaces {
        if new.space(&space.id).is_none() {
            events.push(LayoutEvent::WorkspaceClosed {
                workspace: space.id.clone(),
            });
        }
    }

    for space in &new.workspaces {
        let created = old.space(&space.id).is_none();
        if created {
            events.push(LayoutEvent::WorkspaceCreated {
                workspace: space.id.clone(),
            });
        }
        for tab in &space.tabs {
            let tab_created = !old_tabs.contains_key(tab.id.as_str());
            if tab_created {
                events.push(LayoutEvent::TabCreated {
                    tab: tab.id.clone(),
                });
            }
            for pane in tab.layout.panes() {
                let entry = &tab.panes[pane];
                let Some((old_space, old_tab, old_id, before)) = old_terminals
                    .get(entry.terminal.as_str())
                    .or_else(|| old_panes.get(pane))
                else {
                    events.push(LayoutEvent::PaneCreated {
                        pane: pane.to_owned(),
                    });
                    continue;
                };
                if *old_id != pane || old_tab.id != tab.id {
                    events.push(LayoutEvent::PaneMoved {
                        previous_pane: (*old_id).to_owned(),
                        previous_workspace: old_space.id.clone(),
                        previous_tab: old_tab.id.clone(),
                        pane: pane.to_owned(),
                        created_workspace: created.then(|| space.id.clone()),
                        created_tab: tab_created.then(|| tab.id.clone()),
                        closed_workspace: new
                            .space(&old_space.id)
                            .is_none()
                            .then(|| old_space.id.clone()),
                        closed_tab: (!new_tabs.contains(old_tab.id.as_str()))
                            .then(|| old_tab.id.clone()),
                    });
                }
                if before.label != entry.label || before.terminal != entry.terminal {
                    events.push(LayoutEvent::PaneUpdated {
                        pane: pane.to_owned(),
                    });
                }
            }
        }
    }

    for space in &new.workspaces {
        let Some(before) = old.space(&space.id) else {
            continue;
        };
        if before.name != space.name {
            events.push(LayoutEvent::WorkspaceRenamed {
                workspace: space.id.clone(),
            });
        }
        if before.worktree != space.worktree {
            events.push(LayoutEvent::WorkspaceUpdated {
                workspace: space.id.clone(),
            });
        }
        for tab in &space.tabs {
            if old_tabs
                .get(tab.id.as_str())
                .is_some_and(|before| before.name != tab.name)
            {
                events.push(LayoutEvent::TabRenamed {
                    tab: tab.id.clone(),
                });
            }
        }
        let ids = |tabs: &[Tab], other: &[Tab]| -> Vec<String> {
            tabs.iter()
                .filter(|tab| other.iter().any(|other| other.id == tab.id))
                .map(|tab| tab.id.clone())
                .collect()
        };
        for (tab, insert_index) in moves(
            ids(&before.tabs, &space.tabs),
            &ids(&space.tabs, &before.tabs),
        ) {
            events.push(LayoutEvent::TabMoved { tab, insert_index });
        }
    }
    let ids = |layout: &Layout, other: &Layout| -> Vec<String> {
        layout
            .workspaces
            .iter()
            .filter(|space| other.space(&space.id).is_some())
            .map(|space| space.id.clone())
            .collect()
    };
    let order = ids(new, old);
    let mut moved = moves(ids(old, new), &order);
    match moved.len() {
        0 => {}
        1 => {
            let (workspace, insert_index) = moved.remove(0);
            events.push(LayoutEvent::WorkspaceMoved {
                workspace,
                insert_index,
            });
        }
        _ => events.push(LayoutEvent::WorkspaceReordered { workspaces: order }),
    }

    for (_, tab) in tabs(new) {
        if old_tabs
            .get(tab.id.as_str())
            .is_none_or(|before| before.layout != tab.layout)
        {
            events.push(LayoutEvent::LayoutUpdated {
                tab: tab.id.clone(),
            });
        }
    }
    events
}

/// The moves that bring `list` into the order of `target`, each with the
/// index to insert at, counted before the move.
fn moves(mut list: Vec<String>, target: &[String]) -> Vec<(String, usize)> {
    let mut moves = Vec::new();
    while let Some(at) = (0..list.len()).find(|at| list[*at] != target[*at]) {
        // Either the entry here went further back, or the one that belongs
        // here came forward. Take the one that leaves less to do.
        let back = target.iter().position(|id| *id == list[at]).unwrap_or(at);
        let mut pushed = list.clone();
        let entry = pushed.remove(at);
        pushed.insert(back, entry.clone());
        if pushed == target {
            moves.push((entry, back + 1));
            return moves;
        }
        let from = list.iter().position(|id| *id == target[at]).unwrap_or(at);
        let entry = list.remove(from);
        list.insert(at, entry.clone());
        moves.push((entry, at));
    }
    moves
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(ids: &str) -> Vec<String> {
        ids.chars().map(String::from).collect()
    }

    #[test]
    fn one_move_is_told_as_one_move() {
        assert_eq!(moves(list("abcd"), &list("abcd")), []);
        assert_eq!(moves(list("abcd"), &list("bcda")), [("a".into(), 4)]);
        assert_eq!(moves(list("abcd"), &list("dabc")), [("d".into(), 0)]);
        assert_eq!(moves(list("abcd"), &list("acbd")), [("b".into(), 3)]);
    }

    #[test]
    fn several_moves_reach_the_new_order() {
        let mut order = list("abcde");
        for (entry, at) in moves(order.clone(), &list("ecabd")) {
            let from = order.iter().position(|id| *id == entry).unwrap();
            let entry = order.remove(from);
            order.insert(if from < at { at - 1 } else { at }, entry);
        }
        assert_eq!(order, list("ecabd"));
    }
}
