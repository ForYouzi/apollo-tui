//! Bring the layout and the living terminals together again.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::layout::{split_pane_id, Detached, Ended, Extra, Layout, Pane, Space, Tab, Tree};
use crate::terminal::TerminalId;
use crate::workspace::encode_public_number;

/// Every label of this client begins so.
const OURS: &str = "tui.";
/// The label with the id of the pane that a terminal belongs to.
pub(crate) const PANE_LABEL: &str = "tui.pane";
/// The label with the entry of `pending` that a terminal was started for.
pub(crate) const OP_LABEL: &str = "tui.op";
const PANE_NAME_LABEL: &str = "apollo.pane-name";
const SPACE_NAME_LABEL: &str = "apollo.space-name";
pub(crate) const DETACHED_LABEL: &str = "tui.detached";
/// A popup or overlay: only the window that opened it knows it.
pub(crate) const POPUP_LABEL: &str = "tui.popup";
/// That window, by `engine::mark`.
pub(crate) const WINDOW_LABEL: &str = "tui.window";
pub(crate) const HELPER_LABEL: &str = "tui.helper";

/// How long the place of a pane is kept after its program ended.
pub(crate) const ENDED_MS: u64 = 10_000;

/// An operation that is younger may still be going on in another process.
pub(crate) const LIMIT_MS: u64 = 60_000;

/// A terminal that core has and that isn't finished. One that waits for
/// `terminal.recover` counts too.
#[derive(Debug, Clone, Default)]
pub(crate) struct LiveTerminal {
    pub id: String,
    pub created_ms: u64,
    pub cwd: String,
    pub labels: BTreeMap<String, String>,
}

impl LiveTerminal {
    fn label(&self, name: &str) -> Option<&str> {
        self.labels.get(name).map(String::as_str)
    }
}

#[derive(Debug)]
pub(crate) struct Repaired {
    pub layout: Layout,
    /// Kill these. Each stays in `closing` until it is gone.
    pub kill: Vec<TerminalId>,
}

pub(super) fn is_old(since_ms: u64, now_ms: u64) -> bool {
    // A time far ahead comes from a wrong clock: don't wait for it.
    now_ms.abs_diff(since_ms) >= LIMIT_MS
}

type Labels = BTreeMap<&'static str, Option<String>>;

/// The labels to change after a write: `None` removes one. A pane has its id, and for core's
/// log and messages its name and that of its workspace; a detached agent has `tui.detached`.
pub(crate) fn label_changes(before: &Layout, after: &Layout) -> Vec<(TerminalId, Labels)> {
    let before = labels(before);
    // These go on without a place.
    let (named, ended) = (after.terminals(), &after.ended);
    let left = before.iter().filter(|(terminal, _)| {
        !named.contains(terminal.as_str())
            && !after.closing.contains_key(*terminal)
            && ended.iter().all(|entry| entry.terminal != **terminal)
    });
    let left = left.map(|(terminal, labels)| {
        let had = labels.iter().filter(|(_, value)| value.is_some());
        let none = had.map(|(name, _)| (*name, None)).collect();
        (TerminalId::from(terminal.as_str()), none)
    });
    let changed = labels(after)
        .into_iter()
        .filter_map(|(terminal, mut labels)| {
            if let Some(before) = before.get(&terminal) {
                labels.retain(|name, value| before.get(name) != Some(value));
            }
            (!labels.is_empty()).then(|| (TerminalId::from(terminal.as_str()), labels))
        });
    changed.chain(left).collect()
}

