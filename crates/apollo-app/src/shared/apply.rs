//! Document to `AppState`, as a difference.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use ratatui::layout::Direction;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, Notify};

use super::capture::detached_cwd;
use super::events::{difference, LayoutEvent};
use super::layout::{pane_number, program, tab_number, Layout, Space, Split, Tab, Tree};
use super::unseen;
use crate::app::state::{AppState, DetachedTerminalState, Mode, PaneKind, PluginPaneRecord};
use crate::events::AppEvent;
use crate::layout::{Node, PaneId, TileLayout};
use crate::pane::PaneState;
use crate::render_signal::RenderSignal;
use crate::terminal::{TerminalId, TerminalState};
use crate::workspace::{
    fallback_label_from_cwd, public_pane_id_for_number, public_tab_id_for_number, Workspace,
    WorktreeSpaceMembership,
};

/// What every new tab needs to reach its process.
#[derive(Clone)]
pub(crate) struct Channels {
    pub events: mpsc::Sender<AppEvent>,
    pub render_notify: Arc<Notify>,
    pub render_dirty: Arc<RenderSignal>,
}

/// What the caller has to do after the state took over a layout. Nothing was
/// started or killed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Applied {
    /// Terminals that are new here, each with the pane it belongs to.
    pub added: Vec<(TerminalId, PaneId)>,
    /// Terminals that no pane shows any more: drop their runtimes.
    pub ended: Vec<TerminalId>,
    pub events: Vec<LayoutEvent>,
}

/// The panes that a state has.
#[derive(Clone, Default)]
pub(crate) struct Known {
    by_terminal: HashMap<TerminalId, PaneId>,
    by_name: HashMap<String, (PaneId, TerminalId)>,
    views: HashMap<PaneId, PaneState>,
}

impl Known {
    pub(super) fn of(state: &AppState, hidden: &HashSet<PaneId>) -> Self {
        let mut known = Self::default();
        for workspace in &state.workspaces {
            for tab in &workspace.tabs {
                for (pane_id, pane) in tab.panes.iter().map(|(id, pane)| (*id, pane.clone())) {
                    known
                        .by_terminal
                        .insert(pane.attached_terminal_id.clone(), pane_id);
                    let number = workspace.public_pane_numbers.get(&pane_id);
                    if let Some(number) = number.filter(|_| !hidden.contains(&pane_id)) {
                        known.by_name.insert(
                            public_pane_id_for_number(&workspace.id, *number),
                            (pane_id, pane.attached_terminal_id.clone()),
                        );
                    }
                    known.views.insert(pane_id, pane);
                }
            }
        }
        for detached in &state.detached_terminals {
            let mut pane = PaneState::new(detached.terminal_id.clone());
            pane.seen = detached.seen;
            known
                .by_terminal
                .insert(detached.terminal_id.clone(), detached.pane_id);
            known.views.insert(detached.pane_id, pane);
        }
        known
    }

    /// Adds what is not known yet.
    pub(super) fn add(&mut self, other: Self) {
        for (terminal, pane) in other.by_terminal {
            self.by_terminal.entry(terminal).or_insert(pane);
        }
        for (name, pane) in other.by_name {
            self.by_name.entry(name).or_insert(pane);
        }
        self.add_views(other.views);
    }

    fn add_views(&mut self, views: HashMap<PaneId, PaneState>) {
        for (pane, view) in views {
            self.views.entry(pane).or_insert(view);
        }
    }
}

