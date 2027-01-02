//! The tabs of the workspace in front. One with parts on several machines has those of all of them:
//! this computer first, then the machines as `machine.list` has them.

use super::tab_look::TabTitles;
use super::*;
use crate::protocol::ClientShellTab;
use std::sync::Arc;

/// A pane or a tab of a machine.
type Place = (usize, String);

/// A tab that another machine keeps.
pub(super) struct FarTab {
    pub(super) endpoint: usize,
    pub(super) tab: ClientShellTab,
}

#[derive(Default)]
pub(super) struct TabBar {
    pub(super) before: Vec<FarTab>,
    pub(super) after: Vec<FarTab>,
    /// Those of the machine in front with nothing to see: their programs stand in other tabs.
    pub(super) hidden: HashSet<String>,
    /// What stands at the left of a tab with a program on another machine: nothing but its sign, or
    /// that the line there is lost.
    signs: HashMap<(usize, String), &'static str>,
    /// Since longer than a blink nothing in them can be reached.
    away: HashSet<(usize, String)>,
    titles: HashMap<usize, Arc<TabTitles>>,
    /// The program of another machine that has the focus in a tab: its kind, and its name when all
    /// in that tab run elsewhere, as its own machine can't say that.
    names: HashMap<(usize, String), (Option<String>, Option<String>)>,
}

/// The programs that one sees on another machine's tab: where each runs, and where it is seen.
fn shown_by_endpoint(endpoints: &[ClientShellEndpoint]) -> Vec<(Place, Place)> {
    let (sources, places) = spaces::sources(endpoints);
    let place = |(at, pane): (usize, String)| (places[at], pane);
    let shown = apollo_layout::shown_panes(&sources).into_iter();
    shown.map(|(real, seen)| (place(real), place(seen))).collect()
}

/// The tabs with nothing to see, as all their programs stand in tabs of other machines.
pub(super) fn empty_tabs(endpoints: &[ClientShellEndpoint]) -> HashSet<(usize, String)> {
    let shown = shown_by_endpoint(endpoints);
    let mut empty = HashSet::new();
    for (at, endpoint) in endpoints.iter().enumerate() {
        let shared = endpoint.facts.as_deref().and_then(|facts| facts.shared.as_ref());
        let Some(shared) = shared.filter(|_| !shown.is_empty()) else { continue };
        for tab in shared.layout.workspaces.iter().flat_map(|space| &space.tabs) {
            if machines_of(&shown, (at, &tab.id), Some(&shared.layout)).is_some_and(|all| all.is_empty()) {
                empty.insert((at, tab.id.clone()));
            }
        }
    }
    empty
}

/// Where one sees a program of this tab, when it has nothing to see itself.
pub(super) fn seen_instead(endpoints: &[ClientShellEndpoint], at: usize, tab: &str) -> Option<(usize, String)> {
    if !empty_tabs(endpoints).contains(&(at, tab.to_owned())) {
        return None;
    }
    let layout = &endpoints[at].facts.as_deref()?.shared.as_ref()?.layout;
    let tab = layout.workspaces.iter().flat_map(|space| &space.tabs).find(|one| one.id == tab)?;
    let shown = shown_by_endpoint(endpoints).into_iter();
    let mut of_it = shown.filter(|((one, pane), _)| *one == at && tab.panes.contains_key(pane));
    of_it.next().map(|(_, seen)| seen)
}

/// Which programs one sees in a tab, by their machines.
fn machines_of(
    shown: &[(Place, Place)],
    (endpoint, tab): (usize, &str),
    layout: Option<&apollo_layout::Layout>,
) -> Option<Vec<usize>> {
    let tabs = layout?.workspaces.iter().flat_map(|space| &space.tabs);
    let tab = tabs.into_iter().find(|one| one.id == tab)?;
    let machines = tab.panes.iter().filter_map(|(id, pane)| {
        let here = (endpoint, id.clone());
        match pane.terminal {
            Some(_) => shown.iter().all(|(real, _)| *real != here).then_some(endpoint),
            None => shown.iter().find(|(_, seen)| *seen == here).map(|((runs, _), _)| *runs),
        }
    });
    Some(machines.collect())
}

