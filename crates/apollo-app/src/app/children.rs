//! Programs that the panes started with `apc run`. They have no place in the layout: a person
//! finds the agents among them under the agent that started them, looks at one over the tab, and
//! can give it a tab.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::json;

use super::state::{DetachedTerminalState, PopupPaneState};
use super::terminal_targets::is_id;
use super::{App, AppState, Mode};
use crate::api::schema::{AgentInfo, AgentStarter, AgentStatus, Method, StartedAgentInfo};
use crate::detect::AgentState;
use crate::layout::PaneId;
use crate::popup_size::PopupSize;
use crate::protocol::endpoint::Starter;
use crate::protocol::{ClientShellPeek, PeekState};
use crate::shared::apply::pane_of_terminal;
use crate::shared::records::Records;
use crate::shared::sync::{Clock, SystemClock};
use crate::terminal::{Facts, TerminalId, TerminalState};

/// The label of a program that goes on without the one that started it. Apollo App gives it too.
const UNTIED: &str = "apollo.untied";
/// A command of a person's own over the tabs of one window of the app. It ends with its view.
const POPUP_OF_APP: &str = "apollo.popup";
/// The part of the panes that the card over them takes.
const PEEK_SIZE: PopupSize = PopupSize::Percent(90);
/// Whoever started whom is not followed any further.
const CHAIN_MAX: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Child {
    pub terminal_id: TerminalId,
    /// What its screen and its box are known by here. It keeps this in a tab.
    pub pane_id: PaneId,
    /// Who started it, who started that one, and so on. The last one is in the layout.
    pub starters: Vec<TerminalId>,
}

/// The card over the tab, which stays until a person closes it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct Peek {
    /// How its program was called last, which agent it was, and who started it.
    name: String,
    agent: Option<String>,
    starter: String,
}

impl PopupPaneState {
    /// Whether it still shows a program that ended or has a tab now.
    pub(crate) fn is_over(&self, state: &AppState) -> bool {
        let shown = |child: &Child| child.terminal_id == self.terminal_id;
        self.peek.is_some() && !state.children.iter().any(shown)
    }
}

/// An agent without a pane, as the lists show it.
pub(crate) struct ChildAgent {
    pub info: AgentInfo,
    /// The next agent above it, or the pane where a person started it.
    pub starter: Starter,
    /// It lives on when that one ends.
    pub goes_on: bool,
    /// The one where it all began runs on another machine.
    pub is_from_far: bool,
}

/// The cores that the core of this process has names for. It says a starter on one of them with
/// that name. Only a helper with such a starter makes it worth asking.
static KNOWN_CORES: Mutex<KnownCores> = Mutex::new(KnownCores::new());

struct KnownCores {
    ids: BTreeMap<String, String>,
    /// The names that core was asked about, and answered.
    answered: BTreeSet<String>,
    /// Those that somebody asks about now.
    asking: BTreeSet<String>,
}

impl KnownCores {
    const fn new() -> Self {
        Self { ids: BTreeMap::new(), answered: BTreeSet::new(), asking: BTreeSet::new() }
    }

    /// Whether one of these is new. Then whoever asked here asks core.
    fn takes(&mut self, names: &BTreeSet<String>) -> bool {
        let is_new = names.iter().any(|name| !self.answered.contains(name) && !self.asking.contains(name));
        if is_new {
            self.asking.extend(names.iter().cloned());
        }
        is_new
    }
}

/// Asks until there is an answer, with a longer and longer pause: without it a helper would stand
/// below nobody, and a close of its starter would not name it.
fn learn_cores(
    known: &Mutex<KnownCores>,
    names: BTreeSet<String>,
    mut ask: impl FnMut() -> Option<BTreeMap<String, String>>,
    mut pause: impl FnMut(Duration),
) {
    let mut wait = Duration::from_secs(1);
    let ids = loop {
        match ask() {
            Some(ids) => break ids,
            None => pause(wait),
        }
        wait = (wait * 2).min(Duration::from_secs(30));
    };
    let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
    known.ids = ids;
    known.asking.retain(|name| !names.contains(name));
    known.answered.extend(names);
}

