//! The names that people gave to agents: the document `apollo.names`. It decides who has a name; the
//! labels of the terminals follow it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::agent::Agent;

/// What another version wrote stays as it is.
pub type Extra = serde_json::Map<String, serde_json::Value>;

pub const DOCUMENT: &str = "apollo.names";
/// The labels that other clients read: the name, and the kind of agent it belongs to.
pub const NAME_LABEL: &str = "apollo.name";
pub const KIND_LABEL: &str = "apollo.name-kind";

/// A name that an agent has now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Live {
    pub terminal: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The agent is being started, until then: it has the name already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting_until_ms: Option<u64>,
    /// The label the terminal had when the name was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_before: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Live {
    fn starts(&self, now_ms: u64) -> bool {
        self.starting_until_ms.is_some_and(|until| now_ms < until)
    }
}

/// A name whose agent doesn't run. It is back with the agent, unless another one took it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dormant {
    pub name: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Names {
    #[serde(default)]
    pub live: BTreeMap<String, Live>,
    #[serde(default)]
    pub dormant: BTreeMap<String, Dormant>,
    /// Terminals whose name was taken away, and the label that has to go.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cleared: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The agent that runs in a terminal now, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Running<'a> {
    pub terminal: &'a str,
    pub kind: Option<&'a str>,
    pub session: Option<&'a str>,
    /// The name on the terminal's label.
    pub label: Option<&'a str>,
}

/// Whether a conversation is the one a name belongs to. Not every agent tells its own.
fn same_session(name: Option<&str>, agent: Option<&str>) -> bool {
    name.is_none() || name == agent
}

/// Whether two words mean the same kind of agent. One that is not known here has only its own word.
fn same_kind(one: &str, other: &str) -> bool {
    match (Agent::parse(one), Agent::parse(other)) {
        (Some(one), Some(other)) => one == other,
        (None, None) => one == other,
        _ => false,
    }
}

/// Whether an agent can have this name.
pub fn valid_name(name: &str) -> Result<(), &'static str> {
    if name.len() > 1024 {
        return Err("Name exceeds 1024 UTF-8 bytes");
    }
    if name
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
    {
        return Err("Use a single line without control characters");
    }
    if name.trim().is_empty() {
        return Err("Name must contain non-whitespace text");
    }
    if is_pane_id(name) {
        return Err("Name cannot be a pane ID (e.g. w1:p2)");
    }
    Ok(())
}

fn is_pane_id(name: &str) -> bool {
    let number = |text: &str| {
        !text.is_empty()
            && text.bytes().all(|byte| {
                byte.is_ascii_digit()
                    || byte.is_ascii_uppercase() && !matches!(byte, b'I' | b'L' | b'O' | b'U')
            })
    };
    name.strip_prefix('w')
        .and_then(|rest| rest.split_once(":p"))
        .is_some_and(|(space, pane)| number(space) && number(pane))
}

impl Names {
    /// The name that the agent in `terminal` has now, also while it is being started.
    pub fn shown(
        &self,
        terminal: &str,
        kind: Option<&str>,
        session: Option<&str>,
        now_ms: u64,
    ) -> Option<&str> {
        self.live
            .iter()
            .find(|(_, live)| live.terminal == terminal)
            .filter(|(_, live)| match kind {
                Some(kind) => same_kind(&live.kind, kind),
                None => live.starts(now_ms),
            })
            .map(|(name, _)| name.as_str())
            .or_else(|| {
                let dormant = self.dormant.get(terminal)?;
                (kind.is_some_and(|kind| same_kind(&dormant.kind, kind))
                    && same_session(dormant.session.as_deref(), session)
                    && !self.live.contains_key(&dormant.name))
                .then_some(dormant.name.as_str())
            })
    }

    fn name_of(&self, terminal: &str) -> Option<&str> {
        self.live
            .iter()
            .find(|(_, live)| live.terminal == terminal)
            .map(|(name, _)| name.as_str())
    }

