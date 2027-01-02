//! Stable endpoint compatibility contract for client-owned shells.
//!
//! The endpoint generation is intentionally independent from the private
//! binary protocol used by the CLI and direct-terminal paths of one install. Generation 1 is the compatibility floor for Local, SSH, and Cloud
//! shell endpoints and must remain available indefinitely unless retired for a
//! security reason. New JSON fields must be optional or have serde defaults;
//! new enum values need an `Unknown` fallback. Unknown named controls are
//! optional and ignored unless negotiated as part of the core.

use serde::{Deserialize, Serialize};

use super::{ClientShellSnapshot, ClientSurfaceSize, ServerMessage};

pub const ENDPOINT_PROTOCOL_GENERATION: u32 = 1;
pub const ENDPOINT_HELLO_KIND: &str = "endpoint.hello.v1";
pub const ENDPOINT_WELCOME_KIND: &str = "endpoint.welcome.v1";
pub const SNAPSHOT_CODEC_V1: &str = "shell.snapshot.v1";
pub const ENDPOINT_SNAPSHOT_KIND: &str = SNAPSHOT_CODEC_V1;
pub const SURFACE_CODEC_V1: &str = "shell.surface.v1";
pub const INPUT_CODEC_V1: &str = "shell.input.semantic.v1";
pub const BLOB_CODEC_V1: &str = "shell.blob.v1";
pub const SURFACE_INTEREST_CAPABILITY: &str = "surface_interest";
pub const PRESENTATION_EFFECTS_FENCE_CAPABILITY: &str = "presentation_effects_fence";
pub const PRESENTATION_EFFECTS_SYNC_KIND: &str = "endpoint.presentation.sync.v1";
pub const PRESENTATION_EFFECTS_READY_KIND: &str = "endpoint.presentation.ready.v1";
pub const HEALTH_CHECK_CAPABILITY: &str = "health_check";
pub const HEALTH_PING_KIND: &str = "endpoint.health.ping.v1";
pub const HEALTH_PONG_KIND: &str = "endpoint.health.pong.v1";
pub const AGENT_VIEW_PROJECTION_CAPABILITY: &str = "agent_view_projection";
pub const AGENT_VIEW_PROJECTION_KIND: &str = "endpoint.agent-view.v1";
pub const AGENT_COMPLETIONS_CAPABILITY: &str = "agent_completions";
pub const AGENT_COMPLETIONS_KIND: &str = "endpoint.agent-completions.v1";

/// A window can show panes of several machines in one tab. Each engine then draws only its own ones,
/// at their places in a picture that is as large as that of the tab. So both have the same cells.
pub const SURFACE_PLACES_CAPABILITY: &str = "surface_places";
/// What the client wants to see there from now on, as [`EndpointSurfacePlaces`]. Without a place the
/// connection shows nothing any more.
pub const SURFACE_PLACES_KIND: &str = "endpoint.surface.places.v1";
/// The answer, as [`EndpointSurfacePlaced`]: which pictures are for these places.
pub const SURFACE_PLACED_KIND: &str = "endpoint.surface.placed.v1";
/// The panes that no tab of this server has room for, as [`EndpointPanes`]: the client shows them in
/// a tab of another machine.
pub const SEEN_ELSEWHERE_KIND: &str = "endpoint.panes.seen-elsewhere.v1";
/// A person used the tab that this server draws a part of, in another part of it. Has no data.
pub const SURFACE_USED_KIND: &str = "endpoint.surface.used.v1";

/// A window changes the shared layout of a machine by rules of `apollo-layout`, for what no request
/// of the API can say because it is about two machines. Works also while the client shows nothing of
/// that machine.
pub const LAYOUT_WRITE_CAPABILITY: &str = "layout_write";
pub const LAYOUT_WRITE_KIND: &str = "endpoint.layout.write.v1";
/// The answer, as [`EndpointLayoutWritten`].
pub const LAYOUT_WRITTEN_KIND: &str = "endpoint.layout.written.v1";

