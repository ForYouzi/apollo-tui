//! The document `tui.layout`: workspaces, tabs, split trees, panes and
//! detached agents. Every struct keeps the fields it doesn't know.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::workspace::{
    decode_public_number, public_pane_id_for_number, public_tab_id_for_number,
    public_workspace_number,
};

pub(crate) const DOCUMENT: &str = "tui.layout";
const SCHEMA: u32 = 1;
const MOVED_MAX: usize = 1000;
const ENDED_MAX: usize = 500;

pub(crate) type Extra = serde_json::Map<String, Value>;

fn one() -> usize {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Layout {
    pub schema: u32,
    /// The number of the next workspace. No id is ever used twice.
    #[serde(default = "one")]
    pub next_ws: usize,
    #[serde(default)]
    pub workspaces: Vec<Space>,
    #[serde(default)]
    pub detached: Vec<Detached>,
    /// Old pane ids and the id that pane has now.
    #[serde(default)]
    pub moved: BTreeMap<String, String>,
    /// The keys of `moved`, oldest first. JSON objects have no order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved_order: Vec<String>,
    /// Panes whose program is being started.
    #[serde(default)]
    pub pending: BTreeMap<String, Pending>,
    /// Terminals to kill, and since when.
    #[serde(default)]
    pub closing: BTreeMap<String, u64>,
    /// Panes that went because their program ended, oldest first. When the computer shuts down,
    /// a shell can end before core, and core gives its terminal back at the next start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended: Vec<Ended>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Space {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub cwd: String,
    #[serde(default)]
    pub worktree: Option<Worktree>,
    #[serde(default = "one")]
    pub next_tab: usize,
    #[serde(default = "one")]
    pub next_pane: usize,
    pub tabs: Vec<Tab>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Worktree {
    pub key: String,
    pub label: String,
    pub repo_root: String,
    pub checkout_path: String,
    pub is_linked_worktree: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Tab {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub root: String,
    pub layout: Tree,
    pub panes: BTreeMap<String, Pane>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Tree {
    Split {
        split: Split,
        #[serde(serialize_with = "write_ratio")]
        ratio: f32,
        first: Box<Tree>,
        second: Box<Tree>,
        #[serde(flatten)]
        extra: Extra,
    },
    Pane {
        pane: String,
        #[serde(flatten)]
        extra: Extra,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Split {
    Right,
    Down,
}

/// Write 0.3 as 0.3, and not as the `f64` that comes closest to the `f32`.
fn write_ratio<S: serde::Serializer>(ratio: &f32, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64(ratio.to_string().parse().unwrap_or(f64::from(*ratio)))
}

fn right_click_default() -> String {
    "apollo".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pane {
    pub terminal: String,
    #[serde(default)]
    pub label: Option<String>,
    /// Who gets a right click: `apollo` or `pane`.
    #[serde(default = "right_click_default")]
    pub right_click: String,
    #[serde(default)]
    pub plugin: Option<Plugin>,
    /// The last known folder; the workspace's folder when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The command the pane was started with, if it isn't the shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argv: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Plugin {
    pub plugin_id: String,
    pub entrypoint: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// An agent that runs on without a pane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Detached {
    pub terminal: String,
    /// The pane it had. This id still finds it.
    #[serde(default)]
    pub pane: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub tab_name: Option<String>,
    #[serde(default)]
    pub since_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argv: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A terminal whose program ended, and where it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Ended {
    pub terminal: String,
    pub since_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// Instead of a place, for an agent without a pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detached: Option<Detached>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Where a pane was: its workspace, with its tab only, and in that only this pane. The tree is
/// the one of all panes that the tab had.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Place {
    pub pane: String,
    pub workspace: Space,
    pub workspace_at: usize,
    pub tab_at: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pending {
    pub pane: String,
    pub since_ms: u64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Why the document can't be used. Nothing may be written then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReadError {
    Newer(u64),
    Broken(String),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Newer(schema) => write!(
                f,
                "the layout has format {schema}, and this apollo knows {SCHEMA}: update apollo"
            ),
            Self::Broken(why) => write!(f, "the layout can't be read: {why}"),
        }
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            next_ws: 1,
            workspaces: Vec::new(),
            detached: Vec::new(),
            moved: BTreeMap::new(),
            moved_order: Vec::new(),
            pending: BTreeMap::new(),
            closing: BTreeMap::new(),
            ended: Vec::new(),
            extra: Extra::new(),
        }
    }
}

/// The workspace and the number in a pane id such as `w1:p2`.
pub(crate) fn split_pane_id(id: &str) -> Option<(&str, usize)> {
    let (workspace, number) = id.split_once(":p")?;
    public_workspace_number(workspace).filter(|number| *number > 0)?;
    let number = decode_public_number(number).filter(|number| *number > 0)?;
    Some((workspace, number))
}

/// The number of a pane, if it belongs to this workspace.
pub(crate) fn pane_number(workspace: &str, pane: &str) -> Option<usize> {
    split_pane_id(pane)
        .filter(|(owner, _)| *owner == workspace)
        .map(|(_, number)| number)
}

/// The number of a tab, if it belongs to this workspace.
pub(crate) fn tab_number(workspace: &str, tab: &str) -> Option<usize> {
    let number = tab.strip_prefix(workspace)?.strip_prefix(":t")?;
    decode_public_number(number).filter(|number| *number > 0)
}

impl Space {
    pub(crate) fn new(id: String, cwd: String) -> Self {
        Self {
            id,
            name: None,
            cwd,
            worktree: None,
            next_tab: 1,
            next_pane: 1,
            tabs: Vec::new(),
            extra: Extra::new(),
        }
    }

    /// The folder of a pane or, if it has none of its own, of the workspace.
    pub(crate) fn pane_cwd<'a>(&'a self, pane: &'a Pane) -> &'a str {
        pane.cwd.as_deref().unwrap_or(&self.cwd)
    }

    pub(crate) fn take_tab_id(&mut self) -> String {
        let id = public_tab_id_for_number(&self.id, self.next_tab);
        self.next_tab += 1;
        id
    }

    pub(crate) fn take_pane_id(&mut self) -> String {
        let id = public_pane_id_for_number(&self.id, self.next_pane);
        self.next_pane += 1;
        id
    }
}

impl Pane {
    pub(crate) fn new(terminal: String) -> Self {
        Self {
            terminal,
            label: None,
            right_click: right_click_default(),
            plugin: None,
            cwd: None,
            argv: None,
            extra: Extra::new(),
        }
    }
}

impl Tree {
    pub(crate) fn leaf(pane: String) -> Self {
        Self::Pane {
            pane,
            extra: Extra::new(),
        }
    }

    pub(crate) fn panes(&self) -> Vec<&str> {
        match self {
            Self::Pane { pane, .. } => vec![pane],
            Self::Split { first, second, .. } => {
                let mut panes = first.panes();
                panes.extend(second.panes());
                panes
            }
        }
    }

    /// The tree with only these panes. A split with one side left becomes
    /// that side.
    fn retain(self, keep: &mut impl FnMut(&str) -> bool) -> Option<Self> {
        match self {
            Self::Pane { ref pane, .. } => keep(pane).then_some(self),
            Self::Split {
                split,
                ratio,
                first,
                second,
                extra,
            } => match (first.retain(keep), second.retain(keep)) {
                (Some(first), Some(second)) => Some(Self::Split {
                    split,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                    extra,
                }),
                (one, other) => one.or(other),
            },
        }
    }
}

impl Tab {
    /// Keep only these panes. Returns false when none is left. The first pane
    /// that is left takes the place of a root that went.
    fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) -> bool {
        let tree = std::mem::replace(&mut self.layout, Tree::leaf(String::new()));
        let Some(tree) = tree.retain(&mut keep) else {
            return false;
        };
        self.layout = tree;
        let left: HashSet<&str> = self.layout.panes().into_iter().collect();
        self.panes.retain(|pane, _| left.contains(pane.as_str()));
        if !left.contains(self.root.as_str()) {
            self.root = self.layout.panes()[0].to_owned();
        }
        true
    }
}

impl Layout {
    /// Read the document. `null` is a layout that was never written. What
    /// doesn't fit together is left out, so that one bad entry never locks a
    /// person out of the rest.
    pub(crate) fn read(value: Value) -> Result<Self, ReadError> {
        if value.is_null() {
            return Ok(Self::default());
        }
        if let Some(schema) = value.get("schema").and_then(Value::as_u64) {
            if schema > u64::from(SCHEMA) {
                return Err(ReadError::Newer(schema));
            }
        }
        let mut layout: Self =
            serde_json::from_value(value).map_err(|err| ReadError::Broken(err.to_string()))?;
        layout.tidy();
        Ok(layout)
    }

    fn tidy(&mut self) {
        let mut spaces = HashSet::new();
        let mut terminals = HashSet::new();
        self.workspaces.retain_mut(|space| {
            if public_workspace_number(&space.id).is_none_or(|number| number == 0)
                || !spaces.insert(space.id.clone())
            {
                return false;
            }
            let workspace = space.id.as_str();
            let mut tabs = HashSet::new();
            let mut panes = HashSet::new();
            space.tabs.retain_mut(|tab| {
                if tab_number(workspace, &tab.id).is_none() || !tabs.insert(tab.id.clone()) {
                    return false;
                }
                let entries = tab.panes.clone();
                tab.retain(|pane| {
                    pane_number(workspace, pane).is_some()
                        && entries.get(pane).is_some_and(|entry| {
                            !panes.contains(pane) && terminals.insert(entry.terminal.clone())
                        })
                        && panes.insert(pane.to_owned())
                })
            });
            !space.tabs.is_empty()
        });
        self.detached
            .retain(|entry| terminals.insert(entry.terminal.clone()));
        self.raise_counters();
    }

    /// No counter may give an id that is named anywhere.
    fn raise_counters(&mut self) {
        let named: Vec<String> = self
            .workspaces
            .iter()
            .flat_map(|space| &space.tabs)
            .flat_map(|tab| tab.panes.keys().cloned())
            .chain(self.detached.iter().filter_map(|entry| entry.pane.clone()))
            .chain(self.detached.iter().filter_map(|entry| {
                entry
                    .workspace
                    .as_ref()
                    .map(|workspace| public_pane_id_for_number(workspace, 1))
            }))
            .chain(
                self.moved
                    .iter()
                    .flat_map(|(old, new)| [old.clone(), new.clone()]),
            )
            .chain(self.pending.values().map(|entry| entry.pane.clone()))
            .chain(
                self.ended
                    .iter()
                    .filter_map(|entry| Some(entry.place.as_ref()?.pane.clone())),
            )
            .collect();
        for pane in named {
            self.reserve(&pane);
        }
        for space in &mut self.workspaces {
            let tabs = space
                .tabs
                .iter()
                .filter_map(|tab| tab_number(&space.id, &tab.id));
            space.next_tab = space.next_tab.max(tabs.max().unwrap_or(0) + 1);
            self.next_ws = self
                .next_ws
                .max(public_workspace_number(&space.id).unwrap_or(0) + 1);
        }
    }

    /// Take this pane id, so that nobody else gets it.
    pub(crate) fn reserve(&mut self, pane: &str) {
        let Some((workspace, number)) = split_pane_id(pane) else {
            return;
        };
        let workspace_number = public_workspace_number(workspace).unwrap_or(0);
        self.next_ws = self.next_ws.max(workspace_number + 1);
        if let Some(space) = self.space_mut(workspace) {
            space.next_pane = space.next_pane.max(number + 1);
        }
    }

    pub(crate) fn space(&self, id: &str) -> Option<&Space> {
        self.workspaces.iter().find(|space| space.id == id)
    }

    pub(crate) fn space_mut(&mut self, id: &str) -> Option<&mut Space> {
        self.workspaces.iter_mut().find(|space| space.id == id)
    }

    /// Every pane with its id, workspace and tab.
    pub(crate) fn panes(&self) -> impl Iterator<Item = (&Space, &Tab, &str, &Pane)> {
        self.workspaces.iter().flat_map(|space| {
            space.tabs.iter().flat_map(move |tab| {
                tab.panes
                    .iter()
                    .map(move |(id, pane)| (space, tab, id.as_str(), pane))
            })
        })
    }

    /// The terminals that a pane or a detached agent names.
    pub(crate) fn terminals(&self) -> HashSet<&str> {
        self.panes()
            .map(|(_, _, _, pane)| pane.terminal.as_str())
            .chain(self.detached.iter().map(|entry| entry.terminal.as_str()))
            .collect()
    }

    /// Whether what is known about a terminal has to stay: it has a place, or may get it back.
    pub(crate) fn remembers(&self, terminal: &str) -> bool {
        self.terminals().contains(terminal)
            || self.ended.iter().any(|entry| entry.terminal == terminal)
    }

    /// The same for a workspace, which goes with its last pane.
    pub(crate) fn remembers_workspace(&self, id: &str) -> bool {
        let places = self.ended.iter().filter_map(|entry| entry.place.as_ref());
        self.workspaces
            .iter()
            .chain(places.map(|place| &place.workspace))
            .any(|workspace| workspace.id == id)
    }

    /// The ids of the panes that exist, those of detached agents included.
    pub(crate) fn pane_ids(&self) -> HashSet<&str> {
        self.panes()
            .map(|(_, _, id, _)| id)
            .chain(
                self.detached
                    .iter()
                    .filter_map(|entry| entry.pane.as_deref()),
            )
            .collect()
    }

    pub(crate) fn pane_mut(&mut self, id: &str) -> Option<&mut Pane> {
        self.workspaces
            .iter_mut()
            .flat_map(|space| &mut space.tabs)
            .find_map(|tab| tab.panes.get_mut(id))
    }

    /// The id that this pane has now.
    pub(crate) fn resolve<'a>(&'a self, id: &'a str) -> &'a str {
        let mut current = id;
        // A chain longer than the map would be a circle.
        for _ in 0..=self.moved.len() {
            match self.moved.get(current) {
                Some(next) => current = next,
                None => break,
            }
        }
        current
    }

    /// Note that the pane `old` is `new` now. Only the newest 1000 are kept.
    pub(crate) fn add_moved(&mut self, old: String, new: String) {
        if self.moved.insert(old.clone(), new).is_none() {
            self.moved_order.push(old);
        }
        while self.moved.len() > MOVED_MAX {
            let known: HashSet<&String> = self.moved_order.iter().collect();
            let unordered = self.moved.keys().find(|key| !known.contains(key)).cloned();
            let oldest = match unordered {
                Some(key) => key,
                None => self.moved_order.remove(0),
            };
            self.moved.remove(&oldest);
        }
    }

    /// Forget the old ids of panes that are gone.
    pub(crate) fn drop_moved_to(&mut self, gone: &HashSet<String>) {
        if gone.is_empty() {
            return;
        }
        let dead: HashSet<String> = self
            .moved
            .keys()
            .filter(|old| gone.contains(self.resolve(old)))
            .cloned()
            .collect();
        self.moved.retain(|old, _| !dead.contains(old));
        self.moved_order.retain(|old| !dead.contains(old));
    }

    /// Notes where this terminal was in `last`, as its program ended.
    pub(crate) fn note_ended(&mut self, last: &Self, terminal: &str, now_ms: u64) {
        let place = last
            .workspaces
            .iter()
            .enumerate()
            .find_map(|(workspace_at, workspace)| {
                let (tab_at, tab, id, pane) =
                    workspace.tabs.iter().enumerate().find_map(|(at, tab)| {
                        let (id, pane) = tab
                            .panes
                            .iter()
                            .find(|(_, pane)| pane.terminal == terminal)?;
                        Some((at, tab, id, pane))
                    })?;
                let tab = Tab {
                    panes: BTreeMap::from([(id.clone(), pane.clone())]),
                    ..tab.clone()
                };
                Some(Place {
                    pane: id.clone(),
                    workspace: Space {
                        tabs: vec![tab],
                        ..workspace.clone()
                    },
                    workspace_at,
                    tab_at,
                })
            });
        let detached = last
            .detached
            .iter()
            .find(|entry| entry.terminal == terminal)
            .cloned();
        if place.is_none() && detached.is_none() {
            return;
        }
        self.ended.retain(|entry| entry.terminal != terminal);
        self.ended.push(Ended {
            terminal: terminal.to_owned(),
            since_ms: now_ms,
            place,
            detached,
            extra: Extra::new(),
        });
        let too_many = self.ended.len().saturating_sub(ENDED_MAX);
        self.ended.drain(..too_many);
    }

    /// Gives a terminal its old place again. Those that ended later must be back already.
    pub(crate) fn put_back(&mut self, entry: Ended) {
        if self.terminals().contains(entry.terminal.as_str()) {
            return;
        }
        if let Some(detached) = entry.detached {
            self.detached.push(detached);
            return;
        }
        let Some(place) = entry.place else { return };
        let Place {
            pane, workspace, ..
        } = place;
        if self.pane_ids().contains(pane.as_str()) {
            return;
        }
        let mut old = workspace;
        let Some(mut old_tab) = old.tabs.pop() else {
            return;
        };
        let Some(old_pane) = old_tab.panes.remove(&pane) else {
            return;
        };
        let at = match self.workspaces.iter().position(|space| space.id == old.id) {
            Some(at) => at,
            None => {
                old.tabs.clear();
                let at = place.workspace_at.min(self.workspaces.len());
                self.workspaces.insert(at, old);
                at
            }
        };
        let space = &mut self.workspaces[at];
        let tab_at = space.tabs.iter().position(|tab| tab.id == old_tab.id);
        let mut panes = tab_at.map_or_else(BTreeMap::new, |at| {
            std::mem::take(&mut space.tabs[at].panes)
        });
        // The old tree, with what the tab has now, and what came to it since beside that.
        let mut tree = old_tab
            .layout
            .retain(&mut |id| id == pane || panes.contains_key(id))
            .unwrap_or_else(|| Tree::leaf(pane.clone()));
        let known: HashSet<String> = tree.panes().into_iter().map(str::to_owned).collect();
        for new in panes.keys().filter(|id| !known.contains(*id)) {
            tree = Tree::Split {
                split: Split::Right,
                ratio: 0.5,
                first: Box::new(tree),
                second: Box::new(Tree::leaf(new.clone())),
                extra: Extra::new(),
            };
        }
        if !known.contains(&pane) {
            tree = Tree::Split {
                split: Split::Right,
                ratio: 0.5,
                first: Box::new(tree),
                second: Box::new(Tree::leaf(pane.clone())),
                extra: Extra::new(),
            };
        }
        panes.insert(pane.clone(), old_pane);
        match tab_at {
            Some(at) => {
                let tab = &mut space.tabs[at];
                if panes.contains_key(&old_tab.root) {
                    tab.root = old_tab.root;
                }
                tab.layout = tree;
                tab.panes = panes;
            }
            None => {
                let at = place.tab_at.min(space.tabs.len());
                let root = if panes.contains_key(&old_tab.root) {
                    old_tab.root
                } else {
                    pane
                };
                space.tabs.insert(
                    at,
                    Tab {
                        root,
                        layout: tree,
                        panes,
                        ..old_tab
                    },
                );
            }
        }
        self.raise_counters();
    }

    /// Remove a pane, and its tab and workspace when it was their last.
    pub(crate) fn remove_pane(&mut self, id: &str) {
        self.workspaces.retain_mut(|space| {
            if !space.tabs.iter().any(|tab| tab.panes.contains_key(id)) {
                return true;
            }
            space
                .tabs
                .retain_mut(|tab| !tab.panes.contains_key(id) || tab.retain(|pane| pane != id));
            !space.tabs.is_empty()
        });
    }
}
