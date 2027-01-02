//! The last that this window saw of each machine, so that it can show that after a start while the
//! machine is away. It is only shown: `reach` has such a machine as away, and
//! [`ClientShellState::look_at_layouts`] leaves it out. The file has only what the rows show. What
//! programs were started with can have a password in it, and so can a title that they give themselves.
//! None of that is here: a name is one that a person gave, or else the kind of the program.

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, TryLockError};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::protocol::endpoint::{EndpointSnapshot, FarAgent, SessionFacts, SharedLayout, Starter};

const VERSION: u32 = 3;
const MAX_BYTES: u64 = 8 << 20;
/// What changes meanwhile waits for so long.
const PAUSE: Duration = Duration::from_secs(60);
/// After a write that did not work, twice as long each time.
const TRY_AGAIN: Duration = Duration::from_secs(10);
const LOCK: &str = ".lock";
/// In the names of the files, so that none of another form is ever read.
const FORM: &str = "seen3";

#[derive(Serialize, Deserialize)]
struct Kept {
    #[serde(flatten)]
    about: About,
    target: String,
    session: String,
    snapshot: EndpointSnapshot,
}

#[derive(Serialize, Deserialize)]
struct About {
    version: u32,
    /// When the machine was there last.
    seen_ms: u64,
    /// When these rows came from it.
    came_ms: u64,
}

impl About {
    /// Whether another window has later rows.
    fn is_later_than(&self, own: &Self) -> bool {
        // One from a time to come is from a clock that was wrong.
        let is_sane = self.version == VERSION && self.seen_ms.max(self.came_ms) <= crate::app::local_unix_ms();
        is_sane && (self.came_ms, self.seen_ms) > (own.came_ms, own.seen_ms)
    }
}

/// A machine as it was.
pub(super) struct Seen {
    pub(super) at: Instant,
    pub(super) snapshot: Box<ClientShellSnapshot>,
    pub(super) facts: Option<SessionFacts>,
}

struct Written {
    at: Instant,
    /// Whether the machine was there then.
    was_there: bool,
    /// How often it did not work since it last did.
    failed: u32,
}

#[derive(Default)]
pub(super) struct LastSeen {
    written: HashMap<ClientEndpointId, Written>,
}

/// Each local server has machines of its own, so each has a folder.
fn folder(preferences: &Path) -> PathBuf {
    preferences.with_extension("machines")
}

fn file(preferences: &Path, id: &ProfileId) -> PathBuf {
    folder(preferences).join(format!("{id}.{FORM}.json"))
}

/// None for a file that is too long or no file at all.
fn content(path: &Path) -> Option<Vec<u8>> {
    let about = std::fs::metadata(path).ok()?;
    (about.is_file() && about.len() <= MAX_BYTES).then(|| std::fs::read(path).ok())?
}

/// None for a file that is damaged, or about another computer: it is as if there was none.
pub(super) fn read(preferences: &Path, profile: &SavedSshEndpoint) -> Option<Seen> {
    let kept: Kept = serde_json::from_slice(&content(&file(preferences, &profile.id))?).ok()?;
    if kept.about.version != VERSION || kept.target != profile.target || kept.session != profile.session {
        return None;
    }
    let ago = crate::app::local_unix_ms().saturating_sub(kept.about.seen_ms);
    let now = Instant::now();
    Some(Seen {
        // Some systems have no time before their start.
        at: now.checked_sub(Duration::from_millis(ago)).unwrap_or(now),
        snapshot: Box::new(kept.snapshot.core),
        facts: kept.snapshot.session_facts,
    })
}