/// All of it goes into one write, one after the other, or none of it. Without intents it only reads,
/// and the answer has the layout. The server puts itself and its
/// time into each intent that has such fields: only it knows its clock and who is responsible there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndpointLayoutWrite {
    pub boot_id: String,
    pub id: u64,
    pub intents: Vec<apollo_layout::Intent>,
    /// The agents in what these close go on without a pane, and with `true` all programs. Only the
    /// server knows at that moment what is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_agents: Option<bool>,
    /// The id of the core that the window saw there: another one writes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<String>,
    /// What these closes may end, or take out of its pane. With anything else in there nothing is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<crate::api::schema::ApprovedClose>,
    /// Workspaces that get a mark, with the group that the window saw each of them in. The server looks
    /// at that in each layout that it reads for this write. In another group nothing is written.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub groups: std::collections::BTreeMap<String, Option<String>>,
    /// Those that are in another group now are left out, and the rest is written.
    #[serde(default)]
    pub skips: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndpointLayoutWritten {
    pub boot_id: String,
    pub id: u64,
    /// What each intent made.
    #[serde(default)]
    pub made: Vec<apollo_layout::Made>,
    /// What was read for a write without intents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) layout: Option<SharedLayout>,
    /// Then nothing was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<EndpointLayoutError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointLayoutError {
    /// Which intent a rule refused, and why. Without it the layout could not be written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<(usize, apollo_layout::Refused)>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointSurfacePlaces {
    pub boot_id: String,
    /// Of the whole tab. It comes with the places, so that no program gets a size in between.
    pub surface_size: ClientSurfaceSize,
    #[serde(default)]
    pub cell_width_px: u32,
    #[serde(default)]
    pub cell_height_px: u32,
    #[serde(default)]
    pub pixel_mouse: bool,
    pub places: Vec<EndpointSurfacePlace>,
    /// The answer names it.
    #[serde(default)]
    pub serial: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointSurfacePlaced {
    pub boot_id: String,
    pub serial: u64,
    /// Of the last picture before. Those with a greater one are for these places.
    pub surface_revision: u64,
    /// The panes that the server knows.
    pub panes: Vec<String>,
}

/// The room of one pane inside its frame, in cells of the picture of the tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointSurfacePlace {
    pub pane_id: String,
    pub rect: super::SurfaceRect,
    #[serde(default)]
    pub focused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointPanes {
    pub boot_id: String,
    pub panes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointAgentCompletions {
    pub boot_id: String,
    pub revision: u64,
    pub completions: std::collections::BTreeMap<String, u64>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointClientHello {
    pub generation: u32,
    pub cell_width_px: u32,
    pub cell_height_px: u32,
    pub surface_size: ClientSurfaceSize,
    pub pixel_mouse: bool,
    pub direct_graphics: bool,
    pub endpoint_keybindings: bool,
    pub mouse_capture: bool,
    #[serde(default = "default_true")]
    pub surface_active: bool,
    /// Accept the optional cell-retaining surface encoding on this connection.
    #[serde(default)]
    pub surface_reuse: bool,
    /// Accept the optional surface-delta encoding on this connection.
    #[serde(default)]
    pub surface_delta: bool,
    /// Accept the optional scroll-aware patch encoding on this connection.
    #[serde(default)]
    pub surface_scroll: bool,
    #[serde(default)]
    pub snapshot_codecs: Vec<String>,
    #[serde(default)]
    pub surface_codecs: Vec<String>,
    #[serde(default)]
    pub input_codecs: Vec<String>,
    #[serde(default)]
    pub blob_codecs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointHandshakeError {
    pub code: String,
    pub message: String,
}

/// Optional companion to a V1 snapshot. The view payload is intentionally opaque to this
/// stable envelope so clients can ignore view language additions they do not understand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointAgentViewProjection {
    pub boot_id: String,
    pub revision: u64,
    #[serde(default)]
    pub view: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointServerWelcome {
    pub generation: u32,
    pub server_version: String,
    pub snapshot_codec: String,
    pub surface_codec: String,
    pub input_codec: String,
    pub blob_codec: String,
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<EndpointHandshakeError>,
}

/// JSON-only envelope. Never add these optional facts to the private binary snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EndpointSnapshot {
    #[serde(flatten)]
    pub(crate) core: ClientShellSnapshot,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_session_facts"
    )]
    pub(crate) session_facts: Option<SessionFacts>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionFacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) hostname: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) tab_focus: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) detached_agents: Vec<crate::api::schema::DetachedAgentInfo>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "decode_optional_map")]
    pub(crate) agent_details: std::collections::BTreeMap<String, crate::api::schema::AgentDetails>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "decode_optional_map")]
    pub(crate) terminal_commands: std::collections::BTreeMap<String, crate::api::schema::TerminalCommandInfo>,
    /// What people read as the names of what runs in the panes, by pane. One without a pane has its
    /// terminal there. The names of tabs and workspaces are their labels.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "decode_optional_map")]
    pub(crate) names: std::collections::BTreeMap<String, crate::api::schema::ShownNames>,
    /// For how many milliseconds each agent has its status, by its pane. One without a pane has its
    /// terminal there. A window counts on from when it got them.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "decode_optional_map")]
    pub(crate) status_ages_ms: std::collections::BTreeMap<String, u64>,
    /// The agents without a pane that others started, by their terminals. Each is among the agents
    /// too, with its terminal in place of a pane.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "decode_optional_map")]
    pub(crate) children: std::collections::BTreeMap<String, Starter>,
    /// Those of them that live on when their starter ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) going_on: Vec<String>,
    /// The agents with a pane that can go back under the one that started them, by their panes.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "decode_optional_map")]
    pub(crate) kept: std::collections::BTreeMap<String, KeptAgent>,
    /// The agents that can be started there, once a window asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) installed_agents: Option<InstalledAgents>,
    /// The last of its own notices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) notice: Option<OwnNotice>,
    /// The agents without a pane that somebody on another machine started, and those that they
    /// started. They are not among the agents: an older window has no place for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "decode_optional_list")]
    pub(crate) from_far: Vec<FarAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "decode_optional")]
    pub(crate) shared: Option<SharedLayout>,
    /// The line to the machine of this server is lost. It waits for it for some seconds, and what is
    /// typed meanwhile waits too. Then it ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) line_lost: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FarAgent {
    /// Its terminal is in place of a pane.
    pub(crate) agent: super::ClientShellAgent,
    /// The terminal of the one that started it. On another machine the id of its core is before it.
    pub(crate) starter: String,
}

