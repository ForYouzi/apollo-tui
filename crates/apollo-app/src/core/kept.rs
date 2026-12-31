//! The documents that a process follows on another machine. Core tells about each change of them,
//! so what came once is still true, and nobody waits for the line to read it again. A write that
//! came too late fails as it does without this, and the next read asks core.
//!
//! On this computer a read takes no time, so only one document is kept: which events the hooks of
//! plugins are for. Every change of the layout needs that.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use super::CoreError;

/// What a call says about documents.
pub(super) enum About {
    Get(String),
    Set(String, Value),
    /// With the number of changes that were known when it was asked.
    List(String, u64),
    Follow(Vec<String>),
}

/// What is known of a document.
struct Known {
    /// The newest version, as far as core told.
    version: u64,
    /// Whether it has a value. An event does not say it: a deleted document has a version too.
    is_there: Option<bool>,
}

/// Until when what is known of a document holds: it differs when the document changed, or when news
/// could be lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    gaps: u64,
    version: u64,
}

#[derive(Default)]
pub(super) struct Kept {
    /// The one document that is kept, else all that are followed.
    only: Option<&'static str>,
    /// Goes up when news were lost.
    gaps: u64,
    /// The name of this process in what it tells all others, and the last message of its own that
    /// came back. Core sends news in their order, so all from before that came too.
    me: String,
    heard: u64,
    /// Names, and with a `*` at the end how they begin, by the channel of the subscription.
    followed: HashMap<u32, Vec<String>>,
    known: HashMap<String, Known>,
    /// Answers of `doc.get`, also of documents that are not there.
    docs: HashMap<String, Value>,
    /// Goes up with all that is heard of documents.
    changes: u64,
    /// The start of a line, by its channel.
    lines: HashMap<u32, Vec<u8>>,
}

fn is_named(names: &[String], name: &str) -> bool {
    names.iter().any(|named| match named.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == named,
    })
}

impl Kept {
    pub(super) fn only(document: &'static str) -> Self {
        Self { only: Some(document), ..Self::default() }
    }

    /// The line is lost: nobody tells what changes from here on.
    pub(super) fn forget(&mut self) {
        let (only, gaps, me) = (self.only, self.gaps + 1, std::mem::take(&mut self.me));
        *self = Self { only, gaps, me, ..Self::default() };
    }

    pub(super) fn knows_itself(&mut self, me: &str) {
        me.clone_into(&mut self.me);
    }

    /// Whether this message of this process came back. `None`: that will not be known.
    pub(super) fn has_heard(&self, message: u64, seen: Seen) -> Option<bool> {
        (self.gaps == seen.gaps).then_some(self.heard >= message)
    }

    /// A followed document as it is, as far as core told.
    pub(super) fn followed(&self, name: &str) -> Option<(Value, Seen)> {
        self.followed.values().find(|names| is_named(names, name))?;
        let doc = self.docs.get(name)?;
        let version = self.known.get(name)?.version;
        let seen = Seen { gaps: self.gaps, version };
        (doc["version"] == version).then(|| (doc.clone(), seen))
    }

    fn keeps(&self, name: &str) -> bool {
        self.only.is_none_or(|only| only == name)
    }

    /// What a call that goes to core says about documents.
    pub(super) fn about(&self, method: &str, params: &Value) -> Option<About> {
        let name = || params["name"].as_str().filter(|name| self.keeps(name)).map(str::to_owned);
        match method {
            "doc.get" => name().map(About::Get),
            "doc.set" => name().map(|name| About::Set(name, params["value"].clone())),
            "doc.list" if self.only.is_none() => {
                let prefix = params["prefix"].as_str()?.to_owned();
                Some(About::List(prefix, self.changes))
            }
            "events.subscribe" => {
                let names = params["docs"].as_array()?.iter();
                let names = names.filter_map(|name| name.as_str().map(str::to_owned));
                Some(About::Follow(names.collect()))
            }
            _ => None,
        }
    }

