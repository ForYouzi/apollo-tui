//! Programs that the panes started with `apc run`. They have no place in the layout: a person
//! finds the agents among them under the agent that started them, looks at one over the tab, and
//! can give it a tab.

use std::collections::HashSet;

use serde_json::json;

use super::state::{DetachedTerminalState, PopupPaneState};
use super::terminal_targets::is_id;
use super::{App, AppState, Mode};
use crate::api::schema::{AgentInfo, AgentStatus, Method};
use crate::detect::AgentState;
use crate::layout::PaneId;
use crate::popup_size::PopupSize;
use crate::protocol::endpoint::Starter;
use crate::shared::apply::pane_of_terminal;
use crate::shared::records::Records;
use crate::shared::sync::{Clock, SystemClock};
use crate::terminal::{Facts, TerminalId, TerminalState};

/// The label of a program that goes on without the one that started it. Apollo App gives it too.
const UNTIED: &str = "apollo.untied";
/// A command of a person's own over the tabs of one window of the app. It ends with its view.
const POPUP_OF_APP: &str = "apollo.popup";
/// The part of the panes that the box over them takes.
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

/// An agent without a pane, as the lists show it.
pub(crate) struct ChildAgent {
    pub info: AgentInfo,
    /// The next agent above it, or the pane where a person started it.
    pub starter: Starter,
}

/// The pane that shows a terminal, or the id that a child has in place of one.
pub(super) fn pane_showing(state: &AppState, id: &TerminalId) -> Option<PaneId> {
    let child = |child: &&Child| child.terminal_id == *id;
    pane_of_terminal(state, id).or_else(|| Some(state.children.iter().find(child)?.pane_id))
}