pub(super) fn known_cores() -> BTreeMap<String, String> {
    KNOWN_CORES.lock().unwrap_or_else(PoisonError::into_inner).ids.clone()
}

/// The name of a core in the address of a starter, if it is not its id.
fn name_of_core(starter: &str) -> Option<&str> {
    let (core, _) = starter.split_once('/')?;
    let is_id = core.len() == 32 && core.bytes().all(|byte| byte.is_ascii_hexdigit());
    (!is_id).then_some(core)
}

/// Whether this terminal runs on the machine of another core: then its id comes first, or the name
/// that the core here has for it.
fn is_far(id: &str) -> bool {
    id.contains('/')
}

/// The pane that shows a terminal, or the id that a child has in place of one.
pub(super) fn pane_showing(state: &AppState, id: &TerminalId) -> Option<PaneId> {
    let child = |child: &&Child| child.terminal_id == *id;
    pane_of_terminal(state, id).or_else(|| Some(state.children.iter().find(child)?.pane_id))
}

/// Who started `id`, up to the first one with a place, or on another machine. None when that way ends somewhere else.
fn starters(records: &Records, id: &str, placed: &HashSet<&str>) -> Option<Vec<TerminalId>> {
    let mut found = Vec::new();
    let mut record = records.get(id)?;
    while found.len() < CHAIN_MAX {
        let parent = record.parent.as_deref()?;
        found.push(TerminalId::of_core(parent));
        if placed.contains(parent) || is_far(parent) {
            return Some(found);
        }
        record = records.get(parent).filter(|record| record.pid.is_some())?;
    }
    None
}

/// All programs without a place that those with one started, in the order of their start.
fn children(records: &Records, state: &AppState) -> Vec<Child> {
    let panes = state
        .workspaces
        .iter()
        .flat_map(|workspace| &workspace.tabs);
    let panes = panes.flat_map(|tab| tab.panes.values());
    let placed: HashSet<&str> = panes
        .map(|pane| pane.attached_terminal_id.as_str())
        .chain(
            state
                .detached_terminals
                .iter()
                .map(|entry| entry.terminal_id.as_str()),
        )
        .collect();
    let mut found: Vec<Child> = records
        .iter()
        .filter(|(id, record)| record.pid.is_some() && !placed.contains(id))
        .filter(|(_, record)| record.label(POPUP_OF_APP).is_none())
        .filter_map(|(id, _)| {
            let known = state
                .children
                .iter()
                .find(|child| child.terminal_id.as_str() == id);
            Some(Child {
                terminal_id: TerminalId::of_core(id),
                starters: starters(records, id, &placed)?,
                pane_id: known.map_or_else(PaneId::alloc, |child| child.pane_id),
            })
        })
        .collect();
    // Core counts its terminals.
    found.sort_by_key(|child| {
        let id = child.terminal_id.as_str();
        (id.len(), id.to_owned())
    });
    found
}

impl App {
    pub(crate) fn child(&self, id: &TerminalId) -> Option<&Child> {
        self.state
            .children
            .iter()
            .find(|child| child.terminal_id == *id)
    }

    /// The child that a request means, by its terminal or its name.
    pub(super) fn child_target(&self, target: &str) -> Option<TerminalId> {
        let mut ids = self.state.children.iter().map(|child| &child.terminal_id);
        if is_id(target) {
            return ids.find(|id| id.as_str() == target).cloned();
        }
        let named = |id: &&TerminalId| self.shown_name(id).as_deref() == Some(target);
        let mut found = ids.filter(named);
        // A name that two have means neither.
        found.next().filter(|_| found.next().is_none()).cloned()
    }

