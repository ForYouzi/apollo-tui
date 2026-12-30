//! Several processes on one layout, with a store that has real versions and
//! terminals that are only names. No PTY is involved.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ratatui::layout::Direction;
use serde_json::{json, Value};

use self::crash::{Dead, Fault};
use super::apply::{Applied, Channels};
use super::events::LayoutEvent;
use super::layout::{Extra, Layout, Split, Spot, DOCUMENT};
use super::repair::LiveTerminal;
use super::sync::{ChangeError, Clock, Emit, Host, SetError, Shared, Store, Written};
use crate::app::{App, AppPolicy, AppState};
use crate::layout::PaneId;
use crate::terminal::{TerminalId, TerminalState};
use crate::workspace::{public_pane_id_for_number, Workspace};

mod change;
mod crash;
mod document;
mod hold;
mod hooks;
mod lease;
mod repair;

type Hook = Box<dyn FnMut(&str, &str) + Send>;

/// A fault at one of the calls that follow.
struct Plan {
    /// The faults that are still to come, each with how many calls come before it.
    faults: Vec<(usize, Fault)>,
    /// What another process does while this one sleeps.
    meanwhile: Box<dyn FnMut(Fault) + Send>,
}

/// Core as far as the layout needs it: documents and terminals.
#[derive(Default)]
struct Fake {
    now: AtomicU64,
    random: AtomicU64,
    docs: Mutex<HashMap<String, (Value, u64)>>,
    terminals: Mutex<BTreeMap<String, LiveTerminal>>,
    next_terminal: AtomicU64,
    /// Every pane id that a program was started with.
    started: Mutex<Vec<String>>,
    emitted: Mutex<Vec<Emit>>,
    /// What happened, in order: writes of the layout, starts and kills.
    log: Mutex<Vec<String>>,
    /// Runs before each call, and stands for what others do meanwhile.
    hook: Mutex<Option<Hook>>,
    connection: AtomicU64,
    /// The layout before its last write, which core takes when its file broke.
    backup: Mutex<Option<(Value, u64)>>,
    /// The next write of the layout gets in, but its answer is lost.
    lose_answer: AtomicBool,
    /// A write that goes out with a start is done after it.
    late: AtomicBool,
    plan: Mutex<Option<Plan>>,
    /// Terminals that were ended while the layout gave them a place.
    wrong_kills: Mutex<Vec<String>>,
    /// Terminals that were being closed when core lost that write. They still have to end.
    closed_before_restart: Mutex<HashSet<String>>,
    /// Terminals of which nobody told that they are gone.
    unsure: Mutex<HashSet<String>>,
    /// Terminals that a person closed.
    wanted_gone: Mutex<HashSet<String>>,
}

impl Fake {
    fn new() -> Arc<Self> {
        let fake = Self::default();
        fake.now.store(1_000_000, Ordering::Relaxed);
        fake.random.store(7, Ordering::Relaxed);
        Arc::new(fake)
    }

    fn fail_at(&self, faults: &[(usize, Fault)], meanwhile: impl FnMut(Fault) + Send + 'static) {
        *self.plan.lock().unwrap() = Some(Plan {
            faults: faults.to_vec(),
            meanwhile: Box::new(meanwhile),
        });
    }

    /// How many of the faults didn't come.
    fn clear_faults(&self) -> usize {
        let plan = self.plan.lock().unwrap().take();
        plan.map_or(0, |plan| plan.faults.len())
    }

    /// Core starts again, from the layout before the last write. The terminals live on.
    fn restart(&self) {
        let closing = self.layout().closing.into_keys();
        self.closed_before_restart.lock().unwrap().extend(closing);
        let mut docs = self.docs.lock().unwrap();
        if let Some(backup) = self.backup.lock().unwrap().take() {
            docs.insert(DOCUMENT.into(), backup);
        }
        self.connection.fetch_add(1, Ordering::Relaxed);
    }