/// Who started `id`, up to the first one with a place. None when that way ends somewhere else.
fn starters(records: &Records, id: &str, placed: &HashSet<&str>) -> Option<Vec<TerminalId>> {
    let mut found = Vec::new();
    let mut record = records.get(id)?;
    while found.len() < CHAIN_MAX {
        let parent = record.parent.as_deref()?;
        found.push(TerminalId::of_core(parent));
        if placed.contains(parent) {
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
        let named = |child: &&Child| {
            let terminal = self.state.terminals.get(&child.terminal_id);
            !is_id(target)
                && terminal.is_some_and(|terminal| terminal.agent_name.as_deref() == Some(target))
        };
        let children = &self.state.children;
        let found = children
            .iter()
            .find(|child| child.terminal_id.as_str() == target)
            .or_else(|| children.iter().find(named))?;
        Some(found.terminal_id.clone())
    }

    /// Finds the programs that the panes started, and forgets those that ended.
    pub(super) fn follow_children(&mut self) {
        let Some(on) = &self.on_core else { return };
        let next = children(&on.agents.records, &self.state);
        if next == self.state.children {
            return;
        }
        let before = std::mem::replace(&mut self.state.children, next);
        for child in before {
            let id = &child.terminal_id;
            if self.child(id).is_some() || pane_of_terminal(&self.state, id).is_some() {
                continue;
            }
            self.note_orphan(&child);
            if self.peeked() == Some(id) {
                self.close_popup_pane();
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
    /// after it.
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
                    terminal.agent_name.clone(),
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
        if before != after {
            self.look_at_names();
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
    }

    /// The agents among the children. Each comes after the one that started it.
    pub(crate) fn child_agents(&self) -> Vec<ChildAgent> {
        let is_agent = |id: &TerminalId| {
            let terminal = self.state.terminals.get(id);
            terminal.is_some_and(TerminalState::is_agent_terminal)
        };
        let children = self.state.children.iter();
        children
            .filter(|child| is_agent(&child.terminal_id))
            .filter_map(|child| {
                let starter = child.starters.iter().find(|id| is_agent(id));
                let starter = starter.or(child.starters.last())?;
                Some(ChildAgent {
                    info: self.child_info(&child.terminal_id)?,
                    starter: self.starter(starter)?,
                })
            })
            .collect()
    }

    fn starter(&self, id: &TerminalId) -> Option<Starter> {
        let pane = pane_of_terminal(&self.state, id);
        let pane = pane.and_then(|pane| self.public_pane_id(self.find_pane(pane)?.0, pane));
        Some(Starter {
            id: pane.unwrap_or_else(|| id.to_string()),
            name: self.name_of(id)?,
        })
    }

    fn name_of(&self, id: &TerminalId) -> Option<String> {
        let terminal = self.state.terminals.get(id)?;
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
        let started = self.child(id).is_some() || record.label(UNTIED).is_some();
        record.name.clone().filter(|_| started)
    }

    /// The workspace that a child belongs to: that of the pane where it all began.
    fn home_of(&self, child: &Child) -> Option<String> {
        let first = child.starters.last()?;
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

    /// Whether a program ends together with the one that started it.
    pub(super) fn tie(&mut self, id: &TerminalId, ties: bool) {
        let Some(core) = self.core() else { return };
        let keep = json!({"terminal": id.as_str(), "outlive_parent": !ties});
        let untied = if ties { "" } else { "1" };
        let label = json!({"terminal": id.as_str(), "labels": {UNTIED: untied}});
        // Whoever sees the label can rely on it.
        let done = core
            .call("terminal.keep", keep)
            .and_then(|_| core.call("terminal.label", label));
        match done {
            Ok(record) => self.take_record(&record),
            Err(error) => crate::logging::core_failed!(
                error,
                "core doesn't know whether {} goes on alone",
                crate::logging::terminal(id.as_str())
            ),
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
        if self.peeked() == Some(id) {
            self.close_popup_pane();
        }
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

    /// Remembers a child that goes on although who started it is gone.
    fn note_orphan(&mut self, child: &Child) {
        if !self.leads() {
            return;
        }
        let is_agent = self
            .state
            .terminals
            .get(&child.terminal_id)
            .is_some_and(TerminalState::is_agent_terminal);
        let home = self.home_of(child);
        let Some(on) = &mut self.on_core else { return };
        let record = on.agents.record(child.terminal_id.as_str());
        if is_agent && record.is_some_and(|record| record.pid.is_some() && !record.ends_with_parent)
        {
            on.orphans.push((child.terminal_id.clone(), home));
        }
    }

    /// Gives children that lost their starter a place among the agents without a pane.
    pub(super) fn place_orphans(&mut self) {
        let Some(on) = &mut self.on_core else { return };
        for (id, home) in std::mem::take(&mut on.orphans) {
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

    /// The child in the box over the tab.
    pub(super) fn peeked(&self) -> Option<&TerminalId> {
        let popup = self.state.popup_pane.as_ref().filter(|popup| popup.peek)?;
        Some(&popup.terminal_id)
    }

    /// Shows a child in a box over the tab.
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
        self.state.popup_pane = Some(PopupPaneState {
            pane_id,
            terminal_id: id.clone(),
            width: Some(PEEK_SIZE),
            height: Some(PEEK_SIZE),
            peek: true,
        });
        self.state.mode = Mode::Terminal;
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
        self.child_info(id).ok_or("this agent is gone")
    }

    /// Whoever goes somewhere else looks away from the box.
    pub(crate) fn leave_peek_for(&mut self, method: &Method) {
        let goes = match method {
            Method::PaneFocus(target) => self.child_target(&target.pane_id).is_none(),
            Method::AgentFocus(target) => self.child_target(&target.target).is_none(),
            Method::WorkspaceFocus(_) | Method::TabFocus(_) | Method::PaneFocusDirection(_) => true,
            Method::WorkspaceCreate(params) => params.focus,
            Method::TabCreate(params) => params.focus,
            Method::PaneSplit(params) => params.focus,
            Method::AgentReattach(params) => params.focus,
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
    }
}