    /// The name of an agent in the lists: the one it has here, or the one its starter gave.
    pub(super) fn shown_name(&self, id: &TerminalId) -> Option<String> {
        let given = self.state.terminals.get(id)?.agent_name.clone();
        given.or_else(|| self.name_from_starter(id))
    }

    /// Asks core which machines have these names, until it says so once for each name.
    fn ask_who_has(&self, names: BTreeSet<String>) {
        let Some(core) = self.core().filter(|_| !names.is_empty()) else { return };
        if !KNOWN_CORES.lock().unwrap_or_else(PoisonError::into_inner).takes(&names) {
            return;
        }
        let (dirty, notify) = (self.render_dirty.clone(), self.render_notify.clone());
        let given_back = names.clone();
        let asks = move || {
            let ask = || {
                let answer = core.call("machine.list", json!({})).ok()?;
                let machines = answer["machines"].as_array()?.iter();
                let named = |machine: &serde_json::Value| {
                    let text = |key: &str| machine[key].as_str().map(str::to_owned);
                    Some((text("name")?, text("id").filter(|id| !id.is_empty())?))
                };
                Some(machines.filter_map(named).collect())
            };
            learn_cores(&KNOWN_CORES, names, ask, std::thread::sleep);
            dirty.request_generic();
            notify.notify_one();
        };
        if crate::thread_spawn::spawn_named("apollo-cores", asks).is_err() {
            let mut known = KNOWN_CORES.lock().unwrap_or_else(PoisonError::into_inner);
            known.asking.retain(|name| !given_back.contains(name));
        }
    }

    /// Finds the programs that the panes started, and forgets those that ended.
    pub(super) fn follow_children(&mut self) {
        let Some(on) = &mut self.on_core else { return };
        on.look_for_orphans = true;
        let next = children(&on.agents.records, &self.state);
        let starters = next.iter().filter_map(|child| child.starters.last());
        let names: BTreeSet<String> =
            starters.filter_map(|id| name_of_core(id.as_str())).map(str::to_owned).collect();
        self.ask_who_has(names);
        if next == self.state.children {
            return;
        }
        let homes = self.state.children.iter();
        let homes: Vec<_> = homes
            .filter_map(|child| Some((child.terminal_id.clone(), self.home_of(child)?)))
            .collect();
        if let Some(on) = &mut self.on_core {
            on.homes.extend(homes);
        }
        let before = std::mem::replace(&mut self.state.children, next);
        for child in before {
            let id = &child.terminal_id;
            if self.child(id).is_some() || pane_of_terminal(&self.state, id).is_some() {
                continue;
            }
            if self.peeked() == Some(id) {
                continue;
            }
            self.state.terminals.remove(id);
            self.terminal_runtimes.remove(id);
        }
        let new: Vec<TerminalId> = self
            .state
            .children
            .iter()
            .map(|child| child.terminal_id.clone())
            .filter(|id| !self.state.terminals.contains_key(id))
            .collect();
        for id in new {
            let terminal = TerminalState::new(id.clone(), "/".into());
            self.state.terminals.insert(id.clone(), terminal);
            self.follow_child(&id);
        }
        self.look_at_names();
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
    }

    fn look_at_names(&mut self) {
        if let Some(on) = &mut self.on_core {
            on.agents.look_at_names();
        }
    }

