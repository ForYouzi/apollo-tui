//! Several processes on one layout, with a store that has real versions and
//! terminals that are only names. No PTY is involved.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ratatui::layout::Direction;
use serde_json::{json, Value};

use super::apply::{Applied, Channels};
use super::events::LayoutEvent;
use super::layout::{Layout, DOCUMENT};
use super::repair::LiveTerminal;
use super::sync::{ChangeError, Clock, Emit, Host, SetError, Shared, Store};
use crate::app::{App, AppPolicy, AppState};
use crate::layout::PaneId;
use crate::terminal::{TerminalId, TerminalState};
use crate::workspace::{public_pane_id_for_number, Workspace};

mod change;
mod document;
mod lease;
mod repair;

type Hook = Box<dyn FnMut(&str, &str) + Send>;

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
    /// The next write of the layout gets in, but its answer is lost.
    lose_answer: AtomicBool,
}

impl Fake {
    fn new() -> Arc<Self> {
        let fake = Self::default();
        fake.now.store(1_000_000, Ordering::Relaxed);
        fake.random.store(7, Ordering::Relaxed);
        Arc::new(fake)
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
        let version = self.doc(name).1 + 1;
        let mut docs = self.docs.lock().unwrap();
        docs.insert(name.into(), (value, version));
    }

    fn layout(&self) -> Layout {
        Layout::read(self.doc(DOCUMENT).0).unwrap()
    }

    fn run(&self, pane: &str, op: &str) -> TerminalId {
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
                labels: BTreeMap::from([
                    ("tui.pane".into(), pane.into()),
                    ("tui.op".into(), op.into()),
                ]),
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
    fn connection(&self) -> u64 {
        self.connection.load(Ordering::Relaxed)
    }

    fn get(&self, name: &str) -> Result<(Value, u64), String> {
        self.call_hook("get", name);
        Ok(self.doc(name))
    }

    fn set(&self, name: &str, value: Value, version: u64, emit: &[Emit]) -> Result<u64, SetError> {
        self.call_hook("set", name);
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
        Ok(version + 1)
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
        self.fake
            .terminals
            .lock()
            .unwrap()
            .remove(terminal.as_str());
    }
}

impl Process {
    fn new(fake: &Arc<Fake>, holder: &str) -> Self {
        let (_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(
            &crate::config::Config::default(),
            AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let mut process = Self {
            fake: fake.clone(),
            shared: Shared::new(fake.clone(), fake.clone(), holder.into()),
            app,
            counter: 1,
            events_seen: 0,
            hidden: HashSet::new(),
            applied: Vec::new(),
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
        self.shared.start(pane, what, |op| Ok(fake.run(pane, op)))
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
