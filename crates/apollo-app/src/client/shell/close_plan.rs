//! What a close takes along. Every way to close something makes its plan here: for the question, again
//! when the person says yes, and for what is written. Each program is known by the id of its core, so
//! it is the same one whatever its machine is called by then.
//!
//! A pane or a tab ends what one sees in it, also programs of other machines. A workspace ends what
//! belongs to it, wherever one sees it. What is only shown there goes back to its own tab. What runs
//! on a machine that is away runs on.

use std::collections::{BTreeMap, BTreeSet};

use apollo_layout::{shown_panes, Intent, Layout, Named, Pending, Source, Spot, Tab, What, Writer};

use super::joining::Home;
use super::layout_writes::Look;
use super::space_close::Ends;
use super::spaces::Spaces;
use super::*;
use crate::api::schema::{AgentStatus, ApprovedClose, ApprovedProgram, Method};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum CloseScope {
    Pane(Home),
    Tab(Home, Keep),
    /// One workspace of a machine, or a group of worktrees.
    Workspaces(ClientEndpointId, Vec<String>, Keep),
    /// A workspace with its parts on all machines.
    Space(Home),
    /// What runs on the machine of this part, wherever it is shown.
    Machine(Home),
    /// An agent without a pane.
    Agent(Home),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Keep {
    Nothing,
    Agents,
    All,
}

impl Keep {
    /// As the engines read it: whether really all go on.
    pub(super) fn wire(self) -> Option<bool> {
        match self {
            Self::Nothing => None,
            Self::Agents => Some(false),
            Self::All => Some(true),
        }
    }
}

/// What a person was told. Any difference to this is asked about: another program, and also one that
/// is an agent since, has another given name, or that one sees elsewhere. A title that a program changes
/// while it works makes no other program of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Said {
    ends: BTreeSet<Told>,
    /// What is still being started there.
    starts: BTreeSet<Told>,
    /// What ends once its machine is back.
    later: BTreeSet<Told>,
    /// What goes on without its place.
    kept: BTreeSet<Told>,
    stays: BTreeSet<Told>,
}

impl Said {
    /// The same for the engine that has this core: what may lose its place there.
    pub(super) fn approved(&self, core: &str) -> ApprovedClose {
        let of = |all: &BTreeSet<Told>| all.iter().filter(|one| one.core == core).cloned().collect::<Vec<_>>();
        let programs = of(&self.ends).into_iter().chain(of(&self.kept)).map(|one| {
            (one.id, ApprovedProgram { agent: one.agent, name: one.given })
        });
        let starts = of(&self.starts).into_iter().map(|one| one.id);
        ApprovedClose { programs: programs.collect(), starts: starts.collect() }
    }
}

/// What was asked, and what the person read.
pub(super) type Asked = (CloseScope, Said);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Told {
    core: String,
    /// The terminal, or the id of a start.
    id: String,
    given: Option<String>,
    agent: Option<String>,
    place: Option<String>,
}

impl Told {
    fn new(core: String, id: &str, ends: &Ends, place: Option<&String>) -> Self {
        let given = ends.is_given.then(|| ends.name.clone());
        Self { core, id: id.to_owned(), given, agent: ends.agent.clone(), place: place.cloned() }
    }
}

#[derive(Debug, Default)]
pub(super) struct ClosePlan {
    pub(super) said: Said,
    pub(super) now: Vec<Ends>,
    /// By the machine that has to be back first.
    pub(super) later: Vec<(String, Vec<Ends>)>,
    pub(super) stays: Vec<Ends>,
    /// One after the other in each, as what comes first has to work first.
    pub(super) jobs: Vec<Vec<(ClientEndpointId, Vec<Intent>)>>,
    /// The panes that show a program of another machine and go.
    pub(super) places: Vec<Home>,
    /// Tabs of other machines that stay without a program of this one.
    pub(super) left_tabs: Vec<Home>,
    /// The machine in front can't do it alone.
    pub(super) is_mixed: bool,
    /// Its workspace stays, for a program in it that one sees elsewhere.
    pub(super) keeps_space: bool,
    /// More than the names and numbers of a short question say.
    pub(super) needs_list: bool,
    /// Something in it is not what one sees there.
    pub(super) surprises: bool,
}