/// Bring `layout` into the state. What stays keeps its `PaneId`, its
/// `TerminalState` and this window's view of it. `base` is the layout that the
/// state had, or `None` at the start. The panes in `hidden` belong to this
/// window alone and stay while their tab does. During a change, the panes are those that were
/// there `before` it: the state may have what an earlier try did, and nobody wrote that.
pub(crate) fn apply(
    state: &mut AppState,
    base: Option<&Layout>,
    layout: &Layout,
    hidden: &HashSet<PaneId>,
    before: Option<&Known>,
    channels: &Channels,
) -> Applied {
    let (base, layout) = (base.map(unseen::seen), unseen::seen(layout));
    let (base, layout) = (base.as_ref(), &layout);
    crate::workspace::reserve_workspace_number(layout.next_ws);
    let named = layout.terminals();
    let mut known = Known::of(state, hidden);
    let old_terminals: Vec<TerminalId> = known.by_terminal.keys().cloned().collect();
    let old_panes: Vec<PaneId> = known.views.keys().copied().collect();
    if let Some(before) = before {
        let views = std::mem::replace(&mut known, before.clone()).views;
        known.add_views(views);
    }
    let mut applied = Applied::default();
    // What was only listed under its starter is a pane from now on.
    let children = std::mem::take(&mut state.children);
    for child in children {
        if named.contains(child.terminal_id.as_str()) {
            if !known.views.contains_key(&child.pane_id) {
                state.terminals.remove(&child.terminal_id);
            }
            known.by_terminal.insert(child.terminal_id, child.pane_id);
        } else {
            state.children.push(child);
        }
    }

    // The same terminal is the same pane, also under a new id. A pane whose
    // terminal was replaced is found by its id.
    let mut ids: HashMap<&str, PaneId> = HashMap::new();
    for (_, _, name, pane) in layout.panes() {
        let same = known
            .by_terminal
            .get(program(pane))
            .copied()
            .or_else(|| {
                let (pane_id, terminal) = known.by_name.get(name)?;
                (!named.contains(terminal.as_str())).then_some(*pane_id)
            });
        let pane_id = same.unwrap_or_else(PaneId::alloc);
        if same.is_none() {
            state.remove_alias_shadowed_by_new_pane(pane_id);
        }
        ids.insert(name, pane_id);
    }

    // Terminals and their metadata.
    let base_cwds: HashMap<&str, String> = base.map(cwds).unwrap_or_default();
    let base_argv: HashMap<&str, &Option<Vec<String>>> = base
        .into_iter()
        .flat_map(|base| {
            let panes = base.panes().map(|(_, _, _, pane)| (program(pane), &pane.argv));
            let detached = base.detached.iter();
            panes.chain(detached.map(|entry| (entry.terminal.as_str(), &entry.argv)))
        })
        .collect();
    let mut update = |state: &mut AppState,
                      terminal: &str,
                      pane_id: PaneId,
                      label: &Option<String>,
                      cwd: String,
                      argv: &Option<Vec<String>>| {
        let id = TerminalId::from(terminal);
        if !state.terminals.contains_key(&id) {
            let new = TerminalState::new(id.clone(), PathBuf::from(&cwd));
            state.terminals.insert(id.clone(), new);
            if !id.is_showing() {
                applied.added.push((id.clone(), pane_id));
            }
        }
        let Some(entry) = state.terminals.get_mut(&id) else {
            return;
        };
        entry.manual_label.clone_from(label);
        // These follow the document only where the document changed: this
        // process may know something newer that isn't written yet.
        if base_cwds.get(terminal) != Some(&cwd) {
            entry.cwd = PathBuf::from(cwd);
        }
        if base_argv.get(terminal) != Some(&argv) {
            entry.launch_argv.clone_from(argv);
        }
    };
    for (space, _, name, pane) in layout.panes() {
        update(
            state,
            program(pane),
            ids[name],
            &pane.label,
            space.pane_cwd(pane).to_owned(),
            &pane.argv,
        );
    }
    let mut detached_terminals = Vec::new();
    for entry in &layout.detached {
        let pane_id = known
            .by_terminal
            .get(entry.terminal.as_str())
            .copied()
            .unwrap_or_else(PaneId::alloc);
        update(
            state,
            &entry.terminal,
            pane_id,
            &entry.label,
            detached_cwd(layout, entry),
            &entry.argv,
        );
        detached_terminals.push(DetachedTerminalState {
            terminal_id: TerminalId::from(entry.terminal.as_str()),
            pane_id,
            origin_public_pane_id: entry.pane.clone(),
            origin_public_pane_id_aliases: layout
                .moved
                .keys()
                .filter(|old| {
                    entry.pane.as_ref() != Some(*old)
                        && Some(layout.resolve(old)) == entry.pane.as_deref()
                })
                .cloned()
                .collect(),
            origin_workspace_id: entry.workspace.clone(),
            origin_tab_label: entry.tab_name.clone(),
            seen: known.views.get(&pane_id).is_none_or(|pane| pane.seen),
            detached_at_unix_ms: entry.since_ms,
            was: PaneKind {
                right_click_passthrough: entry.right_click == "pane",
                plugin: entry.plugin.as_ref().map(plugin_record),
            },
        });
    }

    // Workspaces, tabs and split trees.
    let order: Vec<String> = state.workspaces.iter().map(|ws| ws.id.clone()).collect();
    let (active, selected) = (state.active, state.selected);
    let mut old_workspaces: HashMap<String, Workspace> = std::mem::take(&mut state.workspaces)
        .into_iter()
        .map(|workspace| (workspace.id.clone(), workspace))
        .collect();
    for space in &layout.workspaces {
        // What an earlier try of a change made can have the id that somebody else got meanwhile.
        // It is another workspace, of which nothing may stay: not even what git said about it.
        let there = base.and_then(|base| base.space(&space.id));
        let mut old = old_workspaces.remove(&space.id).filter(|_| there.is_some());
        if let (Some(old), Some(there)) = (&mut old, there) {
            let is_there = |tab: &crate::workspace::Tab| {
                let id = crate::workspace::public_tab_id_for_number(&there.id, tab.number);
                there.tabs.iter().any(|tab| tab.id == id)
            };
            old.tabs.retain(is_there);
        }
        state
            .workspaces
            .push(build_space(old, space, &ids, hidden, &mut known, channels));
    }
    state.detached_terminals = detached_terminals;

    // This window's place, by ids.
    let place = |state: &AppState, at: usize| -> Option<usize> {
        let id = successor(&order, at, false, |id| layout.space(id).is_some())?;
        state.workspaces.iter().position(|ws| ws.id == id)
    };
    if state.workspaces.is_empty() {
        state.active = None;
        state.selected = 0;
        state.mode = Mode::Navigate;
    } else {
        let next = active.and_then(|at| place(state, at)).unwrap_or(0);
        state.selected = place(state, selected)
            .filter(|_| active.is_some())
            .unwrap_or(next);
        if active.is_none() {
            state.mode = Mode::Terminal;
        }
        state.active = Some(next);
    }

    // What pointed to panes that went.
    let live: HashSet<PaneId> = state
        .workspaces
        .iter()
        .flat_map(|workspace| workspace.public_pane_numbers.keys().copied())
        .collect();
    state.clear_removed_pane_references(
        old_panes
            .iter()
            .copied()
            .filter(|pane_id| !live.contains(pane_id)),
    );
    state.public_pane_id_aliases = layout
        .moved
        .keys()
        .filter_map(|old| Some((old.clone(), *ids.get(layout.resolve(old))?)))
        .collect();
    state.plugin_panes.retain(|pane, _| hidden.contains(pane));
    for (_, _, name, pane) in layout.panes() {
        if let Some(plugin) = &pane.plugin {
            state.plugin_panes.insert(ids[name], plugin_record(plugin));
        }
    }
    follow_moved_panes(state);

    let kept = state.terminal_runtime_shutdowns.len();
    state.remove_unattached_terminal_ids(old_terminals);
    applied.ended = state.terminal_runtime_shutdowns.split_off(kept);
    applied.ended.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    applied.events = base
        .map(|base| difference(base, layout))
        .unwrap_or_default();
    applied
}