    /// One call to core starts. Gives the fault that the call has to show.
    fn step(&self) -> Option<Fault> {
        let mut plan = self.plan.lock().unwrap().take()?;
        let Some((after, fault)) = plan.faults.first_mut() else {
            *self.plan.lock().unwrap() = Some(plan);
            return None;
        };
        if *after > 0 {
            *after -= 1;
            *self.plan.lock().unwrap() = Some(plan);
            return None;
        }
        let fault = *fault;
        plan.faults.remove(0);
        let result = match fault {
            Fault::DiesBefore => {
                *self.plan.lock().unwrap() = Some(plan);
                std::panic::panic_any(Dead)
            }
            Fault::DiesAfter | Fault::LosesAnswer | Fault::Restarts | Fault::Fails => Some(fault),
            Fault::Sleeps | Fault::SleepsWhileNewestCloses | Fault::SleepsWhileOldestCloses => {
                (plan.meanwhile)(fault);
                None
            }
        };
        *self.plan.lock().unwrap() = Some(plan);
        result
    }

    fn wrong_kills(&self) -> Vec<String> {
        self.wrong_kills.lock().unwrap().clone()
    }

    fn on_call(&self, hook: impl FnMut(&str, &str) + Send + 'static) {
        *self.hook.lock().unwrap() = Some(Box::new(hook));
    }

    fn call_hook(&self, call: &str, name: &str) {
        // Out of its place while it runs, so that its own calls are plain.
        let hook = self.hook.lock().unwrap().take();
        if let Some(mut hook) = hook {
            hook(call, name);
            let mut place = self.hook.lock().unwrap();
            if place.is_none() {
                *place = Some(hook);
            }
        }
    }

    fn doc(&self, name: &str) -> (Value, u64) {
        let docs = self.docs.lock().unwrap();
        docs.get(name).cloned().unwrap_or((Value::Null, 0))
    }

    fn put(&self, name: &str, value: Value) {
        let before = self.doc(name);
        let version = before.1 + 1;
        if name == DOCUMENT {
            *self.backup.lock().unwrap() = Some(before);
        }
        let mut docs = self.docs.lock().unwrap();
        docs.insert(name.into(), (value, version));
    }

    fn layout(&self) -> Layout {
        Layout::read(self.doc(DOCUMENT).0).unwrap()
    }

    fn run(&self, pane: &str, op: &str) -> TerminalId {
        self.run_with(BTreeMap::from([
            ("apollo.pane".into(), pane.into()),
            ("apollo.op".into(), op.into()),
        ]))
    }

    fn run_with(&self, labels: BTreeMap<String, String>) -> TerminalId {
        let pane = &labels["apollo.pane"].clone();
        let id = format!(
            "t{}",
            self.next_terminal.fetch_add(1, Ordering::Relaxed) + 1
        );
        self.log.lock().unwrap().push(format!("run {pane}"));
        self.started.lock().unwrap().push(pane.into());
        self.terminals.lock().unwrap().insert(
            id.clone(),
            LiveTerminal {
                id: id.clone(),
                created_ms: self.now_ms(),
                cwd: "/src".into(),
                labels,
            },
        );
        TerminalId::from(id.as_str())
    }

    fn alive(&self) -> HashSet<String> {
        self.terminals.lock().unwrap().keys().cloned().collect()
    }

    fn live(&self) -> Vec<LiveTerminal> {
        self.terminals.lock().unwrap().values().cloned().collect()
    }

    fn log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.lock().unwrap())
    }
}

impl Store for Fake {
    fn read(&self, name: &str) -> Result<(Value, u64, u64), String> {
        let (value, version) = self.get(name)?;
        Ok((value, version, self.connection.load(Ordering::Relaxed)))
    }

    fn get(&self, name: &str) -> Result<(Value, u64), String> {
        self.call_hook("get", name);
        match self.step() {
            None => Ok(self.doc(name)),
            Some(Fault::DiesAfter) => std::panic::panic_any(Dead),
            Some(fault) => {
                if fault == Fault::Restarts {
                    self.restart();
                }
                Err("no answer".into())
            }
        }
    }