/// Why there is none.
#[derive(Debug, PartialEq)]
pub(super) enum NoPlan {
    /// The engine there gives no layout. It knows itself what to do.
    Older,
    Gone,
    /// The machine that has the tab or the workspace.
    Away(ClientEndpointId),
    /// Nobody can say what one of its panes shows.
    Unnamed,
}

/// Where a program is.
type At = (usize, String);

struct Draft<'a> {
    look: &'a Look,
    /// Not those of the last picture: the list of machines can be another one since.
    spaces: &'a Spaces,
    sources: Vec<Source<'a>>,
    shown: Vec<(At, At)>,
    /// With a word about the place, when one sees it elsewhere.
    ends: Vec<(At, String, Option<String>)>,
    kept: Vec<(At, String, Option<String>)>,
    stays: Vec<(At, String, Option<String>)>,
    /// Programs that nobody here can name, as their machines are not in the list.
    unnamed: usize,
    starts: Vec<(usize, String, &'a Pending)>,
    /// Starts that are not closed with it.
    goes_on: Vec<(usize, String, &'a Pending)>,
    plan: ClosePlan,
}

enum Real {
    Program(At, String),
    /// It was moved away, or is over.
    Nothing,
    /// Its machine is not in the list.
    Foreign,
}

fn program<'a>(source: &Source<'a>, pane: &str) -> Option<&'a str> {
    let layout = source.layout;
    layout.panes().find(|(_, _, id, _)| *id == pane).and_then(|(.., pane)| pane.terminal.as_deref())
}

/// Whether a start goes into this workspace.
fn is_start_in(layout: &Layout, to: &Spot, workspace: &str) -> bool {
    match to {
        Spot::NewTab { workspace: one, .. } => one == workspace,
        Spot::Again { pane } | Spot::Beside { pane, .. } => {
            home_of(layout, layout.resolve(pane)).is_some_and(|(space, _)| space == workspace)
        }
        Spot::NewWorkspace { .. } => false,
    }
}

/// The workspace and the tab of a pane.
fn home_of<'a>(layout: &'a Layout, pane: &str) -> Option<(&'a str, &'a Tab)> {
    let found = layout.panes().find(|(_, _, id, _)| *id == pane);
    found.map(|(space, tab, ..)| (space.id.as_str(), tab))
}

pub(super) fn close(what: What, programs: Vec<String>, starts: Vec<String>) -> Intent {
    let named = Some(Named { programs, starts });
    Intent::Close { what, layout: None, named, by: Writer::here(""), now_ms: 0 }
}

impl<'a> Draft<'a> {
    fn is_seen_at(&self, at: usize, pane: &str) -> Option<&At> {
        self.shown.iter().find(|((one, real), _)| *one == at && real == pane).map(|(_, seen)| seen)
    }

    fn starts_in(&self, at: usize, is_in: impl Fn(&Layout, &Spot) -> bool) -> Vec<(usize, String, &'a Pending)> {
        let layout = self.sources[at].layout;
        let all = layout.pending.iter().filter(|(_, start)| {
            !start.closed && start.to.as_ref().is_some_and(|to| is_in(layout, to))
        });
        all.map(|(op, start)| (at, op.clone(), start)).collect()
    }

    /// Notes these starts, which go with it, or run on where their machine is away.
    fn start(&mut self, at: usize, is_in: impl Fn(&Layout, &Spot) -> bool) -> Vec<String> {
        let found = self.starts_in(at, is_in);
        let ops = found.iter().map(|(_, op, _)| op.clone()).collect();
        let list = if self.sources[at].fresh { &mut self.starts } else { &mut self.goes_on };
        list.extend(found);
        ops
    }

    /// The programs of these that the write may end, also those that only run on.
    fn named(&self, at: usize) -> Vec<String> {
        let all = self.ends.iter().chain(&self.kept).filter(|((one, _), ..)| *one == at);
        all.map(|(_, program, _)| program.clone()).collect()
    }
}

