//! Closing a workspace that has parts on several machines, or only what runs on one of them. The
//! question names each program: what ends now, what ends later, and what runs on. Each machine gets
//! its own part of the close, with what the question named. When something else is there by then,
//! nothing ends there, and the person is asked again. Nothing is closed later, and nothing twice.

use apollo_layout::{shown_panes, Intent, Named, Refused, What, Writer};

use super::far_close::Approval;
use super::joining::Home;
use super::layout_writes::{Failed, Then};
use super::tree::TerminalDetail;
use super::*;
use crate::api::schema::AgentStatus;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum CloseScope {
    /// All of a workspace.
    Space(Home),
    /// What runs on the machine of this part, wherever it is shown.
    Machine(Home),
}

impl CloseScope {
    fn home(&self) -> &Home {
        match self {
            Self::Space(home) | Self::Machine(home) => home,
        }
    }
}

/// A program in the question.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ends {
    pub(super) cli: Option<crate::detect::Agent>,
    pub(super) name: String,
    pub(super) status: AgentStatus,
    /// What it does, or who started it.
    pub(super) says: String,
    /// Its machine, when that is not this computer.
    pub(super) machine: Option<ClientEndpointId>,
}

#[derive(Debug)]
pub(super) struct CloseQuestion {
    scope: CloseScope,
    pub(super) title: String,
    pub(super) about: String,
    pub(super) now: Vec<Ends>,
    /// By the machine that has to be back first.
    pub(super) later: Vec<(String, Vec<Ends>)>,
    pub(super) stays: Vec<Ends>,
    pub(super) note: Option<String>,
    pub(super) button: String,
    /// Why it asks again.
    pub(super) again: bool,
    parts: Vec<Vec<(ClientEndpointId, Vec<Intent>)>>,
    /// What it names, by machine: programs, starts that are on their way, and helpers.
    named: Approval,
}

impl CloseQuestion {
    /// Each write names what the person said yes to, however long it waits.
    fn sends_only(&mut self, named: &Approval) {
        for (machine, intents) in self.parts.iter_mut().flatten() {
            for intent in intents {
                if let Intent::Close { named: sent, .. } = intent {
                    *sent = Some(named.named(machine));
                }
            }
        }
    }
}

/// A program that one of the layouts has.
struct Program<'a> {
    /// Its machine among the endpoints.
    at: usize,
    pane: &'a str,
    terminal: &'a str,
}

impl ClientShellState {
    /// Asks before it closes, or closes at once when nobody wants questions.
    pub(super) fn request_space_close(&mut self, scope: CloseScope, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let Some(question) = self.close_question(scope) else {
            self.say_not_done("Nothing was closed", "The workspace is not there any more.");
            return;
        };
        if question.parts.is_empty() {
            let why = "Its machines are away. Nothing is closed later either.";
            self.say_not_done("Nothing was closed", why);
        } else if self.config.confirm_close {
            self.ask_space_close(question);
        } else {
            self.close_parts(question);
        }
    }

    fn ask_space_close(&mut self, question: CloseQuestion) {
        self.overlay = Some(ClientShellOverlay::ConfirmClose(ClientConfirmCloseOverlay {
            origin: None,
            workspace_id: question.scope.home().1.clone(),
            close_group: false,
            tab_target: None,
            detach_close_params: None,
            end_agent: None,
            ends_too: None,
            title: question.title.clone(),
            detail: question.about.clone(),
            space: Some(Box::new(question)),
            list: None,
            named: Default::default(),
        }));
    }

    /// The person said yes. What came since is not in that answer.
    pub(super) fn accept_space_close(&mut self, asked: CloseQuestion) {
        match self.close_question(asked.scope.clone()) {
            Some(mut now) if asked.named.covers(&now.named) => {
                now.sends_only(&asked.named);
                self.close_parts(now);
            }
            Some(now) => self.ask_space_close(CloseQuestion { again: true, ..now }),
            None => self.say_not_done("Nothing was closed", "The workspace is not there any more."),
        }
    }

    fn close_parts(&mut self, question: CloseQuestion) {
        self.late_close.asks_now();
        for job in question.parts {
            // A machine that refuses or goes away keeps none of the others from it.
            self.write_layouts(job, Then::SpaceClosed(question.scope.clone()));
        }
    }