    fn set(&self, name: &str, value: Value, version: u64, emit: &[Emit]) -> Result<u64, SetError> {
        self.call_hook("set", name);
        let fault = self.step();
        if fault == Some(Fault::Fails) {
            return Err(SetError::Failed("it failed".into()));
        }
        if self.doc(name).1 != version {
            return Err(SetError::Conflict);
        }
        if name == DOCUMENT {
            let layout = Layout::read(value.clone()).unwrap();
            assert_eq!(
                serde_json::to_value(&layout).unwrap(),
                value,
                "a written layout must fit together"
            );
            self.log.lock().unwrap().push(format!(
                "write pending={} closing={}",
                layout.pending.len(),
                layout.closing.len()
            ));
        }
        self.put(name, value);
        self.emitted.lock().unwrap().extend_from_slice(emit);
        if name == DOCUMENT && self.lose_answer.swap(false, Ordering::Relaxed) {
            return Err(SetError::Failed("no answer".into()));
        }
        match fault {
            None => Ok(version + 1),
            Some(Fault::DiesAfter) => std::panic::panic_any(Dead),
            Some(fault) => {
                if fault == Fault::Restarts {
                    self.restart();
                }
                Err(SetError::Failed("no answer".into()))
            }
        }
    }
}

/// The documents as one process sees them: like the real one, it writes nothing with a version
/// that it read on another connection.
#[derive(Clone)]
struct Client {
    fake: Arc<Fake>,
    read: Arc<Mutex<HashMap<String, u64>>>,
}

impl Store for Client {
    fn read(&self, name: &str) -> Result<(Value, u64, u64), String> {
        let answer = self.fake.read(name)?;
        self.read.lock().unwrap().insert(name.into(), answer.2);
        Ok(answer)
    }

    fn get(&self, name: &str) -> Result<(Value, u64), String> {
        self.read(name).map(|(value, version, _)| (value, version))
    }

    fn set(&self, name: &str, value: Value, version: u64, emit: &[Emit]) -> Result<u64, SetError> {
        let read = self.read.lock().unwrap().get(name).copied();
        if read.is_some_and(|read| read != self.fake.connection.load(Ordering::Relaxed)) {
            return Err(SetError::Conflict);
        }
        self.fake.set(name, value, version, emit)
    }

    fn begin_set(&self, name: &str, value: Value, version: u64) -> Written {
        let (client, name) = (self.clone(), name.to_owned());
        let late = self.fake.late.load(Ordering::Relaxed);
        let mut set = Some(move || client.set(&name, value, version, &[]));
        // Core does two calls side by side: the start can come first.
        let written = (!late).then(|| set.take().unwrap()());
        Box::new(move || written.unwrap_or_else(|| set.unwrap()()))
    }
}

impl Clock for Fake {
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::Relaxed)
    }

    fn random(&self) -> u64 {
        // xorshift: the same run every time.
        let mut x = self.random.load(Ordering::Relaxed);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.random.store(x, Ordering::Relaxed);
        x
    }

    fn sleep_ms(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::Relaxed);
    }
}

/// One apollo process.
struct Process {
    fake: Arc<Fake>,
    shared: Shared,
    app: App,
    /// The workspace counter, which is a static of the real process.
    counter: u64,
    events_seen: u64,
    hidden: HashSet<PaneId>,
    applied: Vec<Applied>,
    /// What `take_back_emits` was told.
    taken_back: Vec<bool>,
}

impl Host for Process {
    fn state(&mut self) -> &mut AppState {
        &mut self.app.state
    }

    fn channels(&self) -> Channels {
        Channels {
            events: self.app.event_tx.clone(),
            render_notify: self.app.render_notify.clone(),
            render_dirty: self.app.render_dirty.clone(),
        }
    }

    fn hidden_panes(&self) -> HashSet<PaneId> {
        self.hidden.clone()
    }

    fn applied(&mut self, applied: Applied) {
        self.applied.push(applied);
    }

    fn publish(&mut self, events: &[LayoutEvent]) {
        self.app.emit_layout_events(events);
    }