impl ClientShellState {
    fn place_of_endpoint(&self, machine: &ClientEndpointId) -> Option<usize> {
        self.endpoints.iter().position(|one| one.endpoint_id == *machine)
    }

    /// What a request to the engine of a machine closes.
    pub(super) fn close_scope_of(&self, machine: &ClientEndpointId, method: &Method) -> Option<CloseScope> {
        let keep = |all| if all { Keep::All } else { Keep::Agents };
        let home = |id: &str| (machine.clone(), id.to_owned());
        Some(match method {
            Method::PaneClose(target) => CloseScope::Pane(home(&target.pane_id)),
            Method::TabClose(target) => CloseScope::Tab(home(&target.tab_id), Keep::Nothing),
            Method::TabDetachClose(params) if params.close_group => {
                let tabs = self.endpoints[self.place_of_endpoint(machine)?].snapshot.as_deref()?.tabs.iter();
                let workspace = tabs.clone().find(|tab| tab.tab_id == params.tab_id)?.workspace_id.clone();
                CloseScope::Workspaces(machine.clone(), self.group_of(machine, &workspace), keep(params.all_panes))
            }
            Method::TabDetachClose(params) => CloseScope::Tab(home(&params.tab_id), keep(params.all_panes)),
            Method::WorkspaceClose(params) => {
                let all = match params.close_group {
                    true => self.group_of(machine, &params.workspace_id),
                    false => vec![params.workspace_id.clone()],
                };
                CloseScope::Workspaces(machine.clone(), all, Keep::Nothing)
            }
            _ => return None,
        })
    }

    /// The workspaces of the same repository.
    pub(super) fn group_of(&self, machine: &ClientEndpointId, workspace: &str) -> Vec<String> {
        let endpoint = self.place_of_endpoint(machine).map(|at| &self.endpoints[at]);
        let all = endpoint.and_then(|one| one.snapshot.as_deref()).map_or(&[][..], |one| &one.workspaces);
        let key = |one: &crate::protocol::ClientShellWorkspace| Some(one.worktree.as_ref()?.key.clone());
        let own = all.iter().find(|one| one.workspace_id == workspace).and_then(key);
        let group = all.iter().filter(|one| one.workspace_id == workspace || (own.is_some() && key(one) == own));
        group.map(|one| one.workspace_id.clone()).collect()
    }

    /// What would end now, and what would not.
    pub(super) fn close_plan(&self, scope: &CloseScope) -> Result<ClosePlan, NoPlan> {
        if let CloseScope::Agent((machine, agent)) = scope {
            let at = self.place_of_endpoint(machine).ok_or(NoPlan::Gone)?;
            let mut plan = ClosePlan::default();
            plan.said.ends.insert(Told::new(self.core_key(at), agent, &self.ends_of(at, agent), None));
            self.add_helpers(&mut plan, &mut HashSet::from([(at, agent.clone())]), at);
            return Ok(plan);
        }
        let look = self.look_to_show();
        let sources = look.sources();
        let shown = shown_panes(&sources);
        let spaces = Spaces::of(&self.endpoints);
        let draft = Draft {
            look: &look,
            spaces: &spaces,
            shown,
            sources,
            ends: Vec::new(),
            kept: Vec::new(),
            stays: Vec::new(),
            unnamed: 0,
            starts: Vec::new(),
            goes_on: Vec::new(),
            plan: ClosePlan::default(),
        };
        let home = |machine: &ClientEndpointId| {
            let at = look.at(machine).ok_or(NoPlan::Older)?;
            if draft.sources[at].fresh { Ok(at) } else { Err(NoPlan::Away(machine.clone())) }
        };
        match scope {
            CloseScope::Pane((machine, pane)) => {
                let at = home(machine)?;
                self.plan_pane(draft, at, pane)
            }
            CloseScope::Tab((machine, tab), keep) => {
                let at = home(machine)?;
                self.plan_tab(draft, at, tab, *keep)
            }
            CloseScope::Workspaces(machine, ids, keep) => {
                let at = home(machine)?;
                let parts: Vec<_> = ids.iter().map(|id| (at, id.clone())).collect();
                self.plan_spaces(draft, at, &parts, *keep)
            }
            CloseScope::Space(home) => {
                let space = self.place_of_endpoint(&home.0).and_then(|at| spaces.of_part(at, &home.1));
                let space = space.ok_or(NoPlan::Gone)?;
                let parts = space.parts.iter().map(|part| {
                    let at = look.at(&self.endpoints[part.endpoint].endpoint_id)?;
                    Some((at, part.workspace.clone()))
                });
                let parts: Option<Vec<_>> = parts.collect();
                let parts = parts.ok_or(NoPlan::Gone)?;
                // Which parts it has says the one that the person closes it from.
                let at = look.at(&home.0).ok_or(NoPlan::Gone)?;
                if !draft.sources[at].fresh {
                    return Err(NoPlan::Away(home.0.clone()));
                }
                self.plan_spaces(draft, at, &parts, Keep::Nothing)
            }
            CloseScope::Machine((machine, workspace)) => {
                let at = home(machine)?;
                self.plan_machine(draft, at, workspace)
            }
            CloseScope::Agent(_) => unreachable!("seen above"),
        }
    }

