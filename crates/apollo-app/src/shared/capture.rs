//! `AppState` to document.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use ratatui::layout::Direction;

use apollo_layout::{Group, Intent};

use super::layout::{
    Closing, Detached, Extra, Layout, Pane, Plugin, Space, Split, Spot, Tab, Tree, Worktree,
};
use super::unseen;
use crate::app::state::{AppState, PluginPaneRecord};
use crate::layout::{Node, PaneId};
use crate::terminal::TerminalId;
use crate::workspace::{
    public_pane_id_for_number, public_tab_id_for_number, public_workspace_number, Workspace,
    WorktreeSpaceMembership,
};

/// Write the state as the document that follows `last`, which this state must
/// have applied. What the state doesn't hold comes from `last`: counters,
/// `pending`, `closing` and unknown fields. A terminal that `last` names and
/// the state no longer has goes into `closing`. The panes in `hidden` belong
/// to this window alone and stay out. Panes that only the app can show stay
/// where they were, unless their tab or workspace was closed as a whole. A program
/// that was released goes on without a place.
pub(crate) fn capture(
    state: &AppState,
    last: &Layout,
    hidden: &HashSet<PaneId>,
    now_ms: u64,
) -> Layout {
    let all = last;
    let last = &unseen::seen(all);
    let mut layout = all.clone();
    layout.workspaces = state
        .workspaces
        .iter()
        .filter_map(|workspace| capture_space(state, workspace, last, hidden))
        .collect();
    keep_leaves(last, &mut layout.workspaces);
    layout.detached = state
        .detached_terminals
        .iter()
        .map(|detached| {
            let terminal = detached.terminal_id.as_str();
            let old = last.detached.iter().find(|old| old.terminal == terminal);
            let known = state.terminals.get(&detached.terminal_id);
            let (_, had) = last_pane(last, terminal).unwrap_or_default();
            // An entry without a folder stays so while it means the same.
            let implied = old
                .filter(|old| old.cwd.is_none())
                .map(|old| detached_cwd(last, old));
            Detached {
                terminal: terminal.to_owned(),
                pane: detached.origin_public_pane_id.clone(),
                workspace: detached.origin_workspace_id.clone(),
                tab_name: detached.origin_tab_label.clone(),
                since_ms: detached.detached_at_unix_ms,
                app: had.app,
                label: known.and_then(|terminal| terminal.manual_label.clone()),
                right_click: right_click(&had.right_click, detached.was.right_click_passthrough),
                plugin: plugin(detached.was.plugin.as_ref(), had.plugin.as_ref()),
                cwd: known
                    .map(|terminal| text(&terminal.cwd))
                    .filter(|cwd| implied.as_ref() != Some(cwd)),
                argv: known.and_then(|terminal| terminal.launch_argv.clone()),
                resume: had.resume,
                extra: had.extra,
            }
        })
        .collect();
    unseen::put_back(all, &mut layout, &state.closed_whole);
    if !state.keeps_starts {
        end_starts_in(&state.closed_whole, all, &mut layout);
    }
    let ids = state
        .workspaces
        .iter()
        .filter_map(|workspace| public_workspace_number(&workspace.id));
    layout.next_ws = layout.next_ws.max(ids.max().unwrap_or(0) + 1);

    let gone: Vec<String> = {
        let left = layout.terminals();
        let mut gone: Vec<_> = last
            .terminals()
            .into_iter()
            .filter(|terminal| !left.contains(terminal) && !state.released.contains(*terminal))
            .filter(|terminal| !TerminalId::from(*terminal).is_showing())
            .map(str::to_owned)
            .collect();
        gone.sort();
        gone
    };
    for terminal in gone {
        layout
            .closing
            .entry(terminal)
            .or_insert_with(|| closing(now_ms));
    }
    unseen::without_shown(&mut layout);
    capture_moved(state, all, &mut layout);
    for space in &mut layout.workspaces {
        space.number_panes();
    }
    with_named_marks(last, layout, now_ms)
}

/// A new name of a workspace with a mark is the newest one of all its parts.
fn with_named_marks(last: &Layout, layout: Layout, now_ms: u64) -> Layout {
    let renamed = layout.workspaces.iter().filter_map(|space| {
        let old = last.space(&space.id).filter(|old| old.name != space.name)?;
        let group = old.group()?;
        let named_ms = now_ms.max(group.named_ms + 1);
        Some(Intent::Group {
            workspace: space.id.clone(),
            group: Some(Group { name: space.name.clone(), named_ms, ..group }),
        })
    });
    let renamed: Vec<_> = renamed.collect();
    renamed.iter().fold(layout, |layout, intent| match layout.apply(intent) {
        Ok(done) => done.layout,
        Err(_) => layout,
    })
}

