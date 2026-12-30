//! This process as one of several on the same core: it follows the shared layout, and changes it
//! only as `shared::sync` allows.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::agent_watch::AgentWatch;
use super::followed_agents::Agents;
use super::followed_seen::Seen;
use super::windows::{Windows, ASK_TOPIC, REPLY_TOPIC};
use super::App;
use crate::api::schema::{EventEnvelope, Method};
use crate::app::state::AppState;
use crate::core::sessions::STOP_TOPIC;
use crate::core::{Core, Viewer};
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::layout::PaneId;
use crate::shared::agents;
use crate::shared::apply::{Applied, Channels};
use crate::shared::events::LayoutEvent;
use crate::shared::layout::{Layout, DOCUMENT};
use crate::shared::given_names;
use crate::shared::lease;
use crate::shared::metadata;
use crate::shared::names;
use crate::shared::records;
use crate::shared::repair::{label_changes, LiveTerminal};
use crate::shared::sync::{ChangeError, Clock, Emit, Host, SetError, Shared, Store, SystemClock};
use crate::terminal::TerminalId;

/// The topic with an event for the subscribers of every process: `{from, event}`.
const EVENT_TOPIC: &str = "tui.event";
/// The settings file changed.
pub(crate) const CONFIG_TOPIC: &str = "tui.config";
/// A message that somebody wants on every screen.
pub(crate) const NOTIFY_TOPIC: &str = "tui.notify";
/// The rules that find agents on a screen changed.
pub(crate) const MANIFESTS_TOPIC: &str = "tui.manifests";

pub(crate) struct OnCore {
    core: Arc<Core>,
    shared: Shared,
    /// Names this process.
    me: String,
    /// The state changed since it was last compared with the layout.
    changed: bool,
    /// Events that nobody has heard yet.
    outbox: Vec<EventEnvelope>,
    /// Events of the change that is going on. They count once it is written.
    staged: Vec<EventEnvelope>,
    windows: Windows,
    pub(super) agents: Agents,
    pub(super) watch: AgentWatch,
    pub(super) seen: Seen,
    store: Arc<dyn Store>,
    /// What happens now is told by every process itself.
    only_here: bool,
    /// When the helper brings the layout and the terminals together again.
    repair_at: Instant,
}

/// How often the helper looks for what others left unfinished.
const REPAIR_EVERY: Duration = Duration::from_secs(30);

struct Documents(Arc<Core>);

impl Store for Documents {
    fn get(&self, name: &str) -> Result<(Value, u64), String> {
        let mut answer = self
            .0
            .call("doc.get", json!({"name": name}))
            .map_err(|error| error.to_string())?;
        let version = answer["version"].as_u64().unwrap_or(0);
        Ok((answer["value"].take(), version))
    }

    fn set(&self, name: &str, value: Value, version: u64, emit: &[Emit]) -> Result<u64, SetError> {
        let emit: Vec<_> = emit
            .iter()
            .map(|emit| json!({"topic": emit.topic, "data": emit.data}))
            .collect();
        let params = json!({
            "name": name,
            "value": value,
            "version": version,
            "emit": emit,
            "ephemeral": names::is_ephemeral(name),
        });
        match self.0.call("doc.set", params) {
            Ok(answer) => Ok(answer["version"].as_u64().unwrap_or(version + 1)),
            Err(error) if error.kind == "conflict" => Err(SetError::Conflict),
            Err(error) => Err(SetError::Failed(error.to_string())),
        }
    }
}

/// Turns what core tells into events of the main loop.
struct News(tokio::sync::mpsc::Sender<AppEvent>);

impl News {
    fn tell(&self, news: CoreNews) {
        let _ = self.0.blocking_send(AppEvent::Core(news));
    }
}