    /// Gives a name to the agent in `agent.terminal`. An agent that had it and doesn't run keeps
    /// it for later.
    pub fn give(&mut self, name: &str, agent: Running<'_>, starting_until_ms: Option<u64>) {
        let Some(kind) = agent.kind else { return };
        if let Some(live) = self.live.remove(name) {
            if live.terminal != agent.terminal {
                self.sleep(name, live);
            }
        }
        self.forget(agent.terminal);
        self.cleared.remove(agent.terminal);
        self.live.insert(
            name.to_owned(),
            Live {
                terminal: agent.terminal.to_owned(),
                kind: Agent::parse(kind)
                    .map_or(kind, |agent| agent.label())
                    .to_owned(),
                session: agent.session.map(str::to_owned),
                starting_until_ms,
                label_before: agent.label.map(str::to_owned),
                extra: Extra::new(),
            },
        );
    }

    /// Takes the name of an agent away for good.
    pub fn clear(&mut self, terminal: &str, label: Option<&str>) {
        self.forget(terminal);
        if let Some(label) = label {
            self.cleared.insert(terminal.to_owned(), label.to_owned());
        }
    }

    fn forget(&mut self, terminal: &str) {
        self.live.retain(|_, live| live.terminal != terminal);
        self.dormant.remove(terminal);
    }

    fn sleep(&mut self, name: &str, live: Live) {
        self.dormant.insert(
            live.terminal,
            Dormant {
                name: name.to_owned(),
                kind: live.kind,
                session: live.session,
                extra: live.extra,
            },
        );
    }

    /// Forgets the names of terminals that are gone.
    pub fn drop_terminals(&mut self, exists: impl Fn(&str) -> bool) {
        self.live.retain(|_, live| exists(&live.terminal));
        self.dormant.retain(|terminal, _| exists(terminal));
        self.cleared.retain(|terminal, _| exists(terminal));
    }

