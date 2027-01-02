//! The open windows: each tells where it looks, and a command asks one of them for what only a
//! window can do.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::App;
use crate::api::schema::{Method, PaneTarget, Request};
use crate::detect::{agent_label, Agent};
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::layout::PaneId;
use crate::shared::apply::{has_pane, restore_view, view, View};
use crate::shared::sync::{Clock, SystemClock};
use crate::terminal::TerminalId;

/// Before the name of a window: the document that tells about it. The windows of the Apollo app
/// write `shows`, `focused`, `used_ms` and `expires_ms` of it.
pub(super) const WINDOW: &str = "apollo.window.";
/// `{window, from, request}`: one process asks one window.
pub(super) const ASK_TOPIC: &str = "tui.ask";
/// `{to, id, response, part, parts}`: a part of the answer, as the API gives it.
pub(super) const REPLY_TOPIC: &str = "tui.reply";
const EXPIRES_MS: u64 = 60_000;
const RENEW: Duration = Duration::from_secs(20);
const USED_EVERY: Duration = Duration::from_secs(1);
/// Characters in one part: also when JSON writes six bytes for each, it fits into a topic.
const REPLY_PART: usize = 8 * 1024;
/// How long a command waits for a window.
const PATIENCE: Duration = Duration::from_secs(2);

/// How long the other windows may need after this one until they are back too. The app waits as long.
const ALL_BACK: Duration = Duration::from_secs(2);
/// When this window counts as back although core never told that its document is there.
const BACK_AT_LAST: Duration = Duration::from_secs(10);

/// What a window tells the other processes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct OpenWindow {
    /// `engine::mark` of its process. A window of the app has none.
    #[serde(default)]
    process: String,
    /// The terminals on its screen.
    #[serde(default)]
    shows: Vec<String>,
    /// Those of them that a zoomed pane hides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hides: Vec<String>,
    /// The ids of panes that only this window has, such as an overlay.
    #[serde(default)]
    private: Vec<String>,
    #[serde(default)]
    view: View,
    /// The part of its screen that has panes: x, y, width, height.
    #[serde(default)]
    area: [u16; 4],
    /// Whether its terminal has the focus, if the terminal says so.
    #[serde(default)]
    focused: Option<bool>,
    /// When a person last used it.
    #[serde(default)]
    used_ms: u64,
    /// Whether it calls a person with a sound or a notification of the system.
    #[serde(default = "yes")]
    rings: bool,
    /// The kinds of agents for which it does neither, as `detect::agent_label` names them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    off_for: Vec<String>,
    #[serde(default)]
    expires_ms: u64,
}

fn yes() -> bool {
    true
}

impl OpenWindow {
    fn is_open(&self) -> bool {
        self.expires_ms > SystemClock.now_ms()
            && (self.is_of_app() || crate::engine::runs(&self.process))
    }

    fn is_of_app(&self) -> bool {
        self.process.is_empty()
    }

    fn shows(&self, terminal: &str) -> bool {
        self.shows.iter().any(|shown| shown == terminal)
    }
}

/// This process's window, or the one that this command asks.
#[derive(Default)]
pub(super) struct Windows {
    told: OpenWindow,
    /// It told that nobody sees it: it shows another machine.
    told_hidden: bool,
    version: u64,
    /// Writes whose answers may still come. Nobody waits for them, as only this process writes its
    /// document.
    written: std::collections::VecDeque<crate::core::Asked>,
    renew_at: Option<Instant>,
    /// The connection to core on which this window called a person last.
    connection: u64,
    /// While this window comes back to core: until when it is no more than that.
    back_at: Option<Instant>,
    used: bool,
    used_at: Option<Instant>,
    /// The window that a command found open.
    asks: Option<String>,
    /// What was in front when a command began.
    front: Option<Front>,
    saved: Saved,
    /// The panes that only that window has.
    asks_about: Vec<String>,
    waiting: Vec<Waiting>,
    /// The other open windows, by their documents.
    others: std::collections::HashMap<String, OpenWindow>,
    /// The versions of their documents that came last.
    heard: std::collections::HashMap<String, u64>,
    /// Whether this process hears of every change of those.
    follows: bool,
    next_id: u64,
}

impl Windows {
    pub(super) fn new(connection: u64) -> Self {
        Self {
            connection,
            ..Self::default()
        }
    }
}

/// The tab and the pane where the focus is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Front {
    tab: String,
    pane: String,
}

struct Waiting {
    id: String,
    request_id: String,
    until: Instant,
    /// The parts that came, by their number: calls run side by side in core.
    answer: std::collections::BTreeMap<u64, String>,
    respond_to: std::sync::mpsc::Sender<String>,
}