fn plugin_record(plugin: &super::layout::Plugin) -> PluginPaneRecord {
    PluginPaneRecord {
        plugin_id: plugin.plugin_id.clone(),
        entrypoint: plugin.entrypoint.clone(),
    }
}

/// The folder of every terminal in a layout.
fn cwds(layout: &Layout) -> HashMap<&str, String> {
    layout
        .panes()
        .map(|(space, _, _, pane)| (program(pane), space.pane_cwd(pane).to_owned()))
        .chain(
            layout
                .detached
                .iter()
                .map(|entry| (entry.terminal.as_str(), detached_cwd(layout, entry))),
        )
        .collect()
}

/// References that name a pane with its workspace follow the pane.
fn follow_moved_panes(state: &mut AppState) {
    let mut homes = HashMap::new();
    for workspace in &state.workspaces {
        for pane in workspace.public_pane_numbers.keys() {
            homes.insert(*pane, workspace.id.clone());
        }
    }
    let follow = |workspace: &mut String, pane: &PaneId| {
        if let Some(home) = homes.get(pane) {
            workspace.clone_from(home);
        }
    };
    if let Some(focus) = &mut state.previous_pane_focus {
        follow(&mut focus.workspace_id, &focus.pane_id);
    }
    if let Some(target) = state.toast.as_mut().and_then(|toast| toast.target.as_mut()) {
        follow(&mut target.workspace_id, &target.pane_id);
    }
    for notification in state.pending_agent_notifications.values_mut() {
        follow(&mut notification.workspace_id, &notification.pane_id);
    }
}

