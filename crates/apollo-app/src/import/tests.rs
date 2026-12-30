//! An import that is cut short at each of its calls to core, with a window open that brings back
//! what the layout names, and a person who works there.

use std::collections::{BTreeMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{json, Value};

use super::make::{imported, Host, Maker};
use super::plan::{plan, NewTerminal, Plan};
use crate::shared::conversation::{held, keeper, Candidate};
use crate::shared::layout::{Layout, DOCUMENT as LAYOUT};
use crate::shared::sync::{Clock, Emit, SetError, Store};

/// What happens at one call of an import.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fault {
    /// The import dies before the call reaches core.
    DiesBefore,
    /// It dies when core has done it.
    DiesAfter,
    /// Core does it, but the answer never comes.
    LosesAnswer,
    /// Core does it, and then starts again with the layout from before its last write.
    Restarts,
    /// Core doesn't do it.
    Fails,
    /// The import sleeps for over a minute, and another one does everything.
    Sleeps,
}

const FAULTS: [Fault; 6] = [
    Fault::DiesBefore,
    Fault::DiesAfter,
    Fault::LosesAnswer,
    Fault::Restarts,
    Fault::Fails,
    Fault::Sleeps,
];

struct Dead;

#[derive(Default)]
struct Terminal {
    /// The import that started it.
    by: String,
    labels: BTreeMap<String, String>,
    runs: bool,
    /// The layout named it once, so a person can have worked there.
    shown: bool,
}

#[derive(Default)]
struct Core {
    now: u64,
    documents: BTreeMap<String, (Value, u64)>,
    /// The layout before its last write.
    backup: (Value, u64),
    terminals: BTreeMap<String, Terminal>,
    next: u64,
    /// The conversations that a window started.
    resumed: Vec<String>,
    /// Programs that an import ended and may not.
    wrong: Vec<String>,
}

#[derive(Clone)]
struct Process {
    core: Arc<Mutex<Core>>,
    me: &'static str,
    /// How many calls come before the fault.
    fault: Arc<Mutex<Option<(usize, Fault)>>>,
    dead: Arc<AtomicBool>,
    /// The old server has ended.
    resumes: bool,
}

impl Process {
    fn new(core: &Arc<Mutex<Core>>, me: &'static str, fault: Option<(usize, Fault)>) -> Self {
        Self::with(core, me, fault, true)
    }

    fn with(
        core: &Arc<Mutex<Core>>,
        me: &'static str,
        fault: Option<(usize, Fault)>,
        resumes: bool,
    ) -> Self {
        Self {
            core: core.clone(),
            me,
            fault: Arc::new(Mutex::new(fault)),
            dead: Arc::default(),
            resumes,
        }
    }

    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|core| core.into_inner())
    }

    fn call<T>(&self, act: impl FnOnce(&Self) -> T) -> Result<T, String> {
        let lost = || Err("no answer".to_owned());
        if self.dead.load(Ordering::Relaxed) {
            return lost();
        }
        let mut fault = self.fault.lock().unwrap();
        let now = match &mut *fault {
            Some((0, now)) => Some(*now),
            Some((before, _)) => {
                *before -= 1;
                None
            }
            None => None,
        };
        if now.is_some() {
            *fault = None;
        }
        drop(fault);
        match now {
            None => Ok(act(self)),
            Some(Fault::DiesBefore) => self.dies(),
            Some(Fault::DiesAfter) => {
                act(self);
                self.dies()
            }
            Some(Fault::LosesAnswer) => {
                act(self);
                lost()
            }
            Some(Fault::Restarts) => {
                act(self);
                let mut core = self.core();
                let backup = core.backup.clone();
                core.documents.insert(LAYOUT.into(), backup);
                lost()
            }
            Some(Fault::Fails) => lost(),
            Some(Fault::Sleeps) => {
                self.core().now += 70_000;
                let other = Self::with(&self.core, "meanwhile", None, self.resumes);
                import(&other).unwrap();
                Ok(act(self))
            }
        }
    }

    fn dies(&self) -> ! {
        self.dead.store(true, Ordering::Relaxed);
        std::panic::panic_any(Dead)
    }

    /// An open window brings back what the layout names, and a person works there.
    fn window(&self) {
        let look = Self::new(&self.core, "window", None);
        let layout = Layout::read(look.get(LAYOUT).unwrap().0).unwrap();
        for terminal in layout.terminals() {
            let mut core = self.core();
            let Some(known) = core.terminals.get_mut(terminal) else {
                core.wrong
                    .push(format!("the layout names {terminal}, which is gone"));
                continue;
            };
            known.shown = true;
            if known.runs {
                continue;
            }
            let own = held(&known.labels, "/work");
            let having = core.terminals.iter().filter_map(|(id, terminal)| {
                let held = held(&terminal.labels, "/work")?;
                // A program that no window started is the shell of an import.
                let counts = !terminal.runs || terminal.shown;
                (counts && Some(&held.key) == own.as_ref().map(|own| &own.key)).then(|| Candidate {
                    terminal: id.clone(),
                    runs: terminal.runs,
                    held,
                })
            });
            let having: Vec<_> = having.collect();
            let keeps = keeper(&having).filter(|keeper| keeper.terminal == *terminal);
            let argv = keeps.and_then(|keeper| keeper.held.argv.clone());
            core.resumed.extend(argv.map(|argv| argv.join(" ")));
            core.terminals.get_mut(terminal).unwrap().runs = true;
        }
    }

    fn ends(&self, terminal: &str) {
        let mut core = self.core();
        let Some(known) = core.terminals.get(terminal) else {
            return;
        };
        if known.runs && (known.shown || known.by != self.me) {
            let why = format!("{} ended {terminal} of {}", self.me, known.by);
            core.wrong.push(why);
        }
    }
}

