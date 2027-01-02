//! This process as one of several on the same core: it follows the shared layout, and changes it
//! only as `shared::sync` allows.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apollo_layout::{Intent, Made, Refused, What};
use serde_json::{json, Value};

use super::followed_agents::Agents;
use super::followed_seen::Seen;
use super::leading::Leading;
use super::news_in_order::NewsInOrder;
use super::plugins_on_core::PluginHooks;
use super::recovery::Recovery;
use super::shared_events::{of_write, SharedEvents, TOPIC as EVENT_TOPIC};
use super::window_title::TITLE;
use super::windows::{Windows, ASK_TOPIC, REPLY_TOPIC, WINDOW};
use super::App;
use crate::api::schema::{LayoutSetSplitRatioParams, Method};
use crate::app::state::AppState;
use crate::core::sessions::STOP_TOPIC;
use crate::core::{Asked, Core, CoreError, Viewer};
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::layout::PaneId;
use crate::persist::plugin_registry;
use crate::protocol::endpoint::EndpointLayoutError;
use crate::shared::agents;
use crate::shared::apply::{Applied, Channels};
use crate::shared::events::LayoutEvent;
use crate::shared::given_names;
use crate::shared::layout::{Layout, DOCUMENT};
use crate::shared::lease;
use crate::shared::metadata;
use crate::shared::names;
use crate::shared::records;
use crate::shared::repair::{
    label_changes, missing_labels, sent_back_labels, Labels, LiveTerminal,
};
use crate::shared::sync::{ChangeError, Clock, Emit, Host, SetError, Shared, Store, SystemClock};
use crate::terminal::TerminalId;

/// The settings file changed.
pub(crate) const CONFIG_TOPIC: &str = "tui.config";
/// A message that somebody wants on every screen.
pub(crate) const NOTIFY_TOPIC: &str = "tui.notify";

/// How long a command waits for programs that it ended.
const ENDING: std::time::Duration = std::time::Duration::from_secs(2);

pub(crate) struct OnCore {
    core: Arc<Core>,
    pub(super) shared: Shared,
    /// Names this process.
    pub(super) me: String,
    /// The state changed since it was last compared with the layout.
    changed: bool,
    /// What waits is not written before this.
    write_at: Option<Instant>,
    /// The last step of a border that a person drags, until it is written.
    dragged: Option<LayoutSetSplitRatioParams>,
    events: SharedEvents,
    windows: Windows,
    pub(super) news: NewsInOrder,
    pub(super) agents: Agents,
    pub(super) leading: Leading,
    pub(super) seen: Seen,
    pub(super) hooks: PluginHooks,
    pub(super) store: Arc<dyn Store>,
    pub(super) background: super::background_agents::Background,
    pub(super) settings: Option<super::settings_watch::Asks>,
    /// What happens now is told by every process itself.
    only_here: bool,
    /// What the first repair needs, asked before.
    look: Option<Look>,
    /// No other repair before this.
    repaired: Option<std::time::Instant>,
    /// What core said of new terminals that have no pane here yet, so nobody asks again.
    created: HashMap<String, Value>,
    /// The documents that say who shows a terminal alone, as far as this process heard of them.
    /// `None` when it hears nothing.
    leases: Option<HashSet<String>>,
    /// A pane whose program is over, and that program.
    ended: Option<(PaneId, TerminalId)>,
    recovery: Recovery,
    /// Whether an agent can have lost the one that started it since the last look.
    pub(super) look_for_orphans: bool,
    /// The workspaces of children, for the time after their starter.
    pub(super) homes: HashMap<TerminalId, String>,
    /// Programs that a command ends, and what tells that they are gone.
    ending: Vec<(TerminalId, std::sync::mpsc::Receiver<bool>)>,
}

impl OnCore {
    pub(super) fn events(&self) -> &SharedEvents {
        &self.events
    }
}

/// How often a border that a person drags is written.
const DRAG_EVERY: Duration = Duration::from_millis(100);
/// How long what a person didn't do waits before it is written.
const WRITE_LATER: Duration = Duration::from_millis(200);
/// How often a repair looks at core while others change the layout.
const LOOKS: usize = 3;
/// How long to wait after a write that failed.
const WRITE_AGAIN: Duration = Duration::from_secs(1);

/// A list of the terminals, and the layout right after it. Both are asked at once.
struct Look(Asked, Asked);

impl Look {
    fn ask(core: &Core) -> Result<Self, CoreError> {
        let list = core.ask("terminal.list", json!({}))?;
        Ok(Self(list, core.ask("doc.get", json!({"name": DOCUMENT}))?))
    }

    /// The terminals, and the version of the layout.
    fn hear(&self, core: &Core) -> Result<(Value, u64), CoreError> {
        let mut list = core.hear(&self.0)?;
        let version = core.hear(&self.1)?["version"].as_u64().unwrap_or(0);
        Ok((list["terminals"].take(), version))
    }
}

pub(crate) struct Documents {
    core: Arc<Core>,
    /// The connection on which each document was read. Its version means nothing on another one.
    read: std::sync::Mutex<HashMap<String, u64>>,
}

impl Documents {
    pub(crate) fn new(core: Arc<Core>) -> Self {
        Self {
            core,
            read: std::sync::Mutex::default(),
        }
    }
}

impl Store for Documents {
    fn get(&self, name: &str) -> Result<(Value, u64), String> {
        self.read(name).map(|(value, version, _)| (value, version))
    }

    fn read(&self, name: &str) -> Result<(Value, u64, u64), String> {
        let connection = self.core.connection();
        let mut answer = self
            .core
            .call_on(connection, "doc.get", json!({"name": name}))
            .map_err(|error| error.to_string())?;
        if let Ok(mut read) = self.read.lock() {
            read.insert(name.to_owned(), connection);
        }
        let version = answer["version"].as_u64().unwrap_or(0);
        Ok((answer["value"].take(), version, connection))
    }

    fn set(&self, name: &str, value: Value, version: u64, emit: &[Emit]) -> Result<u64, SetError> {
        let params = json!({
            "name": name,
            "value": value,
            "version": version,
            "emit": of_write(name, version + 1, emit),
            "ephemeral": names::is_ephemeral(name),
        });
        let now = self.core.connection();
        let read = self
            .read
            .lock()
            .ok()
            .and_then(|read| read.get(name).copied());
        let connection = read.unwrap_or(now);
        if connection != now {
            return Err(SetError::Conflict);
        }
        match self.core.call_on(connection, "doc.set", params) {
            Ok(answer) => {
                let version = answer["version"].as_u64().unwrap_or(version + 1);
                // An answer that was asked for before is old now.
                self.core.heard_versions(&json!([{"name": name, "version": version}]));
                Ok(version)
            }
            Err(error) if error.kind == "conflict" => Err(SetError::Conflict),
            Err(error) => Err(SetError::Failed(error.to_string())),
        }
    }
}

/// Turns what core tells into events of the main loop.
struct News {
    events: tokio::sync::mpsc::Sender<AppEvent>,
    lines: Lines,
}

/// Core's news come as lines of JSON. Several can come at once, and one in several pieces.
#[derive(Default, Clone)]
pub(super) struct Lines(Vec<u8>);

impl Lines {
    pub(super) fn feed(&mut self, bytes: &[u8]) -> Vec<Value> {
        self.0.extend_from_slice(bytes);
        let Some(end) = self.0.iter().rposition(|byte| *byte == b'\n') else {
            return Vec::new();
        };
        let lines: Vec<u8> = self.0.drain(..=end).collect();
        lines
            .split(|byte| *byte == b'\n')
            .filter_map(|line| serde_json::from_slice(line).ok())
            .collect()
    }
}

impl News {
    fn tell(&self, news: CoreNews) {
        let _ = self.events.blocking_send(AppEvent::Core(news));
    }
}