/// Who is active when entries went, one after the other, by today's rules:
/// the entry before a closed tab (`to_previous`), the one after a closed
/// workspace.
fn successor<T: Clone>(
    old: &[T],
    active: usize,
    to_previous: bool,
    stays: impl Fn(&T) -> bool,
) -> Option<T> {
    let mut left = old.to_vec();
    let mut active = active;
    while let Some(gone) = left.iter().position(|entry| !stays(entry)) {
        left.remove(gone);
        if left.is_empty() {
            return None;
        }
        if active >= left.len() {
            active = left.len() - 1;
        } else if (gone < active || (to_previous && gone == active)) && active > 0 {
            active -= 1;
        }
    }
    left.get(active).cloned()
}

fn build_space(
    old: Option<Workspace>,
    space: &Space,
    ids: &HashMap<&str, PaneId>,
    hidden: &HashSet<PaneId>,
    known: &mut Known,
    channels: &Channels,
) -> Workspace {
    let cwd = PathBuf::from(&space.cwd);
    let mut workspace = old.unwrap_or_else(|| Workspace {
        id: space.id.clone(),
        custom_name: None,
        identity_cwd: cwd.clone(),
        cached_identity_cwd: cwd.clone(),
        // Git is read later, outside this path: it may block.
        cached_auto_label: fallback_label_from_cwd(&cwd),
        cached_git_status_key: cwd.clone(),
        cached_git_branch: None,
        cached_git_ahead_behind: None,
        cached_git_space: None,
        worktree_space: None,
        metadata_tokens: crate::metadata_tokens::MetadataTokens::default(),
        metadata_token_sequences: HashMap::new(),
        public_pane_numbers: HashMap::new(),
        next_public_pane_number: 1,
        next_public_tab_number: 1,
        tabs: Vec::new(),
        active_tab: 0,
        #[cfg(test)]
        test_runtimes: HashMap::new(),
    });
    workspace.custom_name.clone_from(&space.name);
    workspace.identity_cwd = cwd;
    workspace.worktree_space = space.worktree.as_ref().map(|entry| WorktreeSpaceMembership {
        key: entry.key.clone(),
        label: entry.label.clone(),
        repo_root: PathBuf::from(&entry.repo_root),
        checkout_path: PathBuf::from(&entry.checkout_path),
        is_linked_worktree: entry.is_linked_worktree,
    });
    workspace.next_public_tab_number = space.next_tab;
    workspace.next_public_pane_number = space.next_pane;

    let old_numbers = std::mem::take(&mut workspace.public_pane_numbers);
    let mut old_tabs = std::mem::take(&mut workspace.tabs);
    let order: Vec<usize> = old_tabs.iter().map(|tab| tab.number).collect();
    for entry in &space.tabs {
        let number = tab_number(&space.id, &entry.id).unwrap_or(workspace.next_public_tab_number);
        let old = old_tabs
            .iter()
            .position(|tab| tab.number == number)
            .map(|at| old_tabs.swap_remove(at));
        let tab = build_tab(old, number, entry, ids, hidden, known, channels);
        for name in entry.panes.keys() {
            if let Some(number) = pane_number(&space.id, name) {
                workspace
                    .public_pane_numbers
                    .insert(ids[name.as_str()], number);
            }
        }
        workspace.tabs.push(tab);
    }
    // Hidden panes keep their number unless somebody else has it now.
    for tab in &workspace.tabs {
        for pane in tab.panes.keys().filter(|pane| hidden.contains(pane)) {
            let taken = |number: &usize| {
                workspace
                    .public_pane_numbers
                    .values()
                    .any(|taken| taken == number)
            };
            let number = old_numbers
                .get(pane)
                .copied()
                .filter(|number| !taken(number))
                .unwrap_or(workspace.next_public_pane_number);
            workspace.public_pane_numbers.insert(*pane, number);
            workspace.next_public_pane_number = workspace.next_public_pane_number.max(number + 1);
        }
    }
    workspace.active_tab = successor(&order, workspace.active_tab, true, |number| {
        workspace.tabs.iter().any(|tab| tab.number == *number)
    })
    .and_then(|number| workspace.tabs.iter().position(|tab| tab.number == number))
    .unwrap_or(0);
    workspace
}