impl Viewer for News {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        // Several events can come at once, one in each line.
        for line in bytes.split(|byte| *byte == b'\n') {
            let Ok(mut message) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            if message["method"] == "missed" {
                self.tell(CoreNews::Missed);
                continue;
            }
            let event = message["params"].take();
            match event["type"].as_str() {
                Some("doc") if event["data"]["name"] == DOCUMENT => self.tell(CoreNews::Layout),
                Some("doc") => {
                    if let Some(name) = event["data"]["name"].as_str() {
                        self.tell(CoreNews::Document(name.to_owned()));
                    }
                }
                Some("topic") if event["data"]["topic"] == EVENT_TOPIC => {
                    self.tell(CoreNews::Event(Box::new(event["data"]["data"].clone())));
                }
                Some("topic") if event["data"]["topic"] == ASK_TOPIC => {
                    self.tell(CoreNews::Ask(Box::new(event["data"]["data"].clone())));
                }
                Some("topic") if event["data"]["topic"] == REPLY_TOPIC => {
                    self.tell(CoreNews::Reply(Box::new(event["data"]["data"].clone())));
                }
                Some("topic") => {
                    let topic = event["data"]["topic"].as_str().unwrap_or_default();
                    let data = Box::new(event["data"]["data"].clone());
                    self.tell(CoreNews::Told(topic.to_owned(), data));
                }
                _ => {}
            }
        }
        Vec::new()
    }

    fn reopened(&mut self, _answer: &Value) {
        self.tell(CoreNews::Missed);
    }
}

/// The events of core's terminals that this process follows.
struct TerminalNews(News);

impl Viewer for TerminalNews {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        for line in bytes.split(|byte| *byte == b'\n') {
            let Ok(mut message) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let mut event = message["params"].take();
            if message["method"] == "missed" {
                self.0
                    .tell(CoreNews::Terminals(Box::new(event["terminals"].take())));
                continue;
            }
            let Some(terminal) = records::address(&event["terminal"]) else {
                continue;
            };
            let kind = event["type"].as_str().unwrap_or_default().to_owned();
            self.0.tell(CoreNews::Terminal(
                terminal,
                kind,
                Box::new(event["data"].take()),
            ));
        }
        Vec::new()
    }

    fn reopened(&mut self, answer: &Value) {
        self.0
            .tell(CoreNews::Terminals(Box::new(answer["terminals"].clone())));
    }
}

/// Requests that change workspaces, tabs, panes or detached agents.
fn changes_layout(method: &Method) -> bool {
    matches!(
        method.operation().name,
        "command.invoke"
            | "workspace.create"
            | "workspace.rename"
            | "workspace.move"
            | "workspace.move_block"
            | "workspace.close"
            | "worktree.open"
            | "tab.create"
            | "tab.rename"
            | "tab.move"
            | "tab.close"
            | "tab.detach_close"
            | "layout.apply"
            | "layout.set_split_ratio"
            | "agent.start"
            | "agent.detach"
            | "agent.reattach"
            | "agent.stop"
            | "pane.split"
            | "pane.swap"
            | "pane.move"
            | "pane.resize"
            | "pane.edit_scrollback"
            | "pane.rename"
            | "pane.close"
            | "plugin.action.invoke"
            | "plugin.pane.open"
            | "plugin.pane.close"
    )
}