    /// Brings what is known about a child into the state. Nobody is told: who started it looks
    /// after it. A question of it is told by whoever calls this.
    pub(super) fn follow_child(&mut self, id: &TerminalId) {
        let (Some(on), Some(terminal)) = (&self.on_core, self.state.terminals.get_mut(id)) else {
            return;
        };
        let Some(record) = on.agents.record(id.as_str()) else {
            return;
        };
        let look = |terminal: &TerminalState| {
            let shown = terminal.effective_presentation();
            (
                (
                    terminal.state,
                    terminal.effective_agent_label().map(str::to_owned),
                ),
                (
                    (terminal.agent_name.clone(), terminal.names.clone()),
                    terminal.terminal_title_stripped(),
                ),
                (shown.title, shown.display_agent, shown.state_labels),
                terminal.metadata_tokens.clone(),
            )
        };
        let before = look(terminal);
        terminal.set_terminal_title(Some(record.title.clone()).filter(|title| !title.is_empty()));
        if let Some(front) = &record.front {
            terminal.cwd = front.cwd.clone().into();
        }
        terminal.follow(&Facts {
            agent: &on.agents.document(id.as_str()),
            record,
            names: &on.agents.names,
            metadata: &on.agents.metadata_of(id.as_str()),
            now_ms: SystemClock.now_ms(),
        });
        let after = look(terminal);
        if before.0 != after.0 {
            let seq = &mut self.state.next_agent_state_change_seq;
            *seq = record.status_ms.max(*seq + 1);
            terminal.last_agent_state_change_seq = Some(*seq);
        }
        self.note_peek(id);
        if before != after {
            self.look_at_names();
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
    }

    fn is_agent(&self, id: &TerminalId) -> bool {
        let terminal = self.state.terminals.get(id);
        terminal.is_some_and(TerminalState::is_agent_terminal)
    }

    /// The agents among the children. Each comes after the one that started it.
    /// The programs without a pane that end when these do.
    pub(crate) fn children_that_end_with(&self, ends: &HashSet<TerminalId>) -> Vec<TerminalId> {
        let children = self.state.children.iter().filter(|child| !self.goes_on(child));
        let below = children.filter(|child| child.starters.iter().any(|starter| ends.contains(starter)));
        below.map(|child| child.terminal_id.clone()).collect()
    }

    pub(crate) fn child_agents(&self) -> Vec<ChildAgent> {
        let children = self.state.children.iter();
        children
            .filter(|child| self.is_agent(&child.terminal_id))
            .filter_map(|child| {
                Some(ChildAgent {
                    info: self.child_info(&child.terminal_id)?,
                    starter: self.starter_of(child)?,
                    goes_on: self.goes_on(child),
                    is_from_far: child.starters.last().is_some_and(|id| is_far(id.as_str())),
                })
            })
            .collect()
    }

    /// The same for commands.
    pub(super) fn started_agents(&self) -> Vec<StartedAgentInfo> {
        let children = self.child_agents().into_iter();
        children
            .map(|child| StartedAgentInfo {
                agent: child.info,
                starter: AgentStarter {
                    id: child.starter.id,
                    name: child.starter.name,
                },
            })
            .collect()
    }

    pub(super) fn is_from_far(&self, id: &TerminalId) -> bool {
        let first = self.child(id).and_then(|child| child.starters.last());
        first.is_some_and(|first| is_far(first.as_str()))
    }

    /// The next agent above a child, or the pane where a person started it.
    fn starter_of(&self, child: &Child) -> Option<Starter> {
        self.starter(self.programs_up_to_starter(child).last()?)
    }

    fn programs_up_to_starter<'a>(&self, child: &'a Child) -> &'a [TerminalId] {
        let starters = &child.starters;
        let agent = starters.iter().position(|id| self.is_agent(id));
        &starters[..agent.map_or(starters.len(), |at| at + 1)]
    }

    /// Whether a child, or a program between it and its starter, does not end with the one that
    /// started it.
    fn goes_on(&self, child: &Child) -> bool {
        let Some(on) = &self.on_core else { return false };
        let up = self.programs_up_to_starter(child);
        let below = up.len().saturating_sub(1);
        let mut links = std::iter::once(&child.terminal_id).chain(&up[..below]);
        links.any(|id| {
            let record = on.agents.record(id.as_str());
            record.is_some_and(|record| !record.ends_with_parent)
        })
    }

    fn starter(&self, id: &TerminalId) -> Option<Starter> {
        if is_far(id.as_str()) {
            // Only a window that has both machines knows what it is called.
            return Some(Starter { id: id.to_string(), name: id.to_string() });
        }
        let pane = pane_of_terminal(&self.state, id);
        let pane = pane.and_then(|pane| self.public_pane_id(self.find_pane(pane)?.0, pane));
        Some(Starter {
            id: pane.unwrap_or_else(|| id.to_string()),
            name: self.name_of(id)?,
        })
    }

    /// Its name where the workspace is on the screen already.
    pub(super) fn short_name_of(&self, id: &TerminalId) -> Option<String> {
        let names = self.state.terminals.get(id)?.shown_names();
        names.map(|names| names.short).or_else(|| self.name_of(id))
    }

    pub(super) fn name_of(&self, id: &TerminalId) -> Option<String> {
        let terminal = self.state.terminals.get(id)?;
        if let Some(names) = terminal.shown_names() {
            return Some(names.agent);
        }
        let given = terminal
            .agent_name
            .clone()
            .or_else(|| self.name_from_starter(id));
        let name = given.or_else(|| terminal.manual_label.clone());
        let shown = || terminal.effective_presentation().display_agent;
        let label = || terminal.effective_agent_label().map(str::to_owned);
        Some(
            name.or_else(shown)
                .or_else(label)
                .unwrap_or_else(|| "a shell".to_owned()),
        )
    }

    /// What an agent was called by the one that started it, for one without a name here.
    pub(super) fn name_from_starter(&self, id: &TerminalId) -> Option<String> {
        let record = self.on_core.as_ref()?.agents.record(id.as_str())?;
        record.name.clone().filter(|_| record.parent.is_some())
    }

    /// The workspace that a child belongs to: that of the pane where it all began.
    fn home_of(&self, child: &Child) -> Option<String> {
        let first = child.starters.last()?;
        if is_far(first.as_str()) {
            // The part here of the workspace that it has the mark of.
            let record = self.on_core.as_ref()?.agents.record(child.terminal_id.as_str())?;
            let group = record.label(apollo_layout::GROUP_LABEL)?;
            let shared = self.layout_for_windows()?;
            let mut parts = shared.layout.workspaces.iter();
            let part = parts.find(|space| space.group().is_some_and(|mark| mark.id == group))?;
            return Some(part.id.clone());
        }
        let pane_id = pane_of_terminal(&self.state, first)?;
        if let Some((ws_idx, _)) = self.find_pane(pane_id) {
            return Some(self.public_workspace_id(ws_idx));
        }
        let mut detached = self.state.detached_terminals.iter();
        detached
            .find(|entry| entry.terminal_id == *first)?
            .origin_workspace_id
            .clone()
    }

    pub(super) fn child_info(&self, id: &TerminalId) -> Option<AgentInfo> {
        let child = self.child(id)?;
        let terminal = self.state.terminals.get(id)?;
        let mut info = self.info_without_pane(terminal, self.home_of(child).unwrap_or_default());
        info.agent_status = match terminal.state {
            AgentState::Idle => AgentStatus::Idle,
            AgentState::Working => AgentStatus::Working,
            AgentState::Blocked => AgentStatus::Blocked,
            AgentState::Unknown => AgentStatus::Unknown,
        };
        info.name = info.name.or_else(|| self.name_from_starter(id));
        info.focused = self.peeked() == Some(id);
        Some(info)
    }

    /// Who started an agent that a person gave a pane, while that one still runs.
    pub(crate) fn starter_of_kept(&self, id: &str) -> Option<Starter> {
        let records = &self.on_core.as_ref()?.agents.records;
        records.get(id)?.label(UNTIED)?;
        let mut parent = records.get(id)?.parent.as_deref()?;
        for _ in 0..CHAIN_MAX {
            let starter = TerminalId::of_core(parent);
            let record = records.get(parent).filter(|record| record.pid.is_some())?;
            if pane_showing(&self.state, &starter).is_some() {
                return self.starter(&starter);
            }
            parent = record.parent.as_deref()?;
        }
        None
    }

    /// The program of an agent that goes back under its starter when it loses its pane.
    pub(super) fn kept_child(&self, target: &str) -> Option<TerminalId> {
        let id = TerminalId::of_core(&self.resolve_agent_target(target).ok()?.terminal_id);
        self.starter_of_kept(id.as_str()).map(|_| id)
    }

    /// Whether a program ends together with the one that started it. One that goes on alone comes
    /// back with core, as every pane does.
    pub(super) fn tie(&mut self, id: &TerminalId, ties: bool) {
        // Whoever sees the label can rely on it.
        if self.outlives(id, !ties) {
            self.say_untied(id, !ties);
        }
    }

    /// Whether core says that this program goes on without its starter, or ends with it again.
    pub(super) fn outlives(&mut self, id: &TerminalId, goes_on: bool) -> bool {
        let keep = json!({"terminal": id.as_str(), "keep": goes_on, "outlive_parent": goes_on});
        self.tell_about(id, "terminal.keep", keep)
    }

    /// The label says that it has a place of its own. On one without a pane it would let a repair of
    /// the other client tie it to its starter again, so it comes after the pane.
    pub(super) fn say_untied(&mut self, id: &TerminalId, is_untied: bool) -> bool {
        let untied = if is_untied { "1" } else { "" };
        let label = json!({"terminal": id.as_str(), "labels": {UNTIED: untied}});
        self.tell_about(id, "terminal.label", label)
    }

    fn tell_about(&mut self, id: &TerminalId, method: &str, params: serde_json::Value) -> bool {
        let Some(core) = self.core() else { return false };
        match core.call(method, params) {
            Ok(record) => {
                self.take_record(&record);
                true
            }
            Err(error) => {
                crate::logging::core_failed!(
                    error,
                    "core doesn't know whether {} goes on alone",
                    crate::logging::terminal(id.as_str())
                );
                false
            }
        }
    }

    /// Makes a child an agent without a pane, which can get one. True when it is one now.
    pub(super) fn adopt_child(&mut self, id: &TerminalId) -> bool {
        let children = &mut self.state.children;
        let Some(at) = children.iter().position(|child| child.terminal_id == *id) else {
            return false;
        };
        let home = self.home_of(&self.state.children[at]);
        let child = self.state.children.remove(at);
        self.state
            .detached_terminals
            .push(without_pane(child, home));
        true
    }

    /// Takes the pane away from an agent that then is under its starter again. False when it has
    /// none.
    pub(super) fn release_child(&mut self, id: &TerminalId) -> bool {
        let has_starter = self.starter_of_kept(id.as_str()).is_some();
        if has_starter {
            self.state.released.insert(id.clone());
        }
        has_starter
    }

    /// The agents that go on without a place because the program that started them is gone.
    fn orphans(&self) -> Vec<TerminalId> {
        let Some(on) = &self.on_core else {
            return Vec::new();
        };
        let (layout, _) = on.shared.layout();
        let records = &on.agents.records;
        let lives = |id: &str| records.get(id).is_some_and(|record| record.pid.is_some());
        let candidates = records.iter().filter(|(id, record)| {
            let starter = record.parent.as_deref();
            record.pid.is_some()
                && !record.ends_with_parent
                && record.label(POPUP_OF_APP).is_none()
                && starter.is_some_and(|starter| !is_far(starter) && !lives(starter))
                && !layout.closing.contains_key(*id)
        });
        let ids = candidates.map(|(id, _)| TerminalId::of_core(id));
        ids.filter(|id| pane_showing(&self.state, id).is_none())
            .filter(|id| {
                let mut terminal = TerminalState::new(id.clone(), "/".into());
                self.look_at(id, &mut terminal);
                terminal.is_agent_terminal()
            })
            .collect()
    }

    /// Takes over what is known about a program.
    fn look_at(&self, id: &TerminalId, terminal: &mut TerminalState) {
        let Some(on) = &self.on_core else { return };
        if let Some(record) = on.agents.record(id.as_str()) {
            terminal.follow(&Facts {
                agent: &on.agents.document(id.as_str()),
                record,
                names: &on.agents.names,
                metadata: &on.agents.metadata_of(id.as_str()),
                now_ms: SystemClock.now_ms(),
            });
        }
    }

    /// Gives agents that lost their starter a place among those without a pane.
    pub(super) fn place_orphans(&mut self) {
        let leads = self.leads();
        let Some(on) = &mut self.on_core else { return };
        if !leads || !std::mem::take(&mut on.look_for_orphans) {
            return;
        }
        for id in self.orphans() {
            let home = self.on_core.as_mut().and_then(|on| on.homes.remove(&id));
            if let Some(core) = self.core() {
                core.post("terminal.keep", json!({"terminal": id.as_str(), "keep": true}));
            }
            let _ = self.change_layout(|app| {
                let on = app.on_core.as_ref();
                let runs = on
                    .and_then(|on| on.agents.record(id.as_str()))
                    .is_some_and(|record| record.pid.is_some());
                if !runs || pane_showing(&app.state, &id).is_some() {
                    return;
                }
                let terminal = TerminalState::new(id.clone(), "/".into());
                app.state.terminals.entry(id.clone()).or_insert(terminal);
                let child = Child {
                    terminal_id: id.clone(),
                    pane_id: PaneId::alloc(),
                    starters: Vec::new(),
                };
                app.state
                    .detached_terminals
                    .push(without_pane(child, home.clone()));
                app.follow_folder_of(&id);
            });
            self.seed_agents(std::slice::from_ref(&id));
        }
    }

    fn follow_folder_of(&mut self, id: &TerminalId) {
        let front = self
            .on_core
            .as_ref()
            .and_then(|on| on.agents.record(id.as_str())?.front.clone());
        if let (Some(front), Some(terminal)) = (front, self.state.terminals.get_mut(id)) {
            terminal.cwd = front.cwd.into();
        }
    }

    /// The child in the card over the tab.
    pub(super) fn peeked(&self) -> Option<&TerminalId> {
        let popup = self.state.popup_pane.as_ref();
        let popup = popup.filter(|popup| popup.peek.is_some())?;
        Some(&popup.terminal_id)
    }

    /// How a child is called now. A program that is no agent any more keeps what it had.
    fn peek_at(&self, id: &TerminalId) -> Option<Peek> {
        let child = self.child(id).filter(|_| self.is_agent(id))?;
        let label = self.state.terminals.get(id)?.effective_agent_label();
        Some(Peek {
            name: self.name_of(id)?,
            agent: label.map(str::to_owned),
            starter: self.starter_of(child)?.name,
        })
    }

    fn note_peek(&mut self, id: &TerminalId) {
        if self.peeked() != Some(id) {
            return;
        }
        if let (Some(now), Some(popup)) = (self.peek_at(id), &mut self.state.popup_pane) {
            popup.peek = Some(now);
        }
    }

    /// What the card over the tab says about its program.
    pub(crate) fn shown_peek(&self) -> Option<ClientShellPeek> {
        let popup = self.state.popup_pane.as_ref()?;
        let last = popup.peek.as_ref()?;
        let id = &popup.terminal_id;
        let state = match self.state.terminals.get(id) {
            _ if popup.is_over(&self.state) => match pane_of_terminal(&self.state, id) {
                Some(_) => PeekState::HasTab,
                None => PeekState::Ended,
            },
            Some(terminal) if terminal.is_agent_terminal() => match terminal.state {
                AgentState::Idle => PeekState::Idle,
                AgentState::Working => PeekState::Working,
                AgentState::Blocked => PeekState::Blocked,
                AgentState::Unknown => PeekState::Unknown,
            },
            _ => PeekState::NoAgent,
        };
        let now = self.peek_at(id).unwrap_or_else(|| last.clone());
        Some(ClientShellPeek {
            name: now.name,
            agent: now.agent,
            starter: now.starter,
            state,
        })
    }

    /// Shows a child in a card over the tab.
    pub(super) fn open_peek(&mut self, id: &TerminalId) -> Result<AgentInfo, &'static str> {
        let Some(pane_id) = self.child(id).map(|child| child.pane_id) else {
            return Err("this agent is gone");
        };
        self.close_peek();
        if self.state.popup_pane.is_some() {
            return Err("a popup is open");
        }
        if self.terminal_runtimes.get(id).is_none() {
            self.show_terminal(id, pane_id);
        }
        if self.terminal_runtimes.get(id).is_none() {
            return Err("this agent can't be shown");
        }
        let peek = self.peek_at(id).ok_or("no agent runs there now")?;
        self.state.popup_pane = Some(PopupPaneState {
            pane_id,
            terminal_id: id.clone(),
            width: Some(PEEK_SIZE),
            height: Some(PEEK_SIZE),
            peek: Some(peek),
        });
        self.state.mode = Mode::Terminal;
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
        self.child_info(id).ok_or("this agent is gone")
    }

    /// Whoever goes somewhere else looks away from the card.
    pub(crate) fn leave_peek_for(&mut self, method: &Method) {
        let goes = match method {
            Method::PaneFocus(target) => self.child_target(&target.pane_id).is_none(),
            Method::AgentFocus(target) => self.child_target(&target.target).is_none(),
            Method::WorkspaceFocus(_) | Method::TabFocus(_) | Method::PaneFocusDirection(_) => true,
            Method::WorkspaceCreate(params) => params.focus,
            Method::WorkspaceAddPart(params) => params.focus,
            Method::TabCreate(params) => params.focus,
            Method::PaneSplit(params) => params.focus,
            Method::AgentReattach(params) => params.focus,
            Method::TabJoin(params) => params.focus,
            Method::PaneStep(params) => params.focus,
            _ => false,
        };
        if goes {
            self.close_peek();
        }
    }

    pub(crate) fn close_peek(&mut self) -> bool {
        self.peeked().is_some() && self.close_popup_pane()
    }
}

