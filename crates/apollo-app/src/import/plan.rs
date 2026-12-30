//! What an import makes out of a saved session: the workspaces that go into
//! the layout, and what has to run in their panes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use apollo_agents::resume::{self, Conversation, CONVERSATION_LABEL, PID_LABEL, RESUME_LABEL};
use apollo_agents::{Agent, Os};

use crate::agent_resume::{self, AgentSessionRef, PersistedAgentSession, ReportedAgentResume};
use crate::persist::{
    DetachedAgentSnapshot, DirectionSnapshot, LayoutSnapshot, PaneSnapshot, SessionSnapshot,
    TabSnapshot, WorkspaceSnapshot,
};
use crate::shared::apply::View;
use crate::shared::conversation::{self, NOBODY};
use crate::shared::layout::{Detached, Extra, Layout, Pane, Space, Split, Tab, Tree, Worktree};
use crate::workspace::{
    encode_public_number, public_pane_id_for_number, public_tab_id_for_number,
    public_workspace_number,
};

/// A name that a person gave to an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AgentName {
    pub name: String,
    pub kind: String,
    pub session: Option<String>,
}

/// A terminal to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NewTerminal {
    /// Stands for the terminal in `spaces` and `detached`.
    pub key: String,
    /// The workspace or background agent of the old session that it belongs to.
    pub from: String,
    pub workspace: String,
    pub tab: String,
    pub pane: String,
    pub cwd: PathBuf,
    pub session: Option<PersistedAgentSession>,
    /// The command that starts the agent of `session` as it was started, without the
    /// conversation. `None` when nobody can tell, or when it can't be done again.
    pub start: Option<Vec<String>>,
    pub resume: Option<ReportedAgentResume>,
    pub name: Option<AgentName>,
}

/// The words of an agent that runs in a pane of the old server, and its moved folder if that can
/// be read.
pub(super) type CommandLine = (Vec<String>, Option<String>);

impl NewTerminal {
    fn conversation(&self) -> Option<Conversation> {
        let session = self.session.as_ref()?;
        Conversation::new(
            Agent::from_label(&session.agent)?,
            &session.session_ref.value,
        )
    }

    /// How its agent goes on as it was started, with no other rights.
    pub(super) fn agent(&self) -> Option<Vec<String>> {
        if let Some(resume) = &self.resume {
            return Some(resume.argv.clone());
        }
        resume::resume(&self.conversation()?, self.start.as_ref()?)
    }

    /// The same as the agent itself would have told it on its terminal.
    pub(super) fn agent_labels(&self) -> BTreeMap<&'static str, String> {
        if self.agent().is_none() {
            return BTreeMap::new();
        }
        if let Some(resume) = &self.resume {
            let label = conversation::given_label(&resume.agent, NOBODY, &resume.argv);
            return BTreeMap::from([(RESUME_LABEL, label)]);
        }
        let Some(conversation) = self.conversation() else {
            return BTreeMap::new();
        };
        let start = self.start.as_deref();
        let (label, _) = resume::resume_label(conversation.agent(), &NOBODY, start);
        BTreeMap::from([
            (CONVERSATION_LABEL, conversation.to_string()),
            (PID_LABEL, NOBODY.pid.to_string()),
            (RESUME_LABEL, label),
        ])
    }

    /// The command that opens its conversation, if only without the options of its agent.
    pub(super) fn command(&self) -> Option<Vec<String>> {
        let plain = || {
            let session = self.session.as_ref()?;
            let plain = agent_resume::plan(&session.source, &session.agent, &session.session_ref);
            plain.map(|plan| plan.argv)
        };
        self.agent().or_else(plain)
    }
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Plan {
    pub spaces: Vec<Space>,
    pub detached: Vec<Detached>,
    pub terminals: Vec<NewTerminal>,
    /// The number after the last new workspace.
    pub next_ws: usize,
    /// What comes from where: the old workspace or background agent, and its new id.
    pub made: BTreeMap<String, String>,
    /// Where the old window looked.
    pub view: View,
    /// Workspaces and background agents that an import made before.
    pub known: usize,
    /// What can't be brought, one line each.
    pub missing: Vec<String>,
}

