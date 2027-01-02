//! Changes to the shared layouts of several machines. Each part is written by the engine of its
//! machine. What one machine says about the others is known only here.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use apollo_layout::{tidy, Intent, Made, Refused, Source};

use super::close_plan::{Keep, Said};
use super::far_panes::control;
use super::*;
use crate::api::schema::ApprovedClose;
use crate::app::on_core::ANOTHER_CORE;
use crate::client::endpoint::EndpointRegistry;
use crate::protocol::endpoint::{
    EndpointLayoutError, EndpointLayoutWrite, EndpointLayoutWritten, SharedLayout, LAYOUT_WRITE_CAPABILITY,
    LAYOUT_WRITE_KIND,
};

/// How long after one look at all layouts the next one is, for what somebody left behind.
const LOOK_AGAIN: Duration = Duration::from_secs(20);
/// A machine that just came back can still start the programs again that it had.
const SETTLED: Duration = Duration::from_secs(10);

/// The layouts of all machines at one moment.
pub(super) struct Look {
    machines: Vec<(ClientEndpointId, SharedLayout, bool)>,
    now_ms: i64,
}

impl Look {
    /// In the order of [`Look::machine`], which is what the crate means by its numbers.
    pub(super) fn sources(&self) -> Vec<Source<'_>> {
        let mut sources = Vec::new();
        for (_, shared, fresh) in &self.machines {
            sources.push(Source {
                core: &shared.core,
                layout: &shared.layout,
                fresh: *fresh,
                now_ms: self.now_ms.saturating_add(shared.ahead_ms).max(0) as u64,
            });
        }
        sources
    }

    pub(super) fn machine(&self, at: usize) -> &ClientEndpointId {
        &self.machines[at].0
    }

    /// The number of a machine.
    pub(super) fn at(&self, machine: &ClientEndpointId) -> Option<usize> {
        self.machines.iter().position(|(one, ..)| one == machine)
    }

    /// Those that can be read and have a pane that shows a program of another one, or a program that is
    /// shown by another one.
    fn mixed(&self) -> Vec<ClientEndpointId> {
        let mut cores = HashSet::new();
        for (_, shared, _) in &self.machines {
            for (.., pane) in shared.layout.panes() {
                let other = pane.shown().map(|shown| shown.core).or(pane.shows().map(|shows| shows.core));
                cores.extend(other.into_iter().flat_map(|other| [other, shared.core.clone()]));
            }
        }
        let mixed = self.machines.iter().filter(|(_, shared, fresh)| *fresh && cores.contains(&shared.core));
        mixed.map(|(machine, ..)| machine.clone()).collect()
    }

    /// The group of a workspace there.
    pub(super) fn group_of(&self, at: usize, workspace: &str) -> Option<String> {
        Some(self.machines[at].1.layout.space(workspace)?.group()?.id)
    }

    /// By the clock of this computer.
    pub(super) fn now_ms(&self) -> u64 {
        self.now_ms.max(0) as u64
    }
}

/// What goes on when all parts are written, or one of them was not.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Then {
    Nothing,
    /// The request with this id waits for it: it closes the places of the programs.
    Close(String),
    /// The workspace has its mark, so this starts as a part of it.
    AddPart(Box<super::elsewhere::StartThere>),
    /// All layouts with such panes were read again, after the look that waits for it.
    Tidy,
    /// What moved into a tab of this machine, and the wait of the keys for it.
    Moved(ClientEndpointId, String),
    /// What a person closed of a workspace with parts on several machines.
    SpaceClosed(super::close_plan::CloseScope),
    /// A notice with this title says why it is not done.
    Say(&'static str),
}

/// Workspaces of one machine, with the group of each.
pub(super) type Groups = BTreeMap<String, Option<String>>;

/// Parts that are written one after the other. The next one is for after the one before it, so the
/// first that fails is the last.
struct Job {
    parts: VecDeque<(ClientEndpointId, Vec<Intent>)>,
    made: Vec<Vec<Made>>,
    /// What the parts without intents read.
    read: Vec<(ClientEndpointId, SharedLayout)>,
    /// The core of each machine when this was decided. Another one has other things with the same ids.
    cores: HashMap<ClientEndpointId, String>,
    /// For each part the groups in which its workspaces have to be by then. Empty for one without marks.
    groups: VecDeque<Groups>,
    /// Those that are in another group by then are left out. Else nothing is written there, and nothing
    /// after it.
    skips: bool,
    close: Option<Closing>,
    then: Then,
}