    /// What a pane shows that has no program of its own.
    fn real_of(&self, draft: &Draft<'_>, at: usize, pane: &str) -> Result<Real, NoPlan> {
        let mut shown = draft.shown.iter();
        if let Some((real, _)) = shown.find(|(_, (one, place))| (*one, place.as_str()) == (at, pane)) {
            let runs = program(&draft.sources[real.0], &real.1).ok_or(NoPlan::Unnamed)?;
            return Ok(Real::Program(real.clone(), runs.to_owned()));
        }
        let mut panes = draft.sources[at].layout.panes();
        let Some(shows) = panes.find(|(_, _, id, _)| *id == pane).and_then(|(.., pane)| pane.shows()) else {
            return Ok(Real::Nothing);
        };
        if let Some(source) = draft.sources.iter().find(|source| source.core == shows.core) {
            return if source.fresh { Ok(Real::Nothing) } else { Err(NoPlan::Unnamed) };
        }
        // It can be any that did not answer yet. One that a person turned off is as good as not there.
        let is_open = |one: &ClientShellEndpoint| {
            one.status != ClientEndpointStatus::Disabled && one.facts.as_ref().is_none_or(|facts| facts.shared.is_none())
        };
        if self.endpoints.iter().any(is_open) { Err(NoPlan::Unnamed) } else { Ok(Real::Foreign) }
    }

    fn plan_pane(&self, mut draft: Draft<'_>, at: usize, pane: &str) -> Result<ClosePlan, NoPlan> {
        let layout = draft.sources[at].layout;
        let pane = layout.resolve(pane);
        let (space, _) = home_of(layout, pane).ok_or(NoPlan::Gone)?;
        let space = space.to_owned();
        let machine = draft.look.machine(at).clone();
        let mut job = Vec::new();
        match program(&draft.sources[at], pane) {
            Some(runs) => {
                let seen = draft.is_seen_at(at, pane).cloned();
                draft.plan.is_mixed = seen.is_some();
                let word = seen.map(|seen| self.place_word(&draft, &seen, &[(at, space.clone())]));
                draft.ends.push(((at, pane.to_owned()), runs.to_owned(), word));
            }
            None => {
                let has_place = layout.panes().any(|(_, _, id, one)| id == pane && one.shows().is_some());
                draft.plan.is_mixed = has_place;
                if has_place {
                    draft.plan.places.push((machine.clone(), pane.to_owned()));
                    job.extend(self.end_seen(&mut draft, at, pane, Keep::Nothing)?);
                }
            }
        }
        let own = pane.to_owned();
        let starts = draft.start(at, |layout, to| matches!(to, Spot::Again { pane } if layout.resolve(pane) == own));
        job.push((machine, vec![close(What::Pane(own.clone()), draft.named(at), starts)]));
        draft.plan.jobs.push(job);
        Ok(self.planned(draft, at, false))
    }