/// Plans what is not in `known` yet. `is_folder` says whether a folder is there, and
/// `command_line` how an agent runs in a pane of the old server.
pub(super) fn plan(
    old: &SessionSnapshot,
    layout: &Layout,
    known: &HashSet<String>,
    is_folder: impl Fn(&Path) -> bool,
    command_line: impl Fn(&str, &str) -> Option<CommandLine>,
) -> Plan {
    let mut maker = Maker {
        plan: Plan {
            next_ws: layout.next_ws,
            ..Plan::default()
        },
        conversations: HashSet::new(),
        names: HashSet::new(),
        is_folder: &is_folder,
        command_line: &command_line,
    };
    let mut ids = HashMap::new();
    for (at, space) in old.workspaces.iter().enumerate() {
        let from = space.id.clone().unwrap_or_else(|| format!("#{}", at + 1));
        if known.contains(&from) {
            maker.plan.known += 1;
            continue;
        }
        let id = maker.space(space, &from);
        if old.active == Some(at) {
            maker.plan.view.workspace = Some(id.clone());
        }
        ids.insert(from, id);
    }
    for agent in &old.detached_agents {
        let place = agent
            .origin_public_pane_id
            .clone()
            .unwrap_or_else(|| format!("#{}", agent.pane_id));
        let from = format!("agent {place}");
        if known.contains(&from) {
            maker.plan.known += 1;
            continue;
        }
        maker.detached(agent, from, &ids);
    }
    maker.plan
}

struct Maker<'a> {
    plan: Plan,
    /// The conversations that a pane has already. The first one keeps it, as after a restart.
    conversations: HashSet<String>,
    names: HashSet<String>,
    is_folder: &'a dyn Fn(&Path) -> bool,
    command_line: &'a dyn Fn(&str, &str) -> Option<CommandLine>,
}

