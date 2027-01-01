//! Changes to the shared layouts of several machines. Each part is written by the engine of its
//! machine. What one machine says about the others is known only here.

use std::time::{Duration, Instant};

use apollo_layout::{tidy, Intent, Layout, Made, Named, Refused, Source, What, Writer};

use super::far_panes::{control, Content};
use super::*;
use crate::api::schema::{Method, ResponseResult};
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
    /// What moved into a tab of this machine.
    Moved(ClientEndpointId),
    /// What a person closed of a workspace with parts on several machines.
    SpaceClosed(super::space_close::CloseScope),
    /// A notice with this title says why it is not done.
    Say(&'static str),
}

/// Parts that are written one after the other. The next one is for after the one before it, so the
/// first that fails is the last.
struct Job {
    parts: VecDeque<(ClientEndpointId, Vec<Intent>)>,
    made: Vec<Vec<Made>>,
    /// What is not there any more needs no change, so this goes on with the next part.
    gone_is_fine: bool,
    then: Then,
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

struct HeldClose {
    action: ClientShellAction,
    boot_id: String,
    places: Vec<(ClientEndpointId, String)>,
}

#[derive(Default)]
pub(super) struct LayoutWrites {
    last: u64,
    waiting: VecDeque<Job>,
    sent: HashMap<u64, Sent>,
    /// By the ids of their requests.
    closes: HashMap<String, HeldClose>,
    /// Requests whose programs on other machines are closed.
    closed_first: HashSet<String>,
    actions: Vec<ClientShellAction>,
    /// The last look for what somebody left behind.
    looked: Option<(Instant, Look)>,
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
}

impl ClientShellState {
    /// All layouts that this window knows, as they are now.
    pub(super) fn look_at_layouts(&self) -> Look {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let machines = self.endpoints.iter().filter_map(|endpoint| {
            let shared = endpoint.facts.as_ref()?.shared.clone()?;
            let fresh = endpoint.reach() == ClientEndpointStatus::Online;
            Some((endpoint.endpoint_id.clone(), shared, fresh))
        });
        Look { machines: machines.collect(), now_ms: now.map_or(0, |now| now.as_millis() as i64) }
    }