    fn take_emits(&mut self) -> Vec<Emit> {
        let events = self.app.event_hub.events_after(self.events_seen);
        self.events_seen = self.app.event_hub.current_sequence();
        events
            .into_iter()
            .map(|(_, event)| Emit {
                topic: format!("tui.{}", serde_json::to_value(event.event).unwrap()),
                data: serde_json::to_value(event.data).unwrap(),
            })
            .collect()
    }

    fn take_back_emits(&mut self, surely: bool) {
        self.taken_back.push(surely);
        self.take_emits();
    }

    fn written(&mut self, before: &Layout, after: &Layout) {
        let mut terminals = self.fake.terminals.lock().unwrap();
        for (terminal, labels) in super::repair::label_changes(before, after) {
            let Some(terminal) = terminals.get_mut(terminal.as_str()) else {
                continue;
            };
            for (name, value) in labels {
                match value {
                    Some(value) => terminal.labels.insert(name.into(), value),
                    None => terminal.labels.remove(name),
                };
            }
        }
    }

    fn kill(&mut self, terminal: &TerminalId) {
        self.fake
            .log
            .lock()
            .unwrap()
            .push(format!("kill {terminal}"));
        let closed = self.fake.closed_before_restart.lock().unwrap();
        let has_place = self.fake.layout().terminals().contains(terminal.as_str());
        if has_place && !closed.contains(terminal.as_str()) {
            let wrong = &self.fake.wrong_kills;
            wrong.lock().unwrap().push(terminal.to_string());
        }
        drop(closed);
        let fault = self.fake.step();
        if fault.is_some() {
            let unsure = &self.fake.unsure;
            unsure.lock().unwrap().insert(terminal.to_string());
        }
        if fault == Some(Fault::Fails) {
            return;
        }
        self.fake
            .terminals
            .lock()
            .unwrap()
            .remove(terminal.as_str());
        match fault {
            Some(Fault::DiesAfter) => std::panic::panic_any(Dead),
            Some(Fault::Restarts) => self.fake.restart(),
            _ => {}
        }
    }

    fn gone(&mut self, killed: Vec<TerminalId>) -> Vec<TerminalId> {
        let unsure = self.fake.unsure.lock().unwrap();
        killed
            .into_iter()
            .filter(|terminal| !unsure.contains(terminal.as_str()))
            .collect()
    }
}

