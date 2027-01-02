//! Changing the shared layout: read, apply, change, capture, write. Nothing is locked: a write
//! counts only when nobody wrote since the version that it is based on, else the change runs again
//! on the newer layout.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;

use super::apply::{apply, pane_of_terminal, restore_view, view, Applied, Channels, Known, View};
use super::capture::{capture, closing};
use super::events::LayoutEvent;
use apollo_layout::{Intent, Made, Refused};

use super::layout::{Extra, Layout, Pane, Pending, Spot, DOCUMENT};
use super::names;
use super::lease::Owner;
use super::repair::{
    is_old, label_changes, leaving_labels, repair, start_labels, Labels, LiveTerminal,
};
use crate::app::state::{AppState, Mode, PaneFocusTarget};
use crate::layout::PaneId;
use crate::terminal::TerminalId;

const TRIES: usize = 8;
/// A change of a person or a script goes on for this long when others write at the same time.
const PATIENCE_MS: u64 = 3_000;

/// What of a write still counts in this layout. Somebody can have taken a workspace out of its group, or
/// put it into another one, since the window looked that wants to give it a mark.
pub(crate) fn as_seen<'a>(
    layout: &Layout,
    wanted: &'a crate::protocol::endpoint::EndpointLayoutWrite,
) -> Result<Vec<&'a Intent>, (usize, Refused)> {
    let is_in = |workspace: &str, group: &Option<String>| {
        *group == layout.space(workspace).and_then(|space| space.group()).map(|now| now.id)
    };
    // Also what this write does not change can have to be as it was.
    if !wanted.skips && !wanted.groups.iter().all(|(workspace, group)| is_in(workspace, group)) {
        return Err((0, Refused::Changed));
    }
    let is_as_seen = |intent: &Intent| {
        let Intent::Group { workspace, group: Some(_) } = intent else { return true };
        wanted.groups.get(workspace).is_none_or(|group| is_in(workspace, group))
    };
    Ok(wanted.intents.iter().filter(|intent| is_as_seen(intent)).collect())
}

/// A topic that goes out with a write, so nobody sees one without the other.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Emit {
    pub topic: String,
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SetError {
    /// Somebody wrote since the version that was given.
    Conflict,
    Failed(String),
}

/// The documents of core. `names::is_ephemeral` says how one is written.
pub(crate) trait Store: Send + Sync {
    /// The same as `get`, with the connection that it was read on. Core may have started again
    /// before the next one, and versions from before mean nothing then.
    fn read(&self, name: &str) -> Result<(Value, u64, u64), String> {
        self.get(name).map(|(value, version)| (value, version, 0))
    }
    fn get(&self, name: &str) -> Result<(Value, u64), String>;
    fn set(&self, name: &str, value: Value, version: u64, emit: &[Emit]) -> Result<u64, SetError>;
}

pub(crate) trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
    fn random(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
}

pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        crate::app::current_unix_ms()
    }

    fn random(&self) -> u64 {
        use std::hash::{BuildHasher, Hasher};
        std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
    }

    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// The process around the state.
