//! Closing a workspace that has parts on several machines, or only what runs on one of them. The
//! question names each program: what ends now, what ends later, and what runs on. Each machine gets
//! its own part of the close, with what the question named. When something else is there by then,
//! nothing ends there, and the person is asked again. Nothing is closed later, and nothing twice.

use apollo_layout::Refused;

use super::close_plan::{ClosePlan, CloseScope, Keep, NoPlan, Said};
use super::joining::Home;
use super::layout_writes::{Failed, Then};
use super::tree::TerminalDetail;
use super::*;
use crate::api::schema::AgentStatus;

/// A program in the question.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ends {
    pub(super) cli: Option<crate::detect::Agent>,
    /// What its engine calls this kind of agent.
    pub(super) agent: Option<String>,
    pub(super) name: String,
    /// A person gave it that name.
    pub(super) is_given: bool,
    pub(super) status: AgentStatus,
    /// What it does, or who started it.
    pub(super) says: String,
    /// Its machine, when that is not this computer.
    pub(super) machine: Option<ClientEndpointId>,
}

/// Names what ends, what ends later, and what runs on.
#[derive(Debug)]
pub(super) struct CloseQuestion {
    scope: CloseScope,
    pub(super) title: String,
    pub(super) about: String,
    pub(super) plan: ClosePlan,
    pub(super) note: Option<String>,
    pub(super) button: String,
    /// Why it asks again.
    pub(super) again: bool,
    /// The folder of the worktree that is removed with it. That has a question of its own.
    removes: Option<String>,
    /// The first line that one sees, in a list that is longer than the window.
    pub(super) scroll: usize,
    /// So many lines were on the screen, without a gap, and so many there are.
    read: (usize, usize),
}

impl CloseQuestion {
    pub(super) fn removes_folder(&self) -> bool {
        self.removes.is_some()
    }

    pub(super) fn new(scope: CloseScope, title: String, about: String, plan: ClosePlan) -> Self {
        let button = "close".into();
        Self { scope, title, about, plan, note: None, button, again: false, removes: None, scroll: 0, read: (0, 0) }
    }

    /// Nobody can say yes to what was not on the screen.
    pub(super) fn is_read(&self) -> bool {
        self.read.1 > 0 && self.read.0 >= self.read.1
    }

    /// These lines are on the screen now, of so many.
    pub(super) fn note_drawn(&mut self, rows: usize, all: usize) {
        if self.read.1 != all {
            self.read = (0, all);
            self.scroll = 0;
        }
        self.scroll = self.scroll.min(all.saturating_sub(rows));
        if self.scroll <= self.read.0 {
            self.read.0 = self.read.0.max(self.scroll + rows);
        }
    }

    /// Whether these lines are the last ones that were not on the screen.
    pub(super) fn is_next_read(&self, rows: usize, all: usize) -> bool {
        self.read.1 == all && self.scroll <= self.read.0 && self.scroll + rows >= all
    }

    /// Never past a line that was not on the screen yet.
    pub(super) fn scroll_by(&mut self, lines: isize) {
        self.scroll = self.scroll.saturating_add_signed(lines).min(self.read.0);
    }
}

impl ClientShellState {
    /// Asks before it closes, or closes at once when nobody wants questions.
    pub(super) fn request_space_close(&mut self, scope: CloseScope, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        match self.close_question(scope) {
            Err(why) => self.say_not_done("Nothing was closed", &why),
            Ok(question) if self.config.confirm_close => self.ask_space_close(question),
            Ok(question) => self.close_parts(question.scope, question.plan),
        }
    }

    fn ask_space_close(&mut self, question: CloseQuestion) {
        let workspace_id = match &question.scope {
            CloseScope::Space(home) | CloseScope::Machine(home) => home.1.clone(),
            _ => String::new(),
        };
        self.overlay = Some(ClientShellOverlay::ConfirmClose(ClientConfirmCloseOverlay {
            origin: None,
            workspace_id,
            close_group: false,
            tab_target: None,
            detach_close_params: None,
            end_agent: None,
            ends_too: None,
            title: question.title.clone(),
            detail: question.about.clone(),
            space: Some(Box::new(question)),
            list: None,
            asked: None,
        }));
    }

    /// The person said yes to this list. Any other one is a new question.
    pub(super) fn accept_space_close(&mut self, asked: CloseQuestion) {
        if let Some(path) = asked.removes {
            self.ask_worktree_remove(asked.scope, path, Some(&asked.plan.said));
            return;
        }
        match self.close_question(asked.scope) {
            Ok(now) if asked.plan.said == now.plan.said => self.close_parts(now.scope, now.plan),
            Ok(now) => self.ask_space_close(CloseQuestion { again: true, ..now }),
            Err(why) => self.say_not_done("Nothing was closed", &why),
        }
    }