/// The layout that all clients of a machine share. A window that has several machines shows with it
/// what belongs together.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SharedLayout {
    pub(crate) core: String,
    /// What that core calls itself. Another core says a starter there with this name.
    #[serde(default)]
    pub(crate) name: String,
    /// The cores that it knows by a name of its own, and their ids.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) cores: std::collections::BTreeMap<String, String>,
    /// How far the clock of that core is ahead of the one here.
    #[serde(default)]
    pub(crate) ahead_ms: i64,
    #[serde(serialize_with = "write_layout", deserialize_with = "read_layout")]
    pub(crate) layout: std::sync::Arc<apollo_layout::Layout>,
}

impl PartialEq for SharedLayout {
    fn eq(&self, other: &Self) -> bool {
        // Two copies of one version are the same thing in the process that sends it.
        let same = std::sync::Arc::ptr_eq(&self.layout, &other.layout);
        (&self.core, &self.name, self.ahead_ms) == (&other.core, &other.name, other.ahead_ms)
            && self.cores == other.cores
            && (same || self.layout == other.layout)
    }
}

impl Eq for SharedLayout {}

fn write_layout<S: serde::Serializer>(
    layout: &std::sync::Arc<apollo_layout::Layout>,
    to: S,
) -> Result<S::Ok, S::Error> {
    layout.as_ref().serialize(to)
}