impl Maker<'_> {
    /// The old id if it was never used here, else the next free one.
    fn workspace_id(&mut self, old: Option<&str>) -> String {
        let number = old
            .and_then(public_workspace_number)
            .filter(|number| *number >= self.plan.next_ws)
            .unwrap_or(self.plan.next_ws);
        self.plan.next_ws = number + 1;
        format!("w{}", encode_public_number(number))
    }

    fn space(&mut self, old: &WorkspaceSnapshot, from: &str) -> String {
        let id = self.workspace_id(old.id.as_deref());
        let mut space = Space::new(id.clone(), text(&old.identity_cwd));
        space.name.clone_from(&old.custom_name);
        space.worktree = old.worktree_space.as_ref().map(|worktree| Worktree {
            key: worktree.key.clone(),
            label: worktree.label.clone(),
            repo_root: text(&worktree.repo_root),
            checkout_path: text(&worktree.checkout_path),
            is_linked_worktree: worktree.is_linked_worktree,
            extra: Extra::new(),
        });
        let after = |numbers: Option<usize>, next: usize| next.max(numbers.unwrap_or(0) + 1);
        space.next_pane = after(
            old.public_pane_numbers.values().copied().max(),
            old.next_public_pane_number,
        );
        space.next_tab = after(
            old.public_tab_numbers.iter().copied().max(),
            old.next_public_tab_number,
        );
        for (at, tab) in old.tabs.iter().enumerate() {
            let number = old.public_tab_numbers.get(at).copied();
            let tab_id = match number {
                Some(number) => public_tab_id_for_number(&id, number),
                None => space.take_tab_id(),
            };
            let tab = self.tab(old, tab, tab_id, &mut space, from);
            if at == old.active_tab {
                self.plan.view.tabs.push(tab.id.clone());
            }
            space.tabs.push(tab);
        }
        self.plan.made.insert(from.to_owned(), id.clone());
        self.plan.spaces.push(space);
        id
    }

    fn tab(
        &mut self,
        workspace: &WorkspaceSnapshot,
        old: &TabSnapshot,
        id: String,
        space: &mut Space,
        from: &str,
    ) -> Tab {
        let mut raw = Vec::new();
        collect(&old.layout, &mut raw);
        let ids: HashMap<u32, String> = raw
            .iter()
            .map(|pane| {
                let known = workspace.public_pane_numbers.get(pane);
                let id = match known {
                    Some(number) => public_pane_id_for_number(&space.id, *number),
                    None => space.take_pane_id(),
                };
                (*pane, id)
            })
            .collect();
        let mut panes = BTreeMap::new();
        for pane in &raw {
            let pane_id = &ids[pane];
            let mut entry = Pane::new(pane_id.clone());
            let nothing;
            let saved = match old.panes.get(pane) {
                Some(saved) => saved,
                None => {
                    nothing = empty_pane(&workspace.identity_cwd);
                    &nothing
                }
            };
            entry.label.clone_from(&saved.label);
            entry.cwd = Some(text(&saved.cwd)).filter(|cwd| *cwd != space.cwd);
            panes.insert(pane_id.clone(), entry);
            let place = title(workspace, pane_id);
            let old = workspace
                .id
                .as_deref()
                .zip(workspace.public_pane_numbers.get(pane));
            let old = old.map(|(space, number)| public_pane_id_for_number(space, *number));
            self.terminal(
                saved,
                &place,
                old.as_deref(),
                NewTerminal {
                    key: pane_id.clone(),
                    from: from.to_owned(),
                    workspace: space.id.clone(),
                    tab: id.clone(),
                    pane: pane_id.clone(),
                    cwd: saved.cwd.clone(),
                    session: None,
                    start: None,
                    resume: None,
                    name: None,
                },
            );
        }
        let find = |pane: Option<u32>| {
            pane.and_then(|pane| ids.get(&pane))
                .or_else(|| ids.get(raw.first()?))
                .cloned()
        };
        if let Some(focused) = find(old.focused) {
            self.plan.view.panes.push(focused);
        }
        if old.zoomed {
            self.plan.view.zoomed.push(id.clone());
        }
        Tab {
            id,
            name: old.custom_name.clone(),
            automatic: false,
            asked_for: None,
            root: find(old.root_pane).unwrap_or_default(),
            layout: tree(&old.layout, &ids),
            panes,
            extra: Extra::new(),
        }
    }

    fn detached(
        &mut self,
        old: &DetachedAgentSnapshot,
        from: String,
        spaces: &HashMap<String, String>,
    ) {
        // Its workspace has another id now, or none when it was closed.
        let place = old.origin_public_pane_id.as_deref().and_then(|pane| {
            let (workspace, number) = pane.split_once(':')?;
            let workspace = spaces.get(workspace)?;
            Some((workspace.clone(), format!("{workspace}:{number}")))
        });
        let (workspace, pane) = place.unzip();
        self.plan.detached.push(Detached {
            terminal: from.clone(),
            pane: pane.clone(),
            workspace: workspace.clone(),
            tab_name: old.origin_tab_label.clone(),
            since_ms: old.detached_at_unix_ms,
            app: None,
            label: old.pane.label.clone(),
            // v0.5.8 did not keep what its pane was.
            right_click: Pane::default().right_click,
            plugin: None,
            cwd: Some(text(&old.pane.cwd)),
            argv: None,
            resume: None,
            extra: Extra::new(),
        });
        self.terminal(
            &old.pane,
            "a background agent",
            old.origin_public_pane_id.as_deref(),
            NewTerminal {
                key: from.clone(),
                from: from.clone(),
                workspace: workspace.unwrap_or_else(|| "detached".into()),
                tab: "detached".into(),
                pane: pane.clone().unwrap_or_default(),
                cwd: old.pane.cwd.clone(),
                session: None,
                start: None,
                resume: None,
                name: None,
            },
        );
        self.plan.made.insert(from, pane.unwrap_or_default());
    }

    /// `old` is the id of the pane in the old server.
    fn terminal(
        &mut self,
        saved: &PaneSnapshot,
        place: &str,
        old: Option<&str>,
        mut new: NewTerminal,
    ) {
        if !(self.is_folder)(&saved.cwd) {
            self.plan.missing.push(format!(
                "{place}: the folder {} is gone; the pane waits until it is there again",
                saved.cwd.display()
            ));
        }
        let session = saved.agent_session.as_ref().and_then(|session| {
            agent_resume::session_ref_from_snapshot(
                &session.source,
                &session.agent,
                session.kind,
                &session.value,
            )
        });
        let resume = saved
            .agent_resume
            .as_ref()
            .filter(|resume| agent_resume::validate_resume_argv(&resume.argv).is_ok())
            .map(|resume| ReportedAgentResume {
                source: resume.source.clone(),
                agent: resume.agent.clone(),
                argv: resume.argv.clone(),
            });
        let plan = resume
            .as_ref()
            .map(|resume| resume.plan(&saved.cwd))
            .or_else(|| {
                let session = session.as_ref()?;
                agent_resume::plan(&session.source, &session.agent, &session.session_ref)
            });
        new.name = name(saved).filter(|name| self.names.insert(name.name.clone()));
        let agent = plan
            .as_ref()
            .map(|plan| plan.agent.clone())
            .or_else(|| new.name.as_ref().map(|name| name.kind.clone()));
        match plan {
            Some(plan) if self.conversations.insert(plan.dedupe_key.clone()) => {
                let runs = old
                    .filter(|_| resume.is_none())
                    .and_then(|pane| (self.command_line)(&plan.agent, pane));
                new.start = started_as(&plan.agent, saved, runs);
                new.session = session;
                new.resume = resume;
            }
            Some(plan) => self.plan.missing.push(format!(
                "{place}: another pane goes on with this conversation of {}",
                plan.agent
            )),
            None => {
                if let Some(agent) = agent {
                    self.plan
                        .missing
                        .push(format!("{place}: the conversation of {agent} is not known"));
                }
            }
        }
        self.plan.terminals.push(new);
    }
}

