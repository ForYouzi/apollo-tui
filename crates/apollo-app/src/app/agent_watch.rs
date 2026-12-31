//! One process for all looks which agents run and how those are that tell nothing: the holder of
//! the lease `detect`, the helper or a window. It writes what it finds, and every process, this
//! one too, takes it from there.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::settings_watch::Look as LookAtSettings;
use super::way_back::WaysBack;
use super::App;
use crate::api::schema::Method;
use crate::core::Core;
use crate::detect::processes::{Processes, Sight};
use crate::detect::{agent_label, Agent, AgentState};
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};
use crate::layout::PaneId;
use crate::pane::Watched;
use crate::place::{place, Ended, Run};
use crate::shared::agents::Owner;
use crate::shared::lease::{self, Holder};
use crate::shared::records::{Record, BY_PROGRAM, BY_SCREEN};
use crate::shared::sync::{Clock, SystemClock};
use crate::terminal::TerminalId;

pub(super) const LEASE: &str = "detect";
/// How often the processes of a known agent are looked at.
const KNOWN_AGAIN: Duration = Duration::from_secs(5);
/// A launcher starts its agent some time after it came in front.
const NEW_FAST: Duration = Duration::from_millis(1500);
const NEW_FAST_AGAIN: Duration = Duration::from_millis(500);
const NEW_SLOW: Duration = Duration::from_secs(8);
const NEW_SLOW_AGAIN: Duration = Duration::from_secs(2);
/// So long an agent has to look like none before it counts as gone.
const MISSED: Duration = Duration::from_secs(30);
/// So often what is in front is looked at in a row while nobody can tell what it is.
const UNCLEAR_FAST: u32 = 6;
const UNCLEAR_MOST: Duration = Duration::from_secs(30);

/// How long a window on another machine waits for the helper of that machine.
const HELPER_FIRST: Duration = Duration::from_secs(5);

pub(super) struct AgentWatch {
    lease: Holder,
    holds: bool,
    looks: HashMap<TerminalId, Look>,
    order: u64,
    ways_back: WaysBack,
    /// Whether agents go on with their conversation when their terminal comes back.
    returns: bool,
    /// Before this it leaves the agents of another machine to the helper, and draws first.
    from: Instant,
}

/// What is known about the processes of one terminal.
struct Look {
    /// The process in front, and since when.
    front: Option<u32>,
    since: Instant,
    next: Option<Instant>,
    asking: bool,
    /// The agent that was known when core was asked.
    asked_with: Option<Owner>,
    /// Since when nobody can tell what is in front, and how often that was seen.
    unclear: Option<(Instant, u32)>,
    /// The agent has the terminal, so that its screen says how it is.
    in_front: bool,
    appeared: Option<Instant>,
}

impl Look {
    fn new(front: Option<u32>, now: Instant) -> Self {
        Self {
            front,
            since: now,
            next: Some(now),
            asking: false,
            asked_with: None,
            unclear: None,
            in_front: false,
            appeared: None,
        }
    }

    /// When to look for an agent that isn't there yet.
    fn next_for_new(&self, now: Instant) -> Instant {
        now + match now.duration_since(self.since) {
            age if age <= NEW_FAST => NEW_FAST_AGAIN,
            age if age <= NEW_SLOW => NEW_SLOW_AGAIN,
            _ => KNOWN_AGAIN,
        }
    }

    /// Notes what was seen and when to look again. An agent that is known and looked like none for too
    /// long is gone, unless its hook told a conversation: then it is the agent for as long as it lives.
    fn saw(&mut self, mut sight: Sight, is_known: bool, has_told: bool, now: Instant) -> Sight {
        let (since, before) = self.unclear.unwrap_or((now, 0));
        let looks = before + 1;
        self.unclear = (sight == Sight::Unclear).then_some((since, looks));
        if self.unclear.is_some() && is_known && !has_told && now.duration_since(since) >= MISSED {
            sight = Sight::Gone;
        }
        self.in_front = match sight {
            Sight::InFront(..) => true,
            Sight::Unclear => is_known,
            _ => false,
        };
        self.next = Some(match sight {
            Sight::Gone => self.next_for_new(now),
            Sight::Unclear if is_known => now + pause_while_unclear(looks).min(KNOWN_AGAIN),
            Sight::Unclear => now + pause_while_unclear(looks),
            _ => now + KNOWN_AGAIN,
        });
        sight
    }
}

