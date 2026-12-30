//! What a person does to the layout, as data.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{pane_id, split_pane_id, workspace_id};
use crate::layout::{
    write_ratio, Closing, Detached, Extra, Layout, Pane, Pending, Space, Split, Tab, Tree,
    Worktree, Writer, RATIO,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Intent {
    /// A program is about to start for `content`, which has no terminal yet. This takes the id of
    /// its pane and notes all that is needed to finish it, whoever does that. The program gets
    /// `op` in the label `apollo.op` and the id in `apollo.pane`.
    Begin {
        op: String,
        content: Box<Pane>,
        to: Spot,
        by: Writer,
        now_ms: u64,
    },
    /// The program of `op` runs in this terminal: it gets its place.
    Started {
        op: String,
        terminal: String,
        now_ms: u64,
    },
    /// A pane without a program, that only one client knows.
    Show {
        content: Box<Pane>,
        to: Spot,
    },
    /// The program of `op` did not start.
    Abort {
        op: String,
    },
    /// Ends every program in it. `layout` is the tree of the tab that stays when a
    /// pane goes, if a client gives the place to another neighbour. It counts only when it has
    /// exactly the panes that are left.
    Close {
        what: What,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<Tree>,
        by: Writer,
        now_ms: u64,
    },
    /// The program goes on without a pane.
    Detach {
        pane: String,
        now_ms: u64,
    },
    /// A program without a pane gets one again.
    Attach {
        terminal: String,
        to: Spot,
        now_ms: u64,
    },
    /// Gives a pane to a program that runs already and that the layout doesn't name.
    Adopt {
        terminal: String,
        content: Box<Pane>,
        to: Spot,
    },
    /// The pane goes. Its program goes on and is not in this layout any more.
    Release {
        pane: String,
    },
    /// `None` takes the name away.
    Rename {
        what: What,
        name: Option<String>,
    },
    MovePane {
        pane: String,
        to: Spot,
    },
    /// `at` is its place among the tabs, counted without it.
    MoveTab {
        tab: String,
        at: usize,
    },
    MoveWorkspace {
        workspace: String,
        at: usize,
    },
    /// The split that has the pane `first` on its first side and `second` on the other.
    Resize {
        first: String,
        second: String,
        #[serde(serialize_with = "write_ratio")]
        ratio: f32,
    },
    Swap {
        one: String,
        other: String,
    },
    /// Changes these fields of a pane; `null` removes one. Not its program, number or name.
    SetPane {
        pane: String,
        fields: Extra,
    },
    /// Not its name, panes or tree.
    SetTab {
        tab: String,
        fields: Extra,
    },
    /// The tree of a tab as a whole. It must have exactly the panes that the tab has.
    Arrange {
        tab: String,
        layout: Tree,
    },
    SetWorkspace {
        workspace: String,
        fields: Extra,
    },
    /// Core said that this program ended by itself.
    /// `kept` when core can give it back: not when it ended without an error.
    Ended {
        terminal: String,
        kept: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<Tree>,
        by: Writer,
        now_ms: u64,
    },
    /// These were in `closing`, and are gone now.
    Gone {
        terminals: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Workspace(String),
    Tab(String),
    Pane(String),
    /// A program without a pane, by its terminal.
    Detached(String),
}

/// Where a pane goes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spot {
    NewWorkspace {
        cwd: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        tab_name: Option<String>,
        #[serde(default)]
        worktree: Option<Worktree>,
        /// What a script called the workspace and the tab: the next program for them finds them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked_for: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_asked_for: Option<String>,
        /// Its place among the workspaces; the end when absent.
        #[serde(default)]
        at: Option<usize>,
    },
    NewTab {
        workspace: String,
        #[serde(default)]
        name: Option<String>,
        /// The client named it after what it starts.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        automatic: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked_for: Option<String>,
        /// Its place among the tabs; the end when absent.
        #[serde(default)]
        at: Option<usize>,
    },
    Beside {
        pane: String,
        split: Split,
        /// The part of the first side.
        #[serde(serialize_with = "write_ratio")]
        ratio: f32,
        /// The new pane is on the first side.
        #[serde(default)]
        before: bool,
    },
    /// In place of the program that this pane has.
    Again { pane: String },
}

impl Spot {
    fn new_workspace(cwd: Option<String>) -> Self {
        Self::NewWorkspace {
            cwd: cwd.unwrap_or_else(|| "/".into()),
            name: None,
            tab_name: None,
            worktree: None,
            asked_for: None,
            tab_asked_for: None,
            at: None,
        }
    }
}

/// The ids that an intent used.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    pub layout: Layout,
    pub made: Made,
    /// End these when the layout is written.
    pub kill: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refused {
    /// It is not there, maybe not any more.
    NotFound(String),
    /// It makes no sense, such as a pane beside itself.
    Invalid(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(what) => write!(f, "{what} is not there"),
            Self::Invalid(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Refused {}

fn not_found(id: &str) -> Refused {
    Refused::NotFound(id.to_owned())
}

impl Layout {
    /// The layout after this. Applied again to a newer layout it does the same there, as long as
    /// what it names is still there.
    pub fn apply(&self, intent: &Intent) -> Result<Done, Refused> {
        let mut layout = self.clone();
        let mut made = Made::default();
        let kill = layout.change(intent, &mut made)?;
        layout.raise_counters();
        layout.number_all();
        Ok(Done { layout, made, kill })
    }

    fn change(&mut self, intent: &Intent, made: &mut Made) -> Result<Vec<String>, Refused> {
        match intent.clone() {
            Intent::Begin {
                op,
                content,
                to,
                by,
                now_ms,
            } => self.begin(op, *content, to, by, now_ms, made)?,
            Intent::Started {
                op,
                terminal,
                now_ms,
            } => return self.started(&op, &terminal, now_ms, made),
            Intent::Show { content, to } => {
                if content.app.is_none() || content.terminal.is_some() {
                    return Err(Refused::Invalid("it needs something to show".into()));
                }
                self.put(None, *content, to, made)?;
            }
            Intent::Abort { op } => drop(self.pending.remove(&op)),
            Intent::Close {
                what,
                layout,
                by,
                now_ms,
            } => return self.close(&what, layout, by, now_ms),
            Intent::Detach { pane, now_ms } => self.detach(&pane, now_ms)?,
            Intent::Attach {
                terminal,
                to,
                now_ms: _,
            } => self.attach(&terminal, to, made)?,
            Intent::Adopt {
                terminal,
                content,
                to,
            } => self.adopt(&terminal, *content, to, made)?,
            Intent::Release { pane } => {
                let pane = self.resolve(&pane).to_owned();
                self.space_of(&pane)?;
                self.remove_pane(&pane);
                self.drop_moved_to(&HashSet::from([pane]));
            }
            Intent::Rename { what, name } => {
                if let What::Tab(id) = &what {
                    self.tab_mut(id)?.automatic = false;
                }
                let name = name.filter(|name| !name.is_empty());
                *self.name_mut(&what)? = name;
            }
            Intent::MovePane { pane, to } => self.move_pane(&pane, to, made)?,
            Intent::MoveTab { tab, at } => {
                let space = self.space_of_tab(&tab)?;
                let from = space.tabs.iter().position(|one| one.id == tab);
                let one = space.tabs.remove(from.ok_or_else(|| not_found(&tab))?);
                space.tabs.insert(at.min(space.tabs.len()), one);
            }
            Intent::MoveWorkspace { workspace, at } => {
                let from = self.workspaces.iter().position(|one| one.id == workspace);
                let one = self
                    .workspaces
                    .remove(from.ok_or_else(|| not_found(&workspace))?);
                self.workspaces.insert(at.min(self.workspaces.len()), one);
            }
            Intent::Resize {
                first,
                second,
                ratio,
            } => {
                let (first, second) = (
                    self.resolve(&first).to_owned(),
                    self.resolve(&second).to_owned(),
                );
                let tab = self.tab_of_pane(&first)?;
                let found = tab.layout.split_between(&first, &second);
                *found.ok_or_else(|| not_found(&second))? = part(ratio)?;
            }
            Intent::Swap { one, other } => self.swap(&one, &other)?,
            Intent::SetPane { pane, fields } => {
                let pane = self.resolve(&pane).to_owned();
                let entry = self.pane_mut(&pane).ok_or_else(|| not_found(&pane))?;
                *entry = with(entry, fields, &["terminal", "number", "label"])?;
            }
            Intent::SetTab { tab, fields } => {
                let entry = self.tab_mut(&tab)?;
                *entry = with(entry, fields, &["id", "name", "root", "layout", "panes"])?;
            }
            Intent::Arrange { tab, layout } => {
                if !self.tab_mut(&tab)?.arrange(layout) {
                    return Err(Refused::Invalid(format!("{tab} has other panes")));
                }
            }
            Intent::SetWorkspace { workspace, fields } => {
                let space = self
                    .space_mut(&workspace)
                    .ok_or_else(|| not_found(&workspace))?;
                *space = with(
                    space,
                    fields,
                    &["id", "name", "tabs", "next_tab", "next_pane"],
                )?;
            }
            Intent::Ended {
                terminal,
                kept,
                layout,
                by,
                now_ms,
            } => {
                let before = self.clone();
                let tab = self
                    .pane_of(&terminal)
                    .and_then(|pane| self.tab_id_of(&pane));
                self.forget(&terminal);
                self.rearrange(tab, layout);
                if kept {
                    self.note_ended(&before, &terminal, now_ms);
                } else {
                    self.closing
                        .insert(terminal.clone(), Closing::new(by, now_ms));
                    return Ok(vec![terminal]);
                }
            }
            Intent::Gone { terminals } => self
                .closing
                .retain(|terminal, _| !terminals.contains(terminal)),
        }
        Ok(Vec::new())
    }

    fn begin(
        &mut self,
        op: String,
        content: Pane,
        to: Spot,
        by: Writer,
        now_ms: u64,
        made: &mut Made,
    ) -> Result<(), Refused> {
        let pane = match &to {
            Spot::NewWorkspace { .. } => {
                let workspace = workspace_id(self.next_ws);
                self.next_ws += 1;
                pane_id(&workspace, 1)
            }
            Spot::NewTab { workspace, .. } => self
                .space_mut(workspace)
                .ok_or_else(|| not_found(workspace))?
                .take_pane_id(),
            Spot::Beside { pane, .. } => {
                let workspace = self.space_of(self.resolve(pane))?.id.clone();
                let space = self.space_mut(&workspace);
                space.ok_or_else(|| not_found(pane))?.take_pane_id()
            }
            Spot::Again { pane } => {
                let pane = self.resolve(pane).to_owned();
                self.space_of(&pane)?;
                pane
            }
        };
        made.pane = Some(pane.clone());
        let begun = Pending {
            pane,
            since_ms: now_ms,
            content: Some(Box::new(content)),
            to: Some(to),
            by: Some(by),
            closed: false,
            extra: Extra::new(),
        };
        self.pending.insert(op, begun);
        Ok(())
    }

    /// Gives the program of `op` its place. A program that runs is never without one.
    pub(crate) fn started(
        &mut self,
        op: &str,
        terminal: &str,
        now_ms: u64,
        made: &mut Made,
    ) -> Result<Vec<String>, Refused> {
        let begun = self.pending.remove(op);
        // Somebody closed it already, or a repair was faster and gave it a place.
        if self.closing.contains_key(terminal) {
            return Ok(vec![terminal.to_owned()]);
        }
        if let Some(pane) = self.pane_of(terminal) {
            self.name_places(&pane, made);
            return Ok(Vec::new());
        }
        // A repair gave up on it. Its label is enough to give it a pane later.
        let begun = begun.ok_or_else(|| not_found(op))?;
        if begun.closed {
            let closing = Closing {
                since_ms: now_ms,
                by: begun.by,
                extra: Extra::new(),
            };
            self.closing.insert(terminal.to_owned(), closing);
            return Ok(vec![terminal.to_owned()]);
        }
        let mut content = begun
            .content
            .map_or_else(|| Pane::new(String::new()), |pane| *pane);
        content.terminal = Some(terminal.to_owned());
        let to = begun.to.unwrap_or_else(|| Spot::Again {
            pane: begun.pane.clone(),
        });
        if let Spot::Again { pane } = &to {
            let pane = self.resolve(pane).to_owned();
            if let Some(entry) = self.pane_mut(&pane) {
                let old = entry.terminal.replace(terminal.to_owned());
                entry.app = None;
                entry.argv = content.argv;
                entry.resume = content.resume;
                let old = old.filter(|old| old != terminal);
                if let (Some(old), Some(by)) = (&old, begun.by) {
                    self.closing.insert(old.clone(), Closing::new(by, now_ms));
                }
                self.name_places(&pane, made);
                return Ok(old.into_iter().collect());
            }
        }
        self.put(Some(begun.pane), content, to, made)?;
        Ok(Vec::new())
    }

    /// Takes a program out of its pane, or from the ones without a pane.
    fn forget(&mut self, terminal: &str) {
        let pane = self.pane_of(terminal);
        if let Some(pane) = &pane {
            self.remove_pane(pane);
        }
        let detached = self.detached.iter().find(|one| one.terminal == terminal);
        let gone = pane
            .into_iter()
            .chain(detached.and_then(|one| one.pane.clone()));
        let gone = gone.collect();
        self.detached.retain(|one| one.terminal != terminal);
        self.drop_moved_to(&gone);
    }

    /// Gives a pane that nothing names its place. A program that runs is never without one: when
    /// the place is gone, it gets a tab of its own.
    fn put(
        &mut self,
        id: Option<String>,
        content: Pane,
        to: Spot,
        made: &mut Made,
    ) -> Result<(), Refused> {
        let runs = content.terminal.is_some();
        let home = id
            .as_deref()
            .and_then(split_pane_id)
            .map(|(home, _)| home.to_owned());
        let to = match to {
            Spot::Beside {
                pane,
                split,
                ratio,
                before,
            } => {
                let pane = self.resolve(&pane).to_owned();
                match (self.pane_mut(&pane).is_some(), &home) {
                    (true, _) => Spot::Beside {
                        pane,
                        split,
                        ratio,
                        before,
                    },
                    (false, Some(home)) if runs => self.own_tab(home, &content),
                    (false, _) => return Err(not_found(&pane)),
                }
            }
            Spot::NewTab { ref workspace, .. } => match (self.space(workspace).is_some(), &home) {
                (true, _) => to,
                (false, Some(home)) if runs => self.own_tab(home, &content),
                (false, _) => return Err(not_found(workspace)),
            },
            Spot::Again { pane } => match &home {
                Some(home) if runs => self.own_tab(home, &content),
                _ => return Err(not_found(&pane)),
            },
            to @ Spot::NewWorkspace { .. } => to,
        };
        let workspace = match &to {
            Spot::NewWorkspace {
                cwd,
                name,
                worktree,
                asked_for,
                at,
                ..
            } => {
                let fresh = home.clone().filter(|home| self.space(home).is_none());
                let workspace = fresh.unwrap_or_else(|| {
                    self.next_ws += 1;
                    workspace_id(self.next_ws - 1)
                });
                let mut space = Space::new(workspace.clone(), cwd.clone());
                space.name.clone_from(name);
                space.worktree.clone_from(worktree);
                space.asked_for.clone_from(asked_for);
                let at = at.unwrap_or(usize::MAX).min(self.workspaces.len());
                self.workspaces.insert(at, space);
                workspace
            }
            Spot::NewTab { workspace, .. } => workspace.clone(),
            Spot::Beside { pane, .. } => self.space_of(pane)?.id.clone(),
            Spot::Again { pane } => return Err(not_found(pane)),
        };
        // In its workspace it keeps its number too.
        let stays = home.as_ref() == Some(&workspace);
        let mine = id.filter(|id| split_pane_id(id).is_some_and(|(home, _)| home == workspace));
        if let Some(mine) = &mine {
            self.reserve(mine);
        }
        let space = self
            .space_mut(&workspace)
            .ok_or_else(|| not_found(&workspace))?;
        let id = mine.unwrap_or_else(|| space.take_pane_id());
        let mut content = content;
        if !stays {
            content.number = 0;
        }
        match to {
            Spot::Beside {
                pane,
                split,
                ratio,
                before,
            } => {
                let ratio = part(ratio)?;
                let tab = space
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.panes.contains_key(&pane));
                let tab = tab.ok_or_else(|| not_found(&pane))?;
                if !tab.layout.put_beside(&pane, &id, split, ratio, before) {
                    return Err(not_found(&pane));
                }
                tab.panes.insert(id.clone(), content);
            }
            Spot::NewWorkspace {
                tab_name,
                tab_asked_for,
                ..
            } => space.add_tab(&id, content, tab_name, false, tab_asked_for, None),
            Spot::NewTab {
                name,
                automatic,
                asked_for,
                at,
                ..
            } => space.add_tab(&id, content, name, automatic, asked_for, at),
            Spot::Again { pane } => return Err(not_found(&pane)),
        }
        self.name_places(&id, made);
        Ok(())
    }

    /// A new tab in this workspace, or the workspace again if it is gone.
    fn own_tab(&self, home: &str, content: &Pane) -> Spot {
        match self.space(home) {
            Some(space) => Spot::NewTab {
                workspace: space.id.clone(),
                name: None,
                automatic: false,
                asked_for: None,
                at: None,
            },
            None => Spot::new_workspace(content.cwd.clone()),
        }
    }

    fn close(
        &mut self,
        what: &What,
        layout: Option<Tree>,
        by: Writer,
        now_ms: u64,
    ) -> Result<Vec<String>, Refused> {
        let ids: HashSet<String> = match what {
            What::Workspace(id) => {
                let space = self.space(id).ok_or_else(|| not_found(id))?;
                let tabs = space.tabs.iter();
                tabs.flat_map(|tab| tab.panes.keys().cloned()).collect()
            }
            What::Tab(id) => self.tab_mut(id)?.panes.keys().cloned().collect(),
            What::Pane(id) => {
                let id = self.resolve(id).to_owned();
                self.pane_mut(&id).ok_or_else(|| not_found(&id))?;
                HashSet::from([id])
            }
            What::Detached(terminal) => {
                if !self.detached.iter().any(|one| one.terminal == *terminal) {
                    return Err(not_found(terminal));
                }
                self.forget(terminal);
                self.closing
                    .insert(terminal.clone(), Closing::new(by, now_ms));
                return Ok(vec![terminal.clone()]);
            }
        };
        let kill: Vec<String> = self
            .panes()
            .filter(|(_, _, id, _)| ids.contains(*id))
            .filter_map(|(_, _, _, pane)| pane.terminal.clone())
            .collect();
        let one_pane = matches!(what, What::Pane(_));
        for pending in self.pending.values_mut() {
            // Nobody wants it any more: it ends as soon as it runs.
            pending.closed |= match &pending.to {
                Some(Spot::NewTab { workspace, .. }) => *what == What::Workspace(workspace.clone()),
                Some(Spot::Beside { pane, .. }) => !one_pane && ids.contains(pane),
                Some(Spot::Again { pane }) => ids.contains(pane),
                Some(Spot::NewWorkspace { .. }) | None => false,
            };
        }
        let tab = match what {
            What::Pane(_) => ids.iter().next().and_then(|id| self.tab_id_of(id)),
            What::Workspace(_) | What::Tab(_) | What::Detached(_) => None,
        };
        for id in &ids {
            self.remove_pane(id);
        }
        for terminal in &kill {
            self.closing
                .insert(terminal.clone(), Closing::new(by.clone(), now_ms));
        }
        self.drop_moved_to(&ids);
        // What starts beside the closed pane goes beside its neighbour.
        let neighbour = tab.as_deref().and_then(|tab| self.tab_mut(tab).ok());
        if let Some(neighbour) = neighbour.map(|tab| tab.root.clone()) {
            for pending in self.pending.values_mut() {
                if let Some(Spot::Beside { pane, .. }) = &mut pending.to {
                    if ids.contains(pane) {
                        pane.clone_from(&neighbour);
                    }
                }
            }
        }
        self.rearrange(tab, layout);
        Ok(kill)
    }

    fn tab_id_of(&self, pane: &str) -> Option<String> {
        let mut panes = self.panes();
        let found = panes.find(|(_, _, id, _)| *id == pane);
        found.map(|(_, tab, _, _)| tab.id.clone())
    }

    fn rearrange(&mut self, tab: Option<String>, layout: Option<Tree>) {
        if let (Some(tab), Some(layout)) = (tab, layout) {
            if let Ok(tab) = self.tab_mut(&tab) {
                tab.arrange(layout);
            }
        }
    }

    fn detach(&mut self, pane: &str, now_ms: u64) -> Result<(), Refused> {
        let pane = self.resolve(pane).to_owned();
        let found = self.panes().find(|(_, _, id, _)| *id == pane);
        let (space, tab, _, entry) = found.ok_or_else(|| not_found(&pane))?;
        let Some(terminal) = entry.terminal.clone() else {
            return Err(Refused::Invalid(format!("{pane} has no program")));
        };
        let detached = Detached {
            pane: Some(pane.clone()),
            workspace: Some(space.id.clone()),
            tab_name: tab.name.clone(),
            since_ms: now_ms,
            label: entry.label.clone(),
            cwd: Some(space.pane_cwd(entry).to_owned()),
            argv: entry.argv.clone(),
            resume: entry.resume.clone(),
            terminal,
            extra: entry.extra.clone(),
        };
        self.remove_pane(&pane);
        self.detached.push(detached);
        Ok(())
    }

    fn attach(&mut self, terminal: &str, to: Spot, made: &mut Made) -> Result<(), Refused> {
        let at = self
            .detached
            .iter()
            .position(|one| one.terminal == terminal);
        let one = self.detached.remove(at.ok_or_else(|| not_found(terminal))?);
        let old = one.pane.clone();
        let mut content = Pane::new(one.terminal);
        content.label = one.label;
        content.cwd = one.cwd;
        content.argv = one.argv;
        content.resume = one.resume;
        content.extra = one.extra;
        self.put(old.clone(), content, to, made)?;
        self.note_moved(old, made.pane.clone());
        Ok(())
    }

    pub(crate) fn adopt(
        &mut self,
        terminal: &str,
        mut content: Pane,
        to: Spot,
        made: &mut Made,
    ) -> Result<(), Refused> {
        if let Some(pane) = self.pane_of(terminal) {
            self.name_places(&pane, made);
            return Ok(());
        }
        if self.closing.contains_key(terminal) {
            return Err(not_found(terminal));
        }
        if self.detached.iter().any(|one| one.terminal == terminal) {
            return self.attach(terminal, to, made);
        }
        content.terminal = Some(terminal.to_owned());
        self.put(None, content, to, made)
    }

    /// Where a program goes that somebody started for this workspace, and maybe for this tab, with
    /// the labels `apollo.space` and `apollo.tab`: beside the last pane of the tab. A name that is
    /// no id makes a new workspace or tab, which the next program for it finds.
    pub fn place_for(&self, workspace: &str, tab: Option<&str>, cwd: Option<String>) -> Spot {
        let asked = |asked_for: &Option<String>, name: &str| asked_for.as_deref() == Some(name);
        let mut spaces = self.workspaces.iter();
        let space = self
            .space(workspace)
            .or_else(|| spaces.find(|space| asked(&space.asked_for, workspace)));
        let Some(space) = space else {
            return Spot::NewWorkspace {
                cwd: cwd.unwrap_or_else(|| "/".into()),
                name: None,
                tab_name: None,
                worktree: None,
                asked_for: Some(workspace.to_owned()),
                tab_asked_for: tab.map(str::to_owned),
                at: None,
            };
        };
        let known = tab.and_then(|name| {
            let mut tabs = space.tabs.iter();
            let by_id = space.tabs.iter().find(|tab| tab.id == name);
            by_id.or_else(|| tabs.find(|tab| asked(&tab.asked_for, name)))
        });
        let last = known.and_then(|tab| tab.layout.panes().last().map(ToString::to_string));
        match last {
            Some(pane) => Spot::Beside {
                pane,
                split: Split::Right,
                ratio: 0.5,
                before: false,
            },
            None => Spot::NewTab {
                workspace: space.id.clone(),
                name: None,
                automatic: false,
                asked_for: tab.map(str::to_owned),
                at: None,
            },
        }
    }

    fn note_moved(&mut self, old: Option<String>, new: Option<String>) {
        if let (Some(old), Some(new)) = (old, new) {
            if old != new {
                self.add_moved(old, new);
            }
        }
    }

    fn move_pane(&mut self, pane: &str, to: Spot, made: &mut Made) -> Result<(), Refused> {
        let pane = self.resolve(pane).to_owned();
        if let Spot::Beside { pane: beside, .. } = &to {
            if self.resolve(beside) == pane {
                return Err(Refused::Invalid("a pane can't be beside itself".into()));
            }
        }
        // Only when the new place is there the old one goes.
        match &to {
            Spot::Beside { pane: beside, .. } => drop(self.space_of(self.resolve(beside))?),
            Spot::NewTab { workspace, .. } => {
                self.space(workspace).ok_or_else(|| not_found(workspace))?;
            }
            Spot::NewWorkspace { .. } => {}
            Spot::Again { .. } => return Err(Refused::Invalid("a pane has a place".into())),
        }
        let space = self.space_of(&pane)?;
        let home = space.id.clone();
        let mut entry = self
            .pane_mut(&pane)
            .ok_or_else(|| not_found(&pane))?
            .clone();
        let cwd = entry
            .cwd
            .take()
            .or_else(|| self.space(&home).map(|space| space.cwd.clone()));
        let last = self
            .space(&home)
            .is_some_and(|space| space.tabs.len() == 1 && space.tabs[0].panes.len() == 1);
        if last && matches!(&to, Spot::NewTab { workspace, .. } if *workspace == home) {
            return Ok(());
        }
        self.remove_pane(&pane);
        entry.cwd = cwd;
        self.put(Some(pane.clone()), entry, to, made)?;
        self.note_moved(Some(pane), made.pane.clone());
        Ok(())
    }

    fn swap(&mut self, one: &str, other: &str) -> Result<(), Refused> {
        let (one, other) = (self.resolve(one).to_owned(), self.resolve(other).to_owned());
        let (home, away) = (
            self.space_of(&one)?.id.clone(),
            self.space_of(&other)?.id.clone(),
        );
        if home != away {
            return Err(Refused::Invalid("the panes are in two workspaces".into()));
        }
        let first = self.tab_of_pane(&one)?.panes.remove(&one);
        let second = self.tab_of_pane(&other)?.panes.remove(&other);
        let space = self.space_mut(&home).ok_or_else(|| not_found(&home))?;
        for tab in &mut space.tabs {
            for (gone, new, entry) in [(&one, &other, &second), (&other, &one, &first)] {
                if tab.layout.panes().contains(&gone.as_str()) {
                    tab.panes
                        .extend(entry.clone().map(|entry| (new.clone(), entry)));
                }
            }
            tab.layout.exchange(&one, &other);
            if !tab.panes.contains_key(&tab.root) {
                let root = if tab.root == one { &other } else { &one };
                tab.root.clone_from(root);
            }
        }
        Ok(())
    }

    fn name_places(&self, pane: &str, made: &mut Made) {
        if let Some((space, tab, id, _)) = self.panes().find(|(_, _, id, _)| *id == pane) {
            *made = Made {
                workspace: Some(space.id.clone()),
                tab: Some(tab.id.clone()),
                pane: Some(id.to_owned()),
            };
        }
    }

    fn name_mut(&mut self, what: &What) -> Result<&mut Option<String>, Refused> {
        match what {
            What::Workspace(id) => Ok(&mut self.space_mut(id).ok_or_else(|| not_found(id))?.name),
            What::Tab(id) => Ok(&mut self.tab_mut(id)?.name),
            What::Pane(id) => {
                let id = self.resolve(id).to_owned();
                Ok(&mut self.pane_mut(&id).ok_or_else(|| not_found(&id))?.label)
            }
            What::Detached(terminal) => {
                let one = self
                    .detached
                    .iter_mut()
                    .find(|one| one.terminal == *terminal);
                Ok(&mut one.ok_or_else(|| not_found(terminal))?.label)
            }
        }
    }

    /// The pane that shows this terminal.
    pub fn pane_of(&self, terminal: &str) -> Option<String> {
        let mut panes = self.panes();
        panes
            .find(|(_, _, _, pane)| pane.has(terminal))
            .map(|(_, _, id, _)| id.to_owned())
    }

    fn space_of(&self, pane: &str) -> Result<&Space, Refused> {
        let found = self.panes().find(|(_, _, id, _)| *id == pane);
        found
            .map(|(space, ..)| space)
            .ok_or_else(|| not_found(pane))
    }

    fn space_of_tab(&mut self, tab: &str) -> Result<&mut Space, Refused> {
        let mut spaces = self.workspaces.iter_mut();
        spaces
            .find(|space| space.tabs.iter().any(|one| one.id == tab))
            .ok_or_else(|| not_found(tab))
    }

    fn tab_mut(&mut self, id: &str) -> Result<&mut Tab, Refused> {
        let mut tabs = self.workspaces.iter_mut().flat_map(|space| &mut space.tabs);
        tabs.find(|tab| tab.id == id).ok_or_else(|| not_found(id))
    }

    fn tab_of_pane(&mut self, pane: &str) -> Result<&mut Tab, Refused> {
        let mut tabs = self.workspaces.iter_mut().flat_map(|space| &mut space.tabs);
        tabs.find(|tab| tab.panes.contains_key(pane))
            .ok_or_else(|| not_found(pane))
    }
}

impl Space {
    fn add_tab(
        &mut self,
        pane: &str,
        content: Pane,
        name: Option<String>,
        automatic: bool,
        asked_for: Option<String>,
        at: Option<usize>,
    ) {
        let tab = Tab {
            id: self.take_tab_id(),
            name: name.filter(|name| !name.is_empty()),
            automatic,
            asked_for,
            root: pane.to_owned(),
            layout: Tree::leaf(pane.to_owned()),
            panes: BTreeMap::from([(pane.to_owned(), content)]),
            extra: Extra::new(),
        };
        self.tabs
            .insert(at.unwrap_or(usize::MAX).min(self.tabs.len()), tab);
    }
}

impl Tree {
    fn has(&self, id: &str) -> bool {
        self.panes().contains(&id)
    }

    /// The ratio of the split that has these two panes on its two sides.
    fn split_between(&mut self, one: &str, other: &str) -> Option<&mut f32> {
        let Self::Split {
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };
        if first.has(one) && second.has(other) {
            return Some(ratio);
        }
        let side = if first.has(one) { first } else { second };
        side.split_between(one, other)
    }

    fn put_beside(
        &mut self,
        beside: &str,
        id: &str,
        split: Split,
        ratio: f32,
        before: bool,
    ) -> bool {
        match self {
            Self::Split { first, second, .. } => {
                first.put_beside(beside, id, split, ratio, before)
                    || second.put_beside(beside, id, split, ratio, before)
            }
            Self::Pane { .. } if self.has(beside) => {
                let old = Box::new(std::mem::replace(self, Self::leaf(String::new())));
                let new = Box::new(Self::leaf(id.to_owned()));
                let (first, second) = if before { (new, old) } else { (old, new) };
                *self = Self::Split {
                    split,
                    ratio,
                    first,
                    second,
                    extra: Extra::new(),
                };
                true
            }
            Self::Pane { .. } => false,
        }
    }

    fn exchange(&mut self, one: &str, other: &str) {
        let renamed = |pane: &mut String| {
            if pane == one {
                other.clone_into(pane);
            } else if pane == other {
                one.clone_into(pane);
            }
        };
        match self {
            Self::Pane { pane, .. } => renamed(pane),
            Self::Split { first, second, .. } => {
                first.exchange(one, other);
                second.exchange(one, other);
            }
        }
    }
}

fn part(ratio: f32) -> Result<f32, Refused> {
    if ratio.is_finite() {
        // Finer than any screen, and the same in both clients.
        return Ok((ratio.clamp(*RATIO.start(), *RATIO.end()) * 1e6).round() / 1e6);
    }
    Err(Refused::Invalid("the ratio is no number".into()))
}

/// `entry` with other fields, except for those that have an intent of their own.
fn with<T: Serialize + for<'de> Deserialize<'de>>(
    entry: &T,
    fields: Extra,
    fixed: &[&str],
) -> Result<T, Refused> {
    let invalid = |error: serde_json::Error| Refused::Invalid(error.to_string());
    let mut value = serde_json::to_value(entry).map_err(invalid)?;
    for (name, field) in fields {
        if fixed.contains(&name.as_str()) {
            return Err(Refused::Invalid(format!("{name} can't be set so")));
        }
        if let Value::Object(value) = &mut value {
            if field.is_null() {
                value.remove(&name);
            } else {
                value.insert(name, field);
            }
        }
    }
    serde_json::from_value(value).map_err(invalid)
}