/// The old server never saved what a person typed, only what it started itself.
fn started_as(agent: &str, saved: &PaneSnapshot, runs: Option<CommandLine>) -> Option<Vec<String>> {
    let agent = Agent::from_label(agent)?;
    let saved = || {
        let argv = saved.launch_argv.clone()?;
        resume::runs(agent, &argv).then_some((argv, None))
    };
    let (argv, folder) = runs.or_else(saved)?;
    // Without a word about its folder, it is the usual one.
    resume::start_again(
        agent,
        Os::HERE,
        &argv,
        folder.as_deref().unwrap_or_default(),
    )
}

fn name(saved: &PaneSnapshot) -> Option<AgentName> {
    let valid = |name: &String| crate::app::validate_agent_name(name).is_ok();
    if let (Some(name), Some(kind)) = (&saved.agent_name, &saved.managed_agent_kind) {
        return Some(AgentName {
            name: name.clone(),
            kind: kind.clone(),
            session: None,
        })
        .filter(|given| valid(&given.name));
    }
    let alias = saved.unmanaged_alias.as_ref()?;
    let value = |session: &AgentSessionRef| session.value.clone();
    Some(AgentName {
        name: alias.name.clone(),
        kind: alias.owner.clone(),
        session: alias.session_ref.as_ref().map(value),
    })
}

/// How a person knows a pane: the workspace's name and the pane's id there.
fn title(workspace: &WorkspaceSnapshot, pane: &str) -> String {
    let name = workspace
        .custom_name
        .clone()
        .unwrap_or_else(|| crate::workspace::fallback_label_from_cwd(&workspace.identity_cwd));
    format!("{name}, {pane}")
}