    pub(super) fn space_is_closed(&mut self, scope: CloseScope, failed: Failed) {
        if failed.refused == Some(Refused::Changed) {
            if let Some(question) = self.close_question(scope).filter(|_| self.overlay.is_none()) {
                self.ask_space_close(CloseQuestion { again: true, ..question });
                return;
            }
        }
        // The programs are closed, and only the place of one is left. That goes by itself.
        if failed.written > 0 {
            return;
        }
        let machine = self.machine_word(&failed.machine);
        let why = match failed.is_unknown {
            true => format!("{machine} went away meanwhile. See what still runs there."),
            false => failed.message,
        };
        self.say_not_done(&format!("Not closed on {machine}"), &why);
    }

    /// What the question for `scope` says now, and what it would write.
    pub(super) fn close_question(&self, scope: CloseScope) -> Option<CloseQuestion> {
        let space = self.space_of(scope.home())?;
        let look = self.look_at_layouts();
        let sources = look.sources();
        let endpoint_of = |at: usize| {
            let machine = look.machine(at);
            self.endpoints.iter().position(|e| e.endpoint_id == *machine)
        };
        let shown = shown_panes(&sources);
        let only = match &scope {
            CloseScope::Space(_) => None,
            CloseScope::Machine(home) => Some(&home.0),
        };
        let parts: Vec<_> = space
            .parts
            .iter()
            .filter(|part| only.is_none_or(|only| self.endpoints[part.endpoint].endpoint_id == *only))
            .collect();
        let mut programs: Vec<Program<'_>> = Vec::new();
        let mut jobs: Vec<Vec<(ClientEndpointId, Vec<Intent>)>> = Vec::new();
        let by = || Writer::here("");
        let mut left_tabs = Vec::new();
        let mut begun = HashSet::new();
        for part in &parts {
            let machine = &self.endpoints[part.endpoint].endpoint_id;
            let at = look.at(machine)?;
            let of = sources[at].layout.space(&part.workspace)?;
            let own = of.tabs.iter().flat_map(|tab| &tab.panes);
            let own: Vec<_> = own.filter_map(|(id, pane)| Some((id, pane.terminal.as_deref()?))).collect();
            let more = own.iter().map(|(pane, terminal)| Program { at: part.endpoint, pane, terminal });
            programs.extend(more);
            let starts = sources[at].layout.pending.iter().filter(|(_, start)| {
                start.pane.split_once(':').is_some_and(|(home, _)| home == part.workspace)
            });
            begun.extend(starts.clone().map(|(op, _)| (machine.clone(), op.clone())));
            if !sources[at].fresh {
                continue;
            }
            if only.is_none() {
                let named = Named {
                    programs: own.iter().map(|(_, terminal)| (*terminal).to_owned()).collect(),
                    starts: starts.map(|(op, _)| op.clone()).collect(),
                };
                let what = What::Workspace(part.workspace.clone());
                let close = Intent::Close { what, layout: None, named: Some(named), by: by(), now_ms: 0 };
                jobs.push(vec![(machine.clone(), vec![close])]);
                // Programs of other workspaces that are shown in its tabs end with these tabs.
                let places = of.tabs.iter().flat_map(|tab| tab.panes.keys());
                for place in places {
                    let real = shown.iter().find(|(_, seen)| *seen == (at, place.clone()));
                    let Some(((runs, real), _)) = real else { continue };
                    let runs_in = sources[*runs].layout.panes().find(|(_, _, id, _)| id == real);
                    let Some((home, _, id, pane)) = runs_in else { continue };
                    let Some(there) = endpoint_of(*runs) else { continue };
                    let is_part = parts.iter().any(|part| part.endpoint == there && part.workspace == home.id);
                    let Some(terminal) = pane.terminal.as_deref().filter(|_| !is_part) else { continue };
                    programs.push(Program { at: there, pane: id, terminal });
                    if sources[*runs].fresh {
                        jobs.push(vec![(look.machine(*runs).clone(), vec![close_pane(id, terminal)])]);
                    }
                }
                continue;
            }
            if own.is_empty() {
                continue;
            }
            // Only the programs. The workspace and its tabs go with the last pane in them.
            let closes = own.iter().map(|(pane, terminal)| close_pane(pane, terminal)).collect();
            let mut job = vec![(machine.clone(), closes)];
            for ((runs, _), (there, place)) in shown.iter().filter(|((runs, real), _)| {
                *runs == at && own.iter().any(|(pane, _)| *pane == real)
            }) {
                debug_assert_eq!(*runs, at);
                let found = sources[*there].layout.panes().find(|(_, _, id, _)| id == place);
                let Some((_, tab, _, pane)) = found else { continue };
                left_tabs.push((*there, tab.id.clone()));
                if let Some(shows) = pane.shows().filter(|_| sources[*there].fresh) {
                    job.push((look.machine(*there).clone(), vec![Intent::Hide { view: shows.view }]));
                }
            }
            jobs.push(job);
        }
        let mut question = CloseQuestion {
            title: String::new(),
            about: String::new(),
            now: Vec::new(),
            later: Vec::new(),
            stays: Vec::new(),
            note: None,
            button: String::new(),
            again: false,
            parts: jobs,
            named: Approval::default(),
            scope,
        };
        question.named.starts = begun;
        let is_fresh = |at: usize| self.endpoints[at].reach() == ClientEndpointStatus::Online;
        let mut ending: HashSet<(usize, String)> = HashSet::new();
        for program in &programs {
            let ends = self.ends_of(program.at, program.pane);
            if is_fresh(program.at) {
                question.now.push(ends);
                ending.insert((program.at, program.pane.to_owned()));
            } else {
                question.stays.push(ends);
            }
            let machine = self.endpoints[program.at].endpoint_id.clone();
            question.named.programs.insert((machine, program.terminal.to_owned()));
        }
        for (at, helper, starter) in self.helpers_of(&mut ending) {
            self.add_helper(&mut question, at, &helper, &starter);
            let machine = self.endpoints[at].endpoint_id.clone();
            question.named.helpers.insert((machine, helper));
        }
        self.say_close(&mut question, space, &parts, &left_tabs, &look);
        Some(question)
    }