impl Clock for Process {
    fn now_ms(&self) -> u64 {
        self.core().now
    }

    fn random(&self) -> u64 {
        7
    }

    fn sleep_ms(&self, ms: u64) {
        self.core().now += ms;
    }
}

impl Store for Process {
    fn get(&self, name: &str) -> Result<(Value, u64), String> {
        self.call(|this| {
            let found = this.core().documents.get(name).cloned();
            found.unwrap_or((Value::Null, 0))
        })
    }

    fn set(&self, name: &str, value: Value, version: u64, _: &[Emit]) -> Result<u64, SetError> {
        self.call(|this| {
            let mut core = this.core();
            let before = core.documents.get(name).cloned();
            let before = before.unwrap_or((Value::Null, 0));
            if before.1 != version {
                return Err(SetError::Conflict);
            }
            core.documents.insert(name.into(), (value, version + 1));
            drop(core);
            if name == LAYOUT {
                this.core().backup = before;
                this.window();
            }
            Ok(version + 1)
        })
        .map_err(SetError::Failed)?
    }
}

impl Host for Process {
    fn run(
        &self,
        _: &NewTerminal,
        labels: BTreeMap<&'static str, String>,
    ) -> Result<String, String> {
        self.call(|this| {
            let mut core = this.core();
            core.next += 1;
            let id = format!("t{}", core.next);
            let terminal = Terminal {
                by: this.me.into(),
                labels: labels
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect(),
                runs: true,
                shown: false,
            };
            core.terminals.insert(id.clone(), terminal);
            id
        })
    }

    fn park(&self, terminals: &[&str]) -> Result<(), String> {
        self.call(|this| {
            for terminal in terminals {
                this.ends(terminal);
                this.core().terminals.get_mut(*terminal).unwrap().runs = false;
            }
        })
    }

    fn label(&self, terminal: &str, labels: BTreeMap<&'static str, String>) -> Result<(), String> {
        self.call(|this| {
            let mut core = this.core();
            let known = core.terminals.get_mut(terminal).unwrap();
            known.labels.extend(
                labels
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value)),
            );
            known.labels.retain(|_, value| !value.is_empty());
        })
    }

    fn list(&self) -> Result<Vec<Value>, String> {
        self.call(|this| {
            let core = this.core();
            let records = core.terminals.iter().map(|(id, terminal)| {
                json!({"address": id, "labels": terminal.labels, "waiting": !terminal.runs})
            });
            records.collect()
        })
    }

    fn end(&self, terminal: &str) {
        let _ = self.call(|this| {
            this.ends(terminal);
            this.core().terminals.remove(terminal);
        });
    }
}

