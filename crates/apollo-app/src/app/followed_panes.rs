//! Which panes this process follows. A pane that it doesn't follow is known only by what core says
//! about its terminal.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::App;
use crate::api::schema::Method;
use crate::core::CoreTerminal;
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::layout::PaneId;
use crate::terminal::{TerminalId, TerminalRuntime};

/// How long a pane that left the screen is still followed. Whoever goes back and forth between two
/// tabs finds both as they are.
const LINGER: Duration = Duration::from_secs(10);
/// How long a program that nobody looks at has for drawing in a new size.
const REDRAW: Duration = Duration::from_secs(1);
/// A new tab is drawn after this, also when its panes have no picture yet.
const PATIENCE: Duration = Duration::from_millis(150);

/// How long to wait after core didn't give a terminal: longer every time.
const RETRY: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);

/// What a window notes about the panes it follows.
#[derive(Default)]
pub(super) struct Followed {
    /// When it lets go of those that are not on its screen.
    leaves: HashMap<TerminalId, Instant>,
    /// Those that core didn't give: when to try again, and the pause before that.
    failed: HashMap<TerminalId, (Instant, Duration)>,
    /// What was on the screen the last time.
    shown: HashSet<TerminalId>,
    /// A person did something in this window since panes were followed last.
    used: bool,
    /// Panes that another client just made. They are drawn at once, and their picture comes later.
    fresh: HashSet<TerminalId>,
}

impl Followed {
    fn may_attach(&self, id: &TerminalId) -> bool {
        let failed = self.failed.get(id);
        failed.is_none_or(|(again, _)| Instant::now() >= *again)
    }

    fn note_failure(&mut self, id: &TerminalId) {
        let pause = self
            .failed
            .get(id)
            .map_or(RETRY, |(_, pause)| (*pause * 2).min(RETRY_MAX));
        self.failed
            .insert(id.clone(), (Instant::now() + pause, pause));
    }

    /// What comes on the screen is tried at once.
    fn note_shown(&mut self, shown: &HashSet<TerminalId>) {
        for id in shown.difference(&self.shown) {
            self.failed.remove(id);
        }
        if self.shown != *shown {
            self.shown.clone_from(shown);
        }
    }

    /// Whether it worked. Core tells separately when a terminal is gone.
    fn attach(&mut self, id: &TerminalId, terminal: &CoreTerminal, passive: bool) -> bool {
        match terminal.attach(passive) {
            Ok(_) => {
                self.failed.remove(id);
                true
            }
            Err(error) => {
                if !self.failed.contains_key(id) {
                    crate::logging::core_failed!(
                        error,
                        "cannot show {}",
                        crate::logging::terminal(id.as_str())
                    );
                }
                self.note_failure(id);
                false
            }
        }
    }
}

impl App {
    /// Follows the panes that are on the screen of this window, and lets go of others that left it
    /// some time ago. A pane that comes on the screen has its picture when this ends.
    pub(crate) fn follow_shown_panes(&mut self, now: Instant) {
        if crate::engine::role() != Some(Role::Window) {
            return;
        }
        self.leave_out_panes();
        self.show_overlays_in_places();
        let shown: HashSet<TerminalId> = self.terminals_in_front().into_iter().collect();
        let alone = self.is_only_window();
        let mut followed = std::mem::take(&mut self.followed);
        let used = std::mem::take(&mut followed.used);
        for id in followed.shown.difference(&shown) {
            if let Some(runtime) = self.terminal_runtimes.get(id) {
                runtime.hide();
            }
        }
        followed.note_shown(&shown);
        for id in &shown {
            if self.terminal_runtimes.get(id).is_none() && followed.may_attach(id) {
                self.show_again(id, &mut followed);
            }
        }
        let mut came = Vec::new();
        for (id, runtime) in self.terminal_runtimes.iter() {
            let Some(terminal) = runtime.shared_terminal() else {
                continue;
            };
            let follows = terminal.is_attached();
            if shown.contains(id) {
                followed.leaves.remove(id);
                if !follows && followed.may_attach(id) {
                    let passive = !used && self.is_used_elsewhere(id);
                    if followed.fresh.remove(id) {
                        // If it fails, the next turn tries it as every other one.
                        let _ = terminal.attach_later(passive);
                    } else if followed.attach(id, terminal, passive) {
                        came.push(terminal);
                    }
                }
                continue;
            }
            if !follows {
                // Its program draws for the new size now, and not when a person looks at it.
                if alone && terminal.wants_size() && followed.may_attach(id) {
                    if self.is_used_elsewhere(id) {
                        followed.note_failure(id);
                    } else if followed.attach(id, terminal, false) {
                        followed.leaves.insert(id.clone(), now + REDRAW);
                    }
                }
                continue;
            }
            let leave = *followed.leaves.entry(id.clone()).or_insert(now + LINGER);
            // Its place in the history would be lost.
            let scrolled = || {
                runtime
                    .scroll_metrics()
                    .is_some_and(|scroll| scroll.offset_from_bottom > 0)
            };
            if now >= leave && !scrolled() {
                runtime.leave();
                followed.leaves.remove(id);
            }
        }
        let end = Instant::now() + PATIENCE;
        for terminal in came {
            terminal.wait_for_picture(end.saturating_duration_since(Instant::now()));
        }
        self.followed = followed;
    }