    /// What a question about one tab or pane lists, when something in it is on another machine.
    /// Otherwise a line says enough.
    pub(super) fn list_for(&self, panes: &[String], title: &str, about: &str) -> Option<Box<CloseQuestion>> {
        let here = self.endpoints.iter().position(|e| e.endpoint_id == self.active_endpoint_id)?;
        let mut ending = HashSet::new();
        let mut ends = Vec::new();
        for pane in panes {
            for (at, real) in self.real_panes(std::slice::from_ref(pane)) {
                if ending.insert((at, real.clone())) {
                    ends.push((at, self.ends_of(at, &real)));
                }
            }
        }
        let helpers = self.helpers_of(&mut ending);
        if ends.iter().all(|(at, _)| *at == here) && helpers.iter().all(|(at, ..)| *at == here) {
            return None;
        }
        let mut question = CloseQuestion {
            title: title.to_owned(),
            about: about.to_owned(),
            now: ends.into_iter().map(|(_, ends)| ends).collect(),
            later: Vec::new(),
            stays: Vec::new(),
            note: None,
            button: "close".into(),
            again: false,
            parts: Vec::new(),
            named: Approval::default(),
            scope: CloseScope::Machine((self.active_endpoint_id.clone(), String::new())),
        };
        for (at, helper, starter) in helpers {
            self.add_helper(&mut question, at, &helper, &starter);
        }
        Some(Box::new(question))
    }

    /// An agent that ends with its starter: now, or once its machine is back.
    fn add_helper(&self, question: &mut CloseQuestion, at: usize, helper: &str, starter: &str) {
        let mut ends = self.ends_of(at, helper);
        if self.endpoints[at].reach() == ClientEndpointStatus::Online {
            question.now.push(ends);
            return;
        }
        ends.says = format!("started by {starter}");
        let word = self.machine_word(&self.endpoints[at].endpoint_id);
        match question.later.iter_mut().find(|(one, _)| *one == word) {
            Some((_, later)) => later.push(ends),
            None => question.later.push((word, vec![ends])),
        }
    }

    fn say_close(
        &self,
        question: &mut CloseQuestion,
        space: &spaces::Space,
        parts: &[&spaces::Part],
        left_tabs: &[(usize, String)],
        look: &layout_writes::Look,
    ) {
        let word = |part: &&spaces::Part| self.machine_word(&self.endpoints[part.endpoint].endpoint_id);
        match &question.scope {
            CloseScope::Machine(home) => {
                let machine = self.machine_word(&home.0);
                question.title = format!("Close on {machine}?");
                question.about = format!("what runs there for {}", space.name);
                question.button = "close".into();
                let mut names: Vec<_> = left_tabs
                    .iter()
                    .filter_map(|(at, tab)| {
                        let machine = look.machine(*at);
                        let endpoint = self.endpoints.iter().find(|e| e.endpoint_id == *machine)?;
                        let mut tabs = endpoint.snapshot.as_deref()?.tabs.iter();
                        tabs.find(|one| one.tab_id == *tab).map(|tab| tab.label.clone())
                    })
                    .collect();
                names.dedup();
                question.note = match &names[..] {
                    [] => None,
                    [tab] => Some(format!("The tab {tab} stays, with what else is in it.")),
                    tabs => Some(format!("{} tabs stay, with what else is in them.", tabs.len())),
                };
            }
            CloseScope::Space(_) => {
                question.title = "Close workspace?".into();
                question.about = match space.parts.len() {
                    1 => space.name.clone(),
                    count => format!("{}, on {count} machines", space.name),
                };
                let reached: Vec<_> = parts
                    .iter()
                    .filter(|part| self.endpoints[part.endpoint].reach() == ClientEndpointStatus::Online)
                    .map(word)
                    .collect();
                question.button = match (&reached[..], reached.len() == parts.len()) {
                    (_, true) | ([], _) => "close".into(),
                    ([one], _) => format!("close on {one}"),
                    ([first @ .., last], _) => format!("close on {} and {last}", first.join(", ")),
                };
            }
        }
    }