    /// What core would say. `None`: only core knows it.
    pub(super) fn answer(&self, method: &str, params: &Value) -> Option<Value> {
        if self.only.is_some() {
            return None;
        }
        match method {
            "doc.get" => self.followed(params["name"].as_str()?).map(|(doc, _)| doc),
            "doc.list" => {
                let prefix = params["prefix"].as_str()?;
                let whole = |followed: &&String| {
                    let start = followed.strip_suffix('*');
                    start.is_some_and(|start| prefix.starts_with(start))
                };
                self.followed.values().flatten().find(whole)?;
                let mut docs = Vec::new();
                let known = self.known.iter();
                for (name, known) in known.filter(|(name, _)| name.starts_with(prefix)) {
                    if known.is_there? {
                        docs.push(json!({"name": name, "version": known.version}));
                    }
                }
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
            (About::Set(name, _), Err(error)) if error.kind == "conflict" => self.doubt(&name),
            (About::List(prefix, changes), Ok(answer)) => {
                let is_new = changes == self.changes;
                let listed = self.hear_all(&answer["docs"]);
                // What came meanwhile can be of a document that core did not have yet.
                if is_new {
                    for (name, known) in &mut self.known {
                        if name.starts_with(&prefix) && !listed.contains(name) {
                            known.is_there = Some(false);
                            self.docs.remove(name);
                        }
                    }
                }
            }
            (About::Follow(names), Ok(answer)) => {
                let channel = answer["channel"].as_u64().unwrap_or(0) as u32;
                self.followed.insert(channel, names);
                self.start_again(channel, &answer["docs"]);
            }
            _ => {}
        }
    }

    fn keep(&mut self, name: String, value: &Value, answer: &Value) {
        let Some(version) = answer["version"].as_u64().filter(|_| self.keeps(&name)) else {
            return;
        };
        if self.known.get(&name).is_some_and(|known| version < known.version) {
            return;
        }
        self.changes += 1;
        let doc = json!({"value": value, "version": version});
        self.docs.insert(name.clone(), doc);
        let is_there = Some(!value.is_null());
        self.known.insert(name, Known { version, is_there });
    }

    /// Only core can tell now how it is with this document.
    pub(super) fn doubt(&mut self, name: &str) {
        self.changes += 1;
        self.docs.remove(name);
        let known = self.known.entry(name.to_owned());
        known.or_insert(Known { version: 0, is_there: None }).is_there = None;
    }

    fn hear(&mut self, doc: &Value, is_there: Option<bool>) {
        let (Some(name), Some(version)) = (doc["name"].as_str(), doc["version"].as_u64()) else {
            return;
        };
        if !self.keeps(name) {
            return;
        }
        let known = self.known.get(name);
        if known.is_none_or(|known| known.version < version) {
            self.changes += 1;
            self.docs.remove(name);
            self.known.insert(name.to_owned(), Known { version, is_there });
        } else if let Some(known) = self.known.get_mut(name).filter(|known| known.version == version) {
            known.is_there = is_there.or(known.is_there);
        }
    }

    /// Takes a list of documents that are there, and gives their names.
    fn hear_all(&mut self, docs: &Value) -> HashSet<String> {
        let docs = docs.as_array().into_iter().flatten();
        docs.filter_map(|doc| {
            self.hear(doc, Some(true));
            doc["name"].as_str().map(str::to_owned)
        })
        .collect()
    }

    /// Core lists all documents of a subscription. One that is missing was deleted, or never written.
    fn start_again(&mut self, channel: u32, docs: &Value) {
        let listed = self.hear_all(docs);
        let names = self.followed.get(&channel).cloned().unwrap_or_default();
        let missing = |name: &&String| is_named(&names, name) && !listed.contains(*name);
        let missing: Vec<_> = self.known.keys().filter(missing).cloned().collect();
        missing.iter().for_each(|name| self.doubt(name));
    }

    /// News of core on a stream of `events.subscribe`, in lines.
    pub(super) fn news(&mut self, channel: u32, bytes: &[u8]) {
        if self.only.is_some() && !self.followed.contains_key(&channel) {
            return;
        }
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
                self.gaps += 1;
                self.start_again(channel, &params["docs"]);
            } else if params["type"] == "doc" {
                self.hear(&params["data"], None);
            } else if params["type"] == "topic" {
                let told = &params["data"]["data"];
                let sent = told["sent"].as_u64().filter(|_| told["from"] == self.me.as_str());
                self.heard = self.heard.max(sent.unwrap_or(0));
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
        assert_eq!(get(&kept, "tui.l.y"), None, "it can have been deleted, and has a version then");
        let nothing = json!({"value": null, "version": 0});
        kept.came(About::Get("tui.l.y".into()), &Ok(nothing.clone()));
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

    fn names(kept: &Kept, prefix: &str) -> Option<Vec<String>> {
        let list = kept.answer("doc.list", &json!({"prefix": prefix}))?;
        let docs = list["docs"].as_array().unwrap().iter();
        let mut names: Vec<_> = docs.map(|doc| doc["name"].as_str().unwrap().to_owned()).collect();
        names.sort();
        Some(names)
    }

    /// Follows these on this channel, and has read each of the listed ones.
    fn follow(kept: &mut Kept, channel: u32, names: &[&str], docs: &[&str]) {
        let names = names.iter().map(|name| (*name).to_owned()).collect();
        let list: Vec<_> = docs.iter().map(|name| json!({"name": name, "version": 1})).collect();
        let answer = json!({"channel": channel, "docs": list});
        kept.came(About::Follow(names), &Ok(answer));
        for name in docs {
            kept.came(About::Get((*name).into()), &Ok(json!({"value": "x", "version": 1})));
        }
    }

    fn missed(kept: &mut Kept, channel: u32, docs: Value) {
        let line = json!({"method": "missed", "params": {"docs": docs}});
        kept.news(channel, format!("{line}\n").as_bytes());
    }

    #[test]
    fn a_document_that_went_while_news_were_missed_is_not_known_any_more() {
        let mut kept = Kept::default();
        follow(&mut kept, 7, &["a.*", "single"], &["a.stays", "a.new", "a.gone", "single"]);
        follow(&mut kept, 8, &["b.*"], &["b.other"]);
        missed(&mut kept, 7, json!([{"name": "a.stays", "version": 1}, {"name": "a.new", "version": 4}]));
        assert_eq!(get(&kept, "a.stays"), Some(json!({"value": "x", "version": 1})));
        for changed in ["a.new", "a.gone", "single"] {
            assert_eq!(get(&kept, changed), None, "{changed}");
        }
        assert!(get(&kept, "b.other").is_some(), "another subscription missed nothing");
        assert_eq!(names(&kept, "b."), Some(vec!["b.other".into()]));

        // It is asked once.
        assert_eq!(names(&kept, "a."), None);
        let about = kept.about("doc.list", &json!({"prefix": "a."})).unwrap();
        let docs = json!({"docs": [{"name": "a.stays", "version": 1}, {"name": "a.new", "version": 4}]});
        kept.came(about, &Ok(docs));
        assert_eq!(names(&kept, "a."), Some(vec!["a.new".into(), "a.stays".into()]));
        assert_eq!(get(&kept, "a.gone"), None, "its version is not known");
    }

    #[test]
    fn one_document_alone_is_kept_until_it_changes_or_news_are_lost() {
        let mut kept = Kept::only("a.one");
        kept.knows_itself("me");
        follow(&mut kept, 7, &["a.*"], &["a.one", "a.two"]);
        assert_eq!(kept.followed("a.two"), None);
        assert_eq!(get(&kept, "a.one"), None, "here core answers");
        let (doc, seen) = kept.followed("a.one").unwrap();
        assert_eq!(doc["value"], "x");
        news(&mut kept, "a.two", 9);
        assert_eq!(kept.followed("a.one").unwrap().1, seen);

        // What this process tells comes back behind all that others did before.
        let told = |from: &str, sent: u64| {
            let line = json!({"method": "event", "params": {
                "type": "topic", "data": {"topic": "t", "data": {"from": from, "sent": sent}}}});
            format!("{line}\n")
        };
        kept.news(7, told("me", 3).as_bytes());
        kept.news(7, told("other", 8).as_bytes());
        assert_eq!((kept.has_heard(3, seen), kept.has_heard(4, seen)), (Some(true), Some(false)));

        news(&mut kept, "a.one", 2);
        assert_eq!(kept.followed("a.one"), None);
        missed(&mut kept, 7, json!([{"name": "a.one", "version": 2}]));
        assert_eq!(kept.has_heard(4, seen), None);
        kept.came(About::Get("a.one".into()), &Ok(json!({"value": "y", "version": 2})));
        let (_, seen) = kept.followed("a.one").unwrap();
        kept.forget();
        assert_eq!((kept.followed("a.one"), kept.has_heard(1, seen)), (None, None));
        assert!(kept.about("doc.get", &json!({"name": "a.two"})).is_none());
    }

    #[test]
    fn a_deleted_document_is_in_no_list() {
        let mut kept = Kept::default();
        follow(&mut kept, 7, &["a.*"], &["a.one", "a.two", "a.three"]);
        kept.came(About::Set("a.one".into(), Value::Null), &Ok(json!({"version": 2})));
        assert_eq!(names(&kept, "a."), Some(vec!["a.three".into(), "a.two".into()]));
        // The news of core do not say that somebody deleted it.
        news(&mut kept, "a.two", 2);
        assert_eq!(names(&kept, "a."), None);
        let deleted = json!({"value": null, "version": 2});
        kept.came(About::Get("a.two".into()), &Ok(deleted.clone()));
        assert_eq!(names(&kept, "a."), Some(vec!["a.three".into()]));
        assert_eq!(get(&kept, "a.two"), Some(deleted), "the next write needs its version");
    }

    #[test]
    fn a_list_from_before_a_new_document_does_not_hide_it() {
        let mut kept = Kept::default();
        follow(&mut kept, 7, &["a.*"], &[]);
        let about = kept.about("doc.list", &json!({"prefix": "a."})).unwrap();
        news(&mut kept, "a.new", 1);
        kept.came(about, &Ok(json!({"docs": []})));
        assert_eq!(names(&kept, "a."), None, "core is asked again");
    }

    #[test]
    fn after_a_conflict_core_is_asked() {
        let mut kept = Kept::default();
        kept.came(About::Follow(vec!["tui.a".into()]), &Ok(json!({"docs": []})));
        kept.came(About::Get("tui.a".into()), &Ok(json!({"value": null, "version": 0})));
        assert!(get(&kept, "tui.a").is_some());
        let conflict = CoreError::new("conflict", "somebody wrote it");
        kept.came(About::Set("tui.a".into(), json!(1)), &Err(conflict));
        assert_eq!(get(&kept, "tui.a"), None);
        kept.came(About::Get("tui.a".into()), &Ok(json!({"value": 2, "version": 1})));
        assert_eq!(get(&kept, "tui.a"), Some(json!({"value": 2, "version": 1})));
    }
}