/// When to look again at what is unclear, after so many looks. A program that only starts the agent
/// can be in front, and core tells no news when the agent comes.
fn pause_while_unclear(looks: u32) -> Duration {
    match looks.checked_sub(UNCLEAR_FAST + 1) {
        None => NEW_FAST_AGAIN,
        Some(slow) => Duration::from_secs(1 << slow.min(5)).min(UNCLEAR_MOST),
    }
}

impl AgentWatch {
    pub(super) fn new(me: &str, returns: bool) -> Self {
        Self {
            lease: Holder::new(LEASE, me),
            holds: false,
            looks: HashMap::new(),
            order: 0,
            ways_back: WaysBack::default(),
            returns,
            from: match crate::core::machines::elsewhere() {
                Some(_) if crate::engine::has_window() => Instant::now() + HELPER_FIRST,
                _ => Instant::now(),
            },
        }
    }

    pub(super) fn holds(&self) -> bool {
        self.holds
    }

    /// Orders the reports of all holders, one after the other.
    fn next_order(&mut self) -> u64 {
        self.order = SystemClock.now_ms().max(self.order + 1);
        self.order
    }
}

/// Whether two processes are one agent: a launcher and its child are.
fn is_same_agent(one: Owner, other: Owner) -> bool {
    one == other || (one.group.is_some() && one.group == other.group)
}

/// What core says about the processes of a terminal, or none when it can't tell.
pub(super) fn processes(core: &Core, terminal: &str) -> Option<Processes> {
    processes_within(core, terminal, Duration::from_secs(20))
}

/// The same, for somebody who can't wait long.
pub(super) fn processes_within(
    core: &Core,
    terminal: &str,
    patience: Duration,
) -> Option<Processes> {
    list(core, terminal, patience).map(|answer| Processes::read(&answer))
}

fn list(core: &Core, terminal: &str, patience: Duration) -> Option<Value> {
    core.call_for("terminal.processes", json!({"terminal": terminal}), patience)
        .map_err(|error| {
            tracing::debug!(
                "no list of the processes of {}: {}",
                crate::logging::terminal(terminal),
                crate::logging::known(&error)
            );
        })
        .ok()
}

/// The name of the shell in a terminal, when it waits for a command. What is typed into a script
/// that asks something would be its answer.
pub(super) fn idle_shell(core: &Core, terminal: &str, shell: u32) -> Option<String> {
    let answer = list(core, terminal, Duration::from_secs(20))?;
    let name = Processes::read(&answer).idle_shell(shell)?;
    let mut listed = answer["processes"].as_array()?.iter();
    let own = listed.find(|process| process["pid"] == shell)?;
    let argv: Vec<&str> = own["argv"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let kind = kind_of(&name);
    if runs_a_script(kind, &argv) {
        return None;
    }
    if has_line_editor(kind, &argv) && !place().facts().is_windows() && terminal_mode(shell).is_some_and(|mode| !is_at_prompt(&mode)) {
        return None;
    }
    Some(name)
}

/// `-zsh` and `/bin/zsh` are `zsh`.
fn kind_of(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name).trim_start_matches('-')
}

/// The shells whose editor is on only at their prompt. `ksh` reads an answer with it too.
fn has_line_editor(kind: &str, argv: &[&str]) -> bool {
    match kind {
        "zsh" => !argv.iter().any(|option| {
            let option = option.to_ascii_lowercase().replace('_', "");
            option.starts_with('+') && option.contains('z') || option.ends_with("nozle") || option.ends_with("no-zle")
        }),
        "bash" => !argv.contains(&"--noediting"),
        "tcsh" | "csh" => true,
        _ => false,
    }
}

