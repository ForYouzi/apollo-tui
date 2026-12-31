use std::collections::HashMap;
use std::path::PathBuf;

use serde::Deserialize;

/// Current snapshot format version.
pub(super) const SNAPSHOT_VERSION: u32 = 3;

/// A session as the server of v0.5.8 saved it.
#[derive(Deserialize)]
pub struct SessionSnapshot {
    pub workspaces: Vec<WorkspaceSnapshot>,
    #[serde(default)]
    pub detached_agents: Vec<DetachedAgentSnapshot>,
    pub active: Option<usize>,
}

#[derive(Deserialize)]
pub struct DetachedAgentSnapshot {
    pub pane_id: u32,
    #[serde(default)]
    pub origin_public_pane_id: Option<String>,
    #[serde(default)]
    pub origin_tab_label: Option<String>,
    #[serde(default)]
    pub detached_at_unix_ms: u64,
    pub pane: PaneSnapshot,
}

#[derive(Deserialize)]
pub struct WorkspaceSnapshot {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub custom_name: Option<String>,
    pub identity_cwd: PathBuf,
    #[serde(default)]
    pub worktree_space: Option<crate::workspace::WorktreeSpaceMembership>,
    #[serde(default)]
    pub public_pane_numbers: HashMap<u32, usize>,
    #[serde(default)]
    pub next_public_pane_number: usize,
    #[serde(default)]
    pub public_tab_numbers: Vec<usize>,
    #[serde(default)]
    pub next_public_tab_number: usize,
    pub tabs: Vec<TabSnapshot>,
    #[serde(default)]
    pub active_tab: usize,
}

#[derive(Deserialize)]
struct LegacyWorkspaceSnapshot {
    #[serde(default)]
    custom_name: Option<String>,
    layout: LayoutSnapshot,
    panes: HashMap<u32, PaneSnapshot>,
    zoomed: bool,
    #[serde(default)]
    focused: Option<u32>,
    #[serde(default)]
    root_pane: Option<u32>,
}

#[derive(Deserialize)]
pub struct TabSnapshot {
    #[serde(default)]
    pub custom_name: Option<String>,
    pub layout: LayoutSnapshot,
    pub panes: HashMap<u32, PaneSnapshot>,
    pub zoomed: bool,
    #[serde(default)]
    pub focused: Option<u32>,
    #[serde(default)]
    pub root_pane: Option<u32>,
}

#[derive(Deserialize)]
pub struct PaneSnapshot {
    pub cwd: PathBuf,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub agent_name: Option<String>,
    #[serde(default, deserialize_with = "read_unmanaged_alias")]
    pub unmanaged_alias: Option<UnmanagedAlias>,
    #[serde(default)]
    pub managed_agent_kind: Option<String>,
    #[serde(default)]
    pub agent_session: Option<PaneAgentSessionSnapshot>,
    #[serde(default)]
    pub agent_resume: Option<PaneAgentResumeSnapshot>,
    #[serde(default)]
    pub launch_argv: Option<Vec<String>>,
}

/// Disk-only ownership. This is not a displayed name or a runtime session fact.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct UnmanagedAlias {
    pub name: String,
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_ref: Option<crate::agent_resume::AgentSessionRef>,
}

impl UnmanagedAlias {
    pub(crate) fn validated(mut self) -> Option<Self> {
        if crate::app::validate_agent_name(&self.name).is_err()
            || self.owner.is_empty()
            || self.owner.trim() != self.owner
            || self.owner.chars().any(char::is_control)
        {
            return None;
        }
        if let Some(agent) = crate::detect::parse_agent_label(&self.owner) {
            self.owner = crate::detect::agent_label(agent).into();
        }
        if let Some(reference) = self.session_ref.take() {
            use crate::agent_resume::{AgentSessionRef, AgentSessionRefKind};
            self.session_ref = Some(match reference.kind {
                AgentSessionRefKind::Id => AgentSessionRef::id(reference.value)?,
                AgentSessionRefKind::Path if matches!(self.owner.as_str(), "pi" | "omp") => {
                    AgentSessionRef::path(reference.value)?
                }
                AgentSessionRefKind::Path => return None,
            });
        }
        Some(self)
    }
}

