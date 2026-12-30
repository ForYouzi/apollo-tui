//! Panes that stay while their programs are replaced.

use super::super::layout::DOCUMENT;
use super::super::lease::{give_back, Holder, Owner};
use super::*;

/// A workspace `w1` with two panes, in two processes.
fn two_with_a_split() -> (Arc<Fake>, Process, Process, String) {
    let fake = Fake::new();
    let mut a = Process::new(&fake);
    let mut b = Process::new(&fake);
    let workspace = a.new_workspace("one");
    a.split(&workspace, Direction::Horizontal, "right");
    b.refresh();
    (fake, a, b, workspace)
}

/// Who has the lease `git`, in a process that doesn't run.
fn owner() -> Owner {
    Owner {
        lease: "tui.lease.git".into(),
        holder: "a".into(),
        process: "999999999-1".into(),
    }
}

fn terminal_of(fake: &Fake, pane: &str) -> String {
    fake.layout().pane_mut(pane).unwrap().terminal.clone().unwrap()
}

#[test]
fn a_held_pane_waits_for_its_next_program() {
    let (fake, mut a, mut b, workspace) = two_with_a_split();
    let pane = format!("{workspace}:p1");
    let hold = [pane.clone()];
    a.change(|process| process.shared.hold(&hold, &owner())).unwrap();
    b.refresh();
    assert!(a.shared.is_held(&pane) && b.shared.is_held(&pane));
    assert!(!b.shared.is_held(&format!("{workspace}:p2")));

    let old = terminal_of(&fake, &pane);
    fake.terminals.lock().unwrap().remove(&old);
    b.repair();
    assert!(fake.layout().pane_ids().contains(pane.as_str()));

    a.change(|process| {
        let (at, pane) = process.app.parse_pane_id(&pane).unwrap();
        process.fill(at, pane, "again").unwrap();
    })
    .unwrap();
    b.refresh();
    let new = terminal_of(&fake, &pane);
    assert_ne!(new, old);
    assert!(fake.alive().contains(&new));
    assert!(fake.layout().pending.is_empty());
    assert!(!a.shared.is_held(&pane) && !b.shared.is_held(&pane));
    a.check();
    b.check();
}

/// Its place and its id are other ones, but it is the same pane.
#[test]
fn a_held_pane_that_moves_waits_there_for_its_next_program() {
    for here in [true, false] {
        let (fake, mut a, mut b, workspace) = two_with_a_split();
        let pane = format!("{workspace}:p1");
        let known = a.pane(&pane);
        let hold = [pane.clone()];
        a.change(|process| process.shared.hold(&hold, &owner())).unwrap();
        b.refresh();
        let to = json!({"pane_id": pane, "destination": {"type": "new_workspace"}});
        if here { &mut a } else { &mut b }.call("pane.move", to);
        a.refresh();
        b.refresh();
        let layout = fake.layout();
        let moved = layout.resolve(&pane);
        assert_ne!(moved, pane);
        assert!(a.shared.is_held(moved) && b.shared.is_held(moved), "{here}");
        assert_eq!(a.pane(moved), known);

        let old = terminal_of(&fake, moved);
        fake.terminals.lock().unwrap().remove(&old);
        b.repair();
        assert!(fake.layout().pane_ids().contains(moved), "{here}");

        a.change(|process| {
            let (at, pane) = process.app.parse_pane_id(moved).unwrap();
            process.fill(at, pane, "again").unwrap();
        })
        .unwrap();
        assert!(fake.alive().contains(&terminal_of(&fake, moved)));
        assert!(fake.layout().pending.is_empty(), "{here}");
        a.check();
    }
}

#[test]
fn a_held_pane_goes_when_it_is_closed_or_its_holder_died() {
    let (fake, mut a, mut b, workspace) = two_with_a_split();
    let panes = [format!("{workspace}:p1"), format!("{workspace}:p2")];
    a.change(|process| process.shared.hold(&panes, &owner())).unwrap();
    b.change(|process| {
        let (at, pane) = process.app.parse_pane_id(&panes[1]).unwrap();
        process.app.state.workspaces[at].close_pane(pane);
    })
    .unwrap();
    assert_eq!(fake.layout().pending.len(), 1);

    fake.terminals.lock().unwrap().clear();
    fake.sleep_ms(60_000);
    b.repair();
    assert!(fake.layout().workspaces.is_empty());
    assert!(fake.layout().pending.is_empty());
}

#[test]
fn what_is_held_is_what_is_there_when_the_change_is_written() {
    let (fake, mut a, b, workspace) = two_with_a_split();
    let b = Arc::new(Mutex::new(b));
    let (other, home) = (b.clone(), workspace.clone());
    let mut once = true;
    fake.on_call(move |call, name| {
        if call == "set" && name == DOCUMENT && std::mem::take(&mut once) {
            let mut b = other.lock().unwrap();
            b.change(|process| {
                let at = process.at(&home);
                let (_, pane) = process.app.parse_pane_id(&format!("{home}:p1")).unwrap();
                process.app.state.workspaces[at].close_pane(pane);
            })
            .unwrap();
        }
    });
    let held = a
        .change(|process| {
            let at = process.at(&workspace);
            let panes: Vec<String> = process.app.state.workspaces[at]
                .public_pane_numbers
                .values()
                .map(|number| public_pane_id_for_number(&workspace, *number))
                .collect();
            process.shared.hold(&panes, &owner());
            panes
        })
        .unwrap();
    assert_eq!(held, [format!("{workspace}:p2")]);
    let layout = fake.layout();
    let pending: Vec<_> = layout.pending.values().map(|entry| &entry.pane).collect();
    assert_eq!(pending, [&held[0]]);
}