    /// The program that one sees in this pane, which is on another machine, ends with it.
    fn end_seen(
        &self,
        draft: &mut Draft<'_>,
        at: usize,
        place: &str,
        keep: Keep,
    ) -> Result<Option<(ClientEndpointId, Vec<Intent>)>, NoPlan> {
        match self.real_of(draft, at, place)? {
            Real::Nothing => Ok(None),
            Real::Foreign => {
                draft.unnamed += 1;
                Ok(None)
            }
            Real::Program(real, runs) if !draft.sources[real.0].fresh => {
                draft.stays.push((real, runs, None));
                Ok(None)
            }
            Real::Program(real, runs) => {
                let intent = close(What::Pane(real.1.clone()), vec![runs.clone()], Vec::new());
                let part = (draft.look.machine(real.0).clone(), vec![intent]);
                if self.goes_on(draft, &real, keep) {
                    draft.kept.push((real, runs, None));
                } else {
                    draft.ends.push((real, runs, None));
                }
                Ok(Some(part))
            }
        }
    }

    /// As far as this window knows. The engine there looks itself when it writes.
    fn goes_on(&self, draft: &Draft<'_>, (at, pane): &At, keep: Keep) -> bool {
        let endpoint = self.place_of_endpoint(draft.look.machine(*at)).map(|at| &self.endpoints[at]);
        let mut agents = endpoint.and_then(|one| one.snapshot.as_deref()).into_iter().flat_map(|one| &one.agents);
        keep == Keep::All || (keep == Keep::Agents && agents.any(|agent| agent.pane_id == *pane))
    }

    fn plan_tab(&self, mut draft: Draft<'_>, at: usize, tab: &str, keep: Keep) -> Result<ClosePlan, NoPlan> {
        let layout = draft.sources[at].layout;
        let mut all = layout.workspaces.iter().flat_map(|space| space.tabs.iter().map(move |tab| (space, tab)));
        let (space, tab) = all.find(|(_, one)| one.id == tab).ok_or(NoPlan::Gone)?;
        let machine = draft.look.machine(at).clone();
        let own = [(at, space.id.clone())];
        let (mut job, mut moved) = (Vec::new(), Vec::new());
        for (id, pane) in &tab.panes {
            let Some(runs) = &pane.terminal else {
                if pane.shows().is_some() {
                    draft.plan.is_mixed = true;
                    draft.plan.places.push((machine.clone(), id.clone()));
                    job.extend(self.end_seen(&mut draft, at, id, keep)?);
                }
                continue;
            };
            let real = (at, id.clone());
            if let Some(seen) = draft.is_seen_at(at, id).cloned() {
                draft.plan.is_mixed = true;
                let word = self.place_word(&draft, &seen, &own);
                draft.stays.push((real, runs.clone(), Some(word)));
                moved.push(id.clone());
            } else if self.goes_on(&draft, &real, keep) {
                draft.kept.push((real, runs.clone(), None));
            } else {
                draft.ends.push((real, runs.clone(), None));
            }
        }
        let ends = |pane: &str| tab.panes.contains_key(pane) && !moved.iter().any(|one| one == pane);
        let starts = draft.start(at, |layout, to| match to {
            Spot::Again { pane } | Spot::Beside { pane, .. } => ends(layout.resolve(pane)),
            Spot::NewTab { .. } | Spot::NewWorkspace { .. } => false,
        });
        // What one sees elsewhere gets a tab of its own first: nothing is to see there, so it is in no bar.
        let leave = moved.iter().map(|pane| Intent::MovePane {
            pane: pane.clone(),
            to: Spot::NewTab {
                workspace: space.id.clone(),
                name: None,
                automatic: false,
                asked_for: None,
                at: None,
            },
        });
        let mut intents: Vec<_> = leave.collect();
        draft.plan.keeps_space = !moved.is_empty();
        // What starts there can be an agent. Only these writes keep it.
        draft.plan.is_mixed |= keep != Keep::Nothing && !starts.is_empty();
        intents.push(close(What::Tab(tab.id.clone()), draft.named(at), starts));
        job.push((machine, intents));
        draft.plan.jobs.push(job);
        Ok(self.planned(draft, at, keep != Keep::Nothing))
    }