/// Requests about what a person sees, or that a window keeps for now.
fn needs_window(method: &Method) -> bool {
    matches!(
        method.operation().name,
        "notification.show"
            | "command.invoke"
            | "client.window_title.set"
            | "client.window_title.clear"
            | "server.reload_config"
            | "workspace.focus"
            | "tab.focus"
            | "pane.zoom"
            | "pane.focus"
            | "pane.focus_direction"
            | "pane.scroll"
            | "pane.edit_scrollback"
            | "pane.link.activate"
            | "pane.link.resolve"
            | "pane.path.at"
            | "popup.close"
            | "plugin.pane.open"
            | "plugin.pane.focus"
            | "plugin.pane.close"
            | "agent.focus"
    )
}

/// The pane or the agent that a request is about.
fn subject_of(method: &Method) -> Option<String> {
    let request = serde_json::to_value(method).ok()?;
    let params = &request["params"];
    let subject = params["pane_id"].as_str().or(params["target"].as_str());
    subject.map(str::to_owned)
}

fn view_file() -> std::path::PathBuf {
    crate::session::data_dir().join("view.json")
}

/// Where the last window was.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Saved {
    #[serde(flatten)]
    view: View,
    /// Where it was each time before panes went because their programs ended, oldest first. When the
    /// computer shuts down shells can end before core, and those panes come back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    before: Vec<Before>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Before {
    place: View,
    /// The panes that went. One beside the focused pane takes the zoom with it.
    gone: Vec<String>,
}

impl Saved {
    fn read() -> Self {
        std::fs::read(view_file())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// The view changed from `last`. `ended` are the panes whose programs ended just now.
    fn follow(&mut self, last: View, new: View, ended: &[String]) {
        self.before
            .retain(|before| before.gone.iter().any(|pane| ended.contains(pane)));
        let is_known = |pane: &&String| self.before.iter().any(|one| one.gone.contains(pane));
        let gone: Vec<_> = ended.iter().filter(|pane| !is_known(pane)).cloned().collect();
        if !gone.is_empty() {
            self.before.push(Before { place: last, gone });
        }
        self.view = new;
    }

    /// The place to go back to: that before the first of the panes ended that are back. The one that
    /// a person ended before stays away.
    fn place(self, is_there: impl Fn(&str) -> bool) -> View {
        let is_back = |before: &Before| {
            before.gone.iter().any(|pane| is_there(pane))
                && before.place.panes.iter().all(|pane| is_there(pane))
        };
        let before = self.before.into_iter().rev().take_while(is_back).last();
        before.map_or(self.view, |before| before.place)
    }
}

/// The panes whose programs ended just now, and that core may give back.
fn just_ended() -> Vec<String> {
    let Some(shared) = crate::engine::shared() else {
        return Vec::new();
    };
    let ended = shared.layout().0.ended.into_iter();
    ended
        .filter_map(|entry| Some(entry.place?.pane))
        .collect()
}

/// Keeps where the next window begins.
pub(crate) fn save_view(view: &View) {
    save(&Saved {
        view: view.clone(),
        ..Saved::default()
    });
}

fn save(view: &Saved) {
    let file = view_file();
    // Another window may write at the same time: each writes a file of its own first.
    let new = file.with_extension(format!("json.{}", std::process::id()));
    let saved = serde_json::to_vec(view)
        .map_err(std::io::Error::other)
        .and_then(|bytes| {
            if let Some(folder) = file.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(&new, bytes)?;
            std::fs::rename(&new, &file)
        });
    if saved.is_ok() {
        crate::logging::works("place of this window");
    }
    if let Err(error) = saved {
        crate::logging::failing!(
            "place of this window",
            "the place of this window was not saved: {}",
            crate::logging::known(&error)
        );
    }
}

impl App {
    /// Goes to where a person looks: the open window for a command, else where the last one was.
    pub(crate) fn find_place(&mut self) {
        let window = (crate::engine::role() == Some(Role::Command))
            .then(|| self.window_to_ask(&std::env::var("APC_TERMINAL_ID").unwrap_or_default()))
            .flatten();
        let (asks, place) = match window {
            Some((name, window)) => {
                let [x, y, width, height] = window.area;
                self.state.view.terminal_area = ratatui::layout::Rect::new(x, y, width, height);
                if let Some(windows) = self.windows() {
                    windows.asks_about = window.private;
                }
                (Some(name), window.view)
            }
            None => (None, Saved::read().place(|pane| has_pane(&self.state, pane))),
        };
        restore_view(&mut self.state, &place);
        let place = self.go_somewhere(place);
        self.accept_current_focus_without_events();
        let front = self.front();
        // The layout can have a tab that the place of the window doesn't know yet. That is nothing
        // that a command did.
        let place = match crate::engine::role() {
            Some(Role::Command) => view(&self.state),
            _ => place,
        };
        if let Some(windows) = self.windows() {
            windows.asks = asks;
            windows.front = front;
            windows.told.view = place;
        }
    }