impl Process {
    fn new(fake: &Arc<Fake>) -> Self {
        let (_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(
            &crate::config::Config::default(),
            AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let store = Client {
            fake: fake.clone(),
            read: Arc::default(),
        };
        let mut process = Self {
            fake: fake.clone(),
            shared: Shared::new(Arc::new(store), fake.clone()),
            app,
            counter: 1,
            events_seen: 0,
            hidden: HashSet::new(),
            applied: Vec::new(),
            taken_back: Vec::new(),
        };
        process.refresh();
        process
    }

    /// Run with this process' own workspace counter.
    fn here<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R {
        let other = crate::workspace::swap_workspace_counter_for_test(self.counter);
        let result = run(self);
        self.counter = crate::workspace::swap_workspace_counter_for_test(other);
        result
    }

    fn refresh(&mut self) -> Applied {
        let shared = self.shared.clone();
        self.here(|process| shared.refresh(process)).unwrap()
    }

    fn change<R>(&mut self, intent: impl FnMut(&mut Self) -> R) -> Result<R, ChangeError> {
        let shared = self.shared.clone();
        self.here(|process| shared.change(process, intent))
    }

    fn repair(&mut self) {
        let shared = self.shared.clone();
        let fake = self.fake.clone();
        self.here(|process| shared.repair(process, |_| Ok(fake.live())))
            .unwrap();
    }

    /// Today's API, as one change of the layout.
    fn call(&mut self, method: &str, params: Value) -> Value {
        let request = json!({"id": "r", "method": method, "params": params});
        let answer = self
            .change(|process| {
                let request = serde_json::from_value(request.clone()).unwrap();
                process.app.handle_api_request(request)
            })
            .unwrap();
        let answer: Value = serde_json::from_str(&answer).unwrap();
        assert!(answer.get("error").is_none(), "{method}: {answer}");
        answer["result"].clone()
    }

    fn start(&mut self, pane: &str, what: &str) -> io::Result<TerminalId> {
        let fake = self.fake.clone();
        let late = fake.late.load(Ordering::Relaxed);
        self.shared.comes(|coming| coming.is_shell = late);
        self.shared.start(pane, what, None, |labels| match fake.step() {
            None => Ok(fake.run_with(labels)),
            Some(Fault::Fails) => Err(io::Error::other("no such program")),
            Some(fault) => {
                fake.run_with(labels);
                match fault {
                    Fault::DiesAfter => std::panic::panic_any(Dead),
                    Fault::Restarts => fake.restart(),
                    _ => {}
                }
                Err(crate::core::CoreError::unanswered("terminal.run").into())
            }
        })
    }

    /// Give a new pane its program, as the code that spawns one does.
    fn fill(&mut self, ws_idx: usize, pane: PaneId, what: &str) -> io::Result<()> {
        let workspace = &self.app.state.workspaces[ws_idx];
        let number = workspace.public_pane_number(pane).unwrap();
        let name = public_pane_id_for_number(&workspace.id, number);
        let terminal = self.start(&name, what)?;
        let workspace = &mut self.app.state.workspaces[ws_idx];
        workspace.pane_state_mut(pane).unwrap().attached_terminal_id = terminal.clone();
        self.app.state.terminals.insert(
            terminal.clone(),
            TerminalState::new(terminal, "/src".into()),
        );
        Ok(())
    }

    fn new_workspace(&mut self, name: &str) -> String {
        self.change(|process| {
            let mut workspace = Workspace::test_new(name);
            workspace.identity_cwd = "/src".into();
            let (id, pane) = (workspace.id.clone(), workspace.tabs[0].root_pane);
            process.app.state.workspaces.push(workspace);
            let at = process.app.state.workspaces.len() - 1;
            if process.fill(at, pane, name).is_err() {
                process.app.state.workspaces.pop();
                return String::new();
            }
            if process.app.state.active.is_none() {
                process.app.state.switch_workspace(at);
            }
            id
        })
        .unwrap()
    }

    fn at(&self, workspace: &str) -> usize {
        self.app.parse_workspace_id(workspace).unwrap()
    }

    fn new_tab(&mut self, workspace: &str, name: &str) {
        self.change(|process| {
            let at = process.at(workspace);
            let tab = process.app.state.workspaces[at].test_add_tab(Some(name));
            let pane = process.app.state.workspaces[at].tabs[tab].root_pane;
            if process.fill(at, pane, name).is_err() {
                process.app.state.workspaces[at].close_tab(tab);
            }
        })
        .unwrap();
    }

    /// Split the focused pane of the active tab. The new pane gets a label.
    fn split(&mut self, workspace: &str, direction: Direction, label: &str) {
        self.change(|process| {
            let at = process.at(workspace);
            let pane = process.app.state.workspaces[at].test_split(direction);
            if process.fill(at, pane, label).is_err() {
                process.app.state.workspaces[at].close_pane(pane);
                return;
            }
            let terminal = process.app.state.workspaces[at].terminal_id(pane).cloned();
            let terminals = &mut process.app.state.terminals;
            terminals
                .get_mut(&terminal.unwrap())
                .unwrap()
                .set_manual_label(label.into());
        })
        .unwrap();
    }

    fn check(&mut self) {
        self.app.state.assert_invariants_for_test();
        let (layout, _) = self.shared.layout();
        let now = self.fake.now_ms();
        let captured = super::capture::capture(&self.app.state, &layout, &self.hidden, now);
        assert_eq!(captured, layout);
    }

    /// The focused pane of the active tab of a workspace.
    fn focus(&self, workspace: &str) -> String {
        let workspace = &self.app.state.workspaces[self.at(workspace)];
        let pane = workspace.focused_pane_id().unwrap();
        public_pane_id_for_number(&workspace.id, workspace.public_pane_number(pane).unwrap())
    }

    fn pane(&self, id: &str) -> PaneId {
        self.app.parse_pane_id(id).unwrap().1
    }
}