struct Closing {
    /// The line to each machine when the person said yes.
    lines: HashMap<ClientEndpointId, Option<Line>>,
    keep: Keep,
    /// What the person was told of each machine. Its engine looks at that again when it writes.
    approved: HashMap<ClientEndpointId, ApprovedClose>,
}

/// Its connection, and how often it was lost.
type Line = (Option<u64>, u64);

struct Sent {
    machine: ClientEndpointId,
    generation: u64,
    job: Job,
    /// Of a close, as it can go on without one of them.
    intents: Vec<Intent>,
}

#[derive(Debug)]
pub(super) struct Failed {
    pub(super) machine: ClientEndpointId,
    /// How many parts were written before.
    pub(super) written: usize,
    /// The machine went away before it answered, so this part can be written too.
    pub(super) is_unknown: bool,
    pub(super) refused: Option<Refused>,
    pub(super) message: String,
}

#[derive(Default)]
pub(super) struct LayoutWrites {
    last: u64,
    waiting: VecDeque<Job>,
    sent: HashMap<u64, Sent>,
    pub(super) closes: far_close::Closes,
    pub(super) actions: Vec<ClientShellAction>,
    /// When this window last looked for what somebody left behind.
    looked: Option<Instant>,
    /// That look, as long as the layouts are read again.
    first_look: Option<Look>,
    online_since: HashMap<ClientEndpointId, Instant>,
    /// A layout came since the names of the parts were compared.
    pub(super) has_news: bool,
}

#[cfg(test)]
impl LayoutWrites {
    /// What the engines would be asked to write, without the answers.
    pub(super) fn take_waiting(&mut self) -> Vec<(ClientEndpointId, Vec<Intent>)> {
        self.waiting.drain(..).flat_map(|job| job.parts).collect()
    }

    /// The group that each job expects of the workspaces that get a mark, and whether it skips others.
    pub(super) fn expected(&self) -> Vec<(Vec<Groups>, bool)> {
        self.waiting.iter().map(|job| (job.groups.iter().cloned().collect(), job.skips)).collect()
    }

    /// As if the next part went out. Gives the number of the write.
    pub(super) fn send_for_test(&mut self, generation: u64) -> u64 {
        let mut job = self.waiting.pop_front().expect("a job");
        let (machine, intents) = job.parts.pop_front().expect("a part");
        self.last += 1;
        self.sent.insert(self.last, Sent { machine, generation, job, intents });
        self.last
    }

    /// What goes on after the only job.
    pub(super) fn take_then(&mut self) -> Then {
        self.waiting.pop_front().expect("a job").then
    }
}

impl ClientShellState {
    /// All layouts that this window knows, as they are now.
    /// What may be written, and what gives names: nothing that a window before this one saw.
    pub(super) fn look_at_layouts(&self) -> Look {
        self.look(|endpoint| !endpoint.is_remembered)
    }

    /// The same with what is only shown until its machine answers. A change that is made from this
    /// has to leave out what is not fresh.
    pub(super) fn look_to_show(&self) -> Look {
        self.look(|_| true)
    }

    fn look(&self, counts: impl Fn(&endpoints::ClientShellEndpoint) -> bool) -> Look {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let known = self.endpoints.iter().filter(|endpoint| counts(endpoint));
        let machines = known.filter_map(|endpoint| {
            let shared = endpoint.facts.as_ref()?.shared.clone()?;
            let fresh = endpoint.reach() == ClientEndpointStatus::Online;
            Some((endpoint.endpoint_id.clone(), shared, fresh))
        });
        Look { machines: machines.collect(), now_ms: now.map_or(0, |now| now.as_millis() as i64) }
    }

    fn job(&self, parts: Vec<(ClientEndpointId, Vec<Intent>)>, then: Then) -> Job {
        let cores = parts.iter().filter_map(|(machine, _)| Some((machine.clone(), self.core_of(machine)?)));
        let cores = cores.collect();
        let (made, read, groups) = Default::default();
        Job { parts: parts.into(), made, read, cores, groups, skips: false, close: None, then }
    }

    /// The id of the core that answers for this machine.
    pub(super) fn core_of(&self, machine: &ClientEndpointId) -> Option<String> {
        let endpoint = self.endpoints.iter().find(|endpoint| endpoint.endpoint_id == *machine)?;
        Some(endpoint.facts.as_deref()?.shared.as_ref()?.core.clone())
    }

    /// Changes the layouts of these machines, one part after the other.
    pub(super) fn write_layouts(&mut self, parts: Vec<(ClientEndpointId, Vec<Intent>)>, then: Then) {
        let job = self.job(parts, then);
        self.layout_writes.waiting.push_back(job);
    }