/// Whether the shell of this command line runs a file or a text instead of what a person types.
fn runs_a_script(kind: &str, argv: &[&str]) -> bool {
    match kind {
        "sh" | "ash" | "bash" | "dash" | "zsh" | "ksh" | "mksh" => {}
        "csh" | "tcsh" => {
            let first = argv.iter().skip(1).find(|word| !word.starts_with('-'));
            return first.is_some() || argv.iter().skip(1).any(|word| word.starts_with('-') && word.contains('c'));
        }
        "fish" | "nu" => return runs_a_script_of_fish_or_nu(argv),
        _ => return false,
    }
    let mut reads_what_is_typed = false;
    let mut rest = argv.iter().skip(1);
    while let Some(option) = rest.next() {
        match *option {
            "-" | "--" => return rest.next().is_some() && !reads_what_is_typed,
            "--rcfile" | "--init-file" => _ = rest.next(),
            long if long.starts_with("--") => {}
            short if short.starts_with(['-', '+']) => {
                // What stands behind an `o` is the name of an option, here or in the next word.
                let end = short.find(['o', 'O']);
                let letters = &short[..end.unwrap_or(short.len())];
                if short.starts_with('-') {
                    if letters.contains('c') {
                        return true;
                    }
                    reads_what_is_typed |= letters.contains('s');
                }
                if end.is_some_and(|end| end + 1 == short.len()) {
                    rest.next();
                }
            }
            _ => return !reads_what_is_typed,
        }
    }
    false
}

fn runs_a_script_of_fish_or_nu(argv: &[&str]) -> bool {
    let mut rest = argv.iter().skip(1);
    while let Some(option) = rest.next() {
        match *option {
            "-c" | "--command" | "--commands" => return true,
            // These have a value behind them.
            "-C" | "--init-command" | "-d" | "--debug" | "-o" | "--debug-output" | "-f" | "--features" | "-e"
            | "--execute" | "--config" | "--env-config" | "--plugin-config" | "--log-level" => {
                rest.next();
            }
            option if option.starts_with("--command=") => return true,
            option if option.starts_with('-') => {}
            _ => return true,
        }
    }
    false
}

/// What `stty` says about the terminal of a shell on the machine of this process.
fn terminal_mode(shell: u32) -> Option<String> {
    const LOOK: &str = r#"if [ -e "/proc/$1/fd/0" ]; then exec stty -a <"/proc/$1/fd/0"; fi
name=$(ps -o tty= -p "$1") && exec stty -a <"/dev/${name%% *}""#;
    let ended = place().run(&Run {
        argv: &["/bin/sh", "-c", LOOK, "sh", &shell.to_string()],
        limit: Duration::from_secs(2),
        ..Run::default()
    });
    ended.ok().filter(Ended::succeeded).map(|ended| ended.text())
}

/// The editor of a line takes each key itself, without an echo. A command, and a shell that reads an
/// answer, leave at least one of both to the terminal. Only a hidden answer of one key looks the same.
fn is_at_prompt(mode: &str) -> bool {
    let has = |wanted| mode.split([' ', ';', '\n']).any(|word| word == wanted);
    has("-icanon") && has("-echo")
}

impl App {
    fn watch(&mut self) -> Option<&mut AgentWatch> {
        self.on_core.as_mut().map(|on| &mut on.watch)
    }

    /// Whether this process does for all others what only one does.
    pub(super) fn leads(&self) -> bool {
        self.on_core.as_ref().is_some_and(|on| on.watch.holds())
    }

    /// The lease changed, mostly because its holder goes on. What waits for a key must not wait for
    /// this.
    pub(super) fn ask_about_lease(&self) {
        self.read_later(lease::document(LEASE), CoreNews::Lease);
    }

    /// Another process took or left the lease, or goes on with it.
    pub(super) fn hear_lease(&mut self, mut doc: Value) {
        if let Some(watch) = self.watch() {
            let version = doc["version"].as_u64().unwrap_or(0);
            watch.lease.hear(doc["value"].take(), version, &SystemClock);
        }
    }