    /// Panes that the window shows in tabs of other machines have no room in their own ones. Whether
    /// this is new for one of them.
    pub(crate) fn leave_out_panes(&mut self) -> bool {
        let seen = std::mem::take(&mut self.state.seen_elsewhere);
        let tabs = self.state.workspaces.iter_mut().flat_map(|workspace| &mut workspace.tabs);
        let changed = tabs.fold(false, |changed, tab| tab.layout.leave_out(&seen) | changed);
        self.state.seen_elsewhere = seen;
        changed
    }

    /// An overlay, such as the editor of a history, is over its pane, also in a place.
    pub(crate) fn show_overlays_in_places(&mut self) {
        let overlays = &self.overlay_panes;
        for place in &mut self.state.places {
            let over = overlays.iter().find(|(_, overlay)| overlay.previous_focus == place.asked);
            place.pane = over.map_or(place.asked, |(pane, _)| *pane);
        }
    }

    /// Another client just made this pane.
    pub(super) fn follow_fresh(&mut self, terminal: &TerminalId) {
        self.followed.fresh.insert(terminal.clone());
    }

    /// A terminal has a program again: whatever failed before doesn't count.
    pub(super) fn follow_at_once(&mut self, terminal: &TerminalId) {
        self.followed.failed.remove(terminal);
    }

    /// Follows a pane that gets the focus. Its screen says whether the program wants to know that.
    pub(super) fn follow_focused_pane(&self, runtime: &TerminalRuntime) {
        let Some(terminal) = runtime.shared_terminal() else {
            return;
        };
        if crate::engine::role() != Some(Role::Window) || terminal.is_attached() {
            return;
        }
        let id = TerminalId::of_core(terminal.id());
        if !self.followed.may_attach(&id) {
            return;
        }
        let passive = !self.followed.used && self.is_used_elsewhere(&id);
        match terminal.attach(passive) {
            Ok(_) => drop(terminal.wait_for_picture(PATIENCE)),
            Err(error) => {
                tracing::debug!(
                    "cannot focus {}: {}",
                    crate::logging::terminal(id.as_str()),
                    crate::logging::known(&error)
                );
            }
        }
    }

    /// Shows a pane on the screen that got no terminal the first time. One that waits is left to
    /// its recovery.
    fn show_again(&mut self, id: &TerminalId, followed: &mut Followed) {
        let (Some(core), Some(pane_id)) = (
            self.core(),
            super::children::pane_showing(&self.state, id),
        ) else {
            return;
        };
        match core.call("terminal.get", json!({"terminal": id.as_str()})) {
            Ok(record) if record["waiting"] != true => self.give_terminal(id, pane_id, record),
            Err(error) if error.kind == "not_found" => self.tell_ended(id),
            _ => {}
        }
        if self.terminal_runtimes.get(id).is_none() {
            followed.note_failure(id);
        }
    }

    /// Core tells about a terminal. One that is followed tells the same itself.
    pub(super) fn hear_hidden_pane(&mut self, address: &str, kind: &str, data: &Value) {
        let id = TerminalId::of_core(address);
        let Some(runtime) = self.hidden_runtime(&id) else {
            return;
        };
        let news = match kind {
            "finished" | "removed" => CoreNews::Ended(id),
            "lost" => CoreNews::Lost(id),
            _ => {
                if let Some(pane_id) = runtime.take_record(data) {
                    self.render_dirty.request_terminal_title(pane_id);
                    self.render_notify.notify_one();
                }
                return;
            }
        };
        let _ = self.event_tx.try_send(AppEvent::Core(news));
    }