    /// Hides the names of agents that ended, and gives them back to those that are there again.
    pub fn tidy(&mut self, agents: &[Running<'_>], now_ms: u64) {
        for agent in agents {
            self.take_label(agent);
            let live = self.name_of(agent.terminal).map(str::to_owned);
            if let Some(name) = live {
                let Some(live) = self.live.get_mut(&name) else {
                    continue;
                };
                let runs = agent.kind.is_some_and(|kind| same_kind(&live.kind, kind));
                let starts = live.starts(now_ms);
                if agent.label == Some(name.as_str()) {
                    live.label_before = None;
                }
                if runs {
                    // The name stays through the agent's own clear and resume.
                    if agent.session.is_some() {
                        live.session = agent.session.map(str::to_owned);
                    }
                } else if !starts {
                    if let Some(live) = self.live.remove(&name) {
                        self.sleep(&name, live);
                    }
                }
                continue;
            }
            let back = self
                .shown(agent.terminal, agent.kind, agent.session, now_ms)
                .map(str::to_owned);
            if let Some(name) = back {
                self.give(&name, *agent, None);
            }
        }
    }

    /// Takes over a label that another client changed.
    fn take_label(&mut self, agent: &Running<'_>) {
        let Some(label) = agent.label else {
            self.cleared.remove(agent.terminal);
            return;
        };
        if self.cleared.get(agent.terminal).map(String::as_str) == Some(label) {
            return;
        }
        let known = match self.name_of(agent.terminal) {
            Some(name) => {
                let before = self
                    .live
                    .get(name)
                    .and_then(|live| live.label_before.clone());
                name == label || before.as_deref() == Some(label)
            }
            None => self
                .dormant
                .get(agent.terminal)
                .is_some_and(|dormant| dormant.name == label),
        };
        if known || valid_name(label).is_err() {
            return;
        }
        let name = self.free(label, agent.terminal);
        if agent.kind.is_some() {
            self.give(&name, *agent, None);
        }
    }

    /// The name itself or, when another agent has it, with a number behind.
    fn free(&self, name: &str, terminal: &str) -> String {
        let taken = |name: &str| {
            self.live
                .get(name)
                .is_some_and(|live| live.terminal != terminal)
        };
        if !taken(name) {
            return name.to_owned();
        }
        (2..)
            .map(|number| format!("{name} {number}"))
            .find(|name| !taken(name))
            .unwrap_or_else(|| name.to_owned())
    }

    /// The labels that the terminal has to get, or none when they are right. The name of an agent
    /// that doesn't run stays on its terminal: other clients hide it too.
    pub fn labels(
        &self,
        terminal: &str,
        labels: &BTreeMap<String, String>,
    ) -> Option<(String, String)> {
        let live = self.live.iter().find(|(_, live)| live.terminal == terminal);
        let wanted = match (live, self.dormant.get(terminal)) {
            (Some((name, live)), _) => (name.clone(), live.kind.clone()),
            (None, Some(dormant)) => (dormant.name.clone(), dormant.kind.clone()),
            (None, None) if self.cleared.contains_key(terminal) => Default::default(),
            (None, None) => return None,
        };
        let has = |label: &str| labels.get(label).cloned().unwrap_or_default();
        let right = wanted.0 == has(NAME_LABEL) && same_kind(&wanted.1, &has(KIND_LABEL));
        (!right).then_some(wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000;

    fn agent<'a>(terminal: &'a str, kind: Option<&'a str>, label: Option<&'a str>) -> Running<'a> {
        Running {
            terminal,
            kind,
            session: None,
            label,
        }
    }

    fn shown<'a>(names: &'a Names, terminal: &str, kind: &str) -> Option<&'a str> {
        names.shown(terminal, Some(kind), None, NOW)
    }

    #[test]
    fn a_name_is_back_with_the_same_kind_of_agent() {
        let mut names = Names::default();
        let claude = agent("t1", Some("claude"), None);
        names.give("reviewer", claude, None);
        assert_eq!(shown(&names, "t1", "claude"), Some("reviewer"));

        // The agent ends, another kind runs, and the first kind again.
        names.tidy(&[agent("t1", None, Some("reviewer"))], NOW);
        assert!(names.live.is_empty());
        assert_eq!(shown(&names, "t1", "codex"), None);
        names.tidy(&[agent("t1", Some("codex"), Some("reviewer"))], NOW);
        assert_eq!(shown(&names, "t1", "codex"), None);
        assert_eq!(shown(&names, "t1", "claude"), Some("reviewer"));
        names.tidy(&[agent("t1", Some("claude"), Some("reviewer"))], NOW);
        assert_eq!(names.live["reviewer"].terminal, "t1");
        assert!(names.dormant.is_empty());
    }

    #[test]
    fn another_agent_may_take_a_hidden_name() {
        let mut names = Names::default();
        names.give("reviewer", agent("t1", Some("claude"), None), None);
        names.tidy(&[agent("t1", None, None)], NOW);
        names.give("reviewer", agent("t2", Some("codex"), None), None);
        assert_eq!(shown(&names, "t1", "claude"), None);
        names.tidy(&[agent("t1", Some("claude"), None)], NOW);
        assert_eq!(names.live["reviewer"].terminal, "t2");
        // It is back when it is free again.
        names.clear("t2", None);
        assert_eq!(shown(&names, "t1", "claude"), Some("reviewer"));
    }

    #[test]
    fn a_name_belongs_to_its_conversation_when_the_agent_tells_one() {
        let mut names = Names::default();
        let with = |session| Running {
            session,
            ..agent("t1", Some("claude"), Some("reviewer"))
        };
        names.give("reviewer", with(Some("s1")), None);
        // The agent's own clear keeps the name.
        names.tidy(&[with(Some("s2"))], NOW);
        assert_eq!(names.live["reviewer"].session.as_deref(), Some("s2"));
        names.tidy(&[agent("t1", None, Some("reviewer"))], NOW);
        for (session, name) in [
            (None, None),
            (Some("s3"), None),
            (Some("s2"), Some("reviewer")),
        ] {
            assert_eq!(names.shown("t1", Some("claude"), session, NOW), name);
        }
    }

    #[test]
    fn a_name_is_kept_while_its_agent_starts() {
        let mut names = Names::default();
        names.give("worker", agent("t1", Some("claude"), None), Some(NOW + 1));
        names.tidy(&[agent("t1", None, None)], NOW);
        assert_eq!(names.shown("t1", None, None, NOW), Some("worker"));
        names.tidy(&[agent("t1", None, None)], NOW + 1);
        assert_eq!(names.shown("t1", None, None, NOW + 1), None);
    }

    #[test]
    fn labels_follow_the_names() {
        let mut names = Names::default();
        let labels = |name: &str, kind: &str| {
            BTreeMap::from([
                (NAME_LABEL.to_owned(), name.to_owned()),
                (KIND_LABEL.to_owned(), kind.to_owned()),
            ])
        };
        let none = BTreeMap::new();
        assert_eq!(names.labels("t1", &none), None);
        names.give("reviewer", agent("t1", Some("codex"), None), None);
        let wanted = Some(("reviewer".to_owned(), "codex".to_owned()));
        assert_eq!(names.labels("t1", &none), wanted);
        assert_eq!(names.labels("t1", &labels("reviewer", "codex")), None);

        // The process that named it died between its two writes.
        names.give("second", agent("t1", Some("codex"), Some("reviewer")), None);
        names.tidy(&[agent("t1", Some("codex"), Some("reviewer"))], NOW);
        assert!(names.live.contains_key("second"));
        assert!(names.labels("t1", &labels("reviewer", "codex")).is_some());

        names.clear("t1", Some("second"));
        names.tidy(&[agent("t1", Some("codex"), Some("second"))], NOW);
        assert!(names.live.is_empty());
        assert_eq!(
            names.labels("t1", &labels("second", "codex")),
            Some(Default::default())
        );
        names.tidy(&[agent("t1", Some("codex"), None)], NOW);
        assert_eq!(names, Names::default());
    }

    #[test]
    fn a_name_from_another_client_is_taken_over() {
        let mut names = Names::default();
        names.give("reviewer", agent("t1", Some("claude"), None), None);
        names.tidy(&[agent("t2", Some("codex"), Some("reviewer"))], NOW);
        assert_eq!(names.live["reviewer 2"].terminal, "t2");
        names.tidy(&[agent("t1", Some("claude"), Some("builder"))], NOW);
        assert_eq!(names.live["builder"].terminal, "t1");
        assert!(!names.live.contains_key("reviewer"));
    }

    #[test]
    fn a_kind_has_more_than_one_word_and_an_unknown_one_its_own() {
        for (one, other, same) in [
            ("agy", "antigravity", true),
            ("qodercli", "qoder", true),
            ("claude", "codex", false),
            ("goose", "goose", true),
            ("goose", "crush", false),
            ("goose", "claude", false),
        ] {
            assert_eq!(same_kind(one, other), same, "{one} {other}");
        }
        let mut names = Names::default();
        names.give("scout", agent("t1", Some("antigravity"), None), None);
        names.give("bird", agent("t2", Some("goose"), None), None);
        assert_eq!(names.live["scout"].kind, "agy");
        assert_eq!(shown(&names, "t1", "agy"), Some("scout"));
        assert_eq!(shown(&names, "t2", "goose"), Some("bird"));
        let labels = BTreeMap::from([
            (NAME_LABEL.to_owned(), "scout".to_owned()),
            (KIND_LABEL.to_owned(), "antigravity".to_owned()),
        ]);
        assert_eq!(names.labels("t1", &labels), None);
    }

    #[test]
    fn agent_names_accept_exact_single_line_labels() {
        for name in [
            "Agent Hello",
            "  研发 / Q&A  ",
            "🚀 v2.1",
            "--clear",
            "Review #1",
            "a:b",
            "w:p",
            "w1:p",
            "w:p1",
            "term_ab",
            "w1:p2 notes",
            &"é".repeat(512),
        ] {
            assert!(valid_name(name).is_ok(), "expected {name:?} to be valid");
        }
        for name in [
            "",
            "   ",
            "\t",
            "a\nb",
            "a\u{85}b",
            "a\u{2028}b",
            "a\u{2029}b",
            "w1:p2",
            "wA:pZ",
            &format!("{}x", "é".repeat(512)),
        ] {
            assert!(valid_name(name).is_err(), "expected {name:?} to be invalid");
        }
    }
}