/// The name and the kind of the program with the focus in a tab, if it runs on another machine.
fn name_of_far(
    endpoints: &[ClientShellEndpoint],
    shown: &[(Place, Place)],
    (endpoint, tab): (usize, &str),
    layout: Option<&apollo_layout::Layout>,
) -> Option<(Option<String>, Option<String>)> {
    let mut tabs = layout?.workspaces.iter().flat_map(|space| &space.tabs);
    let tab = tabs.find(|one| one.id == tab)?;
    let all_far = tab.panes.values().all(|pane| pane.terminal.is_none());
    let focused = endpoints[endpoint].facts.as_deref().and_then(|facts| facts.tab_focus.get(&tab.id));
    let first = focused.cloned().or_else(|| Some((*tab.layout.panes().first()?).to_owned()))?;
    let ((at, pane), _) = shown.iter().find(|(_, seen)| *seen == (endpoint, first.clone()))?;
    let there = &endpoints[*at];
    let snapshot = there.snapshot.as_deref()?;
    if let Some(agent) = snapshot.agents.iter().find(|agent| agent.pane_id == *pane) {
        let name = tree::short_name(there.facts.as_deref(), agent).to_owned();
        return Some((all_far.then_some(name), agent.agent.clone()));
    }
    let pane = snapshot.panes.iter().find(|one| one.pane_id == *pane)?;
    Some((all_far.then(|| tree::terminal_name(there, pane)), None))
}

impl TabBar {
    /// For the workspace `front` of the machine at `active`.
    pub(super) fn of(
        endpoints: &[ClientShellEndpoint],
        spaces: &spaces::Spaces,
        (active, front): (usize, &str),
        now: std::time::Instant,
    ) -> Self {
        let mut bar = Self::default();
        if endpoints.len() < 2 {
            return bar;
        }
        let shown = shown_by_endpoint(endpoints);
        let alone = [spaces::Part { endpoint: active, workspace: front.to_owned() }];
        let parts = spaces.of_part(active, front).map_or(&alone[..], |space| &space.parts);
        let mut is_after = false;
        for part in parts {
            let at = part.endpoint;
            let of = &endpoints[at];
            let Some(snapshot) = of.snapshot.as_deref() else { continue };
            let is_front = at == active && part.workspace == front;
            is_after |= is_front;
            let facts = of.facts.as_deref();
            let layout = facts.and_then(|facts| facts.shared.as_ref()).map(|shared| &*shared.layout);
            for tab in snapshot.tabs.iter().filter(|tab| tab.workspace_id == part.workspace) {
                let key = (at, tab.tab_id.clone());
                // An engine whose document is not here yet has only programs of its own.
                let machines = machines_of(&shown, (at, &tab.tab_id), layout);
                let machines = machines.unwrap_or_else(|| vec![at]);
                if machines.is_empty() && is_front {
                    bar.hidden.insert(tab.tab_id.clone());
                }
                let far = || machines.iter().map(|at| &endpoints[*at]).filter(|e| !e.endpoint_id.is_local());
                if far().next().is_some() {
                    let lost = far().find(|e| e.reach() != ClientEndpointStatus::Online);
                    let sign = lost.map_or("", |e| mark::lost_sign(e.reach()));
                    bar.signs.insert(key.clone(), sign);
                }
                if let Some(name) = name_of_far(endpoints, &shown, (at, &tab.tab_id), layout) {
                    bar.names.insert(key.clone(), name);
                }
                let is_away = |at: &usize| spaces::away(&endpoints[*at], now).is_some();
                if !machines.is_empty() && machines.iter().all(is_away) {
                    bar.away.insert(key);
                }
                if is_front || machines.is_empty() {
                    continue;
                }
                // Which one is in front there says nothing here.
                let tab = ClientShellTab { focused: false, zoomed: false, ..tab.clone() };
                let into = if is_after { &mut bar.after } else { &mut bar.before };
                into.push(FarTab { endpoint: at, tab });
                let titles = || Arc::new(TabTitles::project(snapshot, facts));
                bar.titles.entry(at).or_insert_with(titles);
            }
        }
        for ((at, tab), (name, kind)) in &bar.names {
            if let Some(titles) = bar.titles.get_mut(at) {
                Arc::make_mut(titles).name_far(tab, name.as_deref(), kind.as_deref());
            }
        }
        bar
    }