    /// Looks at the agents, if that is the task of this process.
    pub(super) fn watch_agents(&mut self) {
        if !matches!(crate::engine::role(), Some(Role::Window | Role::Helper)) {
            return;
        }
        let (Some(store), Some(core), Some(me)) = (self.store(), self.core(), self.my_name())
        else {
            return;
        };
        let Some(watch) = self.watch() else { return };
        if Instant::now() < watch.from {
            return;
        }
        let holds = watch.lease.keep(store.as_ref(), &SystemClock);
        let turned = std::mem::replace(&mut watch.holds, holds) != holds;
        if turned {
            tracing::debug!("{} the agents", if holds { "watches" } else { "no longer watches" });
            watch.looks.clear();
            watch.ways_back = WaysBack::default();
            self.lead_conversations(holds);
            self.look_at_settings(LookAtSettings::Leads(holds));
            let Some(watch) = self.watch() else { return };
            if holds {
                let document = watch.lease.document().to_owned();
                crate::engine::at_exit(move || lease::give_back(store.as_ref(), &document, &me));
                if let Some(on) = &mut self.on_core {
                    on.agents.look_at_names();
                }
            } else {
                let terminals: Vec<_> = self.state.terminals.keys().cloned().collect();
                terminals.iter().for_each(|terminal| self.aim_screen(terminal));
            }
        }
        if holds {
            self.look_at_processes(&core);
        }
    }

    /// Before a command answers: something has to watch the agents, and what nobody saw yet has to
    /// be known.
    pub(crate) fn prepare_command(&mut self, method: &Method) {
        let about_terminals = [
            "agent.", "events.", "layout.", "pane.", "plugin.", "session.", "tab.", "team.",
            "workspace.", "worktree.",
        ];
        let name = method.operation().name;
        let (Some(core), Some(store)) = (self.core(), self.store()) else { return };
        if !about_terminals.iter().any(|start| name.starts_with(start)) {
            return;
        }
        if !lease::is_held(store.as_ref(), &SystemClock, LEASE) {
            crate::helper::ensure(&core);
            self.recognize_busy();
        }
        if matches!(name, "agent.get" | "agent.list" | "pane.get" | "pane.list") {
            self.wait_for_screens();
        }
    }

    /// Looks which agents run where the shell is not in front.
    fn recognize_busy(&mut self) {
        let Some(on) = &self.on_core else { return };
        let busy: Vec<TerminalId> = self
            .state
            .terminals
            .keys()
            .filter(|id| {
                on.agents.owner(id.as_str()).is_some()
                    || on
                        .agents
                        .record(id.as_str())
                        .is_some_and(|record| !record.shell_waits())
            })
            .cloned()
            .collect();
        busy.iter().for_each(|id| self.recognize_agent(id));
    }

    fn look_at_processes(&mut self, core: &Arc<Core>) {
        let now = Instant::now();
        let terminals: Vec<TerminalId> = self.state.terminals.keys().cloned().collect();
        let Some(on) = &mut self.on_core else { return };
        on.watch.looks.retain(|id, _| terminals.contains(id));
        for id in &terminals {
            let Some(record) = on.agents.record(id.as_str()) else {
                continue;
            };
            if record.pid.is_none() {
                // Its program was lost. What is known about the agent brings it back.
                on.watch.looks.remove(id);
                continue;
            }
            let front = record.front.as_ref().map(|front| front.pid);
            let look = on
                .watch
                .looks
                .entry(id.clone())
                .or_insert_with(|| Look::new(front, now));
            if look.front != front {
                *look = Look {
                    asking: look.asking,
                    asked_with: look.asked_with,
                    in_front: look.in_front,
                    appeared: look.appeared,
                    ..Look::new(front, now)
                };
            }
            if record.shell_waits() && on.agents.owner(id.as_str()).is_none() {
                // Nothing was there before.
                look.next = None;
                continue;
            }
            if look.next.is_none() {
                // The shell became another program, as with `exec`.
                (look.since, look.next) = (now, Some(now));
            }
            if look.asking || look.next.is_none_or(|next| now < next) {
                continue;
            }
            look.asking = true;
            look.asked_with = on.agents.owner(id.as_str()).map(|(_, owner)| owner);
            let (core, events, id) = (core.clone(), self.event_tx.clone(), id.clone());
            let asking = crate::thread_spawn::spawn_named("apollo-processes", move || {
                let list = processes(&core, id.as_str());
                let _ = events.blocking_send(AppEvent::Core(CoreNews::Processes(id, list)));
            });
            if let Err(error) = asking {
                tracing::debug!(
                    "cannot look at the processes of a terminal: {}",
                    crate::logging::known(&error)
                );
            }
        }
    }

