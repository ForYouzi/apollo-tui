//! Workspaces of several machines become one, a part leaves again, and all parts keep one name.
//! Each machine has its part in its own layout; no program is stopped or moved.

use std::collections::BTreeMap;

use apollo_layout::Intent;

use super::layout_writes::Then;
use super::*;
use crate::shared::sync::{Clock as _, SystemClock};

/// A workspace, by its machine.
pub(super) type Home = (ClientEndpointId, String);

/// A workspace in front, and its other parts.
pub(super) type FrontSpace = (Home, Vec<Home>);

/// A layout and what it changes in front can come this far apart.
const SOON_AFTER: std::time::Duration = std::time::Duration::from_secs(3);

/// One that another one can be joined with.
pub(super) struct Joinable {
    pub(super) home: Home,
    pub(super) name: String,
    pub(super) machines: String,
    pub(super) why_not: Option<&'static str>,
}

impl ClientShellState {
    /// The workspace that a person sees, with all its parts.
    pub(super) fn space_of(&self, (machine, workspace): &Home) -> Option<&spaces::Space> {
        let at = self.endpoints.iter().position(|e| e.endpoint_id == *machine)?;
        self.tree.spaces.of_part(at, workspace)
    }

    /// Its other parts: who keeps them, and their names.
    pub(super) fn other_parts(&self, home: &Home) -> Vec<(Home, String)> {
        let parts = self.space_of(home).map_or(&[][..], |space| &space.parts);
        let parts = parts.iter().filter(|part| {
            parts.len() > 1 && !self.endpoints[part.endpoint].endpoint_id.is_local()
        });
        let named = parts.map(|part| {
            let endpoint = &self.endpoints[part.endpoint];
            ((endpoint.endpoint_id.clone(), part.workspace.clone()), endpoint.label.clone())
        });
        named.collect()
    }

    /// Every other workspace. What can't be joined says why.
    pub(super) fn joinable(&self, home: &Home) -> Vec<Joinable> {
        let Some(one) = self.space_of(home) else {
            return Vec::new();
        };
        let others = self.tree.spaces.all.iter().filter(|other| other.key != one.key);
        let mut all: Vec<_> = others
            .filter_map(|other| {
                let first = other.parts.first()?;
                let same = |part: &&spaces::Part| one.parts.iter().any(|own| own.endpoint == part.endpoint);
                let is_away = |part: &spaces::Part| {
                    self.endpoints[part.endpoint].reach() != ClientEndpointStatus::Online
                };
                let labels = other.parts.iter().map(|part| self.endpoints[part.endpoint].label.as_str());
                let why_not = match other.parts.iter().find(same) {
                    Some(part) if self.endpoints[part.endpoint].endpoint_id.is_local() => {
                        Some("both are on this computer")
                    }
                    Some(_) => Some("both are on that machine"),
                    None => other.parts.iter().any(is_away).then_some("that machine is away"),
                };
                let machine = self.endpoints[first.endpoint].endpoint_id.clone();
                Some(Joinable {
                    home: (machine, first.workspace.clone()),
                    name: other.name.clone(),
                    machines: labels.collect::<Vec<_>>().join(", "),
                    why_not,
                })
            })
            .collect();
        all.sort_by_key(|one| one.why_not.is_some());
        all
    }

    /// The list of workspaces for it, where a search finds one of many.
    pub(super) fn open_join(&mut self, home: Home, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if self.joinable(&home).is_empty() {
            self.say_why_not("There is no other workspace");
            return;
        }
        self.navigator_frame.reset_selection();
        self.overlay = Some(ClientShellOverlay::CommandPalette(CommandPalette {
            goal: Some(command_palette::Goal::Join(home)),
            ..Default::default()
        }));
    }

    /// The first one gives the name.
    pub(super) fn join_spaces(&mut self, one: &Home, other: &Home, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let random = SystemClock.random();
        let endpoint = self.endpoints.iter().find(|endpoint| endpoint.endpoint_id == one.0);
        let workspaces = endpoint.and_then(|endpoint| endpoint.snapshot.as_deref()).map(|there| &there.workspaces);
        let shown = workspaces.into_iter().flatten().find(|space| space.workspace_id == one.1);
        let shown = shown.map(|space| space.label.as_str());
        let writes_of = |look: &layout_writes::Look| {
            let Some((at, there)) = look.at(&one.0).zip(look.at(&other.0)) else {
                return Err("A machine is away.".to_owned());
            };
            let (one, other) = ((at, one.1.as_str()), (there, other.1.as_str()));
            let sources = look.sources();
            let has_name = apollo_layout::joined(&sources).into_iter().any(|space| {
                space.name.is_some() && space.parts.iter().any(|(part, space)| (*part, space.id.as_str()) == one)
            });
            // Without one each part would go on with the name that its own folder gives it.
            let name = shown.filter(|_| !has_name);
            apollo_layout::join(&sources, one, other, name, random, look.now_ms())
                .map_err(|refused| refused.to_string())
        };
        let look = self.look_at_reachable();
        // What was seen before this window says at most that both have a part on one machine.
        let writes = writes_of(&self.look_to_show()).and_then(|_| writes_of(&look));
        match writes {
            Ok(writes) => {
                let steps = join_steps(&look, one, other, writes);
                self.write_steps(steps, Then::Say("The workspaces were not joined"));
            }
            Err(why) => self.say_not_done("The workspaces were not joined", &why),
        }
    }