    /// The question before a worktree goes. When more than what one sees there ends with it, or something
    /// of it runs on, a list of that comes first.
    pub(super) fn ask_worktree_remove(&mut self, scope: CloseScope, path: String, told: Option<&Said>) {
        let CloseScope::Workspaces(_, ids, _) = &scope else { return };
        let workspace_id = ids.first().cloned().unwrap_or_default();
        let plan = match self.close_plan(&scope) {
            Ok(plan) => Some(plan),
            Err(no @ (NoPlan::Away(_) | NoPlan::Unnamed)) => {
                let why = self.why_no_plan(&no);
                return self.say_not_done("The worktree was not removed", &why);
            }
            Err(_) => None,
        };
        let said = plan.as_ref().map(|plan| plan.said.clone());
        if let Some(plan) = plan.filter(|plan| plan.needs_list && told != Some(&plan.said)) {
            let about = format!("its workspace {} closes", self.name_of_workspace(&scope));
            let mut question = CloseQuestion::new(scope, "Delete worktree checkout?".into(), about, plan);
            question.button = "go on".into();
            question.again = told.is_some();
            question.removes = Some(path);
            return self.ask_space_close(question);
        }
        self.overlay = Some(ClientShellOverlay::WorktreeRemove(ClientWorktreeRemoveOverlay {
            origin: None,
            workspace_id,
            path,
            error: None,
            removing: false,
            force_confirmation: false,
            asked: said,
        }));
    }

    fn name_of_workspace(&self, scope: &CloseScope) -> String {
        let CloseScope::Workspaces(machine, ids, _) = scope else { return String::new() };
        let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == *machine);
        let mut all = endpoint.and_then(|one| one.snapshot.as_deref()).into_iter().flat_map(|one| &one.workspaces);
        all.find(|one| ids.contains(&one.workspace_id)).map(|one| one.label.clone()).unwrap_or_default()
    }

    fn close_parts(&mut self, scope: CloseScope, plan: ClosePlan) {
        self.late_close.asks_now();
        for job in plan.jobs {
            self.write_closes(job, Keep::Nothing, Then::SpaceClosed(scope.clone()));
        }
    }

    pub(super) fn space_is_closed(&mut self, scope: CloseScope, failed: Failed) {
        if failed.refused == Some(Refused::Changed) && self.overlay.is_none() {
            if let Ok(question) = self.close_question(scope) {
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

    /// What the question for `scope` says now, and what it would write. Or why nothing can close.
    pub(super) fn close_question(&self, scope: CloseScope) -> Result<CloseQuestion, String> {
        let plan = match self.close_plan(&scope) {
            Ok(plan) if plan.jobs.is_empty() && plan.stays.is_empty() => Err(NoPlan::Gone),
            plan => plan,
        };
        let plan = plan.map_err(|no| self.why_no_plan(&no))?;
        if plan.jobs.is_empty() {
            return Err("Its machines are away. Nothing is closed later either.".into());
        }
        let mut question = CloseQuestion::new(scope, String::new(), String::new(), plan);
        self.say_close(&mut question);
        Ok(question)
    }

    fn say_close(&self, question: &mut CloseQuestion) {
        let spaces = spaces::Spaces::of(&self.endpoints);
        let of = |home: &Home| {
            let at = self.endpoints.iter().position(|one| one.endpoint_id == home.0)?;
            spaces.of_part(at, &home.1)
        };
        match &question.scope {
            CloseScope::Machine(home) => {
                let machine = self.machine_word(&home.0);
                question.title = format!("Close on {machine}?");
                question.about = of(home).map_or(String::new(), |space| format!("what runs there for {}", space.name));
                let tabs = question.plan.left_tabs.iter();
                let mut names: Vec<_> = tabs
                    .filter_map(|(machine, tab)| {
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
            CloseScope::Space(home) => {
                let Some(space) = of(home) else { return };
                question.title = "Close workspace?".into();
                question.about = match space.parts.len() {
                    1 => space.name.clone(),
                    count => format!("{}, on {count} machines", space.name),
                };
                let parts = space.parts.iter().map(|part| &self.endpoints[part.endpoint]);
                let reached = parts.filter(|one| one.reach() == ClientEndpointStatus::Online);
                let reached: Vec<_> = reached.map(|one| self.machine_word(&one.endpoint_id)).collect();
                question.button = match (&reached[..], reached.len() == space.parts.len()) {
                    (_, true) | ([], _) => "close".into(),
                    ([one], _) => format!("close on {one}"),
                    ([first @ .., last], _) => format!("close on {} and {last}", first.join(", ")),
                };
            }
            _ => {}
        }
    }

    pub(super) fn ends_of(&self, at: usize, pane: &str) -> Ends {
        let endpoint = &self.endpoints[at];
        let facts = endpoint.facts.as_deref();
        let snapshot = endpoint.snapshot.as_deref();
        let now = std::time::Instant::now();
        let is_away = spaces::away(endpoint, now).is_some();
        let names = facts.and_then(|facts| facts.names.get(pane));
        let is_given = |label: Option<&String>| names.map_or(label.is_some(), |names| names.given);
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
                agent: agent.agent.clone(),
                name: tree::short_name(facts, agent).to_owned(),
                is_given: is_given(agent.name.as_ref()),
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
            agent: None,
            name: found.map_or_else(|| pane.to_owned(), |one| tree::terminal_name(endpoint, one)),
            is_given: is_given(found.and_then(|one| one.label.as_ref())),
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