impl App {
    /// Takes over the layout of core, and follows it from now on.
    pub(crate) fn join_core(&mut self, core: &Arc<Core>) -> std::io::Result<()> {
        let status = core.call("server.status", json!({}))?;
        let why = status["documents_why"].as_str().unwrap_or_default();
        let told = match status["documents"].as_str() {
            Some("unreadable") => {
                return Err(std::io::Error::other(format!(
                    "apollo-core can't read its saved layout: {why}"
                )));
            }
            Some("recovered") => Some(format!(
                "the saved layout was damaged; the one before the last change is back: {why}"
            )),
            Some("lost") => Some(format!("the saved layout was damaged and is lost: {why}")),
            _ => None,
        };
        if told.is_some() {
            self.state.config_diagnostic =
                super::with_recovery_diagnostic(self.state.config_diagnostic.take(), told.as_deref());
        }

        if let Some(id) = status["core"]["id"].as_str() {
            self.agent_server_id = id.to_owned();
        }
        let me = format!("{}-{:x}", std::process::id(), SystemClock.random());
        let store: Arc<dyn Store> = Arc::new(Documents(core.clone()));
        let shared = Shared::new(store.clone(), Arc::new(SystemClock), me.clone());
        crate::engine::share(shared.clone());
        self.on_core = Some(OnCore {
            core: core.clone(),
            shared: shared.clone(),
            me: me.clone(),
            changed: false,
            outbox: Vec::new(),
            staged: Vec::new(),
            windows: Windows::default(),
            agents: Agents::default(),
            watch: AgentWatch::new(&me),
            seen: Seen::default(),
            store,
            only_here: false,
            repair_at: Instant::now() + REPAIR_EVERY,
        });
        // Listen first: what changes after the first read is told.
        let news = News(self.event_tx.clone());
        core.open(
            "events.subscribe",
            json!({
                "docs": [
                    DOCUMENT,
                    given_names::DOCUMENT,
                    super::api::AGENT_VIEW,
                    format!("{}*", agents::PREFIX),
                    format!("{}*", metadata::PREFIX),
                    lease::document(super::agent_watch::LEASE),
                ],
                "topics": [
                    EVENT_TOPIC, ASK_TOPIC, REPLY_TOPIC, CONFIG_TOPIC, MANIFESTS_TOPIC, STOP_TOPIC,
                    NOTIFY_TOPIC,
                ],
            }),
            |_, _| Box::new(news),
        )?;
        let news = TerminalNews(News(self.event_tx.clone()));
        let (terminals, _) = core.open(
            "events.subscribe",
            json!({"effects": crate::engine::has_window()}),
            |_, _| Box::new(news),
        )?;
        self.load_agents(&terminals["terminals"]);
        self.follow_layout().map_err(other)?;
        self.repair_layout().map_err(other)?;
        self.find_place();
        self.request_git_identity_refresh(std::time::Instant::now());
        Ok(())
    }

    pub(super) fn core(&self) -> Option<Arc<Core>> {
        self.on_core.as_ref().map(|on| on.core.clone())
    }

    pub(super) fn store(&self) -> Option<Arc<dyn Store>> {
        self.on_core.as_ref().map(|on| on.store.clone())
    }

    /// Runs `tell`, whose events every process finds out itself, so that nobody hears them twice.
    pub(super) fn telling_only_here<R>(&mut self, tell: impl FnOnce(&mut Self) -> R) -> R {
        let mut only_here = |only_here| {
            self.on_core
                .as_mut()
                .is_some_and(|on| std::mem::replace(&mut on.only_here, only_here))
        };
        let before = only_here(true);
        let result = tell(self);
        if let Some(on) = &mut self.on_core {
            on.only_here = before;
        }
        result
    }

    pub(super) fn my_name(&self) -> Option<String> {
        self.on_core.as_ref().map(|on| on.me.clone())
    }

    pub(super) fn windows_seen(&self) -> Option<&Windows> {
        self.on_core.as_ref().map(|on| &on.windows)
    }

    pub(super) fn windows(&mut self) -> Option<&mut Windows> {
        self.on_core.as_mut().map(|on| &mut on.windows)
    }

    fn follow_layout(&mut self) -> Result<Vec<LayoutEvent>, ChangeError> {
        let Some(shared) = self.on_core.as_ref().map(|on| on.shared.clone()) else {
            return Ok(Vec::new());
        };
        let applied = shared.refresh(self)?;
        let events = applied.events.clone();
        self.applied(applied);
        Ok(events)
    }