    /// The same for marks, decided from this look. Somebody can take a workspace out of its group until
    /// the write is there. A name is then not for that one (`skips`), and a join stops.
    pub(super) fn write_marks(
        &mut self,
        look: &Look,
        parts: Vec<(ClientEndpointId, Vec<Intent>)>,
        skips: bool,
        then: Then,
    ) {
        let groups = parts.iter().map(|(machine, intents)| {
            let marked = intents.iter().filter_map(|intent| match intent {
                Intent::Group { workspace, group: Some(_) } => {
                    Some((workspace.clone(), look.group_of(look.at(machine)?, workspace)))
                }
                _ => None,
            });
            marked.collect()
        });
        let groups = groups.collect();
        let job = Job { groups, skips, ..self.job(parts, then) };
        self.layout_writes.waiting.push_back(job);
    }

    /// Steps that go on only while each workspace in them is in the group that it says.
    pub(super) fn write_steps(&mut self, steps: Vec<(ClientEndpointId, Vec<Intent>, Groups)>, then: Then) {
        let (parts, groups) = steps.into_iter().map(|(machine, intents, groups)| ((machine, intents), groups)).unzip();
        let job = Job { groups, ..self.job(parts, then) };
        self.layout_writes.waiting.push_back(job);
    }

    /// The machines that can be reached now: only these say how a workspace is called.
    pub(super) fn look_at_reachable(&self) -> Look {
        self.look(|endpoint| endpoint.reach() == ClientEndpointStatus::Online)
    }

    /// Every part is written, with what its intents made, or one was not.
    fn layouts_are_written(&mut self, then: Then, result: Result<Vec<Vec<Made>>, Failed>) -> bool {
        match then {
            Then::Nothing => {
                if result.is_err() {
                    tracing::debug!("a layout was not changed");
                }
                false
            }
            Then::Close(request) => self.far_is_closed(&request, result.err()),
            Then::AddPart(start) => {
                let made = result.map(|made| made.into_iter().flatten().find_map(|made| made.group));
                let actions = self.part_is_marked(*start, made);
                self.layout_writes.actions.extend(actions);
                true
            }
            // `tidy_read` goes on with it.
            Then::Tidy => false,
            Then::Moved(into, wait) => {
                // The first write for that machine puts it there.
                let pane = result.map(|made| made.into_iter().flatten().find_map(|made| made.pane));
                let actions = self.is_moved(&into, &wait, pane);
                self.layout_writes.actions.extend(actions);
                true
            }
            Then::SpaceClosed(scope) => {
                let is_failed = result.is_err();
                if let Err(failed) = result {
                    self.space_is_closed(scope, failed);
                }
                is_failed
            }
            Then::Say(title) => {
                if let Err(failed) = &result {
                    self.say_not_done(title, &failed.message);
                }
                result.is_err()
            }
        }
    }

