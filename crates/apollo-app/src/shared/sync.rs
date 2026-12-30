//! Changing the shared layout: lease, read, apply, change, capture, write.

use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::apply::{apply, pane_of_terminal, restore_view, view, Applied, Channels, Known, View};
use super::capture::{capture, closing};
use super::events::LayoutEvent;
use super::layout::{Extra, Layout, Pending, DOCUMENT};
use super::names;
use super::lease::Owner;
use super::repair::{is_old, repair, LiveTerminal};
use crate::app::state::{AppState, Mode, PaneFocusTarget};
use crate::layout::PaneId;
use crate::terminal::TerminalId;

pub(crate) const LEASE: &str = "apollo.lease.layout";
pub(super) const LEASE_MS: u64 = 15_000;
/// Renew a lease that has less than this left.
const RENEW_BELOW_MS: u64 = 10_000;
/// Give up when others hold the lease one after the other for so long.
const WAIT_MS: u64 = 60_000;
const TRIES: usize = 8;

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

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Lease {
    #[serde(default)]
    pub(super) holder: String,
    #[serde(default)]
    pub(super) epoch: u64,
    #[serde(default)]
    pub(super) expires_ms: u64,
    #[serde(flatten)]
    extra: super::layout::Extra,
}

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

struct Core {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    holder: String,
    /// The layout that the state has, and its version.
    layout: Layout,
    version: u64,
    connection: u64,
    loaded: bool,
    lease: Option<(Lease, u64)>,
    changing: bool,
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
    /// `holder` names this process, and no other one, in the lease.
    pub(crate) fn new(store: Arc<dyn Store>, clock: Arc<dyn Clock>, holder: String) -> Self {
        Self {
            core: Arc::new(Mutex::new(Core {
                store,
                clock,
                holder,
                layout: Layout::default(),
                version: 0,
                connection: 0,
                loaded: false,
                lease: None,
                changing: false,
                before: None,
                started: Vec::new(),
                ops: BTreeSet::new(),
                trouble: None,
                behind: false,
                started_on: None,
                ended: BTreeSet::new(),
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

    /// The same, and `then` runs once after the last write, while nobody else can change the
    /// layout yet.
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
        self.core().layout.pending.contains_key(&hold_entry(pane))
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

    /// Start the program of a new pane, from inside `change`: note `pane` in
    /// `pending`, call `run` with the value for the label `tui.op`, and give
    /// back the terminal. `what` tells the programs of one change apart, such
    /// as command and folder. When the change runs again, the program that
    /// already runs is given back under its new pane id, and the old id finds
    /// that pane.
    pub(crate) fn start(
        &self,
        pane: &str,
        what: &str,
        run: impl FnOnce(&str) -> io::Result<TerminalId>,
    ) -> io::Result<TerminalId> {
        let op = {
            let mut core = self.core();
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
                // Its first program may run and know this id.
                return Err(io::Error::other(format!("the pane id {pane} is used up")));
            }
            let connection = core.connection;
            core.started_on.get_or_insert(connection);
            let mut next = core.layout.clone();
            next.reserve(pane);
            next.pending.insert(
                op.clone(),
                Pending {
                    pane: pane.to_owned(),
                    since_ms: core.clock.now_ms(),
                    content: None,
                    to: None,
                    by: crate::engine::writer(),
                    closed: false,
                    extra: Extra::new(),
                },
            );
            if let Err(trouble) = core.write(next, &[]) {
                core.trouble = Some(trouble);
                return Err(io::Error::other("the layout changed meanwhile"));
            }
            core.ops.insert(op.clone());
            op
        };
        let terminal = match run(&op) {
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
        core.release_lease();
        core.changing = false;
        core.before = None;
        core.started.clear();
        core.ops.clear();
        core.started_on = None;
        core.trouble = None;
        result
    }

    fn rounds<H: Host, R>(
        &self,
        host: &mut H,
        step: &mut impl FnMut(&Self, &mut H) -> Result<Step<R>, ChangeError>,
    ) -> Result<R, ChangeError> {
        for round in 0..TRIES {
            if round > 0 {
                self.core().pause();
            }
            match self.round(host, round > 0, step) {
                Ok(result) => return Ok(result),
                Err(Trouble::Conflict) => {}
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
        self.core().take_lease()?;
        self.fetch(host, again)?;
        // What an earlier round sent never happened.
        host.take_emits();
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
        let emit = host.take_emits();

        let (used, unused) = {
            let mut core = self.core();
            if let Some(trouble) = core.trouble.take() {
                return Err(trouble);
            }
            {
                let before = core.layout.pane_ids();
                let after = next.pane_ids();
                let new = core
                    .started
                    .iter()
                    .filter_map(|started| started.pane.as_ref());
                // A held pane has a new program, or it was closed.
                let settled: BTreeSet<String> = new
                    .cloned()
                    .chain(before.difference(&after).map(|pane| (*pane).to_owned()))
                    .map(|pane| hold_entry(&pane))
                    .collect();
                next.pending
                    .retain(|op, _| !core.ops.contains(op) && !settled.contains(op));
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
        let before = {
            let mut core = self.core();
            let before = core.layout.clone();
            if next != before || !emit.is_empty() {
                core.write(next.clone(), &emit)?;
            }
            core.before = None;
            before
        };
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

    /// Bring the newest layout into the state. `again` also takes back what a
    /// failed round left there.
    fn fetch<H: Host>(&self, host: &mut H, again: bool) -> Result<(), Trouble> {
        let (base, layout) = {
            let mut core = self.core();
            let (value, version, connection) = core
                .store
                .read(DOCUMENT)
                .map_err(|why| Trouble::Error(ChangeError::Store(why)))?;
            if !core.has(version, connection) {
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
                Err(Trouble::Conflict) => {
                    self.core().take_lease()?;
                    self.fetch(host, false)?;
                }
                other => return other,
            }
        }
        Ok(())
    }

    /// Take a change back that didn't get through.
    fn undo<H: Host>(&self, host: &mut H) {
        host.take_emits();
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
            if self.core().take_lease().is_err() || self.fetch(host, false).is_err() {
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
    format!("hold-{}", names::part(pane))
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

    fn write(&mut self, next: Layout, emit: &[Emit]) -> Result<(), Trouble> {
        self.keep_lease()?;
        let value = serde_json::to_value(&next)
            .map_err(|err| Trouble::Error(ChangeError::Store(err.to_string())))?;
        self.version = self.store.set(DOCUMENT, value, self.version, emit)?;
        self.layout = next;
        Ok(())
    }

    /// The programs whose pane has another id than they know, as old id, new
    /// id and terminal, and the terminals that this round has no use for.
    fn settle_started(
        &mut self,
        next: &Layout,
    ) -> (Vec<(String, String, TerminalId)>, Vec<TerminalId>) {
        let named = next.terminals();
        let (used, unused): (Vec<_>, Vec<_>) = std::mem::take(&mut self.started)
            .into_iter()
            .partition(|started| named.contains(started.terminal.as_str()));
        let moved = used
            .iter()
            .filter_map(|started| {
                let new = started.pane.clone()?;
                (new != started.first_pane)
                    .then(|| (started.first_pane.clone(), new, started.terminal.clone()))
            })
            .collect();
        self.started = used;
        let unused = unused.into_iter().map(|started| started.terminal).collect();
        (moved, unused)
    }

    fn pause(&self) {
        self.clock.sleep_ms(5 + self.clock.random() % 40);
    }

    /// Wait until the lease is free, expired or mine, and take it.
    fn take_lease(&mut self) -> Result<(), Trouble> {
        self.lease = None;
        let start = self.clock.now_ms();
        let mut seen = None;
        let mut since = start;
        loop {
            let (value, version) = self
                .store
                .get(LEASE)
                .map_err(|why| Trouble::Error(ChangeError::Store(why)))?;
            let lease: Lease = serde_json::from_value(value).unwrap_or_default();
            let now = self.clock.now_ms();
            if seen != Some(version) {
                seen = Some(version);
                since = now;
            }
            // The holder may have another clock, on another machine. So its
            // lease also ends when nothing happened for as long as it is.
            let free = lease.expires_ms <= now
                || lease.holder == self.holder
                || now.saturating_sub(since) >= LEASE_MS;
            if free {
                let mut mine = lease;
                if mine.holder != self.holder {
                    mine.holder.clone_from(&self.holder);
                    mine.epoch += 1;
                }
                match self.put_lease(mine, version, now + LEASE_MS) {
                    Ok(()) => return Ok(()),
                    Err(SetError::Conflict) => {}
                    Err(err) => return Err(err.into()),
                }
            }
            if now.saturating_sub(start) >= WAIT_MS {
                return Err(Trouble::Error(ChangeError::Busy));
            }
            self.pause();
        }
    }

    fn put_lease(
        &mut self,
        mut lease: Lease,
        version: u64,
        expires_ms: u64,
    ) -> Result<(), SetError> {
        lease.expires_ms = expires_ms;
        let value =
            serde_json::to_value(&lease).map_err(|err| SetError::Failed(err.to_string()))?;
        let version = self.store.set(LEASE, value, version, &[])?;
        self.lease = Some((lease, version));
        Ok(())
    }

    /// Renew the lease when it is getting short. A conflict means that
    /// somebody else took it.
    fn keep_lease(&mut self) -> Result<(), Trouble> {
        let Some((lease, version)) = self.lease.clone() else {
            return Err(Trouble::Conflict);
        };
        let now = self.clock.now_ms();
        if lease.expires_ms < now + RENEW_BELOW_MS {
            self.lease = None;
            self.put_lease(lease, version, now + LEASE_MS)?;
        }
        Ok(())
    }

    /// Give the lease back. It keeps its epoch for the next holder.
    fn release_lease(&mut self) {
        if let Some((lease, version)) = self.lease.take() {
            let _ = self.put_lease(lease, version, 0);
            self.lease = None;
        }
    }
}