    /// Without one, all in this tab runs on this computer.
    pub(super) fn sign(&self, endpoint: usize, tab: &str) -> Option<&'static str> {
        self.signs.get(&(endpoint, tab.to_owned())).copied()
    }

    pub(super) fn is_away(&self, endpoint: usize, tab: &str) -> bool {
        self.away.contains(&(endpoint, tab.to_owned()))
    }

    pub(super) fn titles(&self, endpoint: usize) -> Option<&TabTitles> {
        self.titles.get(&endpoint).map(|titles| &**titles)
    }
}

impl ClientShellState {
    fn active_index(&self) -> usize {
        let mut all = self.endpoints.iter();
        all.position(|e| e.endpoint_id == self.active_endpoint_id).unwrap_or(0)
    }

    pub(super) fn project_tab_bar(&mut self, now: std::time::Instant) {
        let front = self.snapshot.as_deref().and_then(|s| s.focused_workspace_id.clone());
        self.tab_bar = match front {
            Some(front) => {
                TabBar::of(&self.endpoints, &self.tree.spaces, (self.active_index(), &front), now)
            }
            None => TabBar::default(),
        };
        let at = self.active_index();
        if let Some(titles) = self.config.tab_look.titles.as_mut() {
            for ((_, tab), (name, kind)) in self.tab_bar.names.iter().filter(|((of, _), _)| *of == at) {
                Arc::make_mut(titles).name_far(tab, name.as_deref(), kind.as_deref());
            }
        }
    }

    /// All tabs of the bar in their order, and the place of the one in front.
    pub(super) fn bar_targets(&self) -> (Vec<(ClientEndpointId, String)>, Option<usize>) {
        let far = |tab: &FarTab| {
            (self.endpoints[tab.endpoint].endpoint_id.clone(), tab.tab.tab_id.clone())
        };
        let mut all: Vec<_> = self.tab_bar.before.iter().map(far).collect();
        let mut front = None;
        if let Some(snapshot) = self.snapshot.as_deref() {
            let workspace = snapshot.focused_workspace_id.as_deref();
            for tab in &snapshot.tabs {
                let is_shown = Some(tab.workspace_id.as_str()) == workspace
                    && !self.tab_bar.hidden.contains(&tab.tab_id);
                if !is_shown {
                    continue;
                }
                if Some(&tab.tab_id) == snapshot.focused_tab_id.as_ref() {
                    front = Some(all.len());
                }
                all.push((self.active_endpoint_id.clone(), tab.tab_id.clone()));
            }
        }
        all.extend(self.tab_bar.after.iter().map(far));
        (all, front)
    }

    /// Where a key for a tab leads in a bar with tabs of several machines.
    pub(super) fn bar_target(&self, action: crate::input::KeybindAction) -> Option<(ClientEndpointId, String)> {
        use crate::input::KeybindAction;
        let (all, front) = self.bar_targets();
        let count = all.len();
        let at = match action {
            KeybindAction::SwitchTab(at) => at,
            KeybindAction::NextTab => front.map_or(0, |front| (front + 1) % count.max(1)),
            KeybindAction::PreviousTab => front.map_or(0, |front| (front + count.max(1) - 1) % count.max(1)),
            _ => return None,
        };
        all.into_iter().nth(at)
    }

    /// Whether the workspace in front has tabs on other machines.
    pub(super) fn has_far_tabs(&self) -> bool {
        !self.tab_bar.before.is_empty() || !self.tab_bar.after.is_empty()
    }

    pub(super) fn focus_far_tab(
        &mut self,
        (endpoint, tab): (ClientEndpointId, String),
        outcome: &mut ClientShellInput,
    ) {
        let target = ClientEndpointFocusTarget::Tab(tab);
        self.focus_or_activate(endpoint, target, outcome);
        outcome.repaint = true;
    }
}