fn empty_pane(cwd: &Path) -> PaneSnapshot {
    PaneSnapshot {
        cwd: cwd.to_owned(),
        label: None,
        agent_name: None,
        unmanaged_alias: None,
        managed_agent_kind: None,
        agent_session: None,
        agent_resume: None,
        launch_argv: None,
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn collect(node: &LayoutSnapshot, panes: &mut Vec<u32>) {
    match node {
        LayoutSnapshot::Pane(pane) => panes.push(*pane),
        LayoutSnapshot::Split { first, second, .. } => {
            collect(first, panes);
            collect(second, panes);
        }
    }
}

fn tree(node: &LayoutSnapshot, ids: &HashMap<u32, String>) -> Tree {
    match node {
        LayoutSnapshot::Pane(pane) => Tree::leaf(ids[pane].clone()),
        LayoutSnapshot::Split {
            direction,
            ratio,
            first,
            second,
        } => Tree::Split {
            split: match direction {
                DirectionSnapshot::Horizontal => Split::Right,
                DirectionSnapshot::Vertical => Split::Down,
            },
            ratio: *ratio,
            first: Box::new(tree(first, ids)),
            second: Box::new(tree(second, ids)),
            extra: Extra::new(),
        },
    }
}

impl Plan {
    pub(super) fn is_empty(&self) -> bool {
        self.made.is_empty()
    }

    /// The layout with everything new, once the terminals run. `terminals` has the terminal of
    /// each key.
    pub(super) fn put_into(&self, layout: &mut Layout, terminals: &HashMap<String, String>) {
        layout.next_ws = layout.next_ws.max(self.next_ws);
        for space in &self.spaces {
            let mut space = space.clone();
            for pane in space.tabs.iter_mut().flat_map(|tab| tab.panes.values_mut()) {
                if let Some(terminal) = pane.terminal.as_ref().and_then(|key| terminals.get(key)) {
                    pane.terminal = Some(terminal.clone());
                }
            }
            space.number_panes();
            layout.workspaces.push(space);
        }
        for agent in &self.detached {
            let mut agent = agent.clone();
            if let Some(terminal) = terminals.get(&agent.terminal) {
                agent.terminal.clone_from(terminal);
            }
            if let Some(pane) = &agent.pane {
                layout.reserve(pane);
            }
            layout.detached.push(agent);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    /// Nothing is known about what runs in the old server.
    fn plan(
        old: &SessionSnapshot,
        layout: &Layout,
        known: &HashSet<String>,
        is_folder: impl Fn(&Path) -> bool,
    ) -> Plan {
        super::plan(old, layout, known, is_folder, |_, _| None)
    }

    fn snapshot(value: Value) -> SessionSnapshot {
        crate::persist::parse_snapshot(&value.to_string()).unwrap()
    }

    /// Two workspaces with a split, a named agent, a pane without its folder, and an agent in the
    /// background.
    fn saved() -> SessionSnapshot {
        let claude = |id: &str| json!({"source": "apollo:claude", "agent": "claude", "kind": "id", "value": id});
        let split = json!({"Split": {"direction": "Vertical", "ratio": 0.3,
            "first": {"Pane": 7}, "second": {"Pane": 9}}});
        snapshot(json!({
            "version": 3, "active": 1, "selected": 1,
            "workspaces": [{
                "id": "w1", "custom_name": "shop", "identity_cwd": "/work/shop",
                "public_pane_numbers": {"7": 2, "9": 5}, "next_public_pane_number": 8,
                "public_tab_numbers": [3], "next_public_tab_number": 4, "active_tab": 0,
                "tabs": [{"custom_name": "code", "zoomed": true, "focused": 9, "root_pane": 7,
                    "layout": split,
                    "panes": {
                        "7": {"cwd": "/work/shop", "label": "left", "agent_session": claude("s1"),
                              "unmanaged_alias": {"name": "builder", "owner": "claude"}},
                        "9": {"cwd": "/gone", "agent_session": claude("s1")}}}]
            }, {
                "id": "w4", "identity_cwd": "/work/api",
                "tabs": [{"layout": {"Pane": 1}, "zoomed": false, "panes": {
                    "1": {"cwd": "/work/api/src", "agent_name": "tester",
                          "managed_agent_kind": "codex"}}}]
            }],
            "detached_agents": [{
                "pane_id": 12, "origin_public_pane_id": "w4:p3", "origin_workspace_id": "w4",
                "origin_tab_label": "later", "detached_at_unix_ms": 77,
                "pane": {"cwd": "/work/api", "agent_resume":
                    {"source": "custom:x", "agent": "x", "argv": ["x", "--continue"]}}
            }]
        }))
    }

    fn there(path: &Path) -> bool {
        path != Path::new("/gone")
    }

    #[test]
    fn a_session_keeps_its_ids_names_splits_and_folders_in_an_empty_layout() {
        let plan = plan(&saved(), &Layout::default(), &HashSet::new(), there);
        let mut layout = Layout::default();
        let terminals: HashMap<String, String> = plan
            .terminals
            .iter()
            .enumerate()
            .map(|(at, new)| (new.key.clone(), format!("t{}", at + 1)))
            .collect();
        plan.put_into(&mut layout, &terminals);
        let value = serde_json::to_value(&layout).unwrap();
        // Nothing is left out when it is read again.
        assert_eq!(Layout::read(value.clone()).unwrap(), layout);
        assert_eq!(value["next_ws"], 5);
        let shop = &value["workspaces"][0];
        assert_eq!((&shop["id"], &shop["name"]), (&json!("w1"), &json!("shop")));
        assert_eq!(
            (&shop["next_tab"], &shop["next_pane"]),
            (&json!(4), &json!(8))
        );
        assert_eq!(
            shop["tabs"][0],
            json!({"id": "w1:t3", "name": "code", "root": "w1:p2",
                "layout": {"split": "down", "ratio": 0.3,
                    "first": {"pane": "w1:p2"}, "second": {"pane": "w1:p5"}},
                "panes": {
                    "w1:p2": {"terminal": "t1", "number": 1, "label": "left", "right_click": "apollo",
                              "plugin": null},
                    "w1:p5": {"terminal": "t2", "number": 2, "label": null, "right_click": "apollo",
                              "plugin": null, "cwd": "/gone"}}})
        );
        assert_eq!(
            value["workspaces"][1]["tabs"][0]["panes"]["w4:p1"]["terminal"],
            "t3"
        );
        assert_eq!(
            value["detached"],
            json!([{"terminal": "t4", "pane": "w4:p3", "workspace": "w4", "tab_name": "later",
                "since_ms": 77, "cwd": "/work/api"}])
        );
        assert_eq!(plan.view.workspace.as_deref(), Some("w4"));
        assert_eq!(plan.view.panes, ["w1:p5", "w4:p1"]);
        assert_eq!(plan.view.zoomed, ["w1:t3"]);
    }

    #[test]
    fn agents_bring_their_name_and_one_pane_the_conversation() {
        let plan = plan(&saved(), &Layout::default(), &HashSet::new(), there);
        let [first, second, third, background] = plan.terminals.as_slice() else {
            panic!("{plan:?}");
        };
        assert_eq!(first.session.as_ref().unwrap().session_ref.value, "s1");
        assert_eq!(first.name.as_ref().unwrap().name, "builder");
        assert_eq!((&second.session, &second.resume), (&None, &None));
        assert_eq!(third.name.as_ref().unwrap().kind, "codex");
        assert_eq!(
            background.resume.as_ref().unwrap().argv,
            ["x", "--continue"]
        );
        assert_eq!(
            plan.missing,
            [
                "shop, w1:p5: the folder /gone is gone; the pane waits until it is there again",
                "shop, w1:p5: another pane goes on with this conversation of claude",
                "api, w4:p1: the conversation of codex is not known",
            ]
        );
    }

    #[test]
    fn an_agent_goes_on_only_as_it_was_started() {
        fn words(line: &str) -> Vec<String> {
            line.split(' ').map(str::to_owned).collect()
        }
        // `launched` is what the old server saved, `runs` what runs there now.
        let agent = |launched: Option<&str>, runs: Option<&str>| {
            let mut old = saved();
            let pane = old.workspaces[0].tabs[0].panes.get_mut(&7).unwrap();
            pane.launch_argv = launched.map(words);
            let command_line = |agent: &str, pane: &str| {
                assert_eq!(agent, "claude");
                let line = runs.filter(|_| pane == "w1:p2")?;
                Some((words(line), None))
            };
            let plan = super::plan(
                &old,
                &Layout::default(),
                &HashSet::new(),
                there,
                command_line,
            );
            let first = &plan.terminals[0];
            let goes_on = first.agent().is_some();
            (goes_on, first.command().unwrap().join(" "))
        };
        let plan = "claude --permission-mode plan";
        let as_it_was = (true, format!("{plan} --resume s1"));
        let plain = |goes_on| (goes_on, "claude --resume s1".to_owned());
        assert_eq!(agent(None, Some(&format!("{plan} go"))), as_it_was);
        assert_eq!(agent(Some(plan), None), as_it_was);
        assert_eq!(agent(Some("claude --verbose"), Some(plan)), as_it_was);
        assert_eq!(agent(None, Some("claude")), plain(true));
        for (launched, runs) in [
            (None, None),
            (Some("just dev"), None),
            (Some("claude --unknown"), None),
            (Some("claude"), Some("claude --unknown")),
        ] {
            assert_eq!(agent(launched, runs), plain(false), "{launched:?} {runs:?}");
        }
    }

    #[test]
    fn ids_that_were_used_here_are_not_used_again() {
        let layout = Layout {
            next_ws: 3,
            ..Layout::default()
        };
        let plan = plan(&saved(), &layout, &HashSet::new(), there);
        let ids: Vec<_> = plan.spaces.iter().map(|space| space.id.as_str()).collect();
        assert_eq!(ids, ["w3", "w4"]);
        assert_eq!(plan.spaces[0].tabs[0].root, "w3:p2");
        assert_eq!(plan.made["w1"], "w3");
        assert_eq!(plan.detached[0].pane.as_deref(), Some("w4:p3"));
    }

    #[test]
    fn what_was_made_before_is_not_made_again() {
        let known = HashSet::from(["w1".to_owned(), "agent w4:p3".to_owned()]);
        let some = plan(&saved(), &Layout::default(), &known, there);
        assert_eq!(
            (some.spaces.len(), some.detached.len(), some.known),
            (1, 0, 2)
        );
        let known = some.made.keys().cloned().chain(known).collect();
        let none = plan(&saved(), &Layout::default(), &known, there);
        assert!(none.is_empty() && none.terminals.is_empty());
        assert_eq!(none.known, 3);
    }

    #[test]
    fn a_session_from_before_tabs_and_ids_comes_too() {
        let old = include_str!("../../tests/fixtures/session/legacy-pre-tabs-v2.json");
        let old = crate::persist::parse_snapshot(old).unwrap();
        let plan = plan(&old, &Layout::default(), &HashSet::new(), |_| true);
        assert_eq!(plan.spaces.len(), old.workspaces.len());
        assert!(plan.made.contains_key("#1"));
        let mut layout = Layout::default();
        plan.put_into(&mut layout, &HashMap::new());
        let read = Layout::read(serde_json::to_value(&layout).unwrap()).unwrap();
        assert_eq!(read.panes().count(), plan.terminals.len());
    }
}