/// Whole or not at all. One window writes at a time, and none replaces what another saw later. What
/// is lost when the power goes is a damaged file, so nobody waits for the disk.
fn write(path: &Path, kept: &Kept, waits: bool) -> std::io::Result<()> {
    let mut text = serde_json::to_vec(kept)?;
    if text.len() as u64 > MAX_BYTES {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    let folder = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(folder)?;
    let _turn = turn(&folder.join(LOCK), waits)?;
    let there = content(path).and_then(|there| serde_json::from_slice::<Kept>(&there).ok());
    let there = there.filter(|there| (&there.target, &there.session) == (&kept.target, &kept.session));
    if let Some(mut there) = there.filter(|there| there.about.is_later_than(&kept.about)) {
        if there.about.seen_ms >= kept.about.seen_ms {
            return Ok(());
        }
        // Its rows are the later ones, and this window saw the machine last.
        there.about.seen_ms = kept.about.seen_ms;
        text = serde_json::to_vec(&there)?;
    }
    let beside = path.with_extension(format!("{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&beside);
    let written = crate::platform::create_private_state_file(&beside)
        .and_then(|mut file| file.write_all(&text))
        .and_then(|()| crate::platform::replace_file(&beside, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

fn turn(lock: &Path, waits: bool) -> std::io::Result<File> {
    let mut options = File::options();
    options.create(true).append(true).read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(lock)?;
    for _ in 0..if waits { 50 } else { 1 } {
        match file.try_lock() {
            Err(TryLockError::WouldBlock) if waits => std::thread::sleep(Duration::from_millis(4)),
            Err(TryLockError::WouldBlock) => {}
            // Some folders on other computers know no locks.
            Ok(()) | Err(TryLockError::Error(_)) => return Ok(file),
        }
    }
    Err(std::io::ErrorKind::WouldBlock.into())
}

impl Written {
    fn is_due(&self, now: Instant, is_there: bool, is_news: bool, ends: bool) -> bool {
        let since = now.saturating_duration_since(self.at);
        match self.failed {
            0 if self.was_there && (ends || !is_there) => true,
            0 => is_there && is_news && since >= PAUSE,
            failed => ends || since >= TRY_AGAIN * 2u32.pow(failed.min(6) - 1),
        }
    }
}

impl ClientShellState {
    /// Writes what is new, seldom, and what it was when a machine goes away or the window ends.
    pub(crate) fn keep_last_seen(&mut self, now: Instant, ends: bool) {
        let Some(preferences) = self.config.preferences_path.as_deref() else {
            return;
        };
        for endpoint in &mut self.endpoints {
            let ClientEndpointId::Ssh(id) = &endpoint.endpoint_id else {
                continue;
            };
            if endpoint.is_remembered || endpoint.status == ClientEndpointStatus::Disabled {
                continue;
            }
            let (Some(snapshot), Some(target)) =
                (endpoint.snapshot.as_deref(), self.machine_targets.get(&endpoint.endpoint_id))
            else {
                continue;
            };
            let is_there = endpoint.reach() == ClientEndpointStatus::Online;
            let last = self.last_seen.written.get(&endpoint.endpoint_id);
            if last.is_some_and(|last| !last.is_due(now, is_there, endpoint.is_news, ends)) {
                continue;
            }
            let time = |at: Option<Instant>| {
                let ago = at.map_or(Duration::ZERO, |at| at.elapsed());
                crate::app::local_unix_ms().saturating_sub(ago.as_millis() as u64)
            };
            let (seen_ms, came_ms) = (time(endpoint.away_since), time(endpoint.facts_received_at));
            let kept = Kept {
                about: About { version: VERSION, seen_ms, came_ms },
                target: target.clone(),
                session: endpoint.session.clone().unwrap_or_default(),
                snapshot: EndpointSnapshot {
                    core: rows(snapshot, endpoint.facts.as_deref()),
                    session_facts: endpoint.facts.as_deref().map(|seen| facts(seen, snapshot)),
                },
            };
            let failed = match write(&file(preferences, id), &kept, ends) {
                Ok(()) => 0,
                Err(error) => {
                    tracing::debug!("what a machine showed last is not kept: {:?}", error.kind());
                    last.map_or(0, |last| last.failed) + 1
                }
            };
            endpoint.is_news &= failed > 0;
            let written = Written { at: now, was_there: is_there, failed };
            self.last_seen.written.insert(endpoint.endpoint_id.clone(), written);
        }
    }

    pub(crate) fn forget_removed_machines(&self, machines: &[SavedSshEndpoint]) {
        self.config.forget_removed_machines(machines);
    }
}

impl ClientShellConfig {
    /// Only for a list that core gave: one that could not be read says nothing about what is gone.
    /// Files of another form than those of today go too.
    pub(crate) fn forget_removed_machines(&self, machines: &[SavedSshEndpoint]) {
        let Some(preferences) = self.preferences_path.as_deref() else {
            return;
        };
        let known: Vec<_> = machines.iter().map(|machine| format!("{}.{FORM}.", machine.id)).collect();
        for file in std::fs::read_dir(folder(preferences)).into_iter().flatten().flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name != LOCK && !known.iter().any(|known| name.starts_with(known.as_str())) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

// Every field is named below, so that a new one is left out until somebody decides.

/// What something is called that no person named: the kind of agent, or the program, and its folder.
fn plain_name(pane: &str, seen: &ClientShellSnapshot, facts: Option<&SessionFacts>) -> String {
    let far = facts.into_iter().flat_map(|facts| &facts.from_far).map(|far| &far.agent);
    let mut agents = seen.agents.iter().chain(far).filter(|agent| agent.pane_id == pane);
    let kind = agents.next().map(|agent| agent.agent.as_deref().unwrap_or("agent"));
    let runs = || facts?.terminal_commands.get(pane)?.executable.as_deref();
    let place = seen.panes.iter().find(|one| one.pane_id == pane);
    let folder = place.and_then(|pane| tab_look::folder_name(pane.cwd.as_deref()?));
    let parts = [kind.or_else(runs).map(str::to_owned), folder].into_iter().flatten();
    parts.collect::<Vec<_>>().join(" · ")
}

/// Without names an older server gives only those that a person gave.
fn is_given(pane: &str, facts: Option<&SessionFacts>) -> bool {
    facts.and_then(|facts| facts.names.get(pane)).is_none_or(|names| names.given)
}

fn rows(seen: &ClientShellSnapshot, facts: Option<&SessionFacts>) -> ClientShellSnapshot {
    ClientShellSnapshot {
        boot_id: seen.boot_id.clone(),
        revision: seen.revision,
        config_diagnostic: None,
        server_keybindings_toml: None,
        integration_updates_available: false,
        worktree_directory: String::new(),
        focused_workspace_id: seen.focused_workspace_id.clone(),
        focused_tab_id: seen.focused_tab_id.clone(),
        focused_pane_id: seen.focused_pane_id.clone(),
        tab_bar_right: Vec::new(),
        tab_bar_right_separator: String::new(),
        agent_view_label: None,
        agent_order: seen.agent_order.clone(),
        workspaces: seen.workspaces.iter().map(workspace).collect(),
        tabs: seen
            .tabs
            .iter()
            .map(|one| {
                let focused = facts.and_then(|facts| facts.tab_focus.get(&one.tab_id));
                let first = seen.panes.iter().find(|pane| pane.tab_id == one.tab_id).map(|pane| &pane.pane_id);
                let name = focused.or(first).map(|pane| plain_name(pane, seen, facts));
                tab(one, name.filter(|name| !name.is_empty()).unwrap_or_else(|| one.number.to_string()))
            })
            .collect(),
        panes: seen
            .panes
            .iter()
            .map(|one| {
                let given = one.label.clone().filter(|_| is_given(&one.pane_id, facts));
                pane(one, given.unwrap_or_else(|| plain_name(&one.pane_id, seen, facts)))
            })
            .collect(),
        agents: seen.agents.iter().map(|one| agent(one, seen, facts)).collect(),
        commands: Vec::new(),
    }
}

fn workspace(seen: &crate::protocol::ClientShellWorkspace) -> crate::protocol::ClientShellWorkspace {
    crate::protocol::ClientShellWorkspace {
        workspace_id: seen.workspace_id.clone(),
        active_tab_id: seen.active_tab_id.clone(),
        new_workspace_cwd: seen.new_workspace_cwd.clone(),
        number: seen.number,
        label: seen.label.clone(),
        custom_label: seen.custom_label,
        branch: seen.branch.clone(),
        git_ahead_behind: seen.git_ahead_behind,
        tokens: Vec::new(),
        worktree: seen.worktree.clone(),
        focused: seen.focused,
        agent_status: seen.agent_status,
    }
}

fn tab(seen: &crate::protocol::ClientShellTab, plain: String) -> crate::protocol::ClientShellTab {
    crate::protocol::ClientShellTab {
        tab_id: seen.tab_id.clone(),
        workspace_id: seen.workspace_id.clone(),
        number: seen.number,
        label: if seen.custom_label { seen.label.clone() } else { plain },
        custom_label: seen.custom_label,
        zoomed: seen.zoomed,
        focused: seen.focused,
        agent_status: seen.agent_status,
    }
}

fn pane(seen: &crate::protocol::ClientShellPane, label: String) -> crate::protocol::ClientShellPane {
    crate::protocol::ClientShellPane {
        pane_id: seen.pane_id.clone(),
        workspace_id: seen.workspace_id.clone(),
        tab_id: seen.tab_id.clone(),
        label: Some(label),
        cwd: seen.cwd.clone(),
        foreground_cwd: None,
        focused: seen.focused,
        right_click_passthrough: seen.right_click_passthrough,
    }
}

/// Without its titles: a program writes there what it wants.
fn agent(
    seen: &crate::protocol::ClientShellAgent,
    rows: &ClientShellSnapshot,
    facts: Option<&SessionFacts>,
) -> crate::protocol::ClientShellAgent {
    let given = seen.name.clone().filter(|_| is_given(&seen.pane_id, facts));
    crate::protocol::ClientShellAgent {
        pane_id: seen.pane_id.clone(),
        workspace_id: seen.workspace_id.clone(),
        tab_id: seen.tab_id.clone(),
        name: Some(given.unwrap_or_else(|| plain_name(&seen.pane_id, rows, facts))),
        display_agent: None,
        agent: seen.agent.clone(),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: seen.agent_status,
        state_change_seq: seen.state_change_seq,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: seen.focused,
    }
}

fn facts(seen: &SessionFacts, rows: &ClientShellSnapshot) -> SessionFacts {
    let far = seen.from_far.iter().map(|far| {
        let agent = agent(&far.agent, rows, Some(seen));
        FarAgent { agent, starter: far.starter.clone() }
    });
    let names = seen.names.iter().filter(|(_, names)| names.given);
    let names: BTreeMap<_, _> = names.map(|(pane, names)| (pane.clone(), names.clone())).collect();
    let children = seen.children.iter().map(|(child, starter)| {
        let given = names.get(&starter.id).map(|names| names.short.clone());
        let name = given.unwrap_or_else(|| plain_name(&starter.id, rows, Some(seen)));
        (child.clone(), Starter { id: starter.id.clone(), name })
    });
    let children = children.collect();
    SessionFacts {
        hostname: seen.hostname.clone(),
        tab_focus: seen.tab_focus.clone(),
        detached_agents: Vec::new(),
        agent_details: BTreeMap::new(),
        terminal_commands: seen.terminal_commands.clone(),
        names,
        status_ages_ms: seen.status_ages_ms.clone(),
        children,
        going_on: seen.going_on.clone(),
        kept: BTreeMap::new(),
        installed_agents: None,
        notice: None,
        from_far: far.collect(),
        shared: seen.shared.as_ref().and_then(shared),
        line_lost: false,
    }
}

fn shared(seen: &SharedLayout) -> Option<SharedLayout> {
    Some(SharedLayout {
        core: seen.core.clone(),
        name: seen.name.clone(),
        cores: seen.cores.clone(),
        ahead_ms: seen.ahead_ms,
        layout: std::sync::Arc::new(places(&seen.layout)?),
    })
}

/// Which pane is where, and what belongs together.
fn places(seen: &apollo_layout::Layout) -> Option<apollo_layout::Layout> {
    let pane = |pane: &apollo_layout::Pane| {
        let shows = pane.shows().map(|one| json!({"core": one.core, "view": one.view, "since_ms": one.since_ms}));
        let shown = pane.shown().map(|one| {
            json!({"core": one.core, "view": one.view, "space": one.space, "since_ms": one.since_ms})
        });
        let mut place = json!({"terminal": pane.terminal, "number": pane.number, "label": pane.label});
        if let Some(shows) = shows {
            place["app"] = json!({ "shows": shows });
        }
        if let Some(shown) = shown {
            place["shown"] = shown;
        }
        place
    };
    let tab = |tab: &apollo_layout::Tab| {
        let panes: serde_json::Map<_, _> = tab.panes.iter().map(|(id, one)| (id.clone(), pane(one))).collect();
        json!({
            "id": tab.id, "name": tab.name.as_ref().filter(|_| !tab.automatic), "root": tab.root,
            "layout": tree(&tab.layout), "panes": panes,
        })
    };
    let space = |space: &apollo_layout::Space| {
        let mark = space.group().map(|group| json!({"id": group.id, "name": group.name, "named_ms": group.named_ms}));
        let tabs: Vec<_> = space.tabs.iter().map(tab).collect();
        json!({
            "id": space.id, "name": space.name, "cwd": space.cwd, "group": mark,
            "next_tab": space.next_tab, "next_pane": space.next_pane, "tabs": tabs,
        })
    };
    let spaces: Vec<_> = seen.workspaces.iter().map(space).collect();
    let layout = json!({"schema": seen.schema, "next_ws": seen.next_ws, "workspaces": spaces});
    apollo_layout::Layout::read(layout).ok()
}

fn tree(seen: &apollo_layout::Tree) -> Value {
    use apollo_layout::Tree;
    match seen {
        Tree::Pane { pane, .. } => json!({ "pane": pane }),
        Tree::Split { split, ratio, first, second, .. } => {
            json!({"split": split, "ratio": ratio, "first": tree(first), "second": tree(second)})
        }
    }
}
