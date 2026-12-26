//! Adding, signing in to and removing a machine: the rows in the command
//! palette, and the one box that shows SSH's questions and the progress.
use super::*;
use crate::client::machine_setup::{self as lane, MachineEvent, Setup};
use crate::remote::{QuestionKind, SetupInput, SetupStep, TypedMachine};
use crate::secret::Secret;
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::time::{Duration, Instant};

/// Known hosts offered below the normal commands while searching.
const MAX_HOST_ROWS: usize = 8;
/// A key meant for the last screen must not confirm the next one.
const CONFIRM_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, PartialEq)]
pub(super) enum MachineCommand {
    /// Turns the palette into a list of machines.
    Browse,
    Connect(String),
    Go(ClientEndpointId),
    SignIn(ClientEndpointId),
    Remove(ClientEndpointId),
}

/// What the box works on, kept for another try.
#[derive(Clone, Debug, PartialEq)]
enum Job {
    Add(String),
    SignIn(ClientEndpointId),
    Remove(ClientEndpointId),
}

#[derive(Debug)]
pub(super) enum Stage {
    Working(&'static str),
    Question {
        kind: QuestionKind,
        text: String,
        again: bool,
        answer: Secret,
    },
    Missing {
        command: String,
        copied: bool,
    },
    /// Saved; the window's own connection comes up next.
    Connecting(ClientEndpointId),
    /// What to start there.
    Ready {
        machine: ClientEndpointId,
        selected: usize,
    },
    ConfirmRemove,
    Failed {
        message: String,
        hint: Option<String>,
    },
}

/// Choices once a new machine is connected: label and agent kind.
pub(super) const LAUNCHES: [(&str, Option<&str>); 3] = [
    ("Claude Code", Some("claude")),
    ("Codex", Some("codex")),
    ("Just a terminal", None),
];

#[derive(Debug)]
pub(super) struct MachineBox {
    /// Marks this box's events; a late one from an older box is ignored.
    id: u64,
    job: Job,
    pub(super) name: String,
    pub(super) stage: Stage,
    since: Instant,
    /// Dropping it cancels the setup, so replacing the box is always safe.
    setup: Option<Setup>,
}

impl MachineBox {
    fn show(&mut self, stage: Stage) {
        self.stage = stage;
        self.since = Instant::now();
    }

    /// Tests answer at once; people cannot.
    #[cfg(test)]
    pub(super) fn settle(&mut self) {
        self.since -= CONFIRM_DELAY;
    }

    pub(super) fn title(&self) -> String {
        match (&self.job, &self.stage) {
            (_, Stage::Ready { .. }) => format!("{} is connected", self.name),
            (Job::Add(_), _) => format!("Connect to {}", self.name),
            (Job::SignIn(_), _) => format!("Sign in to {}", self.name),
            (Job::Remove(_), _) => format!("Remove {}?", self.name),
        }
    }

    /// The Enter button, or nothing while there is nothing to confirm.
    pub(super) fn primary(&self) -> Option<&'static str> {
        match &self.stage {
            Stage::Question { kind, .. } => match kind {
                QuestionKind::Trust => Some(" ↵ trust this machine "),
                QuestionKind::Secret => Some(" ↵ continue "),
                QuestionKind::Notice => None,
            },
            Stage::Missing { .. } => Some(" ↵ install it there "),
            Stage::Ready { .. } => Some(" ↵ start "),
            Stage::ConfirmRemove => Some(" ↵ remove "),
            Stage::Failed { .. } => Some(" ↵ try again "),
            Stage::Working(_) | Stage::Connecting(_) => None,
        }
    }

    pub(super) fn secondary(&self) -> Option<&'static str> {
        match (&self.job, &self.stage) {
            (_, Stage::Missing { copied: false, .. }) => Some(" c copy "),
            (_, Stage::Missing { copied: true, .. }) => Some(" copied "),
            (Job::Add(_), Stage::Failed { .. }) => Some(" e edit "),
            _ => None,
        }
    }

    pub(super) fn cancel(&self) -> &'static str {
        match self.stage {
            Stage::Connecting(_) | Stage::Ready { .. } | Stage::Failed { .. } => " esc close ",
            _ => " esc cancel ",
        }
    }

    pub(super) fn takes_text(&self) -> bool {
        matches!(
            self.stage,
            Stage::Question {
                kind: QuestionKind::Secret,
                ..
            }
        )
    }

    fn insert(&mut self, text: &str) {
        if let Stage::Question {
            kind: QuestionKind::Secret,
            answer,
            ..
        } = &mut self.stage
        {
            // A copied password often ends in a line break.
            for ch in text.chars().filter(|ch| !matches!(ch, '\r' | '\n')) {
                answer.push(ch);
            }
        }
    }
}

