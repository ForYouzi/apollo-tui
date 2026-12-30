//! Plugins when several processes run on one core: who runs which hook, and whose files stay.

use std::time::{Duration, Instant};

use serde_json::json;

use super::api_helpers::pane_agent_status;
use super::App;
use crate::api::schema::{AgentStatus, EventData, EventEnvelope, EventKind};
use crate::engine::Role;
use crate::shared::hooks::{self, Agents, Heard, News, Waiting};
use crate::shared::lease::{self, Holder};
use crate::shared::sync::{Clock, SystemClock};

/// How often a process that goes on looks for hooks that nobody runs.
const LOOK_EVERY: Duration = Duration::from_secs(10);
/// How often a helper for another machine looks whether the script there still works, and whether
/// another session changed the plugins.
const LOOK_THERE_EVERY: Duration = Duration::from_secs(60);
/// A document that nobody writes. Core says what time it is with every answer about one.
const CLOCK: &str = "apollo.clock";
/// Linux knows only the second in which it started, so a program can seem that much older.
const LINUX_MS: u64 = 1_000;

/// What this process has to do with the hooks of plugins.
pub(super) struct PluginHooks {
    /// Whether it runs them for all.
    lease: Holder,
    look_at: Instant,
    look_there_at: Instant,
    /// Something about an agent could not be noted, so hooks didn't hear it.
    untold: bool,
    /// The agents are not as they were last noted for the next holder.
    agents_changed: bool,
    /// Counts the hooks that this process gave to somebody.
    count: u64,
    /// Hooks that are over, but core didn't take that yet.
    over: Vec<String>,
    /// The plugins of another machine did not change since they were read.
    known: bool,
}

impl PluginHooks {
    pub(super) fn new(me: &str) -> Self {
        Self {
            lease: Holder::of(hooks::LEASE.to_owned(), me),
            look_at: Instant::now() + LOOK_EVERY,
            look_there_at: Instant::now() + LOOK_THERE_EVERY,
            untold: false,
            agents_changed: false,
            count: 0,
            over: Vec::new(),
            known: false,
        }
    }
}

/// Whether the process with this name runs, or may do so on another computer.
fn lives(name: &str) -> bool {
    name == hooks::SCRIPT || crate::engine::is_alive(name).unwrap_or(true)
}

impl App {
    /// This process joined a core.
    pub(super) fn start_plugins(&mut self) {
        // A pane can still run from files of a plugin that was updated since.
        let folders: Vec<_> = self
            .state
            .terminals
            .values()
            .map(|terminal| terminal.cwd.clone())
            .collect();
        self.plugin_installation_cleanup_allowed &= crate::plugin_installations::retain_startup(
            &mut self.plugin_installation_leases,
            &folders,
        );
        if crate::engine::role() == Some(Role::Helper) {
            self.free_lease_of_the_dead();
        }
        if !self.run_start_hooks() && crate::engine::role() != Some(Role::Command) {
            self.clean_up_plugin_files();
        }
        self.run_left_hooks(false);
        self.look_after_hooks_there();
    }

    pub(super) fn knows_plugins(&mut self, known: bool) {
        if let Some(on) = &mut self.on_core {
            on.hooks.known = known;
        }
    }

    /// Whether the plugins are as they were read. A person can change files here at any time.
    pub(super) fn plugins_are_known(&self) -> bool {
        let on = self.on_core.as_ref();
        on.is_some_and(|on| on.hooks.known) && crate::core::machines::elsewhere().is_some()
    }

    /// Lets a script on another machine run the hooks while no helper does.
    pub(super) fn look_after_hooks_there(&mut self) {
        let Some(there) = crate::plugin_there::there() else {
            return;
        };
        let plugins: Vec<_> = self.state.installed_plugins.values().cloned().collect();
        if let Err(error) = there.follow(&plugins) {
            tracing::error!(
                "hooks do not run there without a window: {}",
                crate::logging::known(&error)
            );
        }
    }

    /// Another session on that machine can have changed the plugins, and only the file has that.
    fn look_at_plugins_there(&mut self) {
        if crate::persist::plugin_registry::try_load_anew().is_ok()
            && self.refresh_installed_plugins().is_ok()
        {
            self.look_after_hooks_there();
        }
    }

    /// A helper that died can't give the hooks back, and the next one need not wait.
    fn free_lease_of_the_dead(&self) {
        let Some(store) = self.store() else { return };
        let Ok((lease, _)) = store.get(hooks::LEASE) else {
            return;
        };
        if let Some(holder) = lease["holder"].as_str().filter(|holder| !lives(holder)) {
            lease::give_back(store.as_ref(), hooks::LEASE, holder);
        }
    }