    /// Changes the layouts of these machines, one part after the other.
    pub(super) fn write_layouts(&mut self, parts: Vec<(ClientEndpointId, Vec<Intent>)>, then: Then) {
        let job = Job { parts: parts.into(), made: Vec::new(), gone_is_fine: false, then };
        self.layout_writes.waiting.push_back(job);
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
            Then::Moved(into) => {
                // The first write for that machine puts it there.
                let pane = result.map(|made| made.into_iter().flatten().find_map(|made| made.pane));
                let actions = self.is_moved(&into, pane);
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
        self.tidy_layouts(now);
        // What is being written is not in the layouts yet.
        let is_quiet = self.layout_writes.sent.is_empty() && self.layout_writes.waiting.is_empty();
        if is_quiet && std::mem::take(&mut self.layout_writes.has_news) {
            self.keep_names_equal();
            self.join_kept(now);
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
                repaint |= self.layouts_are_written(job.then, Ok(job.made));
                continue;
            };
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
            let write = EndpointLayoutWrite { boot_id, id, intents };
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
            Some(error) if !(job.gone_is_fine && is_gone) => {
                self.layout_write_failed(machine.clone(), job, false, Some(error))
            }
            _ => {
                job.made.push(written.made);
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

    /// Requests that waited, for the main loop.
    pub(crate) fn take_written_actions(&mut self) -> Vec<ClientShellAction> {
        std::mem::take(&mut self.layout_writes.actions)
    }

    /// A close of places where programs of other machines are. These end first: when their machine is
    /// away, nothing is closed, and nothing is closed later either. Gives back what does not wait.
    pub(crate) fn hold_close(&mut self, action: ClientShellAction) -> Option<ClientShellAction> {
        let ClientShellAction::Endpoint { endpoint_id, boot_id, request, .. } = &action else {
            return Some(action);
        };
        let (pane, tab, keeps_agents) = match &request.method {
            Method::PaneClose(params) => (Some(&params.pane_id), None, false),
            Method::TabClose(params) => (None, Some(&params.tab_id), false),
            Method::TabDetachClose(params) => (None, Some(&params.tab_id), true),
            _ => return Some(action),
        };
        if self.layout_writes.closed_first.contains(&request.id) {
            return Some(action);
        }
        let keeps_all = matches!(&request.method, Method::TabDetachClose(params) if params.all_panes);
        let look = self.look_at_layouts();
        let layout_of = |machine: &ClientEndpointId| {
            let found = look.machines.iter().find(|(one, ..)| one == machine);
            found.map(|(_, shared, fresh)| (&*shared.layout, *fresh))
        };
        let Some((layout, _)) = layout_of(endpoint_id) else { return Some(action) };
        let mut places = Vec::new();
        let mut parts = VecDeque::new();
        let mut away = None;
        for (_, of_tab, place, _) in layout.panes() {
            if pane.is_some_and(|pane| pane != place) || tab.is_some_and(|tab| *tab != of_tab.id) {
                continue;
            }
            let Some(Content::Program { machine, pane: real }) = self.far.content(endpoint_id, place) else {
                continue;
            };
            let Some((there, fresh)) = layout_of(machine) else { continue };
            if !fresh {
                away = Some(machine.clone());
            }
            let program = there.panes().find(|(_, _, id, _)| id == real).and_then(|(.., pane)| pane.terminal.clone());
            let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == *machine);
            let agents = endpoint.and_then(|one| one.snapshot.as_deref()).map(|one| &one.agents);
            let is_agent = agents.is_some_and(|agents| agents.iter().any(|agent| agent.pane_id == *real));
            let intent = if keeps_all || keeps_agents && is_agent {
                Intent::Detach { pane: real.clone(), now_ms: 0 }
            } else {
                Intent::Close {
                    what: What::Pane(real.clone()),
                    layout: None,
                    // Nobody said that something else may end.
                    named: Some(Named { programs: program.into_iter().collect(), starts: Vec::new() }),
                    by: Writer::here(""),
                    now_ms: 0,
                }
            };
            places.push((endpoint_id.clone(), place.to_owned()));
            parts.push_back((machine.clone(), vec![intent]));
        }
        if parts.is_empty() {
            return Some(action);
        }
        let id = request.id.clone();
        let close = HeldClose { boot_id: boot_id.clone(), action, places };
        self.layout_writes.closes.insert(id.clone(), close);
        let job = Job { parts, made: Vec::new(), gone_is_fine: true, then: Then::Close(id) };
        match away {
            Some(machine) => {
                self.layout_write_failed(machine, job, false, None);
            }
            None => self.layout_writes.waiting.push_back(job),
        }
        None
    }

    fn far_is_closed(&mut self, request: &str, failed: Option<Failed>) -> bool {
        let Some(close) = self.layout_writes.closes.remove(request) else {
            return false;
        };
        let Some(failed) = failed else {
            self.layout_writes.closed_first.insert(request.to_owned());
            self.layout_writes.actions.push(close.action);
            return false;
        };
        let label = self.endpoint_label(&failed.machine);
        let message = match (&failed.refused, failed.is_unknown) {
            (_, true) => format!("{label} went away meanwhile. See what still runs there."),
            (Some(Refused::Changed), _) => "Something else runs there now.".to_owned(),
            _ => failed.message,
        };
        let message = match failed.written {
            0 if !failed.is_unknown => format!("{message} Nothing was closed."),
            _ => message,
        };
        let error = ClientShellEndpointError { code: Some("program_not_closed".into()), message };
        self.handle_endpoint_result(&close.boot_id, request, Err(error)).0
    }

    /// The answer to a request that closes places. Another window can have hidden them already.
    pub(super) fn note_places_closed(
        &mut self,
        request: &str,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> Result<ResponseResult, ClientShellEndpointError> {
        if !self.layout_writes.closed_first.remove(request) {
            return result;
        }
        result.or_else(|error| match error.code.as_deref() {
            Some("pane_not_found" | "tab_not_found") => Ok(ResponseResult::Ok {}),
            _ => Err(error),
        })
    }

    /// The program of this place is over, and not by this window: its place goes too.
    pub(super) fn hide_place(&mut self, (machine, place): &(ClientEndpointId, String), of: &ClientEndpointId) {
        let online = self.layout_writes.online_since.get(of);
        if online.is_none_or(|since| since.elapsed() < SETTLED)
            || self.layout_writes.closes.values().any(|close| {
                close.places.iter().any(|one| (&one.0, &one.1) == (machine, place))
            })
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
    fn tidy_layouts(&mut self, now: Instant) {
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
        if writes.looked.as_ref().is_some_and(|(at, _)| now.duration_since(*at) < LOOK_AGAIN) {
            return;
        }
        let look = self.look_at_layouts();
        let mixes = |layout: &Layout| layout.panes().any(|(.., pane)| pane.shown().is_some() || pane.shows().is_some());
        let left = match &self.layout_writes.looked {
            Some((_, first)) if look.machines.iter().any(|(_, shared, _)| mixes(&shared.layout)) => {
                tidy(&first.sources(), &look.sources())
            }
            _ => Vec::new(),
        };
        for (at, intent) in left {
            self.write_layouts(vec![(look.machine(at).clone(), vec![intent])], Then::Nothing);
        }
        self.layout_writes.looked = Some((now, look));
    }
}