    fn repair_layout(&mut self) -> Result<(), ChangeError> {
        let Some(on) = &self.on_core else {
            return Ok(());
        };
        let (shared, core) = (on.shared.clone(), on.core.clone());
        let result = shared.repair(self, |_| {
            let answer = core
                .call("terminal.list", json!({}))
                .map_err(|error| error.to_string())?;
            Ok(answer["terminals"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(live_terminal)
                .collect())
        });
        self.settle(result)
    }

    /// Runs `intent` as one change of the shared layout. It can run again when somebody else
    /// changed the layout meanwhile, and then only its last answer counts.
    pub(crate) fn change_layout<R>(
        &mut self,
        mut intent: impl FnMut(&mut Self) -> R,
    ) -> Result<R, ChangeError> {
        let Some(on) = &self.on_core else {
            return Ok(intent(self));
        };
        let shared = on.shared.clone();
        if shared.is_changing() {
            return Ok(intent(self));
        }
        self.send_events();
        let begun = std::time::Instant::now();
        let result = shared.change(self, intent);
        tracing::debug!(ms = begun.elapsed().as_millis() as u64, "changed the shared layout");
        self.settle(result)
    }

    /// The end of a change: its events count, or never happened.
    fn settle<R>(&mut self, result: Result<R, ChangeError>) -> Result<R, ChangeError> {
        let staged = self
            .on_core
            .as_mut()
            .map(|on| std::mem::take(&mut on.staged))
            .unwrap_or_default();
        match &result {
            // The other processes got them with the layout.
            Ok(_) => staged.into_iter().for_each(|event| self.deliver_event(event)),
            Err(error) => tracing::warn!(%error, "the shared layout was not changed"),
        }
        result
    }

    /// Whether `emit_event` has to wait for its change.
    pub(super) fn hold_event(&mut self, event: EventEnvelope) -> Option<EventEnvelope> {
        match &mut self.on_core {
            Some(on) if !on.only_here => {
                on.outbox.push(event);
                None
            }
            _ => Some(event),
        }
    }

    /// Tells everybody the events that came without a change of the layout.
    fn send_events(&mut self) {
        let Some(on) = &mut self.on_core else {
            return;
        };
        let events = std::mem::take(&mut on.outbox);
        for event in &events {
            on.core.post("events.emit", json!(on.emit(event)));
        }
        for event in events {
            self.deliver_event(event);
        }
    }

    pub(super) fn note_state_change(&mut self) {
        if let Some(on) = &mut self.on_core {
            on.changed = true;
        }
    }

    /// Tells core what this turn of the main loop did.
    pub(crate) fn sync_core(&mut self) {
        if self.on_core.is_none() {
            return;
        }
        self.send_events();
        let changed = self.write_changed_layout();
        self.tell_window(changed);
        self.tell_looked_at();
        self.expire_asks();
        self.watch_agents();
        if self.leads() {
            self.tidy_names();
        }
        self.help();
    }

    /// What only the helper does, from time to time.
    fn help(&mut self) {
        if crate::engine::role() != Some(Role::Helper) {
            return;
        }
        let now = Instant::now();
        match &mut self.on_core {
            Some(on) if now >= on.repair_at => on.repair_at = now + REPAIR_EVERY,
            _ => return,
        }
        let _ = self.repair_layout();
        self.forget_gone_agents();
    }

    /// Writes what changed in the state outside of [`Self::change_layout`], such as a folder.
    fn write_changed_layout(&mut self) -> bool {
        let Some(on) = &mut self.on_core else {
            return false;
        };
        if !std::mem::take(&mut on.changed) {
            return false;
        }
        let (last, _) = on.shared.layout();
        let hidden = self.hidden_panes();
        if crate::shared::capture::capture(&self.state, &last, &hidden, 0) != last {
            let _ = self.change_layout(|_| ());
        }
        true
    }

    pub(crate) fn answer_changing_layout(
        &mut self,
        request: crate::api::schema::Request,
        mut answer: impl FnMut(&mut Self, crate::api::schema::Request) -> String,
    ) -> String {
        if self.on_core.is_none() || !changes_layout(&request.method) {
            return answer(self, request);
        }
        let id = request.id.clone();
        self.change_layout(|app| answer(app, request.clone()))
            .unwrap_or_else(|error| {
                super::api::responses::encode_error(id, "layout_not_changed", error.to_string())
            })
    }

    pub(crate) fn handle_core_news(&mut self, news: CoreNews) {
        let result = match news {
            CoreNews::Layout => self.follow_layout().map(drop),
            // They ask for a new picture themselves when there is something to see.
            CoreNews::Document(name) => return self.hear_document(&name),
            CoreNews::Terminal(terminal, kind, data) => {
                return self.hear_terminal(&terminal, &kind, &data);
            }
            CoreNews::Processes(terminal, list) => return self.hear_processes(&terminal, list),
            CoreNews::Terminals(terminals) => return self.hear_terminals(&terminals),
            CoreNews::Missed => self
                .follow_layout()
                .map(|events| self.emit_layout_events(&events))
                .and_then(|()| self.repair_layout()),
            CoreNews::Event(message) => {
                self.hear_event(*message);
                Ok(())
            }
            // The window around this state answers it.
            CoreNews::Ask(_) | CoreNews::Told(..) => return,
            CoreNews::Reply(message) => {
                self.hear_reply(*message);
                return;
            }
            CoreNews::Lost(terminal) => {
                self.recover_terminal(&terminal);
                Ok(())
            }
        };
        if let Err(error) = result {
            tracing::warn!(%error, "could not follow the shared layout");
        }
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
    }

    /// Tells all other processes that something which has no document changed.
    pub(crate) fn tell_others(&self, topic: &str, about: Value) {
        let Some(on) = &self.on_core else {
            return;
        };
        let message = json!({"topic": topic, "data": {"from": on.me, "about": about}});
        // A command ends right after its answer, so this has to be out before.
        if let Err(error) = on.core.call("events.emit", message) {
            tracing::warn!(%error, topic, "could not tell the other windows");
        }
    }

    pub(crate) fn is_from_me(&self, message: &Value) -> bool {
        let me = self.on_core.as_ref().map(|on| on.me.as_str());
        me.is_some_and(|me| message["from"] == me)
    }

    /// Core is about to end: don't dial it again, which would start it.
    pub(crate) fn leave_core(&self) {
        if let Some(on) = &self.on_core {
            on.core.leave();
        }
    }

    fn hear_event(&mut self, mut message: Value) {
        if self.is_from_me(&message) {
            return;
        }
        match serde_json::from_value(message["event"].take()) {
            Ok(event) => self.deliver_event(event),
            Err(error) => tracing::warn!(%error, "an event of another apollo is not readable"),
        }
    }

    /// Starts a shell in a terminal whose program was lost, and shows it.
    fn recover_terminal(&mut self, terminal: &TerminalId) {
        let Some(core) = self.on_core.as_ref().map(|on| on.core.clone()) else {
            return;
        };
        let Some(pane_id) = crate::shared::apply::pane_of_terminal(&self.state, terminal) else {
            return;
        };
        let Some(cwd) = self.state.terminals.get(terminal).map(|terminal| terminal.cwd.clone())
        else {
            return;
        };
        let shell = crate::pane::PaneShellConfig::new(
            &self.state.default_shell,
            self.state.shell_mode,
        );
        let argv = match crate::pane::shell_argv(shell) {
            Ok(argv) => argv,
            Err(error) => {
                tracing::warn!(%error, "no shell to start again");
                return;
            }
        };
        let mut params = json!({"terminal": terminal.as_str(), "cwd": cwd});
        if let Some(argv) = argv {
            params["argv"] = json!(argv);
        }
        match core.call_for("terminal.recover", params, std::time::Duration::from_secs(30)) {
            Ok(_) => {}
            // Another process was faster.
            Err(error) if error.kind == "refused" => {}
            Err(error) => {
                tracing::warn!(%error, terminal = terminal.as_str(), "a terminal waits on");
                return;
            }
        }
        self.terminal_runtimes.remove(terminal);
        self.show_terminal(terminal, pane_id);
    }

    /// Ends the program of a pane that stays in the layout.
    pub(super) fn end_terminal_for_worktree_remove(
        &mut self,
        terminal: TerminalId,
        pane_id: PaneId,
    ) {
        let Some(on) = &self.on_core else {
            return self.shutdown_terminal_runtime(terminal);
        };
        let events = self.event_tx.clone();
        crate::core::kill(&on.core, terminal.as_str(), move || {
            let _ = events.blocking_send(AppEvent::PaneDied {
                pane_id,
                exit_reason: crate::platform::ChildExitReason::Exited,
            });
        });
        self.terminal_runtimes.remove(&terminal);
    }

    /// Shows a terminal only to this process, which reads its screen.
    pub(super) fn show_terminal_to_read(&mut self, terminal: &TerminalId) {
        if let Some(pane_id) = crate::shared::apply::pane_of_terminal(&self.state, terminal) {
            self.show_terminal(terminal, pane_id);
        }
    }

    /// Shows a terminal of core in a pane.
    fn show_terminal(&mut self, terminal: &TerminalId, pane_id: PaneId) {
        let Some(on) = &self.on_core else {
            return;
        };
        if self.terminal_runtimes.get(terminal).is_some() {
            return;
        }
        let record = match on
            .core
            .call("terminal.get", json!({"terminal": terminal.as_str()}))
        {
            Ok(record) => record,
            Err(error) => {
                tracing::warn!(%error, terminal = terminal.as_str(), "a pane has no terminal");
                return;
            }
        };
        if record["waiting"] == true {
            let _ = self
                .event_tx
                .try_send(AppEvent::Core(CoreNews::Lost(terminal.clone())));
            return;
        }
        let size = |name: &str, or: u16| {
            record[name]
                .as_u64()
                .and_then(|size| size.try_into().ok())
                .filter(|size| *size > 0)
                .unwrap_or(or)
        };
        let (rows, cols) = (size("rows", 24), size("cols", 80));
        let shown = crate::terminal::TerminalRuntime::show_core_terminal(
            pane_id,
            rows,
            cols,
            record,
            self.state.pane_scrollback_limit_bytes,
            self.state.host_terminal_theme,
            self.pane_host_terminal_appearance(),
            self.event_tx.clone(),
            self.render_notify.clone(),
            self.render_dirty.clone(),
        );
        match shown {
            Ok(runtime) => {
                self.terminal_runtimes.insert(terminal.clone(), runtime);
            }
            Err(error) => {
                tracing::warn!(%error, terminal = terminal.as_str(), "could not show a terminal");
            }
        }
    }
}

fn other(error: ChangeError) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

fn live_terminal(record: &Value) -> Option<LiveTerminal> {
    if record["state"] != "live" {
        return None;
    }
    Some(LiveTerminal {
        id: record["address"].as_str()?.to_owned(),
        created_ms: record["created_ms"].as_u64().unwrap_or(0),
        cwd: record["foreground"]["cwd"]
            .as_str()
            .or_else(|| record["cwd"].as_str())
            .unwrap_or_default()
            .to_owned(),
        labels: serde_json::from_value(record["labels"].clone()).unwrap_or_default(),
    })
}

impl OnCore {
    fn emit(&self, event: &EventEnvelope) -> Value {
        json!({"topic": EVENT_TOPIC, "data": {"from": self.me, "event": event}})
    }
}

impl Host for App {
    fn state(&mut self) -> &mut AppState {
        &mut self.state
    }