    fn front(&self) -> Option<Front> {
        let at = self.state.active?;
        let workspace = self.state.workspaces.get(at)?;
        Some(Front {
            tab: self.public_tab_id(at, workspace.active_tab)?,
            pane: self.public_pane_id(at, workspace.focused_pane_id()?)?,
        })
    }

    /// When the workspace of a place is gone, or a window was killed before it told where it was:
    /// goes to the pane that this process runs in, else to the first workspace. Gives the place
    /// where this process is now.
    fn go_somewhere(&mut self, place: View) -> View {
        let is_there = |id: &String| self.state.workspaces.iter().any(|one| one.id == *id);
        if self.state.workspaces.is_empty() || place.workspace.as_ref().is_some_and(is_there) {
            return place;
        }
        let terminal = std::env::var(crate::plugin_hooks::TERMINAL_VARIABLE).unwrap_or_default();
        let terminal = crate::terminal::TerminalId::of_core(&terminal);
        let pane = crate::shared::apply::pane_of_terminal(&self.state, &terminal);
        let own = pane.and_then(|pane| Some((self.find_pane(pane)?.0, pane)));
        let at = own.map_or(0, |(at, _)| at);
        self.state.active = Some(at);
        self.state.selected = at;
        if let Some((_, pane)) = own {
            let workspace = &mut self.state.workspaces[at];
            if let Some(tab) = workspace.find_tab_index_for_pane(pane) {
                workspace.active_tab = tab;
                workspace.tabs[tab].layout.focus_pane(pane);
            }
        }
        view(&self.state)
    }

    /// The window that shows this terminal, such as that of a command, else the one used last.
    fn window_to_ask(&self, terminal: &str) -> Option<(String, OpenWindow)> {
        self.open_windows()
            .into_iter()
            .filter(|(_, window)| !window.is_of_app())
            .max_by_key(|(_, window)| (window.shows(terminal), window.used_ms))
    }

    /// The windows that are open now, by the name of their document. A window hears of the others,
    /// so it asks nobody.
    fn open_windows(&self) -> Vec<(String, OpenWindow)> {
        let known = self.windows_seen().filter(|windows| windows.follows);
        let Some(windows) = known else {
            return self.ask_for_windows().0;
        };
        let own = self.window_document().map(|name| (name, &windows.told));
        let others = windows.others.iter().map(|(name, window)| (name.clone(), window));
        own.into_iter()
            .chain(others)
            .filter(|(_, window)| window.is_open())
            .map(|(name, window)| (name, window.clone()))
            .collect()
    }

    /// Asks core for them, and for the version of the document about this window.
    fn ask_for_windows(&self) -> (Vec<(String, OpenWindow)>, u64) {
        let Some(core) = self.core() else {
            return (Vec::new(), 0);
        };
        let names = core
            .call("doc.list", json!({"prefix": WINDOW}))
            .unwrap_or_default();
        let docs = || names["docs"].as_array().into_iter().flatten();
        let open = docs().filter_map(|doc| {
            let name = doc["name"].as_str()?;
            Some((name.to_owned(), self.open_window(name)?))
        });
        let own = self.window_document();
        let version = docs()
            .find(|doc| doc["name"].as_str() == own.as_deref())
            .and_then(|doc| doc["version"].as_u64());
        (open.collect(), version.unwrap_or(0))
    }

    fn open_window(&self, name: &str) -> Option<OpenWindow> {
        let mut doc = self.core()?.call("doc.get", json!({"name": name})).ok()?;
        let window: OpenWindow = serde_json::from_value(doc["value"].take()).ok()?;
        window.is_open().then_some(window)
    }

    /// Looks for the other open windows.
    pub(super) fn find_other_windows(&mut self) {
        let own = self.window_document();
        let (others, version) = self.ask_for_windows();
        if let Some(windows) = self.windows() {
            if windows.written.is_empty() {
                // It outlives a lost line.
                windows.version = version;
            }
            windows.follows = crate::engine::has_window();
            windows.others = others
                .into_iter()
                .filter(|(name, _)| Some(name) != own.as_ref())
                .collect();
        }
        self.lead_left_panes();
    }

    /// Another window told something, or closed. Nothing on this screen waits for what it says.
    pub(super) fn ask_about_window(&mut self, name: String) {
        if self.window_document().as_ref() != Some(&name) {
            return self.read_later(name.clone(), |doc| CoreNews::Window(name, doc));
        }
        // Its own is there again.
        if let Some(at) = self.windows().and_then(|windows| windows.back_at.as_mut()) {
            *at = (*at).min(Instant::now() + ALL_BACK);
        }
    }

