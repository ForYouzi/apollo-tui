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
    /// Core does it, and then starts again with the layout from before its last write.
    Restarts,
    /// Core doesn't do it.
    Fails,
    /// This process sleeps for over a minute, and another one settles what is left.
    Sleeps,
    /// The same, and the other one closes a pane: the newest, or the oldest.
    SleepsWhileNewestCloses,
    SleepsWhileOldestCloses,
}

const FAULTS: [Fault; 8] = [
    Fault::DiesBefore,
    Fault::DiesAfter,
    Fault::LosesAnswer,
    Fault::Restarts,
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

const OPERATIONS: [Operation; 10] = [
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
    ("give a program without a place one", |process| {
        let fake = process.fake.clone();
        fake.run("w1:p9", "op-of-nobody");
        fake.sleep_ms(70_000);
        let shared = process.shared.clone();
        process.here(|process| shared.repair(process, |_| Ok(fake.live())))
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

/// Runs one operation with faults, each some calls after the one before. Gives how many came.
fn run(operation: Operation, faults: &[(usize, Fault)]) -> usize {
    let name = operation.0;
    let (fake, mut a, b) = desk();
    let begun = fake.layout();
    let before = names_of(&begun);
    let closes = operation.0.starts_with("close");
    let b = Arc::new(Mutex::new(b));
    let (other, core) = (b.clone(), fake.clone());
    fake.fail_at(faults, move |fault| {
        core.sleep_ms(70_000);
        let mut b = other.lock().unwrap();
        b.refresh();
        b.repair();
        let layout = core.layout();
        let mut panes: Vec<_> = layout.panes().map(|(_, _, id, _)| id.to_owned()).collect();
        panes.sort_by_key(|id| apollo_layout::ids::split_pane_id(id).unwrap().1);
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
                .insert(closed.terminal.clone().unwrap());
            act(&mut b, "pane.close", json!({"pane_id": pane})).unwrap();
        }
    });
    let result = catch_unwind(AssertUnwindSafe(|| (operation.1)(&mut a)));
    let count = faults.len() - fake.clear_faults();
    let came = count == faults.len();
    if !came && faults.len() == 1 {
        assert_ne!(fake.layout(), begun, "{name}: it did nothing");
    }
    let what = format!("{name}, {faults:?}");
    if let Err(panic) = &result {
        assert!(panic.is::<Dead>(), "{what}: it broke");
    }

    // Whoever comes later settles it.
    let mut later = Process::new(&fake);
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
    if faults.len() == 1 && (faults[0].1 == Fault::Sleeps || !came) {
        // Only somebody else worked: everything that was there and not closed is there.
        assert!(result.is_ok(), "{what}");
    }
    let programs = fake.started.lock().unwrap().len();
    assert!(programs <= 7, "{what}: a program was started twice");
    later.check();
    count
}

fn names_of(layout: &Layout) -> HashSet<String> {
    layout.terminals().into_iter().map(str::to_owned).collect()
}

/// Runs cases until the last fault comes too late, and collects what went wrong.
#[derive(Default)]
struct Cases {
    count: usize,
    failed: Vec<String>,
}

impl Cases {
    /// Gives how many faults came.
    fn run(&mut self, operation: Operation, faults: &[(usize, Fault)]) -> usize {
        self.count += 1;
        match catch_unwind(AssertUnwindSafe(|| run(operation, faults))) {
            Ok(came) => came,
            Err(why) => {
                let why = why.downcast_ref::<String>().cloned();
                self.failed
                    .push(why.unwrap_or_else(|| format!("{}, {faults:?}: ?", operation.0)));
                faults.len()
            }
        }
    }

    /// `least` guards against cases that end before anything happened.
    fn all(least: usize, run: impl FnOnce(&mut Self)) {
        let mut cases = Self::default();
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|info| {
            // Processes that die here are no news.
            if !info.payload().is::<Dead>() {
                eprintln!("{info}");
            }
        }));
        run(&mut cases);
        std::panic::set_hook(hook);
        let Self { count, failed } = cases;
        assert!(count > least, "{count} cases");
        assert!(
            failed.is_empty(),
            "{} of {count} cases:\n{}",
            failed.len(),
            failed.join("\n")
        );
    }
}

/// More calls than any operation has.
const CALLS: usize = 60;

#[test]
fn no_program_is_ended_or_lost_wherever_an_operation_is_cut_short() {
    Cases::all(250, |cases| {
        for operation in OPERATIONS {
            for fault in FAULTS {
                let calls = (0..CALLS).take_while(|at| cases.run(operation, &[(*at, fault)]) == 1);
                assert!(calls.count() < CALLS, "{}: too many calls", operation.0);
            }
        }
    });
}

/// A second fault after the first one, at each call that is left.
fn a_second_thing_goes_wrong(first: Fault) {
    let second = [
        Fault::DiesAfter,
        Fault::Restarts,
        Fault::Sleeps,
        Fault::SleepsWhileOldestCloses,
    ];
    Cases::all(150, |cases| {
        for operation in OPERATIONS {
            for two in second {
                'first: for at in 0..CALLS {
                    for later in 0..CALLS {
                        match cases.run(operation, &[(at, first), (later, two)]) {
                            0 => break 'first,
                            1 => break,
                            _ => {}
                        }
                    }
                }
            }
        }
    });
}

