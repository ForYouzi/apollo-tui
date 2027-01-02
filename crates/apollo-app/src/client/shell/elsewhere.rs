//! Starts something on a machine that is not in front, and goes there once it runs. So a folder that
//! is not there is refused before anything changes on the screen.

use apollo_layout::{Group, Intent};

use super::joining::Home;
use super::layout_writes::{Failed, Then};
use super::*;
use crate::api::schema::{
    AgentLaunchParams, Method, PaneInfo, Request, ResponseResult, TabCreateParams, WorkspaceAddPartParams,
    WorkspaceCreateParams,
};
use crate::detect::{agent_label, Agent};
use crate::shared::sync::{Clock as _, SystemClock};

/// A program that starts on another machine.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct StartThere {
    pub(super) machine: ClientEndpointId,
    /// For this workspace. Without one it gets a new workspace.
    pub(super) home: Option<Home>,
    /// None for a terminal.
    pub(super) agent: Option<Agent>,
    /// For the first program of the workspace on that machine.
    pub(super) folder: Option<String>,
    /// The wait of the keys for it. Empty until a machine is asked for something.
    pub(super) wait: String,
}

enum Step {
    /// The tab or workspace for it.
    Place(StartThere),
    /// The agent in it, in this pane.
    Launch { agent: Agent, pane: Box<PaneInfo>, wait: String },
    Nothing,
}

struct Asked {
    machine: ClientEndpointId,
    step: Step,
}

/// Requests to machines that are not in front, by their ids.
#[derive(Default)]
pub(super) struct Elsewhere {
    last: u64,
    asked: HashMap<String, Asked>,
    /// A helper that gets a tab, for the workspace of its starter, which has no part there yet.
    kept: Option<Kept>,
}

const KEPT_LASTS: std::time::Duration = std::time::Duration::from_secs(10);

struct Kept {
    home: Home,
    machine: ClientEndpointId,
    terminal: String,
    since: std::time::Instant,
}

impl ClientShellState {
    pub(super) fn machine_word(&self, machine: &ClientEndpointId) -> String {
        match machine.is_local() {
            true => "this computer".into(),
            false => self.endpoint_label(machine).to_owned(),
        }
    }

    pub(super) fn methods_of(&self, machine: &ClientEndpointId, method: &str) -> bool {
        let endpoint = self.endpoints.iter().find(|e| e.endpoint_id == *machine);
        let methods = endpoint.and_then(|endpoint| endpoint.methods.as_ref());
        methods.is_none_or(|methods| methods.contains(method))
    }

    /// The part of this workspace that the machine has.
    pub(super) fn part_on(&self, home: &Home, machine: &ClientEndpointId) -> Option<String> {
        let mut parts = self.space_of(home)?.parts.iter();
        let part = parts.find(|part| self.endpoints[part.endpoint].endpoint_id == *machine)?;
        Some(part.workspace.clone())
    }

    /// Goes on with a start once all is known that it needs. Without a folder that it needs the
    /// person is asked.
    pub(super) fn start_there(&mut self, mut start: StartThere, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        self.overlay = None;
        let Some(home) = start.home.clone() else {
            let method = Method::WorkspaceCreate(WorkspaceCreateParams {
                cwd: None,
                source_workspace_id: None,
                focus: false,
                label: None,
                env: Default::default(),
            });
            return self.ask_for_place(start, method, outcome);
        };
        if let Some(part) = self.part_on(&home, &start.machine) {
            let method = Method::TabCreate(TabCreateParams {
                workspace_id: Some(part),
                cwd: None,
                focus: false,
                label: None,
                env: Default::default(),
            });
            return self.ask_for_place(start, method, outcome);
        }
        if start.folder.is_none() {
            return self.ask_for_folder(start, None, outcome);
        }
        if !self.methods_of(&start.machine, "workspace.add_part") {
            let word = self.machine_word(&start.machine);
            return self.start_failed(&start, &format!("{word} has an older Apollo that can't do this."));
        }
        let look = self.look_at_layouts();
        let sources = look.sources();
        let space = look.at(&home.0).and_then(|at| sources[at].layout.space(&home.1));
        let Some(space) = space else {
            return self.start_failed(&start, "The workspace is not there any more.");
        };
        if let Some(group) = space.group() {
            return self.add_part(start, group, outcome);
        }
        // What is shown becomes the name that all parts have.
        let shown = self.space_of(&home).map(|space| space.name.clone());
        let group = Group {
            id: format!("g-{:016x}", SystemClock.random()),
            name: space.name.clone().or(shown),
            named_ms: look.now_ms(),
            extra: Default::default(),
        };
        let intent = Intent::Mark { workspace: home.1, group };
        start.wait = self.waits_elsewhere(&start.machine);
        self.write_layouts(vec![(home.0, vec![intent])], Then::AddPart(Box::new(start)));
    }