    /// Whether this window has its core back only now. The other ones lost it too, and until they
    /// tell about themselves again nobody knows which one calls the person.
    pub(super) fn is_coming_back(&mut self) -> bool {
        let connection = self.core().map(|core| core.connection());
        let (Some(windows), Some(connection)) = (self.windows(), connection) else {
            return false;
        };
        let now = Instant::now();
        // The news of a new connection come in any order.
        if std::mem::replace(&mut windows.connection, connection) != connection {
            windows.back_at = Some(now + BACK_AT_LAST);
        }
        windows.back_at = windows.back_at.filter(|at| now < *at);
        windows.back_at.is_some()
    }

    pub(super) fn back_deadline(&self) -> Option<Instant> {
        self.windows_seen()?.back_at
    }

    /// Reads a document while the main loop goes on, and tells what core has.
    pub(super) fn read_later(
        &self,
        name: String,
        news: impl FnOnce(Box<Value>) -> CoreNews + Send + 'static,
    ) {
        let Some(core) = self.core() else {
            return;
        };
        let events = self.event_tx.clone();
        let asked = crate::thread_spawn::spawn_named("apollo-read-later", move || {
            if let Ok(doc) = core.call("doc.get", json!({"name": name})) {
                let _ = events.blocking_send(AppEvent::Core(news(Box::new(doc))));
            }
        });
        if let Err(error) = asked {
            tracing::debug!("cannot read a document: {error}");
        }
    }

    pub(super) fn hear_window(&mut self, name: &str, mut doc: Value) {
        let Some(windows) = self.windows() else {
            return;
        };
        // Two answers may come in the wrong order.
        let version = doc["version"].as_u64().unwrap_or(0);
        let last = windows.heard.entry(name.to_owned()).or_default();
        if version < *last {
            return;
        }
        *last = version;
        let window = serde_json::from_value::<OpenWindow>(doc["value"].take());
        match window.ok().filter(OpenWindow::is_open) {
            Some(window) => drop(windows.others.insert(name.to_owned(), window)),
            None => {
                windows.others.remove(name);
                self.take_left_sizes();
            }
        }
        self.lead_left_panes();
    }

    fn window_document(&self) -> Option<String> {
        self.my_name().map(|me| format!("{WINDOW}{me}"))
    }

    pub(super) fn is_only_window(&self) -> bool {
        self.windows_seen()
            .is_none_or(|windows| !windows.others.values().any(OpenWindow::is_open))
    }

    pub(super) fn is_shown_elsewhere(&self, terminal: &TerminalId) -> bool {
        self.windows_seen().is_some_and(|windows| {
            let mut others = windows.others.values();
            others.any(|window| window.is_open() && window.shows(terminal.as_str()))
        })
    }

    /// Whether this is a command and a window follows it.
    pub(super) fn points_window(&self) -> bool {
        self.windows_seen()
            .is_some_and(|windows| windows.asks.is_some())
    }

    /// A person did something in this window.
    pub(crate) fn note_window_use(&mut self) {
        if let Some(windows) = self.windows() {
            windows.used = true;
        }
    }

