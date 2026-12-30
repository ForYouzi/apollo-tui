//! Panes that stay while their programs are replaced.

use super::super::layout::DOCUMENT;
use super::super::lease::{give_back, Holder, Owner};
use super::*;

/// A workspace `w1` with two panes, in two processes.
fn two_with_a_split() -> (Arc<Fake>, Process, Process, String) {
    let fake = Fake::new();
    let mut a = Process::new(&fake, "a");
    let mut b = Process::new(&fake, "b");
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
    fake.layout().pane_mut(pane).unwrap().terminal.clone()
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
fn what_follows_a_change_comes_before_the_changes_of_others() {
    let (fake, mut a, _, _) = two_with_a_split();
    let shared = a.shared.clone();
    let core = fake.clone();
    let mut then = 0;
    a.here(|process| {
        shared.change_then(
            process,
            |process| process.app.state.workspaces[0].set_custom_name("new".into()),
            |_, ()| {
                then += 1;
                assert_eq!(core.layout().workspaces[0].name.as_deref(), Some("new"));
                let (lease, _) = core.doc(super::super::sync::LEASE);
                assert_eq!(lease["holder"], "a");
                assert!(lease["expires_ms"].as_u64().unwrap() >= core.now_ms() + 10_000);
            },
        )
    })
    .unwrap();
    assert_eq!(then, 1);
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