    fn add_part(&mut self, start: StartThere, group: Group, outcome: &mut ClientShellInput) {
        let method = Method::WorkspaceAddPart(WorkspaceAddPartParams {
            group_id: group.id,
            name: group.name,
            named_ms: group.named_ms,
            cwd: start.folder.clone().unwrap_or_else(|| "~".into()),
            focus: false,
        });
        self.ask_for_place(start, method, outcome);
    }

    /// The workspace has its mark now, or it can't get one.
    pub(super) fn part_is_marked(
        &mut self,
        start: StartThere,
        made: Result<Option<Group>, Failed>,
    ) -> Vec<ClientShellAction> {
        let mut outcome = ClientShellInput::default();
        match made {
            Ok(Some(group)) => self.add_part(start, group, &mut outcome),
            Ok(None) => self.start_failed(&start, "The workspace is not there any more."),
            Err(failed) => self.start_failed(&start, &failed.message),
        }
        outcome.actions
    }

    fn ask_for_place(&mut self, mut start: StartThere, method: Method, outcome: &mut ClientShellInput) {
        if start.wait.is_empty() {
            start.wait = self.waits_elsewhere(&start.machine);
        }
        let machine = start.machine.clone();
        self.ask_elsewhere(machine, method, Step::Place(start), outcome);
    }

    /// Looks again which agents are installed there.
    pub(super) fn find_agents_on(&mut self, machine: &ClientEndpointId, outcome: &mut ClientShellInput) {
        let method = Method::AgentFindInstalled(Default::default());
        if *machine == self.active_endpoint_id {
            self.push_endpoint_method(method, outcome);
        } else {
            self.ask_elsewhere(machine.clone(), method, Step::Nothing, outcome);
        }
    }

    fn ask_elsewhere(
        &mut self,
        machine: ClientEndpointId,
        method: Method,
        step: Step,
        outcome: &mut ClientShellInput,
    ) {
        self.elsewhere.last += 1;
        let id = format!("client-shell-elsewhere:{}", self.elsewhere.last);
        self.elsewhere.asked.insert(id.clone(), Asked { machine: machine.clone(), step });
        let request = Box::new(Request { id, method });
        outcome.actions.push(ClientShellAction::Elsewhere { endpoint_id: machine, request });
    }

    /// The machines that are asked for something while another one is in front.
    pub(crate) fn asked_elsewhere(&self) -> std::collections::HashSet<ClientEndpointId> {
        self.elsewhere.asked.values().map(|asked| asked.machine.clone()).collect()
    }

    pub(crate) fn is_elsewhere(&self, request: &str) -> bool {
        self.elsewhere.asked.contains_key(request)
    }

    pub(crate) fn elsewhere_answered(
        &mut self,
        request: &str,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        let Some(Asked { machine, step }) = self.elsewhere.asked.remove(request) else {
            return (false, Vec::new());
        };
        let mut outcome = ClientShellInput::default();
        match (step, result) {
            (Step::Nothing, _) => return (false, Vec::new()),
            (Step::Launch { pane, wait, .. }, Ok(_)) => self.go_to_start(machine, *pane, &wait, &mut outcome),
            (Step::Launch { agent, wait, .. }, Err(error)) => {
                self.say_no_start(Some(agent), &machine, &wait, &error.message);
            }
            (
                Step::Place(start),
                Ok(
                    ResponseResult::TabCreated { root_pane, .. }
                    | ResponseResult::WorkspaceCreated { root_pane, .. },
                ),
            ) => {
                let wait = start.wait;
                // The change to that machine would end the request for the agent.
                let Some(agent) = start.agent else {
                    self.go_to_start(machine, root_pane, &wait, &mut outcome);
                    return (true, outcome.actions);
                };
                let launch = AgentLaunchParams {
                    pane_id: root_pane.pane_id.clone(),
                    kind: agent_label(agent).to_owned(),
                };
                let step = Step::Launch { agent, pane: Box::new(root_pane), wait };
                self.ask_elsewhere(machine, Method::AgentLaunch(launch), step, &mut outcome);
            }
            (Step::Place(start), Ok(_)) => self.start_failed(&start, "It did not say where it is."),
            (Step::Place(mut start), Err(error)) => {
                let is_folder = error.code.as_deref() == Some("folder_not_found");
                if is_folder && self.overlay.is_none() {
                    self.wait_failed(&std::mem::take(&mut start.wait), &error.message);
                    self.ask_for_folder(start, Some(error.message), &mut outcome);
                } else {
                    self.start_failed(&start, &error.message);
                }
            }
        }
        (true, outcome.actions)
    }

