//! Which panes this process follows. A pane that it doesn't follow is known only by what core says
//! about its terminal.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::App;
use crate::api::schema::Method;
use crate::core::CoreTerminal;
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::layout::PaneId;
use crate::terminal::TerminalId;

/// How long a pane that left the screen is still followed. Whoever goes back and forth between two
/// tabs finds both as they are.
const LINGER: Duration = Duration::from_secs(10);
/// A new tab is drawn after this, also when its panes have no picture yet.
const PATIENCE: Duration = Duration::from_millis(150);

/// How long to wait after core didn't give a terminal.
const RETRY: Duration = Duration::from_secs(1);

/// What a window notes about the panes it follows.
#[derive(Default)]
pub(super) struct Followed {
    /// Since when they are not on its screen.
    hidden: HashMap<TerminalId, Instant>,
    /// Those that core didn't give, and when.
    failed: HashMap<TerminalId, Instant>,
    /// A person did something in this window since panes were followed last.
    used: bool,
}

impl Followed {
    fn may_attach(&self, id: &TerminalId) -> bool {
        let failed = self.failed.get(id);
        failed.is_none_or(|at| at.elapsed() >= RETRY)
    }

    /// Whether it worked. Core tells separately when a terminal is gone.
    fn attach(&mut self, id: &TerminalId, terminal: &CoreTerminal, passive: bool) -> bool {
        match terminal.attach(passive) {
            Ok(_) => {
                self.failed.remove(id);
                true
            }
            Err(error) => {
                if self.failed.insert(id.clone(), Instant::now()).is_none() {
                    tracing::warn!(%error, terminal = id.as_str(), "could not show a terminal");
                }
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
        let shown: HashSet<TerminalId> = self.terminals_in_front().into_iter().collect();
        let alone = self.is_only_window();
        let mut followed = std::mem::take(&mut self.followed);
        let used = std::mem::take(&mut followed.used);
        let mut came = Vec::new();
        for (id, runtime) in self.terminal_runtimes.iter() {
            let Some(terminal) = runtime.shared_terminal() else {
                continue;
            };
            let follows = terminal.is_attached();
            if shown.contains(id) {
                followed.hidden.remove(id);
                if !follows && followed.may_attach(id) {
                    let passive = !used && self.is_used_elsewhere(id);
                    if followed.attach(id, terminal, passive) {
                        came.push(terminal);
                    }
                }
                continue;
            }
            if runtime.watches_screen() {
                // This process reads how its agent is.
                followed.hidden.remove(id);
                if !follows && followed.may_attach(id) {
                    followed.attach(id, terminal, true);
                }
                continue;
            }
            if !follows {
                // Its program draws for the new size now, and not when a person looks at it.
                if alone && terminal.wants_size() && followed.may_attach(id) {
                    if self.is_used_elsewhere(id) {
                        followed.failed.insert(id.clone(), now);
                    } else {
                        followed.attach(id, terminal, false);
                    }
                }
                continue;
            }
            let since = *followed.hidden.entry(id.clone()).or_insert(now);
            // Its place in the history would be lost.
            let scrolled = || {
                runtime
                    .scroll_metrics()
                    .is_some_and(|scroll| scroll.offset_from_bottom > 0)
            };
            if now.duration_since(since) >= LINGER && !scrolled() {
                runtime.leave();
                followed.hidden.remove(id);
            }
        }
        let end = Instant::now() + PATIENCE;
        for terminal in came {
            terminal.wait_for_picture(end.saturating_duration_since(Instant::now()));
        }
        self.followed = followed;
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

    fn hidden_runtime(&self, id: &TerminalId) -> Option<&crate::terminal::TerminalRuntime> {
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
            Method::PaneLinkResolve(params) | Method::PaneLinkActivate(params) => {
                self.parse_pane_id(&params.pane_id)
            }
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