/// What somebody starts in a tab or workspace that was closed as a whole ends as soon as it runs.
fn end_starts_in(closed: &HashSet<String>, last: &Layout, next: &mut Layout) {
    let panes: HashSet<&str> = last
        .panes()
        .filter(|(space, tab, ..)| closed.contains(&space.id) || closed.contains(&tab.id))
        .map(|(_, _, id, _)| id)
        .collect();
    for pending in next.pending.values_mut() {
        pending.closed |= match &pending.to {
            Some(Spot::NewTab { workspace, .. }) => closed.contains(workspace),
            Some(Spot::Beside { pane, .. } | Spot::Again { pane }) => panes.contains(last.resolve(pane)),
            Some(Spot::NewWorkspace { .. }) | None => false,
        };
    }
}

/// A program that this process ends now.
pub(super) fn closing(since_ms: u64) -> Closing {
    Closing {
        since_ms,
        by: crate::engine::writer(),
        extra: Extra::new(),
    }
}

/// The folder that a detached agent without one gets: its workspace's.
pub(super) fn detached_cwd(layout: &Layout, entry: &Detached) -> String {
    entry
        .cwd
        .clone()
        .or_else(|| Some(layout.space(entry.workspace.as_deref()?)?.cwd.clone()))
        .unwrap_or_else(|| "/".into())
}

impl From<&WorktreeSpaceMembership> for Worktree {
    fn from(space: &WorktreeSpaceMembership) -> Self {
        Self {
            key: space.key.clone(),
            label: space.label.clone(),
            repo_root: text(&space.repo_root),
            checkout_path: text(&space.checkout_path),
            is_linked_worktree: space.is_linked_worktree,
            extra: Extra::new(),
        }
    }
}

/// The mark of the part that its first program was started for.
fn started_for(last: &Layout, workspace: &str) -> serde_json::Value {
    let mut starts = last.pending.values().filter(|start| !start.group.is_null());
    let is_in = |pane: &str| pane.split_once(':').is_some_and(|(home, _)| home == workspace);
    starts.find(|start| is_in(&start.pane)).map(|start| start.group.clone()).unwrap_or_default()
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The public ids of the panes of a workspace, without the hidden ones.
fn pane_names(workspace: &Workspace, hidden: &HashSet<PaneId>) -> HashMap<PaneId, String> {
    workspace
        .public_pane_numbers
        .iter()
        .filter(|(pane, _)| !hidden.contains(pane))
        .map(|(pane, number)| (*pane, public_pane_id_for_number(&workspace.id, *number)))
        .collect()
}

fn capture_space(
    state: &AppState,
    workspace: &Workspace,
    last: &Layout,
    hidden: &HashSet<PaneId>,
) -> Option<Space> {
    let old = last.space(&workspace.id);
    let cwd = text(&workspace.identity_cwd);
    let names = pane_names(workspace, hidden);
    let tabs: Vec<Tab> = workspace
        .tabs
        .iter()
        .filter_map(|tab| {
            let id = public_tab_id_for_number(&workspace.id, tab.number);
            let mut layout = tree(tab.layout.root(), &names)?;
            let old = old.and_then(|old| old.tabs.iter().find(|old| old.id == id));
            if let Some(old) = old {
                keep_split_extra(&old.layout, &mut layout);
            }
            let panes = tab
                .panes
                .iter()
                .filter_map(|(pane_id, pane)| {
                    let name = names.get(pane_id)?.clone();
                    let entry = capture_pane(state, *pane_id, pane, &name, (&workspace.id, &cwd), last);
                    Some((name, entry))
                })
                .collect();
            let root = names
                .get(&tab.root_pane)
                .cloned()
                .unwrap_or_else(|| layout.panes()[0].to_owned());
            let name = tab.custom_name.clone();
            let made_up = old.filter(|old| old.automatic && name_is(&name, &None));
            Some(Tab {
                id,
                // A name by a person ends the one that a client gave.
                automatic: made_up.is_some(),
                asked_for: old.and_then(|old| old.asked_for.clone()),
                name: match (made_up, old) {
                    (Some(old), _) => old.name.clone(),
                    (None, Some(old)) => same_name(&old.name, &name),
                    (None, None) => name.clone(),
                },
                root,
                layout,
                panes,
                extra: old.map(|old| old.extra.clone()).unwrap_or_default(),
            })
        })
        .collect();
    if tabs.is_empty() {
        return None;
    }
    Some(Space {
        id: workspace.id.clone(),
        name: old.map_or_else(
            || workspace.custom_name.clone(),
            |old| same_name(&old.name, &workspace.custom_name),
        ),
        asked_for: old.and_then(|old| old.asked_for.clone()),
        group: old.map_or_else(|| started_for(last, &workspace.id), |old| old.group.clone()),
        cwd,
        worktree: workspace.worktree_space.as_ref().map(|space| Worktree {
            extra: old
                .and_then(|old| old.worktree.as_ref())
                .map(|old| old.extra.clone())
                .unwrap_or_default(),
            ..space.into()
        }),
        next_tab: workspace
            .next_public_tab_number
            .max(old.map_or(1, |old| old.next_tab)),
        next_pane: workspace
            .next_public_pane_number
            .max(old.map_or(1, |old| old.next_pane)),
        tabs,
        extra: old.map(|old| old.extra.clone()).unwrap_or_default(),
    })
}

/// An empty name means none, and both clients keep the one that is there.
fn name_is(old: &Option<String>, new: &Option<String>) -> bool {
    old.as_deref().unwrap_or_default() == new.as_deref().unwrap_or_default()
}

fn same_name(old: &Option<String>, new: &Option<String>) -> Option<String> {
    if name_is(old, new) { old } else { new }.clone()
}

/// The pane of a terminal in `last`, and its workspace. For an agent without one it is what that
/// kept of its pane, in no workspace.
fn last_pane<'a>(last: &'a Layout, terminal: &str) -> Option<(Option<&'a Space>, Pane)> {
    let mut panes = last.panes();
    let placed = panes.find(|(_, _, _, pane)| pane.has(terminal));
    if let Some((space, _, _, pane)) = placed {
        return Some((Some(space), pane.clone()));
    }
    let one = last.detached.iter().find(|one| one.terminal == terminal)?;
    let pane = Pane {
        terminal: Some(one.terminal.clone()),
        app: one.app.clone(),
        number: 0,
        label: one.label.clone(),
        right_click: one.right_click.clone(),
        plugin: one.plugin.clone(),
        cwd: Some(detached_cwd(last, one)),
        argv: one.argv.clone(),
        resume: one.resume.clone(),
        extra: one.extra.clone(),
    };
    Some((None, pane))
}

