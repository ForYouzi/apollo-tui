//! The agents of this core. This process follows what core, the documents about the agents and
//! the names say, and writes there what it finds out itself. So every process shows the same.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};

use super::actions::PaneStateUpdate;
use super::{background_agents, App, AppState};
use crate::core::Core;
use crate::detect::{parse_agent_label, Agent as Kind, AgentState};
use crate::detect::processes::{Processes, Sight};
use crate::events::AppEvent;
use crate::shared::agents::{self, Agent, Owner};
use crate::shared::given_names::{self, Names, Running, KIND_LABEL, NAME_LABEL};
use crate::shared::lease;
use crate::shared::metadata::{self, Metadata};
use crate::shared::names::part;
use crate::shared::records::{Front, Record, Records};
use crate::shared::sync::{Clock, SetError, SystemClock};
use crate::terminal::state::HookAuthority;
use crate::terminal::{Facts, Launch, TerminalId, TerminalState};

const TRIES: usize = 8;
/// Core's limits for a report, in bytes.
const APP_MAX: usize = 32;
const MESSAGE_MAX: usize = 2048;
/// How long core needs to read the screen of an agent.
const READS_IN_MS: u64 = 1500;

/// What this process knows about the agents.
#[derive(Default)]
pub(super) struct Agents {
    pub(super) records: Records,
    pub(super) documents: HashMap<String, (Agent, u64)>,
    /// By document, and with its version.
    pub(super) metadata: HashMap<String, (Metadata, u64)>,
    pub(super) names: Names,
    names_version: u64,
    /// Changes that nobody was told about yet.
    updates: Vec<PaneStateUpdate>,
    /// Those that this process found when its core came back.
    found: Vec<PaneStateUpdate>,
    /// An agent came, went, or has another name.
    changed: bool,
}

impl Agents {
    pub(super) fn record(&self, terminal: &str) -> Option<&Record> {
        self.records.get(terminal)
    }

    /// The agent that is known to run in a terminal, and its process.
    pub(super) fn owner(&self, terminal: &str) -> Option<(Kind, Owner)> {
        let (agent, _) = self.documents.get(terminal)?;
        let kind = agent.kind.as_deref().and_then(parse_agent_label)?;
        Some((kind, agent.owner.unwrap_or(Owner { pid: 0, started_ms: 0, group: None })))
    }

    fn is_working(&self, terminal: &str) -> bool {
        self.record(terminal)
            .and_then(|record| record.status.as_ref())
            .is_some_and(|status| status.state == AgentState::Working)
    }

    /// Whether an agent came, went or got another name since the last call.
    pub(super) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Something about the names may have changed that nobody looked at.
    pub(super) fn look_at_names(&mut self) {
        self.changed = true;
    }

    pub(super) fn metadata_of(&self, terminal: &str) -> Metadata {
        self.metadata
            .get(&metadata::of_terminal(terminal))
            .map(|(metadata, _)| metadata.clone())
            .unwrap_or_default()
    }

    /// What the document and the labels say.
    pub(super) fn document(&self, terminal: &str) -> Agent {
        let known = self.documents.get(terminal);
        let mut agent = known.map(|(agent, _)| agent.clone()).unwrap_or_default();
        if let Some(record) = self.record(terminal) {
            agent.hear_labels(&record.labels, record.pid);
        }
        agent
    }
}

impl App {
    fn agents(&mut self) -> Option<&mut Agents> {
        self.on_core.as_mut().map(|on| &mut on.agents)
    }

    /// Reads what is known now. `terminals` is core's snapshot.
    pub(super) fn load_agents(&mut self, terminals: &Value) {
        let Some(core) = self.core() else { return };
        let list = |prefix: &str| -> Vec<String> {
            let listed = core.call("doc.list", json!({"prefix": prefix}));
            listed
                .ok()
                .and_then(|answer| answer["docs"].as_array().cloned())
                .into_iter()
                .flatten()
                .filter_map(|doc| doc["name"].as_str().map(str::to_owned))
                .collect()
        };
        if let Some(agents) = self.agents() {
            agents.records.replace(terminals);
            agents.documents.clear();
            agents.metadata.clear();
        }
        let (known, about) = (list(agents::PREFIX), list(metadata::PREFIX));
        let documents = known.iter().chain(&about);
        core.send_ahead(documents.map(|name| ("doc.get", json!({"name": name}))));
        for name in known {
            self.read_agent(&name);
        }
        for name in about {
            self.read_metadata(&name);
        }
        self.read_names();
        self.follow_agent_view();
        self.follow_workspaces();
        self.follow_children();
        self.follow_all_agents();
        self.hear_all_conversations();
    }