    /// Its machine went away, or it took too long.
    pub(super) fn elsewhere_lost(&mut self, request: &str) -> bool {
        let machine = self.elsewhere.asked.get(request).map(|asked| asked.machine.clone());
        let Some(machine) = machine else { return false };
        let message = format!("{} went away meanwhile.", self.machine_word(&machine));
        let error = ClientShellEndpointError { code: None, message };
        self.elsewhere_answered(request, Err(error)).0
    }

    /// The window goes where something started, if the person still waits for it there.
    fn go_to_start(
        &mut self,
        machine: ClientEndpointId,
        pane: PaneInfo,
        wait: &str,
        outcome: &mut ClientShellInput,
    ) {
        if !self.still_waits(wait) {
            return;
        }
        self.started_in(wait, &pane);
        outcome.actions.push(ClientShellAction::ActivateEndpoint {
            expected: None,
            endpoint_id: machine,
            target: Some(ClientEndpointFocusTarget::Pane(pane.pane_id)),
        });
    }

    fn start_failed(&mut self, start: &StartThere, why: &str) {
        self.say_no_start(start.agent, &start.machine, &start.wait, why);
    }

    fn say_no_start(&mut self, agent: Option<Agent>, machine: &ClientEndpointId, wait: &str, why: &str) {
        let what = agent.map_or("The terminal", |agent| agent.name());
        let title = format!("{what} did not start on {}", self.machine_word(machine));
        let unsent = self.wait_failed(wait, why);
        self.say_not_done_and(&title, why, unsent);
    }

    /// For a helper of this machine that an agent on another one started: the workspace of its
    /// starter, and its part here.
    pub(super) fn part_for_helper(&self, terminal: &str) -> (Option<Home>, Option<String>) {
        let Some(here) = self.endpoints.iter().position(|e| e.endpoint_id == self.active_endpoint_id) else {
            return (None, None);
        };
        let helpers = spaces::far_helpers(&self.endpoints);
        let mut ours = helpers.iter().filter(|helper| helper.endpoint == here);
        let Some(helper) = ours.find(|helper| helper.agent.pane_id == terminal) else {
            return (None, None);
        };
        let space = spaces::space_of_helper(&self.tree.spaces, &self.endpoints, &helpers, &helper.starter);
        let Some(space) = space else { return (None, None) };
        let home = space.parts.first();
        let home = home.map(|part| (self.endpoints[part.endpoint].endpoint_id.clone(), part.workspace.clone()));
        let part = space.parts.iter().find(|part| part.endpoint == here);
        (home, part.map(|part| part.workspace.clone()))
    }

    /// It gets a workspace of its own there when that one has no part yet. Once it is there, the
    /// two are joined.
    pub(super) fn note_kept(&mut self, terminal: &str) {
        let since = std::time::Instant::now();
        let (machine, terminal) = (self.active_endpoint_id.clone(), terminal.to_owned());
        self.elsewhere.kept = match self.part_for_helper(&terminal) {
            (Some(home), None) => Some(Kept { home, machine, terminal, since }),
            _ => None,
        };
    }

    pub(super) fn join_kept(&mut self, now: std::time::Instant) {
        let Some(kept) = self.elsewhere.kept.take() else { return };
        if now.saturating_duration_since(kept.since) > KEPT_LASTS {
            return;
        }
        let machine = self.endpoints.iter().find(|endpoint| endpoint.endpoint_id == kept.machine);
        let shared = machine.and_then(|machine| machine.facts.as_deref()?.shared.as_ref());
        let made = shared.and_then(|shared| {
            let (space, ..) = shared.layout.panes().find(|(.., pane)| pane.has(&kept.terminal))?;
            Some((space.id.clone(), space.group().is_some()))
        });
        match made {
            None => self.elsewhere.kept = Some(kept),
            Some((_, true)) => {}
            Some((made, false)) => {
                self.join_spaces(&kept.home, &(kept.machine, made), &mut ClientShellInput::default());
            }
        }
    }
}