/// Keeps a value that this version doesn't know while it means the same.
fn right_click(old: &str, passes_through: bool) -> String {
    match (old == "pane") == passes_through {
        true => old.to_owned(),
        false if passes_through => "pane".into(),
        false => Pane::default().right_click,
    }
}

fn plugin(record: Option<&PluginPaneRecord>, old: Option<&Plugin>) -> Option<Plugin> {
    let record = record?;
    let old = old.filter(|old| old.plugin_id == record.plugin_id);
    Some(Plugin {
        plugin_id: record.plugin_id.clone(),
        entrypoint: record.entrypoint.clone(),
        extra: old.map(|old| old.extra.clone()).unwrap_or_default(),
    })
}

fn capture_pane(
    state: &AppState,
    pane_id: PaneId,
    pane: &crate::pane::PaneState,
    name: &str,
    (space_id, space_cwd): (&str, &str),
    last: &Layout,
) -> Pane {
    let terminal_id = &pane.attached_terminal_id;
    let known = state.terminals.get(terminal_id);
    // A pane that moved has a new id, but still its terminal.
    let old = last_pane(last, terminal_id.as_str()).or_else(|| {
        let (space, _, _, old) = last.panes().find(|(_, _, id, _)| *id == name)?;
        Some((Some(space), old.clone()))
    });
    let (home, old) = old.unwrap_or_default();
    let mut entry = Pane {
        terminal: Some(terminal_id.to_string()),
        app: old.app,
        number: 0,
        label: old.label,
        right_click: right_click(&old.right_click, pane.right_click_passthrough),
        plugin: plugin(state.plugin_panes.get(&pane_id), old.plugin.as_ref()),
        cwd: old.cwd,
        argv: None,
        resume: old.resume,
        extra: old.extra,
    };
    match home {
        Some(home) => {
            if home.id == space_id {
                entry.number = old.number;
            }
            if entry.cwd.is_none() && home.cwd != space_cwd {
                entry.cwd = Some(home.cwd.clone());
            }
        }
        None => entry.cwd = entry.cwd.filter(|cwd| cwd != space_cwd),
    }
    if let Some(terminal) = known {
        let cwd = text(&terminal.cwd);
        if entry.cwd.as_deref().unwrap_or(space_cwd) != cwd {
            entry.cwd = Some(cwd);
        }
        entry.label = same_name(&entry.label, &terminal.manual_label);
        entry.argv = terminal.launch_argv.clone();
    }
    entry
}

fn tree(node: &Node, names: &HashMap<PaneId, String>) -> Option<Tree> {
    match node {
        Node::Pane(pane) => names.get(pane).cloned().map(Tree::leaf),
        Node::Split {
            direction,
            ratio,
            first,
            second,
        } => match (tree(first, names), tree(second, names)) {
            (Some(first), Some(second)) => Some(Tree::Split {
                split: match direction {
                    Direction::Horizontal => Split::Right,
                    Direction::Vertical => Split::Down,
                },
                ratio: *ratio,
                first: Box::new(first),
                second: Box::new(second),
                extra: Extra::new(),
            }),
            (one, other) => one.or(other),
        },
    }
}

