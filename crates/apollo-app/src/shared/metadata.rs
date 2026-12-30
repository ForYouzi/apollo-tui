//! What programs report about a terminal or a workspace: `tui.meta.pane.<terminal>` and
//! `tui.meta.ws.<workspace>`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::layout::Extra;
use super::names::part;
use crate::metadata_tokens::MetadataTokens;
use crate::terminal::AgentMetadata;

pub(crate) const PREFIX: &str = "tui.meta.";
/// Core writes all documents at every change, so one source writes only so often.
const EVERY_MS: u64 = 1_000;

pub(crate) fn of_terminal(terminal: &str) -> String {
    format!("{PREFIX}pane.{}", part(terminal))
}

pub(crate) fn of_workspace(workspace: &str) -> String {
    format!("{PREFIX}ws.{}", part(workspace))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Metadata {
    /// The real id of the terminal or workspace.
    pub of: String,
    pub tokens: MetadataTokens,
    /// The order of the last report of each source.
    pub seq: BTreeMap<String, u64>,
    /// Titles and names for the agent, by source.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub reports: BTreeMap<String, AgentMetadata>,
    /// The agent that a source reports for.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub token_sources: BTreeSet<String>,
    /// When a source last wrote.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub written_ms: BTreeMap<String, u64>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Metadata {
    /// How long a source has to wait before it writes again.
    pub(crate) fn wait_ms(&self, source: &str, now_ms: u64) -> u64 {
        self.written_ms.get(source).map_or(0, |written| {
            // A clock can go back.
            (written + EVERY_MS).saturating_sub(now_ms).min(EVERY_MS)
        })
    }

    pub(crate) fn note_write(&mut self, source: &str, now_ms: u64) {
        self.written_ms
            .retain(|_, written| *written + EVERY_MS > now_ms);
        self.written_ms.insert(source.to_owned(), now_ms);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn a_source_writes_once_a_second() {
        let mut metadata = Metadata::default();
        metadata.note_write("a", 5_000);
        assert_eq!(metadata.wait_ms("a", 5_300), 700);
        assert_eq!(metadata.wait_ms("b", 5_300), 0);
        assert_eq!(metadata.wait_ms("a", 6_000), 0);
        metadata.note_write("b", 6_500);
        assert_eq!(metadata.written_ms.len(), 1);
    }

    #[test]
    fn expired_tokens_of_a_document_are_not_shown() {
        let mut metadata = Metadata::default();
        let now = Instant::now();
        let patch = HashMap::from([("model".to_owned(), Some("big".to_owned()))]);
        metadata
            .tokens
            .patch(patch, Some(Duration::from_secs(5)), now);
        let saved = serde_json::to_value(&metadata).unwrap();
        assert_eq!(saved["tokens"]["model"]["value"], "big");
        assert!(saved["tokens"]["model"]["expires_ms"].is_u64());
        let read: Metadata = serde_json::from_value(saved).unwrap();

        let mut early = MetadataTokens::default();
        assert!(early.follow(&read.tokens, now));
        let later = now + Duration::from_secs(6);
        let mut late = MetadataTokens::default();
        assert!(!late.follow(&read.tokens, later));
        assert!(late.values().is_empty());
        // What is shown already goes with its own deadline, which tells about it.
        assert!(!early.follow(&read.tokens, later));
        assert!(early.expire_at(later));
    }
}
