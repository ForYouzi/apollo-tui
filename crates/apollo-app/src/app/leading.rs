//! What only one of all windows does: it holds the lease `windows`. Core says which agents run and
//! how they are. The one that leads keeps what core has no place for: the documents about agents,
//! their names, how they start again, and the panes of programs that ended.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::idle_shell::processes;
use super::settings_watch::Look;
use super::way_back::WaysBack;
use super::App;
use crate::api::schema::Method;
use crate::core::Core;
use crate::detect::processes::{Processes, Sight};
use crate::detect::{agent_label, Agent};
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::shared::agents::Owner;
use crate::shared::lease::{self, Holder};
use crate::shared::sync::SystemClock;
use crate::terminal::TerminalId;

pub(super) const LEASE: &str = "windows";
/// How often it looks for what others left unfinished.
const TIDY_EVERY: Duration = Duration::from_secs(30);
/// How often it looks whether the lease is free or needs a renewal. Mostly that asks nobody.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// So long an agent has to look like none before it counts as gone.
const MISSED: Duration = Duration::from_secs(30);
const DRAWN_BY_THEN: Duration = Duration::from_secs(2);

pub(super) struct Leading {
    /// The thread with the lease looks at it when it hears from here.
    lease: Option<Sender<()>>,
    holds: bool,
    tidy_at: Instant,
    ways_back: WaysBack,
    /// Whether agents go on with their conversation when their terminal comes back.
    returns: bool,
    /// The terminals whose processes core lists now.
    asked: HashSet<TerminalId>,
    /// Agents that live and look like none, while core sees none, and since when.
    unclear: HashMap<TerminalId, Instant>,
}

impl Leading {
    pub(super) fn new(returns: bool) -> Self {
        Self {
            lease: None,
            holds: false,
            tidy_at: Instant::now() + TIDY_EVERY,
            ways_back: WaysBack::default(),
            returns,
            asked: HashSet::new(),
            unclear: HashMap::new(),
        }
    }
}

impl App {
    fn leading(&mut self) -> Option<&mut Leading> {
        self.on_core.as_mut().map(|on| &mut on.leading)
    }

    /// Whether this process does for all others what only one does.
    pub(super) fn leads(&self) -> bool {
        self.on_core.as_ref().is_some_and(|on| on.leading.holds)
    }