    /// Some news were lost: `terminals` are all that core has now.
    pub(super) fn meet_hidden_panes(&mut self, terminals: &Value) {
        let records: HashMap<&str, &Value> = terminals
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|record| Some((record["address"].as_str()?, record)))
            .collect();
        let ids: Vec<TerminalId> = self.terminal_runtimes.iter().map(|(id, _)| id.clone()).collect();
        for id in ids {
            match records.get(id.as_str()) {
                Some(record) if record["state"] == "finished" => {
                    self.hear_hidden_pane(id.as_str(), "finished", record);
                }
                Some(record) if record["waiting"] == true => {
                    self.hear_hidden_pane(id.as_str(), "lost", record);
                }
                Some(record) => self.hear_hidden_pane(id.as_str(), "record", record),
                None => self.hear_hidden_pane(id.as_str(), "removed", &Value::Null),
            }
        }
    }

    fn hidden_runtime(&self, id: &TerminalId) -> Option<&TerminalRuntime> {
        let runtime = self.terminal_runtimes.get(id)?;
        (!runtime.shared_terminal()?.is_attached()).then_some(runtime)
    }

    /// A person uses this window: the panes on its screen get its size.
    pub(crate) fn lead_shown_panes(&mut self) {
        if crate::engine::role() != Some(Role::Window) {
            return;
        }
        // Also those that come on the screen by this.
        self.followed.used = true;
        for id in self.terminals_in_front() {
            let runtime = self.terminal_runtimes.get(&id);
            if let Some(terminal) = runtime.and_then(|runtime| runtime.shared_terminal()) {
                terminal.lead();
            }
        }
    }

    /// Gives panes on the screen its size when no other window shows them any more.
    pub(super) fn lead_left_panes(&self) {
        for id in self.terminals_in_front() {
            let runtime = self.terminal_runtimes.get(&id);
            let terminal = runtime.and_then(|runtime| runtime.shared_terminal());
            let left = terminal
                .filter(|terminal| !terminal.leads())
                .filter(|_| !self.is_used_elsewhere(&id));
            if let Some(terminal) = left {
                terminal.lead();
            }
        }
    }

    /// Another window closed: the panes that it gave a size get that of this one.
    pub(super) fn take_left_sizes(&self) {
        for (_, runtime) in self.terminal_runtimes.iter() {
            if let Some(terminal) = runtime.shared_terminal() {
                terminal.leave_size_to_others(false);
            }
        }
    }

    /// Whether another window shows a terminal, or another process shows it alone.
    fn is_used_elsewhere(&self, id: &TerminalId) -> bool {
        self.is_shown_elsewhere(id) || self.is_held_elsewhere(id)
    }

    /// Follows the pane whose screen or modes this request needs.
    pub(crate) fn follow_pane_for(&self, method: &Method) -> std::io::Result<()> {
        let Some((ws_idx, pane_id)) = self.pane_read_by(method) else {
            return Ok(());
        };
        self.state
            .runtime_for_pane_in_workspace(&self.terminal_runtimes, ws_idx, pane_id)
            .map_or(Ok(()), |runtime| runtime.follow())
    }

    fn pane_read_by(&self, method: &Method) -> Option<(usize, PaneId)> {
        match method {
            Method::PaneCurrent(params) => {
                self.resolve_optional_pane(params.caller_pane_id.as_deref())
            }
            Method::PaneGet(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneRead(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneScroll(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneSendKeys(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneSendInput(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneSelectionRead(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneCopyMotion(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneCopySearch(params) => self.parse_pane_id(&params.pane_id),
            Method::PaneLinkResolve(params)
            | Method::PaneLinkActivate(params)
            | Method::PanePathAt(params) => self.parse_pane_id(&params.pane_id),
            Method::AgentStart(params) => self.parse_pane_id(&params.pane_id),
            Method::AgentRead(params) => self.pane_of_agent(&params.target),
            Method::AgentExplain(params) => self.pane_of_agent(&params.target),
            Method::AgentSendKeys(params) => self.pane_of_agent(&params.target),
            Method::AgentPrompt(params) => self.pane_of_agent(&params.target),
            _ => None,
        }
    }

    fn pane_of_agent(&self, target: &str) -> Option<(usize, PaneId)> {
        let agent = self.resolve_agent_target(target).ok()?;
        Some((agent.ws_idx, agent.pane_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_that_core_does_not_give_is_tried_less_and_less_until_it_is_shown() {
        let id = TerminalId::of_core("t7");
        let mut followed = Followed::default();
        assert!(followed.may_attach(&id));
        let pauses: Vec<u64> = (0..7)
            .map(|_| {
                followed.note_failure(&id);
                followed.failed[&id].1.as_secs()
            })
            .collect();
        assert_eq!(pauses, [1, 2, 4, 8, 16, 30, 30]);
        assert!(!followed.may_attach(&id));

        let shown = HashSet::from([id.clone()]);
        followed.note_shown(&shown);
        assert!(followed.may_attach(&id), "it came on the screen");
        followed.note_failure(&id);
        followed.note_shown(&shown);
        assert!(!followed.may_attach(&id), "it was there already");
    }
}