    /// Core listed the processes of a terminal.
    pub(super) fn hear_processes(&mut self, id: &TerminalId, list: Option<Processes>) {
        let now = Instant::now();
        let known = self
            .on_core
            .as_ref()
            .and_then(|on| on.agents.owner(id.as_str()));
        let has_told = self
            .on_core
            .as_ref()
            .is_some_and(|on| on.agents.has_conversation(id.as_str()));
        let Some(look) = self.watch().and_then(|watch| watch.looks.get_mut(id)) else {
            return;
        };
        look.asking = false;
        let lost = |record: &Record| record.pid.is_none();
        if self
            .on_core
            .as_ref()
            .is_none_or(|on| on.agents.record(id.as_str()).is_none_or(lost))
        {
            return;
        }
        let Some(look) = self.watch().and_then(|watch| watch.looks.get_mut(id)) else {
            return;
        };
        let Some(list) = list else {
            look.next = Some(look.next_for_new(now));
            return;
        };
        // Another process found an agent meanwhile. This list can be older than that agent, and
        // would say that it is gone.
        if look.asked_with != known.map(|(_, owner)| owner) {
            look.next = Some(now);
            return;
        }
        let sight = list.look_for(known, &crate::detect::Here);
        let sight = look.saw(sight, known.is_some(), has_told, now);
        // While it is unclear, what is known can be of an agent before this one.
        let runs = matches!(sight, Sight::InFront(..) | Sight::Behind);
        match sight {
            Sight::InFront(agent, owner) if known != Some((agent, owner)) => {
                let same = known
                    .is_some_and(|(old, before)| old == agent && is_same_agent(before, owner));
                if !same {
                    look.appeared = Some(now);
                }
                self.agent_appeared(id, agent, owner);
            }
            Sight::Gone => {
                if let Some((_, owner)) = known {
                    self.agent_ended(id, owner);
                }
            }
            _ => {}
        }
        if runs {
            self.write_way_back(id);
        }
        self.aim_screen(id);
    }

    /// Says on the terminal how its agent starts again, if that is the task of this process.
    pub(super) fn write_way_back(&self, id: &TerminalId) {
        let (Some(core), Some(on)) = (self.core(), &self.on_core) else {
            return;
        };
        let known = on
            .agents
            .owner(id.as_str())
            .zip(on.agents.record(id.as_str()));
        if let Some((runs, record)) = known.filter(|_| on.watch.holds) {
            let (ways, returns) = (&on.watch.ways_back, on.watch.returns);
            ways.write(&core, id.as_str(), runs, &record.labels, returns);
        }
    }

    /// Whether agents come back from now on. Their terminals say it at once.
    pub(super) fn agents_return(&mut self, returns: bool) {
        let Some(watch) = self.watch() else { return };
        watch.returns = returns;
        let terminals: Vec<TerminalId> = self.state.terminals.keys().cloned().collect();
        terminals.iter().for_each(|id| self.write_way_back(id));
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
        let mut ended = false;
        self.change_seen_agent(id, None, |terminal, known| {
            ended = known == Some(owner);
            if ended {
                terminal.end_agent();
            }
        });
        if ended {
            self.report_screen(id, None, AgentState::Unknown);
        }
    }