impl Viewer for News {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        for mut message in self.lines.feed(bytes) {
            if message["method"] == "missed" {
                self.tell(CoreNews::Missed);
                continue;
            }
            let event = message["params"].take();
            match event["type"].as_str() {
                Some("doc") if event["data"]["name"] == DOCUMENT => {
                    // Without a version it is always read.
                    let version = event["data"]["version"].as_u64().unwrap_or(u64::MAX);
                    self.tell(CoreNews::Layout(version));
                }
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
        self.lines = Lines::default();
        self.tell(CoreNews::Reconnected);
    }
}

/// The events of core's terminals that this process follows.
struct TerminalNews(News);

impl Viewer for TerminalNews {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        for mut message in self.0.lines.feed(bytes) {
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
        self.0.lines = Lines::default();
        self.0
            .tell(CoreNews::Terminals(Box::new(answer["terminals"].clone())));
    }
}

/// Requests that change workspaces, tabs, panes or detached agents. The answer to one can run
/// again, so none of them starts a program that isn't in the layout: `plugin.pane.open` decides
/// itself, and the commands of keys and plugins run once.
fn changes_layout(method: &Method) -> bool {
    matches!(
        method.operation().name,
        "workspace.add_part"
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
            | "agent.detach"
            | "agent.reattach"
            | "agent.stop"
            | "pane.split"
            | "pane.swap"
            | "pane.move"
            | "pane.resize"
            | "pane.rename"
            | "pane.input.set"
            | "pane.close"
            | "plugin.pane.close"
    )
}

/// The documents and topics that a process follows.
fn about_documents() -> Value {
    let mut docs = vec![
        DOCUMENT.to_owned(),
        plugin_registry::DOCUMENT.to_owned(),
        given_names::DOCUMENT.to_owned(),
        super::api::AGENT_VIEW.to_owned(),
        format!("{}*", agents::PREFIX),
        format!("{}*", metadata::PREFIX),
        lease::document(super::leading::LEASE),
        format!("{}*", super::held_terminal::LEASE),
        apollo_hooks::DOCUMENT.to_owned(),
        TITLE.to_owned(),
    ];
    if crate::engine::has_window() {
        docs.push(format!("{WINDOW}*"));
    }
    json!({
        "docs": docs,
        "topics": [
            EVENT_TOPIC, ASK_TOPIC, REPLY_TOPIC, CONFIG_TOPIC, STOP_TOPIC,
            NOTIFY_TOPIC, TITLE,
        ],
    })
}

fn about_terminals() -> Value {
    json!({"effects": crate::engine::has_window()})
}

/// Sends together what the start of a process asks, so that it takes one trip to core and not one
/// for each. The answers to the subscriptions say which document changed since.
pub(crate) fn ask_ahead(core: &Arc<Core>) {
    let get = |name: &str| ("doc.get", json!({"name": name}));
    let list = |prefix: &str| ("doc.list", json!({"prefix": prefix}));
    core.send_ahead([
        get(plugin_registry::DOCUMENT),
        get(plugin_registry::DOCUMENT),
        ("server.status", json!({})),
        list(agents::PREFIX),
        list(metadata::PREFIX),
        get(given_names::DOCUMENT),
        get(super::api::AGENT_VIEW),
        get(DOCUMENT),
        list(WINDOW),
        list(super::held_terminal::LEASE),
        get(TITLE),
        get(&lease::document(super::leading::LEASE)),
        get(apollo_hooks::DOCUMENT),
    ]);
    core.open_ahead("events.subscribe", about_documents());
    core.open_ahead("events.subscribe", about_terminals());
}

/// With the one who is responsible here, and his time.
/// What a window hears that wants something of a core that is not there any more.
pub(crate) const ANOTHER_CORE: &str = "Another computer answers there now.";

fn signed(mut intent: Intent, me: &apollo_layout::Writer, now: u64) -> Intent {
    match &mut intent {
        Intent::Begin { by, now_ms, .. }
        | Intent::Close { by, now_ms, .. }
        | Intent::Ended { by, now_ms, .. } => {
            by.clone_from(me);
            *now_ms = now;
        }
        Intent::Started { now_ms, .. }
        | Intent::Detach { now_ms, .. }
        | Intent::Attach { now_ms, .. } => *now_ms = now,
        _ => {}
    }
    intent
}

impl App {
    /// Takes over the layout of core, and follows it from now on.
    pub(crate) fn join_core(
        &mut self,
        core: &Arc<Core>,
        resumes_agents: bool,
    ) -> std::io::Result<()> {
        self.check_documents(core)?;
        let me = crate::engine::name(&format!("{:x}", SystemClock.random()));
        core.knows_itself(&me);
        let store: Arc<dyn Store> = Arc::new(Documents::new(core.clone()));
        let shared = Shared::new(store.clone(), Arc::new(SystemClock));
        crate::engine::share(shared.clone());
        crate::core::set_pane_shell(self.clean_shell());
        self.on_core = Some(OnCore {
            core: core.clone(),
            shared: shared.clone(),
            me: me.clone(),
            changed: false,
            write_at: None,
            dragged: None,
            events: SharedEvents::default(),
            windows: Windows::new(core.connection()),
            news: NewsInOrder::default(),
            look: None,
            repaired: None,
            created: HashMap::new(),
            leases: None,
            ended: None,
            recovery: Recovery::new(resumes_agents),
            ending: Vec::new(),
            look_for_orphans: true,
            homes: HashMap::new(),
            agents: Agents::default(),
            leading: Leading::new(resumes_agents),
            seen: Seen::default(),
            hooks: PluginHooks::new(),
            background: Default::default(),
            settings: None,
            store,
            only_here: false,
        });
        let window = crate::engine::role() == Some(Role::Window);
        let events = self.event_tx.clone();
        crate::core::machines::when_away(move |away| {
            use crate::core::machines::Away;
            let news = match crate::core::machines::elsewhere() {
                Some(_) if away == Away::JustNow => CoreNews::LineLost,
                Some(_) => CoreNews::Away,
                None if away == Away::JustNow => return,
                // Nobody told it: core was stopped by itself.
                None => CoreNews::Told(STOP_TOPIC.to_owned(), Box::default()),
            };
            let _ = events.blocking_send(AppEvent::Core(news));
        });
        // Listen first: what changes after the first read is told.
        let news = News {
            events: self.event_tx.clone(),
            lines: Lines::default(),
        };
        let (heard, _) = core.open(
            "events.subscribe",
            about_documents(),
            |_, _| Box::new(news),
        )?;
        let news = TerminalNews(News {
            events: self.event_tx.clone(),
            lines: Lines::default(),
        });
        let (terminals, _) = core.open(
            "events.subscribe",
            about_terminals(),
            |_, _| Box::new(news),
        )?;
        core.heard_versions(&heard["docs"]);
        if core.has_ahead("doc.get", &json!({"name": DOCUMENT})) {
            // Only now: a terminal that starts between the two would look gone.
            core.send_ahead([("terminal.list", json!({}))]);
            let look = Look::ask(core)?;
            if let Some(on) = &mut self.on_core {
                on.look = Some(look);
            }
        }
        self.load_agents(&terminals["terminals"]);
        self.follow_layout().map_err(other)?;
        self.all_heard();
        self.repair_layout().map_err(other)?;
        self.follow_folders();
        self.follow_conversations(core)?;
        self.watch_settings()?;
        self.follow_lease()?;
        self.find_place();
        if window {
            crate::thread_spawn::spawn_named("apollo-old-helpers", || {
                if let Ok(home) = crate::core::machines::home() {
                    super::end_old_helpers(&home);
                }
            })?;
            super::leading::tell_core_without_agents(core.clone(), self.event_tx.clone())?;
            self.ask_others_about_settings();
            self.find_other_windows();
            self.find_leases();
        }
        self.start_plugins();
        self.request_git_identity_refresh(std::time::Instant::now());
        core.drop_ahead();
        Ok(())
    }