    /// What the engines are asked to write now. Also says whether the screen has to be drawn again.
    pub(crate) fn send_layout_writes(
        &mut self,
        endpoints: &EndpointRegistry,
        now: Instant,
    ) -> (Vec<(ClientEndpointId, ClientMessage)>, bool) {
        self.tidy_layouts(now, |machine| {
            let connection = endpoints.connection(machine);
            connection.is_some_and(|one| one.negotiation.supports_capability(LAYOUT_WRITE_CAPABILITY))
        });
        // What is being written is not in the layouts yet. A machine that is only read can take long.
        let writes = &self.layout_writes;
        let mut jobs = writes.sent.values().map(|sent| &sent.job).chain(&writes.waiting);
        let is_quiet = jobs.all(|job| job.then == Then::Tidy);
        if !self.layout_writes.has_news {
            self.note_front_space(now);
        }
        if is_quiet && std::mem::take(&mut self.layout_writes.has_news) {
            self.keep_names_equal();
            self.join_kept(now);
            self.stay_in_space(now);
        }
        if is_quiet {
            self.leave_empty_tab(now);
        }
        let mut repaint = false;
        let writes = &mut self.layout_writes;
        let lost = writes.sent.iter().filter(|(_, sent)| !endpoints.accepts(&sent.machine, sent.generation));
        let lost: Vec<u64> = lost.map(|(id, _)| *id).collect();
        for id in lost {
            let sent = self.layout_writes.sent.remove(&id).expect("just seen");
            repaint |= self.layout_write_failed(sent.machine, sent.job, true, None);
        }
        let mut messages = Vec::new();
        while let Some(mut job) = self.layout_writes.waiting.pop_front() {
            let Some((machine, intents)) = job.parts.pop_front() else {
                if job.then == Then::Tidy {
                    self.tidy_read(std::mem::take(&mut job.read));
                }
                repaint |= self.layouts_are_written(job.then, Ok(job.made));
                continue;
            };
            // What comes after this needs its machine too.
            let needs = std::iter::once(&machine).chain(job.parts.iter().map(|(machine, _)| machine));
            let lost = job.close.as_ref().and_then(|close| {
                let is_lost = |machine: &&ClientEndpointId| {
                    close.lines.get(machine).is_some_and(|line| line.is_none() || *line != self.line_of(machine))
                };
                needs.clone().find(is_lost)
            });
            if let Some(machine) = lost.cloned() {
                let message = format!("{} went away meanwhile.", self.endpoint_label(&machine));
                let failed = Failed { written: job.made.len(), machine, is_unknown: false, refused: None, message };
                repaint |= self.layouts_are_written(job.then, Err(failed));
                continue;
            }
            let core = job.cores.get(&machine).cloned();
            if core.is_some() && core != self.core_of(&machine) {
                let message = ANOTHER_CORE.to_owned();
                let changed = EndpointLayoutError { refused: Some((0, Refused::Changed)), message };
                repaint |= self.layout_write_failed(machine, job, false, Some(changed));
                continue;
            }
            let connection = endpoints.connection(&machine).filter(|connection| {
                connection.negotiation.supports_capability(LAYOUT_WRITE_CAPABILITY)
                    && self.endpoint_is_online(&machine)
            });
            let to = connection.and_then(|connection| {
                let generation = connection.generation;
                let (boot_id, _) = self.endpoint_snapshot_identity(&machine, generation)?;
                Some((generation, boot_id.to_owned()))
            });
            let Some((generation, boot_id)) = to else {
                repaint |= self.layout_write_failed(machine, job, false, None);
                continue;
            };
            self.layout_writes.last += 1;
            let id = self.layout_writes.last;
            let keep_agents = job.close.as_ref().and_then(|close| close.keep.wire());
            let approved = job.close.as_ref().and_then(|close| close.approved.get(&machine).cloned());
            let groups = job.groups.pop_front().unwrap_or_default();
            let sent = if job.close.is_some() { intents.clone() } else { Vec::new() };
            let skips = job.skips;
            let write = EndpointLayoutWrite { boot_id, id, intents, keep_agents, approved, core, groups, skips };
            messages.push((machine.clone(), control(LAYOUT_WRITE_KIND, &write)));
            self.layout_writes.sent.insert(id, Sent { machine, generation, job, intents: sent });
        }
        (messages, repaint)
    }

    /// Whether the screen has to be drawn again. The next part goes out when the main loop comes round.
    pub(crate) fn receive_layout_written(
        &mut self,
        machine: &ClientEndpointId,
        generation: u64,
        written: EndpointLayoutWritten,
    ) -> bool {
        let sent = self.layout_writes.sent.get(&written.id);
        if sent.is_none_or(|sent| (&sent.machine, sent.generation) != (machine, generation)) {
            return false;
        }
        let Sent { mut job, mut intents, .. } = self.layout_writes.sent.remove(&written.id).expect("just seen");
        let refused = written.error.as_ref().and_then(|error| error.refused.as_ref());
        let gone = match (refused, &job.close) {
            // What is not there any more needs no close. Nothing else of this write was done either.
            (Some((at, Refused::NotFound(_))), Some(close)) if close.keep == Keep::Nothing => Some(*at),
            _ => None,
        };
        if let Some(at) = gone.filter(|at| *at < intents.len()) {
            intents.remove(at);
            if intents.iter().any(|intent| matches!(intent, Intent::Close { .. } | Intent::Hide { .. })) {
                job.parts.push_front((machine.clone(), intents));
                job.groups.push_front(Groups::default());
            } else {
                job.made.push(Vec::new());
            }
            self.layout_writes.waiting.push_front(job);
            return false;
        }
        match written.error {
            Some(error) => self.layout_write_failed(machine.clone(), job, false, Some(error)),
            _ => {
                job.made.push(written.made);
                job.read.extend(written.layout.map(|layout| (machine.clone(), layout)));
                self.layout_writes.waiting.push_front(job);
                false
            }
        }
    }