/// Copies what clients wrote on the leaves of panes. Each is found by its program, also in another
/// tab or workspace and under another id; one with a new program is found by its id.
fn keep_leaves(last: &Layout, spaces: &mut [Space]) {
    let mut known: HashMap<&str, &Extra> = HashMap::new();
    for tab in last.workspaces.iter().flat_map(|space| &space.tabs) {
        add_leaves(tab, &tab.layout, &mut known);
    }
    if known.is_empty() {
        return;
    }
    for tab in spaces.iter_mut().flat_map(|space| &mut space.tabs) {
        for (id, pane) in &tab.panes {
            let by_program = pane.terminal.as_deref().and_then(|program| known.get(program));
            let extra = by_program.or_else(|| known.get(id.as_str()));
            if let (Some(extra), Some(leaf)) = (extra, leaf_extra(&mut tab.layout, id)) {
                *leaf = (*extra).clone();
            }
        }
    }
}

fn add_leaves<'a>(tab: &'a Tab, tree: &'a Tree, known: &mut HashMap<&'a str, &'a Extra>) {
    match tree {
        Tree::Pane { extra, .. } if extra.is_empty() => {}
        Tree::Pane { pane, extra } => {
            let program = tab.panes.get(pane).and_then(|pane| pane.terminal.as_deref());
            known.extend(program.into_iter().chain([pane.as_str()]).map(|name| (name, extra)));
        }
        Tree::Split { first, second, .. } => {
            add_leaves(tab, first, known);
            add_leaves(tab, second, known);
        }
    }
}

/// Copies the unknown fields of the splits of a tree. Each is found as the one that still parts a
/// pane of its first side from one of its second.
fn keep_split_extra(old: &Tree, new: &mut Tree) {
    let Tree::Split {
        first,
        second,
        extra,
        ..
    } = old
    else {
        return;
    };
    if !extra.is_empty() {
        let present = new.panes();
        let left = |side: &Tree| {
            side.panes()
                .into_iter()
                .find(|pane| present.contains(pane))
                .map(str::to_owned)
        };
        if let (Some(a), Some(b)) = (left(first), left(second)) {
            if let Some(target) = split_extra(new, &a, &b) {
                if target.is_empty() {
                    *target = extra.clone();
                }
            }
        }
    }
    keep_split_extra(first, new);
    keep_split_extra(second, new);
}

fn leaf_extra<'a>(tree: &'a mut Tree, name: &str) -> Option<&'a mut Extra> {
    match tree {
        Tree::Pane { pane, extra } => (pane == name).then_some(extra),
        Tree::Split { first, second, .. } => {
            leaf_extra(first, name).or_else(|| leaf_extra(second, name))
        }
    }
}

/// The unknown fields of the split that has `a` on one side and `b` on the other.
fn split_extra<'a>(tree: &'a mut Tree, a: &str, b: &str) -> Option<&'a mut Extra> {
    let Tree::Split {
        first,
        second,
        extra,
        ..
    } = tree
    else {
        return None;
    };
    let in_first = |pane: &str| first.panes().contains(&pane);
    match (in_first(a), in_first(b)) {
        (true, true) => split_extra(first, a, b),
        (false, false) => split_extra(second, a, b),
        _ => Some(extra),
    }
}

fn capture_moved(state: &AppState, last: &Layout, layout: &mut Layout) {
    let mut aliases: Vec<(String, String)> = Vec::new();
    for workspace in &state.workspaces {
        for (alias, pane) in &state.public_pane_id_aliases {
            if let Some(number) = workspace.public_pane_number(*pane) {
                aliases.push((
                    alias.clone(),
                    public_pane_id_for_number(&workspace.id, number),
                ));
            }
        }
    }
    for detached in &state.detached_terminals {
        if let Some(pane) = &detached.origin_public_pane_id {
            for alias in &detached.origin_public_pane_id_aliases {
                aliases.push((alias.clone(), pane.clone()));
            }
        }
    }
    aliases.sort();
    let left: HashSet<String> = layout.pane_ids().into_iter().map(str::to_owned).collect();
    for (old, new) in aliases {
        // Leave a chain that ends at the same pane as it is.
        if old != new && left.contains(&new) && layout.resolve(&old) != new {
            layout.add_moved(old, new);
        }
    }
    let gone = last
        .pane_ids()
        .into_iter()
        .filter(|pane| !left.contains(*pane))
        .map(str::to_owned)
        .collect();
    layout.drop_moved_to(&gone);
}