const SESSION: &str = "work";

/// A workspace with a split and an agent, one with a shell, and an agent in the background.
fn planned(layout: &Layout) -> Plan {
    let claude =
        |id: &str| json!({"source": "apollo:claude", "agent": "claude", "kind": "id", "value": id});
    let split = json!({"Split": {"direction": "Vertical", "ratio": 0.3,
        "first": {"Pane": 7}, "second": {"Pane": 9}}});
    let saved = json!({
        "version": 3, "active": 0, "selected": 0,
        "workspaces": [{
            "id": "w1", "custom_name": "shop", "identity_cwd": "/work",
            "public_pane_numbers": {"7": 2, "9": 5}, "next_public_pane_number": 8,
            "public_tab_numbers": [3], "next_public_tab_number": 4,
            "tabs": [{"zoomed": false, "root_pane": 7, "layout": split, "panes": {
                "7": {"cwd": "/work", "launch_argv": ["claude"], "agent_session": claude("front"),
                      "unmanaged_alias": {"name": "builder", "owner": "claude"}},
                "9": {"cwd": "/work"}}}]
        }, {
            "id": "w4", "identity_cwd": "/work",
            "tabs": [{"layout": {"Pane": 1}, "zoomed": false, "panes": {"1": {"cwd": "/work"}}}]
        }],
        "detached_agents": [{
            "pane_id": 12, "origin_public_pane_id": "w4:p3", "origin_workspace_id": "w4",
            "detached_at_unix_ms": 77,
            "pane": {"cwd": "/work", "launch_argv": ["claude"], "agent_session": claude("back")}
        }]
    });
    let saved = crate::persist::parse_snapshot(&saved.to_string()).unwrap();
    plan(
        &saved,
        layout,
        &imported(layout, SESSION),
        |_: &Path| true,
        |_, _| None,
    )
}

fn import(process: &Process) -> Result<(), String> {
    let maker = Maker::new(process, SESSION, process.resumes, process.me)?;
    maker.make(planned)?;
    maker.label_panes()
}

/// Runs an import with a fault, a second one with another, and then one that works. Gives which
/// faults came.
fn run(first: (usize, Fault), second: Option<(usize, Fault)>, resumes: bool) -> [bool; 2] {
    let core = Arc::new(Mutex::new(Core::default()));
    core.lock().unwrap().now = 1_000_000;
    // Programs that no import here made: of another machine, of another import, of somebody.
    let others = [
        ("box/t3", Some("work/w1")),
        ("t90", Some("work/w1")),
        ("t91", Some("other/w1")),
        ("t92", None),
    ];
    for (id, label) in others {
        let labels = label.map(|label| ("tui.import".to_owned(), label.to_owned()));
        let other = Terminal {
            by: "somebody".into(),
            labels: labels.into_iter().collect(),
            runs: true,
            shown: false,
        };
        core.lock().unwrap().terminals.insert(id.into(), other);
    }
    let mut came = [false; 2];
    let mut left_by_the_dead = 0;
    for (at, fault) in [Some(first), second].into_iter().enumerate() {
        let Some(fault) = fault else { continue };
        let me = ["first", "second"][at];
        let process = Process::with(&core, me, Some(fault), resumes);
        let result = catch_unwind(AssertUnwindSafe(|| import(&process)));
        came[at] = process.fault.lock().unwrap().is_none();
        if let Err(panic) = &result {
            assert!(panic.is::<Dead>(), "it broke");
        }
        if !came[at] {
            assert_eq!(result.unwrap(), Ok(()));
        } else if result.is_err() {
            left_by_the_dead += 1;
        }
        // Whoever died still has the lease for some time.
        process.core().now += 70_000;
    }
    import(&Process::with(&core, "last", None, resumes)).unwrap();

    let core = core.lock().unwrap();
    assert_eq!(core.wrong, [] as [String; 0]);
    for (id, _) in others {
        assert!(core.terminals[id].runs, "{id} is ended");
    }
    let layout = Layout::read(core.documents[LAYOUT].0.clone()).unwrap();
    let ids: Vec<&str> = layout
        .workspaces
        .iter()
        .map(|space| space.id.as_str())
        .collect();
    assert_eq!((ids, layout.detached.len()), (vec!["w1", "w4"], 1));
    let named = layout.terminals();
    assert_eq!(named.len(), 4);
    let mut resumed = core.resumed.clone();
    resumed.sort();
    let all = ["claude --resume back", "claude --resume front"];
    assert_eq!(resumed, all[..if resumes { 2 } else { 0 }]);
    for (space, _, id, pane) in layout.panes() {
        let labels = &core.terminals[pane.terminal.as_ref().unwrap()].labels;
        assert_eq!(labels["apollo.pane"], id);
        assert!(labels["tui.import"].starts_with("work/"), "{}", space.id);
    }
    let detached = &core.terminals[&layout.detached[0].terminal].labels;
    assert_eq!(detached["apollo.detached"], "1");
    let builder = layout.workspaces[0].tabs[0].panes["w1:p2"]
        .terminal
        .as_deref()
        .unwrap();
    let names = &core.documents["apollo.names"].0;
    assert_eq!(names["dormant"][builder]["name"], "builder");
    let left: HashSet<&str> = core
        .terminals
        .iter()
        .filter(|(id, terminal)| terminal.by != "somebody" && !named.contains(id.as_str()))
        // Core lost the layout after the import was over. A repair gives these a place.
        .filter(|(_, terminal)| !terminal.labels.contains_key("apollo.pane"))
        .map(|(_, terminal)| terminal.by.as_str())
        .collect();
    assert!(left.len() <= left_by_the_dead, "{left:?} left terminals");
    came
}