    /// This part is a workspace of its own again. Its programs run on.
    pub(super) fn separate(&mut self, (machine, workspace): Home, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let intent = Intent::Group { workspace, group: None };
        self.write_layouts(vec![(machine, vec![intent])], Then::Say("The workspace was not separated"));
    }

    fn front_home(&self) -> Option<Home> {
        let workspace = self.snapshot.as_deref()?.focused_workspace_id.clone()?;
        Some((self.active_endpoint_id.clone(), workspace))
    }

    /// Another workspace is in front, and no layout came with that.
    pub(super) fn note_front_space(&mut self, now: std::time::Instant) {
        let front = self.front_home();
        if front.as_ref() == self.front_space.as_ref().map(|(home, _)| home) {
            return;
        }
        let asked = self.moved_at.is_some_and(|at| now.saturating_duration_since(at) < SOON_AFTER);
        let before = self.front_space.take().filter(|(home, _)| home.0 == self.active_endpoint_id && !asked);
        self.left_space = before.map(|before| (before, now)).or(self.left_space.take());
        self.look_at_front_space(front);
    }

    fn look_at_front_space(&mut self, front: Option<Home>) {
        let look = self.look_at_layouts();
        let sources = look.sources();
        let others = |(machine, workspace): &Home| {
            let at = look.at(machine)?;
            let is_it = |(one, space): &(usize, &apollo_layout::Space)| (*one, &space.id) == (at, workspace);
            let mut all = apollo_layout::joined(&sources).into_iter();
            let space = all.find(|space| space.parts.iter().any(is_it))?;
            let others = space.parts.iter().filter(|part| !is_it(part));
            Some(others.map(|(at, space)| (look.machine(*at).clone(), space.id.clone())).collect())
        };
        self.front_space = front.map(|home| {
            let others = others(&home).unwrap_or_default();
            (home, others)
        });
    }

    /// The part in front was closed, by whomever, and the workspace has others: the person stays in
    /// that workspace instead of in the next one of this machine.
    pub(super) fn stay_in_space(&mut self, now: std::time::Instant) {
        let look = self.look_at_layouts();
        let sources = look.sources();
        let front = self.front_home();
        let is_there = |(machine, workspace): &Home| {
            let source = look.at(machine).map(|at| &sources[at]).filter(|source| source.fresh);
            source.map(|source| source.layout.space(workspace).is_some())
        };
        let left = self.left_space.take();
        let left = left.filter(|(_, at)| now.saturating_duration_since(*at) < SOON_AFTER);
        let before = [self.front_space.clone(), left.clone().map(|(left, _)| left)];
        let gone = before.into_iter().flatten().find(|(home, _)| {
            home.0 == self.active_endpoint_id && is_there(home) == Some(false)
        });
        let next = gone.and_then(|(_, others)| others.into_iter().find(|home| is_there(home) == Some(true)));
        if next.is_none() {
            self.left_space = left;
        }
        self.look_at_front_space(front);
        if let Some((endpoint_id, workspace)) = next {
            self.layout_writes.actions.push(ClientShellAction::ActivateEndpoint {
                expected: None,
                endpoint_id,
                target: Some(ClientEndpointFocusTarget::Workspace(workspace)),
            });
        }
    }