    /// Notes what a window says when core could not keep the saved layout.
    fn check_documents(&mut self, core: &Core) -> std::io::Result<()> {
        let status = core.call("server.status", json!({}))?;
        if let Some(id) = status["core"]["id"].as_str() {
            self.agent_server_id = id.to_owned();
        }
        let why = status["documents_why"].as_str().unwrap_or_default();
        self.layout_diagnostic = match status["documents"].as_str() {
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
        Ok(())
    }

    pub(super) fn core(&self) -> Option<Arc<Core>> {
        self.on_core.as_ref().map(|on| on.core.clone())
    }

    /// Whether the line to the machine of this process is lost. The core of this computer is started
    /// again at once.
    pub(crate) fn is_line_lost(&self) -> bool {
        crate::core::machines::elsewhere().is_some() && self.core().is_some_and(|core| core.is_away())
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

    pub(super) fn tells_only_here(&self) -> bool {
        self.on_core.as_ref().is_some_and(|on| on.only_here)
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

    pub(super) fn shared_events(&mut self) -> Option<&mut SharedEvents> {
        self.on_core.as_mut().map(|on| &mut on.events)
    }

    /// The layout that this process has, and its version.
    pub(super) fn shared_layout(&self) -> Option<(Layout, u64)> {
        self.on_core.as_ref().map(|on| on.shared.layout())
    }

    pub(super) fn has_layout(&self, version: u64) -> bool {
        self.on_core
            .as_ref()
            .is_some_and(|on| on.shared.has(version, on.core.connection()))
    }

    pub(super) fn recovery(&mut self) -> Option<&mut Recovery> {
        self.on_core.as_mut().map(|on| &mut on.recovery)
    }

    pub(super) fn follow_layout(&mut self) -> Result<(), ChangeError> {
        let Some(shared) = self.on_core.as_ref().map(|on| on.shared.clone()) else {
            return Ok(());
        };
        let applied = shared.refresh(self)?;
        crate::logging::works("layout");
        self.applied(applied);
        Ok(())
    }

    pub(super) fn repair_layout(&mut self) -> Result<(), ChangeError> {
        let Some(on) = &self.on_core else {
            return Ok(());
        };
        let (shared, core) = (on.shared.clone(), on.core.clone());
        let mut all = self.list_for_layout()?;
        let live = all.as_ref().map(live_terminals);
        let now_ms = SystemClock.now_ms();
        let labeled_by = shared.layout().0;
        let mut given = Vec::new();
        if let Some(live) = &live {
            let layout = labeled_by.clone();
            let missing = missing_labels(&layout, live);
            given = missing.iter().map(|(terminal, _)| terminal.clone()).collect();
            self.give_labels(missing);
            self.give_labels(sent_back_labels(&layout, live, now_ms));
            self.close_ended_panes(live);
        }
        let fits = |live: &Vec<_>| crate::shared::repair::fits(&shared.layout().0, live, now_ms);
        let result = if live.as_ref().is_some_and(fits) {
            Ok(())
        } else {
            self.send_events();
            let result = shared.repair(self, |_| {
                let now = list_terminals(&core)?;
                let live = live_terminals(&now);
                all = Some(now);
                Ok(live)
            });
            self.settle(result)
        };
        if !given.is_empty() {
            // One that lost its place or got another one in between must not keep these. Core knows
            // it, and a kept layout can be older. Only here: `live` is as old as the first layout.
            core.doubt(crate::shared::layout::DOCUMENT);
            self.follow_layout()?;
            let mut since = label_changes(&labeled_by, &shared.layout().0);
            since.retain(|(terminal, _)| given.contains(terminal));
            self.give_labels(since);
        }
        // Like every pane they stay when whoever started them ends.
        let layout = shared.layout().0;
        let all = all.unwrap_or_default();
        for terminal in crate::shared::repair::not_kept(&layout, &all) {
            core.post(
                "terminal.keep",
                json!({"terminal": terminal, "keep": true, "outlive_parent": true}),
            );
        }
        result
    }

    /// The terminals while the layout was as this process has it now: with another one, a new
    /// terminal would look gone, and an old name new. `None` when others change it all the time.
    fn list_for_layout(&mut self) -> Result<Option<Value>, ChangeError> {
        let failed = |error: CoreError| ChangeError::Store(error.to_string());
        for _ in 0..LOOKS {
            let Some(on) = &mut self.on_core else {
                return Ok(None);
            };
            let look = on.look.take().map_or_else(|| Look::ask(&on.core), Ok);
            let (all, version) = look.and_then(|look| look.hear(&on.core)).map_err(failed)?;
            if on.shared.layout().1 == version {
                return Ok(Some(all));
            }
            self.follow_layout()?;
        }
        Ok(None)
    }

    fn give_labels(&self, changes: Vec<(String, Labels)>) {
        let Some(on) = &self.on_core else {
            return;
        };
        for (terminal, labels) in changes {
            on.core.post("terminal.label", label_params(&terminal, labels));
        }
    }

    /// Programs that ended while nobody looked close their panes as others do, and subscribers
    /// hear the same.
    fn close_ended_panes(&mut self, live: &[LiveTerminal]) {
        let Some((layout, _)) = self.shared_layout() else {
            return;
        };
        let ended: Vec<_> = layout
            .panes()
            .filter(|(_, _, id, pane)| {
                pane.terminal.is_some()
                    && !live.iter().any(|terminal| pane.has(&terminal.id))
                    && layout.pending.values().all(|entry| layout.resolve(&entry.pane) != *id)
            })
            .filter_map(|(_, _, _, pane)| pane.terminal.as_deref().map(TerminalId::from))
            .collect();
        for terminal in ended {
            // The change reads the layout anew: the pane can have another program there.
            if let Some(pane_id) = self.note_ended(&terminal) {
                self.handle_internal_event(AppEvent::PaneDied { pane_id });
            }
        }
    }

    /// Runs `intent` as one change of the shared layout. It can run again when somebody else
    /// changed the layout meanwhile, and then only its last answer counts.
    pub(crate) fn change_layout<R>(
        &mut self,
        intent: impl FnMut(&mut Self) -> R,
    ) -> Result<R, ChangeError> {
        self.change_layout_then(intent, |_, _| {})
    }

    /// The same, and `then` runs once after the last write, before anybody else can change the
    /// layout.
    pub(super) fn change_layout_then<R>(
        &mut self,
        mut intent: impl FnMut(&mut Self) -> R,
        then: impl FnOnce(&mut Self, &R),
    ) -> Result<R, ChangeError> {
        let shared = self.on_core.as_ref().map(|on| on.shared.clone());
        let Some(shared) = shared.filter(|shared| !shared.is_changing()) else {
            let result = intent(self);
            then(self, &result);
            return Ok(result);
        };
        self.send_events();
        if self.is_reading_layout() {
            // On the old one it would be written in vain. If it fails, the change says so.
            let _ = self.follow_layout();
        }
        // The last step of a border comes before whatever a person does after it, and is written
        // with that. When somebody else wrote meanwhile, the state has the old place again.
        let step = self.on_core.as_mut().and_then(|on| on.dragged.take());
        let intent = |app: &mut Self| {
            if let Some(step) = step.clone() {
                app.handle_layout_set_split_ratio(String::new(), step);
            }
            intent(app)
        };
        let begun = std::time::Instant::now();
        let result = shared.change_then(self, intent, then);
        tracing::debug!("changed the layout in {} ms", begun.elapsed().as_millis());
        if let (Err(_), Some(on)) = (&result, &mut self.on_core) {
            on.dragged = step;
        }
        self.settle(result)
    }

    /// The shared layout, for a window that shows several machines.
    pub(crate) fn layout_for_windows(&self) -> Option<crate::protocol::endpoint::SharedLayout> {
        let on = self.on_core.as_ref()?;
        Some(crate::protocol::endpoint::SharedLayout {
            core: self.core()?.id().to_owned(),
            name: self.core()?.name().to_owned(),
            cores: super::children::known_cores(),
            ahead_ms: crate::app::core_is_ahead_ms(),
            layout: on.shared.for_windows(),
        })
    }

    /// The group of the workspace that gets a name, as it is now and as it has to be. Who gives the name
    /// says what it was then, and else it is the one when the request came.
    fn group_to_rename(&self, method: &Method) -> Option<(String, String)> {
        let Method::WorkspaceRename(params) = method else { return None };
        let id = self.public_workspace_id(self.parse_workspace_id(&params.workspace_id)?);
        let now = self.group_of(&id).unwrap_or_default();
        Some((now.clone(), params.seen_group.clone().unwrap_or(now)))
    }

    /// The group of this workspace, when it has parts on several machines.
    pub(super) fn group_of(&self, workspace: &str) -> Option<String> {
        Some(self.on_core.as_ref()?.shared.for_windows().space(workspace)?.group()?.id)
    }

    /// Changes the shared layout by a rule of the crate, which also moves what this program doesn't
    /// show. What the state has and nobody wrote yet comes before it.
    pub(super) fn change_by_rule(
        &mut self,
        intent: impl Fn(&Layout) -> Intent,
    ) -> Result<Result<Made, Refused>, ChangeError> {
        self.change_layout(|_| ())?;
        let Some(shared) = self.on_core.as_ref().map(|on| on.shared.clone()) else {
            return Err(ChangeError::Store("this needs apollo-core".into()));
        };
        let result = shared.intend(self, intent);
        self.settle(result)
    }

    /// The same for what a window wants here as its part of a change to several machines.
    pub(crate) fn write_layout(
        &mut self,
        wanted: &crate::protocol::endpoint::EndpointLayoutWrite,
    ) -> Result<Vec<Made>, EndpointLayoutError> {
        let failed = |error: &dyn std::fmt::Display| EndpointLayoutError {
            refused: None,
            message: error.to_string(),
        };
        self.change_layout(|_| ()).map_err(|error| failed(&error))?;
        let shared = self.on_core.as_ref().map(|on| on.shared.clone());
        let (Some(shared), Some(me)) = (shared, crate::engine::writer()) else {
            return Err(failed(&"this needs apollo-core"));
        };
        let until = Instant::now() + super::api::LOOK_FOR_AGENTS;
        let mut is_another_core = false;
        // All of this is asked again for each layout that the write is tried on.
        let result = shared.intend_all(self, |app, layout| {
            is_another_core = wanted.core.is_some() && wanted.core.as_deref() != app.core().as_ref().map(|core| core.id());
            if is_another_core {
                return Err((0, Refused::Changed));
            }
            let now = crate::app::current_unix_ms();
            let intents = crate::shared::sync::as_seen(layout, wanted)?;
            let intents = intents.into_iter().map(|intent| signed(intent.clone(), &me, now)).collect();
            let intents = match wanted.keep_agents {
                Some(all) => sparing(layout, intents, |id| all || app.has_to_go_on(&TerminalId::of_core(id), until)),
                None => intents,
            };
            if let Some(approved) = &wanted.approved {
                for (at, intent) in intents.iter().enumerate() {
                    let mut ends = members(layout, &intents[..at], intent).into_iter();
                    if !ends.all(|id| app.is_approved(id, approved, until)) {
                        return Err((at, Refused::Changed));
                    }
                }
            }
            Ok(intents)
        });
        match self.settle(result) {
            Ok(Ok(made)) => Ok(made),
            Ok(Err((at, refused))) => {
                let message = if is_another_core { ANOTHER_CORE.to_owned() } else { refused.to_string() };
                Err(EndpointLayoutError { refused: Some((at, refused)), message })
            }
            Err(error) => Err(failed(&error)),
        }
    }

    /// Whether this is the program that somebody read about before the yes. In a terminal that was a shell
    /// an agent can run by now.
    pub(super) fn is_approved(&mut self, id: &str, approved: &crate::api::schema::ApprovedClose, until: Instant) -> bool {
        let Some(said) = approved.programs.get(id) else { return false };
        let id = TerminalId::of_core(id);
        if said.agent.is_none() && self.runs_agent(&id, until) == Some(true) {
            return false;
        }
        self.state.terminals.get(&id).is_none_or(|terminal| {
            let given = terminal.shown_names().filter(|names| names.given).map(|names| names.short);
            let agent = terminal.effective_agent_label();
            (agent, given.as_deref()) == (said.agent.as_deref(), said.name.as_deref())
        })
    }

    /// The end of a change: its events count, or never happened.
    fn settle<R>(&mut self, result: Result<R, ChangeError>) -> Result<R, ChangeError> {
        self.settle_events(&result);
        if result.is_ok() {
            crate::logging::works("layout");
        }
        self.state.released.clear();
        self.follow_children();
        if let Err(error) = &result {
            crate::logging::failing!(
                "layout",
                "the layout was not changed: {}",
                crate::logging::known(error)
            );
        }
        result
    }

    pub(super) fn note_state_change(&mut self) {
        if let Some(on) = &mut self.on_core {
            on.changed = true;
            if crate::engine::role() != Some(Role::Command) {
                // What nobody did here, such as a new folder, waits until the screen is drawn. Other
                // processes write the same, and then there is nothing left to write.
                on.write_at.get_or_insert_with(|| Instant::now() + WRITE_LATER);
            }
        }
    }

    /// This process ends: nothing waits any more.
    pub(crate) fn write_what_is_left(&mut self) {
        if let Some(on) = &mut self.on_core {
            on.write_at = None;
            self.write_changed_layout();
        }
    }

    /// A person asked for a new pane beside one whose folder is gone.
    fn tell_left_folder(&mut self) {
        if let Some(folder) = crate::core::take_left_folder() {
            self.state.toast = Some(crate::app::state::ToastNotification {
                kind: crate::app::state::ToastKind::NeedsAttention,
                title: "started in the home folder".to_owned(),
                context: format!("{} is gone", folder.display()),
                position: None,
                target: None,
            });
        }
    }

    /// Tells core what this turn of the main loop did.
    pub(crate) fn sync_core(&mut self) {
        if self.on_core.is_none() {
            return;
        }
        self.send_events();
        self.place_orphans();
        self.tell_left_folder();
        let changed = self.on_core.as_ref().is_some_and(|on| on.changed);
        self.write_changed_layout();
        self.tell_window(changed);
        self.tell_looked_at();
        self.expire_asks();
        self.lead();
        self.repair_when_due();
        self.look_for_silent_writers();
    }

    /// Settles what a process left half done, once it is old enough to be sure.
    fn repair_when_due(&mut self) {
        let Some(on) = &mut self.on_core else {
            return;
        };
        let now = std::time::Instant::now();
        if crate::engine::role() == Some(Role::Command) || on.repaired.is_some_and(|at| now < at) {
            return;
        }
        let limit = crate::shared::repair::LIMIT_MS;
        let due = on
            .shared
            .unsettled_since()
            .is_some_and(|since| SystemClock.now_ms().abs_diff(since) >= limit);
        if due {
            on.repaired = Some(now + std::time::Duration::from_millis(limit));
            if let Err(error) = self.repair_layout() {
                crate::logging::failing!(
                    "layout",
                    "cannot repair the layout: {}",
                    crate::logging::known(&error)
                );
            }
        }
    }

    /// Writes what changed in the state outside of [`Self::change_layout`], such as a folder.
    fn write_changed_layout(&mut self) {
        let Some(on) = &mut self.on_core else {
            return;
        };
        let now = Instant::now();
        if on.write_at.is_some_and(|at| now < at) || !on.changed {
            return;
        }
        // In between, this write would refuse the one that ends the start. A person waits for that.
        let can_wait = on.write_at.is_some() && on.dragged.is_none();
        if can_wait && crate::shared::repair::is_starting(&on.shared.layout().0, SystemClock.now_ms()) {
            on.write_at = Some(now + WRITE_LATER);
            return;
        }
        on.changed = false;
        // The next step of a border waits for a pause too.
        let is_dragged = on.dragged.is_some();
        on.write_at = is_dragged.then(|| now + DRAG_EVERY);
        let (last, _) = on.shared.layout();
        let hidden = self.hidden_panes();
        let differs = || crate::shared::capture::capture(&self.state, &last, &hidden, 0) != last;
        if !is_dragged && !differs() {
            return;
        }
        let written = self.change_layout(|_| ());
        if let (Err(ChangeError::Store(_) | ChangeError::Busy), Some(on)) =
            (written, &mut self.on_core)
        {
            // Core is away, or others wrote all the time.
            on.write_at = Some(Instant::now() + WRITE_AGAIN);
            on.changed = true;
        }
    }

    /// `1` is another workspace after somebody closed the first one, and a change can run
    /// again after that. So what a request closes is settled before it runs.
    fn with_lasting_ids(
        &self,
        mut request: crate::api::schema::Request,
    ) -> crate::api::schema::Request {
        let tab = |id: &str| {
            let (workspace, tab) = self.parse_tab_id(id)?;
            self.public_tab_id(workspace, tab)
        };
        let pane = |id: &str| {
            let (workspace, pane) = self.parse_pane_id(id)?;
            self.public_pane_id(workspace, pane)
        };
        let (id, lasting) = match &mut request.method {
            Method::WorkspaceClose(params) => {
                let at = self.parse_workspace_id(&params.workspace_id);
                let lasting = at.map(|at| self.public_workspace_id(at));
                (&mut params.workspace_id, lasting)
            }
            Method::TabClose(params) => {
                let lasting = tab(&params.tab_id);
                (&mut params.tab_id, lasting)
            }
            Method::TabDetachClose(params) => {
                let lasting = tab(&params.tab_id);
                (&mut params.tab_id, lasting)
            }
            Method::PaneClose(params) => {
                let lasting = pane(&params.pane_id);
                (&mut params.pane_id, lasting)
            }
            Method::PluginPaneClose(params) => {
                let lasting = pane(&params.pane_id);
                (&mut params.pane_id, lasting)
            }
            _ => return request,
        };
        if let Some(lasting) = lasting {
            *id = lasting;
        }
        request
    }

    pub(crate) fn answer_changing_layout(
        &mut self,
        request: crate::api::schema::Request,
        mut answer: impl FnMut(&mut Self, crate::api::schema::Request) -> String,
    ) -> String {
        if self.on_core.is_none() {
            return answer(self, request);
        }
        if let Some(answer) = self.answer_move_by_rule(&request) {
            return answer;
        }
        if !changes_layout(&request.method) {
            return answer(self, request);
        }
        let request = match self.bind_target(request) {
            Ok(request) => request,
            Err(answer) => return answer,
        };
        if let Method::LayoutSetSplitRatio(step) = &request.method {
            if self.is_dragged_on(step) {
                self.note_state_change();
                return answer(self, request);
            }
        }
        let id = request.id.clone();
        let request = self.with_lasting_ids(request);
        let closes = self.closes(&request.method);
        let renamed = self.group_to_rename(&request.method);
        let kept = match &request.method {
            Method::AgentDetach(target) => self.kept_child(&target.target),
            _ => None,
        };
        let adopted = match &request.method {
            Method::AgentReattach(params) => self.child_target(&params.target),
            _ => None,
        };
        if let Some(id) = &adopted {
            // First, so that it never ends while it has a tab.
            if !self.outlives(id, true) {
                let text = "apollo-core did not say that it goes on without its starter, so it got no tab";
                return super::api::responses::encode_error(request.id, "agent_not_kept", text);
            }
        }
        let answer = self.answer_as_change(id, |app, id| {
            if app.group_to_rename(&request.method).map(|now| now.0) != renamed.as_ref().map(|seen| seen.1.clone()) {
                let text = "the workspace is in another group now";
                return super::api::responses::encode_error(id, "workspace_changed", text);
            }
            app.answer_close(closes.as_ref(), request.clone(), &mut answer)
        });
        if let Some(id) = adopted {
            if self.child(&id).is_none() {
                self.say_untied(&id, true);
                self.seed_agents(&[id]);
                self.show_missing_terminals();
            } else if self.change_layout(|_| ()).is_ok() && self.child(&id).is_some() {
                // It surely didn't get a place. While nobody knows, it goes on: that is better than
                // one that ends by mistake.
                self.outlives(&id, false);
            }
        }
        // It ends with its starter again, but only once it is back there.
        if let Some(id) = kept.filter(|id| self.child(id).is_some()) {
            self.tie(&id, true);
        }
        answer
    }

    /// Whether a border moved a moment ago. A window draws every step of it, and writes it with a
    /// pause in between.
    fn is_dragged_on(&mut self, step: &LayoutSetSplitRatioParams) -> bool {
        let Some(on) = self.on_core.as_mut().filter(|_| crate::engine::has_window()) else {
            return false;
        };
        let now = Instant::now();
        if on.write_at.is_some_and(|at| now < at) {
            on.dragged = Some(step.clone());
            return true;
        }
        on.dragged = None;
        on.write_at = Some(now + DRAG_EVERY);
        false
    }

    /// When what waits is written.
    pub(super) fn write_deadline(&self) -> Option<Instant> {
        self.on_core.as_ref().filter(|on| on.changed)?.write_at
    }

    /// Somebody started a program for a workspace or a tab. It gets its pane at once, and keeps it
    /// when core starts again.
    pub(super) fn give_place(&mut self, terminal: &str, labels: &Value) {
        use crate::shared::repair::{FOR_SPACE_LABEL, PANE_LABEL};
        if labels[FOR_SPACE_LABEL].is_null()
            || !labels[PANE_LABEL].is_null()
            || crate::engine::role() == Some(Role::Command)
        {
            return;
        }
        let Some(core) = self.core() else { return };
        let Ok(record) = core.call("terminal.get", json!({"terminal": terminal})) else {
            return;
        };
        if record["state"] != "live" || !record["labels"][PANE_LABEL].is_null() {
            return;
        }
        if let Err(error) = self.repair_layout() {
            crate::logging::failing!(
                "layout",
                "cannot give a program its pane: {}",
                crate::logging::known(&error)
            );
        }
    }

    /// The answer to a request, as one change of the layout.
    pub(crate) fn answer_as_change(
        &mut self,
        id: String,
        mut answer: impl FnMut(&mut Self, String) -> String,
    ) -> String {
        self.change_layout(|app| answer(app, id.clone()))
            .unwrap_or_else(|error| {
                super::api::responses::encode_error(id, "layout_not_changed", error.to_string())
            })
    }

    pub(crate) fn handle_core_news(&mut self, news: CoreNews) {
        let result = match news {
            // Most news are about what this process wrote itself.
            CoreNews::Layout(version) if self.has_layout(version) => return,
            CoreNews::Layout(_) => self.follow_layout(),
            CoreNews::Reconnected => {
                self.tell_window_again();
                self.look_at_settings(super::settings_watch::Look::Anew);
                if let Some(core) = self.core() {
                    if let Err(error) = self.check_documents(&core) {
                        self.layout_diagnostic = Some(error.to_string());
                    }
                }
                return self.handle_core_news(CoreNews::Missed);
            }
            // They ask for a new picture themselves when there is something to see.
            CoreNews::Document(name) if name.starts_with(WINDOW) => {
                return self.ask_about_window(name);
            }
            CoreNews::Window(name, doc) => return self.hear_window(&name, *doc),
            CoreNews::Leads(holds) => return self.hear_who_leads(holds),
            CoreNews::Document(name) if name.starts_with(super::held_terminal::LEASE) => {
                if let Some(leases) = self.on_core.as_mut().and_then(|on| on.leases.as_mut()) {
                    leases.insert(name);
                }
                return self.lead_left_panes();
            }
            CoreNews::Document(name) => return self.hear_document(&name),
            CoreNews::Terminal(terminal, kind, data) => {
                self.note_created(&terminal, &kind, &data);
                self.hear_hidden_pane(&terminal, &kind, &data);
                return self.hear_terminal(&terminal, &kind, &data);
            }
            CoreNews::Processes(terminal, list) => return self.hear_processes(&terminal, list),
            CoreNews::Terminals(terminals) => {
                self.meet_hidden_panes(&terminals);
                return self.hear_terminals(&terminals);
            }
            CoreNews::Silent(version) => {
                self.hear_silence(version);
                Ok(())
            }
            CoreNews::Missed => {
                self.forget_heard();
                self.follow_layout()
                    .map(|()| self.catch_up())
                    .map(|()| self.hear_plugins())
                    .and_then(|()| self.repair_layout())
                    .map(|()| self.show_missing_terminals())
            }
            CoreNews::Event(message) => {
                self.hear_event(*message);
                Ok(())
            }
            CoreNews::Came => return,
            CoreNews::HooksNotSet => return self.hooks_not_set(),
            // The window around this state answers it.
            CoreNews::Ask(_)
            | CoreNews::Told(..)
            | CoreNews::Ended(_)
            | CoreNews::LineLost
            | CoreNews::Away
            | CoreNews::Settings(_) => return,
            CoreNews::Reply(message) => {
                self.hear_reply(*message);
                return;
            }
            CoreNews::Gone(terminal) => match self.on_core.as_ref().map(|on| on.shared.clone()) {
                Some(shared) => {
                    self.send_events();
                    shared.ended(self, &[terminal])
                }
                None => Ok(()),
            },
            CoreNews::Lost(terminal) => {
                self.terminal_lost(terminal);
                Ok(())
            }
            CoreNews::Recovered(terminal, outcome) => {
                self.terminal_recovered(&terminal, outcome);
                Ok(())
            }
        };
        if let Err(error) = result {
            crate::logging::failing!(
                "layout",
                "cannot follow the layout: {}",
                crate::logging::known(&error)
            );
        }
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
    }

    /// Tells all other processes that something which has no document changed.
    pub(crate) fn tell_others(&self, topic: &str, about: Value) {
        let Some(on) = &self.on_core else {
            return;
        };
        emit(
            &on.core,
            json!({"topic": topic, "data": {"from": on.me, "about": about}}),
        );
    }

    pub(crate) fn is_from_me(&self, message: &Value) -> bool {
        let me = self.on_core.as_ref().map(|on| on.me.as_str());
        me.is_some_and(|me| message["from"] == me)
    }

    /// Core is about to end: don't dial it again, which would start it.
    pub(crate) fn leave_core(&mut self) {
        self.stop_tab_bar_commands();
        if let Some(on) = &self.on_core {
            on.core.leave();
        }
    }

    /// Shows the panes that have nothing to show, after news were missed.
    fn show_missing_terminals(&mut self) {
        let missing: Vec<_> = self
            .state
            .programs()
            .filter(|terminal| self.terminal_runtimes.get(terminal).is_none())
            .filter_map(|terminal| {
                let pane = crate::shared::apply::pane_of_terminal(&self.state, terminal)?;
                Some((terminal.clone(), pane))
            })
            .collect();
        for (terminal, pane_id) in missing {
            self.show_terminal(&terminal, pane_id);
        }
    }

    /// Tells the other processes that the programs of these panes end and the panes stay.
    pub(super) fn hold_panes(&self, panes: &[String], owner: &crate::shared::lease::Owner) {
        if let Some(on) = &self.on_core {
            on.shared.hold(panes, owner);
        }
    }

    /// Whether a process gives this pane another program.
    pub(crate) fn is_pane_held(&self, pane_id: PaneId) -> bool {
        let Some(on) = &self.on_core else {
            return false;
        };
        self.find_pane(pane_id)
            .and_then(|(ws_idx, _)| self.public_pane_id(ws_idx, pane_id))
            .is_some_and(|pane| on.shared.is_held(&pane))
    }

    /// Stops showing the program of a pane that stays.
    pub(super) fn look_away(&mut self, pane_id: PaneId) {
        let terminal = self
            .find_pane(pane_id)
            .map(|(_, pane)| pane.attached_terminal_id.clone());
        if let Some(terminal) = terminal {
            self.terminal_runtimes.remove(&terminal);
        }
    }

    /// Ends the program of a pane that stays in the layout. `ended` goes when it is gone.
    pub(super) fn end_terminal_for_worktree_remove(
        &mut self,
        terminal: TerminalId,
        pane_id: PaneId,
        ended: std::sync::mpsc::Sender<()>,
    ) {
        // Look away first, so that its end is told once.
        let runtime = self.terminal_runtimes.remove(&terminal);
        let Some(on) = &self.on_core else {
            if let Some(runtime) = runtime {
                runtime.shutdown();
            }
            return;
        };
        let events = self.event_tx.clone();
        crate::core::kill(&on.core, terminal.as_str(), move |_| {
            let _ = events.blocking_send(AppEvent::PaneDied { pane_id });
            drop(ended);
        });
    }

    pub(super) fn tell_ended(&self, terminal: &TerminalId) {
        let news = CoreNews::Ended(terminal.clone());
        let _ = self.event_tx.try_send(AppEvent::Core(news));
    }

    /// The pane or detached agent whose program is over. Until the change is written, it can get
    /// another program: `still_ended` says whether it has this one.
    pub(crate) fn note_ended(&mut self, terminal: &TerminalId) -> Option<PaneId> {
        let pane_id = crate::shared::apply::pane_of_terminal(&self.state, terminal)?;
        let on = self.on_core.as_mut()?;
        on.ended = Some((pane_id, terminal.clone()));
        on.shared.saw_end(terminal);
        Some(pane_id)
    }

    pub(super) fn still_ended(&self, pane_id: PaneId) -> bool {
        match self.on_core.as_ref().and_then(|on| on.ended.as_ref()) {
            Some((ended, terminal)) if *ended == pane_id => {
                crate::shared::apply::pane_of_terminal(&self.state, terminal) == Some(pane_id)
            }
            _ => true,
        }
    }

    /// Shows a terminal of core in a pane.
    pub(super) fn show_terminal(&mut self, terminal: &TerminalId, pane_id: PaneId) {
        let Some(core) = self.core() else {
            return;
        };
        match core.call("terminal.get", json!({"terminal": terminal.as_str()})) {
            Ok(record) => self.give_terminal(terminal, pane_id, record),
            Err(error) => {
                tracing::debug!(
                    "no terminal for a pane, {}: {}",
                    crate::logging::terminal(terminal.as_str()),
                    crate::logging::known(&error)
                );
                if error.kind == "not_found" {
                    self.tell_ended(terminal);
                }
            }
        }
    }

    /// Keeps what core says of a new terminal until that has its pane.
    fn note_created(&mut self, terminal: &str, kind: &str, data: &Value) {
        let Some(on) = self.on_core.as_mut().filter(|_| crate::engine::has_window()) else {
            return;
        };
        match kind {
            "created" if data["pid"].is_number() && data["cols"].is_number() => {
                on.created.insert(terminal.to_owned(), data.clone());
            }
            "finished" | "removed" | "lost" | "size" | "title" | "restarted" => {
                on.created.remove(terminal);
            }
            _ => {}
        }
    }

    /// Some news were lost.
    fn forget_heard(&mut self) {
        if let Some(on) = &mut self.on_core {
            on.created.clear();
        }
        self.find_leases();
    }

    /// Finds who shows a terminal alone. A window hears of every later change.
    fn find_leases(&mut self) {
        let Some(core) = self.core().filter(|_| crate::engine::has_window()) else {
            return;
        };
        let listed = core.call("doc.list", json!({"prefix": super::held_terminal::LEASE}));
        let leases = listed.ok().map(|answer| {
            let docs = answer["docs"].as_array().into_iter().flatten();
            docs.filter_map(|doc| doc["name"].as_str().map(str::to_owned)).collect()
        });
        if let Some(on) = &mut self.on_core {
            on.leases = leases;
        }
    }

    /// Whether there is, or can be, a document that says who shows this terminal alone.
    pub(super) fn may_have_lease(&self, document: &str) -> bool {
        let leases = self.on_core.as_ref().and_then(|on| on.leases.as_ref());
        leases.is_none_or(|leases| leases.contains(document))
    }

    fn show_terminals(&mut self, added: &[(TerminalId, PaneId)]) {
        let new =
            |(terminal, _): &&(TerminalId, PaneId)| self.terminal_runtimes.get(terminal).is_none();
        let added: Vec<_> = added.iter().filter(new).collect();
        let Some(core) = self.core().filter(|_| !added.is_empty()) else {
            return;
        };
        let known = added.iter().map(|(terminal, pane_id)| {
            let created = &mut self.on_core.as_mut()?.created;
            Some((terminal.clone(), *pane_id, created.remove(terminal.as_str())?))
        });
        if let Some(known) = known.collect::<Option<Vec<_>>>() {
            for (terminal, pane_id, record) in known {
                self.follow_fresh(&terminal);
                self.give_terminal(&terminal, pane_id, record);
                let runtime = self.terminal_runtimes.get(&terminal);
                if let Some(terminal) = runtime.and_then(|runtime| runtime.shared_terminal()) {
                    terminal.leave_size_to_others(true);
                }
            }
            return;
        }
        let mut records = match core.call("terminal.list", json!({})) {
            Ok(mut answer) => match answer["terminals"].take() {
                Value::Array(records) => records,
                _ => Vec::new(),
            },
            Err(error) => {
                crate::logging::core_failed!(error, "no terminals for the panes");
                return;
            }
        };
        for (terminal, pane_id) in added {
            let found = records
                .iter()
                .position(|record| record["address"] == terminal.as_str());
            match found {
                Some(at) => self.give_terminal(terminal, *pane_id, records.swap_remove(at)),
                // Core lists every terminal that isn't over.
                None => {
                    tracing::debug!(
                        "no terminal for a pane, {}",
                        crate::logging::terminal(terminal.as_str())
                    );
                    self.tell_ended(terminal);
                }
            }
        }
    }

    /// Gives a pane its terminal, from core's record.
    pub(super) fn give_terminal(&mut self, terminal: &TerminalId, pane_id: PaneId, record: Value) {
        if self.terminal_runtimes.get(terminal).is_some() {
            return;
        }
        if record["state"] == "finished" {
            self.tell_ended(terminal);
            return;
        }
        if record["pid"].is_null() {
            self.terminal_lost(terminal.clone());
            return;
        }
        // What it says already is no news.
        if let Some(shown) = self.state.terminals.get_mut(terminal) {
            let title = record["title"].as_str().filter(|title| !title.is_empty());
            shown.set_terminal_title(title.map(str::to_owned));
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
                crate::logging::core_failed!(
                    error,
                    "cannot show {}",
                    crate::logging::terminal(terminal.as_str())
                );
            }
        }
    }
}

/// Tells all processes on this core something. Core acts in the order in which it was called.
pub(super) fn emit(core: &Core, message: Value) {
    if crate::engine::has_window() {
        return core.post("events.emit", message);
    }
    // A command ends right after its answer, so this has to be out before.
    if let Err(error) = core.call("events.emit", message) {
        crate::logging::core_failed!(error, "cannot tell the other windows");
    }
}

fn other(error: ChangeError) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

/// Never what was asked before: a repair lists them after it read the layout.
fn list_terminals(core: &Core) -> Result<Value, String> {
    let asked = core.ask("terminal.list", json!({}));
    let list = asked.and_then(|asked| core.hear(&asked));
    list.map(|mut list| list["terminals"].take())
        .map_err(|error| error.to_string())
}

fn live_terminals(all: &Value) -> Vec<LiveTerminal> {
    let all = all.as_array().into_iter().flatten();
    all.filter_map(live_terminal).collect()
}

fn live_terminal(record: &Value) -> Option<LiveTerminal> {
    let id = record["address"].as_str()?;
    // The terminals of other machines are in the list too. Their own layout names them.
    if record["state"] != "live" || id.contains('/') {
        return None;
    }
    Some(LiveTerminal {
        id: id.to_owned(),
        created_ms: record["created_ms"].as_u64().unwrap_or(0),
        cwd: record["foreground"]["cwd"]
            .as_str()
            .or_else(|| record["cwd"].as_str())
            .unwrap_or_default()
            .to_owned(),
        labels: serde_json::from_value(record["labels"].clone()).unwrap_or_default(),
    })
}

/// An empty value takes a label away.
fn label_params(terminal: &str, labels: Labels) -> Value {
    let labels: serde_json::Map<_, _> = labels
        .into_iter()
        .map(|(name, value)| (name.to_owned(), json!(value.unwrap_or_default())))
        .collect();
    json!({"terminal": terminal, "labels": labels})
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
        for terminal in applied.ended {
            // One of the layout only looks away. An overlay in a tab that somebody closed ends.
            self.shutdown_terminal_runtime(terminal);
        }
        self.forget_closed_overlays();
        let added: Vec<_> = applied
            .added
            .iter()
            .map(|(terminal, _)| terminal.clone())
            .collect();
        self.seed_agents(&added);
        self.follow_workspaces();
        self.follow_children();
        self.show_terminals(&applied.added);
    }

    fn publish(&mut self, events: &[LayoutEvent]) {
        self.emit_layout_events(events);
    }

    fn take_emits(&mut self) -> Vec<Emit> {
        self.stage_events()
    }

    fn take_back_emits(&mut self, surely: bool) {
        self.take_back_events(surely);
    }

    fn label(&mut self, changes: Vec<(String, Labels)>) {
        let Some(on) = &self.on_core else {
            return;
        };
        for (terminal, labels) in changes {
            // Without an answer a repair puts them right.
            let _ = on.core.call("terminal.label", label_params(&terminal, labels));
        }
    }

    fn written(&mut self, before: &Layout, after: &Layout) {
        self.give_labels(label_changes(before, after));
    }

    fn kill(&mut self, terminal: &TerminalId) {
        let Some(on) = &mut self.on_core else {
            return;
        };
        let id = terminal.clone();
        if crate::engine::role() == Some(Role::Command) {
            let (done, ended) = std::sync::mpsc::channel();
            on.ending.push((id, ended));
            crate::core::kill(&on.core, terminal.as_str(), move |gone| {
                let _ = done.send(gone);
            });
            return;
        }
        let events = self.event_tx.clone();
        crate::core::kill(&on.core, terminal.as_str(), move |gone| {
            if gone {
                let _ = events.blocking_send(AppEvent::Core(CoreNews::Gone(id)));
            }
        });
    }

    fn gone(&mut self, _killed: Vec<TerminalId>) -> Vec<TerminalId> {
        let Some(on) = &mut self.on_core else {
            return Vec::new();
        };
        // The process of a command ends soon, so it waits for the programs that it ended.
        let until = std::time::Instant::now() + ENDING;
        std::mem::take(&mut on.ending)
            .into_iter()
            .filter(|(_, ended)| {
                ended
                    .recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
                    .unwrap_or(false)
            })
            .map(|(terminal, _)| terminal)
            .collect()
    }
}

fn is_in(layout: &Layout, what: &What, (space, tab, pane): (&apollo_layout::Space, &apollo_layout::Tab, &str)) -> bool {
    match what {
        What::Workspace(id) => space.id == *id,
        What::Tab(id) => tab.id == *id,
        What::Pane(id) => pane == layout.resolve(id),
        What::Detached(_) => false,
    }
}

/// The programs that this ends, or takes out of their panes. What the same write moved before is not
/// in a tab or a workspace any more.
fn members<'a>(layout: &'a Layout, before: &[Intent], intent: &Intent) -> Vec<&'a str> {
    let what = match intent {
        Intent::Close { what, .. } => what.clone(),
        Intent::Detach { pane, .. } => What::Pane(pane.clone()),
        _ => return Vec::new(),
    };
    let is_moved = |pane: &str| {
        let mut moves = before.iter();
        moves.any(|one| matches!(one, Intent::MovePane { pane: moved, .. } if layout.resolve(moved) == pane))
    };
    let all = layout.panes().filter(|(space, tab, id, _)| is_in(layout, &what, (space, tab, id)) && !is_moved(id));
    all.filter_map(|(.., pane)| pane.terminal.as_deref()).collect()
}

