//! Connecting to other machines: the rows in the command palette, and the one
//! box with the list, the form, SSH's questions and the progress.
use super::machine_form::{Edited, Filled, Form, Mistake, HOST};
use super::machine_list::{selected_row, Choice, ListRow, THIS_COMPUTER};
use super::*;
use crate::client::machine_setup::{self as lane, MachineEvent, Setup};
use crate::remote::{QuestionKind, SetupInput, SetupStep, TypedMachine};
use crate::secret::Secret;
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::time::{Duration, Instant};

/// A key meant for the last screen must not confirm the next one.
const CONFIRM_DELAY: Duration = Duration::from_millis(400);

/// What the box works on, kept for another try.
#[derive(Clone, Debug, PartialEq)]
enum Job {
    Add {
        target: String,
        label: Option<String>,
    },
    SignIn(ClientEndpointId),
    /// Moves a saved machine to another address, once that works.
    Edit {
        id: ClientEndpointId,
        target: String,
        /// Only a new name, so a rename in another window is not undone.
        label: Option<String>,
    },
    Rename(ClientEndpointId, String),
    TurnOn(ClientEndpointId),
    TurnOff(ClientEndpointId),
    Remove(ClientEndpointId),
    /// Installs the newest apollo-core, also on this computer. What runs there runs on.
    Update(ClientEndpointId),
}

/// What a line of the palette does with one machine. The list only picks one then, and the box
/// closes after that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ask {
    Rename,
    TurnOff,
    Remove,
    Update,
}

impl Ask {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Rename => "Rename machine",
            Self::TurnOff => "Disconnect machine",
            Self::Remove => "Remove machine",
            Self::Update => "Update apollo-core",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Rename => "rename",
            Self::TurnOff => "disconnect",
            Self::Remove => "remove",
            Self::Update => "update",
        }
    }
}

#[derive(Debug)]
pub(super) enum Stage {
    List,
    Form,
    /// Something runs. The checklist says what, or this text.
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
    ConfirmRemove(ClientEndpointId),
    ConfirmUpdate(ClientEndpointId),
    Failed {
        message: String,
        hint: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub(super) enum Step {
    Trust,
    SignIn,
    Find,
    Install,
    Start,
    Connect,
}

/// The checklist of a setup.
#[derive(Debug)]
pub(super) struct Progress {
    pub(super) at: Step,
    user: Option<String>,
    /// Steps that only some machines need.
    trusted: bool,
    installs: bool,
}

impl Progress {
    pub(super) fn steps(&self) -> Vec<(Step, String)> {
        let sign_in = match &self.user {
            Some(user) => format!("Sign in as {user}"),
            None => "Sign in".into(),
        };
        let mut steps = Vec::new();
        if self.trusted {
            steps.push((Step::Trust, "Trust this machine".into()));
        }
        steps.extend([(Step::SignIn, sign_in), (Step::Find, "Find Apollo".into())]);
        if self.installs {
            steps.push((Step::Install, "Install Apollo".into()));
        }
        steps.extend([
            (Step::Start, "Start Apollo".into()),
            (Step::Connect, "Connect".into()),
        ]);
        steps
    }
}

/// Choices once a new machine is connected: label and agent kind.
pub(super) const LAUNCHES: [(&str, Option<&str>); 3] = [
    ("Claude Code", Some("claude")),
    ("Codex", Some("codex")),
    ("Just a terminal", None),
];

/// What the keys at the bottom of the box do. A click on one does the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BoxKey {
    Accept,
    Edit,
    NextField,
    TurnOff,
    Remove,
    Update,
    Copy,
    Back,
}

/// What a click in the box means.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BoxHit {
    Key(BoxKey),
    Row(Choice),
    Field(usize),
    Launch(usize),
    /// In the list of agents to start, which looks the same.
    Start(super::start_agent::StartHit),
}

/// What the box shows from the window's state, made for every frame.
pub(super) struct Shown {
    pub(super) rows: Vec<ListRow>,
    pub(super) selected: usize,
    pub(super) filled: Option<Result<Filled, Mistake>>,
}

#[derive(Debug)]
pub(super) struct MachineBox {
    /// Marks this job's events; a late one from an older job is ignored.
    id: u64,
    job: Option<Job>,
    pub(super) name: String,
    pub(super) stage: Stage,
    since: Instant,
    /// Dropping it cancels the setup, so replacing it is always safe.
    setup: Option<Setup>,
    pub(super) query: TextEditor,
    pub(super) chosen: Option<Choice>,
    /// Kept during a setup, to come back to it.
    pub(super) form: Option<Form>,
    pub(super) progress: Option<Progress>,
    /// Opened for one thing.
    pub(super) asks: Option<Ask>,
}