fn labels(layout: &Layout) -> BTreeMap<String, Labels> {
    let panes = layout.panes().map(|(space, _, id, pane)| {
        let space_name = space.name.clone().unwrap_or_else(|| {
            let folder = std::path::Path::new(&space.cwd).file_name();
            folder.map_or(space.cwd.clone(), |name| {
                name.to_string_lossy().into_owned()
            })
        });
        let number = split_pane_id(id).map_or(0, |(_, number)| number);
        let pane_name = pane.label.clone();
        let labels = BTreeMap::from([
            (PANE_LABEL, Some(id.to_owned())),
            (DETACHED_LABEL, None),
            (
                PANE_NAME_LABEL,
                Some(pane_name.unwrap_or_else(|| format!("{space_name} #{number}"))),
            ),
            (SPACE_NAME_LABEL, Some(space_name)),
        ]);
        (pane.terminal.clone(), labels)
    });
    let detached = layout.detached.iter().map(|entry| {
        let labels = BTreeMap::from([
            (PANE_LABEL, entry.pane.clone()),
            (DETACHED_LABEL, Some("1".to_owned())),
        ]);
        (entry.terminal.clone(), labels)
    });
    panes.chain(detached).collect()
}

/// The terminals must have been listed after the layout was read. Otherwise a
/// terminal that started in between would look gone.
pub(crate) fn repair(layout: &Layout, live: &[LiveTerminal], now_ms: u64) -> Repaired {
    let mut layout = layout.clone();
    let alive: HashMap<&str, &LiveTerminal> = live
        .iter()
        .map(|terminal| (terminal.id.as_str(), terminal))
        .collect();
    let by_op: HashMap<&str, &LiveTerminal> = live
        .iter()
        .filter_map(|terminal| Some((terminal.label(OP_LABEL)?, terminal)))
        .collect();

    // The last that ended comes back first, so each finds its tab as it was.
    for entry in std::mem::take(&mut layout.ended).into_iter().rev() {
        if !alive.contains_key(entry.terminal.as_str()) {
            layout.ended.insert(0, entry);
        } else if !is_named(&layout, &entry.terminal) {
            layout.put_back(entry);
        }
    }

    for (op, entry) in layout.pending.clone() {
        if !is_old(entry.since_ms, now_ms) {
            continue;
        }
        layout.pending.remove(&op);
        let Some(terminal) = by_op.get(op.as_str()) else {
            continue;
        };
        if is_named(&layout, &terminal.id) {
            continue;
        }
        let replaced = layout
            .pane_mut(&entry.pane)
            .filter(|pane| !alive.contains_key(pane.terminal.as_str()));
        match replaced {
            Some(pane) => pane.terminal.clone_from(&terminal.id),
            None => adopt(&mut layout, terminal, &entry.pane, now_ms),
        }
    }

    let starting: HashSet<String> = layout
        .pending
        .values()
        .map(|entry| entry.pane.clone())
        .collect();
    let gone: Vec<(String, String)> = layout
        .panes()
        .filter(|(_, _, id, pane)| {
            !alive.contains_key(pane.terminal.as_str()) && !starting.contains(*id)
        })
        .map(|(_, _, id, pane)| (id.to_owned(), pane.terminal.clone()))
        .collect();
    for (pane, terminal) in &gone {
        let before = layout.clone();
        layout.remove_pane(pane);
        layout.note_ended(&before, terminal, now_ms);
    }
    let before = layout.clone();
    let (kept, ended): (Vec<_>, Vec<_>) = std::mem::take(&mut layout.detached)
        .into_iter()
        .partition(|entry| alive.contains_key(entry.terminal.as_str()));
    layout.detached = kept;
    for entry in &ended {
        layout.note_ended(&before, &entry.terminal, now_ms);
    }
    let gone = gone
        .into_iter()
        .map(|(pane, _)| pane)
        .chain(ended.into_iter().filter_map(|entry| entry.pane))
        .collect();
    layout.drop_moved_to(&gone);

    let named: HashSet<String> = layout.terminals().into_iter().map(str::to_owned).collect();
    // Their window was killed, so nobody can see or close them.
    let mut kill: Vec<TerminalId> = live
        .iter()
        .filter(|terminal| terminal.label(POPUP_LABEL).is_some())
        .filter(|terminal| {
            terminal
                .label(WINDOW_LABEL)
                .is_some_and(|window| !crate::engine::runs(window))
        })
        .map(|terminal| TerminalId::from(terminal.id.as_str()))
        .collect();
    layout.closing.retain(|terminal, since_ms| {
        if !is_old(*since_ms, now_ms) {
            return true;
        }
        // Whatever happened, a program that has a pane is not ended.
        if named.contains(terminal) {
            return false;
        }
        // Only what is ours is ended, whatever a layout says.
        let ours = alive
            .get(terminal.as_str())
            .is_some_and(|terminal| terminal.labels.keys().any(|label| label.starts_with(OURS)));
        if ours {
            kill.push(TerminalId::from(terminal.as_str()));
        }
        ours
    });

    // Core was asked: these don't come back, so it can forget them.
    let over = |entry: &Ended| now_ms.abs_diff(entry.since_ms) >= ENDED_MS;
    for entry in layout.ended.iter().filter(|entry| over(entry)) {
        kill.push(TerminalId::from(entry.terminal.as_str()));
        layout.closing.insert(entry.terminal.clone(), now_ms);
    }
    layout.ended.retain(|entry| !over(entry));

    let mut lost: Vec<&LiveTerminal> = live
        .iter()
        .filter(|terminal| {
            is_old(terminal.created_ms, now_ms)
                && terminal.label(POPUP_LABEL).is_none()
                && terminal.label(HELPER_LABEL).is_none()
                && !is_named(&layout, &terminal.id)
                && !terminal
                    .label(OP_LABEL)
                    .is_some_and(|op| layout.pending.contains_key(op))
                && terminal
                    .label(PANE_LABEL)
                    .is_some_and(|pane| !starting.contains(pane))
        })
        .collect();
    lost.sort_by(|a, b| (a.created_ms, &a.id).cmp(&(b.created_ms, &b.id)));
    for terminal in lost {
        if let Some(pane) = terminal.label(PANE_LABEL) {
            adopt(&mut layout, terminal, pane, now_ms);
        }
    }
    Repaired { layout, kill }
}

