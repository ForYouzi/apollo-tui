//! Changes to the shared layouts of several machines. Each part is written by the engine of its
//! machine. What one machine says about the others is known only here.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use apollo_layout::{tidy, Intent, Made, Refused, Source};

use super::close_plan::Keep;
use super::far_panes::control;
use super::*;
use crate::client::endpoint::EndpointRegistry;
use crate::protocol::endpoint::{
    EndpointLayoutWrite, EndpointLayoutWritten, SharedLayout, LAYOUT_WRITE_CAPABILITY,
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

    /// The newest name of this group in the layouts that are fresh, or in the others: since when.
    pub(super) fn named_ms(&self, group: &str, is_fresh: bool) -> Option<u64> {
        let layouts = self.machines.iter().filter(|(.., fresh)| *fresh == is_fresh);
        let marks = layouts.flat_map(|(_, shared, _)| &shared.layout.workspaces).filter_map(|space| space.group());
        marks.filter(|mark| mark.id == group).map(|mark| mark.named_ms).max()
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

/// Parts that are written one after the other. The next one is for after the one before it, so the
/// first that fails is the last.
struct Job {
    parts: VecDeque<(ClientEndpointId, Vec<Intent>)>,
    made: Vec<Vec<Made>>,
    /// What the parts without intents read.
    read: Vec<(ClientEndpointId, SharedLayout)>,
    /// For each machine, which workspaces get a mark only while they are in this group.
    only_in: HashMap<ClientEndpointId, BTreeMap<String, String>>,
    close: Option<Closing>,
    then: Then,
}

struct Closing {
    /// How often the line to each machine was lost when the person said yes.
    lines: HashMap<ClientEndpointId, Option<u64>>,
    keep: Keep,
}

impl Job {
    fn new(parts: Vec<(ClientEndpointId, Vec<Intent>)>, then: Then) -> Self {
        let (made, read, only_in) = Default::default();
        Self { parts: parts.into(), made, read, only_in, close: None, then }
    }
}

struct Sent {
    machine: ClientEndpointId,
    generation: u64,
    job: Job,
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

    /// Which workspaces get their marks only while they are in this group.
    pub(super) fn expected_groups(&self) -> HashMap<ClientEndpointId, BTreeMap<String, String>> {
        self.waiting.iter().flat_map(|job| job.only_in.clone()).collect()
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

    /// Changes the layouts of these machines, one part after the other.
    pub(super) fn write_layouts(&mut self, parts: Vec<(ClientEndpointId, Vec<Intent>)>, then: Then) {
        self.layout_writes.waiting.push_back(Job::new(parts, then));
    }

    /// The same for marks. A part that is in the group now gets its new mark only if it still is then:
    /// somebody can take it out until the write is there.
    pub(super) fn write_marks(
        &mut self,
        look: &Look,
        parts: Vec<(ClientEndpointId, Vec<Intent>)>,
        then: Then,
    ) {
        let mut job = Job::new(parts, then);
        for (machine, intents) in &job.parts {
            let Some(at) = look.at(machine) else { continue };
            let layout = &look.machines[at].1.layout;
            let marks = intents.iter().filter_map(|intent| match intent {
                Intent::Group { workspace, group: Some(group) } => Some((workspace, &group.id)),
                _ => None,
            });
            let same = marks.filter(|(workspace, group)| {
                layout.space(workspace).and_then(|space| space.group()).is_some_and(|now| now.id == **group)
            });
            let same = same.map(|(workspace, group)| (workspace.clone(), group.clone())).collect();
            job.only_in.insert(machine.clone(), same);
        }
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
        // What is being written is not in the layouts yet.
        let is_quiet = self.layout_writes.sent.is_empty() && self.layout_writes.waiting.is_empty();
        if !self.layout_writes.has_news {
            self.note_front_space(now);
        }
        if is_quiet && std::mem::take(&mut self.layout_writes.has_news) {
            self.keep_names_equal();
            self.join_kept(now);
            self.stay_in_space(now);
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
            let line = job.close.as_ref().and_then(|close| close.lines.get(&machine));
            if line.is_some_and(|line| line.is_none() || *line != self.losses_of(&machine)) {
                let message = format!("{} went away meanwhile.", self.endpoint_label(&machine));
                let failed = Failed { written: job.made.len(), machine, is_unknown: false, refused: None, message };
                repaint |= self.layouts_are_written(job.then, Err(failed));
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
            let only_in = job.only_in.get(&machine).cloned().unwrap_or_default();
            let keep_agents = job.close.as_ref().and_then(|close| close.keep.wire());
            let write = EndpointLayoutWrite { boot_id, id, intents, keep_agents, only_in };
            messages.push((machine.clone(), control(LAYOUT_WRITE_KIND, &write)));
            self.layout_writes.sent.insert(id, Sent { machine, generation, job });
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
        let Sent { mut job, .. } = self.layout_writes.sent.remove(&written.id).expect("just seen");
        let refused = written.error.as_ref().and_then(|error| error.refused.as_ref());
        let is_gone = matches!(refused, Some((_, Refused::NotFound(_))));
        match written.error {
            // What is not there any more needs no close.
            Some(error) if !(job.close.is_some() && is_gone) => {
                self.layout_write_failed(machine.clone(), job, false, Some(error))
            }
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
        error: Option<crate::protocol::endpoint::EndpointLayoutError>,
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
    pub(super) fn write_closes(&mut self, parts: Vec<(ClientEndpointId, Vec<Intent>)>, keep: Keep, then: Then) {
        let lines = parts.iter().map(|(machine, _)| (machine.clone(), self.losses_of(machine))).collect();
        let close = Some(Closing { lines, keep });
        self.layout_writes.waiting.push_back(Job { close, ..Job::new(parts, then) });
    }

    fn losses_of(&self, machine: &ClientEndpointId) -> Option<u64> {
        let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == *machine)?;
        (endpoint.reach() == ClientEndpointStatus::Online).then_some(endpoint.losses)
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