impl ClientShellState {
    /// Lets this window add machines. Only for windows that keep the machine list.
    pub(in crate::client) fn enable_machines(
        &mut self,
        events: crate::client::events::ClientEndpointEvents,
    ) {
        self.machine_events = Some(events);
    }

    pub(super) fn load_ssh_hosts(&self) {
        if let Some(events) = &self.machine_events {
            lane::load_hosts(events);
        }
    }

    /// Rows for typed machines, which come first, and for known ones, which come last.
    pub(super) fn machine_rows(&self, palette: &CommandPalette) -> [Vec<PaletteRow>; 2] {
        let row = |command: MachineCommand, label: String| {
            let (id, disabled) = match &command {
                MachineCommand::Browse => ("add_machine", self.machines_unavailable()),
                MachineCommand::Connect(_) => ("connect_machine", self.machines_unavailable()),
                MachineCommand::SignIn(_) => ("sign_in_machine", self.machines_unavailable()),
                MachineCommand::Remove(_) => ("remove_machine", self.machines_unavailable()),
                MachineCommand::Go(_) => ("go_to_machine", None),
            };
            let mut row = self.machine_row(id, label, command);
            row.disabled = disabled;
            row
        };
        let saved = self
            .endpoints
            .iter()
            .filter(|endpoint| !endpoint.endpoint_id.is_local())
            .collect::<Vec<_>>();
        let mut known = Vec::new();
        if !palette.machines {
            known.push(row(MachineCommand::Browse, "Add machine".into()));
        }
        if self.endpoints.len() > 1 {
            for endpoint in &self.endpoints {
                let id = &endpoint.endpoint_id;
                if endpoint.status == ClientEndpointStatus::Attention {
                    let label = if self.machine_diagnostics.required_for(endpoint) {
                        format!("sign in to {}", endpoint.label)
                    } else {
                        format!("reconnect {}", endpoint.label)
                    };
                    known.push(row(MachineCommand::SignIn(id.clone()), label));
                } else if id != &self.active_endpoint_id && self.endpoint_is_online(id) {
                    known.push(row(
                        MachineCommand::Go(id.clone()),
                        format!("go to {}", endpoint.label),
                    ));
                }
            }
            if !palette.machines {
                for endpoint in &saved {
                    known.push(row(
                        MachineCommand::Remove(endpoint.endpoint_id.clone()),
                        format!("remove machine {}", endpoint.label),
                    ));
                }
            }
        }
        let query = palette.query.trim();
        let saved_as = |target: &str| {
            saved.iter().find(|endpoint| {
                self.machine_targets
                    .get(&endpoint.endpoint_id)
                    .is_some_and(|saved| crate::remote::same_machine(target, saved))
            })
        };
        let mut typed = Vec::new();
        let mut typed_target = None;
        match crate::remote::typed_machine(query) {
            TypedMachine::Target(target) => {
                match saved_as(&target) {
                    Some(endpoint) if endpoint.endpoint_id == self.active_endpoint_id => {
                        let label = format!("go to {}", endpoint.label);
                        let id = endpoint.endpoint_id.clone();
                        let mut here = row(MachineCommand::Go(id), label);
                        here.disabled = Some("you are here");
                        typed.push(here);
                    }
                    Some(endpoint) => {
                        // Its row is in the list already; it only moves to the top.
                        let id = &endpoint.endpoint_id;
                        let at = known
                            .iter()
                            .position(|row| Self::machine_destination(row) == Some(id));
                        typed.push(at.map_or_else(
                            || {
                                let label = format!("go to {}", endpoint.label);
                                let mut row = row(MachineCommand::Go(id.clone()), label);
                                row.disabled = Some("not connected yet");
                                row
                            },
                            |at| known.remove(at),
                        ));
                    }
                    None => typed.push(row(
                        MachineCommand::Connect(target.clone()),
                        format!("connect to {target}"),
                    )),
                }
                typed_target = Some(target);
            }
            TypedMachine::Refused(reason) => {
                let shown = crate::remote::shown_text(query);
                let mut refused = row(
                    MachineCommand::Connect(String::new()),
                    format!("connect to {shown}"),
                );
                refused.disabled = refused.disabled.or(Some(reason));
                typed.push(refused);
            }
            TypedMachine::None if palette.machines && !query.is_empty() => {
                // In the machine list, a bare name is a machine too.
                if let TypedMachine::Target(target) =
                    crate::remote::typed_machine(&format!("ssh {query}"))
                {
                    if saved_as(&target).is_none() && !self.ssh_hosts.contains(&target) {
                        typed.push(row(
                            MachineCommand::Connect(target.clone()),
                            format!("connect to {target}"),
                        ));
                    }
                }
            }
            TypedMachine::None => {}
        }
        if palette.machines || !query.is_empty() {
            let limit = if palette.machines {
                usize::MAX
            } else {
                MAX_HOST_ROWS
            };
            let words = query.to_lowercase();
            known.extend(
                self.ssh_hosts
                    .iter()
                    .filter(|host| typed_target.as_ref() != Some(host) && saved_as(host).is_none())
                    .filter(|host| {
                        // The cap must count matching hosts only.
                        let label = format!("machines connect to {}", host.to_lowercase());
                        words.split_whitespace().all(|word| label.contains(word))
                    })
                    .take(limit)
                    .map(|host| {
                        row(
                            MachineCommand::Connect(host.clone()),
                            format!("connect to {host}"),
                        )
                    }),
            );
        }
        [typed, known]
    }