    fn ends_of(&self, at: usize, pane: &str) -> Ends {
        let endpoint = &self.endpoints[at];
        let facts = endpoint.facts.as_deref();
        let snapshot = endpoint.snapshot.as_deref();
        let now = std::time::Instant::now();
        let is_away = spaces::away(endpoint, now).is_some();
        let machine = (!endpoint.endpoint_id.is_local()).then(|| endpoint.endpoint_id.clone());
        let agents = snapshot.into_iter().flat_map(|snapshot| &snapshot.agents);
        let far = facts.into_iter().flat_map(|facts| &facts.from_far).map(|far| &far.agent);
        if let Some(agent) = agents.chain(far).find(|agent| agent.pane_id == pane) {
            let word = match is_away {
                true => mark::status_before(agent.agent_status),
                false => tree_render::notebook::status_word(agent.agent_status),
            };
            let age = self.tree.age(&endpoint.endpoint_id, pane).filter(|_| !is_away);
            return Ends {
                cli: tree::cli_kind(agent),
                name: tree::short_name(facts, agent).to_owned(),
                status: if is_away { AgentStatus::Unknown } else { agent.agent_status },
                says: age.map_or_else(|| word.to_owned(), |age| format!("{word} · {}", age.label(now))),
                machine,
            };
        }
        let mut panes = snapshot.into_iter().flat_map(|snapshot| &snapshot.panes);
        let detail = TerminalDetail::from_endpoint(endpoint, pane);
        let says = match (is_away, detail.status(), detail.age(now)) {
            (true, AgentStatus::Working, _) => "Was running".to_owned(),
            (true, ..) => "Away".to_owned(),
            (_, _, Some((age, _))) => format!("{} · {age}", detail.text),
            // Nobody knows what runs there, and that helps nobody here.
            _ if detail.status() == AgentStatus::Unknown => String::new(),
            _ => detail.text.clone(),
        };
        let found = panes.find(|one| one.pane_id == pane);
        Ends {
            cli: None,
            name: found.map_or_else(|| pane.to_owned(), |one| tree::terminal_name(endpoint, one)),
            status: AgentStatus::Unknown,
            says,
            machine,
        }
    }

    /// The agents without a pane that end with these, and those that end with them: where each is,
    /// and the name of its starter.
    pub(super) fn helpers_of(&self, ending: &mut HashSet<(usize, String)>) -> Vec<(usize, String, String)> {
        let far = spaces::far_helpers(&self.endpoints);
        let mut found = Vec::new();
        loop {
            let mut more = Vec::new();
            for (at, endpoint) in self.endpoints.iter().enumerate() {
                let Some(facts) = endpoint.facts.as_deref() else { continue };
                for (helper, starter) in &facts.children {
                    let goes_on = facts.going_on.contains(helper);
                    if !goes_on && ending.contains(&(at, starter.id.clone())) {
                        more.push((at, helper.clone(), starter.name.clone()));
                    }
                }
            }
            for helper in &far {
                let can_be = helper.starter.iter().chain(&helper.either);
                if let Some(starter) = can_be.into_iter().find(|starter| ending.contains(*starter)) {
                    let name = spaces::starter_name(&self.endpoints, starter).unwrap_or_default();
                    more.push((helper.endpoint, helper.agent.pane_id.clone(), name));
                }
            }
            more.retain(|(at, helper, _)| !ending.contains(&(*at, helper.clone())));
            if more.is_empty() {
                return found;
            }
            ending.extend(more.iter().map(|(at, helper, _)| (*at, helper.clone())));
            found.extend(more);
        }
    }
}

fn close_pane(pane: &str, terminal: &str) -> Intent {
    Intent::Close {
        what: What::Pane(pane.to_owned()),
        layout: None,
        named: Some(Named { programs: vec![terminal.to_owned()], starts: Vec::new() }),
        by: Writer::here(""),
        now_ms: 0,
    }
}