fn without_pane(child: Child, home: Option<String>) -> DetachedTerminalState {
    DetachedTerminalState {
        terminal_id: child.terminal_id,
        pane_id: child.pane_id,
        origin_public_pane_id: None,
        origin_public_pane_id_aliases: Vec::new(),
        origin_workspace_id: home,
        origin_tab_label: None,
        seen: true,
        detached_at_unix_ms: super::agents::current_unix_ms(),
        was: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_of_a_machine_is_asked_about_until_core_answers() {
        let known = Mutex::new(KnownCores::new());
        let names = BTreeSet::from(["hawk".to_owned()]);
        let takes = || known.lock().unwrap().takes(&names);
        assert!(takes());
        assert!(!takes(), "somebody asks already");
        let (mut left, mut pauses) = (2, Vec::new());
        let ask = || {
            assert!(!takes());
            left -= 1;
            (left < 0).then(|| BTreeMap::from([("hawk".into(), "1f".into())]))
        };
        learn_cores(&known, names.clone(), ask, |pause| pauses.push(pause.as_secs()));
        assert_eq!(pauses, [1, 2], "a call that failed is no answer");
        assert_eq!(known.lock().unwrap().ids["hawk"], "1f");
        assert!(!takes(), "it is known");
        assert!(known.lock().unwrap().takes(&BTreeSet::from(["owl".to_owned()])));
    }

    #[test]
    fn a_name_is_told_from_an_id() {
        assert_eq!(name_of_core("hawk/t1"), Some("hawk"));
        assert_eq!(name_of_core("fc6c89df8ae41e0bab925af581f66e6c/t1"), None);
        assert_eq!(name_of_core("t1"), None);
    }
}