    /// Tells the others about this window when something about it changed.
    pub(super) fn tell_window(&mut self, changed: bool) {
        if crate::engine::role() != Some(Role::Window) {
            return;
        }
        let now = Instant::now();
        let focused = self.state.outer_terminal_focus;
        let viewer = self.has_viewer;
        let due = self.windows().is_some_and(|windows| {
            changed
                || focused != windows.told.focused
                || viewer == windows.told_hidden
                || windows.renew_at.is_none_or(|at| now >= at)
                || (windows.used
                    && windows
                        .used_at
                        .is_none_or(|at| now.duration_since(at) >= USED_EVERY))
        });
        if !due {
            return;
        }
        let area = self.state.view.terminal_area;
        let drawn = self.drawn_terminals();
        let shows = if viewer {
            self.terminals_in_front()
        } else {
            Vec::new()
        };
        let mut window = OpenWindow {
            process: crate::engine::mark(),
            hides: shows
                .iter()
                .filter(|id| !drawn.contains(id))
                .map(ToString::to_string)
                .collect(),
            shows: shows.iter().map(ToString::to_string).collect(),
            focused,
            private: self.private_panes(),
            view: view(&self.state),
            area: [area.x, area.y, area.width, area.height],
            rings: self.rings(),
            off_for: self.off_for(),
            ..OpenWindow::default()
        };
        let Some(name) = self.window_document() else {
            return;
        };
        let Some(windows) = self.windows() else {
            return;
        };
        windows.told_hidden = !viewer;
        window.used_ms = windows.told.used_ms;
        window.expires_ms = windows.told.expires_ms;
        let moved = window.view != windows.told.view;
        let first = windows.renew_at.is_none();
        let renew = windows.renew_at.is_none_or(|at| now >= at);
        if window == windows.told && !windows.used && !renew {
            return;
        }
        let now_ms = SystemClock.now_ms();
        if std::mem::take(&mut windows.used) || windows.told.used_ms == 0 {
            window.used_ms = now_ms;
            windows.used_at = Some(now);
        }
        window.expires_ms = now_ms + EXPIRES_MS;
        windows.renew_at = Some(now + RENEW);
        let last = std::mem::replace(&mut windows.told, window.clone());
        if moved {
            windows
                .saved
                .follow(last.view, window.view.clone(), &just_ended());
            save(&windows.saved);
        }
        if first {
            self.find_other_windows();
        } else if renew {
            // One that crashed told nothing.
            self.lead_left_panes();
        }
        let Some(core) = self.core().filter(|_| crate::engine::tells_window(&name)) else {
            return;
        };
        let Some(windows) = self.windows() else {
            return;
        };
        let mut failed = false;
        while let Some(answer) = windows.written.front().and_then(|write| core.heard(write)) {
            failed |= answer.is_err();
            windows.written.pop_front();
        }
        if failed {
            windows.written.clear();
            // It has another version than this window thinks.
            let doc = core.call("doc.get", json!({"name": name})).ok();
            windows.version = doc.and_then(|doc| doc["version"].as_u64()).unwrap_or(0);
        }
        let write = json!({"name": name, "value": window, "version": windows.version,
                           "ephemeral": true});
        windows.written.extend(core.ask("doc.set", write));
        windows.version += 1;
    }

    /// Core may have started again, which ends the document about this window.
    pub(super) fn tell_window_again(&mut self) {
        if let Some(windows) = self.windows() {
            windows.renew_at = None;
            windows.version = 0;
            windows.written.clear();
            windows.heard.clear();
        }
    }

    fn rings(&self) -> bool {
        self.state.sound.enabled || self.notifies()
    }

    /// Whether it tells a person outside of its own screen.
    fn notifies(&self) -> bool {
        use crate::config::ToastDelivery;
        let delivery = self.state.toast_config.delivery;
        !matches!(delivery, ToastDelivery::Off | ToastDelivery::Apollo)
    }

    fn off_for(&self) -> Vec<String> {
        if !self.rings() || self.notifies() {
            return Vec::new();
        }
        let silent = |agent: &Agent| !self.state.sound.allows(Some(*agent));
        let kinds = Agent::ALL.into_iter().filter(silent);
        kinds.map(|agent| agent_label(agent).to_owned()).collect()
    }

    fn private_panes(&self) -> Vec<String> {
        let mut panes: Vec<_> = self
            .overlay_panes
            .keys()
            .filter_map(|pane_id| self.public_pane_id(self.find_pane(*pane_id)?.0, *pane_id))
            .collect();
        panes.sort();
        panes
    }

    /// Those that the window shows in a tab of another machine.
    fn placed_terminals(&self) -> Vec<TerminalId> {
        let places = self.state.places.iter();
        places
            .filter_map(|place| {
                let mut workspaces = self.state.workspaces.iter();
                workspaces.find_map(|workspace| workspace.terminal_id(place.pane).cloned())
            })
            .collect()
    }

    /// The terminals of the tab in front.
    pub(super) fn terminals_in_front(&self) -> Vec<TerminalId> {
        if !self.state.places.is_empty() {
            return self.placed_terminals();
        }
        self.state
            .active
            .and_then(|at| self.state.workspaces.get(at)?.active_tab())
            .into_iter()
            .flat_map(|tab| tab.panes.iter().filter(|(pane, _)| !tab.layout.is_left_out(**pane)))
            .map(|(_, pane)| pane.attached_terminal_id.clone())
            .filter(|terminal| !terminal.is_showing())
            .chain(self.peeked().cloned())
            .collect()
    }

    /// Those of them that are drawn: a zoomed pane hides the others.
    pub(super) fn drawn_terminals(&self) -> Vec<TerminalId> {
        if !self.state.places.is_empty() {
            return self.placed_terminals();
        }
        let tab = self
            .state
            .active
            .and_then(|at| self.state.workspaces.get(at)?.active_tab());
        tab.into_iter()
            .flat_map(|tab| {
                let shown = tab.zoomed.then(|| tab.layout.focused());
                let panes = tab.panes.iter();
                panes.filter(move |(pane, _)| {
                    shown.is_none_or(|shown| shown == **pane) && !tab.layout.is_left_out(**pane)
                })
            })
            .map(|(_, pane)| pane.attached_terminal_id.clone())
            .filter(|terminal| !terminal.is_showing())
            .collect()
    }