    /// Core started again or this process missed something.
    pub(super) fn hear_terminals(&mut self, terminals: &Value) {
        self.load_agents(terminals);
        // A core that began anew has no lease.
        self.look_at_lease();
        self.keep_all_agents();
        self.follow_all_conversations();
    }

    /// Reads a document about an agent, and says which terminal it is about.
    pub(super) fn read_agent(&mut self, name: &str) -> Option<String> {
        let (value, version) = self.store()?.get(name).ok()?;
        let gone = value.is_null();
        let agent: Agent = agents::read(name, value);
        let agents = self.agents()?;
        if gone {
            let terminal = agents
                .documents
                .keys()
                .find(|terminal| agents::document(terminal) == name)?
                .clone();
            agents.documents.remove(&terminal);
            return Some(terminal);
        }
        let terminal = agent.terminal.clone();
        agents
            .documents
            .insert(terminal.clone(), (agent, version));
        Some(terminal)
    }

    fn read_names(&mut self) {
        let read = self
            .store()
            .and_then(|store| store.get(given_names::DOCUMENT).ok());
        if let (Some((value, version)), Some(agents)) = (read, self.agents()) {
            agents.names = agents::read(given_names::DOCUMENT, value);
            agents.names_version = version;
        }
    }

    /// Whether [`Self::hear_document`] reads this document.
    pub(super) fn reads_document(&self, name: &str) -> bool {
        name == given_names::DOCUMENT
            || name == crate::persist::plugin_registry::DOCUMENT
            || name == super::api::AGENT_VIEW
            || name.starts_with(metadata::PREFIX)
            || name.starts_with(agents::PREFIX)
            || self.reads_lease(name)
    }

    /// Whether [`Self::hear_terminal`] looks at the terminal after this.
    pub(super) fn reads_record(&self, terminal: &str, kind: &str, data: &Value) -> bool {
        let agents = self.on_core.as_ref().map(|on| &on.agents);
        match kind {
            "status" => {
                data["status"].is_null() && agents.is_some_and(|agents| agents.is_working(terminal))
            }
            "finished" => super::background_agents::has_failed_to_start(data),
            _ => false,
        }
    }

    pub(super) fn hear_document(&mut self, name: &str) {
        if name == given_names::DOCUMENT {
            self.read_names();
            self.follow_all_agents();
        } else if name.starts_with(metadata::PREFIX) {
            self.hear_metadata_document(name);
        } else if name == crate::persist::plugin_registry::DOCUMENT {
            self.hear_plugins();
        } else if name == super::api::AGENT_VIEW {
            self.follow_agent_view();
        } else if name == lease::document(super::leading::LEASE) {
            self.look_at_lease();
        } else if name.starts_with(agents::PREFIX) {
            if let Some(terminal) = self.read_agent(name) {
                let id = TerminalId::of_core(&terminal);
                self.follow_agent(&id);
                self.tell_seen(&id);
            }
        }
    }

