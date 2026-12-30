//! Every way in which an operation can be cut short: at each of its calls to core this process
//! dies, or an answer is lost, or another process works. A program that a person has must
//! never be ended by that, and none may run without a place in the layout.

use std::panic::{catch_unwind, AssertUnwindSafe};

use super::*;

/// What happens at one call of an operation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Fault {
    /// This process dies before the call reaches core.
    DiesBefore,
    /// It dies when core has done it.
    DiesAfter,
    /// Core does it, but the answer never comes.
    LosesAnswer,
    /// Core doesn't do it.
    Fails,
    /// This process sleeps for over a minute, and another one settles what is left.
    Sleeps,
    /// The same, and the other one closes a pane: the newest, or the oldest.
    SleepsWhileNewestCloses,
    SleepsWhileOldestCloses,
}

const FAULTS: [Fault; 7] = [
    Fault::DiesBefore,
    Fault::DiesAfter,
    Fault::LosesAnswer,
    Fault::Fails,
    Fault::Sleeps,
    Fault::SleepsWhileNewestCloses,
    Fault::SleepsWhileOldestCloses,
];

/// The panic of a process that dies.
pub(super) struct Dead;

/// Something a person does to panes.
type Operation = (&'static str, fn(&mut Process) -> Result<(), ChangeError>);

fn act(process: &mut Process, method: &str, params: Value) -> Result<(), ChangeError> {
    let request = json!({"id": "r", "method": method, "params": params});
    process.change(|process| {
        let request = serde_json::from_value(request.clone()).unwrap();
        process.app.handle_api_request(request);
    })
}

fn opens(
    process: &mut Process,
    how: fn(&mut Process) -> PaneId,
    what: &str,
) -> Result<(), ChangeError> {
    process.change(|process| {
        let pane = how(process);
        if process.fill(0, pane, what).is_err() {
            process.app.state.workspaces[0].close_pane(pane);
        }
    })
}

const OPERATIONS: [Operation; 9] = [
    ("split", |process| {
        opens(
            process,
            |p| p.app.state.workspaces[0].test_split(Direction::Vertical),
            "new",
        )
    }),
    ("new tab", |process| {
        opens(
            process,
            |p| {
                let tab = p.app.state.workspaces[0].test_add_tab(Some("new"));
                p.app.state.workspaces[0].tabs[tab].root_pane
            },
            "new",
        )
    }),
    (
        "a template whose second program does not start",
        |process| {
            process.change(|process| {
                let first = process.app.state.workspaces[0].test_split(Direction::Vertical);
                let _ = process.fill(0, first, "first");
                process.app.state.workspaces[0].close_pane(first);
            })
        },
    ),
    ("close a pane", |process| {
        act(process, "pane.close", json!({"pane_id": "w1:p2"}))
    }),
    ("close a tab", |process| {
        act(process, "tab.close", json!({"tab_id": "w1:t2"}))
    }),
    ("close a workspace", |process| {
        act(process, "workspace.close", json!({"workspace_id": "w1"}))
    }),
    ("move a pane", |process| {
        act(
            process,
            "pane.move",
            json!({"pane_id": "w1:p2", "destination": {"type": "new_workspace"}}),
        )
    }),
    ("detach an agent", |process| {
        act(process, "agent.detach", json!({"target": "bot"}))
    }),
    ("take an agent back", |process| {
        act(process, "agent.reattach", json!({"target": "sleeper"}))
    }),
];

/// One workspace: two panes, the second with an agent, and a tab. And a detached agent.
fn desk() -> (Arc<Fake>, Process, Process) {
    let (fake, mut a, mut b) = super::change::two();
    let workspace = a.new_workspace("one");
    assert_eq!(workspace, "w1");
    a.split(&workspace, Direction::Horizontal, "two");
    super::change::name_agent(&mut a, "w1:p2", "bot");
    a.new_tab(&workspace, "three");
    a.split(&workspace, Direction::Horizontal, "four");
    super::change::name_agent(&mut a, "w1:p4", "sleeper");
    a.call("agent.detach", json!({"target": "sleeper"}));
    b.refresh();
    (fake, a, b)
}

/// Runs one operation with a fault at its call `at`. Gives whether that call came.
fn run(name: &str, operation: Operation, fault: Fault, at: usize) -> bool {
    let (fake, mut a, b) = desk();
    let begun = fake.layout();
    let before = names_of(&begun);
    let closes = operation.0.starts_with("close");
    let b = Arc::new(Mutex::new(b));
    let (other, core) = (b.clone(), fake.clone());
    fake.fail_at(at, fault, move || {
        core.sleep_ms(70_000);
        let mut b = other.lock().unwrap();
        b.refresh();
        b.repair();
        let layout = core.layout();
        let mut panes: Vec<_> = layout.panes().map(|(_, _, id, _)| id.to_owned()).collect();
        panes.sort_by_key(|id| super::super::layout::split_pane_id(id).unwrap().1);
        let pane = match fault {
            Fault::SleepsWhileNewestCloses => panes.pop(),
            Fault::SleepsWhileOldestCloses => panes.into_iter().next(),
            _ => None,
        };
        if let Some(pane) = pane {
            let closed = layout.panes().find(|(_, _, id, _)| *id == pane).unwrap().3;
            core.wanted_gone
                .lock()
                .unwrap()
                .insert(closed.terminal.clone());
            act(&mut b, "pane.close", json!({"pane_id": pane})).unwrap();
        }
    });
    let result = catch_unwind(AssertUnwindSafe(|| (operation.1)(&mut a)));
    let came = fake.clear_fault();
    if !came {
        assert_ne!(fake.layout(), begun, "{name}: it did nothing");
    }
    let what = format!("{name}, {fault:?} at call {at}");
    if let Err(panic) = &result {
        assert!(panic.is::<Dead>(), "{what}: it broke");
    }

    // Whoever comes later settles it.
    let mut later = Process::new(&fake, "later");
    for _ in 0..3 {
        fake.sleep_ms(70_000);
        later.refresh();
        later.repair();
    }
    let layout = fake.layout();
    let named = names_of(&layout);
    assert_eq!(
        fake.wrong_kills(),
        [] as [String; 0],
        "{what}: a program with a place was ended"
    );
    assert_eq!(named, fake.alive(), "{what}: programs and places differ");
    assert!(
        layout.pending.is_empty() && layout.closing.is_empty(),
        "{what}: not settled"
    );
    let gone = fake.wanted_gone.lock().unwrap().clone();
    if !closes {
        for terminal in before.difference(&gone) {
            assert!(named.contains(terminal), "{what}: {terminal} is lost");
        }
    }
    if fault == Fault::Sleeps || !came {
        // Only somebody else worked: everything that was there and not closed is there.
        assert!(result.is_ok(), "{what}");
    }
    let programs = fake.started.lock().unwrap().len();
    assert!(programs <= 6, "{what}: a program was started twice");
    later.check();
    came
}

fn names_of(layout: &Layout) -> HashSet<String> {
    layout.terminals().into_iter().map(str::to_owned).collect()
}

#[test]
fn no_program_is_ended_or_lost_wherever_an_operation_is_cut_short() {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|info| {
        if !info.payload().is::<Dead>() {
            eprintln!("{info}");
        }
    }));
    let mut cases = 0;
    let mut failed = Vec::new();
    for operation in OPERATIONS {
        for fault in FAULTS {
            let mut at = 0;
            loop {
                let ran = catch_unwind(AssertUnwindSafe(|| run(operation.0, operation, fault, at)));
                cases += 1;
                match ran {
                    Ok(true) => at += 1,
                    Ok(false) => break,
                    Err(why) => {
                        let why = why
                            .downcast_ref::<String>()
                            .cloned()
                            .unwrap_or_else(|| "?".into());
                        failed.push(why);
                        at += 1;
                    }
                }
                assert!(at < 60, "{}: too many calls", operation.0);
            }
        }
    }
    std::panic::set_hook(hook);
    assert!(cases > 300, "{cases} cases");
    assert!(
        failed.is_empty(),
        "{} of {cases} cases:\n{}",
        failed.len(),
        failed.join("\n")
    );
}