    fn plan_spaces(
        &self,
        mut draft: Draft<'_>,
        front: usize,
        parts: &[(usize, String)],
        keep: Keep,
    ) -> Result<ClosePlan, NoPlan> {
        draft.plan.is_mixed = parts.iter().any(|(at, _)| *at != front);
        let mut jobs: BTreeMap<usize, Vec<Intent>> = BTreeMap::new();
        for (at, id) in parts {
            let source = draft.sources[*at];
            let space = source.layout.space(id).ok_or(NoPlan::Gone)?;
            for (pane, one) in space.tabs.iter().flat_map(|tab| &tab.panes) {
                let real = (*at, pane.clone());
                let Some(runs) = &one.terminal else {
                    if one.shows().is_some() && source.fresh {
                        draft.plan.is_mixed = true;
                        draft.plan.places.push((draft.look.machine(*at).clone(), pane.clone()));
                        self.send_home(&mut draft, *at, pane, parts)?;
                    }
                    continue;
                };
                let seen = draft.is_seen_at(*at, pane).cloned();
                draft.plan.is_mixed |= seen.is_some();
                let word = seen.and_then(|seen| {
                    let layout = draft.sources[seen.0].layout;
                    let (space, _) = home_of(layout, &seen.1)?;
                    let is_in = parts.iter().any(|(at, id)| (*at, id.as_str()) == (seen.0, space));
                    (!is_in).then(|| self.place_word(&draft, &seen, parts))
                });
                let list = if !source.fresh {
                    &mut draft.stays
                } else if keep == Keep::All || (keep == Keep::Agents && self.goes_on(&draft, &real, keep)) {
                    &mut draft.kept
                } else {
                    &mut draft.ends
                };
                list.push((real, runs.clone(), word));
            }
            let starts = draft.start(*at, |layout, to| is_start_in(layout, to, id));
            if !source.fresh {
                continue;
            }
            let panes: HashSet<&String> = space.tabs.iter().flat_map(|tab| tab.panes.keys()).collect();
            let own = draft.ends.iter().chain(&draft.kept).filter(|((one, pane), ..)| one == at && panes.contains(pane));
            let own = own.map(|(_, program, _)| program.clone()).collect();
            jobs.entry(*at).or_default().push(close(What::Workspace(id.clone()), own, starts));
        }
        // A machine that refuses or goes away keeps none of the others from it.
        let jobs = jobs.into_iter().map(|(at, intents)| vec![(draft.look.machine(at).clone(), intents)]);
        draft.plan.jobs = jobs.collect();
        draft.plan.is_mixed |= keep != Keep::Nothing && !draft.starts.is_empty();
        Ok(self.planned(draft, front, keep != Keep::Nothing))
    }

    /// What is only shown in a workspace is in its own tab again when that goes.
    fn send_home(
        &self,
        draft: &mut Draft<'_>,
        at: usize,
        place: &str,
        parts: &[(usize, String)],
    ) -> Result<(), NoPlan> {
        match self.real_of(draft, at, place)? {
            Real::Nothing => {}
            Real::Foreign => draft.unnamed += 1,
            Real::Program(real, runs) => {
                let source = &draft.sources[real.0];
                let space = home_of(source.layout, &real.1).map(|(space, _)| space);
                // It ends with its own part, or that one says that it runs on.
                if !parts.iter().any(|(at, id)| (*at, Some(id.as_str())) == (real.0, space)) {
                    let word = source.fresh.then(|| "goes back to its own tab".to_owned());
                    draft.stays.push((real, runs, word));
                }
            }
        }
        Ok(())
    }