/// Each close goes pane by pane: a program that goes on leaves its pane, and a start that is not done
/// keeps its place or finds one in the same workspace.
fn sparing(layout: &Layout, intents: Vec<Intent>, mut goes_on: impl FnMut(&str) -> bool) -> Vec<Intent> {
    let mut spared = Vec::new();
    // What the same write put elsewhere before is not in there any more.
    let mut moved = HashSet::new();
    for intent in intents {
        let Intent::Close { what, named, by, now_ms, .. } = &intent else {
            if let Intent::MovePane { pane, .. } = &intent {
                moved.insert(layout.resolve(pane).to_owned());
            }
            spared.push(intent);
            continue;
        };
        for (space, tab, id, pane) in layout.panes() {
            let starts = layout.pending.values().any(|start| {
                matches!(&start.to, Some(apollo_layout::Spot::Again { pane }) if layout.resolve(pane) == id)
            });
            if !is_in(layout, what, (space, tab, id)) || moved.contains(id) || starts {
                continue;
            }
            let pane_id = id.to_owned();
            spared.push(match pane.terminal.as_deref().is_some_and(&mut goes_on) {
                true => Intent::Detach { pane: pane_id, now_ms: 0 },
                false => Intent::Close {
                    what: What::Pane(pane_id),
                    layout: None,
                    named: named.clone(),
                    by: by.clone(),
                    now_ms: *now_ms,
                },
            });
        }
    }
    spared
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_write_moved_before_is_no_member_of_what_it_closes() {
        let pane = |terminal: &str| json!({"terminal": terminal, "number": 1});
        let value = json!({"schema": 1, "next_ws": 2, "workspaces": [{
            "id": "w1", "cwd": "/repo", "next_tab": 3, "next_pane": 9, "tabs": [{
                "id": "w1:t1", "root": "w1:p1",
                "layout": {"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p2"}},
                "panes": {"w1:p1": pane("t1"), "w1:p2": pane("t2")},
            }],
        }]});
        let layout = Layout::read(value).unwrap();
        let to = apollo_layout::Spot::NewTab { workspace: "w1".into(), name: None, automatic: false, asked_for: None, at: None };
        let leaves = Intent::MovePane { pane: "w1:p2".into(), to };
        let by = apollo_layout::Writer::here("core");
        let close = |what| Intent::Close { what, layout: None, named: None, by: by.clone(), now_ms: 0 };
        let tab = close(What::Tab("w1:t1".into()));
        assert_eq!(members(&layout, &[], &tab), ["t1", "t2"]);
        assert_eq!(members(&layout, &[leaves], &tab), ["t1"]);
        assert_eq!(members(&layout, &[], &Intent::Detach { pane: "w1:p2".into(), now_ms: 0 }), ["t2"]);
    }

    #[test]
    fn a_close_that_spares_agents_keeps_them_and_what_still_starts() {
        let pane = |terminal: &str, number: usize| json!({"terminal": terminal, "number": number});
        let value = json!({"schema": 1, "next_ws": 2, "workspaces": [{
            "id": "w1", "cwd": "/repo", "next_tab": 3, "next_pane": 9, "tabs": [{
                "id": "w1:t1", "root": "w1:p1",
                "layout": {"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {
                    "split": "down", "ratio": 0.5, "first": {"pane": "w1:p2"}, "second": {"pane": "w1:p3"},
                }},
                "panes": {"w1:p1": pane("agent", 1), "w1:p2": pane("shell", 2), "w1:p3": pane("moved", 3)},
            }],
        }]});
        let layout = Layout::read(value).unwrap();
        let writer = || apollo_layout::Writer::here("core");
        let begin = Intent::Begin {
            op: "op-1".into(),
            content: Box::default(),
            to: apollo_layout::Spot::Beside {
                pane: "w1:p2".into(),
                split: apollo_layout::Split::Right,
                ratio: 0.5,
                before: false,
            },
            by: writer(),
            now_ms: 1,
        };
        let layout = layout.apply(&begin).unwrap().layout;
        let close = |programs: &[&str]| Intent::Close {
            what: What::Tab("w1:t1".into()),
            layout: None,
            named: Some(apollo_layout::Named {
                programs: programs.iter().map(|one| (*one).to_owned()).collect(),
                starts: vec!["op-1".into()],
            }),
            by: writer(),
            now_ms: 2,
        };
        let leaves = Intent::MovePane {
            pane: "w1:p3".into(),
            to: apollo_layout::Spot::NewTab {
                workspace: "w1".into(),
                name: None,
                automatic: false,
                asked_for: None,
                at: None,
            },
        };
        let spared = sparing(&layout, vec![leaves, close(&["agent", "shell"])], |terminal| terminal != "shell");
        let after = spared.iter().fold(layout.clone(), |layout, intent| layout.apply(intent).unwrap().layout);
        assert_eq!(after.closing.keys().collect::<Vec<_>>(), ["shell"]);
        assert_eq!(after.detached.iter().map(|one| &one.terminal).collect::<Vec<_>>(), ["agent"]);
        assert!(after.panes().any(|(.., pane)| pane.has("moved")));
        assert!(!after.pending["op-1"].closed, "it can be an agent");
        let started = Intent::Started { op: "op-1".into(), terminal: "new".into(), now_ms: 3 };
        let after = after.apply(&started).unwrap().layout;
        assert!(after.panes().any(|(.., pane)| pane.has("new")) && !after.closing.contains_key("new"));

        // Another program than the person was told of ends nothing.
        let spared = sparing(&layout, vec![close(&["agent"])], |terminal| terminal == "agent");
        let result = spared.iter().try_fold(layout, |layout, intent| Ok::<_, Refused>(layout.apply(intent)?.layout));
        assert_eq!(result.unwrap_err(), Refused::Changed);
    }

    #[test]
    fn an_event_in_two_pieces_is_one_event() {
        let (events, mut told) = tokio::sync::mpsc::channel(8);
        let mut news = News {
            events,
            lines: Lines::default(),
        };
        let layout =
            json!({"method": "event", "params": {"type": "doc", "data": {"name": DOCUMENT, "version": 3}}});
        let missed = json!({"method": "missed", "params": {}});
        let text = format!("{layout}\n{missed}\n{layout}\n");
        let (first, rest) = text.as_bytes().split_at(30);
        let (second, third) = rest.split_at(rest.len() - 5);
        for piece in [first, second, third] {
            news.data(piece);
        }
        let mut heard = Vec::new();
        while let Ok(AppEvent::Core(news)) = told.try_recv() {
            heard.push(format!("{news:?}"));
        }
        assert_eq!(heard, ["Layout(3)", "Missed", "Layout(3)"]);
    }

    #[test]
    fn the_terminals_of_other_machines_are_not_repaired_here() {
        let record = |address: &str, state: &str| {
            json!({"address": address, "state": state, "created_ms": 5, "cwd": "/a",
                   "labels": {"apollo.pane": "w1:p1"}})
        };
        assert_eq!(live_terminal(&record("t7", "live")).unwrap().id, "t7");
        assert!(live_terminal(&record("box/t7", "live")).is_none());
        assert!(live_terminal(&record("t7", "finished")).is_none());
    }
}