    /// Whether a person sees this terminal in this window.
    pub(super) fn looks_at(&self, id: &TerminalId) -> bool {
        crate::engine::has_window()
            && self.state.outer_terminal_focus != Some(false)
            && self.drawn_terminals().contains(id)
    }

    /// Whether a person sees this terminal in any window, or, when none is open, will see it
    /// first in the next one.
    pub(super) fn is_looked_at(&self, id: &TerminalId) -> bool {
        if self.looks_at(id) {
            return true;
        }
        let windows = self.open_windows();
        if windows.is_empty() {
            return self.opens_with(id);
        }
        windows.iter().any(|(_, window)| {
            window.focused != Some(false)
                && window.shows(id.as_str())
                && !window.hides.iter().any(|hidden| hidden == id.as_str())
        })
    }

    /// Whether this terminal is in the tab that the next window opens with.
    fn opens_with(&self, id: &TerminalId) -> bool {
        let View {
            workspace,
            tabs,
            panes,
            zoomed,
        } = Saved::read().view;
        let in_front = |place: &&crate::workspace::Workspace| Some(&place.id) == workspace.as_ref();
        let Some(place) = self.state.workspaces.iter().find(in_front) else {
            return self.drawn_terminals().contains(id);
        };
        let name = |tab: &crate::workspace::Tab| {
            crate::workspace::public_tab_id_for_number(&place.id, tab.number)
        };
        let tab = place.tabs.iter().find(|tab| tabs.contains(&name(tab)));
        let tab = tab.or_else(|| place.active_tab());
        let is_shown = |tab: &crate::workspace::Tab, pane: PaneId| {
            let public = place.public_pane_number(pane).map(|number| {
                crate::workspace::public_pane_id_for_number(&place.id, number)
            });
            !zoomed.contains(&name(tab)) || public.is_some_and(|public| panes.contains(&public))
        };
        tab.is_some_and(|tab| {
            let mut panes = tab.panes.iter();
            panes.any(|(pane, shown)| shown.attached_terminal_id == *id && is_shown(tab, *pane))
        })
    }

    /// Whether this is the window that acts for all on what `terminal` asks for. The app hears of
    /// that only where it shows the terminal.
    fn acts_for_all(&self, terminal: &str) -> bool {
        let shows = |window: &OpenWindow| window.shows(terminal);
        // One that shows another machine can't act.
        let takes_part = |window: &OpenWindow| {
            !window.shows.is_empty() && (!window.is_of_app() || shows(window))
        };
        self.is_first(takes_part, shows)
    }

    /// Whether this is the window that calls a person for all, about an agent of this kind.
    pub(crate) fn rings_for_all(&self, kind: Option<&str>) -> bool {
        let is_off = |window: &OpenWindow| {
            kind.is_some_and(|kind| window.off_for.iter().any(|off| off == kind))
        };
        self.is_first(|window| window.rings && !is_off(window), |_| false)
    }

    /// Whether this is the first of the windows that take part: the one with the focus, else one
    /// that shows what it is about, else the one used last.
    fn is_first(
        &self,
        takes_part: impl Fn(&OpenWindow) -> bool,
        shows: impl Fn(&OpenWindow) -> bool,
    ) -> bool {
        let first = self
            .open_windows()
            .into_iter()
            .filter(|(_, window)| takes_part(window))
            .max_by_key(|(name, window)| {
                let place = (window.focused == Some(true), shows(window), window.used_ms);
                (place, name.clone())
            });
        let me = self.my_name().map(|me| format!("{WINDOW}{me}"));
        first.is_none_or(|(name, _)| Some(name) == me)
    }

    /// Whether this window does what a program asks of the terminal around it. A popup is only in
    /// its own window.
    pub(crate) fn shows_effects_of(&self, id: &TerminalId) -> bool {
        if self.child(id).is_some() {
            return self.peeked() == Some(id);
        }
        let shared = crate::engine::shared().is_some_and(|shared| {
            let (layout, _) = shared.layout();
            let in_layout = layout
                .panes()
                .any(|(_, _, _, pane)| pane.has(id.as_str()));
            in_layout
                || layout
                    .detached
                    .iter()
                    .any(|entry| entry.terminal == id.as_str())
        });
        if shared {
            self.acts_for_all(id.as_str())
        } else {
            self.terminal_runtimes.get(id).is_some()
        }
    }