    fn machines_unavailable(&self) -> Option<&'static str> {
        self.machine_events
            .is_none()
            .then_some("run apollo without --remote")
    }

    pub(super) fn run_machine_command(
        &mut self,
        command: MachineCommand,
        outcome: &mut ClientShellInput,
    ) {
        match command {
            MachineCommand::Browse => self.browse_machines(""),
            MachineCommand::Connect(target) => self.start_machine_job(Job::Add(target)),
            MachineCommand::SignIn(id) => self.start_machine_job(Job::SignIn(id)),
            MachineCommand::Remove(id) => {
                let name = self.endpoint_label(&id).to_owned();
                self.open_machine_box(Job::Remove(id), name, Stage::ConfirmRemove, None);
            }
            MachineCommand::Go(id) => self.go_to_machine(id, outcome),
        }
        outcome.repaint = true;
    }

    fn browse_machines(&mut self, query: &str) {
        self.navigator_frame.reset_selection();
        self.load_ssh_hosts();
        self.overlay = Some(ClientShellOverlay::CommandPalette(CommandPalette {
            machines: true,
            query: TextEditor::new(query, false),
            ..Default::default()
        }));
    }

    fn go_to_machine(&mut self, id: ClientEndpointId, outcome: &mut ClientShellInput) {
        // A pinned workspace belongs to the machine the person is leaving.
        self.clear_workspace_pin();
        outcome.actions.push(ClientShellAction::ActivateEndpoint {
            expected: None,
            endpoint_id: id,
            target: None,
        });
    }

    fn open_machine_box(&mut self, job: Job, name: String, stage: Stage, setup: Option<Setup>) {
        self.overlay = Some(ClientShellOverlay::Machine(Box::new(MachineBox {
            id: self.next_machine_box,
            job,
            name,
            stage,
            since: Instant::now(),
            setup,
        })));
    }

    fn start_machine_job(&mut self, job: Job) {
        self.next_machine_box += 1;
        let (name, arguments) = match &job {
            Job::Add(target) => (
                crate::remote::shown_text(target),
                vec!["add", target.as_str()],
            ),
            Job::SignIn(id) => {
                let ClientEndpointId::Ssh(profile) = id else {
                    return;
                };
                (
                    self.endpoint_label(id).to_owned(),
                    vec!["reconnect", profile.as_str()],
                )
            }
            Job::Remove(id) => {
                let (ClientEndpointId::Ssh(profile), Some(events)) = (id, &self.machine_events)
                else {
                    return;
                };
                lane::remove(self.next_machine_box, profile.as_str(), events);
                let name = self.endpoint_label(id).to_owned();
                self.open_machine_box(job, name, Stage::Working("Removing…"), None);
                return;
            }
        };
        let started = match &self.machine_events {
            Some(events) => Setup::start(self.next_machine_box, &arguments, events),
            None => Err(std::io::Error::other("this window cannot add machines")),
        };
        let (stage, setup) = match started {
            Ok(setup) => (Stage::Working("Signing in…"), Some(setup)),
            Err(error) => (
                Stage::Failed {
                    message: error.to_string(),
                    hint: None,
                },
                None,
            ),
        };
        self.open_machine_box(job, name, stage, setup);
    }

    /// Returns whether the screen changed.
    pub(in crate::client) fn receive_machine_event(&mut self, event: MachineEvent) -> bool {
        match event {
            MachineEvent::Hosts(hosts) => {
                let changed = self.ssh_hosts != hosts;
                self.ssh_hosts = hosts;
                changed && matches!(self.overlay, Some(ClientShellOverlay::CommandPalette(_)))
            }
            MachineEvent::LaunchFailed(message) => self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                message.clone(),
                "Agent not started",
                message,
            ),
            MachineEvent::Removed(id, result) => {
                let Some(view) = self.machine_box(id) else {
                    return false;
                };
                match result {
                    Ok(()) => self.overlay = None,
                    Err(message) => view.show(Stage::Failed {
                        message: crate::remote::shown_text(&message),
                        hint: None,
                    }),
                }
                true
            }
            MachineEvent::Step(id, step) => self.receive_setup_step(id, step),
        }
    }

    fn machine_box(&mut self, id: u64) -> Option<&mut MachineBox> {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::Machine(view)) if view.id == id => Some(view),
            _ => None,
        }
    }

    fn receive_setup_step(&mut self, id: u64, step: SetupStep) -> bool {
        let Some(view) = self.machine_box(id) else {
            return false;
        };
        let stage = match step {
            SetupStep::SigningIn => Stage::Working("Signing in…"),
            SetupStep::Checking => Stage::Working("Looking for Apollo…"),
            SetupStep::Installing => Stage::Working("Installing Apollo…"),
            SetupStep::Starting => Stage::Working("Starting Apollo…"),
            SetupStep::Question { kind, text, again } => Stage::Question {
                kind,
                // Cleaned by the setup too; the screen does not rely on it.
                text: crate::remote::shown_text(&text),
                again,
                answer: Secret::default(),
            },
            SetupStep::Missing { command } => Stage::Missing {
                command,
                copied: false,
            },
            SetupStep::Ready => {
                if let Some(setup) = view.setup.as_mut() {
                    setup.send(&SetupInput::Save);
                }
                Stage::Working("Saving…")
            }
            SetupStep::Failed { message, hint } => {
                view.setup = None;
                Stage::Failed { message, hint }
            }
            SetupStep::Saved { id, label } => {
                view.setup = None;
                let Ok(profile) = crate::client::endpoint::ProfileId::parse(id) else {
                    return false;
                };
                let machine = ClientEndpointId::Ssh(profile);
                view.name = label;
                view.show(Stage::Connecting(machine.clone()));
                self.retry_machine(&machine);
                return true;
            }
        };
        view.show(stage);
        true
    }

    /// Moves on when the saved machine is connected. Returns whether the screen
    /// changed, and the machine to switch to.
    pub(in crate::client) fn advance_machine_box(&mut self) -> (bool, Option<ClientEndpointId>) {
        let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_ref() else {
            return (false, None);
        };
        let Stage::Connecting(machine) = &view.stage else {
            return (false, None);
        };
        let machine = machine.clone();
        let add = matches!(view.job, Job::Add(_));
        if self.endpoint_is_online(&machine) {
            if !add {
                self.overlay = None;
                let back = (machine != self.active_endpoint_id).then_some(machine);
                return (true, back);
            }
            if let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_mut() {
                view.show(Stage::Ready {
                    machine,
                    selected: 0,
                });
            }
            return (true, None);
        }
        if self.endpoint_status(&machine) != Some(ClientEndpointStatus::Attention) {
            return (false, None);
        }
        let hint = self.machine_diagnostics.message(&machine);
        if let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_mut() {
            let message = format!("{} is saved, but it did not connect.", view.name);
            view.show(Stage::Failed { message, hint });
        }
        (true, None)
    }

    pub(super) fn insert_machine_text(&mut self, text: &str) -> bool {
        let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_mut() else {
            return false;
        };
        view.insert(text);
        true
    }

    pub(super) fn machine_box_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_mut() else {
            return;
        };
        outcome.repaint = true;
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) => {
                self.overlay = None;
                return;
            }
            (KeyCode::Enter, KeyModifiers::NONE) => {
                self.accept_machine_box(outcome);
                return;
            }
            _ => {}
        }
        match &mut view.stage {
            Stage::Question {
                kind: QuestionKind::Secret,
                answer,
                ..
            } => match (key.code, key.modifiers) {
                (KeyCode::Backspace, _) => answer.pop(),
                (KeyCode::Char('u'), KeyModifiers::CONTROL) => answer.clear(),
                _ => {
                    // The host's own text wins, as with AltGr and composed characters.
                    if let Some(text) = key.generated_text.as_deref().filter(|t| !t.is_empty()) {
                        for ch in text.chars().filter(|ch| !ch.is_control()) {
                            answer.push(ch);
                        }
                    } else if let (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT) =
                        crate::config::normalize_key_combo((key.code, key.modifiers))
                    {
                        answer.push(ch);
                    }
                }
            },
            Stage::Missing { .. } if key.code == KeyCode::Char('c') => {
                self.machine_box_secondary(outcome);
            }
            Stage::Failed { .. } if key.code == KeyCode::Char('e') => {
                self.machine_box_secondary(outcome);
            }
            Stage::Ready { selected, .. } => match key.code {
                KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    *selected = (*selected + 1).min(LAUNCHES.len() - 1);
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn machine_box_secondary(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_mut() else {
            return;
        };
        match (&view.job, &mut view.stage) {
            (_, Stage::Missing { command, copied }) => {
                *copied = true;
                outcome.actions.push(ClientShellAction::ClipboardWrite(
                    command.clone().into_bytes(),
                ));
            }
            (Job::Add(target), Stage::Failed { .. }) => {
                let target = target.clone();
                self.browse_machines(&target);
            }
            _ => {}
        }
    }

    fn accept_machine_box(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_mut() else {
            return;
        };
        let early = view.since.elapsed() < CONFIRM_DELAY;
        match &mut view.stage {
            Stage::Question { kind, answer, .. } => {
                let input = match kind {
                    QuestionKind::Trust if !early => Secret::from_text("yes"),
                    QuestionKind::Secret if !answer.is_empty() => std::mem::take(answer),
                    _ => return,
                };
                if let Some(setup) = view.setup.as_mut() {
                    setup.send(&SetupInput::Answer(input));
                }
                view.show(Stage::Working("Signing in…"));
            }
            Stage::Missing { .. } if !early => {
                if let Some(setup) = view.setup.as_mut() {
                    setup.send(&SetupInput::Install);
                }
                view.show(Stage::Working("Installing Apollo…"));
            }
            Stage::ConfirmRemove if !early => {
                let job = view.job.clone();
                self.start_machine_job(job);
            }
            Stage::Failed { .. } => {
                let job = view.job.clone();
                self.start_machine_job(job);
            }
            Stage::Ready { machine, selected } => {
                let (machine, kind) = (machine.clone(), LAUNCHES[*selected].1);
                let label = view.name.clone();
                self.overlay = None;
                // The person asked for a pane there, so typing goes to it.
                self.mode = ClientShellMode::Terminal;
                if let Some(kind) = kind {
                    self.launch_on_machine(&machine, &label, kind);
                }
                self.go_to_machine(machine, outcome);
            }
            _ => {}
        }
    }

    fn launch_on_machine(&self, machine: &ClientEndpointId, label: &str, kind: &'static str) {
        let (ClientEndpointId::Ssh(profile), Some(events)) = (machine, &self.machine_events) else {
            return;
        };
        let snapshot = self
            .endpoints
            .iter()
            .find(|endpoint| &endpoint.endpoint_id == machine)
            .and_then(|endpoint| endpoint.snapshot.as_deref());
        // A new machine starts with one unused pane.
        let pane = snapshot
            .filter(|s| s.agents.is_empty() && s.panes.len() == 1)
            .map(|s| s.panes[0].pane_id.clone());
        let taken = |name: &str| {
            snapshot.is_some_and(|s| s.agents.iter().any(|a| a.name.as_deref() == Some(name)))
        };
        let name = std::iter::once(kind.to_owned())
            .chain((2..).map(|n| format!("{kind}-{n}")))
            .find(|name| !taken(name))
            .unwrap_or_else(|| kind.to_owned());
        lane::launch(profile.as_str(), label, kind, name, pane, events);
    }

    pub(super) fn machine_box_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        if mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        let point = (mouse.column, mouse.row);
        outcome.repaint = true;
        if contains(self.hits.overlay_cancel, point) {
            self.overlay = None;
        } else if contains(self.hits.overlay_clear, point) {
            self.machine_box_secondary(outcome);
        } else if contains(self.hits.overlay_primary, point) {
            self.accept_machine_box(outcome);
        } else if let Some(&(_, index)) = self
            .hits
            .worktree_rows
            .iter()
            .find(|(rect, _)| contains(*rect, point))
        {
            if let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_mut() {
                if let Stage::Ready { selected, .. } = &mut view.stage {
                    *selected = index;
                    self.accept_machine_box(outcome);
                }
            }
        }
    }
}
