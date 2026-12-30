//! The document `apollo.layout`: workspaces, tabs, split trees, panes and agents without a pane.
//! Every struct keeps the fields that it doesn't know.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{pane_id, pane_number, split_pane_id, tab_id, tab_number, workspace_number};
use crate::intent::Spot;

pub const DOCUMENT: &str = "apollo.layout";
/// Who reads a higher number shows what it can and never writes.
pub const SCHEMA: u32 = 1;
/// How many old pane ids are known.
pub const MOVED_MAX: usize = 1000;
/// How many places of ended programs are kept.
pub const ENDED_MAX: usize = 500;
/// The part of a split that its first side can get. Each client draws no smaller than it can.
pub const RATIO: std::ops::RangeInclusive<f32> = 0.001..=0.999;

pub type Extra = serde_json::Map<String, Value>;

fn one() -> usize {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layout {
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
    /// Terminals to kill.
    #[serde(default)]
    pub closing: BTreeMap<String, Closing>,
    /// Panes that went because their program ended, oldest first. When the computer shuts down,
    /// a shell can end before core, and core gives its terminal back at the next start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended: Vec<Ended>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub cwd: String,
    #[serde(default)]
    pub worktree: Option<Worktree>,
    /// What a script called it that started a program for it, with the label `apollo.space`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_for: Option<String>,
    #[serde(default = "one")]
    pub next_tab: usize,
    #[serde(default = "one")]
    pub next_pane: usize,
    pub tabs: Vec<Tab>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Worktree {
    pub key: String,
    pub label: String,
    pub repo_root: String,
    pub checkout_path: String,
    pub is_linked_worktree: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// A client named it after what was started. A name that a person gives ends that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    /// What a script called it that started a program for it, with the label `apollo.tab`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_for: Option<String>,
    pub root: String,
    pub layout: Tree,
    pub panes: BTreeMap<String, Pane>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
/// Both kinds keep the fields they don't know. `app` is for the client of that name: how it draws
/// this part, if it isn't by the ratio alone.
pub enum Tree {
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
pub enum Split {
    Right,
    Down,
}

/// Write 0.3 as 0.3, and not as the `f64` that comes closest to the `f32`.
pub(crate) fn write_ratio<S: serde::Serializer>(
    ratio: &f32,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64(ratio.to_string().parse().unwrap_or(f64::from(*ratio)))
}

fn right_click_default() -> String {
    "apollo".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    /// The program. A pane without one is something that only one client knows, in `app`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<Value>,
    /// For its default name, `<workspace> #<number>`: the smallest free one in the workspace.
    #[serde(default)]
    pub number: usize,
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
    /// What starts its program again when it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resume {
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plugin {
    pub plugin_id: String,
    pub entrypoint: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// An agent that runs on without a pane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Detached {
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
    /// What starts its program again when it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A terminal whose program ended, and where it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ended {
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
pub struct Place {
    pub pane: String,
    pub workspace: Space,
    pub workspace_at: usize,
    pub tab_at: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub pane: String,
    pub since_ms: u64,
    /// The pane as it will be, without its terminal, and where it goes: enough to finish it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Box<Pane>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Spot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Writer>,
    /// A person closed the place meanwhile: the program ends as soon as it runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A program that ends now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Closing {
    pub since_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Writer>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Closing {
    pub fn new(by: Writer, since_ms: u64) -> Self {
        Self {
            since_ms,
            by: Some(by),
            extra: Extra::new(),
        }
    }
}

/// The process that does something in several steps. When it is gone, somebody else finishes them
/// at once. Whether it is can only be asked on its own computer; elsewhere a minute has to pass.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Writer {
    /// The id of the core of that computer.
    pub computer: String,
    pub pid: u32,
    /// When it started, in milliseconds since 1970 by the clock of that computer. Two seconds of
    /// difference are the same time: two clients can work it out in two ways.
    pub started_ms: u64,
}

/// Why the document can't be used. Nothing may be written then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    Newer(u64),
    Broken(String),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Newer(schema) => write!(
                f,
                "the layout has format {schema}, and this version knows {SCHEMA}: update it"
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

impl Space {
    pub fn new(id: String, cwd: String) -> Self {
        Self {
            id,
            name: None,
            cwd,
            worktree: None,
            asked_for: None,
            next_tab: 1,
            next_pane: 1,
            tabs: Vec::new(),
            extra: Extra::new(),
        }
    }

    /// The folder of a pane or, if it has none of its own, of the workspace.
    pub fn pane_cwd<'a>(&'a self, pane: &'a Pane) -> &'a str {
        pane.cwd.as_deref().unwrap_or(&self.cwd)
    }

    /// The name to show: its own, else that of its folder.
    pub fn shown_name(&self) -> &str {
        let folder = || {
            let mut parts = self.cwd.rsplit(['/', '\\']);
            parts.find(|part| !part.is_empty())
        };
        let name = self.name.as_deref().filter(|name| !name.is_empty());
        name.or_else(folder).unwrap_or(&self.cwd)
    }

    /// The name to show for one of its panes: its own, else a number.
    pub fn pane_name(&self, pane: &Pane) -> String {
        let name = pane.label.clone().filter(|name| !name.is_empty());
        name.unwrap_or_else(|| format!("{} #{}", self.shown_name(), pane.number))
    }

    /// Gives each pane without a number, or with one that is taken, the smallest free one.
    pub fn number_panes(&mut self) {
        let mut taken = HashSet::new();
        for renew in [false, true] {
            for tab in &mut self.tabs {
                let order: Vec<_> = tab.layout.panes().into_iter().map(str::to_owned).collect();
                for id in order {
                    let Some(pane) = tab.panes.get_mut(&id) else {
                        continue;
                    };
                    if !renew && pane.number > 0 && !taken.insert(pane.number) {
                        pane.number = 0;
                    } else if renew && pane.number == 0 {
                        pane.number = (1..).find(|number| !taken.contains(number)).unwrap_or(1);
                        taken.insert(pane.number);
                    }
                }
            }
        }
    }

    pub fn take_tab_id(&mut self) -> String {
        let id = tab_id(&self.id, self.next_tab);
        self.next_tab += 1;
        id
    }

    pub fn take_pane_id(&mut self) -> String {
        let id = pane_id(&self.id, self.next_pane);
        self.next_pane += 1;
        id
    }
}

impl Default for Pane {
    fn default() -> Self {
        Self {
            terminal: None,
            app: None,
            number: 0,
            label: None,
            right_click: right_click_default(),
            plugin: None,
            cwd: None,
            argv: None,
            resume: None,
            extra: Extra::new(),
        }
    }
}

impl Pane {
    pub fn new(terminal: String) -> Self {
        Self {
            terminal: Some(terminal),
            ..Self::default()
        }
    }

    pub fn has(&self, terminal: &str) -> bool {
        self.terminal.as_deref() == Some(terminal)
    }
}

impl Tree {
    pub fn leaf(pane: String) -> Self {
        Self::Pane {
            pane,
            extra: Extra::new(),
        }
    }

    /// The panes in it, in the order of the screen.
    pub fn panes(&self) -> Vec<&str> {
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
    pub fn retain(self, keep: &mut impl FnMut(&str) -> bool) -> Option<Self> {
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
    /// Takes this tree if it has exactly the panes of the tab.
    pub fn arrange(&mut self, layout: Tree) -> bool {
        let panes = layout.panes();
        let once: HashSet<&str> = panes.iter().copied().collect();
        let fits = once.len() == panes.len()
            && once.len() == self.panes.len()
            && self.panes.keys().all(|pane| once.contains(pane.as_str()));
        if fits {
            self.layout = layout;
        }
        fits
    }

    /// Keep only these panes. Returns false when none is left. The first pane
    /// that is left takes the place of a root that went.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) -> bool {
        let tree = std::mem::replace(&mut self.layout, Tree::leaf(String::new()));
        let Some(tree) = tree.retain(&mut keep) else {
            return false;
        };
        self.layout = tree;
        let left: HashSet<&str> = self.layout.panes().into_iter().collect();
        self.panes.retain(|pane, _| left.contains(pane.as_str()));
        if !left.contains(self.root.as_str()) {
            let first = self.layout.panes().first().map(|first| first.to_string());
            self.root = first.unwrap_or_default();
        }
        true
    }
}

impl Layout {
    /// Read the document. `null` is a layout that was never written. What
    /// doesn't fit together is left out, so that one bad entry never locks a
    /// person out of the rest.
    pub fn read(value: Value) -> Result<Self, ReadError> {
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
            if workspace_number(&space.id).is_none_or(|number| number == 0)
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
                            !panes.contains(pane)
                                && match &entry.terminal {
                                    Some(terminal) => terminals.insert(terminal.clone()),
                                    None => entry.app.is_some(),
                                }
                        })
                        && panes.insert(pane.to_owned())
                })
            });
            !space.tabs.is_empty()
        });
        self.detached
            .retain(|entry| terminals.insert(entry.terminal.clone()));
        self.raise_counters();
        self.number_all();
    }

    pub(crate) fn number_all(&mut self) {
        for space in &mut self.workspaces {
            space.number_panes();
        }
    }

    /// No counter may give an id that is named anywhere.
    pub(crate) fn raise_counters(&mut self) {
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
                    .map(|workspace| pane_id(workspace, 1))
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
                .max(workspace_number(&space.id).unwrap_or(0) + 1);
        }
    }

    /// Take this pane id, so that nobody else gets it.
    pub fn reserve(&mut self, pane: &str) {
        let Some((workspace, number)) = split_pane_id(pane) else {
            return;
        };
        let workspace_number = workspace_number(workspace).unwrap_or(0);
        self.next_ws = self.next_ws.max(workspace_number + 1);
        if let Some(space) = self.space_mut(workspace) {
            space.next_pane = space.next_pane.max(number + 1);
        }
    }

    pub fn space(&self, id: &str) -> Option<&Space> {
        self.workspaces.iter().find(|space| space.id == id)
    }

    pub fn space_mut(&mut self, id: &str) -> Option<&mut Space> {
        self.workspaces.iter_mut().find(|space| space.id == id)
    }

    /// Every pane with its id, workspace and tab.
    pub fn panes(&self) -> impl Iterator<Item = (&Space, &Tab, &str, &Pane)> {
        self.workspaces.iter().flat_map(|space| {
            space.tabs.iter().flat_map(move |tab| {
                tab.panes
                    .iter()
                    .map(move |(id, pane)| (space, tab, id.as_str(), pane))
            })
        })
    }

    /// The terminals that a pane or a detached agent names.
    pub fn terminals(&self) -> HashSet<&str> {
        self.panes()
            .filter_map(|(_, _, _, pane)| pane.terminal.as_deref())
            .chain(self.detached.iter().map(|entry| entry.terminal.as_str()))
            .collect()
    }

    /// Whether what is known about a program has to stay: it has a place, or may get it back.
    pub fn remembers(&self, terminal: &str) -> bool {
        self.terminals().contains(terminal)
            || self.ended.iter().any(|entry| entry.terminal == terminal)
    }

    /// The same for a workspace, which goes with its last pane.
    pub fn remembers_workspace(&self, id: &str) -> bool {
        let places = self.ended.iter().filter_map(|entry| entry.place.as_ref());
        let there = self.workspaces.iter();
        there
            .chain(places.map(|place| &place.workspace))
            .any(|workspace| workspace.id == id)
    }

    /// The ids of the panes that exist, those of detached agents included.
    pub fn pane_ids(&self) -> HashSet<&str> {
        self.panes()
            .map(|(_, _, id, _)| id)
            .chain(
                self.detached
                    .iter()
                    .filter_map(|entry| entry.pane.as_deref()),
            )
            .collect()
    }

    pub fn pane_mut(&mut self, id: &str) -> Option<&mut Pane> {
        self.workspaces
            .iter_mut()
            .flat_map(|space| &mut space.tabs)
            .find_map(|tab| tab.panes.get_mut(id))
    }

    /// The id that this pane has now.
    pub fn resolve<'a>(&'a self, id: &'a str) -> &'a str {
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

    /// Note that the pane `old` is `new` now. Only the newest are kept.
    pub fn add_moved(&mut self, old: String, new: String) {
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
    pub fn drop_moved_to(&mut self, gone: &HashSet<String>) {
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
    pub fn note_ended(&mut self, last: &Self, terminal: &str, now_ms: u64) {
        let place = last.place_of(terminal);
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

    /// Where the pane of this terminal is.
    pub fn place_of(&self, terminal: &str) -> Option<Place> {
        self.workspaces
            .iter()
            .enumerate()
            .find_map(|(workspace_at, workspace)| {
                let (tab_at, tab, id, pane) =
                    workspace.tabs.iter().enumerate().find_map(|(at, tab)| {
                        let (id, pane) = tab.panes.iter().find(|(_, pane)| pane.has(terminal))?;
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
            })
    }

    /// Gives a terminal its old place again. Those that ended later must be back already.
    pub fn put_back(&mut self, entry: Ended) {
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
        if let Some(space) = self.workspaces.get_mut(at) {
            space.number_panes();
        }
    }

    /// Remove a pane, and its tab and workspace when it was their last.
    pub fn remove_pane(&mut self, id: &str) {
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
