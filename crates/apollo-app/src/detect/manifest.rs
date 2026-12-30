//! The rules that tell the state of an agent from its screen: those of the person, those that were
//! downloaded, or those of this version.

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock, RwLock,
    },
};

pub use apollo_agents::rules::{DetectionInput, EvaluatedRule, MatchedRule};
use apollo_agents::rules::{Rules, RulesError};

use super::{agent_label, parse_agent_label, Agent, AgentDetection, AgentState};

pub const DEFAULT_KNOWN_AGENT_IDLE_FALLBACK: &str = "default_known_agent_idle_fallback";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectionExplain {
    pub agent: Option<String>,
    pub state: AgentState,
    pub source: Option<ManifestSource>,
    pub matched_rule: Option<MatchedRule>,
    pub screen_detection_skipped: bool,
    pub visible_idle: bool,
    pub visible_blocker: bool,
    pub visible_working: bool,
    pub skip_state_update: bool,
    pub skipped_update_reason: Option<String>,
    pub fallback_reason: Option<String>,
    pub evaluated_rules: Vec<EvaluatedRule>,
    pub warning: Option<String>,
    pub manifest_version: Option<String>,
    pub cached_remote_version: Option<String>,
    pub local_override_shadowing_remote: bool,
    pub remote_update_status: Option<String>,
    pub remote_update_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestSource {
    Bundled,
    Remote { path: PathBuf, version: String },
    Override(PathBuf),
}

impl ManifestSource {
    pub fn label(&self) -> String {
        match self {
            Self::Bundled => "bundled".to_string(),
            Self::Remote { path, .. } => format!("remote:{}", path.display()),
            Self::Override(path) => path.display().to_string(),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Bundled => "bundled",
            Self::Remote { .. } => "remote",
            Self::Override(_) => "local override",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentManifestSummary {
    pub(crate) agent: Agent,
    pub(crate) active_source: ManifestSource,
    pub(crate) active_version: Option<String>,
    pub(crate) cached_remote_version: Option<String>,
    pub(crate) local_override_shadowing_remote: bool,
    pub(crate) warning: Option<String>,
}

pub(crate) fn manifest_summaries() -> Vec<AgentManifestSummary> {
    let lock = manifest_cache();
    let guard = match lock.read() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    manifest_summaries_from_cache(&guard)
}

#[derive(Debug, Clone)]
struct LoadedManifest {
    rules: Arc<Rules>,
    source: ManifestSource,
    warning: Option<String>,
    cached_remote_version: Option<String>,
    local_override_shadowing_remote: bool,
}

#[derive(Debug, Clone)]
struct ManifestCache {
    manifests: Vec<(Agent, Arc<LoadedManifest>)>,
}

static MANIFEST_CACHE: OnceLock<RwLock<ManifestCache>> = OnceLock::new();
static MANIFEST_RELOAD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
/// Counts manifest changes, so that a kept classification can tell it is outdated.
static MANIFEST_GENERATION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn generation() -> u64 {
    MANIFEST_GENERATION.load(Ordering::Acquire)
}

pub(crate) fn reload_manifests() -> Vec<AgentManifestSummary> {
    let _reload_guard = MANIFEST_RELOAD_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let cache = build_manifest_cache();
    let summaries = manifest_summaries_from_cache(&cache);
    let lock = MANIFEST_CACHE.get_or_init(|| RwLock::new(cache.clone()));
    match lock.write() {
        Ok(mut guard) => *guard = cache,
        Err(poisoned) => *poisoned.into_inner() = cache,
    }
    MANIFEST_GENERATION.fetch_add(1, Ordering::Release);
    summaries
}

pub(crate) fn reload_manifests_for_agents(agents: &[Agent]) {
    if agents.is_empty() {
        return;
    }

    let _reload_guard = MANIFEST_RELOAD_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let lock = manifest_cache();
    let replacements = agents
        .iter()
        .filter_map(|agent| Some((*agent, Arc::new(load_manifest_uncached(*agent)?))))
        .collect::<Vec<_>>();
    let mut cache = match lock.write() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    for (agent, replacement) in replacements {
        if let Some((_, loaded)) = cache
            .manifests
            .iter_mut()
            .find(|(cached_agent, _)| *cached_agent == agent)
        {
            *loaded = replacement;
        }
    }
    drop(cache);
    MANIFEST_GENERATION.fetch_add(1, Ordering::Release);
}

fn manifest_cache() -> &'static RwLock<ManifestCache> {
    MANIFEST_CACHE.get_or_init(|| RwLock::new(build_manifest_cache()))
}

fn build_manifest_cache() -> ManifestCache {
    ManifestCache {
        manifests: Agent::ALL
            .into_iter()
            .filter_map(|agent| Some((agent, Arc::new(load_manifest_uncached(agent)?))))
            .collect(),
    }
}

fn manifest_summaries_from_cache(cache: &ManifestCache) -> Vec<AgentManifestSummary> {
    cache
        .manifests
        .iter()
        .map(|(agent, loaded)| manifest_summary_from_loaded(*agent, loaded))
        .collect()
}

fn manifest_summary_from_loaded(agent: Agent, loaded: &LoadedManifest) -> AgentManifestSummary {
    AgentManifestSummary {
        agent,
        active_version: loaded.version(),
        active_source: loaded.source.clone(),
        cached_remote_version: loaded.cached_remote_version.clone(),
        local_override_shadowing_remote: loaded.local_override_shadowing_remote,
        warning: loaded.warning.clone(),
    }
}

impl LoadedManifest {
    fn version(&self) -> Option<String> {
        self.rules.version().map(ToString::to_string)
    }
}

#[cfg(test)]
pub fn detect(agent: Agent, screen_content: &str) -> AgentDetection {
    detect_with_osc(
        agent,
        DetectionInput {
            screen: screen_content,
            osc_title: "",
            osc_progress: "",
        },
    )
}

pub fn detect_with_osc(agent: Agent, input: DetectionInput<'_>) -> AgentDetection {
    #[cfg(test)]
    TEST_EVALUATIONS.with(|count| count.set(count.get() + 1));
    load_manifest(agent).map_or(
        AgentDetection {
            state: AgentState::Idle,
            ..AgentDetection::UNKNOWN
        },
        |loaded| loaded.rules.detect(input),
    )
}

#[cfg(test)]
thread_local! {
    static TEST_EVALUATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Rule evaluations made for detection on this thread.
#[cfg(test)]
pub(crate) fn test_evaluations() -> usize {
    TEST_EVALUATIONS.with(std::cell::Cell::get)
}

pub fn explain(agent: Agent, screen_content: &str) -> DetectionExplain {
    explain_with_input(
        agent,
        DetectionInput {
            screen: screen_content,
            osc_title: "",
            osc_progress: "",
        },
    )
}

pub fn explain_with_input(agent: Agent, input: DetectionInput<'_>) -> DetectionExplain {
    let loaded = load_manifest(agent);
    let explained = loaded.as_ref().map(|loaded| loaded.rules.explain(input));
    let detection = explained.as_ref().map(|explained| explained.detection);
    let (matched_rule, evaluated_rules) = explained
        .map(|explained| (explained.matched_rule, explained.evaluated_rules))
        .unwrap_or_default();
    let shows = |visible: fn(&AgentDetection) -> bool| detection.as_ref().is_some_and(visible);
    let skip_state_update = shows(|detection| detection.skip_state_update);
    let status = super::manifest_update::load_status().agent_status(agent);
    let (remote_update_status, remote_update_error) = status
        .map(|status| (Some(status.last_result), status.last_error))
        .unwrap_or_default();
    DetectionExplain {
        agent: Some(agent_label(agent).to_string()),
        state: detection.map_or(AgentState::Idle, |detection| detection.state),
        source: loaded.as_ref().map(|loaded| loaded.source.clone()),
        screen_detection_skipped: false,
        visible_idle: shows(|detection| detection.visible_idle),
        visible_blocker: shows(|detection| detection.visible_blocker),
        visible_working: shows(|detection| detection.visible_working),
        skip_state_update,
        skipped_update_reason: matched_rule
            .as_ref()
            .filter(|_| skip_state_update)
            .map(|rule| format!("matched_rule:{}", rule.id)),
        fallback_reason: matched_rule
            .is_none()
            .then(|| DEFAULT_KNOWN_AGENT_IDLE_FALLBACK.to_string()),
        matched_rule,
        evaluated_rules,
        warning: loaded.as_ref().and_then(|loaded| loaded.warning.clone()),
        manifest_version: loaded.as_ref().and_then(|loaded| loaded.version()),
        cached_remote_version: loaded
            .as_ref()
            .and_then(|loaded| loaded.cached_remote_version.clone()),
        local_override_shadowing_remote: loaded
            .is_some_and(|loaded| loaded.local_override_shadowing_remote),
        remote_update_status,
        remote_update_error,
    }
}

pub fn explain_for_label(agent_label: &str, screen_content: &str) -> DetectionExplain {
    let Some(agent) = parse_agent_label(agent_label) else {
        return DetectionExplain {
            agent: Some(agent_label.to_string()),
            state: AgentState::Unknown,
            source: None,
            matched_rule: None,
            screen_detection_skipped: false,
            visible_idle: false,
            visible_blocker: false,
            visible_working: false,
            skip_state_update: false,
            skipped_update_reason: None,
            fallback_reason: Some("unknown_agent".to_string()),
            evaluated_rules: Vec::new(),
            warning: None,
            manifest_version: None,
            cached_remote_version: None,
            local_override_shadowing_remote: false,
            remote_update_status: None,
            remote_update_error: None,
        };
    };
    explain(agent, screen_content)
}

fn load_manifest(agent: Agent) -> Option<Arc<LoadedManifest>> {
    let lock = manifest_cache();
    let guard = match lock.read() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard
        .manifests
        .iter()
        .find(|(cached_agent, _)| *cached_agent == agent)
        .map(|(_, loaded)| loaded.clone())
}

fn load_manifest_uncached(agent: Agent) -> Option<LoadedManifest> {
    let mut loaded = with_remote_manifest(agent, Rules::built_in(agent)?);
    if loaded.cached_remote_version.is_none() {
        if let ManifestSource::Remote { version, .. } = &loaded.source {
            loaded.cached_remote_version = Some(version.clone());
        }
    }
    let path = override_path(agent);
    if !path.exists() {
        return Some(loaded);
    }
    loaded.local_override_shadowing_remote = loaded.cached_remote_version.is_some();
    let read = std::fs::read_to_string(&path)
        .map_err(|error| RulesError::Invalid(error.to_string()))
        .and_then(|content| Rules::read(agent, &content));
    match read {
        Ok(rules) => {
            loaded.rules = Arc::new(rules);
            loaded.source = ManifestSource::Override(path);
            loaded.warning = None;
        }
        Err(error) => {
            let why = match &error {
                RulesError::WrongAgent { .. } => error.to_string(),
                RulesError::Invalid(why) => format!("it could not be loaded: {why}"),
            };
            loaded.warning = Some(format!("ignored override {} because {why}", path.display()));
        }
    }
    Some(loaded)
}

/// The downloaded rules, unless those of this version are newer.
fn with_remote_manifest(agent: Agent, bundled: Arc<Rules>) -> LoadedManifest {
    let path = super::manifest_update::remote_manifest_path(agent);
    let bundled_version = bundled.version().cloned();
    let mut loaded = LoadedManifest {
        rules: bundled,
        source: ManifestSource::Bundled,
        warning: None,
        cached_remote_version: None,
        local_override_shadowing_remote: false,
    };
    if !path.exists() {
        return loaded;
    }
    let read = std::fs::read_to_string(&path)
        .map_err(|error| error.to_string())
        .and_then(|content| Rules::read_newer(agent, &content).map_err(|error| error.to_string()));
    let rules = match read {
        Ok(rules) => rules,
        Err(error) => {
            loaded.warning = Some(format!(
                "ignored remote manifest {} because it could not be loaded: {error}",
                path.display()
            ));
            return loaded;
        }
    };
    let version = rules.version().map(ToString::to_string).unwrap_or_default();
    if let Some(bundled) = bundled_version.filter(|bundled| rules.version() < Some(bundled)) {
        loaded.warning = Some(format!(
            "ignored remote manifest {} because cached version {version} is older than bundled {bundled}",
            path.display()
        ));
        loaded.cached_remote_version = Some(version);
        return loaded;
    }
    loaded.rules = Arc::new(rules);
    loaded.source = ManifestSource::Remote { path, version };
    loaded
}

pub fn agent_state_label(state: AgentState) -> &'static str {
    state.label()
}

pub fn explain_to_json_value(explain: &DetectionExplain) -> serde_json::Value {
    let matched_rule = explain.matched_rule.as_ref().map(|rule| {
        serde_json::json!({
            "id": rule.id,
            "priority": rule.priority,
            "region": rule.region,
            "state": agent_state_label(rule.state),
        })
    });
    let evaluated_rules: Vec<_> = explain
        .evaluated_rules
        .iter()
        .map(|rule| {
            serde_json::json!({
                "id": rule.id,
                "priority": rule.priority,
                "region": rule.region,
                "state": agent_state_label(rule.state),
                "matched": rule.matched,
                "evidence": {
                    "contains": &rule.evidence.contains,
                    "regex": &rule.evidence.regex,
                    "line_regex": &rule.evidence.line_regex,
                    "all_count": rule.evidence.all_count,
                    "any_count": rule.evidence.any_count,
                    "not_count": rule.evidence.not_count,
                    "region_bytes": rule.evidence.region_bytes,
                    "region_preview": &rule.evidence.region_preview,
                },
            })
        })
        .collect();

    serde_json::json!({
        "agent": explain.agent,
        "state": agent_state_label(explain.state),
        "manifest_source": explain.source.as_ref().map(|source| source.label()),
        "manifest_version": &explain.manifest_version,
        "cached_remote_version": &explain.cached_remote_version,
        "local_override_shadowing_remote": explain.local_override_shadowing_remote,
        "remote_update_status": &explain.remote_update_status,
        "remote_update_error": &explain.remote_update_error,
        "matched_rule": matched_rule,
        "visible_idle": explain.visible_idle,
        "visible_blocker": explain.visible_blocker,
        "visible_working": explain.visible_working,
        "screen_detection_skipped": explain.screen_detection_skipped,
        "skip_state_update": explain.skip_state_update,
        "skipped_update_reason": explain.skipped_update_reason,
        "fallback_reason": explain.fallback_reason,
        "warning": explain.warning,
        "evaluated_rules": evaluated_rules,
    })
}

fn override_path(agent: Agent) -> PathBuf {
    crate::config::config_dir()
        .join("agent-detection")
        .join(format!("{}.toml", agent_label(agent)))
}

#[cfg(test)]
mod tests;