    /// Hands a request that needs a window to the open one. Without a window it comes back.
    pub(crate) fn ask_window(
        &mut self,
        message: crate::api::ApiRequestMessage,
    ) -> Option<crate::api::ApiRequestMessage> {
        let has_own = |windows: &Windows| !windows.asks_about.is_empty();
        let subject = subject_of(&message.request.method)
            .filter(|_| self.windows_seen().is_some_and(has_own));
        let about = subject.is_some_and(|subject| {
            let of_window = |windows: &Windows| windows.asks_about.contains(&subject);
            // An agent also has a name and a terminal, which only the window can tell.
            let is_agent = message.request.method.operation().name.starts_with("agent.");
            self.windows_seen().is_some_and(of_window) || is_agent && !self.knows_agent(&subject)
        });
        let asks = if about || needs_window(&message.request.method) {
            self.windows().and_then(|windows| windows.asks.clone())
        } else if let Some(pane) = crate::api::asks_for_scroll(&message.request) {
            // A subscriber goes on while windows open and close.
            self.window_that_shows(pane)
        } else {
            None
        };
        let Some(window) = asks else {
            return Some(message);
        };
        self.ask(&window, message);
        None
    }

    fn knows_agent(&self, target: &str) -> bool {
        self.resolve_agent_target(target).is_ok()
            || self.resolve_detached_agent_index(target).is_ok()
            || self.child_target(target).is_some()
    }

    fn window_that_shows(&self, pane: &str) -> Option<String> {
        let (ws_idx, pane_id) = self.parse_pane_id(pane)?;
        let terminal = self.state.terminal_id_for_pane(ws_idx, pane_id)?;
        let (name, window) = self.window_to_ask(terminal.as_str())?;
        window.shows(terminal.as_str()).then_some(name)
    }

    fn ask(&mut self, window: &str, message: crate::api::ApiRequestMessage) {
        let (Some(core), Some(me)) = (self.core(), self.my_name()) else {
            return;
        };
        let Some(windows) = self.windows() else {
            return;
        };
        windows.next_id += 1;
        let id = format!("{me}-{}", windows.next_id);
        windows.waiting.push(Waiting {
            id: id.clone(),
            request_id: message.request.id.clone(),
            until: Instant::now() + patience(&message.request.method),
            answer: std::collections::BTreeMap::new(),
            respond_to: message.respond_to,
        });
        core.post(
            "events.emit",
            json!({"topic": ASK_TOPIC, "data": {
                "window": window, "from": me, "id": id, "request": message.request,
            }}),
        );
    }

    /// The pane that this command put in front, if a window has to go there too. `focus` says that
    /// the command chose that place, and it isn't only what was left.
    pub(crate) fn follow_in_window(
        &mut self,
        focus: bool,
        respond_to: std::sync::mpsc::Sender<String>,
    ) -> bool {
        let new = view(&self.state);
        let front = self.front();
        let (Some(front), Some(windows)) = (front, self.windows()) else {
            return false;
        };
        if new == windows.told.view {
            return false;
        }
        windows.told.view = new.clone();
        let Some(window) = windows.asks.clone() else {
            save_view(&new);
            return false;
        };
        // Only what is in front counts: the window has its own place in every other tab, and a
        // person can have gone somewhere else since this command began.
        let pane_id = front.pane.clone();
        let last = windows.front.replace(front);
        if last == windows.front {
            return false;
        }
        // When what was in front is gone, the window finds its next place itself.
        if !focus && last.is_some_and(|last| !has_pane(&self.state, &last.pane)) {
            return false;
        }
        self.ask(
            &window,
            crate::api::ApiRequestMessage {
                limit: None,
                request: Request {
                    id: "follow".into(),
                    method: Method::PaneFocus(PaneTarget { pane_id }),
                },
                respond_to,
            },
        );
        true
    }

    /// The answer of a window came.
    pub(super) fn hear_reply(&mut self, mut message: Value) {
        let Some(windows) = self.windows() else {
            return;
        };
        let Some((at, waiting)) = windows
            .waiting
            .iter_mut()
            .enumerate()
            .find(|(_, waiting)| message["id"] == waiting.id.as_str())
        else {
            return;
        };
        if let (Value::String(part), Some(number)) =
            (message["response"].take(), message["part"].as_u64())
        {
            waiting.answer.insert(number, part);
        }
        if message["parts"] == waiting.answer.len() {
            let waiting = windows.waiting.remove(at);
            let _ = waiting
                .respond_to
                .send(waiting.answer.into_values().collect());
        }
    }

    /// Gives up on windows that don't answer.
    pub(super) fn expire_asks(&mut self) {
        let now = Instant::now();
        let Some(windows) = self.windows() else {
            return;
        };
        windows.waiting.retain(|waiting| {
            if now < waiting.until {
                return true;
            }
            let _ = waiting.respond_to.send(super::api::responses::encode_error(
                waiting.request_id.clone(),
                "window_not_answering",
                "the apollo window did not answer",
            ));
            false
        });
    }

