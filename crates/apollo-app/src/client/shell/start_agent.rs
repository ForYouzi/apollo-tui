//! The box with the agents that can be started, and on which machine.

use super::tree_render::notebook;
use super::*;
use crate::api::schema::{
    AgentLaunchParams, Method, ResponseResult, TabCreateParams, WorkspaceCreateParams,
};
use crate::detect::{agent_label, Agent};
use crate::protocol::endpoint::InstalledAgents;
use apollo_agents::Os;
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

/// The agents that people pick most, in this order. The others follow by name.
const FIRST: [Agent; 9] = [
    Agent::Claude,
    Agent::Codex,
    Agent::Pi,
    Agent::OpenCode,
    Agent::Cursor,
    Agent::GithubCopilot,
    Agent::Amp,
    Agent::Gemini,
    Agent::Grok,
];

fn all() -> Vec<Agent> {
    let mut agents = Agent::ALL.to_vec();
    agents.sort_by_key(|agent| {
        let place = FIRST.iter().position(|first| first == agent);
        (place.unwrap_or(FIRST.len()), agent.name().to_lowercase())
    });
    agents
}

#[derive(Debug)]
pub(crate) struct StartAgent {
    pub(super) query: TextEditor,
    chosen: Option<Agent>,
    /// Where a new tab goes, and whose folder a new workspace takes.
    workspace: Option<String>,
    /// Where it starts.
    pub(super) machine: ClientEndpointId,
    /// The last question: in which folder, when the workspace has nothing on that machine yet.
    pub(super) folder: Option<FolderOf>,
}

#[derive(Debug)]
pub(crate) struct FolderOf {
    pub(super) start: super::elsewhere::StartThere,
    pub(super) text: TextEditor,
    /// Why the last one was refused.
    pub(super) error: Option<String>,
    /// What starts, where and for which workspace.
    pub(super) title: String,
    pub(super) note: String,
}

/// The same place in the home folder of another computer.
fn in_home(folder: &str) -> String {
    let mut parts = folder.splitn(4, '/');
    let inside = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(""), Some("home" | "Users"), Some(_), rest) => Some(rest.unwrap_or_default()),
        _ => None,
    };
    match inside {
        Some("") => "~".into(),
        Some(rest) => format!("~/{rest}"),
        None => folder.to_owned(),
    }
}

/// What a click in the box means.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum StartHit {
    Agent(Agent),
    NewTab,
    NewWorkspace,
    /// One of the machines, by its place among those that can be chosen.
    Machine(usize),
    Close,
}

pub(crate) struct ProgramRow {
    pub(super) agent: Agent,
    pub(super) icon: String,
    pub(super) color: Option<ratatui::style::Color>,
    pub(super) name: &'static str,
    pub(super) command: &'static str,
    pub(super) installed: bool,
}

/// What the box shows, made for every frame.
pub(crate) enum Programs {
    /// The machine did not answer yet.
    Asked,
    Unknown,
    Known {
        rows: Vec<ProgramRow>,
        /// Only an installed one can be selected.
        selected: Option<usize>,
        installed: usize,
    },
}

impl ClientShellState {
    pub(super) fn open_start_agent(
        &mut self,
        workspace: Option<String>,
        outcome: &mut ClientShellInput,
    ) {
        let machine = self.active_endpoint_id.clone();
        self.open_start_agent_on(machine, workspace, outcome);
    }

    pub(super) fn open_start_agent_on(
        &mut self,
        machine: ClientEndpointId,
        workspace: Option<String>,
        outcome: &mut ClientShellInput,
    ) {
        let workspace = workspace.or_else(|| self.workspace_action_id());
        // The last answer is shown until the new one is there.
        self.find_agents_on(&machine, outcome);
        self.overlay = Some(ClientShellOverlay::StartAgent(Box::new(StartAgent {
            query: TextEditor::default(),
            chosen: None,
            workspace,
            machine,
            folder: None,
        })));
        outcome.repaint = true;
    }