    fn layout_write_failed(
        &mut self,
        machine: ClientEndpointId,
        job: Job,
        is_unknown: bool,
        error: Option<EndpointLayoutError>,
    ) -> bool {
        if job.then == Then::Tidy {
            self.layout_writes.first_look = None;
        }
        let label = self.endpoint_label(&machine);
        let (refused, message) = match error {
            Some(error) => (error.refused.map(|(_, refused)| refused), error.message),
            None if self.endpoint_is_online(&machine) && !is_unknown => {
                (None, format!("{label} has an older Apollo that can't do this."))
            }
            None => (None, format!("{label} is away.")),
        };
        let failed = Failed { written: job.made.len(), machine, is_unknown, refused, message };
        self.layouts_are_written(job.then, Err(failed))
    }

    /// The same for what a person closed. A part that finds nothing to change any more is done. One whose
    /// machine was away since is not written later.
    pub(super) fn write_closes(&mut self, parts: Vec<(ClientEndpointId, Vec<Intent>)>, keep: Keep, said: &Said, then: Then) {
        let lines = parts.iter().map(|(machine, _)| (machine.clone(), self.line_of(machine))).collect();
        let approved = parts.iter().filter_map(|(machine, _)| {
            Some((machine.clone(), said.approved(&self.core_of(machine)?)))
        });
        let close = Some(Closing { lines, keep, approved: approved.collect() });
        self.layout_writes.waiting.push_back(Job { close, ..self.job(parts, then) });
    }

    fn line_of(&self, machine: &ClientEndpointId) -> Option<Line> {
        let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == *machine)?;
        (endpoint.reach() == ClientEndpointStatus::Online).then_some((endpoint.snapshot_generation, endpoint.losses))
    }

    /// Requests that waited, for the main loop.
    pub(crate) fn take_written_actions(&mut self) -> Vec<ClientShellAction> {
        std::mem::take(&mut self.layout_writes.actions)
    }

    /// The program of this place is over, and not by this window: its place goes too.
    pub(super) fn hide_place(&mut self, (machine, place): &(ClientEndpointId, String), of: &ClientEndpointId) {
        let online = self.layout_writes.online_since.get(of);
        if online.is_none_or(|since| since.elapsed() < SETTLED)
            || self.layout_writes.closes.is_closing(machine, place)
        {
            return;
        }
        let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == *machine);
        let shared = endpoint.and_then(|one| one.facts.as_ref()).and_then(|facts| facts.shared.as_ref());
        let view = shared.and_then(|shared| {
            shared.layout.panes().find(|(_, _, id, _)| id == place)?.3.shows().map(|shows| shows.view)
        });
        if let Some(view) = view {
            self.write_layouts(vec![(machine.clone(), vec![Intent::Hide { view }])], Then::Nothing);
        }
    }

    /// Takes away what an older client, or one that ended too early, left in the layouts.
    pub(super) fn tidy_layouts(&mut self, now: Instant, can_read: impl Fn(&ClientEndpointId) -> bool) {
        let online: HashSet<_> = self
            .endpoints
            .iter()
            .filter(|one| one.reach() == ClientEndpointStatus::Online)
            .map(|one| one.endpoint_id.clone())
            .collect();
        let writes = &mut self.layout_writes;
        writes.online_since.retain(|machine, _| online.contains(machine));
        for machine in online {
            writes.online_since.entry(machine).or_insert(now);
        }
        if writes.first_look.is_some() || writes.looked.is_some_and(|at| now.duration_since(at) < LOOK_AGAIN) {
            return;
        }
        writes.looked = Some(now);
        let look = self.look_at_layouts();
        let sources = look.sources();
        if tidy(&sources, &sources).is_empty() {
            return;
        }
        // A machine that is silent can be late. So each layout is read again before anything goes.
        let again = look.mixed().into_iter().filter(|machine| can_read(machine)).map(|machine| (machine, Vec::new()));
        self.write_layouts(again.collect(), Then::Tidy);
        self.layout_writes.first_look = Some(look);
    }

    /// Only what both looks say is left behind.
    pub(super) fn tidy_read(&mut self, read: Vec<(ClientEndpointId, SharedLayout)>) {
        let Some(first) = self.layout_writes.first_look.take() else { return };
        let machines = read.into_iter().map(|(machine, shared)| (machine, shared, true)).collect();
        let look = Look { machines, now_ms: first.now_ms };
        for (at, intent) in tidy(&first.sources(), &look.sources()) {
            self.write_layouts(vec![(look.machine(at).clone(), vec![intent])], Then::Nothing);
        }
    }
}