    /// Whether a session begins with this core: no terminal has a program that ran before core did.
    /// When core restarts, or crashed and the programs lived on, it is no beginning.
    fn session_begins(&self) -> Result<bool, String> {
        let core = self.core().ok_or("no core")?;
        let ask = |method: &str, params| core.call(method, params).map_err(|error| error.to_string());
        // The time first: with it after, a slow line would make core look younger than it is. Of a
        // document that nobody has: the others of another machine come from a copy here, which has
        // no time.
        let now = ask("doc.get", json!({"name": CLOCK}))?["now_ms"].as_u64();
        let up = ask("server.status", json!({}))?["uptime_ms"].as_u64();
        let began = now.zip(up).map(|(now, up)| now.saturating_sub(up));
        let began = began.ok_or("core doesn't say when it began")?;
        let is_linux = crate::place::place().facts().os == "linux";
        let step = if is_linux { LINUX_MS } else { 0 };
        let list = ask("terminal.list", json!({}))?;
        for terminal in list["terminals"].as_array().into_iter().flatten() {
            let id = terminal["address"].as_str().unwrap_or_default();
            let made = terminal["created_ms"].as_u64().unwrap_or(0);
            if terminal["pid"].is_null() || id.contains('/') || made >= began {
                continue;
            }
            // It can have ended since.
            let programs = core.call("terminal.processes", json!({"terminal": id}));
            let programs = programs.unwrap_or_default();
            let mut programs = programs["processes"].as_array().into_iter().flatten();
            let old = programs.any(|program| {
                let started = program["started_ms"].as_u64();
                program["pid"] == terminal["pid"]
                    && started.is_some_and(|started| started + step < began)
            });
            if old {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The first process in a session runs the start hooks.
    pub(super) fn run_start_hooks(&mut self) -> bool {
        let (Some(store), Some(me)) = (self.store(), self.my_name()) else {
            return false;
        };
        let id = self.hooks_id();
        match hooks::start(store.as_ref(), &SystemClock, &id, &me, || self.session_begins()) {
            Ok(true) => self.run_waiting_hooks(&id, None, false),
            Ok(false) => return false,
            Err(_) => {
                tracing::error!("the start hooks of plugins do not run: core gave no answer");
                return false;
            }
        }
        true
    }

    /// Whether nobody joined since core started.
    pub(super) fn is_new_core(&self) -> bool {
        self.store()
            .is_some_and(|store| !hooks::is_started(store.as_ref()))
    }

    /// The installed plugins changed: this keeps the files of the new ones.
    pub(super) fn hear_plugins(&mut self) {
        self.knows_plugins(false);
        if self.refresh_installed_plugins().is_ok() {
            self.look_after_hooks_there();
        }
        self.heard_agents();
    }

    /// The process that runs the hooks of plugins for an event of this one, if there are any.
    /// Naming one with the event is what makes a hook run once, however many hear the event.
    pub(super) fn who_runs_hooks(&mut self, event: &EventEnvelope) -> Option<String> {
        if !self.has_plugin_hooks(event.event) || self.is_exit_that_hooks_heard(event) {
            return None;
        }
        if self.holds_hooks() {
            return self.my_name();
        }
        self.hooks_holder().or_else(|| self.my_name())
    }

    /// Whether a script on another machine told hooks about this end of a program.
    fn is_exit_that_hooks_heard(&self, event: &EventEnvelope) -> bool {
        let EventData::PaneExited { pane_id, .. } = &event.data else {
            return false;
        };
        crate::core::machines::elsewhere().is_some()
            && self
                .store()
                .is_some_and(|store| hooks::heard_exit(store.as_ref(), pane_id))
    }

    /// Runs the hooks for something that every process finds out about an agent. The document says
    /// in one step that hooks were told and which ones have to run, so nothing gets lost and the
    /// script on another machine doesn't tell it too.
    pub(super) fn run_agent_hooks(&mut self, event: &EventEnvelope) {
        let news = match &event.data {
            EventData::PaneAgentDetected { pane_id, agent, .. } => {
                Some((pane_id, News::Agent(agent.as_deref())))
            }
            EventData::PaneAgentStatusChanged {
                pane_id,
                agent_status,
                ..
            } => Some((pane_id, News::Status(*agent_status))),
            _ => None,
        };
        let about = news.and_then(|(pane, news)| {
            let (workspace, pane) = self.parse_pane_id(pane)?;
            let terminal = self.state.terminal_id_for_pane(workspace, pane)?;
            Some((terminal, news, self.store()?, self.my_name()?))
        });
        let Some((terminal, news, store, me)) = about else {
            self.run_plugin_event_hooks(event);
            return;
        };
        let (id, waiting) = self.waiting_hooks(&me, None, Some(event));
        let claimed = hooks::claim(
            store.as_ref(),
            &SystemClock,
            terminal.as_str(),
            news,
            &id,
            &waiting,
        );
        match claimed {
            Ok(true) => self.run_waiting_hooks(&id, Some(event), true),
            Ok(false) => {}
            Err(_) => {
                tracing::debug!("hooks of plugins hear later about an agent");
                if let Some(on) = &mut self.on_core {
                    on.hooks.untold = true;
                }
            }
        }
        self.heard_agents();
    }

    /// Ids of later ones are greater.
    fn hooks_id(&mut self) -> String {
        let Some(on) = &mut self.on_core else {
            return String::new();
        };
        on.hooks.count += 1;
        let count = on.hooks.count;
        let me = self.my_name().unwrap_or_default();
        format!("{:013}-{count:06}-{me}", SystemClock.now_ms())
    }

    /// The hooks for an event as they wait for `owner`, and their id.
    pub(super) fn waiting_hooks(
        &mut self,
        owner: &str,
        layout: Option<u64>,
        event: Option<&EventEnvelope>,
    ) -> (String, Waiting) {
        let waiting = Waiting {
            owner: owner.to_owned(),
            teller: self.my_name().unwrap_or_default(),
            since_ms: SystemClock.now_ms(),
            layout,
            event: event.and_then(|event| serde_json::to_value(event).ok()),
        };
        (self.hooks_id(), waiting)
    }

    /// Notes hooks that wait, and forgets others. What core doesn't take is forgotten later.
    pub(super) fn note_hooks(&mut self, forget: &[String], new: &[(String, Waiting)]) -> bool {
        let Some(on) = &mut self.on_core else {
            return false;
        };
        let over = &mut on.hooks.over;
        over.extend_from_slice(forget);
        if over.is_empty() && new.is_empty() {
            return true;
        }
        match hooks::put(on.store.as_ref(), &SystemClock, over, new) {
            Ok(()) => {
                crate::logging::works("hooks of plugins");
                over.clear();
            }
            Err(_) => {
                crate::logging::failing!(
                    "hooks of plugins",
                    "core did not note which hooks of plugins wait"
                );
                return false;
            }
        }
        true
    }

    /// Runs hooks that were given to this process, unless another one took them over or they ran.
    /// Without an event, these are the start hooks. `unsure` says that they may not wait in core.
    pub(super) fn run_waiting_hooks(
        &mut self,
        id: &str,
        event: Option<&EventEnvelope>,
        unsure: bool,
    ) {
        let (Some(on), Some(me)) = (&self.on_core, self.my_name()) else {
            return;
        };
        let over = on.hooks.over.iter().any(|over| over == id);
        if over || !(unsure || hooks::has(on.store.as_ref(), id, &me)) {
            return;
        }
        let known = match event {
            Some(event) => self.start_event_hooks(event, Some(id)),
            None => self.start_startup_hooks(Some(id)),
        };
        // Else it waits until somebody can start the rest.
        if known {
            self.note_hooks(&[id.to_owned()], &[]);
        }
    }

    /// Runs the hooks that were given to a process that is gone, and those that this one didn't
    /// hear about.
    pub(super) fn run_left_hooks(&mut self, missed: bool) {
        if !self.has_any_plugin_hooks() {
            return;
        }
        // Else those that ran here would run again.
        if !self.note_hooks(&[], &[]) {
            return;
        }
        let (Some(store), Some(me)) = (self.store(), self.my_name()) else {
            return;
        };
        match hooks::take_over(store.as_ref(), &SystemClock, &me, lives, missed) {
            Ok(left) => {
                for (id, waiting) in left {
                    let Some(event) = waiting.event() else {
                        continue;
                    };
                    tracing::debug!("runs hooks of plugins that another process left");
                    self.run_waiting_hooks(&id, event.as_ref(), false);
                }
                if crate::engine::role() == Some(Role::Helper) && !hooks::wait(store.as_ref()) {
                    self.plugin_runs.forget_marks();
                }
            }
            Err(_) => tracing::debug!("cannot look for hooks of plugins that wait"),
        }
    }

    fn has_any_plugin_hooks(&self) -> bool {
        let mut plugins = self.state.installed_plugins.values();
        plugins.any(|plugin| {
            plugin.enabled && !(plugin.startup.is_empty() && plugin.events.is_empty())
        })
    }

    /// Runs the hooks for all from now on, and goes on with it.
    pub(super) fn take_hooks(&mut self) {
        let (Some(store), Some(me)) = (self.store(), self.my_name()) else {
            return;
        };
        let held = self.holds_hooks();
        let Some(on) = &mut self.on_core else { return };
        if on.hooks.lease.keep(store.as_ref(), &SystemClock) && !held {
            let document = on.hooks.lease.document().to_owned();
            crate::engine::at_exit(move || lease::give_back(store.as_ref(), &document, &me));
            self.tell_hooks_about_agents();
        }
    }

    /// From time to time, in a process that goes on.
    pub(super) fn look_after_hooks(&mut self) {
        if crate::engine::role() == Some(Role::Command) {
            return;
        }
        let now = Instant::now();
        if self.holds_hooks() {
            let hooks = self.on_core.as_mut().map(|on| &mut on.hooks);
            if hooks.is_some_and(|hooks| std::mem::take(&mut hooks.untold)) {
                self.tell_hooks_about_agents();
            }
            self.note_agents();
        }
        let hooks = self.on_core.as_mut().map(|on| &mut on.hooks);
        if let Some(hooks) = hooks.filter(|hooks| now >= hooks.look_there_at) {
            hooks.look_there_at = now + LOOK_THERE_EVERY;
            let helps = crate::engine::role() == Some(Role::Helper);
            if helps && crate::core::machines::elsewhere().is_some() {
                self.look_at_plugins_there();
            }
        }
        match &mut self.on_core {
            Some(on) if now >= on.hooks.look_at => on.hooks.look_at = now + LOOK_EVERY,
            _ => return,
        }
        if !self.has_any_plugin_hooks() {
            return;
        }
        self.run_left_hooks(false);
        if crate::engine::role() == Some(Role::Window) && self.hooks_holder().is_none() {
            if let Some(core) = self.core() {
                crate::helper::ensure(&core);
            }
        }
    }

    /// Who has the lease for the hooks of plugins, and still runs.
    fn hooks_holder(&self) -> Option<String> {
        let mut answer = self
            .core()?
            .call("doc.get", json!({"name": hooks::LEASE}))
            .ok()?;
        let lease = answer["value"].take();
        let holder = lease["holder"].as_str()?;
        let holds = lease["expires_ms"].as_u64()? > crate::app::current_unix_ms() && lives(holder);
        holds.then(|| holder.to_owned())
    }

    pub(super) fn holds_hooks(&self) -> bool {
        let on = self.on_core.as_ref();
        on.is_some_and(|on| on.hooks.lease.may_act(&SystemClock))
    }

    /// Whether this process runs the hooks for an event that every process finds out by itself.
    pub(super) fn runs_own_hooks(&mut self, event: &EventEnvelope) -> bool {
        self.on_core.is_none() || (self.holds_hooks() && self.has_plugin_hooks(event.event))
    }

    /// The hooks heard something about an agent, or there are other hooks.
    pub(super) fn heard_agents(&mut self) {
        if let Some(on) = &mut self.on_core {
            on.hooks.agents_changed = true;
        }
    }

    fn has_agent_hooks(&mut self) -> bool {
        self.has_plugin_hooks(EventKind::PaneAgentDetected)
            || self.has_plugin_hooks(EventKind::PaneAgentStatusChanged)
    }

    fn agents_by_terminal(&self) -> Agents {
        let workspaces = self.state.workspaces.iter();
        let panes = workspaces
            .flat_map(|workspace| &workspace.tabs)
            .flat_map(|tab| tab.panes.values());
        panes
            .filter_map(|pane| {
                let terminal = self.state.terminals.get(&pane.attached_terminal_id)?;
                let status = pane_agent_status(terminal.state, pane.seen);
                let heard = Heard::new(terminal.effective_agent_label()?, status);
                Some((pane.attached_terminal_id.to_string(), heard))
            })
            .collect()
    }

    /// Notes what the hooks know about the agents, for the next one that runs them.
    fn note_agents(&mut self) {
        let Some(on) = &mut self.on_core else { return };
        if !std::mem::take(&mut on.hooks.agents_changed) {
            return;
        }
        let agents = self.has_agent_hooks().then(|| self.agents_by_terminal());
        let (Some(store), Some(on)) = (self.store(), &self.on_core) else {
            return;
        };
        let lives = |terminal: &str| on.agents.record(terminal).is_some();
        let ended = |pane: &str| {
            let place = self.parse_pane_id(pane);
            let terminal = place.and_then(|(at, pane)| self.state.terminal_id_for_pane(at, pane));
            terminal.is_some_and(|terminal| {
                let record = on.agents.record(terminal.as_str());
                record.is_none_or(|record| record.pid.is_none())
            })
        };
        let noted = hooks::note_agents(store.as_ref(), &SystemClock, agents.as_ref(), lives, ended);
        if noted.is_err() {
            tracing::debug!("core did not note what hooks of plugins know about agents");
        }
    }

    /// Nobody ran the hooks for a while: they hear how the agents are now, if that is news.
    fn tell_hooks_about_agents(&mut self) {
        self.heard_agents();
        if !self.has_agent_hooks() {
            return;
        }
        let Some(before) = self.store().and_then(|store| hooks::agents(store.as_ref())) else {
            return;
        };
        for (terminal, agent, status) in agent_news(&before, &self.agents_by_terminal()) {
            let id = crate::terminal::TerminalId::of_core(&terminal);
            let place = crate::shared::apply::pane_of_terminal(&self.state, &id)
                .and_then(|pane| Some((self.find_pane(pane)?.0, pane)));
            let Some((workspace, pane)) = place else {
                continue;
            };
            let Some(pane_id) = self.public_pane_id(workspace, pane) else {
                continue;
            };
            let workspace_id = self.public_workspace_id(workspace);
            if let Some(agent) = agent.clone() {
                let data = EventData::PaneAgentDetected {
                    pane_id: pane_id.clone(),
                    workspace_id: workspace_id.clone(),
                    released: agent.is_none(),
                    agent,
                    final_status: None,
                };
                self.run_agent_hooks(&EventEnvelope {
                    event: EventKind::PaneAgentDetected,
                    data,
                });
            }
            if let Some(agent_status) = status {
                let Some(terminal) = self.state.terminals.get(&id) else {
                    continue;
                };
                let shown = terminal.effective_presentation();
                let data = EventData::PaneAgentStatusChanged {
                    pane_id,
                    workspace_id,
                    agent_status,
                    agent: terminal.effective_agent_label().map(str::to_owned),
                    title: shown.title,
                    display_agent: shown.display_agent,
                    state_labels: shown.state_labels,
                };
                self.run_agent_hooks(&EventEnvelope {
                    event: EventKind::PaneAgentStatusChanged,
                    data,
                });
            }
        }
    }
}

/// A terminal, its agent if that is another one, and its state if that is another one.
type AgentNews = (String, Option<Option<String>>, Option<AgentStatus>);

fn agent_news(before: &Agents, now: &Agents) -> Vec<AgentNews> {
    let gone = before
        .keys()
        .filter(|terminal| !now.contains_key(*terminal))
        .map(|terminal| (terminal.clone(), Some(None), None));
    let news = now.iter().filter_map(|(terminal, heard)| {
        let known = before.get(terminal);
        let agent = known.is_none_or(|known| known.agent != heard.agent);
        let was = known.map_or(AgentStatus::Unknown, |known| known.status);
        let status = was != heard.status;
        (agent || status).then(|| {
            (
                terminal.clone(),
                agent.then(|| Some(heard.agent.clone())),
                status.then_some(heard.status),
            )
        })
    });
    news.chain(gone).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_holder_tells_only_what_the_last_one_did_not() {
        let agents = |list: &[(&str, &str, AgentStatus)]| -> Agents {
            let agents = list.iter().map(|(terminal, agent, status)| {
                ((*terminal).to_owned(), Heard::new(agent, *status))
            });
            agents.collect()
        };
        use AgentStatus::{Blocked, Idle, Unknown, Working};
        let before = agents(&[("t1", "a", Idle), ("t2", "a", Working), ("t3", "a", Idle)]);
        let now = agents(&[
            ("t1", "a", Idle),
            ("t2", "a", Blocked),
            ("t4", "b", Idle),
            ("t5", "b", Unknown),
        ]);
        let new = |agent: &str| Some(Some(agent.to_owned()));
        assert_eq!(
            agent_news(&before, &now),
            [
                ("t2".to_owned(), None, Some(Blocked)),
                ("t4".to_owned(), new("b"), Some(Idle)),
                ("t5".to_owned(), new("b"), None),
                ("t3".to_owned(), Some(None), None),
            ]
        );
        assert_eq!(agent_news(&now, &now), []);
    }
}