    pub(super) fn programs_in(&self, view: &StartAgent) -> Programs {
        let endpoint = self
            .endpoints
            .iter()
            .find(|e| e.endpoint_id == view.machine);
        let facts = endpoint.and_then(|endpoint| endpoint.facts.as_deref());
        let found = match facts.and_then(|facts| facts.installed_agents.as_ref()) {
            None => return Programs::Asked,
            Some(InstalledAgents::Unknown) => return Programs::Unknown,
            Some(InstalledAgents::Found(found)) => found,
        };
        let is_there = |agent: Agent| found.iter().any(|name| name == agent_label(agent));
        let query = view.query.to_lowercase();
        let mut rows: Vec<ProgramRow> = all()
            .into_iter()
            .map(|agent| {
                let (icon, color) = notebook::cli_icon(Some(agent), &self.config.tab_look);
                let background = self.config.palette.panel_bg;
                ProgramRow {
                    agent,
                    icon: icon.to_owned(),
                    color: color.map(|color| tree_render::signal_color(color, background)),
                    name: agent.name(),
                    // The same word on every system.
                    command: agent.programs(Os::HERE)[0],
                    installed: is_there(agent),
                }
            })
            .filter(|row| {
                let text = format!("{} {}", row.name, row.command).to_lowercase();
                query.split_whitespace().all(|word| text.contains(word))
            })
            .collect();
        rows.sort_by_key(|row| !row.installed);
        let installed = rows.iter().filter(|row| row.installed).count();
        let chosen = rows[..installed]
            .iter()
            .position(|row| Some(row.agent) == view.chosen);
        Programs::Known {
            selected: chosen.or((installed > 0).then_some(0)),
            rows,
            installed,
        }
    }