    fn channels(&self) -> Channels {
        Channels {
            events: self.event_tx.clone(),
            render_notify: self.render_notify.clone(),
            render_dirty: self.render_dirty.clone(),
        }
    }

    fn hidden_panes(&self) -> HashSet<PaneId> {
        self.overlay_panes.keys().copied().collect()
    }

    fn applied(&mut self, applied: Applied) {
        for terminal in &applied.ended {
            // Dropping it only looks away.
            self.terminal_runtimes.remove(terminal);
        }
        let added: Vec<_> = applied.added.iter().map(|(terminal, _)| terminal.clone()).collect();
        self.seed_agents(&added);
        self.follow_workspaces();
        if crate::engine::role() == Some(Role::Helper) {
            return;
        }
        for (terminal, pane_id) in &applied.added {
            self.show_terminal(terminal, *pane_id);
        }
    }

    fn publish(&mut self, events: &[LayoutEvent]) {
        self.emit_layout_events(events);
    }

    fn take_emits(&mut self) -> Vec<Emit> {
        let Some(on) = &mut self.on_core else {
            return Vec::new();
        };
        on.staged = std::mem::take(&mut on.outbox);
        on.staged
            .iter()
            .map(|event| Emit {
                topic: EVENT_TOPIC.to_owned(),
                data: json!({"from": on.me, "event": event}),
            })
            .collect()
    }

    fn written(&mut self, before: &Layout, after: &Layout) {
        let Some(on) = &self.on_core else {
            return;
        };
        for (terminal, labels) in label_changes(before, after) {
            // An empty value takes a label away.
            let labels: serde_json::Map<_, _> = labels
                .into_iter()
                .map(|(name, value)| (name.to_owned(), json!(value.unwrap_or_default())))
                .collect();
            on.core.post(
                "terminal.label",
                json!({"terminal": terminal.as_str(), "labels": labels}),
            );
        }
    }

    fn kill(&mut self, terminal: &TerminalId) {
        if let Some(on) = &self.on_core {
            crate::core::kill(&on.core, terminal.as_str(), || {});
        }
    }
}