fn read_layout<'de, D: serde::Deserializer<'de>>(
    from: D,
) -> Result<std::sync::Arc<apollo_layout::Layout>, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    let layout = apollo_layout::Layout::read(value);
    layout.map(std::sync::Arc::new).map_err(serde::de::Error::custom)
}

/// What a newer version writes in another form is as if it was not there.
fn decode_optional<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

fn decode_optional_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned {
    let value = serde_json::Value::deserialize(deserializer)?;
    let all = value.as_array().into_iter().flatten();
    Ok(all.filter_map(|one| serde_json::from_value(one.clone()).ok()).collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InstalledAgents {
    /// By their names for programs, such as `claude`.
    Found(Vec<String>),
    /// The shell did not say it.
    Unknown,
}

/// An agent that a person gave a tab, though another one started it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptAgent {
    pub(crate) terminal: String,
    pub(crate) starter: Starter,
}

/// Something that this window asked for and that did not work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OwnNotice {
    pub(crate) number: u64,
    pub(crate) title: String,
    pub(crate) why: String,
}

/// Who started an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Starter {
    /// Its pane, or its terminal when it has none.
    pub(crate) id: String,
    pub(crate) name: String,
}

fn decode_optional_map<'de, D, T>(deserializer: D) -> Result<std::collections::BTreeMap<String, T>, D::Error>
where D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_object().into_iter().flatten().filter_map(|(key, value)| {
        serde_json::from_value(value.clone()).ok().map(|value| (key.clone(), value))
    }).collect())
}

// A malformed optional extension cannot turn an otherwise compatible server away.
fn decode_session_facts<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<SessionFacts>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let mut facts: Option<SessionFacts> = serde_json::from_value(value).ok();
    if let Some(f) = &mut facts {
        f.hostname = f
            .hostname
            .as_deref()
            .and_then(short_hostname)
            .map(str::to_owned);
    }
    Ok(facts)
}

/// The OS hostname is not an SSH destination or user-controlled session label.
/// Cache it outside all snapshot and paint loops; omit malformed hosts entirely.
pub(crate) fn short_hostname(raw: &str) -> Option<&str> {
    let raw = raw.strip_suffix('.').unwrap_or(raw);
    if raw.parse::<std::net::IpAddr>().is_ok() {
        return Some(raw);
    }
    if raw.len() > 253
        || !raw.split('.').all(|s| {
            !s.is_empty()
                && s.len() <= 63
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
    {
        return None;
    }
    raw.split('.').next()
}

pub(crate) fn local_hostname() -> Option<&'static str> {
    static HOST: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        crate::platform::hostname()
            .as_deref()
            .and_then(short_hostname)
            .map(str::to_owned)
    })
    .as_deref()
}

/// The same for the machine that this process works on.
pub(crate) fn panes_hostname() -> Option<&'static str> {
    static HOST: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        let name = crate::place::place().hostname();
        name.as_deref().and_then(short_hostname).map(str::to_owned)
    })
    .as_deref()
}

pub(crate) fn snapshot_message(snapshot: &EndpointSnapshot) -> serde_json::Result<ServerMessage> {
    Ok(ServerMessage::EndpointControl {
        kind: ENDPOINT_SNAPSHOT_KIND.into(),
        data: serde_json::to_string(snapshot)?,
    })
}

pub fn agent_completions_message(
    projection: &EndpointAgentCompletions,
) -> serde_json::Result<ServerMessage> {
    Ok(ServerMessage::EndpointControl {
        kind: AGENT_COMPLETIONS_KIND.into(),
        data: serde_json::to_string(projection)?,
    })
}