    /// Lets the pane of an agent that tells nothing read its screen. The helper shows only such
    /// panes to itself.
    pub(super) fn aim_screen(&mut self, id: &TerminalId) {
        let Some(on) = &self.on_core else { return };
        let look = on.watch.looks.get(id).filter(|look| look.in_front);
        let quiet = on.agents.record(id.as_str()).is_some_and(|record| {
            !record.suspended
                && record
                    .status_by
                    .as_deref()
                    .is_none_or(|by| by == BY_SCREEN)
        });
        let agent = self
            .state
            .terminals
            .get(id)
            .and_then(|terminal| terminal.detected_agent);
        let watched = look
            .filter(|_| on.watch.holds && quiet)
            .and_then(|look| {
                Some(Watched {
                    agent: agent?,
                    appeared: look.appeared,
                })
            });
        if crate::engine::role() != Some(Role::Helper) {
            // A window has the screens of the panes, but not of what they started.
            if watched.is_some() && self.child(id).is_some() {
                self.show_terminal_to_read(id);
            }
        } else {
            match watched {
                Some(_) => self.show_terminal_to_read(id),
                None => drop(self.terminal_runtimes.remove(id)),
            }
        }
        if let Some(runtime) = self.terminal_runtimes.get(id) {
            runtime.watch_screen(watched);
        }
    }

    /// The screen of a pane says something new.
    pub(super) fn screen_changed(&mut self, pane_id: PaneId, agent: Option<Agent>, state: AgentState) {
        let id = self
            .state
            .terminals
            .keys()
            .find(|id| super::children::pane_showing(&self.state, id) == Some(pane_id))
            .cloned();
        if let Some(id) = id {
            self.report_screen(&id, agent, state);
        }
    }

    /// Tells core what the screen of an agent shows. It is a guess: core drops it while the agent
    /// says something itself.
    fn report_screen(&mut self, id: &TerminalId, agent: Option<Agent>, state: AgentState) {
        let (Some(core), Some(on)) = (self.core(), &mut self.on_core) else {
            return;
        };
        let by = on
            .agents
            .record(id.as_str())
            .and_then(|record| record.status_by.clone());
        if !on.watch.lease.may_act(&SystemClock) || by.as_deref() == Some(BY_PROGRAM) {
            return;
        }
        let word = match state {
            AgentState::Working => "working",
            AgentState::Blocked => "blocked",
            AgentState::Idle => "idle",
            AgentState::Unknown if by.as_deref() == Some(BY_SCREEN) => "clear",
            AgentState::Unknown => return,
        };
        let order = on.watch.next_order();
        core.post(
            "terminal.report",
            json!({
                "terminal": id.as_str(),
                "state": word,
                "app": agent.map(agent_label),
                "source": BY_SCREEN,
                "seq": order,
                "weak": true,
            }),
        );
    }