    fn start_box(&mut self) -> Option<&mut StartAgent> {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::StartAgent(view)) => Some(view),
            _ => None,
        }
    }

    pub(super) fn insert_start_agent_text(&mut self, text: &str) -> bool {
        let Some(view) = self.start_box() else {
            return false;
        };
        if let Some(folder) = &mut view.folder {
            folder.text.insert(text);
            return true;
        }
        view.query.insert(text);
        view.chosen = None;
        true
    }

    pub(super) fn start_agent_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        let control = key.modifiers == KeyModifiers::CONTROL;
        if self.start_box().is_some_and(|view| view.folder.is_some()) {
            match key.code {
                KeyCode::Esc => self.press_start(StartHit::Close, outcome),
                KeyCode::Enter => self.press_start(StartHit::NewTab, outcome),
                _ => {
                    if let Some(folder) = self.start_box().and_then(|view| view.folder.as_mut()) {
                        folder.text.handle_key(key);
                    }
                }
            }
            return;
        }
        let searches = self.start_box().is_some_and(|view| !view.query.is_empty());
        match key.code {
            KeyCode::Left if !searches => self.choose_machine(-1, outcome),
            KeyCode::Right if !searches => self.choose_machine(1, outcome),
            KeyCode::Esc => self.press_start(StartHit::Close, outcome),
            KeyCode::Enter if key.modifiers.is_empty() => {
                self.press_start(StartHit::NewTab, outcome);
            }
            KeyCode::Char('w') if control => self.press_start(StartHit::NewWorkspace, outcome),
            KeyCode::Up | KeyCode::BackTab => self.move_in_start_box(-1),
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.move_in_start_box(-1);
            }
            KeyCode::Down | KeyCode::Tab => self.move_in_start_box(1),
            KeyCode::Char('p') if control => self.move_in_start_box(-1),
            KeyCode::Char('n') if control => self.move_in_start_box(1),
            _ => {
                if let Some(view) = self.start_box() {
                    if view.query.handle_key(key) == Some(true) {
                        view.chosen = None;
                    }
                }
            }
        }
    }

    pub(super) fn start_agent_mouse(&mut self, mouse: MouseEvent, outcome: &mut ClientShellInput) {
        match mouse.kind {
            MouseEventKind::ScrollUp => self.move_in_start_box(-1),
            MouseEventKind::ScrollDown => self.move_in_start_box(1),
            MouseEventKind::Down(MouseButton::Left) => {
                let point = (mouse.column, mouse.row);
                let hits = &self.hits.machine_box;
                let hit = hits.iter().find(|(rect, _)| contains(*rect, point));
                if let Some(machine_box::BoxHit::Start(hit)) = hit.map(|(_, hit)| hit.clone()) {
                    self.press_start(hit, outcome);
                }
            }
            _ => return,
        }
        outcome.repaint = true;
    }

    /// The installed agents in the box, and which one is selected.
    fn startable(&self) -> Option<(Vec<Agent>, usize)> {
        let Some(ClientShellOverlay::StartAgent(view)) = self.overlay.as_ref() else {
            return None;
        };
        match self.programs_in(view) {
            Programs::Known {
                rows,
                selected,
                installed,
            } => Some((
                rows[..installed].iter().map(|row| row.agent).collect(),
                selected?,
            )),
            Programs::Asked | Programs::Unknown => None,
        }
    }

    fn move_in_start_box(&mut self, step: isize) {
        let Some((agents, selected)) = self.startable() else {
            return;
        };
        let next = selected.saturating_add_signed(step).min(agents.len() - 1);
        if let Some(view) = self.start_box() {
            view.chosen = Some(agents[next]);
        }
    }

    /// The machines where something can be started now.
    pub(super) fn start_machines(&self) -> Vec<&ClientShellEndpoint> {
        let all = self.endpoints.iter();
        all.filter(|e| e.reach() == ClientEndpointStatus::Online && e.snapshot.is_some()).collect()
    }

    fn choose_machine(&mut self, step: isize, outcome: &mut ClientShellInput) {
        let machines: Vec<_> = self.start_machines().iter().map(|e| e.endpoint_id.clone()).collect();
        let Some(ClientShellOverlay::StartAgent(view)) = self.overlay.as_ref() else {
            return;
        };
        let at = machines.iter().position(|machine| *machine == view.machine).unwrap_or(0);
        let next = (at as isize + step).rem_euclid(machines.len().max(1) as isize) as usize;
        self.press_start(StartHit::Machine(next), outcome);
    }

    /// Asks in which folder of that machine it starts.
    pub(super) fn ask_for_folder(
        &mut self,
        start: super::elsewhere::StartThere,
        error: Option<String>,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        let space = start.home.as_ref().and_then(|home| self.space_of(home));
        let space = space.map_or_else(|| "a new workspace".into(), |space| space.name.clone());
        let machine = self.machine_word(&start.machine);
        let what = start.agent.map_or("a terminal", |agent| agent.name());
        let folder = start.folder.clone().unwrap_or_else(|| {
            let home = start.home.as_ref();
            let snapshot = home.and_then(|home| {
                let endpoint = self.endpoints.iter().find(|e| e.endpoint_id == home.0)?;
                let mut all = endpoint.snapshot.as_deref()?.workspaces.iter();
                all.find(|one| one.workspace_id == home.1)
            });
            snapshot.map_or_else(|| "~".into(), |one| in_home(&one.new_workspace_cwd))
        });
        self.overlay = Some(ClientShellOverlay::StartAgent(Box::new(StartAgent {
            query: TextEditor::default(),
            chosen: start.agent,
            workspace: start.home.as_ref().map(|home| home.1.clone()),
            machine: start.machine.clone(),
            folder: Some(FolderOf {
                title: format!("Start {what} on {machine} in {space}"),
                note: format!("{space} is then on {machine} too."),
                text: TextEditor::new(&folder, false),
                error,
                start,
            }),
        })));
    }

    fn press_start(&mut self, hit: StartHit, outcome: &mut ClientShellInput) {
        if hit == StartHit::Close {
            self.overlay = None;
            return;
        }
        if let Some(folder) = self.start_box().and_then(|view| view.folder.as_ref()) {
            let text = folder.text.trim().to_owned();
            if hit == StartHit::NewTab && !text.is_empty() {
                let start = super::elsewhere::StartThere { folder: Some(text), ..folder.start.clone() };
                self.start_there(start, outcome);
            }
            return;
        }
        if let StartHit::Machine(at) = hit {
            let machine = self.start_machines().get(at).map(|e| e.endpoint_id.clone());
            if let Some((machine, view)) = machine.zip(self.start_box()) {
                view.machine = machine.clone();
                self.find_agents_on(&machine, outcome);
            }
            return;
        }
        let Some((agents, selected)) = self.startable() else {
            return;
        };
        // The first click selects, as in the list of machines.
        if let StartHit::Agent(agent) = hit {
            if agents[selected] != agent {
                if let Some(view) = self.start_box().filter(|_| agents.contains(&agent)) {
                    view.chosen = Some(agent);
                }
                return;
            }
        }
        let workspace = self.start_box().and_then(|view| view.workspace.clone());
        let machine = self.start_box().map(|view| view.machine.clone());
        if let Some(machine) = machine.filter(|machine| *machine != self.active_endpoint_id) {
            let home = workspace.filter(|_| hit != StartHit::NewWorkspace);
            let start = super::elsewhere::StartThere {
                machine,
                home: home.map(|workspace| (self.active_endpoint_id.clone(), workspace)),
                agent: Some(agents[selected]),
                folder: None,
                wait: String::new(),
            };
            self.start_there(start, outcome);
            return;
        }
        let place = if hit == StartHit::NewWorkspace {
            let known = self.snapshot.as_deref().and_then(|snapshot| {
                let workspaces = &mut snapshot.workspaces.iter();
                workspaces.find(|known| Some(&known.workspace_id) == workspace.as_ref())
            });
            Method::WorkspaceCreate(WorkspaceCreateParams {
                cwd: known.map(|workspace| workspace.new_workspace_cwd.clone()),
                source_workspace_id: workspace,
                focus: true,
                label: None,
                env: Default::default(),
            })
        } else {
            Method::TabCreate(TabCreateParams {
                workspace_id: workspace,
                cwd: None,
                focus: true,
                label: None,
                env: Default::default(),
            })
        };
        self.overlay = None;
        let kind = PendingEndpointKind::PlaceForAgent {
            kind: agent_label(agents[selected]),
        };
        self.push_endpoint_method_with_kind(place, kind, outcome);
    }

    /// Starts the agent in the tab or workspace that was made for it.
    pub(super) fn launch_in(
        &mut self,
        kind: &'static str,
        place: Option<ResponseResult>,
    ) -> Vec<ClientShellAction> {
        let mut outcome = ClientShellInput::default();
        if let Some(
            ResponseResult::TabCreated { root_pane, .. }
            | ResponseResult::WorkspaceCreated { root_pane, .. },
        ) = place
        {
            let launch = AgentLaunchParams {
                pane_id: root_pane.pane_id,
                kind: kind.to_owned(),
            };
            let pane = launch.pane_id.clone();
            let launch = Method::AgentLaunch(launch);
            let kind = PendingEndpointKind::Generic;
            if self.push_endpoint_method_with_kind(launch, kind, &mut outcome) {
                if let Some(ClientShellAction::Endpoint { request, .. }) = outcome.actions.last() {
                    self.opening_goes_on(&pane, request.id.clone());
                }
            }
        }
        outcome.actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_is_in_the_list_once_and_the_usual_ones_first() {
        let names: Vec<_> = all().into_iter().map(Agent::name).collect();
        assert_eq!(names.len(), Agent::ALL.len());
        assert_eq!(names[..3], ["Claude Code", "Codex", "Pi"]);
        assert_eq!(
            names[FIRST.len()..FIRST.len() + 2],
            ["Antigravity", "Cline"]
        );
    }
}