pub fn agent_view_projection_message(
    boot_id: &str,
    revision: u64,
    view: Option<&crate::api::schema::AgentViewSetParams>,
) -> serde_json::Result<ServerMessage> {
    let projection = EndpointAgentViewProjection {
        boot_id: boot_id.to_owned(),
        revision,
        view: view.map(serde_json::to_value).transpose()?,
    };
    Ok(ServerMessage::EndpointControl {
        kind: AGENT_VIEW_PROJECTION_KIND.into(),
        data: serde_json::to_string(&projection)?,
    })
}

impl EndpointClientHello {
    pub fn supports_required_codecs(&self) -> bool {
        self.snapshot_codecs
            .iter()
            .any(|codec| codec == SNAPSHOT_CODEC_V1)
            && self
                .surface_codecs
                .iter()
                .any(|codec| codec == SURFACE_CODEC_V1)
            && self
                .input_codecs
                .iter()
                .any(|codec| codec == INPUT_CODEC_V1)
            && self.blob_codecs.iter().any(|codec| codec == BLOB_CODEC_V1)
    }
}

impl EndpointServerWelcome {
    pub fn compatible(methods: Vec<String>) -> Self {
        Self {
            generation: ENDPOINT_PROTOCOL_GENERATION,
            server_version: crate::build_info::version(),
            snapshot_codec: SNAPSHOT_CODEC_V1.into(),
            surface_codec: SURFACE_CODEC_V1.into(),
            input_codec: INPUT_CODEC_V1.into(),
            blob_codec: BLOB_CODEC_V1.into(),
            methods,
            capabilities: vec![
                super::surface_reuse::CAPABILITY.into(),
                super::surface_delta::CAPABILITY.into(),
                super::surface_scroll::CAPABILITY.into(),
                SURFACE_INTEREST_CAPABILITY.into(),
                PRESENTATION_EFFECTS_FENCE_CAPABILITY.into(),
                HEALTH_CHECK_CAPABILITY.into(),
                AGENT_VIEW_PROJECTION_CAPABILITY.into(),
                AGENT_COMPLETIONS_CAPABILITY.into(),
                SURFACE_PLACES_CAPABILITY.into(),
                LAYOUT_WRITE_CAPABILITY.into(),
            ],
            error: None,
        }
    }