    /// The first prompt of an agent whose state is not clear is there, or went away.
    pub(super) fn prompt_seen(&mut self, pane_id: PaneId, ready: bool) {
        let id = self
            .state
            .terminals
            .keys()
            .find(|id| super::children::pane_showing(&self.state, id) == Some(pane_id))
            .cloned();
        if let Some(id) = id.filter(|_| self.leads()) {
            self.change_agent(&id, |terminal| terminal.prompt_ready(ready));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_with_a_script_does_not_wait_for_commands() {
        for (line, runs) in [
            ("zsh", false),
            ("-zsh", false),
            ("bash --norc --noediting", false),
            ("bash --rcfile file -i", false),
            ("bash -O extglob -l", false),
            ("zsh -o vi -i", false),
            ("sh -s one", false),
            ("sh -s -- one", false),
            ("sh +s ask.sh", true),
            ("bash -s -c question", true),
            ("zsh -onoclobber", false),
            ("bash -onocaseglob -i", false),
            ("zsh -oshwordsplit ask.sh", true),
            ("tcsh -l", false),
            ("tcsh -f ask.csh", true),
            ("csh -fc question", true),
            ("fish -l -C greet", false),
            ("fish ask.fish", true),
            ("fish --command=question", true),
            ("nu --config file", false),
            ("nu ask.nu", true),
            ("sh ask.sh", true),
            ("/bin/sh -e ask.sh one", true),
            ("bash -ic question", true),
            ("bash -o posix ask.sh", true),
            ("dash -- ask.sh", true),
            ("pwsh -File ask.ps1", false),
        ] {
            let argv: Vec<_> = line.split(' ').collect();
            assert_eq!(runs_a_script(kind_of(argv[0]), &argv), runs, "{line}");
        }
    }

    #[test]
    fn a_shell_without_its_line_editor_is_not_asked_for_it() {
        for (line, has_one) in [
            ("zsh -f", true),
            ("-zsh", true),
            ("zsh +Z", false),
            ("zsh -o nozle", false),
            ("zsh --no-zle", false),
            ("bash -l", true),
            ("bash --noediting", false),
            ("tcsh", true),
            ("ksh", false),
            ("sh", false),
            ("fish", false),
        ] {
            let argv: Vec<_> = line.split(' ').collect();
            assert_eq!(has_line_editor(kind_of(argv[0]), &argv), has_one, "{line}");
        }
    }

    /// As `stty -a` of macOS and of Linux writes it.
    #[test]
    fn a_line_editor_takes_the_echo_and_the_lines() {
        let macos = "speed 9600 baud; 24 rows; 80 columns;\nlflags: ICANON isig iexten ECHO echoe -echok echoke\n";
        let linux = "speed 38400 baud; rows 24; columns 80; line = 0;\nisig ICANON iexten ECHO echoe echok -echonl\n";
        for text in [macos, linux] {
            for (icanon, echo, at_prompt) in [
                ("-icanon", "-echo", true),
                ("icanon", "echo", false),
                ("-icanon", "echo", false),
                ("icanon", "-echo", false),
            ] {
                let mode = text.replace("ICANON", icanon).replace("ECHO", echo);
                assert_eq!(is_at_prompt(&mode), at_prompt, "{mode}");
            }
        }
    }

    /// The seconds between the looks at something that stays unclear, and what comes out at the end.
    fn looks(is_known: bool, has_told: bool, seconds: u64) -> (Vec<f32>, Sight) {
        let start = Instant::now();
        let (mut look, mut now) = (Look::new(Some(7), start), start);
        let mut pauses = Vec::new();
        loop {
            let sight = look.saw(Sight::Unclear, is_known, has_told, now);
            let next = look.next.unwrap();
            if sight == Sight::Gone || next > start + Duration::from_secs(seconds) {
                return (pauses, sight);
            }
            pauses.push((next - now).as_secs_f32());
            now = next;
        }
    }

    #[test]
    fn what_is_unclear_is_looked_at_again_soon_and_never_forgotten() {
        let (pauses, sight) = looks(false, false, 200);
        let fast = [0.5; 6];
        let slow = [1.0, 2.0, 4.0, 8.0, 16.0, 30.0, 30.0, 30.0, 30.0, 30.0];
        assert_eq!(pauses, [&fast[..], &slow].concat());
        assert_eq!(sight, Sight::Unclear, "an agent that comes late is still found");
    }

    #[test]
    fn an_agent_that_looks_like_none_is_gone_unless_it_told_a_conversation() {
        let (pauses, sight) = looks(true, false, 200);
        assert_eq!(sight, Sight::Gone);
        assert!((30.0..36.0).contains(&pauses.iter().sum::<f32>()), "{pauses:?}");
        assert!(pauses.iter().all(|pause| *pause <= 5.0));
        assert_eq!(looks(true, true, 200).1, Sight::Unclear);
    }

    #[test]
    fn once_it_is_clear_the_count_begins_again() {
        let now = Instant::now();
        let mut look = Look::new(Some(7), now);
        for _ in 0..9 {
            look.saw(Sight::Unclear, false, false, now);
        }
        assert!(!look.in_front, "the screen is of no agent yet");
        let owner = Owner { pid: 7, started_ms: 1, group: None };
        look.saw(Sight::InFront(Agent::Claude, owner), true, false, now);
        assert_eq!((look.in_front, look.next), (true, Some(now + KNOWN_AGAIN)));
        look.saw(Sight::Unclear, true, false, now);
        assert_eq!((look.in_front, look.next), (true, Some(now + NEW_FAST_AGAIN)));
    }
}