    /// Core tells something about a terminal.
    pub(super) fn hear_terminal(&mut self, terminal: &str, kind: &str, data: &Value) {
        if kind == "waiting" {
            // No record says why: whoever shows it looks.
            self.follow_program(&TerminalId::of_core(terminal), kind);
            return;
        }
        let since = self.status_since(terminal);
        let Some(agents) = self.agents() else { return };
        let worked = agents.is_working(terminal);
        if !agents.records.apply(terminal, kind, data) {
            return;
        }
        if self.status_since(terminal) != since {
            // `idle` and `done` look the same here, but the time starts again.
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
        let Some(agents) = self.agents() else { return };
        // Core counts the turn after it told that the work ended.
        let mut counts_on = kind == "status" && worked && !agents.is_working(terminal);
        if counts_on && agents.record(terminal).is_some_and(|record| record.status.is_none()) {
            // Who is in front comes after that too: whether the agent is over, or only unclear.
            counts_on = !self.read_record(terminal);
        }
        let Some(agents) = self.agents() else { return };
        if matches!(kind, "removed" | "finished" | "labels") {
            agents.changed = true;
        }
        let id = TerminalId::of_core(terminal);
        if kind == "foreground" || kind == "created" {
            self.observe_command(&id);
        }
        if matches!(
            kind,
            "created" | "restarted" | "finished" | "removed" | "lost" | "keep"
        ) {
            self.follow_children();
        }
        self.follow_agent(&id);
        if matches!(kind, "agent" | "foreground" | "suspended" | "created" | "restarted") {
            self.keep_agent(&id);
        }
        if matches!(kind, "status" | "turn") && !counts_on {
            self.tell_seen(&id);
        }
        if kind == "labels" {
            self.hear_conversation(&id);
        }
        self.follow_program(&id, kind);
        if kind == "finished" {
            self.note_failed_start(terminal, data);
        }
        if matches!(kind, "created" | "labels") {
            self.give_place(terminal, &data["labels"]);
        }
    }

    /// What core says about a terminal.
    pub(super) fn record(&self, id: &TerminalId) -> Option<&Record> {
        self.on_core.as_ref()?.agents.record(id.as_str())
    }

    /// Core, and the process that is in front in a terminal.
    pub(super) fn core_and_front(&self, id: &TerminalId) -> Option<(Arc<Core>, Option<u32>)> {
        let front = self.on_core.as_ref()?.agents.record(id.as_str())?.front.as_ref();
        Some((self.core()?, front.map(|front| front.pid)))
    }

    /// Takes over a record that core gave as an answer.
    pub(super) fn take_record(&mut self, record: &Value) {
        if let Some(agents) = self.agents() {
            agents.records.put(record);
        }
    }

    /// Since when an agent has its status, as core counts it.
    fn status_since(&self, terminal: &str) -> Option<u64> {
        let record = self.on_core.as_ref()?.agents.record(terminal)?;
        record.status.as_ref().map(|_| record.status_ms).filter(|since| *since > 0)
    }

    pub(crate) fn status_age_ms(&self, terminal: &str) -> Option<u64> {
        Some(SystemClock.now_ms().saturating_sub(self.status_since(terminal)?))
    }

    pub(crate) fn status_times(&self) -> std::collections::BTreeMap<String, u64> {
        let terminals = self.state.programs();
        terminals.filter_map(|id| Some((id.to_string(), self.status_since(id.as_str())?))).collect()
    }

    /// Whether the agent said that something failed.
    pub(super) fn has_failed(&self, id: &TerminalId) -> bool {
        let record = self.on_core.as_ref().and_then(|on| on.agents.record(id.as_str()));
        record.is_some_and(|record| record.status.as_ref().is_some_and(|status| status.failed))
    }

    fn read_record(&mut self, terminal: &str) -> bool {
        let read = self
            .core()
            .map(|core| core.call("terminal.get", json!({"terminal": terminal})));
        let Some(Ok(record)) = read else { return false };
        self.take_record(&record);
        true
    }

    /// An agent that just started, or whose hook just took back its word, is as its screen says.
    /// Waits until it was read, so that a command doesn't answer in between.
    pub(super) fn wait_for_screens(&mut self) {
        loop {
            let now = SystemClock.now_ms();
            let Some(agents) = self.agents() else { return };
            let unread: Vec<String> = agents
                .documents
                .iter()
                .filter(|(terminal, (agent, _))| {
                    agents.record(terminal).is_some_and(|record| {
                        agent.kind.is_some()
                            && record.agent.flatten().is_some()
                            && record.status.is_none()
                            && !record.suspended
                            && !record.shell_in_front()
                            && now < READS_IN_MS + record.status_ms.max(
                                agent.owner.map_or(0, |owner| owner.started_ms),
                            )
                    })
                })
                .map(|(terminal, _)| terminal.clone())
                .collect();
            if unread.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            for terminal in unread {
                self.read_record(&terminal);
                self.follow_agent(&TerminalId::of_core(&terminal));
            }
        }
    }

    /// What the sidebar says about a terminal without an agent.
    fn observe_command(&mut self, id: &TerminalId) {
        let front = self
            .on_core
            .as_ref()
            .and_then(|on| on.agents.record(id.as_str())?.front.clone());
        let (Some(front), Some(terminal)) = (front, self.state.terminals.get_mut(id)) else {
            return;
        };
        let observation =
            crate::terminal::command::CommandObservation::from_process(front.pid, &front.name);
        if terminal
            .command
            .observe(observation, Instant::now())
        {
            terminal.revision = terminal.revision.wrapping_add(1);
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
    }

    pub(super) fn follow_all_agents(&mut self) {
        let terminals: Vec<TerminalId> = self.state.programs().cloned().collect();
        for terminal in terminals {
            self.follow_agent(&terminal);
        }
    }

    /// Gives terminals that are new here the state they have, without a word to anybody.
    pub(super) fn seed_agents(&mut self, added: &[TerminalId]) {
        let Some(on) = &self.on_core else { return };
        let now_ms = SystemClock.now_ms();
        let mut terminals: Vec<(u64, &TerminalId)> = added
            .iter()
            .map(|id| {
                let changed = on.agents.record(id.as_str()).map(|record| record.status_ms);
                (changed.unwrap_or(0), id)
            })
            .collect();
        terminals.sort_by_key(|(changed, _)| *changed);
        for (_, id) in terminals {
            let (Some(record), Some(terminal)) = (
                on.agents.record(id.as_str()),
                self.state.terminals.get_mut(id),
            ) else {
                continue;
            };
            let agent = on.agents.document(id.as_str());
            terminal.follow(&Facts {
                agent: &agent,
                record,
                names: &on.agents.names,
                metadata: &on.agents.metadata_of(id.as_str()),
                now_ms,
            });
            if terminal.effective_agent_label().is_some() {
                let seq = &mut self.state.next_agent_state_change_seq;
                *seq = record.status_ms.max(*seq + 1);
                terminal.last_agent_state_change_seq = Some(*seq);
            }
        }
        for id in added {
            self.follow_seen(id, true);
            let seen = self.seen_flag(id).copied().unwrap_or(true);
            let worked = self
                .on_core
                .as_ref()
                .and_then(|on| on.agents.record(id.as_str()))
                .is_some_and(|record| record.turn > 0);
            if let Some(terminal) = self.state.terminals.get_mut(id) {
                if terminal.state == AgentState::Idle && (worked || !seen) {
                    terminal.last_agent_completion_seq = terminal.last_agent_state_change_seq;
                }
            }
        }
        for id in self.state.programs().cloned().collect::<Vec<_>>() {
            self.observe_command(&id);
        }
    }

    /// Brings what is known about an agent into the state.
    pub(super) fn follow_agent(&mut self, id: &TerminalId) {
        if self.child(id).is_some() {
            let before = background_agents::look(&self.state, id);
            self.follow_child(id);
            return self.note_child(id, before);
        }
        let Some(pane_id) = crate::shared::apply::pane_of_terminal(&self.state, id) else {
            return;
        };
        let previous_toast = self.state.toast.clone();
        let mut updates = Vec::new();
        let quiet = |state: &AppState| {
            let terminal = state.terminals.get(id)?;
            Some((
                terminal.metadata_tokens.clone(),
                terminal.managed_agent_launch_pending(),
                terminal.managed_agent_interactive_ready(),
            ))
        };
        let quiet_before = quiet(&self.state);
        let names = |state: &AppState| {
            let terminal = state.terminals.get(id)?;
            Some((terminal.names.clone(), terminal.agent_name.clone()))
        };
        let names_before = names(&self.state);
        let mut steps = vec![background_agents::look(&self.state, id)];
        {
            let (Some(on), Some(terminal)) = (&self.on_core, self.state.terminals.get(id)) else {
                return;
            };
            let nothing = Record::default();
            let agent = on.agents.document(id.as_str());
            let facts = Facts {
                agent: &agent,
                record: on.agents.record(id.as_str()).unwrap_or(&nothing),
                names: &on.agents.names,
                metadata: &on.agents.metadata_of(id.as_str()),
                now_ms: SystemClock.now_ms(),
            };
            let mut next = terminal.clone();
            next.follow(&facts);
            if terminal.effective_agent_label().is_some() && next.named_kind().is_none()
            {
                // The end of a program that told its state itself is no work that got done.
                let quiet = terminal.self_reported_agent_active();
                let ended = self.state.publish_pane_process_exit_if_agent(pane_id, quiet);
                updates.extend(ended.map(|mut update| {
                    if quiet && update.previous_state == crate::detect::AgentState::Idle {
                        update.agent_release_status =
                            Some(crate::api::schema::AgentStatus::Idle);
                    }
                    update
                }));
                steps.push(background_agents::look(&self.state, id));
            }
            updates.extend(self.state.follow_agent(pane_id, &facts));
        }
        steps.push(background_agents::look(&self.state, id));
        self.note_background_agent(id, &steps);
        self.follow_seen(id, false);
        let finished = |update: &PaneStateUpdate| update.state == AgentState::Idle && !update.seen;
        if updates.iter().any(finished) && self.is_looked_at(id) {
            // Another window shows it.
            updates.iter_mut().for_each(|update| update.seen = true);
            if let Some(pane) = self
                .state
                .workspaces
                .iter_mut()
                .find_map(|workspace| workspace.pane_state_mut(pane_id))
            {
                pane.seen = true;
            }
        }
        self.sync_agent_metadata_deadline();
        let told = quiet(&self.state) != quiet_before;
        if let Some((ws_idx, _)) = told.then(|| self.find_pane(pane_id)).flatten() {
            self.telling_only_here(|app| app.emit_pane_updated(ws_idx, pane_id));
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
        if names(&self.state) != names_before {
            // They are on the screen, and in no event.
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
        if updates.is_empty() {
            return;
        }
        self.telling_only_here(|app| {
            for update in &updates {
                app.refresh_new_apollo_toast_context_for_update(update, &previous_toast);
                app.emit_pane_state_update(update);
            }
        });
        self.sync_toast_deadline(previous_toast);
        if let Some(agents) = self.agents() {
            agents.changed = true;
            agents.updates.extend(updates);
        }
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
        if self.leads() || crate::engine::role() == Some(crate::engine::Role::Command) {
            self.settle_launch(id);
        }
    }

    /// The changes since the last call, for the notifications of this window. What it finds when
    /// it comes back to core waits until the other windows are back, and counts if it is still so.
    pub(crate) fn take_agent_updates(&mut self) -> Vec<PaneStateUpdate> {
        let waits = self.is_coming_back();
        let Some(agents) = self.agents() else {
            return Vec::new();
        };
        let mut updates = std::mem::take(&mut agents.updates);
        if waits {
            for update in updates {
                if update.previous_state != update.state {
                    agents.found.retain(|found| found.pane_id != update.pane_id);
                    agents.found.push(update);
                }
            }
            return Vec::new();
        }
        let found = std::mem::take(&mut agents.found);
        let still = found.into_iter().filter_map(|update| self.is_still_so(update));
        updates.splice(0..0, still.collect::<Vec<_>>());
        updates
    }

    /// The change, unless the agent went on or a person looks at it.
    fn is_still_so(&self, mut update: PaneStateUpdate) -> Option<PaneStateUpdate> {
        update.ws_idx = self.find_pane(update.pane_id)?.0;
        let workspace = &self.state.workspaces[update.ws_idx];
        let id = workspace.terminal_id(update.pane_id)?;
        let terminal = self.state.terminals.get(id)?;
        (terminal.state == update.state && !self.is_looked_at(id)).then_some(update)
    }

    /// Takes over what a hook says about the agent in a terminal.
    pub(super) fn hear_hook(&mut self, id: &TerminalId, event: impl Fn() -> AppEvent) {
        if self.on_core.is_none() {
            return self.handle_internal_event(event());
        }
        self.recognize_agent(id);
        self.change_agent(id, |terminal| {
            terminal.hear(event());
        });
    }

    /// Looks who runs in a terminal now, in case nobody did it yet.
    pub(super) fn recognize_agent(&mut self, id: &TerminalId) {
        let Some(on) = &self.on_core else { return };
        let lost = |record: &Record| record.pid.is_none();
        if on.agents.record(id.as_str()).is_none_or(lost) {
            return;
        }
        let Some(core) = self.core() else { return };
        if let Some(list) = super::idle_shell::processes(&core, id.as_str()) {
            self.recognize_agent_in(id, &list);
        }
    }

    pub(super) fn recognize_agent_in(&mut self, id: &TerminalId, list: &Processes) -> Sight {
        let known = self
            .on_core
            .as_ref()
            .and_then(|on| on.agents.owner(id.as_str()));
        let sight = list.look_for(known, &crate::detect::Here);
        match sight {
            Sight::InFront(agent, owner) if known != Some((agent, owner)) => {
                self.agent_appeared(id, agent, owner);
            }
            Sight::Gone => {
                if let Some((_, owner)) = known {
                    self.agent_ended(id, owner);
                }
            }
            _ => {}
        }
        sight
    }

    /// Whether a terminal that is about to end has to go on because an agent runs in it. What
    /// is known can be late, so this asks core. Without an answer until then, it goes on.
    pub(super) fn has_to_go_on(&mut self, id: &TerminalId, until: Instant) -> bool {
        self.runs_agent(id, until).unwrap_or(true)
    }

    /// The same, and nothing when core did not say it in time.
    pub(super) fn runs_agent(&mut self, id: &TerminalId, until: Instant) -> Option<bool> {
        let is_agent = |app: &Self| {
            let terminal = app.state.terminals.get(id);
            terminal.is_some_and(TerminalState::is_agent_terminal)
        };
        let Some(core) = self.core().filter(|_| !is_agent(self)) else {
            return Some(is_agent(self));
        };
        let patience = until.saturating_duration_since(Instant::now());
        let list = super::idle_shell::processes_within(&core, id.as_str(), patience);
        let list = list.filter(|_| !patience.is_zero())?;
        self.recognize_agent_in(id, &list);
        let found = list.has_agent(&crate::detect::Here);
        if is_agent(self) { Some(true) } else { found }
    }

    /// Changes what is known about the agent in a terminal, and tells core and the others.
    /// `change` runs again when somebody else wrote meanwhile.
    pub(super) fn change_agent(&mut self, id: &TerminalId, change: impl FnMut(&mut TerminalState)) {
        let mut change = change;
        self.change_terminal(id, None, None, |terminal, _| change(terminal));
    }

    /// The same, for what `source` reports about a terminal.
    pub(super) fn change_metadata(
        &mut self,
        id: &TerminalId,
        source: &str,
        change: impl FnMut(&mut TerminalState),
    ) {
        let mut change = change;
        self.change_terminal(id, None, Some(source), |terminal, _| change(terminal));
    }

    /// The same, for what a look at the processes found. `change` also gets the process that is
    /// known as the agent by then: another one may have looked meanwhile.
    pub(super) fn change_seen_agent(
        &mut self,
        id: &TerminalId,
        owner: Option<Owner>,
        change: impl FnMut(&mut TerminalState, Option<Owner>),
    ) {
        self.change_terminal(id, owner, None, change);
    }

    fn change_terminal(
        &mut self,
        id: &TerminalId,
        owner: Option<Owner>,
        source: Option<&str>,
        mut change: impl FnMut(&mut TerminalState, Option<Owner>),
    ) {
        if self.on_core.is_none() {
            if let Some(terminal) = self.state.terminals.get_mut(id) {
                change(terminal, None);
            }
            return;
        }
        let about = metadata::of_terminal(id.as_str());
        for round in 0..TRIES {
            if round > 0 {
                SystemClock.sleep_ms(5 + SystemClock.random() % 40);
                self.read_agent(&agents::document(id.as_str()));
                self.read_metadata(&about);
                self.read_record(id.as_str());
            }
            let (metadata_before, metadata_version) = self.metadata(&about);
            let (Some(on), Some(terminal)) = (&self.on_core, self.state.terminals.get(id)) else {
                return;
            };
            let nothing = Record::default();
            let before = on.agents.document(id.as_str());
            let known = on.agents.documents.get(id.as_str());
            let version = known.map_or(0, |(_, version)| *version);
            let mut terminal = terminal.clone();
            // Core looks who is in front only now and then. What it says hides an agent, but
            // only a look at the processes ends the one that the document has.
            let mut in_front = on.agents.record(id.as_str()).unwrap_or(&nothing).clone();
            if let Some(owner) = before.owner.filter(|_| in_front.shell_in_front()) {
                in_front.front = in_front.front.map(|front| Front { pid: owner.pid, ..front });
            }
            terminal.follow(&Facts {
                agent: &before,
                record: &in_front,
                names: &on.agents.names,
                metadata: &metadata_before,
                now_ms: SystemClock.now_ms(),
            });
            let quiet = terminal.metadata_document(&metadata_before);
            let hook = terminal.hook_authority.clone();
            change(&mut terminal, before.owner);
            let report = hook_report(hook.as_ref(), &terminal);
            let record = on.agents.record(id.as_str()).unwrap_or(&nothing);
            let mut next = match report {
                Some(_) => terminal.agent_document_after_report(&before, record),
                None => terminal.agent_document(&before),
            };
            next.owner = owner.or(next.owner);
            // The label can still be on its way here.
            let same = before.about.clone().filter(|_| next.owner == before.owner);
            next.about = next.open().or(same);
            let program = record.pid;
            let mut metadata = terminal.metadata_document(&metadata_before);
            let mut written = Ok(());
            if before.differs(&next) {
                written = self.write_agent(id, next.clone(), version);
            }
            if written.is_ok() && metadata != quiet {
                if let Some(source) = source {
                    metadata.note_write(source, SystemClock.now_ms());
                }
                written = self.write_metadata(&about, &metadata, metadata_version);
            }
            match written {
                Ok(()) => crate::logging::works("agents"),
                Err(SetError::Conflict) => continue,
                Err(SetError::Failed(_)) => {
                    crate::logging::failing!(
                        "agents",
                        "{} was not saved as an agent",
                        crate::logging::terminal(id.as_str())
                    );
                    return;
                }
            }
            if let Some(report) = report {
                self.report_hook(id, report);
            }
            self.label_conversation(id, &before, &next, program);
            self.follow_agent(id);
            return;
        }
        tracing::error!(
            "{} was not saved as an agent: others changed it all the time",
            crate::logging::terminal(id.as_str())
        );
    }

    /// Tells core how an agent is, as its hook said it.
    fn report_hook(&mut self, id: &TerminalId, mut report: Value) {
        let by = self
            .on_core
            .as_ref()
            .and_then(|on| on.agents.record(id.as_str())?.status_by.clone());
        if report["state"] == "clear" && report["source"].as_str() != by.as_deref() {
            return;
        }
        let Some(core) = self.core() else { return };
        report["terminal"] = json!(id.as_str());
        match core.call("terminal.report", report) {
            Ok(answer) => self.take_record(&answer["terminal"]),
            Err(error) => {
                crate::logging::core_failed!(
                    error,
                    "a report about {} was lost",
                    crate::logging::terminal(id.as_str())
                );
            }
        }
    }

    pub(super) fn write_agent(
        &mut self,
        id: &TerminalId,
        agent: Agent,
        version: u64,
    ) -> Result<(), SetError> {
        let store = self
            .store()
            .ok_or_else(|| SetError::Failed("not on core".into()))?;
        let value =
            serde_json::to_value(&agent).map_err(|error| SetError::Failed(error.to_string()))?;
        let version = store.set(&agents::document(id.as_str()), value, version, &[])?;
        if let Some(agents) = self.agents() {
            agents
                .documents
                .insert(id.to_string(), (agent, version));
        }
        Ok(())
    }

    /// Runs `change`, which gives or takes names of agents in the state, as one change of the
    /// shared names. It runs again when somebody else gave a name meanwhile.
    pub(super) fn change_names<R>(&mut self, mut change: impl FnMut(&mut Self) -> R) -> R {
        let mut result = None;
        for round in 0..TRIES {
            if round > 0 {
                SystemClock.sleep_ms(5 + SystemClock.random() % 40);
                self.read_names();
                self.follow_all_agents();
            }
            let answer = self.telling_only_here(&mut change);
            result = Some(answer);
            let Some(next) = self.names_of_state() else { break };
            let (store, version) = match (self.store(), self.agents()) {
                (Some(store), Some(agents)) if next != agents.names => {
                    (store, agents.names_version)
                }
                _ => break,
            };
            let Ok(value) = serde_json::to_value(&next) else { break };
            match store.set(given_names::DOCUMENT, value, version, &[]) {
                Ok(version) => {
                    crate::logging::works("agent names");
                    if let Some(agents) = self.agents() {
                        agents.names = next;
                        agents.names_version = version;
                    }
                    self.label_agents();
                    self.follow_all_agents();
                    break;
                }
                Err(SetError::Conflict) => {}
                Err(SetError::Failed(_)) => {
                    crate::logging::failing!(
                        "agent names",
                        "the names of the agents were not saved"
                    );
                    self.follow_all_agents();
                    break;
                }
            }
        }
        match result {
            Some(result) => result,
            None => change(self),
        }
    }

    /// Looks how far the start of the agent in a terminal is, if one is being started.
    pub(super) fn settle_launch(&mut self, id: &TerminalId) {
        let pending = self.on_core.as_ref().is_some_and(|on| {
            let launch = on.agents.documents.get(id.as_str()).map(|(agent, _)| &agent.launch);
            launch.is_some_and(|launch| launch.as_ref().is_some_and(Launch::is_pending))
        });
        if !pending {
            return;
        }
        // The document can know about the agent already when the event of core still comes.
        self.read_record(id.as_str());
        let mut over = false;
        self.change_agent(id, |terminal| over = terminal.settle_launch());
        if over {
            self.free_name(id);
        }
    }

    /// The same for all whose time has come.
    pub(super) fn settle_due_launches(&mut self) -> bool {
        let now = Instant::now();
        let due: Vec<TerminalId> = self
            .state
            .terminals
            .iter()
            .filter(|(_, terminal)| {
                terminal
                    .next_managed_agent_deadline()
                    .is_some_and(|deadline| now >= deadline)
            })
            .map(|(id, _)| id.clone())
            .collect();
        due.iter().for_each(|id| self.settle_launch(id));
        !due.is_empty()
    }

    /// Takes a name back for good: the agent that should have it did not start.
    pub(super) fn free_name(&mut self, id: &TerminalId) {
        for round in 0..TRIES {
            if round > 0 {
                SystemClock.sleep_ms(5 + SystemClock.random() % 40);
                self.read_names();
            }
            let Some(on) = &self.on_core else { return };
            let label = on
                .agents
                .record(id.as_str())
                .and_then(|record| record.label(NAME_LABEL));
            let mut next = on.agents.names.clone();
            next.clear(id.as_str(), label);
            if self.save_names(next) {
                break;
            }
        }
        self.label_agents();
        self.follow_agent(id);
    }

    /// The names as the state has them.
    fn names_of_state(&self) -> Option<Names> {
        let agents = &self.on_core.as_ref()?.agents;
        let now_ms = SystemClock.now_ms();
        let mut names = agents.names.clone();
        for (id, terminal) in &self.state.terminals {
            let running = self.running(id, terminal);
            let known = names.shown(id.as_str(), running.kind, running.session, now_ms);
            match &terminal.agent_name {
                name if name.as_deref() == known => {}
                Some(name) => {
                    let owner = Running {
                        kind: terminal.name_owner(),
                        ..running
                    };
                    names.give(name, owner, terminal.starting_until_ms());
                }
                None => names.clear(id.as_str(), running.label),
            }
        }
        Some(names)
    }

    fn running<'a>(&'a self, id: &'a TerminalId, terminal: &'a TerminalState) -> Running<'a> {
        Running {
            terminal: id.as_str(),
            kind: terminal.named_kind(),
            session: terminal.session_value(),
            label: self
                .on_core
                .as_ref()
                .and_then(|on| on.agents.record(id.as_str())?.label(NAME_LABEL)),
        }
    }

    /// Hides names of agents that ended and gives them back, takes over names that another client
    /// gave, and puts the labels right.
    pub(super) fn tidy_names(&mut self) {
        if self.agents().is_some_and(Agents::take_changed) {
            self.tidy_names_now();
        }
    }

    pub(super) fn tidy_names_now(&mut self) {
        let Some(on) = &self.on_core else { return };
        let mut next = on.agents.names.clone();
        let running: Vec<_> = self
            .state
            .terminals
            .iter()
            .filter(|(id, _)| on.agents.record(id.as_str()).is_some())
            .map(|(id, terminal)| self.running(id, terminal))
            .collect();
        next.tidy(&running, SystemClock.now_ms());
        self.save_tidy_names(next);
        self.label_agents();
    }

    /// Forgets names and documents of terminals that core doesn't have any more.
    pub(super) fn forget_gone_agents(&mut self) {
        let Some(on) = &self.on_core else { return };
        let (layout, _) = on.shared.layout();
        let exists =
            |terminal: &str| on.agents.record(terminal).is_some() || layout.remembers(terminal);
        let gone: Vec<_> = on
            .agents
            .documents
            .iter()
            .filter(|(terminal, _)| !exists(terminal))
            .map(|(terminal, (_, version))| (terminal.clone(), *version))
            .collect();
        let mut names = on.agents.names.clone();
        names.drop_terminals(exists);
        for (terminal, version) in gone {
            if let Some(store) = self.store() {
                let _ = store.set(&agents::document(&terminal), Value::Null, version, &[]);
            }
        }
        self.save_tidy_names(names);
        self.forget_gone_metadata();
    }

    /// Somebody who writes at the same time knows more: then the next event decides.
    fn save_tidy_names(&mut self, next: Names) {
        let known = self.on_core.as_ref().map(|on| &on.agents.names);
        if known != Some(&next) && self.save_names(next) {
            self.follow_all_agents();
        }
    }

    /// False when somebody else wrote meanwhile.
    fn save_names(&mut self, next: Names) -> bool {
        let (Some(store), Some(agents)) = (self.store(), self.agents()) else {
            return false;
        };
        if next == agents.names {
            return true;
        }
        let Ok(value) = serde_json::to_value(&next) else {
            return false;
        };
        let version = agents.names_version;
        let Ok(version) = store.set(given_names::DOCUMENT, value, version, &[]) else {
            return false;
        };
        if let Some(agents) = self.agents() {
            agents.names = next;
            agents.names_version = version;
        }
        true
    }

    /// Puts the names on the terminals, for other clients and core's own lists.
    fn label_agents(&mut self) {
        let (Some(core), Some(on)) = (self.core(), &self.on_core) else {
            return;
        };
        let wrong: Vec<_> = self
            .state
            .terminals
            .keys()
            .filter_map(|id| {
                let record = on.agents.record(id.as_str())?;
                Some((id.clone(), on.agents.names.labels(id.as_str(), &record.labels)?))
            })
            .collect();
        for (id, (name, kind)) in wrong {
            let labels = json!({NAME_LABEL: name, KIND_LABEL: kind});
            let params = json!({"terminal": id.as_str(), "labels": labels});
            match core.call("terminal.label", params) {
                Ok(record) => self.take_record(&record),
                Err(error) => {
                    crate::logging::core_failed!(
                        error,
                        "core has no name for the agent of {}",
                        crate::logging::terminal(id.as_str())
                    );
                }
            }
        }
    }
}

/// What core has to hear when the word of a hook changed from `before`, or none.
fn hook_report(before: Option<&HookAuthority>, terminal: &TerminalState) -> Option<Value> {
    let Some(hook) = &terminal.hook_authority else {
        return before.map(|hook| json!({"state": "clear", "source": part(&hook.source)}));
    };
    if before.is_some_and(|before| before.reported_at == hook.reported_at) {
        return None;
    }
    let state = match hook.state {
        AgentState::Working => "working",
        AgentState::Blocked => "blocked",
        AgentState::Idle => "idle",
        AgentState::Unknown => "clear",
    };
    let app = Some(&hook.agent_label).filter(|label| {
        label.len() <= APP_MAX
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.+-".contains(&byte))
    });
    let mut report = json!({
        "state": state,
        "source": part(&hook.source),
        "seq": terminal.report_order(&hook.source),
    });
    if hook.state != AgentState::Unknown {
        report["app"] = json!(app);
        report["message"] = json!(hook.message.as_deref().map(one_line));
    }
    Some(report)
}

/// What core takes as a message: one line, and not more than this.
fn one_line(text: &str) -> String {
    let mut line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut end = line.len().min(MESSAGE_MAX);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line.truncate(end);
    line
}