fn build_tab(
    old: Option<crate::workspace::Tab>,
    number: usize,
    entry: &Tab,
    ids: &HashMap<&str, PaneId>,
    hidden: &HashSet<PaneId>,
    known: &mut Known,
    channels: &Channels,
) -> crate::workspace::Tab {
    let root = ids[entry.root.as_str()];
    let mut tab = old.unwrap_or_else(|| crate::workspace::Tab {
        custom_name: None,
        number,
        root_pane: root,
        layout: TileLayout::from_saved(Node::Pane(root), root),
        panes: HashMap::new(),
        #[cfg(test)]
        runtimes: HashMap::new(),
        zoomed: false,
        events: channels.events.clone(),
        render_notify: channels.render_notify.clone(),
        render_dirty: channels.render_dirty.clone(),
    });
    // One that a client made up is no name that a person gave: core knows a better one.
    tab.custom_name = entry.name.clone().filter(|_| !entry.automatic);
    tab.root_pane = root;

    let before = tab.layout.pane_ids();
    let own: Vec<PaneId> = before
        .iter()
        .copied()
        .filter(|pane| hidden.contains(pane))
        .collect();
    let here: HashSet<PaneId> = entry
        .panes
        .keys()
        .map(|name| ids[name.as_str()])
        .chain(own.iter().copied())
        .collect();
    // Close what went as a person would, so the focus goes where it goes then.
    for pane in before.iter().filter(|pane| !here.contains(pane)) {
        if tab.layout.focused() == *pane {
            tab.zoomed = false;
        }
        tab.layout.close_pane(*pane);
    }
    let mut tree = TileLayout::from_saved(node(&entry.layout, ids), root);
    for pane in &own {
        // A hidden pane stays beside the pane it was opened from.
        let at = before.iter().position(|other| other == pane).unwrap_or(0);
        let present = tree.pane_ids();
        let beside = before[..at]
            .iter()
            .rev()
            .copied()
            .find(|other| present.contains(other))
            .unwrap_or(root);
        tree.insert_pane_near(beside, *pane, Direction::Horizontal, 0.5, false);
    }
    tab.layout.replace_tree(tree.into_root(), root);
    tab.zoomed &= tab.layout.pane_count() > 1;

    tab.panes.clear();
    for (name, pane) in &entry.panes {
        let pane_id = ids[name.as_str()];
        let mut view = known
            .views
            .remove(&pane_id)
            .unwrap_or_else(|| PaneState::new(TerminalId::from(program(pane))));
        view.attached_terminal_id = TerminalId::from(program(pane));
        view.right_click_passthrough = pane.right_click == "pane";
        tab.panes.insert(pane_id, view);
    }
    for pane in own {
        if let Some(view) = known.views.remove(&pane) {
            tab.panes.insert(pane, view);
        }
    }
    tab
}

