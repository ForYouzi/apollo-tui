//! What a person dismissed, for all windows: release notes and announcements.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::App;

pub(super) const SEEN: &str = "tui.seen";
const TRIES: usize = 8;

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Seen {
    /// Versions.
    #[serde(default)]
    release_notes: BTreeSet<String>,
    /// Each as `<version>/<id>`.
    #[serde(default)]
    announcements: BTreeSet<String>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

fn announcement(version: &str, id: &str) -> String {
    format!("{version}/{id}")
}

impl App {
    pub(super) fn note_release_notes_seen(&self) -> std::io::Result<()> {
        let Some(notes) = &self.state.latest_release_notes else {
            return Ok(());
        };
        self.note_seen(|seen| seen.release_notes.insert(notes.version.clone()))
    }

    pub(super) fn note_announcement_seen(&self, version: &str, id: &str) -> std::io::Result<()> {
        self.note_seen(|seen| seen.announcements.insert(announcement(version, id)))
    }

    /// Hides the announcement that a person dismissed, here or in another window.
    pub(super) fn follow_seen(&mut self) {
        let Some(shown) = &self.state.product_announcement else {
            return;
        };
        let Some(core) = self.core().filter(|_| !shown.preview) else {
            return;
        };
        let seen: Seen = core
            .call("doc.get", json!({"name": SEEN}))
            .ok()
            .and_then(|mut doc| serde_json::from_value(doc["value"].take()).ok())
            .unwrap_or_default();
        if seen
            .announcements
            .contains(&announcement(&shown.version, &shown.id))
        {
            self.state.product_announcement = None;
        }
    }

    /// `add` says whether something is new.
    fn note_seen(&self, add: impl Fn(&mut Seen) -> bool) -> std::io::Result<()> {
        let Some(core) = self.core() else {
            return Ok(());
        };
        let mut result = Ok(());
        for _ in 0..TRIES {
            let mut doc = core.call("doc.get", json!({"name": SEEN}))?;
            let mut seen: Seen = match doc["value"].take() {
                Value::Null => Seen::default(),
                value => serde_json::from_value(value)?,
            };
            if !add(&mut seen) {
                return Ok(());
            }
            let write = json!({"name": SEEN, "value": seen, "version": doc["version"]});
            match core.call("doc.set", write) {
                Ok(_) => return Ok(()),
                // Another window wrote it meanwhile.
                Err(error) if error.kind == "conflict" => result = Err(error.into()),
                Err(error) => return Err(error.into()),
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_seen_keeps_fields_it_does_not_know() {
        let value = json!({"release_notes": ["1.0.0"], "announcements": ["1.0.0/keys"], "later": 1});
        let seen: Seen = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&seen).unwrap(), value);
        assert_eq!(serde_json::from_value::<Seen>(json!({})).unwrap(), Seen::default());
    }
}