pub(crate) trait Host {
    fn state(&mut self) -> &mut AppState;
    fn channels(&self) -> Channels;
    /// Panes that only this window has, such as an overlay.
    fn hidden_panes(&self) -> std::collections::HashSet<PaneId> {
        std::collections::HashSet::new()
    }
    /// The state took over a newer layout. Attach and drop runtimes here, and
    /// kill nothing. Other processes have sent `applied.events` already.
    fn applied(&mut self, applied: Applied);
    /// Turn the events of a repair into what `take_emits` gives.
    fn publish(&mut self, events: &[LayoutEvent]);
    /// The events that today's code sent since the last call.
    fn take_emits(&mut self) -> Vec<Emit>;
    /// What was sent in this change didn't happen. When `surely` is false, that isn't known for
    /// what the last `take_emits` gave: the answer to its write can be lost.
    fn take_back_emits(&mut self, surely: bool);
    /// Give terminals these labels. When this comes back, core has them, or can't be reached.
    fn label(&mut self, changes: Vec<(String, Labels)>);
    /// The layout was written. Put the labels of terminals right here.
    fn written(&mut self, before: &Layout, after: &Layout);
    fn kill(&mut self, terminal: &TerminalId);
    /// Those of the killed terminals that are gone now. The others stay in `closing` until
    /// `Shared::ended` or a repair, so that a process that dies leaves no program behind.
    fn gone(&mut self, killed: Vec<TerminalId>) -> Vec<TerminalId> {
        killed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChangeError {
    /// Others kept changing the layout.
    Busy,
    /// The document can't be used, so nothing was written.
    Unreadable(String),
    /// Core didn't answer.
    Store(String),
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("the layout is being changed by others; try again"),
            Self::Unreadable(why) | Self::Store(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ChangeError {}

/// Why a round didn't get through.
enum Trouble {
    Conflict,
    Error(ChangeError),
}

impl From<SetError> for Trouble {
    fn from(err: SetError) -> Self {
        match err {
            SetError::Conflict => Self::Conflict,
            SetError::Failed(why) => Self::Error(ChangeError::Store(why)),
        }
    }
}

/// What was in the state when a change began. A round that isn't written may have taken it away.
struct Before {
    panes: Known,
    overlays: HashSet<PaneId>,
    view: View,
    selected: Option<String>,
    previous_focus: Option<PaneFocusTarget>,
    mode: Mode,
}

impl Before {
    fn of(state: &AppState, overlays: HashSet<PaneId>) -> Self {
        let selected = state.workspaces.get(state.selected);
        Self {
            panes: Known::of(state, &overlays),
            overlays,
            view: view(state),
            selected: selected.map(|workspace| workspace.id.clone()),
            previous_focus: state.previous_pane_focus.clone(),
            mode: state.mode,
        }
    }

    /// Goes back to where the person was, unless an overlay came or went: that isn't in the
    /// layout, so no other round does it again.
    fn restore(&self, state: &mut AppState, overlays: &HashSet<PaneId>) {
        if *overlays != self.overlays {
            return;
        }
        restore_view(state, &self.view);
        let selected = state
            .workspaces
            .iter()
            .position(|workspace| Some(&workspace.id) == self.selected.as_ref());
        state.selected = selected.unwrap_or(state.selected);
        let previous = self.previous_focus.clone();
        state.previous_pane_focus = previous.filter(|focus| {
            let mut workspaces = state.workspaces.iter();
            workspaces.any(|ws| ws.pane_state(focus.pane_id).is_some())
        });
        if !state.workspaces.is_empty() {
            state.mode = self.mode;
        }
    }
}

/// A program that was started in this change.
struct Started {
    what: String,
    /// The pane id that its program knows.
    first_pane: String,
    /// The pane id in the current round; `None` until the round asks for it.
    pane: Option<String>,
    terminal: TerminalId,
}

/// What is known of a pane before its program starts.
#[derive(Debug, Default)]
pub(crate) struct Coming {
    pub to: Option<Spot>,
    /// The name of the tab or workspace that is made for it.
    pub name: Option<String>,
    pub worktree: Option<super::layout::Worktree>,
    /// The mark of the workspace that it becomes a part of.
    pub group: Option<apollo_layout::Group>,
    pub content: Pane,
}

impl Coming {
    fn pane(self, cwd: Option<String>) -> (Option<Spot>, Pane) {
        let mut to = self.to;
        match &mut to {
            Some(Spot::NewTab { name, .. }) => *name = self.name,
            Some(Spot::NewWorkspace { name, worktree, group, .. }) => {
                *name = self.name;
                *worktree = self.worktree;
                *group = self.group.map(Box::new);
            }
            _ => {}
        }
        (to, Pane { cwd, ..self.content })
    }
}

struct Core {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    /// The layout that the state has, and its version.
    layout: Layout,
    version: u64,
    connection: u64,
    /// A copy of it for windows, and of which connection and version.
    copy: Option<((u64, u64), Arc<Layout>)>,
    loaded: bool,
    changing: bool,
    /// The next pane whose program starts.
    coming: Coming,
    /// What this process had before the change that is going on, until that is written.
    before: Option<Before>,
    started: Vec<Started>,
    ops: BTreeSet<String>,
    trouble: Option<Trouble>,
    /// An id is used up that the state doesn't know about.
    behind: bool,
    /// The connection on which the change that is going on started programs.
    started_on: Option<u64>,
    /// Terminals whose program ended by itself.
    ended: BTreeSet<String>,
    /// Those that lost the labels of their pane for a write that did not get in.
    unlabeled: BTreeSet<String>,
}

/// The shared layout as this process sees it. Clones are the same thing.
#[derive(Clone)]
pub(crate) struct Shared {
    core: Arc<Mutex<Core>>,
}

struct Step<R> {
    result: R,
    next: Layout,
    kill: Vec<TerminalId>,
}

impl Shared {
    pub(crate) fn new(store: Arc<dyn Store>, clock: Arc<dyn Clock>) -> Self {
        Self {
            core: Arc::new(Mutex::new(Core {
                store,
                clock,
                layout: Layout::default(),
                version: 0,
                connection: 0,
                copy: None,
                loaded: false,
                changing: false,
                coming: Coming::default(),
                before: None,
                started: Vec::new(),
                ops: BTreeSet::new(),
                trouble: None,
                behind: false,
                started_on: None,
                ended: BTreeSet::new(),
                unlabeled: BTreeSet::new(),
            })),
        }
    }

    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The program of this terminal ended by itself. The change that takes its pane away notes
    /// where it was, and core keeps the terminal for a while: it can come back.
    pub(crate) fn saw_end(&self, terminal: &TerminalId) {
        self.core().ended.insert(terminal.to_string());
    }

    /// Whether a change is going on, so that `start` can be used.
    pub(crate) fn is_changing(&self) -> bool {
        self.core().changing
    }

    /// The layout that the state has, and its version.
    pub(crate) fn layout(&self) -> (Layout, u64) {
        let core = self.core();
        (core.layout.clone(), core.version)
    }

    /// The same for a window, which also has those of other machines. One that did not change is not
    /// copied again.
    pub(crate) fn for_windows(&self) -> Arc<Layout> {
        let mut core = self.core();
        let version = (core.connection, core.version);
        if let Some((_, layout)) = core.copy.as_ref().filter(|(of, _)| *of == version) {
            return layout.clone();
        }
        let layout = Arc::new(core.layout.clone());
        core.copy = Some((version, layout.clone()));
        layout
    }

    /// Whether the state has this version of the layout, or a newer one, as this connection
    /// counts them.
    pub(crate) fn has(&self, version: u64, connection: u64) -> bool {
        let core = self.core();
        core.loaded && connection == core.connection && version <= core.version
    }

    /// Read the layout and bring it into the state if it is another one: at
    /// the start, after an event of the document, and after `missed`. After
    /// `missed`, `events` of the answer are what subscribers didn't hear.
    pub(crate) fn refresh<H: Host>(&self, host: &mut H) -> Result<Applied, ChangeError> {
        let (base, layout) = {
            let mut core = self.core();
            if core.changing {
                return Ok(Applied::default());
            }
            let (value, version, connection) =
                core.store.read(DOCUMENT).map_err(ChangeError::Store)?;
            if core.has(version, connection) {
                return Ok(Applied::default());
            }
            core.take_over(value, version, connection)?
        };
        Ok(self.bring(host, base.as_ref(), &layout))
    }

    /// Run today's code as one change of the shared layout. `intent` runs on
    /// the newest layout; when somebody else wrote in between, it runs again
    /// on theirs. Only its last answer counts. Inside another change it just
    /// runs.
    #[cfg(test)]
    pub(crate) fn change<H: Host, R>(
        &self,
        host: &mut H,
        intent: impl FnMut(&mut H) -> R,
    ) -> Result<R, ChangeError> {
        self.change_then(host, intent, |_, _| {})
    }

    /// The same, and `then` runs once after the last write.
    pub(crate) fn change_then<H: Host, R>(
        &self,
        host: &mut H,
        mut intent: impl FnMut(&mut H) -> R,
        then: impl FnOnce(&mut H, &R),
    ) -> Result<R, ChangeError> {
        if self.core().changing {
            let result = intent(host);
            then(host, &result);
            return Ok(result);
        }
        self.cycle(
            host,
            |shared, host| {
                host.state().closed_whole.clear();
                host.state().keeps_starts = false;
                let result = intent(host);
                let hidden = host.hidden_panes();
                let (last, now_ms, mut ended) = {
                    let mut core = shared.core();
                    let last = core.layout.clone();
                    let named = last.terminals();
                    core.ended
                        .retain(|terminal| named.contains(terminal.as_str()));
                    (last.clone(), core.clock.now_ms(), core.ended.clone())
                };
                let mut next = capture(host.state(), &last, &hidden, now_ms);
                host.state().closed_whole.clear();
                host.state().keeps_starts = false;
                // Core keeps these for a while, so they are not to be forgotten there now.
                ended.retain(|terminal| {
                    next.closing.contains_key(terminal) && !last.closing.contains_key(terminal)
                });
                for terminal in ended {
                    next.closing.remove(&terminal);
                    next.note_ended(&last, &terminal, now_ms);
                }
                let kill = next
                    .closing
                    .keys()
                    .filter(|terminal| !last.closing.contains_key(*terminal))
                    .map(|terminal| TerminalId::from(terminal.as_str()))
                    .collect();
                Ok(Step { result, next, kill })
            },
            then,
        )
    }

    /// Bring the layout and the terminals together: on connect, after
    /// `missed`, when a terminal ended, and from time to time in the helper.
    /// `live` lists the terminals of core that aren't finished.
    pub(crate) fn repair<H: Host>(
        &self,
        host: &mut H,
        mut live: impl FnMut(&mut H) -> Result<Vec<LiveTerminal>, String>,
    ) -> Result<(), ChangeError> {
        if self.core().changing {
            return Ok(());
        }
        self.cycle(
            host,
            |shared, host| {
                let live = live(host).map_err(ChangeError::Store)?;
                let (last, current, now_ms) = {
                    let core = shared.core();
                    (core.layout.clone(), core.renewed_holds(), core.clock.now_ms())
                };
                let repaired = repair(&current, &live, now_ms);
                let applied = shared.bring(host, Some(&last), &repaired.layout);
                let events = applied.events.clone();
                host.applied(applied);
                host.publish(&events);
                Ok(Step {
                    result: (),
                    next: repaired.layout,
                    kill: repaired.kill,
                })
            },
            |_, _| {},
        )
    }

    /// Changes the newest layout by a rule of the crate, for what the state can't say, such as panes
    /// that only the app shows. `intent` is asked again when somebody else wrote in between.
    pub(crate) fn intend<H: Host>(
        &self,
        host: &mut H,
        intent: impl Fn(&Layout) -> Intent,
    ) -> Result<Result<Made, Refused>, ChangeError> {
        let made = self.intend_all(host, |_, layout| Ok(vec![intent(layout)]))?;
        Ok(made.map(|mut made| made.pop().unwrap_or_default()).map_err(|(_, refused)| refused))
    }

    /// The same for several that go into one write. When one is refused, nothing is written: gives
    /// which one.
    pub(crate) fn intend_all<H: Host>(
        &self,
        host: &mut H,
        mut intents: impl FnMut(&mut H, &Layout) -> Result<Vec<Intent>, (usize, Refused)>,
    ) -> Result<Result<Vec<Made>, (usize, Refused)>, ChangeError> {
        if self.core().changing {
            return Err(ChangeError::Busy);
        }
        // A refusal writes nothing, so nobody would say that it is about an old layout.
        let applied = self.refresh(host)?;
        host.applied(applied);
        self.cycle(
            host,
            |shared, host| {
                let last = shared.core().layout.clone();
                let (mut next, mut made, mut kill) = (last.clone(), Vec::new(), Vec::new());
                let wanted = match intents(host, &last) {
                    Ok(wanted) => wanted,
                    Err(refused) => return Ok(Step { result: Err(refused), next: last, kill: Vec::new() }),
                };
                for (at, intent) in wanted.iter().enumerate() {
                    match next.apply(intent) {
                        Ok(done) => {
                            next = done.layout;
                            made.push(done.made);
                            kill.extend(done.kill.iter().map(|id| TerminalId::from(id.as_str())));
                        }
                        Err(refused) => {
                            let result = Err((at, refused));
                            return Ok(Step { result, next: last, kill: Vec::new() });
                        }
                    }
                }
                let applied = shared.bring(host, Some(&last), &next);
                let events = applied.events.clone();
                host.applied(applied);
                host.publish(&events);
                Ok(Step { result: Ok(made), next, kill })
            },
            |_, _| {},
        )
    }

    /// From inside `change`: the programs of `panes` end, but the panes stay. `start` gives them
    /// new ones, or they are closed. They wait as long as `owner` lives.
    pub(crate) fn hold(&self, panes: &[String], owner: &Owner) {
        let mut core = self.core();
        if !core.changing || core.trouble.is_some() {
            return;
        }
        let mut next = core.layout.clone();
        let since_ms = core.clock.now_ms();
        let owner = serde_json::to_value(owner).unwrap_or_default();
        for pane in panes {
            if core.layout.pane_ids().contains(pane.as_str()) {
                next.pending.insert(
                    hold_entry(pane),
                    Pending {
                        pane: pane.clone(),
                        since_ms,
                        content: None,
                        to: None,
                        by: None,
                        closed: false,
                        group: Value::Null,
                        extra: Extra::from_iter([(OWNER.to_owned(), owner.clone())]),
                    },
                );
            }
        }
        if let Err(trouble) = core.write(next, &[]) {
            core.trouble = Some(trouble);
        }
    }

    /// Whether a pane stays without its program, because somebody gives it another one.
    pub(crate) fn is_held(&self, pane: &str) -> bool {
        let layout = &self.core().layout;
        let mut holds = layout.pending.iter().filter(|(op, _)| is_hold(op));
        holds.any(|(_, entry)| layout.resolve(&entry.pane) == pane)
    }

    /// Killed terminals are gone: nobody has to look after them any more.
    pub(crate) fn ended<H: Host>(
        &self,
        host: &mut H,
        terminals: &[TerminalId],
    ) -> Result<(), ChangeError> {
        if self.core().changing {
            return Ok(());
        }
        self.cycle(
            host,
            |shared, _| {
                let mut next = shared.core().layout.clone();
                for terminal in terminals {
                    next.closing.remove(terminal.as_str());
                }
                Ok(Step {
                    result: (),
                    next,
                    kill: Vec::new(),
                })
            },
            |_, _| {},
        )
    }

    /// Tells what is known of the pane whose program starts next. When this process dies in
    /// between, the next one makes the pane from it.
    pub(crate) fn comes(&self, tell: impl FnOnce(&mut Coming)) {
        tell(&mut self.core().coming);
    }

    /// Start the program of a new pane, from inside `change`: note `pane` in `pending`, call `run`
    /// with the labels for it, and give back the terminal. `what` tells the programs of one change
    /// apart, such as command and folder. When the change runs again, the program that already runs
    /// is given back under its new pane id, and the old id finds that pane.
    pub(crate) fn start(
        &self,
        pane: &str,
        what: &str,
        cwd: Option<String>,
        run: impl FnOnce(BTreeMap<String, String>) -> io::Result<TerminalId>,
    ) -> io::Result<TerminalId> {
        let (op, labels) = {
            let mut core = self.core();
            let (to, content) = std::mem::take(&mut core.coming).pane(cwd);
            if !core.changing {
                return Err(io::Error::other("no change of the layout is going on"));
            }
            if core.trouble.is_some() {
                return Err(io::Error::other("the layout changed meanwhile"));
            }
            let running = core
                .started
                .iter_mut()
                .find(|started| started.pane.is_none() && started.what == what);
            if let Some(started) = running {
                started.pane = Some(pane.to_owned());
                return Ok(started.terminal.clone());
            }
            // Pane ids are never used twice, so neither is this.
            let op = format!("op-{}", names::part(pane));
            if core.layout.pending.contains_key(&op) && !core.ops.contains(&op) {
                if core.layout.pane_ids().contains(pane) {
                    // Another process gives this pane its next program: wait until it is there.
                    core.trouble = Some(Trouble::Conflict);
                    return Err(io::Error::other("the layout changed meanwhile"));
                }
                // Its first program may run and know this id.
                return Err(io::Error::other(format!("the pane id {pane} is used up")));
            }
            let connection = core.connection;
            core.started_on.get_or_insert(connection);
            let mut next = core.layout.clone();
            let home = pane.split_once(':').and_then(|(workspace, _)| next.space(workspace));
            let group = match (&home, &to) {
                (None, Some(Spot::NewWorkspace { group: Some(group), .. })) => {
                    serde_json::to_value(group).unwrap_or_default()
                }
                _ => home.map(|home| home.group.clone()).unwrap_or_default(),
            };
            next.reserve(pane);
            next.pending.insert(
                op.clone(),
                Pending {
                    pane: pane.to_owned(),
                    since_ms: core.clock.now_ms(),
                    content: Some(Box::new(content)),
                    to,
                    by: crate::engine::writer(),
                    closed: false,
                    group,
                    extra: Extra::new(),
                },
            );
            // Also a plain shell waits for this: what it reads at its start can do real work, and
            // after a refused write it would run once more.
            if let Err(trouble) = core.write(next, &[]) {
                core.trouble = Some(trouble);
                return Err(io::Error::other("the layout changed meanwhile"));
            }
            core.ops.insert(op.clone());
            let labels = start_labels(&core.layout, &op);
            (op, labels)
        };
        let terminal = match run(labels) {
            Ok(terminal) => terminal,
            Err(error) => {
                let mut core = self.core();
                core.behind = true;
                if !surely_failed(&error) {
                    // It may run. Its entry stays, and a repair finds it by its label.
                    core.ops.remove(&op);
                }
                return Err(error);
            }
        };
        self.core().started.push(Started {
            what: what.to_owned(),
            first_pane: pane.to_owned(),
            pane: Some(pane.to_owned()),
            terminal: terminal.clone(),
        });
        Ok(terminal)
    }

    fn cycle<H: Host, R>(
        &self,
        host: &mut H,
        mut step: impl FnMut(&Self, &mut H) -> Result<Step<R>, ChangeError>,
        then: impl FnOnce(&mut H, &R),
    ) -> Result<R, ChangeError> {
        self.core().changing = true;
        let result = self.rounds(host, &mut step);
        match &result {
            Ok(result) => then(host, result),
            Err(_) => self.undo(host),
        }
        let mut core = self.core();
        core.changing = false;
        core.before = None;
        core.started.clear();
        core.ops.clear();
        core.started_on = None;
        core.trouble = None;
        core.coming = Coming::default();
        // A repair gives them back when the change failed.
        core.unlabeled.clear();
        result
    }

    fn rounds<H: Host, R>(
        &self,
        host: &mut H,
        step: &mut impl FnMut(&Self, &mut H) -> Result<Step<R>, ChangeError>,
    ) -> Result<R, ChangeError> {
        let mut waited = 0;
        for round in 0.. {
            if round > 0 {
                waited += self.core().pause();
            }
            match self.round(host, round > 0, step) {
                Ok(result) => return Ok(result),
                Err(Trouble::Conflict) if waited < PATIENCE_MS => {}
                Err(Trouble::Conflict) => break,
                Err(Trouble::Error(err)) => return Err(err),
            }
        }
        Err(ChangeError::Busy)
    }

    fn round<H: Host, R>(
        &self,
        host: &mut H,
        again: bool,
        step: &mut impl FnMut(&Self, &mut H) -> Result<Step<R>, ChangeError>,
    ) -> Result<R, Trouble> {
        // Every new layout is told. If this one is not the newest, nothing is written, and the next
        // round reads it: so most changes need no answer before they begin.
        let newest = !again && self.core().loaded;
        self.fetch(host, again, newest)?;
        if again {
            self.label_again(host);
        }
        // What an earlier round sent never happened.
        host.take_back_emits(true);
        self.look_as_before(host);
        {
            let mut core = self.core();
            core.trouble = None;
            for started in &mut core.started {
                started.pane = None;
            }
            // Others thought that this process was gone, and gave a program a pane or ended it.
            // It isn't started again, and what a person sees of it stays.
            let named = core.layout.terminals();
            let taken = core.started.iter().any(|started| {
                let terminal = started.terminal.as_str();
                named.contains(terminal) || core.layout.closing.contains_key(terminal)
            });
            if taken {
                return Err(Trouble::Error(ChangeError::Busy));
            }
        }
        let Step {
            result,
            mut next,
            mut kill,
        } = step(self, host).map_err(Trouble::Error)?;
        if let Some(trouble) = self.core().trouble.take() {
            return Err(trouble);
        }
        let emit = host.take_emits();

        let (used, unused) = {
            let core = self.core();
            {
                let before = core.layout.pane_ids();
                let after = next.pane_ids();
                let new = core
                    .started
                    .iter()
                    .filter_map(|started| started.pane.as_ref());
                // A held pane has a new program, or it was closed. One that moved is still held.
                let closed = before
                    .difference(&after)
                    .filter(|pane| !after.contains(next.resolve(pane)));
                let settled: BTreeSet<&str> =
                    new.map(String::as_str).chain(closed.copied()).collect();
                let is_settled = |pane: &str| {
                    let ids = [pane, core.layout.resolve(pane), next.resolve(pane)];
                    ids.iter().any(|id| settled.contains(id))
                };
                let over: Vec<String> = next
                    .pending
                    .iter()
                    .filter(|(op, entry)| {
                        core.ops.contains(*op) || is_hold(op) && is_settled(&entry.pane)
                    })
                    .map(|(op, _)| op.clone())
                    .collect();
                for op in over {
                    next.pending.remove(&op);
                }
            }
            let (used, unused) = core.settle_started(&next);
            let now_ms = core.clock.now_ms();
            for terminal in &unused {
                next.closing.insert(terminal.to_string(), closing(now_ms));
            }
            (used, unused)
        };
        // They end like the others: only when it is written.
        kill.extend(unused);
        for (old, new, terminal) in used {
            // Its program knows the id of an earlier round.
            if let Some(pane) = pane_of_terminal(host.state(), &terminal) {
                let aliases = &mut host.state().public_pane_id_aliases;
                aliases.insert(old.clone(), pane);
            }
            next.add_moved(old, new);
        }
        let before = self.core().layout.clone();
        if next != before || !emit.is_empty() {
            // Whoever repairs gives a program its pane again by its label. When this process dies
            // after the write, one that has no place any more must not have it.
            let now_ms = self.core().clock.now_ms();
            let leaves = leaving_labels(&before, &next, now_ms);
            if !leaves.is_empty() {
                host.label(leaves.clone());
            }
            let written = self.core().write_surely(next.clone(), &emit);
            if let Err(trouble) = written {
                let left = leaves.into_iter().map(|(terminal, _)| terminal);
                self.core().unlabeled.extend(left);
                return Err(trouble);
            }
        }
        self.core().before = None;
        if next != before {
            host.written(&before, &next);
        }
        for terminal in &kill {
            host.kill(terminal);
        }
        let gone = host.gone(kill);
        // The change is written. If this fails, a repair does it later.
        let _ = self.forget_closing(host, &gone);
        Ok(result)
    }

    /// Gives back the labels that a round took which was not written. Only the layout that was read
    /// after it says who still has a pane, and which: another client can have changed that.
    fn label_again<H: Host>(&self, host: &mut H) {
        let back = {
            let mut core = self.core();
            let unlabeled = std::mem::take(&mut core.unlabeled);
            if unlabeled.is_empty() {
                return;
            }
            let mut labels = label_changes(&Layout::default(), &core.layout);
            labels.retain(|(terminal, _)| unlabeled.contains(terminal));
            labels
        };
        host.label(back);
    }

    /// Bring the newest layout into the state. `again` also takes back what a failed round left
    /// there. `newest` says that it is the one that the state has.
    fn fetch<H: Host>(&self, host: &mut H, again: bool, newest: bool) -> Result<(), Trouble> {
        let (base, layout) = {
            let mut core = self.core();
            let read = if newest {
                None
            } else {
                let (value, version, connection) = core
                    .store
                    .read(DOCUMENT)
                    .map_err(|why| Trouble::Error(ChangeError::Store(why)))?;
                (!core.has(version, connection)).then_some((value, version, connection))
            };
            if let Some((value, version, connection)) = read {
                core.take_over(value, version, connection)
                    .map_err(Trouble::Error)?
            } else if again || std::mem::take(&mut core.behind) {
                (Some(core.layout.clone()), core.layout.clone())
            } else {
                return Ok(());
            }
        };
        let applied = self.bring(host, base.as_ref(), &layout);
        host.applied(applied);
        Ok(())
    }

    fn bring<H: Host>(&self, host: &mut H, base: Option<&Layout>, layout: &Layout) -> Applied {
        let hidden = host.hidden_panes();
        let channels = host.channels();
        let mut core = self.core();
        let before = core.before.as_mut().map(|before| &mut before.panes);
        let applied = apply(host.state(), base, layout, &hidden, before.as_deref(), &channels);
        if let Some(before) = before {
            before.add(Known::of(host.state(), &hidden));
        }
        applied
    }

    /// Each round starts where the person was before the first one.
    fn look_as_before<H: Host>(&self, host: &mut H) {
        let hidden = host.hidden_panes();
        let state = host.state();
        match &mut self.core().before {
            Some(before) => before.restore(state, &hidden),
            none => *none = Some(Before::of(state, hidden)),
        }
    }

    /// Remove killed terminals from `closing`.
    fn forget_closing<H: Host>(&self, host: &mut H, closed: &[TerminalId]) -> Result<(), Trouble> {
        for _ in 0..TRIES {
            let written = {
                let mut core = self.core();
                let mut next = core.layout.clone();
                for terminal in closed {
                    next.closing.remove(terminal.as_str());
                }
                if next == core.layout {
                    return Ok(());
                }
                core.write(next, &[])
            };
            match written {
                Err(Trouble::Conflict) => self.fetch(host, false, false)?,
                other => return other,
            }
        }
        Ok(())
    }

    /// Take a change back that didn't get through.
    fn undo<H: Host>(&self, host: &mut H) {
        host.take_back_emits(false);
        let (layout, started, ops) = {
            let mut core = self.core();
            if !core.loaded {
                return;
            }
            let started: Vec<TerminalId> = core.started.drain(..).map(|s| s.terminal).collect();
            (core.layout.clone(), started, std::mem::take(&mut core.ops))
        };
        let applied = self.bring(host, Some(&layout), &layout);
        host.applied(applied);
        self.look_as_before(host);
        if started.is_empty() && ops.is_empty() {
            return;
        }
        for _ in 0..TRIES {
            // Without the newest layout nobody knows whether a program has its pane: the last
            // write can be there though its answer was lost. A repair looks after it then.
            if self.fetch(host, false, false).is_err() {
                return;
            }
            let (written, left) = {
                let mut core = self.core();
                if core.started_on != Some(core.connection) {
                    // Core started again, perhaps from an older layout: somebody may have seen
                    // these programs in their panes. A repair gives them places.
                    return;
                }
                let named = core.layout.terminals();
                let left: Vec<TerminalId> = started
                    .iter()
                    .filter(|terminal| !named.contains(terminal.as_str()))
                    .cloned()
                    .collect();
                let now_ms = core.clock.now_ms();
                let mut next = core.layout.clone();
                next.pending.retain(|op, _| !ops.contains(op));
                for terminal in &left {
                    next.closing
                        .entry(terminal.to_string())
                        .or_insert_with(|| closing(now_ms));
                }
                if next == core.layout {
                    return;
                }
                (core.write(next, &[]), left)
            };
            match written {
                Ok(()) => {
                    for terminal in &left {
                        host.kill(terminal);
                    }
                    let gone = host.gone(left);
                    let _ = self.forget_closing(host, &gone);
                    return;
                }
                Err(Trouble::Conflict) => {}
                Err(Trouble::Error(_)) => return,
            }
        }
    }

    /// Since when the oldest program that was started or ended is not settled.
    pub(crate) fn unsettled_since(&self) -> Option<u64> {
        let core = self.core();
        let pending = core.layout.pending.values().map(|entry| entry.since_ms);
        let ended = core.layout.ended.iter().map(|entry| entry.since_ms);
        pending
            .chain(core.layout.closing.values().map(|entry| entry.since_ms))
            .chain(ended)
            .min()
    }
}

/// Whether a program that was to start certainly doesn't run.
fn surely_failed(error: &io::Error) -> bool {
    crate::core::CoreError::inside(error).is_none_or(|error| !error.may_have_started())
}

/// The field of a held pane with the `Owner`.
const OWNER: &str = "owner";

/// The entry of `pending` for a pane whose program ends while the pane stays.
fn hold_entry(pane: &str) -> String {
    format!("{HOLD}{}", names::part(pane))
}

const HOLD: &str = "hold-";

fn is_hold(op: &str) -> bool {
    op.starts_with(HOLD)
}

impl Core {
    /// The layout, in which panes are held from now on if their owner still works.
    fn renewed_holds(&self) -> Layout {
        let mut layout = self.layout.clone();
        let now_ms = self.clock.now_ms();
        for entry in layout.pending.values_mut() {
            let owner = entry.extra.get(OWNER).cloned();
            let owner = owner.and_then(|owner| serde_json::from_value::<Owner>(owner).ok());
            if is_old(entry.since_ms, now_ms)
                && owner.is_some_and(|owner| owner.lives(&*self.store, &*self.clock))
            {
                entry.since_ms = now_ms;
            }
        }
        layout
    }

    /// Whether the state has this version already.
    fn has(&self, version: u64, connection: u64) -> bool {
        self.loaded && version == self.version && connection == self.connection
    }

    /// Take a document as the layout of the state. The caller applies it.
    fn take_over(
        &mut self,
        value: Value,
        version: u64,
        connection: u64,
    ) -> Result<(Option<Layout>, Layout), ChangeError> {
        let layout = Layout::read(value).map_err(|err| ChangeError::Unreadable(err.to_string()))?;
        let base = std::mem::replace(&mut self.layout, layout.clone());
        let base = self.loaded.then_some(base);
        self.version = version;
        self.connection = connection;
        self.loaded = true;
        Ok((base, layout))
    }

    /// One step of a change. What it notes has to be there when the next step begins, so it failed
    /// when its answer is lost.
    fn write(&mut self, mut next: Layout, emit: &[Emit]) -> Result<(), Trouble> {
        next.mark(self.clock.random());
        self.version = self.set(&next, emit)?;
        self.layout = next;
        Ok(())
    }

    /// The end of a change. It is done when its mark is in the layout, also when its answer is lost.
    fn write_surely(&mut self, mut next: Layout, emit: &[Emit]) -> Result<(), Trouble> {
        let mark = next.mark(self.clock.random());
        match self.set(&next, emit) {
            Ok(version) => self.version = version,
            // The version stays the old one: others can have written since, so the next write is
            // refused, and what they did is read then.
            Err(Trouble::Error(_)) if self.got_in(&mark) => {}
            Err(trouble) => return Err(trouble),
        }
        self.layout = next;
        Ok(())
    }

    fn set(&self, next: &Layout, emit: &[Emit]) -> Result<u64, Trouble> {
        let value = serde_json::to_value(next)
            .map_err(|err| Trouble::Error(ChangeError::Store(err.to_string())))?;
        Ok(self.store.set(DOCUMENT, value, self.version, emit)?)
    }

    fn got_in(&self, mark: &str) -> bool {
        let read = self.store.read(DOCUMENT).ok();
        let layout = read.and_then(|(value, ..)| Layout::read(value).ok());
        layout.is_some_and(|layout| layout.has_mark(mark))
    }

    /// The programs whose pane has another id than they know, as old id, new
    /// id and terminal, and the terminals that this round has no use for.
    fn settle_started(
        &self,
        next: &Layout,
    ) -> (Vec<(String, String, TerminalId)>, Vec<TerminalId>) {
        let named = next.terminals();
        let (used, unused): (Vec<_>, Vec<_>) = self
            .started
            .iter()
            .partition(|started| named.contains(started.terminal.as_str()));
        let moved = used
            .iter()
            .filter_map(|started| {
                let new = started.pane.clone()?;
                (new != started.first_pane)
                    .then(|| (started.first_pane.clone(), new, started.terminal.clone()))
            })
            .collect();
        let unused = unused.iter().map(|started| started.terminal.clone());
        let unused = unused.collect();
        (moved, unused)
    }

    /// Waits a moment, and says how long.
    fn pause(&self) -> u64 {
        let ms = 5 + self.clock.random() % 40;
        self.clock.sleep_ms(ms);
        ms
    }
}