// A corrupt extension must not discard the pane, nor silently turn a bad
// native reference into a weaker kind-only claim.
fn read_unmanaged_alias<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<UnmanagedAlias>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    if value
        .get("session_ref")
        .is_some_and(serde_json::Value::is_null)
    {
        return Ok(None);
    }
    Ok(serde_json::from_value(value)
        .ok()
        .and_then(UnmanagedAlias::validated))
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PaneAgentResumeSnapshot {
    pub source: String,
    pub agent: String,
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PaneAgentSessionSnapshot {
    pub source: String,
    pub agent: String,
    pub kind: crate::agent_resume::AgentSessionRefKind,
    pub value: String,
}

/// Serializable BSP tree.
#[derive(Deserialize)]
pub enum LayoutSnapshot {
    Pane(u32),
    Split {
        direction: DirectionSnapshot,
        ratio: f32,
        first: Box<LayoutSnapshot>,
        second: Box<LayoutSnapshot>,
    },
}

#[derive(Deserialize)]
pub enum DirectionSnapshot {
    Horizontal,
    Vertical,
}

impl From<LegacyWorkspaceSnapshot> for WorkspaceSnapshot {
    fn from(snap: LegacyWorkspaceSnapshot) -> Self {
        let identity_cwd = legacy_identity_cwd(&snap);
        let tab = TabSnapshot {
            custom_name: None,
            layout: snap.layout,
            panes: snap.panes,
            zoomed: snap.zoomed,
            focused: snap.focused,
            root_pane: snap.root_pane,
        };

        Self {
            id: None,
            custom_name: snap.custom_name,
            identity_cwd,
            worktree_space: None,
            public_pane_numbers: HashMap::new(),
            next_public_pane_number: 0,
            public_tab_numbers: Vec::new(),
            next_public_tab_number: 0,
            tabs: vec![tab],
            active_tab: 0,
        }
    }
}

#[derive(Deserialize)]
struct RawSessionSnapshot {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    workspaces: Vec<serde_json::Value>,
    #[serde(default)]
    detached_agents: Vec<DetachedAgentSnapshot>,
    #[serde(default)]
    active: Option<usize>,
}

fn migrate_snapshot(raw: RawSessionSnapshot) -> Result<SessionSnapshot, String> {
    Ok(SessionSnapshot {
        workspaces: raw
            .workspaces
            .into_iter()
            .map(migrate_workspace)
            .collect::<Result<Vec<_>, _>>()?,
        detached_agents: raw.detached_agents,
        active: raw.active,
    })
}

fn migrate_workspace(raw: serde_json::Value) -> Result<WorkspaceSnapshot, String> {
    if raw.get("identity_cwd").is_some() {
        return serde_json::from_value(raw).map_err(|e| e.to_string());
    }

    if raw.get("layout").is_some() {
        let legacy =
            serde_json::from_value::<LegacyWorkspaceSnapshot>(raw).map_err(|e| e.to_string())?;
        return Ok(legacy.into());
    }

    Err("workspace snapshot is neither current nor legacy format".to_string())
}

fn legacy_identity_cwd(snap: &LegacyWorkspaceSnapshot) -> PathBuf {
    let root_pane = snap
        .root_pane
        .or_else(|| first_pane_id_in_layout(&snap.layout));

    root_pane
        .and_then(|pane_id| snap.panes.get(&pane_id))
        .map(|pane| pane.cwd.clone())
        .or_else(|| {
            first_pane_id_in_layout(&snap.layout)
                .and_then(|pane_id| snap.panes.get(&pane_id))
                .map(|pane| pane.cwd.clone())
        })
        .or_else(|| {
            snap.panes
                .keys()
                .min()
                .and_then(|pane_id| snap.panes.get(pane_id))
                .map(|pane| pane.cwd.clone())
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| "/".into()))
}

fn first_pane_id_in_layout(layout: &LayoutSnapshot) -> Option<u32> {
    match layout {
        LayoutSnapshot::Pane(id) => Some(*id),
        LayoutSnapshot::Split { first, second, .. } => {
            first_pane_id_in_layout(first).or_else(|| first_pane_id_in_layout(second))
        }
    }
}

pub(crate) fn parse_snapshot(content: &str) -> Result<SessionSnapshot, String> {
    let raw = serde_json::from_str::<RawSessionSnapshot>(content).map_err(|e| e.to_string())?;
    if raw.version > SNAPSHOT_VERSION {
        return Err(format!(
            "snapshot version {} is newer than supported {}",
            raw.version, SNAPSHOT_VERSION
        ));
    }
    migrate_snapshot(raw)
}

pub(super) fn snapshot_file_version(content: &str) -> Option<u32> {
    #[derive(Deserialize)]
    struct Header {
        version: u32,
    }
    serde_json::from_str::<Header>(content)
        .ok()
        .map(|header| header.version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_fixture(name: &str) -> &'static str {
        match name {
            "current-apollo" => {
                include_str!("../../tests/fixtures/session/current-apollo-session.json")
            }
            "current-apollo-dev" => {
                include_str!("../../tests/fixtures/session/current-apollo-dev-session.json")
            }
            "legacy-pre-tabs-v2" => {
                include_str!("../../tests/fixtures/session/legacy-pre-tabs-v2.json")
            }
            other => panic!("unknown session fixture: {other}"),
        }
    }

    #[test]
    fn current_session_fixture_parses() {
        let snap = parse_snapshot(session_fixture("current-apollo")).unwrap();

        assert_eq!(snap.workspaces.len(), 2);
        assert_eq!(snap.active, Some(0));
        assert_eq!(snap.workspaces[0].tabs.len(), 2);
        assert_eq!(
            snap.workspaces[1].identity_cwd,
            PathBuf::from("/home/test/projects/project-b")
        );
    }

    #[test]
    fn current_dev_session_fixture_parses_additive_fields() {
        let snap = parse_snapshot(session_fixture("current-apollo-dev")).unwrap();

        assert_eq!(snap.workspaces.len(), 2);
        assert_eq!(snap.workspaces[0].active_tab, 1);
        assert_eq!(snap.workspaces[1].tabs[0].panes.len(), 2);
    }

    #[test]
    fn old_pane_snapshot_with_embedded_history_is_ignored() {
        let json = serde_json::json!({
            "version": SNAPSHOT_VERSION,
            "workspaces": [{
                "id": "wtest",
                "identity_cwd": "/tmp",
                "tabs": [{
                    "layout": { "Pane": 0 },
                    "panes": {
                        "0": {
                            "cwd": "/tmp",
                            "history": {
                                "ansi": "legacy-secret",
                                "lines": 1
                            }
                        }
                    },
                    "zoomed": false,
                    "focused": 0,
                    "root_pane": 0
                }],
                "active_tab": 0
            }],
            "active": 0,
            "selected": 0
        })
        .to_string();

        assert_eq!(parse_snapshot(&json).unwrap().workspaces.len(), 1);
    }

    #[test]
    fn legacy_workspace_snapshot_migrates_to_single_tab() {
        let snap = parse_snapshot(session_fixture("legacy-pre-tabs-v2")).unwrap();
        let ws = &snap.workspaces[0];

        assert_eq!(snap.workspaces.len(), 1);
        assert_eq!(ws.custom_name.as_deref(), Some("legacy"));
        assert_eq!(ws.identity_cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(ws.active_tab, 0);
        assert_eq!(ws.tabs.len(), 1);
        assert_eq!(ws.tabs[0].focused, Some(1));
        assert_eq!(ws.tabs[0].root_pane, Some(0));
        assert_eq!(ws.tabs[0].panes[&0].cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(ws.tabs[0].panes[&1].cwd, PathBuf::from("/tmp/apollo"));
    }

    #[test]
    fn old_unversioned_snapshot_loads() {
        let json = r#"{"workspaces":[],"active":null,"selected":0}"#;
        assert!(parse_snapshot(json).unwrap().workspaces.is_empty());
    }

    #[test]
    fn future_version_is_rejected() {
        let json = r#"{"version":999,"workspaces":[],"active":null,"selected":0}"#;
        assert!(parse_snapshot(json).is_err());
    }

    #[test]
    fn active_tab_default_is_zero() {
        let json = r#"{"custom_name":"test","identity_cwd":"/tmp","tabs":[]}"#;
        let ws: WorkspaceSnapshot = serde_json::from_str(json).unwrap();
        assert_eq!(ws.active_tab, 0);
    }
}