    fn plan_machine(&self, mut draft: Draft<'_>, at: usize, workspace: &str) -> Result<ClosePlan, NoPlan> {
        draft.plan.is_mixed = true;
        let source = draft.sources[at];
        let space = source.layout.space(workspace).ok_or(NoPlan::Gone)?;
        let parts = [(at, workspace.to_owned())];
        let machine = draft.look.machine(at).clone();
        let (mut closes, mut hides) = (Vec::new(), Vec::new());
        for (pane, one) in space.tabs.iter().flat_map(|tab| &tab.panes) {
            let Some(runs) = &one.terminal else {
                // That tab stays, with what one sees in it of other machines.
                match self.real_of(&draft, at, pane)? {
                    Real::Program(real, runs) => draft.stays.push((real, runs, None)),
                    Real::Foreign => draft.unnamed += 1,
                    Real::Nothing => {}
                }
                continue;
            };
            // One that starts in place of this program goes with it.
            let again = draft.start(at, |layout, to| {
                matches!(to, Spot::Again { pane: one } if layout.resolve(one) == pane)
            });
            closes.push(close(What::Pane(pane.clone()), vec![runs.clone()], again));
            let seen = draft.is_seen_at(at, pane).cloned();
            let mut word = None;
            if let Some(seen) = seen {
                let there = &draft.sources[seen.0];
                let found = there.layout.panes().find(|(_, _, id, _)| *id == seen.1);
                if let Some((_, tab, _, place)) = found {
                    let home = draft.look.machine(seen.0).clone();
                    draft.plan.left_tabs.push((home.clone(), tab.id.clone()));
                    if let Some(shows) = place.shows().filter(|_| there.fresh) {
                        hides.push((home, vec![Intent::Hide { view: shows.view }]));
                    }
                }
                word = self.other_place_word(&draft, &seen, &parts);
            }
            draft.ends.push(((at, pane.clone()), runs.clone(), word));
        }
        // What starts beside them or in a tab of its own runs on, and the question says so.
        draft.goes_on = draft.starts_in(at, |layout, to| {
            !matches!(to, Spot::Again { .. }) && is_start_in(layout, to, workspace)
        });
        if !closes.is_empty() {
            let mut job = vec![(machine, closes)];
            job.extend(hides);
            draft.plan.jobs.push(job);
        }
        Ok(self.planned(draft, at, false))
    }

    /// Where one sees a program that is not in its own tab.
    fn place_word(&self, draft: &Draft<'_>, seen: &At, own: &[(usize, String)]) -> String {
        self.other_place_word(draft, seen, own).unwrap_or_else(|| "in another tab".to_owned())
    }

    /// The same, and none when that is in the same workspace.
    fn other_place_word(&self, draft: &Draft<'_>, (at, pane): &At, own: &[(usize, String)]) -> Option<String> {
        let (space, _) = home_of(draft.sources[*at].layout, pane)?;
        let of = |at: usize, id: &str| draft.spaces.of_part(self.place_of_endpoint(draft.look.machine(at))?, id);
        let there = of(*at, space)?;
        let is_own = own.iter().any(|(at, id)| of(*at, id).is_some_and(|own| own.key == there.key));
        (!is_own).then(|| format!("in {}", there.name))
    }

    /// The id of the core there, or something else that no other machine has.
    fn core_key(&self, endpoint: usize) -> String {
        let endpoint = &self.endpoints[endpoint];
        let shared = endpoint.facts.as_ref().and_then(|facts| facts.shared.as_ref());
        shared.map_or_else(|| endpoint.endpoint_id.storage_key(), |shared| shared.core.clone())
    }

