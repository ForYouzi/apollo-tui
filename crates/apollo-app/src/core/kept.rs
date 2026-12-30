//! The documents that a process follows on another machine. Core tells about each change of them,
//! so what came once is still true, and nobody waits for the line to read it again. A write that
//! came too late fails as it does without this, and the next read asks core.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::CoreError;

/// What a call says about documents.
pub(super) enum About {
    Get(String),
    Set(String, Value),
    Follow(Vec<String>),
}

pub(super) fn about(method: &str, params: &Value) -> Option<About> {
    let name = || params["name"].as_str().map(str::to_owned);
    match method {
        "doc.get" => name().map(About::Get),
        "doc.set" => name().map(|name| About::Set(name, params["value"].clone())),
        "events.subscribe" => {
            let names = params["docs"].as_array()?.iter();
            let names = names.filter_map(|name| name.as_str().map(str::to_owned));
            Some(About::Follow(names.collect()))
        }
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Kept {
    /// Names, and with a `*` at the end how they begin.
    followed: Vec<String>,
    /// The newest version of each, as far as core told.
    versions: HashMap<String, u64>,
    /// Answers of `doc.get`.
    docs: HashMap<String, Value>,
    /// The start of a line, by its channel.
    lines: HashMap<u32, Vec<u8>>,
}

impl Kept {
    fn follows(&self, name: &str) -> bool {
        self.followed
            .iter()
            .any(|followed| match followed.strip_suffix('*') {
                Some(start) => name.starts_with(start),
                None => name == followed,
            })
    }

    /// What core would say.
    pub(super) fn answer(&self, method: &str, params: &Value) -> Option<Value> {
        match method {
            "doc.get" => {
                let name = params["name"].as_str().filter(|name| self.follows(name))?;
                let Some(version) = self.versions.get(name) else {
                    return Some(json!({"value": null, "version": 0}));
                };
                let doc = self.docs.get(name)?;
                (doc["version"] == *version).then(|| doc.clone())
            }
            "doc.list" => {
                let prefix = params["prefix"].as_str()?;
                let whole = |followed: &String| {
                    let start = followed.strip_suffix('*');
                    start.is_some_and(|start| prefix.starts_with(start))
                };
                self.followed.iter().find(|followed| whole(followed))?;
                let docs = self.versions.iter();
                let docs: Vec<_> = docs
                    .filter(|(name, _)| name.starts_with(prefix))
                    .map(|(name, version)| json!({"name": name, "version": version}))
                    .collect();
                Some(json!({"docs": docs}))
            }
            _ => None,
        }
    }

    /// Takes the answer of core, before anything that core sent after it.
    pub(super) fn came(&mut self, about: About, reply: &Result<Value, CoreError>) {
        match (about, reply) {
            (About::Get(name), Ok(answer)) => self.keep(name, &answer["value"], answer),
            (About::Set(name, value), Ok(answer)) => self.keep(name, &value, answer),
            (About::Set(name, _), Err(error)) if error.kind == "conflict" => {
                self.docs.remove(&name);
                // It is there, whatever was heard.
                self.versions.entry(name).or_insert(1);
            }
            (About::Follow(names), Ok(answer)) => {
                self.followed.extend(names);
                self.hear_all(&answer["docs"]);
            }
            _ => {}
        }
    }

    fn keep(&mut self, name: String, value: &Value, answer: &Value) {
        let version = answer["version"].as_u64().unwrap_or(0);
        let known = self.versions.get(&name).copied().unwrap_or(0);
        if version == 0 || version < known {
            return;
        }
        let doc = json!({"value": value, "version": version});
        self.docs.insert(name.clone(), doc);
        self.versions.insert(name, version);
    }

    fn hear(&mut self, doc: &Value) {
        let (Some(name), Some(version)) = (doc["name"].as_str(), doc["version"].as_u64()) else {
            return;
        };
        if self
            .versions
            .get(name)
            .is_none_or(|known| *known < version)
        {
            self.versions.insert(name.to_owned(), version);
            self.docs.remove(name);
        }
    }

    fn hear_all(&mut self, docs: &Value) {
        docs.as_array().into_iter().flatten().for_each(|doc| self.hear(doc));
    }

    /// News of core on a stream of `events.subscribe`, in lines.
    pub(super) fn news(&mut self, channel: u32, bytes: &[u8]) {
        let line = self.lines.entry(channel).or_default();
        line.extend_from_slice(bytes);
        let Some(end) = line.iter().rposition(|byte| *byte == b'\n') else {
            return;
        };
        let lines: Vec<u8> = line.drain(..=end).collect();
        for line in lines.split(|byte| *byte == b'\n') {
            let Ok(message) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let params = &message["params"];
            if message["method"] == "missed" {
                self.hear_all(&params["docs"]);
            } else if params["type"] == "doc" {
                self.hear(&params["data"]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(kept: &Kept, name: &str) -> Option<Value> {
        kept.answer("doc.get", &json!({"name": name}))
    }

    fn news(kept: &mut Kept, name: &str, version: u64) {
        let line = json!({"method": "event", "params": {
            "type": "doc", "data": {"name": name, "version": version}}});
        let line = format!("{line}\n");
        // A frame can end anywhere.
        let (first, second) = line.as_bytes().split_at(20);
        kept.news(7, first);
        kept.news(7, second);
    }

    #[test]
    fn a_document_is_known_until_core_tells_about_a_change() {
        let mut kept = Kept::default();
        let answer = json!({"value": "a", "version": 3});
        kept.came(About::Get("tui.a".into()), &Ok(answer.clone()));
        assert_eq!(get(&kept, "tui.a"), None, "nobody tells about it");

        let follow = About::Follow(vec!["tui.a".into(), "tui.l.*".into()]);
        let docs = json!({"docs": [{"name": "tui.a", "version": 3}, {"name": "tui.l.x", "version": 1}]});
        kept.came(follow, &Ok(docs));
        assert_eq!(get(&kept, "tui.a"), Some(answer));
        assert_eq!(get(&kept, "tui.l.x"), None, "it is there, and never came");
        let nothing = json!({"value": null, "version": 0});
        assert_eq!(get(&kept, "tui.l.y"), Some(nothing));
        assert_eq!(get(&kept, "other"), None);
        let list = |kept: &Kept, prefix| kept.answer("doc.list", &json!({"prefix": prefix}));
        let one = json!({"docs": [{"name": "tui.l.x", "version": 1}]});
        assert_eq!(list(&kept, "tui.l."), Some(one));
        assert_eq!(list(&kept, "tui."), None, "it follows only some of them");

        news(&mut kept, "tui.a", 4);
        assert_eq!(get(&kept, "tui.a"), None);
        // An answer from before that news.
        kept.came(About::Get("tui.a".into()), &Ok(json!({"value": "a", "version": 3})));
        assert_eq!(get(&kept, "tui.a"), None);
        kept.came(About::Set("tui.a".into(), json!("b")), &Ok(json!({"version": 5})));
        assert_eq!(get(&kept, "tui.a"), Some(json!({"value": "b", "version": 5})));
        news(&mut kept, "tui.a", 5);
        assert!(get(&kept, "tui.a").is_some(), "its own write");
    }

    #[test]
    fn after_a_conflict_core_is_asked() {
        let mut kept = Kept::default();
        kept.came(About::Follow(vec!["tui.a".into()]), &Ok(json!({"docs": []})));
        assert!(get(&kept, "tui.a").is_some());
        let conflict = CoreError::new("conflict", "somebody wrote it");
        kept.came(About::Set("tui.a".into(), json!(1)), &Err(conflict));
        assert_eq!(get(&kept, "tui.a"), None);
        kept.came(About::Get("tui.a".into()), &Ok(json!({"value": 2, "version": 1})));
        assert_eq!(get(&kept, "tui.a"), Some(json!({"value": 2, "version": 1})));
    }
}