impl MachineBox {
    fn new(query: &str) -> Self {
        Self {
            id: 0,
            job: None,
            name: String::new(),
            stage: Stage::List,
            since: Instant::now(),
            setup: None,
            query: TextEditor::new(query, false),
            chosen: None,
            form: None,
            progress: None,
            asks: None,
        }
    }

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
        let name = &self.name;
        match (&self.stage, &self.job) {
            (Stage::List, _) => self.asks.map_or("Connect to remote", Ask::title).into(),
            (Stage::Form, _) => match self.form.as_ref().and_then(|form| form.edited.as_ref()) {
                Some(edited) => format!("Edit {}", edited.label),
                None => "Add new remote machine".into(),
            },
            (Stage::Ready { .. }, _) => format!("{name} is connected"),
            (Stage::ConfirmRemove(_), _) => format!("Remove {name}?"),
            (Stage::ConfirmUpdate(_), _) => format!("Update apollo-core on {name}?"),
            (Stage::Failed { .. }, Some(Job::Remove(_))) => format!("Could not remove {name}"),
            (Stage::Failed { .. }, Some(Job::Update(_))) => format!("Could not update {name}"),
            (Stage::Failed { .. }, Some(Job::Rename(..) | Job::TurnOn(_) | Job::TurnOff(_))) => {
                format!("Could not change {name}")
            }
            (Stage::Failed { .. }, _) => format!("Could not connect to {name}"),
            (_, Some(Job::Remove(_))) => format!("Remove {name}"),
            (_, Some(Job::Rename(..))) => format!("Rename {name}"),
            (_, Some(Job::TurnOff(_))) => format!("Turn off {name}"),
            (_, Some(Job::Update(_))) => format!("Update {name}"),
            _ => format!("Connecting to {name}"),
        }
    }

    /// The keys of this screen: the one Enter does first, the way back last.
    pub(super) fn keys(&self, shown: &Shown) -> Vec<(BoxKey, &'static str, &'static str)> {
        let accept = |label| (BoxKey::Accept, "↵", label);
        let edit = (BoxKey::Edit, "tab", "edit");
        let mut keys = Vec::new();
        let back = match &self.stage {
            Stage::List => {
                if let Some(row) = shown.rows.get(shown.selected) {
                    match row.choice {
                        Choice::Local | Choice::Saved(_) if self.asks.is_some() => {
                            keys.extend(self.asks.map(|ask| accept(ask.verb())));
                        }
                        Choice::Refused => {}
                        Choice::Add | Choice::Local => keys.push(accept(row.enter)),
                        Choice::Typed(_) | Choice::Host(_) => {
                            keys.extend([accept(row.enter), edit]);
                        }
                        Choice::Saved(_) => {
                            keys.extend([accept(row.enter), edit]);
                            if row.on {
                                keys.push((BoxKey::TurnOff, "^T", "turn off"));
                            }
                            keys.push((BoxKey::Remove, "^D", "remove"));
                            if row.on {
                                keys.push((BoxKey::Update, "^R", "update"));
                            }
                        }
                    }
                }
                if self.query.is_empty() {
                    "back"
                } else {
                    "clear"
                }
            }
            Stage::Form => {
                let form = self.form.as_ref();
                let label = match form.and_then(|form| form.edited.as_ref()) {
                    None => "connect",
                    // Only a new address needs a new connection.
                    Some(_) => match (form, &shown.filled) {
                        (Some(form), Some(Ok(filled))) if !form.moves(filled) => "save",
                        _ => "save and connect",
                    },
                };
                keys.extend([accept(label), (BoxKey::NextField, "tab", "next field")]);
                if self.asks.is_some() {
                    "close"
                } else {
                    "back"
                }
            }
            Stage::Question { kind, .. } => {
                match kind {
                    QuestionKind::Trust => keys.push(accept("trust this machine")),
                    QuestionKind::Secret => keys.push(accept("continue")),
                    QuestionKind::Notice => {}
                }
                "cancel"
            }
            Stage::Missing { copied, .. } => {
                let copy = if *copied { "copied" } else { "copy" };
                keys.extend([accept("install it there"), (BoxKey::Copy, "c", copy)]);
                "cancel"
            }
            // It goes on without the box.
            Stage::Working(_) if matches!(self.job, Some(Job::Update(_))) => "close",
            Stage::Working(_) => "cancel",
            Stage::Connecting(_) => "close",
            Stage::Ready { .. } => {
                keys.push(accept("start"));
                "close"
            }
            Stage::ConfirmRemove(_) => {
                keys.push(accept("remove"));
                "back"
            }
            Stage::ConfirmUpdate(_) => {
                keys.push(accept("update"));
                "back"
            }
            Stage::Failed { .. } => {
                keys.push(accept("try again"));
                if !matches!(self.job, Some(Job::Remove(_) | Job::Update(_)) | None) {
                    keys.push(edit);
                }
                "back"
            }
        };
        keys.push((BoxKey::Back, "esc", back));
        keys
    }

    /// Whether a paste belongs to this screen.
    pub(super) fn takes_text(&self) -> bool {
        matches!(self.stage, Stage::List | Stage::Form) || self.takes_secret()
    }

    pub(super) fn takes_secret(&self) -> bool {
        matches!(
            self.stage,
            Stage::Question {
                kind: QuestionKind::Secret,
                ..
            }
        )
    }

    /// Says what a failed change left alone.
    fn unchanged(&self) -> Option<String> {
        let edited = self.form.as_ref()?.edited.as_ref()?;
        let address = crate::remote::shown_target(&edited.target);
        Some(format!("Nothing changed: {} still uses {address}.", edited.label))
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

    /// The one machine command of the palette. It also stands for every machine
    /// the query names, and then opens the list with that search.
    pub(super) fn remote_search(&self, query: &str) -> Option<String> {
        let query = query.trim();
        let words = query.to_lowercase();
        let named = |text: &str| {
            let text = text.to_lowercase();
            words.split_whitespace().all(|word| text.contains(word))
        };
        let shown = crate::remote::shown_target;
        let known = !words.is_empty()
            && (crate::remote::typed_machine(query) != TypedMachine::None
                || self.ssh_hosts.iter().any(|host| named(&shown(host)))
                || self
                    .local_to_return_to()
                    .is_some_and(|local| named(&format!("{} {THIS_COMPUTER}", local.label)))
                || self.endpoints.iter().any(|endpoint| {
                    let target = self.machine_targets.get(&endpoint.endpoint_id);
                    target.is_some_and(|t| named(&format!("{} {}", endpoint.label, shown(t))))
                }));
        known.then(|| query.to_owned())
    }

    /// A window opened with `--remote` does not keep the list.
    pub(super) fn remote_unavailable(&self) -> Option<&'static str> {
        let missing = self.machine_events.is_none();
        missing.then_some("run apollo without --remote")
    }

    pub(super) fn open_machine_box(&mut self, query: &str) {
        self.navigator_frame.reset_selection();
        self.load_ssh_hosts();
        self.overlay = Some(ClientShellOverlay::Machine(Box::new(MachineBox::new(query))));
    }

    /// Opens the form for a new machine.
    pub(super) fn add_machine(&mut self) {
        self.open_machine_box("");
        self.open_machine_form(Form::default());
    }

    /// Does one thing with a machine. Without an `id` that is the machine on screen, or the only
    /// one; else a list asks which one.
    pub(super) fn ask_machine(&mut self, ask: Ask, id: Option<ClientEndpointId>) {
        let id = id.or_else(|| {
            let could = self.machines_for(ask);
            let here = could.iter().find(|id| **id == self.active_endpoint_id);
            // This computer has a core of its own, so a machine is never the only one to update.
            here.filter(|_| ask != Ask::Update)
                .or(could.first().filter(|_| could.len() == 1))
                .cloned()
        });
        self.open_machine_box("");
        if let Some(view) = self.open_box() {
            view.asks = Some(ask);
        }
        if let Some(id) = id {
            self.do_with_machine(ask, id);
        }
    }

    /// The machines that `ask` can work on.
    pub(super) fn machines_for(&self, ask: Ask) -> Vec<ClientEndpointId> {
        let local = (ask == Ask::Update).then_some(ClientEndpointId::Local);
        let is_on = |id: &&ClientEndpointId| {
            self.endpoint_status(id) != Some(ClientEndpointStatus::Disabled)
        };
        let saved = self
            .saved_machines()
            .filter(|id| !matches!(ask, Ask::TurnOff | Ask::Update) || is_on(id));
        local.into_iter().chain(saved.cloned()).collect()
    }

    fn do_with_machine(&mut self, ask: Ask, id: ClientEndpointId) {
        match ask {
            Ask::Rename => self.open_machine_form(self.edit_form(&id)),
            Ask::TurnOff => self.start_machine_job(Job::TurnOff(id)),
            Ask::Update => self.confirm(id, Stage::ConfirmUpdate),
            Ask::Remove => self.confirm(id, Stage::ConfirmRemove),
        }
    }

    fn confirm(&mut self, id: ClientEndpointId, question: fn(ClientEndpointId) -> Stage) {
        let name = self.endpoint_label(&id).to_owned();
        if let Some(view) = self.open_box() {
            view.name = name;
            view.show(question(id));
        }
    }

    /// The machines that can be edited: every one but this computer.
    pub(super) fn saved_machines(&self) -> impl Iterator<Item = &ClientEndpointId> {
        let ids = self.endpoints.iter().map(|endpoint| &endpoint.endpoint_id);
        ids.filter(|id| !id.is_local() && self.machine_targets.contains_key(id))
    }

    fn open_box(&mut self) -> Option<&mut MachineBox> {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::Machine(view)) => Some(view),
            _ => None,
        }
    }

    pub(super) fn shown_in_box(&self, view: &MachineBox) -> Shown {
        let rows = match view.stage {
            Stage::List => self.machine_list(view),
            _ => Vec::new(),
        };
        let selected = selected_row(view, &rows);
        let filled = match (&view.stage, &view.form) {
            (Stage::Form, Some(form)) => Some(self.check_form(form)),
            _ => None,
        };
        Shown {
            rows,
            selected,
            filled,
        }
    }

    /// Checks the fields, and that no other machine is the same.
    fn check_form(&self, form: &Form) -> Result<Filled, Mistake> {
        let filled = form.filled()?;
        let own = form.edited.as_ref().map(|edited| &edited.id);
        let session = own.map_or(crate::session::DEFAULT_SESSION_NAME, |id| {
            self.machine_session(id)
        });
        for endpoint in &self.endpoints {
            let id = &endpoint.endpoint_id;
            if Some(id) == own {
                continue;
            }
            if filled.label.as_deref() == Some(endpoint.label.as_str()) {
                return Err((super::machine_form::NAME, "This name is taken"));
            }
            let same = |saved: &String| crate::remote::same_target(saved, &filled.target);
            if self.machine_targets.get(id).is_some_and(same) && self.machine_session(id) == session
            {
                return Err((HOST, "Already in your list"));
            }
        }
        Ok(filled)
    }

    fn machine_session(&self, id: &ClientEndpointId) -> &str {
        self.endpoints
            .iter()
            .find(|endpoint| &endpoint.endpoint_id == id)
            .and_then(|endpoint| endpoint.session.as_deref())
            .unwrap_or(crate::session::DEFAULT_SESSION_NAME)
    }

    fn open_machine_form(&mut self, mut form: Form) {
        if let Some(view) = self.open_box() {
            if view.asks == Some(Ask::Rename) {
                form.on = super::machine_form::NAME;
            }
            view.form = Some(form);
            view.show(Stage::Form);
        }
        self.load_form_defaults();
    }

    fn edit_form(&self, id: &ClientEndpointId) -> Form {
        let target = self.machine_targets.get(id).cloned().unwrap_or_default();
        let label = self.endpoint_label(id).to_owned();
        let edited = Edited {
            id: id.clone(),
            target: target.clone(),
            label: label.clone(),
        };
        Form::new(&target, &label, Some(edited))
    }

    /// Looks up what SSH would use, so the form can show it.
    fn load_form_defaults(&self) {
        if let (Some(ClientShellOverlay::Machine(view)), Some(events)) =
            (&self.overlay, &self.machine_events)
        {
            if let Some(host) = view.form.as_ref().and_then(Form::wants_defaults) {
                lane::load_defaults(host, events);
            }
        }
    }

    fn go_to_machine(&mut self, id: ClientEndpointId, outcome: &mut ClientShellInput) {
        // A pinned workspace belongs to the machine the person is leaving.
        self.clear_workspace_pin();
        // Typing goes to the machine the person asked for.
        self.mode = ClientShellMode::Terminal;
        outcome.actions.push(ClientShellAction::ActivateEndpoint {
            expected: None,
            endpoint_id: id,
            target: None,
        });
    }

    fn start_machine_job(&mut self, job: Job) {
        let Some(events) = self.machine_events.clone() else {
            return;
        };
        let machine = match &job {
            Job::Add { .. } => None,
            Job::SignIn(id)
            | Job::Edit { id, .. }
            | Job::Rename(id, _)
            | Job::TurnOn(id)
            | Job::TurnOff(id)
            | Job::Remove(id)
            | Job::Update(id) => Some(id),
        };
        let profile = match machine {
            Some(ClientEndpointId::Ssh(profile)) => profile.as_str(),
            Some(ClientEndpointId::Local) if matches!(job, Job::Update(_)) => "local",
            Some(ClientEndpointId::Local) => return,
            None => "",
        };
        let name = match (&job, machine) {
            (Job::Add { target, label }, _) => label
                .clone()
                .unwrap_or_else(|| crate::remote::shown_text(&crate::remote::shown_target(target))),
            (_, Some(id)) => self.endpoint_label(id).to_owned(),
            _ => String::new(),
        };
        self.next_machine_box += 1;
        let id = self.next_machine_box;
        if matches!(job, Job::Update(_)) {
            self.core_updates.insert(id, name.clone());
        }
        // One argument, so a name that looks like an option stays a name.
        let label = match &job {
            Job::Add { label, .. } | Job::Edit { label, .. } => label.as_ref(),
            Job::Rename(_, label) => Some(label),
            _ => None,
        }
        .map(|label| format!("--label={label}"));
        // These only change the list; the others connect.
        let quick = match &job {
            Job::Remove(_) => Some((vec!["remove", profile], "Removing…")),
            Job::Rename(..) => Some((vec!["rename", profile], "Saving…")),
            Job::TurnOn(_) => Some((vec!["enable", profile], "Turning it on…")),
            Job::TurnOff(_) => Some((vec!["disable", profile], "Turning it off…")),
            Job::Update(_) => Some((vec!["update", profile], "Updating apollo-core…")),
            _ => None,
        };
        let (stage, setup, progress) = if let Some((mut arguments, text)) = quick {
            arguments.extend(label.as_deref());
            lane::change(id, &arguments, &events);
            (Stage::Working(text), None, None)
        } else {
            let (mut arguments, target) = match &job {
                Job::Add { target, .. } => (vec!["add", target.as_str()], Some(target)),
                Job::Edit { target, .. } => {
                    (vec!["edit", profile, "--target", target], Some(target))
                }
                _ => (
                    vec!["reconnect", profile],
                    machine.and_then(|id| self.machine_targets.get(id)),
                ),
            };
            arguments.extend(label.as_deref());
            let user = target
                .and_then(|target| crate::remote::Address::parse(target).ok())
                .and_then(|address| address.user);
            match Setup::start(id, &arguments, &events) {
                Ok(setup) => {
                    let progress = Progress {
                        at: Step::SignIn,
                        user,
                        trusted: false,
                        installs: false,
                    };
                    (Stage::Working(""), Some(setup), Some(progress))
                }
                Err(error) => {
                    let message = error.to_string();
                    (Stage::Failed { message, hint: None }, None, None)
                }
            }
        };
        let Some(view) = self.open_box() else {
            return;
        };
        view.id = id;
        view.job = Some(job);
        view.name = name;
        view.setup = setup;
        view.progress = progress.map(|mut progress| {
            let defaults = view.form.as_ref().and_then(Form::defaults);
            progress.user = progress.user.or_else(|| Some(defaults?.user.clone()));
            progress
        });
        view.show(stage);
    }

    /// Returns whether the screen changed.
    pub(in crate::client) fn receive_machine_event(&mut self, event: MachineEvent) -> bool {
        match event {
            MachineEvent::Hosts(hosts) => {
                let changed = self.ssh_hosts != hosts;
                self.ssh_hosts = hosts;
                changed
                    && matches!(
                        self.overlay,
                        Some(ClientShellOverlay::CommandPalette(_) | ClientShellOverlay::Machine(_))
                    )
            }
            MachineEvent::Defaults(defaults) => self
                .open_box()
                .and_then(|view| view.form.as_mut())
                .is_some_and(|form| form.set_defaults(defaults)),
            MachineEvent::LaunchFailed(message) => self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                message.clone(),
                "Agent not started",
                message,
            ),
            MachineEvent::Changed(id, result) => self.finish_machine_change(id, result),
            MachineEvent::Step(id, step) => self.receive_setup_step(id, step),
        }
    }

    fn working_box(&mut self, id: u64) -> Option<&mut MachineBox> {
        self.open_box().filter(|view| view.id == id)
    }

    fn finish_machine_change(&mut self, id: u64, result: Result<(), String>) -> bool {
        let updated = self.core_updates.remove(&id);
        if let (Some(name), Ok(())) = (&updated, &result) {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(4);
            self.show_done(format!("apollo-core updated on {name}"), until);
        }
        let Some(view) = self.working_box(id) else {
            // The person closed the box of an update, which went on.
            let Some(name) = updated else {
                return false;
            };
            let Err(message) = result else {
                return true;
            };
            return self.push_endpoint_notice(
                ClientEndpointNoticeKind::Unavailable,
                format!("update-{id}"),
                format!("apollo-core not updated on {name}"),
                crate::remote::shown_text(&message),
            );
        };
        if let Err(message) = result {
            let message = crate::remote::shown_text(&message);
            view.show(Stage::Failed {
                message,
                hint: None,
            });
            return true;
        }
        view.form = None;
        match view.job.take() {
            // The list follows once this window has let go of it.
            Some(Job::TurnOff(machine)) => view.job = Some(Job::TurnOff(machine)),
            Some(Job::TurnOn(machine)) => {
                view.job = Some(Job::SignIn(machine.clone()));
                view.show(Stage::Connecting(machine));
            }
            // The saved list is read again within a second; the box does not wait.
            Some(Job::Remove(machine)) => {
                view.chosen = None;
                view.show(Stage::List);
                let done = view.asks.is_some();
                self.machine_targets.remove(&machine);
                if done {
                    self.overlay = None;
                }
            }
            Some(Job::Update(_)) if view.asks.is_some() => self.overlay = None,
            Some(Job::Rename(machine, label)) => {
                let done = view.asks.is_some();
                view.chosen = Some(Choice::Saved(machine.clone()));
                view.show(Stage::List);
                let endpoint = self
                    .endpoints
                    .iter_mut()
                    .find(|endpoint| endpoint.endpoint_id == machine);
                if let Some(endpoint) = endpoint {
                    endpoint.label = label;
                }
                if done {
                    self.overlay = None;
                }
            }
            _ => view.show(Stage::List),
        }
        true
    }

    fn receive_setup_step(&mut self, id: u64, step: SetupStep) -> bool {
        let Some(view) = self.working_box(id) else {
            return false;
        };
        let mut progress = view.progress.take();
        let mut reach = |at: Step| {
            if let Some(progress) = &mut progress {
                progress.trusted |= at == Step::Trust;
                progress.installs |= at == Step::Install;
                // After the installation Apollo is looked for once more.
                if !(at == Step::Find && progress.at == Step::Install) {
                    progress.at = at;
                }
            }
        };
        let stage = match step {
            SetupStep::SigningIn => {
                reach(Step::SignIn);
                Stage::Working("")
            }
            SetupStep::Checking => {
                reach(Step::Find);
                Stage::Working("")
            }
            SetupStep::Installing => {
                reach(Step::Install);
                Stage::Working("")
            }
            SetupStep::Starting => {
                reach(Step::Start);
                Stage::Working("")
            }
            SetupStep::Question { kind, text, again } => {
                reach(if kind == QuestionKind::Trust {
                    Step::Trust
                } else {
                    Step::SignIn
                });
                Stage::Question {
                    kind,
                    // Cleaned by the setup too; the screen does not rely on it.
                    text: crate::remote::shown_text(&text),
                    again,
                    answer: Secret::default(),
                }
            }
            SetupStep::Missing { command } => {
                reach(Step::Install);
                Stage::Missing {
                    command,
                    copied: false,
                }
            }
            SetupStep::Ready => {
                reach(Step::Connect);
                if let Some(setup) = view.setup.as_mut() {
                    setup.send(SetupInput::Save);
                }
                Stage::Working("")
            }
            SetupStep::Failed { message, hint } => {
                view.setup = None;
                let left = view.unchanged();
                let hint = match (hint, left) {
                    (Some(hint), Some(left)) => Some(format!("{hint}\n{left}")),
                    (hint, left) => hint.or(left),
                };
                Stage::Failed { message, hint }
            }
            SetupStep::Saved { id, label } => {
                reach(Step::Connect);
                view.progress = progress;
                view.setup = None;
                let Ok(profile) = crate::client::endpoint::ProfileId::parse(id) else {
                    return false;
                };
                let machine = ClientEndpointId::Ssh(profile);
                view.name = label;
                view.show(Stage::Connecting(machine.clone()));
                // Until the saved list is read again, a retry would go to the old
                // address and hold up the new one.
                let moved = match &view.job {
                    Some(Job::Edit { target, .. }) => Some(target.clone()),
                    _ => None,
                };
                if moved.is_none() || moved.as_ref() == self.machine_targets.get(&machine) {
                    self.retry_machine(&machine);
                }
                return true;
            }
        };
        view.progress = progress;
        view.show(stage);
        true
    }

    /// Moves on when the saved machine is connected. Returns whether the screen
    /// changed, and the machine to switch to.
    pub(in crate::client) fn advance_machine_box(&mut self) -> (bool, Option<ClientEndpointId>) {
        let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_ref() else {
            return (false, None);
        };
        if let (Stage::Working(_), Some(Job::TurnOff(machine))) = (&view.stage, &view.job) {
            let machine = machine.clone();
            let status = self.endpoint_status(&machine);
            // It can also be gone, when another window removed it.
            if status.is_some_and(|status| status != ClientEndpointStatus::Disabled) {
                return (false, None);
            }
            self.next_machine_box += 1;
            let id = self.next_machine_box;
            if let Some(view) = self.open_box() {
                // The command may report its end only now; nobody waits for it.
                view.id = id;
                view.job = None;
                view.chosen = Some(Choice::Saved(machine));
                view.show(Stage::List);
                if view.asks.is_some() {
                    self.overlay = None;
                }
            }
            return (true, None);
        }
        let Stage::Connecting(machine) = &view.stage else {
            return (false, None);
        };
        let machine = machine.clone();
        if let Some(Job::Edit { target, .. }) = &view.job {
            // Until the saved list is read again, this is still the old connection.
            if self.machine_targets.get(&machine) != Some(target) {
                return (false, None);
            }
        }
        let add = matches!(view.job, Some(Job::Add { .. }));
        if self.endpoint_is_online(&machine) {
            if !add {
                self.overlay = None;
                self.mode = ClientShellMode::Terminal;
                let there = (machine != self.active_endpoint_id).then_some(machine);
                return (true, there);
            }
            if let Some(view) = self.open_box() {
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
        if let Some(view) = self.open_box() {
            let message = format!("{} is saved, but it did not connect.", view.name);
            view.show(Stage::Failed { message, hint });
        }
        (true, None)
    }

    pub(super) fn insert_machine_text(&mut self, text: &str) -> bool {
        let Some(view) = self.open_box() else {
            return false;
        };
        match &mut view.stage {
            Stage::Question {
                kind: QuestionKind::Secret,
                answer,
                ..
            } => {
                // A copied password often ends in a line break.
                for ch in text.chars().filter(|ch| !matches!(ch, '\r' | '\n')) {
                    answer.push(ch);
                }
            }
            Stage::List => {
                view.query.insert(text);
                view.chosen = None;
            }
            Stage::Form => {
                if let Some(form) = &mut view.form {
                    form.fields[form.on].insert(text);
                    let pasted = text.trim().len() > 1 && text.contains([' ', '@', ':']);
                    if form.on == HOST && pasted {
                        form.spread_host();
                        self.load_form_defaults();
                    }
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn machine_box_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        let Some(view) = self.open_box() else {
            return;
        };
        let control = key.modifiers == KeyModifiers::CONTROL;
        let pressed = match (key.code, &view.stage) {
            (KeyCode::Esc, _) => Some(BoxKey::Back),
            (KeyCode::Enter, _) if key.modifiers.is_empty() => Some(BoxKey::Accept),
            (KeyCode::Tab, Stage::List | Stage::Failed { .. }) => Some(BoxKey::Edit),
            // A list that only picks a machine has no other keys, and shows none.
            (KeyCode::Char('d' | 't' | 'r'), Stage::List) if control && view.asks.is_some() => {
                return;
            }
            (KeyCode::Char('d'), Stage::List) if control => Some(BoxKey::Remove),
            (KeyCode::Char('t'), Stage::List) if control => Some(BoxKey::TurnOff),
            (KeyCode::Char('r'), Stage::List) if control => Some(BoxKey::Update),
            (KeyCode::Char('c'), Stage::Missing { .. }) => Some(BoxKey::Copy),
            _ => None,
        };
        if let Some(pressed) = pressed {
            return self.press_box_key(pressed, outcome);
        }
        let step = match key.code {
            KeyCode::Up | KeyCode::BackTab => -1,
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => -1,
            KeyCode::Down | KeyCode::Tab => 1,
            KeyCode::Char('p') if control => -1,
            KeyCode::Char('n') if control => 1,
            KeyCode::PageUp => -8,
            KeyCode::PageDown => 8,
            _ => 0,
        };
        match &mut view.stage {
            Stage::List if step != 0 => self.move_in_box(step),
            Stage::List => {
                if view.query.handle_key(key) == Some(true) {
                    view.chosen = None;
                }
            }
            Stage::Form if step.abs() == 1 => self.leave_field(None, step < 0),
            Stage::Form => {
                if let Some(form) = &mut view.form {
                    form.fields[form.on].handle_key(key);
                }
            }
            Stage::Ready { .. } => {
                let step = match key.code {
                    KeyCode::Char('k') => -1,
                    KeyCode::Char('j') => 1,
                    _ => step,
                };
                self.move_in_box(step);
            }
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
            _ => {}
        }
    }

    fn move_in_box(&mut self, step: isize) {
        let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_ref() else {
            return;
        };
        let shown = self.shown_in_box(view);
        let Some(view) = self.open_box() else {
            return;
        };
        match &mut view.stage {
            Stage::List => {
                let last = shown.rows.len().saturating_sub(1);
                let next = shown.selected.saturating_add_signed(step).min(last);
                view.chosen = shown.rows.get(next).map(|row| row.choice.clone());
            }
            Stage::Ready { selected, .. } => {
                *selected = selected.saturating_add_signed(step).min(LAUNCHES.len() - 1);
            }
            _ => {}
        }
    }

    /// Goes to `field`, or to the next or last one.
    fn leave_field(&mut self, field: Option<usize>, back: bool) {
        if let Some(form) = self.open_box().and_then(|view| view.form.as_mut()) {
            if form.on == HOST {
                form.spread_host();
            }
            match field {
                Some(field) => form.on = field,
                None => form.step(back),
            }
        }
        self.load_form_defaults();
    }

    fn press_box_key(&mut self, key: BoxKey, outcome: &mut ClientShellInput) {
        match key {
            BoxKey::Accept => self.accept_machine_box(outcome),
            BoxKey::Edit => self.edit_in_box(),
            BoxKey::NextField => self.leave_field(None, false),
            BoxKey::Back => self.leave_box_screen(outcome),
            BoxKey::Remove => {
                if let Some(Choice::Saved(id)) = self.selected_choice() {
                    self.confirm(id, Stage::ConfirmRemove);
                }
            }
            BoxKey::Update => {
                if let Some(Choice::Saved(id)) = self.selected_choice() {
                    if self.endpoint_status(&id) != Some(ClientEndpointStatus::Disabled) {
                        self.confirm(id, Stage::ConfirmUpdate);
                    }
                }
            }
            BoxKey::TurnOff => {
                if let Some(Choice::Saved(id)) = self.selected_choice() {
                    if self.endpoint_status(&id) != Some(ClientEndpointStatus::Disabled) {
                        self.start_machine_job(Job::TurnOff(id));
                    }
                }
            }
            BoxKey::Copy => {
                if let Some(Stage::Missing { command, copied }) =
                    self.open_box().map(|view| &mut view.stage)
                {
                    *copied = true;
                    outcome.actions.push(ClientShellAction::ClipboardWrite(
                        command.clone().into_bytes(),
                    ));
                }
            }
        }
    }

    fn selected_choice(&self) -> Option<Choice> {
        let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_ref() else {
            return None;
        };
        let mut shown = self.shown_in_box(view);
        (shown.selected < shown.rows.len()).then(|| shown.rows.swap_remove(shown.selected).choice)
    }

    /// Opens the form for the selected row, or for what just failed.
    fn edit_in_box(&mut self) {
        let Some(view) = self.open_box() else {
            return;
        };
        let form = match &view.stage {
            Stage::Failed { .. } => {
                if view.form.is_some() {
                    return view.show(Stage::Form);
                }
                match view.job.clone() {
                    Some(Job::Add { target, label }) => {
                        Form::new(&target, &label.unwrap_or_default(), None)
                    }
                    Some(
                        Job::SignIn(id) | Job::TurnOn(id) | Job::TurnOff(id) | Job::Edit { id, .. },
                    ) => {
                        self.edit_form(&id)
                    }
                    _ => return,
                }
            }
            Stage::List => match self.selected_choice() {
                Some(Choice::Add) => Form::default(),
                Some(Choice::Typed(target) | Choice::Host(target)) => Form::new(&target, "", None),
                Some(Choice::Saved(id)) => self.edit_form(&id),
                Some(Choice::Refused | Choice::Local) | None => return,
            },
            _ => return,
        };
        self.open_machine_form(form);
    }

    /// One level back: a setup stops, the form goes to the list, and the list to
    /// the command palette.
    fn leave_box_screen(&mut self, outcome: &mut ClientShellInput) {
        self.next_machine_box += 1;
        let id = self.next_machine_box;
        // Without a machine on screen the palette is not drawn.
        let palette = self.snapshot.is_some() && self.pane_surface.is_some();
        let Some(view) = self.open_box() else {
            return;
        };
        // What still arrives for the old job is ignored from here on.
        view.id = id;
        match view.stage {
            Stage::List if view.query.is_empty() && !palette => self.overlay = None,
            Stage::List if view.query.is_empty() => {
                self.run_apollo_command(crate::input::ApolloCommand::Palette, outcome);
            }
            Stage::List => {
                view.query.clear();
                view.chosen = None;
            }
            Stage::Connecting(_) | Stage::Ready { .. } => self.overlay = None,
            Stage::Form if view.asks.is_some() => self.overlay = None,
            Stage::Working(_) if matches!(view.job, Some(Job::Update(_))) => self.overlay = None,
            Stage::Form => {
                view.form = None;
                view.show(Stage::List);
            }
            _ => {
                view.setup = None;
                view.progress = None;
                view.show(if view.form.is_some() {
                    Stage::Form
                } else {
                    Stage::List
                });
            }
        }
    }

    fn accept_machine_box(&mut self, outcome: &mut ClientShellInput) {
        let Some(view) = self.open_box() else {
            return;
        };
        let early = view.since.elapsed() < CONFIRM_DELAY;
        match &mut view.stage {
            Stage::List => self.accept_machine_row(outcome),
            Stage::Form => self.accept_machine_form(),
            Stage::Question { kind, answer, .. } => {
                let input = match kind {
                    QuestionKind::Trust if !early => Secret::from_text("yes"),
                    QuestionKind::Secret if !answer.is_empty() => std::mem::take(answer),
                    _ => return,
                };
                if let Some(setup) = view.setup.as_mut() {
                    setup.send(SetupInput::Answer(input));
                }
                if let Some(progress) = &mut view.progress {
                    progress.at = Step::SignIn;
                }
                view.show(Stage::Working(""));
            }
            Stage::Missing { .. } if !early => {
                if let Some(setup) = view.setup.as_mut() {
                    setup.send(SetupInput::Install);
                }
                view.show(Stage::Working(""));
            }
            Stage::ConfirmRemove(id) if !early => {
                let job = Job::Remove(id.clone());
                self.start_machine_job(job);
            }
            Stage::ConfirmUpdate(id) if !early => {
                let job = Job::Update(id.clone());
                self.start_machine_job(job);
            }
            Stage::Failed { .. } => {
                if let Some(job) = view.job.clone() {
                    self.start_machine_job(job);
                }
            }
            Stage::Ready { machine, selected } => {
                let (machine, kind) = (machine.clone(), LAUNCHES[*selected].1);
                let label = view.name.clone();
                self.overlay = None;
                if let Some(kind) = kind {
                    self.launch_on_machine(&machine, &label, kind);
                }
                self.go_to_machine(machine, outcome);
            }
            _ => {}
        }
    }

    fn accept_machine_row(&mut self, outcome: &mut ClientShellInput) {
        let asks = self.open_box().and_then(|view| view.asks);
        let id = match self.selected_choice() {
            Some(Choice::Typed(target)) => {
                return self.start_machine_job(Job::Add {
                    target,
                    label: None,
                });
            }
            Some(Choice::Saved(id)) => id,
            Some(Choice::Local) => ClientEndpointId::Local,
            _ => return self.edit_in_box(),
        };
        if let Some(ask) = asks {
            return self.do_with_machine(ask, id);
        }
        match self.endpoint_status(&id) {
            Some(ClientEndpointStatus::Disabled) => self.start_machine_job(Job::TurnOn(id)),
            _ if self.endpoint_is_online(&id) => {
                self.overlay = None;
                if id != self.active_endpoint_id {
                    self.go_to_machine(id, outcome);
                }
            }
            _ => self.start_machine_job(Job::SignIn(id)),
        }
    }

    fn accept_machine_form(&mut self) {
        if let Some(form) = self.open_box().and_then(|view| view.form.as_mut()) {
            form.spread_host();
        }
        let Some(ClientShellOverlay::Machine(view)) = self.overlay.as_ref() else {
            return;
        };
        let Some(form) = &view.form else {
            return;
        };
        let checked = self.check_form(form).map(|filled| {
            let moves = form.moves(&filled);
            let (target, label) = (filled.target, filled.label);
            let Some(edited) = &form.edited else {
                return Some(Job::Add { target, label });
            };
            let id = edited.id.clone();
            let label = label.filter(|label| label != &edited.label);
            if moves {
                Some(Job::Edit { id, target, label })
            } else {
                label.map(|label| Job::Rename(id, label))
            }
        });
        let Some(view) = self.open_box() else {
            return;
        };
        match checked {
            Ok(Some(job)) => self.start_machine_job(job),
            // Nothing was changed.
            Ok(None) if view.asks.is_some() => self.overlay = None,
            Ok(None) => {
                view.form = None;
                view.show(Stage::List);
            }
            Err((field, _)) => {
                if let Some(form) = &mut view.form {
                    form.on = field;
                    form.tried = true;
                }
            }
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
        match mouse.kind {
            MouseEventKind::ScrollUp => self.move_in_box(-1),
            MouseEventKind::ScrollDown => self.move_in_box(1),
            MouseEventKind::Down(MouseButton::Left) => {
                let point = (mouse.column, mouse.row);
                let hit = self
                    .hits
                    .machine_box
                    .iter()
                    .find(|(rect, _)| contains(*rect, point))
                    .map(|(_, hit)| hit.clone());
                match hit {
                    Some(BoxHit::Key(key)) => self.press_box_key(key, outcome),
                    // The first click selects, so the keys below fit the row.
                    Some(BoxHit::Row(choice)) => {
                        if self.selected_choice().as_ref() == Some(&choice) {
                            self.accept_machine_box(outcome);
                        } else if let Some(view) = self.open_box() {
                            view.chosen = Some(choice);
                        }
                    }
                    Some(BoxHit::Field(field)) => self.leave_field(Some(field), false),
                    Some(BoxHit::Launch(index)) => {
                        if let Some(Stage::Ready { selected, .. }) =
                            self.open_box().map(|view| &mut view.stage)
                        {
                            *selected = index;
                            self.accept_machine_box(outcome);
                        }
                    }
                    Some(BoxHit::Start(_)) | None => {}
                }
            }
            _ => return,
        }
        outcome.repaint = true;
    }
}