/// More calls than an import has.
const CALLS: usize = 80;

fn all(cases: impl Fn(&mut dyn FnMut((usize, Fault), Option<(usize, Fault)>) -> [bool; 2])) {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|info| {
        if !info.payload().is::<Dead>() {
            eprintln!("{info}");
        }
    }));
    let (mut count, mut failed) = (0, Vec::new());
    cases(&mut |first, second| {
        count += 1;
        let came = catch_unwind(|| {
            run(first, second, false);
            run(first, second, true)
        });
        came.unwrap_or_else(|_| {
            failed.push(format!("{first:?}, {second:?}"));
            [true, true]
        })
    });
    std::panic::set_hook(hook);
    assert!(count > 100, "{count} cases");
    let some = &failed[..failed.len().min(20)];
    assert!(failed.is_empty(), "{} of {count}: {some:?}", failed.len());
}

#[test]
fn an_import_that_is_cut_short_anywhere_ends_no_program_of_others_and_resumes_agents_once() {
    all(|run| {
        for fault in FAULTS {
            let calls = (0..CALLS).take_while(|at| run((*at, fault), None)[0]);
            assert!(calls.count() < CALLS, "too many calls");
        }
    });
}

#[test]
fn the_same_when_the_next_import_is_cut_short_too() {
    all(|run| {
        for first in [Fault::DiesAfter, Fault::LosesAnswer, Fault::Fails] {
            for second in [Fault::DiesAfter, Fault::LosesAnswer, Fault::Restarts] {
                for at in 0..CALLS {
                    if !run((at, first), None)[0] {
                        break;
                    }
                    for later in 0..CALLS {
                        if !run((at, first), Some((later, second)))[1] {
                            break;
                        }
                    }
                }
            }
        }
    });
}

#[test]
fn a_program_that_a_lost_import_left_is_told() {
    let core = Arc::new(Mutex::new(Core::default()));
    // It dies at the first start of a shell.
    for before in 0.. {
        let first = Process::new(&core, "first", Some((before, Fault::DiesAfter)));
        let _ = catch_unwind(AssertUnwindSafe(|| import(&first)));
        first.core().now += 70_000;
        if core.lock().unwrap().next > 0 {
            break;
        }
    }
    let next = Process::new(&core, "next", None);
    let maker = Maker::new(&next, SESSION, true, next.me).unwrap();
    maker.make(planned).unwrap();
    assert_eq!(maker.left_behind().unwrap(), [("t1".to_owned(), true)]);
    assert!(core.lock().unwrap().terminals["t1"].runs);
}