    fn planned(&self, draft: Draft<'_>, front: usize, starts_stay: bool) -> ClosePlan {
        let Draft { look, sources, ends, kept, stays, unnamed, mut starts, mut goes_on, mut plan, .. } = draft;
        if starts_stay {
            goes_on.append(&mut starts);
        }
        let endpoint = |at: usize| self.place_of_endpoint(look.machine(at)).expect("it gave its layout");
        let front = endpoint(front);
        let core = |at: usize| sources[at].core.to_owned();
        let list = |(at, pane): &At, word: &Option<String>| {
            let mut ends = self.ends_of(endpoint(*at), pane);
            if let Some(word) = word {
                let gap = if ends.says.is_empty() { "" } else { " · " };
                ends.says = format!("{}{gap}{word}", ends.says);
            }
            ends
        };
        let is_starting = !starts.is_empty() || !goes_on.is_empty();
        plan.needs_list |= plan.is_mixed || is_starting || unnamed > 0;
        let is_elsewhere = ends.iter().any(|(.., word)| word.is_some());
        plan.surprises = is_elsewhere || unnamed > 0 || !stays.is_empty() || is_starting;
        let mut ending = HashSet::new();
        for (real, runs, word) in &ends {
            let ends = list(real, word);
            plan.said.ends.insert(Told::new(core(real.0), runs, &ends, word.as_ref()));
            plan.now.push(ends);
            ending.insert((endpoint(real.0), real.1.clone()));
        }
        for (real, runs, word) in &kept {
            let word = word.clone().unwrap_or_else(|| "goes on without a tab".to_owned());
            let goes_on = list(real, &Some(word.clone()));
            plan.said.kept.insert(Told::new(core(real.0), runs, &goes_on, Some(&word)));
            plan.stays.push(goes_on);
        }
        for (real, runs, word) in &stays {
            let stays = list(real, word);
            plan.said.stays.insert(Told::new(core(real.0), runs, &stays, word.as_ref()));
            plan.stays.push(stays);
        }
        for number in 0..unnamed {
            let stays = Ends {
                cli: None,
                agent: None,
                name: "A program".to_owned(),
                is_given: false,
                status: AgentStatus::Unknown,
                says: "its machine is not in your list".to_owned(),
                machine: None,
            };
            plan.said.stays.insert(Told::new(String::new(), &number.to_string(), &stays, None));
            plan.stays.push(stays);
        }
        for (at, op, start) in &starts {
            let ends = self.start_listed(endpoint(*at), start);
            plan.said.starts.insert(Told::new(core(*at), op, &ends, None));
            plan.now.push(ends);
        }
        for (at, op, start) in &goes_on {
            let stays = self.start_listed(endpoint(*at), start);
            // One that an agent keeps is not closed, and its engine asks for it all the same.
            let list = if starts_stay { &mut plan.said.starts } else { &mut plan.said.stays };
            list.insert(Told::new(core(*at), op, &stays, None));
            plan.stays.push(stays);
        }
        self.add_helpers(&mut plan, &mut ending, front);
        plan
    }

    /// A program that is still being started has no name of its own yet.
    fn start_listed(&self, at: usize, start: &Pending) -> Ends {
        let content = start.content.as_deref();
        let command = content.and_then(|pane| pane.argv.as_ref()?.first());
        let command = command.and_then(|path| path.rsplit(['/', '\\']).next());
        let label = content.and_then(|pane| pane.label.as_deref()).filter(|label| !label.is_empty());
        let machine = &self.endpoints[at].endpoint_id;
        Ends {
            cli: command.and_then(crate::detect::parse_canonical_agent_label),
            agent: None,
            name: label.or(command).unwrap_or("A new terminal").to_owned(),
            is_given: false,
            status: AgentStatus::Unknown,
            says: "starts right now".to_owned(),
            machine: (!machine.is_local()).then(|| machine.clone()),
        }
    }

    /// The agents without a pane that end with these: now, or once their machine is back.
    fn add_helpers(&self, plan: &mut ClosePlan, ending: &mut HashSet<(usize, String)>, front: usize) {
        for (at, helper, starter) in self.helpers_of(ending) {
            let mut ends = self.ends_of(at, &helper);
            let told = Told::new(self.core_key(at), &helper, &ends, None);
            plan.needs_list |= at != front;
            if self.endpoints[at].reach() == ClientEndpointStatus::Online {
                plan.said.ends.insert(told);
                plan.now.push(ends);
                continue;
            }
            plan.said.later.insert(told);
            ends.says = format!("started by {starter}");
            let word = self.machine_word(&self.endpoints[at].endpoint_id);
            match plan.later.iter_mut().find(|(one, _)| *one == word) {
                Some((_, later)) => later.push(ends),
                None => plan.later.push((word, vec![ends])),
            }
        }
    }

    /// Why nothing is closed, for the person.
    pub(super) fn why_no_plan(&self, no: &NoPlan) -> String {
        match no {
            NoPlan::Older | NoPlan::Gone => "It is not there any more.".to_owned(),
            NoPlan::Away(machine) => format!("{} is away.", self.machine_word(machine)),
            NoPlan::Unnamed => "It shows a program of a machine that did not answer yet.".to_owned(),
        }
    }
}