#[test]
fn a_pane_is_held_as_long_as_its_owner_works() {
    // The process here, whose lease core has forgotten, and one of another computer.
    let here = Owner {
        process: crate::engine::mark(),
        ..owner()
    };
    for (owner, forgotten) in [(here, true), (owner(), false)] {
        let (fake, mut a, mut b, workspace) = two_with_a_split();
        let panes = [format!("{workspace}:p1")];
        a.change(|process| process.shared.hold(&panes, &owner)).unwrap();
        let old = terminal_of(&fake, &panes[0]);
        fake.terminals.lock().unwrap().remove(&old);
        let mut holder = Holder::new("git", "a");
        for _ in 0..30 {
            assert!(forgotten || holder.keep(&*fake, &*fake));
            fake.sleep_ms(5_000);
            b.repair();
            assert!(fake.layout().pane_ids().contains(panes[0].as_str()));
        }
        // It is done, and could not say so in the layout.
        assert!(holder.keep(&*fake, &*fake));
        give_back(&*fake, &owner.lease, "a");
        fake.sleep_ms(60_000);
        b.repair();
        assert!(!fake.layout().pane_ids().contains(panes[0].as_str()));
        assert!(fake.layout().pending.is_empty());
    }
}

/// A change names a pane, and closes it. Somebody else writes just before, so it runs again.
#[test]
fn a_change_that_runs_again_finds_the_panes_and_the_place_that_it_knew() {
    let (fake, mut a, _, workspace) = two_with_a_split();
    a.new_workspace("two");
    let name = format!("{workspace}:p2");
    let (at, pane) = a.app.parse_pane_id(&name).unwrap();
    a.app.state.switch_workspace(at);
    let last = Some(crate::app::state::PaneFocusTarget {
        workspace_id: workspace.clone(),
        pane_id: a.pane(&format!("{workspace}:p1")),
    });
    a.app.state.previous_pane_focus.clone_from(&last);
    a.app.state.selected = 1;
    a.app.state.mode = crate::app::Mode::Navigate;
    let tab = &mut a.app.state.workspaces[at].tabs[0];
    tab.layout.focus_pane(pane);
    tab.zoomed = true;
    tab.panes.get_mut(&pane).unwrap().seen = false;

    let core = fake.clone();
    let mut left = 3;
    fake.on_call(move |call, name| {
        if call == "set" && name == DOCUMENT && left > 0 {
            left -= 1;
            let (mut layout, _) = core.doc(DOCUMENT);
            layout["test"] = left.into();
            core.put(DOCUMENT, layout);
        }
    });
    let mut found = Vec::new();
    a.change(|process| {
        let state = &mut process.app.state;
        let tab = &state.workspaces[at].tabs[0];
        found.push((
            (state.active, state.selected, state.mode),
            (tab.layout.focused(), tab.zoomed, tab.panes[&pane].seen),
            state.previous_pane_focus.clone(),
        ));
        state.mode = crate::app::Mode::Terminal;
        state.selected = at;
        state.close_selected_workspace();
    })
    .unwrap();
    let place = (Some(at), 1, crate::app::Mode::Navigate);
    assert_eq!(found, vec![(place, (pane, true, false), last); 4]);
    assert_eq!(fake.layout().workspaces.len(), 1);
    a.check();
}

/// The first try closes a pane and moves another one. Meanwhile somebody else gives one a new
/// program and moves the other. Both are still the panes that this process knows.
#[test]
fn a_pane_that_others_change_during_a_change_stays_the_same_pane() {
    let (fake, mut a, b, workspace) = two_with_a_split();
    a.new_workspace("two");
    let names = [format!("{workspace}:p1"), format!("{workspace}:p2")];
    let known = names.clone().map(|name| a.pane(&name));
    let core = fake.clone();
    let (mut once, others) = (Some(b), names.clone());
    fake.on_call(move |call, name| {
        let Some(mut b) = (call == "set" && name == DOCUMENT).then(|| once.take()).flatten() else {
            return;
        };
        b.refresh();
        b.change(|process| {
            let (at, pane) = process.app.parse_pane_id(&others[0]).unwrap();
            process.fill(at, pane, "again").unwrap();
        })
        .unwrap();
        b.call(
            "pane.move",
            json!({"pane_id": others[1], "destination": {"type": "new_workspace"}}),
        );
        assert_eq!(core.layout().workspaces.len(), 3);
    });
    let mut found = Vec::new();
    a.change(|process| {
        found.push(names.clone().map(|name| process.pane(&name)));
        let state = &mut process.app.state;
        state.selected = 0;
        state.close_selected_workspace();
    })
    .unwrap();
    assert_eq!(found, [known, known]);
    assert_eq!(a.pane(&names[1]), known[1]);
    assert_eq!(fake.layout().workspaces.len(), 2);
    a.check();
}