    pub fn incompatible(code: &str, message: impl Into<String>) -> Self {
        Self {
            generation: ENDPOINT_PROTOCOL_GENERATION,
            server_version: crate::build_info::version(),
            snapshot_codec: SNAPSHOT_CODEC_V1.into(),
            surface_codec: SURFACE_CODEC_V1.into(),
            input_codec: INPUT_CODEC_V1.into(),
            blob_codec: BLOB_CODEC_V1.into(),
            methods: Vec::new(),
            capabilities: Vec::new(),
            error: Some(EndpointHandshakeError {
                code: code.into(),
                message: message.into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello() -> EndpointClientHello {
        EndpointClientHello {
            generation: ENDPOINT_PROTOCOL_GENERATION,
            cell_width_px: 8,
            cell_height_px: 16,
            surface_size: ClientSurfaceSize { cols: 80, rows: 24 },
            pixel_mouse: true,
            direct_graphics: false,
            endpoint_keybindings: false,
            mouse_capture: true,
            surface_active: true,
            surface_reuse: false,
            surface_delta: false,
            surface_scroll: false,
            snapshot_codecs: vec![SNAPSHOT_CODEC_V1.into()],
            surface_codecs: vec![SURFACE_CODEC_V1.into()],
            input_codecs: vec![INPUT_CODEC_V1.into()],
            blob_codecs: vec![BLOB_CODEC_V1.into()],
        }
    }

    fn snapshot() -> ClientShellSnapshot {
        ClientShellSnapshot {
            boot_id: "boot".into(),
            revision: 1,
            config_diagnostic: None,
            server_keybindings_toml: None,
            integration_updates_available: false,
            worktree_directory: String::new(),
            focused_workspace_id: None,
            focused_tab_id: None,
            focused_pane_id: None,
            tab_bar_right: Vec::new(),
            tab_bar_right_separator: String::new(),
            agent_view_label: None,
            agent_order: Vec::new(),
            workspaces: Vec::new(),
            tabs: Vec::new(),
            panes: Vec::new(),
            agents: Vec::new(),
            commands: Vec::new(),
        }
    }

    #[test]
    fn hello_ignores_future_named_fields() {
        let mut value = serde_json::to_value(hello()).unwrap();
        value["future_feature"] = serde_json::json!({"enabled": true});
        let decoded: EndpointClientHello = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, hello());
    }

    #[test]
    fn generation_one_accepted_welcome_reports_stock_version() {
        let json = serde_json::to_value(EndpointServerWelcome::compatible(Vec::new())).unwrap();
        assert_eq!(json["generation"], 1);
        assert_eq!(json["server_version"], crate::build_info::version());
    }

    #[test]
    fn generation_one_rejected_welcome_reports_stock_version() {
        let json = serde_json::to_value(EndpointServerWelcome::incompatible(
            "unsupported_generation",
            "unavailable",
        ))
        .unwrap();
        assert_eq!(json["generation"], 1);
        assert_eq!(json["server_version"], crate::build_info::version());
    }

    #[test]
    fn frozen_generation_one_handshake_decodes() {
        let hello: EndpointClientHello = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-hello-v1.json"
        )))
        .unwrap();
        assert!(hello.supports_required_codecs());

        let welcome: EndpointServerWelcome = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-welcome-v1.json"
        )))
        .unwrap();
        assert_eq!(welcome.generation, ENDPOINT_PROTOCOL_GENERATION);
        assert_eq!(welcome.snapshot_codec, SNAPSHOT_CODEC_V1);
        assert_eq!(welcome.surface_codec, SURFACE_CODEC_V1);
        assert_eq!(welcome.input_codec, INPUT_CODEC_V1);
        assert_eq!(welcome.blob_codec, BLOB_CODEC_V1);
        assert!(welcome.capabilities.is_empty());
    }

    #[test]
    fn frozen_generation_one_snapshot_decodes() {
        let snapshot: ClientShellSnapshot = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-snapshot-v1.json"
        )))
        .unwrap();
        assert_eq!(snapshot.boot_id, "boot-v1");
        assert_eq!(
            snapshot.workspaces[0].agent_status,
            crate::api::schema::AgentStatus::Unknown
        );
    }

    #[test]
    fn optional_tab_focus_and_hostname_keep_both_generations_readable() {
        let old = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-snapshot-v1.json"
        ));
        let mut message: EndpointSnapshot = serde_json::from_str(old).unwrap();
        assert!(message.session_facts.is_none());
        message.session_facts = Some(SessionFacts {
            hostname: Some("build01.example".into()),
            tab_focus: [("t1".into(), "p1".into())].into(),
            detached_agents: Vec::new(),
            ..Default::default()
        });
        let ServerMessage::EndpointControl { data, .. } = snapshot_message(&message).unwrap()
        else {
            panic!()
        };
        assert_eq!(
            serde_json::from_str::<ClientShellSnapshot>(&data).unwrap(),
            message.core
        );
        let decoded: EndpointSnapshot = serde_json::from_str(&data).unwrap();
        let facts = decoded.session_facts.unwrap();
        assert_eq!(facts.hostname.as_deref(), Some("build01"));
        assert_eq!(facts.tab_focus["t1"], "p1");
        for bad in [
            "user@host",
            "server/path",
            "host.invalid\n",
            "-not a hostname",
        ] {
            assert_eq!(short_hostname(bad), None);
        }
        let mut json: serde_json::Value = serde_json::from_str(&data).unwrap();
        json["session_facts"] = serde_json::json!({"tab_focus":12});
        let bad: EndpointSnapshot = serde_json::from_value(json).unwrap();
        assert!(bad.session_facts.is_none());
        assert_eq!(bad.core, message.core);
    }

    #[test]
    fn names_and_times_are_optional_for_servers_and_windows_of_other_versions() {
        let message = EndpointSnapshot {
            core: snapshot(),
            session_facts: Some(SessionFacts {
                hostname: Some("orbit".into()),
                ..Default::default()
            }),
        };
        let mut value = serde_json::to_value(&message).unwrap();
        let facts = &value["session_facts"];
        assert!(facts.get("names").is_none() && facts.get("status_ages_ms").is_none());
        let read = |value: &serde_json::Value| {
            let decoded: EndpointSnapshot = serde_json::from_value(value.clone()).unwrap();
            decoded.session_facts.unwrap()
        };
        assert!(read(&value).names.is_empty(), "an older server tells none");
        value["session_facts"]["names"] = serde_json::json!({
            "w1:p1": {"agent": "Shop · Fix it", "short": "Fix it", "given": false, "later": 1},
            "w1:p2": {"agent": 5},
        });
        value["session_facts"]["status_ages_ms"] = serde_json::json!({"w1:p1": 7, "w1:p2": "soon"});
        value["session_facts"]["from_a_newer_server"] = serde_json::json!(true);
        let facts = read(&value);
        assert_eq!(facts.names.keys().collect::<Vec<_>>(), ["w1:p1"]);
        assert_eq!(facts.names["w1:p1"].short, "Fix it");
        assert_eq!(facts.status_ages_ms, [("w1:p1".to_owned(), 7)].into());
        value["session_facts"]["names"] = serde_json::json!([1]);
        let facts = read(&value);
        assert!(facts.names.is_empty() && facts.hostname.as_deref() == Some("orbit"));
    }

    #[test]
    fn v022_optional_metadata_maps_discard_bad_entries_without_losing_session_facts() {
        let old = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/endpoint-snapshot-v1.json"));
        let mut value: serde_json::Value = serde_json::from_str(old).unwrap();
        value["session_facts"] = serde_json::json!({
            "hostname":"build01", "tab_focus":{"t1":"p1"},
            "agent_details":{"p1":{"native_name":"Native"}, "bad":{"native_name":42}},
            "terminal_commands":{"p2":{"state":"running","executable":"cargo","elapsed_ms":5}, "bad":{"state":"future"}}
        });
        let decoded: EndpointSnapshot = serde_json::from_value(value.clone()).unwrap();
        let facts = decoded.session_facts.unwrap();
        assert_eq!(facts.hostname.as_deref(), Some("build01"));
        assert_eq!(facts.tab_focus["t1"], "p1");
        assert_eq!(facts.agent_details.len(), 1);
        assert_eq!(facts.terminal_commands.len(), 1);
        value["session_facts"]["agent_details"] = serde_json::json!(42);
        let decoded: EndpointSnapshot = serde_json::from_value(value).unwrap();
        let facts = decoded.session_facts.unwrap();
        assert!(facts.agent_details.is_empty());
        assert_eq!(facts.tab_focus["t1"], "p1");
        assert_eq!(facts.terminal_commands.len(), 1);
    }

    #[test]
    fn snapshot_message_uses_named_json_control() {
        let snapshot = snapshot();
        let ServerMessage::EndpointControl { kind, data } = snapshot_message(&EndpointSnapshot {
            core: snapshot.clone(),
            session_facts: None,
        })
        .unwrap() else {
            panic!("snapshot should use endpoint control");
        };
        assert_eq!(kind, ENDPOINT_SNAPSHOT_KIND);
        let decoded: ClientShellSnapshot = serde_json::from_str(&data).unwrap();
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn agent_view_projection_is_an_optional_revision_bound_control() {
        let view = crate::api::schema::AgentViewSetParams {
            source: "example.views".into(),
            label: Some("focus".into()),
            filter: None,
            sort: Vec::new(),
        };
        let ServerMessage::EndpointControl { kind, data } =
            agent_view_projection_message("boot", 7, Some(&view)).unwrap()
        else {
            panic!("projection should use endpoint control");
        };
        assert_eq!(kind, AGENT_VIEW_PROJECTION_KIND);
        let projection: EndpointAgentViewProjection = serde_json::from_str(&data).unwrap();
        assert_eq!(projection.boot_id, "boot");
        assert_eq!(projection.revision, 7);
        assert_eq!(
            projection
                .view
                .map(serde_json::from_value)
                .transpose()
                .unwrap(),
            Some(view)
        );
    }

    #[test]
    fn snapshot_json_tolerates_future_fields_and_command_actions() {
        let mut snapshot = match snapshot_message(&EndpointSnapshot {
            core: snapshot(),
            session_facts: None,
        })
        .unwrap()
        {
            ServerMessage::EndpointControl { data, .. } => {
                serde_json::from_str::<serde_json::Value>(&data).unwrap()
            }
            _ => unreachable!(),
        };
        snapshot["future_projection"] = serde_json::json!({"enabled": true});
        snapshot["commands"] = serde_json::json!([{
            "command_id": "future",
            "binding_label": "x",
            "binding_labels": ["x"],
            "action": "FutureAction",
            "description": null
        }]);

        let decoded: ClientShellSnapshot = serde_json::from_value(snapshot).unwrap();
        assert_eq!(
            decoded.commands[0].action,
            crate::protocol::ClientShellCommandAction::Unknown
        );
    }

    #[test]
    fn legacy_hello_defaults_to_an_active_surface() {
        let mut value = serde_json::to_value(hello()).unwrap();
        value.as_object_mut().unwrap().remove("surface_active");
        value.as_object_mut().unwrap().remove("surface_reuse");
        value.as_object_mut().unwrap().remove("surface_delta");
        value.as_object_mut().unwrap().remove("surface_scroll");
        let decoded: EndpointClientHello = serde_json::from_value(value).unwrap();
        assert!(decoded.surface_active);
        assert!(!decoded.surface_reuse);
        assert!(!decoded.surface_delta);
        assert!(!decoded.surface_scroll);
    }

    #[test]
    fn compatible_server_advertises_endpoint_lifecycle_capabilities() {
        let welcome = EndpointServerWelcome::compatible(Vec::new());
        assert_eq!(
            welcome.capabilities,
            vec![
                super::super::surface_reuse::CAPABILITY.to_string(),
                super::super::surface_delta::CAPABILITY.to_string(),
                super::super::surface_scroll::CAPABILITY.to_string(),
                SURFACE_INTEREST_CAPABILITY.to_string(),
                PRESENTATION_EFFECTS_FENCE_CAPABILITY.to_string(),
                HEALTH_CHECK_CAPABILITY.to_string(),
                AGENT_VIEW_PROJECTION_CAPABILITY.to_string(),
                AGENT_COMPLETIONS_CAPABILITY.to_string(),
                SURFACE_PLACES_CAPABILITY.to_string(),
                LAYOUT_WRITE_CAPABILITY.to_string(),
            ]
        );
    }

    #[test]
    fn required_codecs_are_explicit() {
        let mut value = hello();
        assert!(value.supports_required_codecs());
        value.snapshot_codecs.clear();
        assert!(!value.supports_required_codecs());

        let mut value = hello();
        value.surface_codecs.clear();
        assert!(!value.supports_required_codecs());

        let mut value = hello();
        value.input_codecs.clear();
        assert!(!value.supports_required_codecs());

        let mut value = hello();
        value.blob_codecs.clear();
        assert!(!value.supports_required_codecs());
    }

    #[test]
    fn welcome_ignores_future_named_fields() {
        let welcome = EndpointServerWelcome::compatible(vec!["pane.close".into()]);
        let mut value = serde_json::to_value(&welcome).unwrap();
        value["future_service"] = serde_json::json!("v2");
        let decoded: EndpointServerWelcome = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, welcome);
    }
}