    /// A request for this window, as a message whose answer goes back to the one who asked.
    pub(crate) fn asked(&self, mut message: Value) -> Option<crate::api::ApiRequestMessage> {
        let me = self.my_name()?;
        if message["window"] != format!("{WINDOW}{me}") {
            return None;
        }
        let request = serde_json::from_value(message["request"].take())
            .map_err(|error| {
                tracing::debug!(
                    "a request for this window is not readable: {}",
                    crate::logging::known(&error)
                )
            })
            .ok()?;
        let core = self.core()?;
        let (respond_to, response) = std::sync::mpsc::channel::<String>();
        crate::thread_spawn::spawn_named("apollo-window-reply", move || {
            let Ok(response) = response.recv() else {
                return;
            };
            let characters: Vec<char> = response.chars().collect();
            let parts = characters.chunks(REPLY_PART);
            let count = parts.len();
            for (at, part) in parts.enumerate() {
                let part: String = part.iter().collect();
                core.post(
                    "events.emit",
                    json!({"topic": REPLY_TOPIC, "data": {
                        "to": message["from"], "id": message["id"],
                        "response": part, "part": at, "parts": count,
                    }}),
                );
            }
        })
        .ok()?;
        Some(crate::api::ApiRequestMessage {
            limit: None,
            request,
            respond_to,
        })
    }
}

/// Some requests answer late by themselves.
fn patience(method: &Method) -> Duration {
    match method.operation().name {
        "agent.wait" | "agent.prompt" | "agent.start" | "agent.stop" | "agent.read"
        | "agent.reattach" | "agent.message" | "agent.interrupt" => Duration::from_secs(24 * 60 * 60),
        _ => PATIENCE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pane: &str) -> View {
        View {
            panes: vec![pane.into(), "w2:p1".into()],
            ..View::default()
        }
    }

    fn all(panes: &[&str]) -> Vec<String> {
        panes.iter().map(|id| (*id).to_owned()).collect()
    }

    fn zoomed(pane: &str) -> View {
        View {
            zoomed: vec!["w1:t1".into()],
            ..at(pane)
        }
    }

    #[test]
    fn the_place_before_the_shells_ended_is_kept() {
        let mut saved = Saved::default();
        saved.follow(at("w1:p1"), at("w1:p2"), &[]);
        assert_eq!(saved.before, [], "a person went there");
        // The focused one ended, then the one that got the focus.
        saved.follow(at("w1:p2"), at("w1:p3"), &all(&["w1:p2"]));
        saved.follow(at("w1:p3"), at("w1:p4"), &all(&["w1:p2", "w1:p3"]));
        let text = serde_json::to_string(&saved).unwrap();
        let read = || serde_json::from_str::<Saved>(&text).unwrap();
        assert_eq!(read(), saved);
        assert_eq!(read().place(|_| true), at("w1:p2"));
        let gone = ["w1:p2", "w1:p3"];
        assert_eq!(read().place(|pane| !gone.contains(&pane)), at("w1:p4"), "they stay away");
        // Nobody waits for them any more, and a person goes on.
        saved.follow(at("w1:p4"), at("w1:p5"), &[]);
        assert_eq!(saved.before, []);
        saved.follow(at("w1:p5"), at("w1:p6"), &all(&["w1:p9"]));
        assert_eq!(saved.place(|pane| pane != "w1:p9"), at("w1:p6"));
    }

    /// The zoomed pane is the last one of its tab to end.
    #[test]
    fn the_zoom_is_kept_when_the_panes_behind_it_end_first() {
        let mut saved = Saved::default();
        saved.follow(zoomed("w1:p2"), at("w1:p2"), &all(&["w1:p1"]));
        saved.follow(at("w1:p2"), at("w1:p3"), &all(&["w1:p1", "w1:p2"]));
        assert_eq!(saved.place(|_| true), zoomed("w1:p2"));
    }

    /// The last thing that a person does is to end programs. The place after that counts.
    #[test]
    fn what_a_person_ended_just_before_a_shutdown_stays_away() {
        let mut saved = Saved::default();
        // One in front, and then one that nobody sees go.
        saved.follow(zoomed("w1:p3"), at("w1:p2"), &all(&["w1:p3"]));
        saved.follow(at("w1:p2"), zoomed("w1:p2"), &all(&["w1:p3"]));
        let ended = all(&["w1:p3", "w1:p8", "w1:p1"]);
        saved.follow(zoomed("w1:p2"), at("w1:p2"), &ended);
        let ended = all(&["w1:p3", "w1:p8", "w1:p1", "w1:p2"]);
        saved.follow(at("w1:p2"), at("w1:p4"), &ended);
        let away = ["w1:p3", "w1:p8"];
        assert_eq!(saved.place(|pane| !away.contains(&pane)), zoomed("w1:p2"));
    }
}