fn node(tree: &Tree, ids: &HashMap<&str, PaneId>) -> Node {
    match tree {
        Tree::Pane { pane, .. } => Node::Pane(ids[pane.as_str()]),
        Tree::Split {
            split,
            ratio,
            first,
            second,
            ..
        } => Node::Split {
            direction: match split {
                Split::Right => Direction::Horizontal,
                Split::Down => Direction::Vertical,
            },
            ratio: *ratio,
            first: Box::new(node(first, ids)),
            second: Box::new(node(second, ids)),
        },
    }
}

/// The pane that shows a terminal, also a detached agent's.
pub(crate) fn pane_of_terminal(state: &AppState, terminal: &TerminalId) -> Option<PaneId> {
    state
        .workspaces
        .iter()
        .flat_map(|workspace| &workspace.tabs)
        .flat_map(|tab| &tab.panes)
        .find(|(_, pane)| pane.attached_terminal_id == *terminal)
        .map(|(pane_id, _)| *pane_id)
        .or_else(|| {
            state
                .detached_terminals
                .iter()
                .find(|detached| detached.terminal_id == *terminal)
                .map(|detached| detached.pane_id)
        })
}

/// This window's place in the layout, by ids. It goes into a file of the
/// window, never into the document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct View {
    #[serde(default)]
    pub workspace: Option<String>,
    /// The active tab of each workspace.
    #[serde(default)]
    pub tabs: Vec<String>,
    /// The focused pane of each tab.
    #[serde(default)]
    pub panes: Vec<String>,
    /// The tabs that show only their focused pane.
    #[serde(default)]
    pub zoomed: Vec<String>,
}

pub(crate) fn view(state: &AppState) -> View {
    let mut view = View {
        workspace: state
            .active
            .and_then(|at| state.workspaces.get(at))
            .map(|workspace| workspace.id.clone()),
        ..View::default()
    };
    for workspace in &state.workspaces {
        for (at, tab) in workspace.tabs.iter().enumerate() {
            let id = public_tab_id_for_number(&workspace.id, tab.number);
            if let Some(number) = workspace.public_pane_number(tab.layout.focused()) {
                view.panes
                    .push(public_pane_id_for_number(&workspace.id, number));
            }
            if at == workspace.active_tab {
                view.tabs.push(id.clone());
            }
            if tab.zoomed {
                view.zoomed.push(id);
            }
        }
    }
    view
}

pub(crate) fn has_pane(state: &AppState, id: &str) -> bool {
    state.workspaces.iter().any(|workspace| {
        let mut numbers = workspace.public_pane_numbers.values();
        numbers.any(|number| public_pane_id_for_number(&workspace.id, *number) == id)
    })
}

/// Go back to a place. What no longer exists is left as it is.
pub(crate) fn restore_view(state: &mut AppState, view: &View) {
    for workspace in &mut state.workspaces {
        let names: HashMap<String, PaneId> = workspace
            .public_pane_numbers
            .iter()
            .map(|(pane, number)| (public_pane_id_for_number(&workspace.id, *number), *pane))
            .collect();
        for (at, tab) in workspace.tabs.iter_mut().enumerate() {
            let id = public_tab_id_for_number(&workspace.id, tab.number);
            for pane in view.panes.iter().filter_map(|name| names.get(name)) {
                tab.layout.focus_pane(*pane);
            }
            tab.zoomed = view.zoomed.contains(&id) && tab.layout.pane_count() > 1;
            if view.tabs.contains(&id) {
                workspace.active_tab = at;
            }
        }
    }
    let active = view
        .workspace
        .as_ref()
        .and_then(|id| state.workspaces.iter().position(|ws| ws.id == *id));
    if let Some(at) = active {
        state.active = Some(at);
        state.selected = at;
    }
}