    /// A tab came to the front that nobody chose, and all in it is seen in a tab of another machine: the
    /// last one that one saw here was closed. The person goes there, as that tab is in no bar.
    pub(super) fn leave_empty_tab(&mut self, now: std::time::Instant) {
        let front = self.snapshot.as_deref().and_then(|snapshot| snapshot.focused_tab_id.clone());
        let Some(tab) = front else { return };
        let machine = self.active_endpoint_id.clone();
        let since = match &self.front_tab {
            Some((one, id, since)) if (one, id) == (&machine, &tab) => *since,
            before => {
                let is_first = before.as_ref().is_none_or(|(one, ..)| *one != machine);
                // The first one of a machine is what the person went to.
                let since = if is_first { now.checked_sub(SOON_AFTER).unwrap_or(now) } else { now };
                self.front_tab = Some((machine.clone(), tab.clone(), since));
                since
            }
        };
        let asked = self.moved_at.is_some_and(|at| now.saturating_duration_since(at) < SOON_AFTER);
        if asked || now.saturating_duration_since(since) >= SOON_AFTER {
            return;
        }
        let at = self.endpoints.iter().position(|one| one.endpoint_id == machine);
        let Some((there, pane)) = at.and_then(|at| space_tabs::seen_instead(&self.endpoints, at, &tab)) else {
            return;
        };
        if self.endpoints[there].reach() == ClientEndpointStatus::Online {
            self.front_tab = None;
            self.layout_writes.actions.push(ClientShellAction::ActivateEndpoint {
                expected: None,
                endpoint_id: self.endpoints[there].endpoint_id.clone(),
                target: Some(ClientEndpointFocusTarget::Pane(pane)),
            });
        }
    }

    /// The same, and whether keys that were for it are lost.
    pub(super) fn say_not_done_and(&mut self, title: &str, why: &str, unsent: bool) {
        if !unsent {
            return self.say_not_done(title, why);
        }
        self.keys_are_said();
        self.say_not_done(title, &format!("{why} Your keys were not sent."));
    }

    pub(super) fn say_not_done(&mut self, title: &str, why: &str) {
        self.push_endpoint_notice(ClientEndpointNoticeKind::Failed, "layout_not_written", title, why);
    }

    /// The group of a workspace here, for whoever decides something about it: empty for none.
    pub(super) fn seen_group(&self, workspace: &str) -> Option<String> {
        self.core_of(&self.active_endpoint_id)?;
        Some(spaces::group_of(&self.endpoints, (&self.active_endpoint_id, workspace)).unwrap_or_default())
    }

    /// Gives a part its name that was away when the others got it, or that a program without marks
    /// named anew. Only machines that can be reached say such a name.
    pub(super) fn keep_names_equal(&mut self) {
        if self.endpoints.len() < 2 {
            return;
        }
        let look = self.look_at_reachable();
        let writes = apollo_layout::late_names(&look.sources(), look.now_ms());
        for part in by_machine(&look, writes) {
            // One that can't be written keeps none of the others from it.
            self.write_marks(&look, vec![part], true, Then::Nothing);
        }
    }
}

/// The two that the person chose come first. All others, and the second one, get the mark only while
/// those before are still in that group: somebody can take one out again in between.
fn join_steps(
    look: &layout_writes::Look,
    one: &Home,
    other: &Home,
    writes: Vec<(usize, Intent)>,
) -> Vec<(ClientEndpointId, Vec<Intent>, layout_writes::Groups)> {
    let chosen = [one, other].map(|(machine, workspace)| (look.at(machine), workspace.as_str()));
    let place = |(at, intent): &(usize, Intent)| match intent {
        Intent::Group { workspace, .. } => chosen.iter().position(|one| *one == (Some(*at), workspace.as_str())),
        _ => None,
    };
    let mut writes = writes;
    writes.sort_by_key(|write| place(write).unwrap_or(chosen.len()));
    let (mut steps, mut checks) = (Vec::new(), Vec::new());
    // Nothing is written yet when the second one is somewhere else already.
    if let Some(at) = look.at(&other.0) {
        steps.push((other.0.clone(), Vec::new(), [(other.1.clone(), look.group_of(at, &other.1))].into()));
    }
    for write in writes {
        let is_chosen = place(&write).is_some();
        let (at, Intent::Group { workspace, group }) = &write else { continue };
        let machine = look.machine(*at).clone();
        steps.extend(checks.iter().cloned());
        steps.push((machine.clone(), vec![write.1.clone()], [(workspace.clone(), look.group_of(*at, workspace))].into()));
        if is_chosen {
            let joined = group.as_ref().map(|group| group.id.clone());
            checks.push((machine, Vec::new(), [(workspace.clone(), joined)].into()));
        }
    }
    steps
}

/// What goes into the layout of one machine is one write.
fn by_machine(look: &layout_writes::Look, writes: Vec<(usize, Intent)>) -> Vec<(ClientEndpointId, Vec<Intent>)> {
    let mut parts = BTreeMap::<usize, Vec<Intent>>::new();
    for (at, intent) in writes {
        parts.entry(at).or_default().push(intent);
    }
    parts.into_iter().map(|(at, intents)| (look.machine(at).clone(), intents)).collect()
}