/// Whether there is nothing to repair.
pub(crate) fn fits(layout: &Layout, live: &[LiveTerminal], now_ms: u64) -> bool {
    let repaired = repair(layout, live, now_ms);
    repaired.layout == *layout && repaired.kill.is_empty()
}

fn is_named(layout: &Layout, terminal: &str) -> bool {
    layout.terminals().contains(terminal) || layout.closing.contains_key(terminal)
}

/// Give a terminal that nothing names a pane in its workspace. It keeps its
/// id, which its program knows as `APOLLO_PANE_ID`, unless a pane has it.
fn adopt(layout: &mut Layout, terminal: &LiveTerminal, pane: &str, now_ms: u64) {
    let home = split_pane_id(pane).map(|(workspace, _)| workspace.to_owned());
    let cwd = (!terminal.cwd.is_empty()).then(|| terminal.cwd.clone());
    if terminal.label(DETACHED_LABEL).is_some() {
        layout.reserve(pane);
        layout.detached.push(Detached {
            terminal: terminal.id.clone(),
            pane: home.is_some().then(|| pane.to_owned()),
            workspace: home,
            tab_name: None,
            since_ms: now_ms,
            label: None,
            cwd,
            argv: None,
            extra: Extra::new(),
        });
        return;
    }
    let home = home.unwrap_or_else(|| format!("w{}", encode_public_number(layout.next_ws)));
    let taken = layout.pane_ids().contains(pane)
        || layout.moved.contains_key(pane)
        || split_pane_id(pane).is_none();
    if layout.space(&home).is_none() {
        let folder = cwd.clone().unwrap_or_else(|| "/".into());
        layout.workspaces.push(Space::new(home.clone(), folder));
    }
    let Some(space) = layout.space_mut(&home) else {
        return;
    };
    let id = if taken {
        space.take_pane_id()
    } else {
        pane.to_owned()
    };
    let tab = space.take_tab_id();
    let mut entry = Pane::new(terminal.id.clone());
    entry.cwd = cwd.filter(|cwd| *cwd != space.cwd);
    space.tabs.push(Tab {
        id: tab,
        name: None,
        root: id.clone(),
        layout: Tree::leaf(id.clone()),
        panes: BTreeMap::from([(id.clone(), entry)]),
        extra: Extra::new(),
    });
    layout.reserve(&id);
}