/// A child agent that is under its starter again runs on without a pane.
#[test]
fn what_is_sent_back_gets_no_pane_again_wherever_its_client_dies() {
    let mut left_without_place = 0;
    Cases::all(0, |cases| {
        for fault in [Fault::DiesBefore, Fault::DiesAfter, Fault::LosesAnswer] {
            for at in 0..CALLS {
                cases.count += 1;
                let (fake, mut a, _) = desk();
                let layout = fake.layout();
                let pane = layout.panes().find(|(_, _, id, _)| *id == "w1:p2");
                let terminal = pane.unwrap().3.terminal.clone().unwrap();
                fake.fail_at(&[(at, fault)], |_| {});
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    let id = TerminalId::from(terminal.as_str());
                    a.app.state.released.insert(id);
                    act(&mut a, "pane.close", json!({"pane_id": "w1:p2"}))
                }));
                if fake.clear_faults() == 1 {
                    break;
                }
                let has_place = || fake.layout().terminals().contains(terminal.as_str());
                let had_place = has_place();
                left_without_place += usize::from(!had_place);
                let mut later = Process::new(&fake);
                for _ in 0..3 {
                    fake.sleep_ms(70_000);
                    later.refresh();
                    later.repair();
                }
                let what = format!("{fault:?} at call {at}");
                if has_place() != had_place || !fake.alive().contains(&terminal) {
                    cases.failed.push(what);
                }
            }
        }
    });
    assert!(left_without_place > 1);
}

/// Two clients send the same agent back, or one of them does something else meanwhile. The slower
/// one must not give it the labels of a pane that it has no more.
#[test]
fn a_refused_write_gives_back_only_the_labels_that_are_still_right() {
    for (method, params, keeps_labels) in [
        ("pane.close", json!({"pane_id": "w1:p2"}), false),
        ("workspace.rename", json!({"workspace_id": "w1", "label": "new"}), true),
    ] {
        let (fake, mut a, b) = desk();
        let layout = fake.layout();
        let pane = layout.panes().find(|(_, _, id, _)| *id == "w1:p2");
        let terminal = pane.unwrap().3.terminal.clone().unwrap();
        let id = TerminalId::from(terminal.as_str());
        let label = |name: &str| {
            let terminals = fake.terminals.lock().unwrap();
            terminals[&terminal].labels.get(name).cloned()
        };
        assert_eq!(label("apollo.pane").as_deref(), Some("w1:p2"));

        let (other, sent_back) = (Mutex::new(b), id.clone());
        let mut once = true;
        fake.on_call(move |call, name| {
            if (call, name) == ("set", DOCUMENT) && std::mem::take(&mut once) {
                let mut b = other.lock().unwrap();
                b.app.state.released.insert(sent_back.clone());
                act(&mut b, method, params.clone()).unwrap();
            }
        });
        // The first round is refused; the next one finds nothing to do any more.
        let mut rounds = 0;
        a.change(|process| {
            rounds += 1;
            if rounds == 1 {
                process.app.state.released.insert(id.clone());
                let close = json!({"id": "r", "method": "pane.close", "params": {"pane_id": "w1:p2"}});
                let close = serde_json::from_value(close).unwrap();
                process.app.handle_api_request(close);
            }
        })
        .unwrap();
        fake.on_call(|_, _| {});
        assert_eq!(rounds, 2, "{method}");
        assert_eq!(label("apollo.pane").is_some(), keeps_labels, "{method}");
        assert_eq!(label("apollo.sent-back"), None, "{method}");

        let has_place = || fake.layout().terminals().contains(terminal.as_str());
        assert_eq!(has_place(), keeps_labels);
        let mut later = Process::new(&fake);
        fake.sleep_ms(70_000);
        later.refresh();
        later.repair();
        assert_eq!(has_place(), keeps_labels, "{method}");
        assert!(fake.alive().contains(&terminal));
    }
}

// One test for each: together they take minutes on a slow computer.
#[test]
fn no_program_is_ended_or_lost_after_an_answer_was_lost() {
    a_second_thing_goes_wrong(Fault::LosesAnswer);
}

#[test]
fn no_program_is_ended_or_lost_after_core_started_again() {
    a_second_thing_goes_wrong(Fault::Restarts);
}

#[test]
fn no_program_is_ended_or_lost_after_a_call_failed() {
    a_second_thing_goes_wrong(Fault::Fails);
}
