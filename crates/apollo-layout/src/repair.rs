//! Bring the layout and the living terminals together again.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::ids::{split_pane_id, workspace_id};
use crate::intent::Made;
use crate::layout::{Closing, Detached, Ended, Extra, Layout, Pane, Space, Tab, Tree, Writer};

/// The label with the id of the pane that a terminal belongs to. Its program has it from its
/// start. A terminal without it, and that no layout names, is somebody else's.
pub const PANE_LABEL: &str = "apollo.pane";
/// The label with the entry of `pending` that a terminal was started for.
pub const OP_LABEL: &str = "apollo.op";
/// An agent that runs on without its pane.
pub const DETACHED_LABEL: &str = "apollo.detached";
/// Which client started it, `app` or `tui`.
pub const BY_LABEL: &str = "apollo.by";
pub const PANE_NAME_LABEL: &str = "apollo.pane-name";
pub const SPACE_NAME_LABEL: &str = "apollo.space-name";
/// Terminals of one window or program of the TUI. They never get a pane.
pub const PRIVATE_LABELS: [&str; 2] = ["tui.popup", "tui.helper"];

/// How long core keeps a terminal whose program ended with an error, and with it its place here.
/// When the computer shuts down such a program can end long before core, which gives it back at its
/// next start.
pub const ENDED_MS: u64 = 60_000;

/// An operation that is younger may still be going on in another process.
pub const LIMIT_MS: u64 = 60_000;

/// A terminal that core has and that isn't finished. One that waits for
/// `terminal.recover` counts too.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveTerminal {
    pub id: String,
    pub created_ms: u64,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

impl LiveTerminal {
    fn label(&self, name: &str) -> Option<&str> {
        self.labels.get(name).map(String::as_str)
    }
}

/// What core and this computer know now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    /// Listed after the layout was read. Otherwise a terminal that started in between would look
    /// gone.
    pub live: Vec<LiveTerminal>,
    pub now_ms: u64,
    /// The writers in the layout that surely run no more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<Writer>,
}

impl Seen {
    fn is_over(&self, since_ms: u64, by: Option<&Writer>) -> bool {
        is_old(since_ms, self.now_ms) || by.is_some_and(|by| self.gone.contains(by))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Repaired {
    pub layout: Layout,
    /// Kill these. Each stays in `closing` until it is gone.
    pub kill: Vec<String>,
}

pub fn is_old(since_ms: u64, now_ms: u64) -> bool {
    // A time far ahead comes from a wrong clock: don't wait for it.
    now_ms.abs_diff(since_ms) >= LIMIT_MS
}

pub type Labels = BTreeMap<&'static str, Option<String>>;

/// The labels to change after a write: `None` removes one. A pane has its id, and for core's
/// log and messages its name and that of its workspace; a detached agent has `tui.detached`.
pub fn label_changes(before: &Layout, after: &Layout) -> Vec<(String, Labels)> {
    let before = labels(before);
    labels(after)
        .into_iter()
        .filter_map(|(terminal, mut labels)| {
            if let Some(before) = before.get(&terminal) {
                labels.retain(|name, value| before.get(name) != Some(value));
            }
            (!labels.is_empty()).then_some((terminal, labels))
        })
        .collect()
}

fn labels(layout: &Layout) -> BTreeMap<String, Labels> {
    let panes = layout.panes().filter_map(|(space, _, id, pane)| {
        let labels = BTreeMap::from([
            (PANE_LABEL, Some(id.to_owned())),
            (DETACHED_LABEL, None),
            (PANE_NAME_LABEL, Some(space.pane_name(pane))),
            (SPACE_NAME_LABEL, Some(space.shown_name().to_owned())),
        ]);
        Some((pane.terminal.clone()?, labels))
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

pub fn repair(layout: &Layout, seen: &Seen) -> Repaired {
    let Seen { live, now_ms, .. } = seen;
    let now_ms = *now_ms;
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

    let mut kill = Vec::new();
    for (op, entry) in layout.pending.clone() {
        if !seen.is_over(entry.since_ms, entry.by.as_ref()) {
            continue;
        }
        let terminal = by_op.get(op.as_str());
        // Its writer died, but core can still be starting the program.
        if terminal.is_none() && !is_old(entry.since_ms, now_ms) {
            continue;
        }
        let Some(terminal) = terminal else {
            layout.pending.remove(&op);
            continue;
        };
        if is_named(&layout, &terminal.id) {
            layout.pending.remove(&op);
            continue;
        }
        match layout.started(&op, &terminal.id, now_ms, &mut Made::default()) {
            Ok(ended) => kill.extend(ended),
            Err(_) => adopt(&mut layout, terminal, &entry.pane, now_ms),
        }
    }

    let starting: HashSet<String> = layout
        .pending
        .values()
        .map(|entry| entry.pane.clone())
        .collect();
    let gone: Vec<(String, String)> = layout
        .panes()
        .filter_map(|(_, _, id, pane)| {
            let terminal = pane.terminal.as_deref()?;
            (!alive.contains_key(terminal) && !starting.contains(id))
                .then(|| (id.to_owned(), terminal.to_owned()))
        })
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
    layout.closing.retain(|terminal, entry| {
        if !seen.is_over(entry.since_ms, entry.by.as_ref()) {
            return true;
        }
        // Whatever happened, a program that has a pane is not ended.
        if named.contains(terminal) {
            return false;
        }
        // Only what belongs to a layout is ended, whatever this one says.
        let ours = alive
            .get(terminal.as_str())
            .is_some_and(|terminal| terminal.label(PANE_LABEL).is_some());
        if ours {
            kill.push(terminal.clone());
        }
        ours
    });

    // Core was asked: these don't come back, so it can forget them.
    let over = |entry: &Ended| now_ms.abs_diff(entry.since_ms) >= ENDED_MS;
    for entry in layout.ended.iter().filter(|entry| over(entry)) {
        kill.push(entry.terminal.clone());
        let closing = Closing {
            since_ms: now_ms,
            by: None,
            extra: Extra::new(),
        };
        layout.closing.insert(entry.terminal.clone(), closing);
    }
    layout.ended.retain(|entry| !over(entry));

    let mut lost: Vec<&LiveTerminal> = live
        .iter()
        .filter(|terminal| {
            is_old(terminal.created_ms, now_ms)
                && PRIVATE_LABELS
                    .iter()
                    .all(|label| terminal.label(label).is_none())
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
    layout.number_all();
    for terminal in lost {
        if let Some(pane) = terminal.label(PANE_LABEL) {
            adopt(&mut layout, terminal, pane, now_ms);
        }
    }
    Repaired { layout, kill }
}

/// Whether there is nothing to repair.
pub fn fits(layout: &Layout, seen: &Seen) -> bool {
    let repaired = repair(layout, seen);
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
            resume: None,
            extra: Extra::new(),
        });
        return;
    }
    let home = home.unwrap_or_else(|| workspace_id(layout.next_ws));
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
    space.number_panes();
    layout.reserve(&id);
}