    /// Tries to lead from now on, in a thread: a key must not wait for the core of another machine.
    pub(super) fn follow_lease(&mut self) -> std::io::Result<()> {
        if crate::engine::role() != Some(Role::Window) {
            return Ok(());
        }
        let (Some(store), Some(me)) = (self.store(), self.my_name()) else { return Ok(()) };
        let (tell, told) = std::sync::mpsc::channel();
        let events = self.event_tx.clone();
        crate::thread_spawn::spawn_named("apollo-lease", move || {
            let mut lease = Holder::new(LEASE, &me);
            let mut held = false;
            let (left, name) = (store.clone(), me.clone());
            // It gives back only what is its own.
            crate::engine::at_exit(move || {
                lease::give_back(left.as_ref(), &lease::document(LEASE), &name);
            });
            loop {
                let holds = lease.keep(store.as_ref(), &SystemClock);
                let turned = std::mem::replace(&mut held, holds) != holds;
                let news = AppEvent::Core(CoreNews::Leads(holds));
                if turned && events.blocking_send(news).is_err() {
                    return;
                }
                match told.recv_timeout(LOOK_EVERY) {
                    Ok(()) => lease.look_again(),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })?;
        if let Some(leading) = self.leading() {
            leading.lease = Some(tell);
        }
        Ok(())
    }

    /// The document of the lease changed, mostly because its holder goes on.
    pub(super) fn look_at_lease(&mut self) {
        if let Some(lease) = self.leading().and_then(|leading| leading.lease.as_ref()) {
            let _ = lease.send(());
        }
    }

    /// This window leads now, or another one does.
    pub(super) fn hear_who_leads(&mut self, holds: bool) {
        let Some(leading) = self.leading() else { return };
        leading.holds = holds;
        leading.ways_back = WaysBack::default();
        leading.unclear.clear();
        tracing::debug!("{} the windows", if holds { "leads" } else { "no longer leads" });
        self.lead_conversations(holds);
        self.look_at_settings(Look::Leads(holds));
        if holds {
            if let Some(on) = &mut self.on_core {
                on.agents.look_at_names();
            }
            self.keep_all_agents();
        }
    }

    /// Does what only one window does, if it is this one.
    pub(super) fn lead(&mut self) {
        if crate::engine::role() == Some(Role::Command) {
            // Only one that goes on hears something new.
            let heard = self.on_core.as_mut().is_some_and(|on| on.agents.take_changed());
            if heard && self.nobody_leads() {
                self.tidy_names_now();
            }
            return;
        }
        let now = Instant::now();
        let Some(leading) = self.leading().filter(|leading| leading.holds) else { return };
        let is_due = now >= leading.tidy_at;
        if is_due {
            leading.tidy_at = now + TIDY_EVERY;
        }
        self.tidy_names();
        if is_due {
            self.forget_gone_agents();
            self.keep_all_agents();
        }
    }

    /// Before a command answers: what core knows about the agents has to be in their documents, also
    /// while no window is open.
    pub(crate) fn prepare_command(&mut self, method: &Method) {
        let about_terminals = [
            "agent.", "events.", "layout.", "pane.", "plugin.", "session.", "tab.", "team.",
            "workspace.", "worktree.",
        ];
        let name = method.operation().name;
        if !about_terminals.iter().any(|start| name.starts_with(start)) {
            return;
        }
        if self.nobody_leads() {
            if let (None, Some(core)) = (crate::core::machines::elsewhere(), self.core()) {
                let on = self.on_core.as_ref();
                if on.is_some_and(|on| on.agents.records.iter().any(|(_, record)| is_helper(record))) {
                    end_old_helpers(&core);
                }
            }
            for id in self.terminals_to_keep() {
                match self.agent_to_keep(&id) {
                    Some(Keep::New(agent, owner)) => self.agent_appeared(&id, agent, owner),
                    Some(Keep::Unsure) => self.recognize_agent(&id),
                    None => {}
                }
                let on = self.on_core.as_ref();
                // The label of an agent that is over says nothing.
                if on.is_some_and(|on| on.agents.owner(id.as_str()).is_some()) {
                    self.hear_conversation(&id);
                }
            }
            self.tidy_names_now();
        }
        if matches!(name, "agent.get" | "agent.list" | "pane.get" | "pane.list") {
            self.wait_for_screens();
        }
    }

    /// Whether this is a command and no window is there that leads.
    fn nobody_leads(&self) -> bool {
        crate::engine::role() == Some(Role::Command)
            && self
                .store()
                .is_some_and(|store| !lease::is_held(store.as_ref(), &SystemClock, LEASE))
    }

    fn terminals_to_keep(&self) -> Vec<TerminalId> {
        self.state.terminals.keys().cloned().collect()
    }

    pub(super) fn keep_all_agents(&mut self) {
        for id in self.terminals_to_keep() {
            self.keep_agent(&id);
            self.write_way_back(&id);
        }
    }

    /// Brings what core says about the agent of a terminal into its document. While no window is
    /// open, a command that goes on does it, such as one that waits for an agent.
    pub(super) fn keep_agent(&mut self, id: &TerminalId) {
        let keep = self.agent_to_keep(id);
        if keep != Some(Keep::Unsure) {
            // Core sees it again, or another one.
            if let Some(leading) = self.leading() {
                leading.unclear.remove(id);
            }
        }
        let Some(keep) = keep else { return };
        if !self.leads() && !self.nobody_leads() {
            return;
        }
        match keep {
            Keep::New(agent, owner) => {
                self.agent_appeared(id, agent, owner);
                self.write_way_back(id);
            }
            Keep::Unsure => self.ask_for_processes(id),
        }
    }

    fn agent_to_keep(&self, id: &TerminalId) -> Option<Keep> {
        let agents = &self.on_core.as_ref()?.agents;
        // Without a program it was lost. What is known about the agent brings it back.
        let record = agents.record(id.as_str()).filter(|record| record.pid.is_some())?;
        what_to_keep(agents.owner(id.as_str()), record.agent.flatten())
    }

    fn ask_for_processes(&mut self, id: &TerminalId) {
        let (Some(core), events) = (self.core(), self.event_tx.clone()) else { return };
        let is_new = self.leading().is_some_and(|leading| leading.asked.insert(id.clone()));
        if !is_new {
            return;
        }
        let terminal = id.clone();
        let asking = crate::thread_spawn::spawn_named("apollo-processes", move || {
            let list = processes(&core, terminal.as_str());
            let _ = events.blocking_send(AppEvent::Core(CoreNews::Processes(terminal, list)));
        });
        if let Err(error) = asking {
            if let Some(leading) = self.leading() {
                leading.asked.remove(id);
            }
            tracing::debug!(
                "cannot look at the processes of a terminal: {}",
                crate::logging::known(&error)
            );
        }
    }

    /// Core listed the processes of a terminal.
    pub(super) fn hear_processes(&mut self, id: &TerminalId, list: Option<Processes>) {
        if let Some(leading) = self.leading() {
            leading.asked.remove(id);
        }
        let Some(list) = list else { return };
        // Core can have said more meanwhile, or another process.
        if let Some(Keep::Unsure) = self.agent_to_keep(id) {
            let owner = self.on_core.as_ref().and_then(|on| on.agents.owner(id.as_str()));
            let sight = self.recognize_agent_in(id, &list);
            let told = self.record(id).and_then(|record| record.agent);
            let Some(leading) = self.leading() else { return };
            // Core tells none also for a moment after its agent is in front again.
            let looks_like_none = match (sight, told, owner) {
                (Sight::Unclear, Some(None), Some((_, owner))) if list.lives(owner.pid) => {
                    let since = leading.unclear.entry(id.clone()).or_insert_with(Instant::now);
                    since.elapsed() >= MISSED
                }
                _ => {
                    leading.unclear.remove(id);
                    false
                }
            };
            if let Some((_, owner)) = owner.filter(|_| looks_like_none) {
                leading.unclear.remove(id);
                self.agent_ended(id, owner);
            }
            self.write_way_back(id);
        }
    }

    /// Says on the terminal how its agent starts again, if that is the task of this process.
    pub(super) fn write_way_back(&self, id: &TerminalId) {
        let (Some(core), Some(on)) = (self.core(), &self.on_core) else {
            return;
        };
        let known = on
            .agents
            .owner(id.as_str())
            .zip(on.agents.record(id.as_str()))
            .filter(|(_, record)| on.leading.holds && record.pid.is_some());
        if let Some((runs, record)) = known {
            let (ways, returns) = (&on.leading.ways_back, on.leading.returns);
            ways.write(&core, id.as_str(), runs, &record.labels, returns);
        }
    }

    /// Whether agents come back from now on. Their terminals say it at once.
    pub(super) fn agents_return(&mut self, returns: bool) {
        let Some(leading) = self.leading() else { return };
        leading.returns = returns;
        self.terminals_to_keep().iter().for_each(|id| self.write_way_back(id));
    }

    /// Notes which agent runs.
    pub(super) fn agent_appeared(&mut self, id: &TerminalId, agent: Agent, owner: Owner) {
        tracing::debug!("{} runs in {}", agent_label(agent), crate::logging::terminal(id.as_str()));
        self.change_seen_agent(id, Some(owner), |terminal, known| {
            let same = terminal.detected_agent == Some(agent)
                && known.is_some_and(|known| is_same_agent(known, owner));
            if !same && terminal.detected_agent.is_some() {
                terminal.end_agent();
            }
            terminal.see_agent(agent);
        });
    }

    /// Notes that the agent with the process `owner` is gone.
    pub(super) fn agent_ended(&mut self, id: &TerminalId, owner: Owner) {
        tracing::debug!("the agent of {} ended", crate::logging::terminal(id.as_str()));
        self.change_seen_agent(id, None, |terminal, known| {
            if known == Some(owner) {
                terminal.end_agent();
            }
        });
    }
}

/// What to do about the document of an agent.
#[derive(Debug, PartialEq)]
enum Keep {
    New(Agent, Owner),
    /// The one in the document may be gone, or live behind what is in front now. Only a look at the
    /// processes tells.
    Unsure,
}

/// `told` is what core says, and none also when it can't say.
fn what_to_keep(known: Option<(Agent, Owner)>, told: Option<(Agent, Owner)>) -> Option<Keep> {
    match (known, told) {
        (None, Some((agent, owner))) => Some(Keep::New(agent, owner)),
        (None, None) => None,
        (Some((agent, owner)), Some((now, by)))
            if agent == now && is_same_agent(owner, by) =>
        {
            None
        }
        (Some(_), _) => Some(Keep::Unsure),
    }
}

/// Whether two processes are one agent: a launcher and its child are.
fn is_same_agent(one: Owner, other: Owner) -> bool {
    one == other || (one.group.is_some() && one.group == other.group)
}

fn is_helper(record: &crate::shared::records::Record) -> bool {
    record.label(crate::shared::repair::HELPER_LABEL) == Some("1")
}

/// Says once in this window why no agent has a state on another machine, when the window is drawn.
pub(super) fn tell_core_without_agents(
    core: Arc<Core>,
    events: tokio::sync::mpsc::Sender<AppEvent>,
) -> std::io::Result<()> {
    let Some(machine) = crate::core::machines::elsewhere().filter(|_| !core.knows_agents()) else {
        return Ok(());
    };
    crate::thread_spawn::spawn_named("apollo-old-core", move || {
        std::thread::sleep(DRAWN_BY_THEN);
        let _ = events.blocking_send(AppEvent::NotDone {
            title: format!("agents on {} show no state", machine.name),
            why: format!("update apollo-core there: apollo machine update {}", machine.name),
        });
    })
    .map(drop)
}

/// Ends the programs that worked in the background until Apollo 1.0.2, on this computer. Core does
/// their work now.
pub(crate) fn end_old_helpers(core: &Core) {
    let Ok(list) = core.call("terminal.list", json!({})) else { return };
    for terminal in list["terminals"].as_array().into_iter().flatten() {
        let is_one = terminal["labels"][crate::shared::repair::HELPER_LABEL] == "1"
            && terminal["address"].as_str().is_some_and(|address| !address.contains('/'));
        if is_one {
            tracing::info!("ends the helper of an older Apollo");
            // With an answer: the connection can end right after this.
            let _ = core.call("terminal.kill", json!({"terminal": terminal["address"]}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_look_at_the_processes_ends_an_agent_that_core_does_not_see() {
        let owner = |pid, group| Owner { pid, started_ms: 5, group };
        let claude = (Agent::Claude, owner(7, Some(7)));
        assert_eq!(what_to_keep(None, None), None);
        assert_eq!(what_to_keep(None, Some(claude)), Some(Keep::New(claude.0, claude.1)));
        assert_eq!(what_to_keep(Some(claude), Some(claude)), None);
        // `npx claude`: core can name the one that started it.
        let child = (Agent::Claude, owner(8, Some(7)));
        assert_eq!(what_to_keep(Some(child), Some(claude)), None);
        for told in [
            None,
            Some((Agent::Codex, owner(7, Some(7)))),
            Some((Agent::Claude, owner(9, Some(9)))),
            Some((Agent::Claude, owner(9, None))),
        ] {
            assert_eq!(what_to_keep(Some(claude), told), Some(Keep::Unsure), "{told:?}");
        }
    }
}
