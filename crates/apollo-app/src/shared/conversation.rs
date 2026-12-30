//! Which terminal goes on with a conversation, from what the documents
//! `tui.agent.<terminal>` say: `{kind, session: {kind, value, source, agent},
//! resume: {source, agent, argv}, owner: {started_ms}}`. For an agent that ended just now,
//! `ended` has its `session` and `resume`.

use serde_json::Value;

use super::names;
use super::sync::{SetError, Store};
use crate::agent_resume::{self, AgentResumePlan, PersistedAgentSession, ReportedAgentResume};

pub(crate) const PREFIX: &str = "tui.agent.";
const TRIES: usize = 8;

pub(crate) fn document(terminal: &str) -> String {
    format!("{PREFIX}{}", names::part(terminal))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Conversation {
    /// `None` when the agent only gave a command.
    pub session: Option<PersistedAgentSession>,
    pub plan: AgentResumePlan,
}

/// A terminal that has a document.
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    pub terminal: String,
    /// It has a program.
    pub runs: bool,
    pub cwd: String,
}

/// Who keeps a conversation.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Decision {
    /// What the asked terminal goes on with.
    pub keeps: Option<Conversation>,
    /// The terminals that had the same one and gave it up.
    pub lost: Vec<String>,
}

/// `folder` tells the same command of two agents apart.
fn read(document: &Value, folder: &str) -> Option<Conversation> {
    open(document, folder).or_else(|| open(&document["ended"], folder))
}

fn open(document: &Value, folder: &str) -> Option<Conversation> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let session = &document["session"];
    let persisted = || {
        let agent = text(&session["agent"]).or_else(|| text(&document["kind"]))?;
        let kind = serde_json::from_value(session["kind"].clone()).ok()?;
        let (source, value) = (session["source"].as_str()?, session["value"].as_str()?);
        agent_resume::session_ref_from_snapshot(source, &agent, kind, value)
    };
    // A command that the agent gave comes first.
    let given = || {
        let resume = &document["resume"];
        let argv = serde_json::from_value::<Vec<String>>(resume["argv"].clone()).ok()?;
        agent_resume::validate_resume_argv(&argv).ok()?;
        let given = ReportedAgentResume {
            source: text(&resume["source"])?,
            agent: text(&resume["agent"])?,
            argv,
        };
        Some(given.plan(std::path::Path::new(folder)))
    };
    let session = persisted();
    let plan = given().or_else(|| {
        let session = session.as_ref()?;
        agent_resume::plan(&session.source, &session.agent, &session.session_ref)
    })?;
    Some(Conversation { session, plan })
}

/// Later is newer. One that runs comes before one that waits: nothing starts a conversation that
/// goes on somewhere.
fn rank(candidate: &Candidate, document: &Value) -> (bool, u64, usize, String) {
    let started = document["owner"]["started_ms"].as_u64().unwrap_or(0);
    let id = candidate.terminal.clone();
    // t10 is newer than t9.
    (candidate.runs, started, id.len(), id)
}

/// Leaves the conversation of `terminal` to one of `candidates`, the newest, and takes it out of
/// the documents of the others. Every process decides the same.
pub(crate) fn decide(
    store: &dyn Store,
    terminal: &str,
    candidates: &[Candidate],
) -> Result<Decision, String> {
    let mut decision = Decision::default();
    let mut known = Vec::new();
    for candidate in candidates {
        let name = document(&candidate.terminal);
        let (value, version) = store.get(&name)?;
        if let Some(conversation) = read(&value, &candidate.cwd) {
            known.push((candidate, name, value, version, conversation));
        }
    }
    let Some(key) = known
        .iter()
        .find(|(candidate, ..)| candidate.terminal == terminal)
        .map(|(.., conversation)| conversation.plan.dedupe_key.clone())
    else {
        return Ok(decision);
    };
    known.retain(|(.., conversation)| conversation.plan.dedupe_key == key);
    known.sort_by_key(|(candidate, _, value, ..)| rank(candidate, value));
    if let Some((candidate, .., conversation)) = known.pop() {
        if candidate.terminal == terminal {
            decision.keeps = Some(conversation);
        }
    }
    for (candidate, name, value, version, _) in known {
        if give_up(store, &name, value, version, (&key, &candidate.cwd))? {
            decision.lost.push(candidate.terminal.clone());
        }
    }
    Ok(decision)
}

/// Takes the conversation out of a document, unless the terminal has another one by now.
fn give_up(
    store: &dyn Store,
    name: &str,
    mut value: Value,
    mut version: u64,
    (key, folder): (&str, &str),
) -> Result<bool, String> {
    for _ in 0..TRIES {
        if read(&value, folder).is_none_or(|now| now.plan.dedupe_key != key) {
            return Ok(false);
        }
        value["session"] = Value::Null;
        if let Some(fields) = value.as_object_mut() {
            fields.remove("resume");
        }
        if let Some(ended) = value.get_mut("ended").and_then(Value::as_object_mut) {
            ended.remove("session");
            ended.remove("resume");
        }
        match store.set(name, value, version, &[]) {
            Ok(_) => return Ok(true),
            Err(SetError::Conflict) => (value, version) = store.get(name)?,
            Err(SetError::Failed(why)) => return Err(why),
        }
    }
    Err(format!("{name} is being changed by others"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;
    use crate::shared::sync::Emit;

    /// Documents in memory. `between` is written by somebody else before the first write.
    #[derive(Default)]
    struct Fake {
        documents: Mutex<BTreeMap<String, (Value, u64)>>,
        between: Mutex<Option<(String, Value)>>,
    }

    impl Fake {
        fn with(documents: &[(&str, Value)]) -> Self {
            let fake = Self::default();
            for (terminal, value) in documents {
                fake.put(&document(terminal), value.clone());
            }
            fake
        }

        fn put(&self, name: &str, value: Value) {
            let mut documents = self.documents.lock().unwrap();
            let version = documents.get(name).map_or(1, |(_, version)| version + 1);
            documents.insert(name.to_owned(), (value, version));
        }

        fn session(&self, terminal: &str) -> Value {
            self.get(&document(terminal)).unwrap().0["session"]["value"].clone()
        }
    }

    impl Store for Fake {
        fn get(&self, name: &str) -> Result<(Value, u64), String> {
            let documents = self.documents.lock().unwrap();
            Ok(documents.get(name).cloned().unwrap_or((Value::Null, 0)))
        }

        fn set(&self, name: &str, value: Value, version: u64, _: &[Emit]) -> Result<u64, SetError> {
            if let Some((name, value)) = self.between.lock().unwrap().take() {
                self.put(&name, value);
            }
            if self.get(name).unwrap().1 != version {
                return Err(SetError::Conflict);
            }
            self.put(name, value);
            Ok(version + 1)
        }
    }

    fn claude(session: &str, started_ms: u64) -> Value {
        json!({
            "kind": "claude",
            "incarnation": 1,
            "session": {"kind": "id", "value": session, "source": "apollo:claude", "agent": "claude"},
            "name": "builder",
            "owner": {"pid": 7, "started_ms": started_ms},
            "later": {"kept": true},
        })
    }

    fn waiting(terminals: &[&str]) -> Vec<Candidate> {
        let candidate = |terminal: &&str| Candidate {
            terminal: (*terminal).to_owned(),
            runs: false,
            cwd: format!("/work/{terminal}"),
        };
        terminals.iter().map(candidate).collect()
    }

    #[test]
    fn an_agent_that_ended_just_before_its_terminal_goes_on_unless_another_has_its_conversation() {
        let ended = |session: &str| {
            let mut document = claude(session, 0);
            let session = document["session"].take();
            document["kind"] = Value::Null;
            document["owner"] = Value::Null;
            document["ended"] = json!({"kind": "claude", "at_ms": 5, "session": session});
            document
        };
        let store = Fake::with(&[("t1", ended("s1")), ("t2", ended("s2")), ("t3", claude("s2", 6))]);
        let all = waiting(&["t1", "t2", "t3"]);
        let keeps = |terminal| {
            let decision = decide(&store, terminal, &all).unwrap();
            decision.keeps.map(|conversation| conversation.plan.argv)
        };
        assert_eq!(keeps("t1").unwrap(), ["claude", "--resume", "s1"]);
        assert_eq!(keeps("t2"), None);
        assert_eq!(keeps("t3").unwrap(), ["claude", "--resume", "s2"]);
        let given_up = store.get(&document("t2")).unwrap().0;
        assert_eq!(given_up["ended"], json!({"kind": "claude", "at_ms": 5}));
    }

    #[test]
    fn an_agent_with_a_session_goes_on_with_its_own_command() {
        let store = Fake::with(&[("t1", claude("s1", 5)), ("t2", claude("s2", 6))]);
        let decision = decide(&store, "t1", &waiting(&["t1", "t2"])).unwrap();
        let keeps = decision.keeps.unwrap();
        assert_eq!(keeps.plan.argv, ["claude", "--resume", "s1"]);
        assert_eq!(keeps.session.unwrap().session_ref.value, "s1");
        assert!(decision.lost.is_empty());
        assert_eq!(store.session("t2"), "s2");
    }

    #[test]
    fn the_newer_of_two_terminals_keeps_a_conversation_whoever_asks() {
        for asked in ["t9", "t10"] {
            for (nine, ten, winner) in [(5, 6, "t10"), (6, 5, "t9"), (5, 5, "t10")] {
                let store = Fake::with(&[("t9", claude("s", nine)), ("t10", claude("s", ten))]);
                let loser = if winner == "t9" { "t10" } else { "t9" };
                let decision = decide(&store, asked, &waiting(&["t9", "t10"])).unwrap();
                assert_eq!(decision.keeps.is_some(), asked == winner);
                assert_eq!(decision.lost, [loser]);
                assert_eq!(store.session(winner), "s");
                assert_eq!(store.session(loser), Value::Null);
                let left = store.get(&document(loser)).unwrap().0;
                assert_eq!(left["name"], "builder");
                assert_eq!(left["later"]["kept"], true);
            }
        }
    }

    #[test]
    fn a_conversation_that_runs_is_not_started_again() {
        let store = Fake::with(&[("t1", claude("s", 5)), ("t2", claude("s", 6))]);
        let mut candidates = waiting(&["t1", "t2"]);
        candidates[0].runs = true;
        let decision = decide(&store, "t2", &candidates).unwrap();
        assert_eq!(decision.keeps, None);
        assert_eq!(decision.lost, ["t2"]);
    }

    #[test]
    fn a_session_that_came_meanwhile_stays() {
        let store = Fake::with(&[("t1", claude("s", 5)), ("t2", claude("s", 6))]);
        *store.between.lock().unwrap() = Some((document("t1"), claude("new", 9)));
        let decision = decide(&store, "t2", &waiting(&["t1", "t2"])).unwrap();
        assert!(decision.keeps.is_some());
        assert!(decision.lost.is_empty());
        assert_eq!(store.session("t1"), "new");
    }

    #[test]
    fn a_command_that_the_agent_gave_is_used() {
        let mut document = claude("s", 5);
        document["session"] = Value::Null;
        let argv = ["prime", "--continue"];
        document["resume"] = json!({"source": "custom:prime", "agent": "prime", "argv": argv});
        let store = Fake::with(&[("t1", document.clone()), ("t2", document)]);
        let decision = decide(&store, "t1", &waiting(&["t1", "t2"])).unwrap();
        assert_eq!(decision.keeps.unwrap().plan.argv, argv);
        // The same command in another folder is another conversation.
        assert!(decision.lost.is_empty());
    }

    #[test]
    fn what_is_no_conversation_is_left_alone() {
        for document in [
            Value::Null,
            json!({"kind": "claude", "session": null}),
            json!({"kind": "claude", "session": {"kind": "id", "value": "s", "source": "else"}}),
            json!({"kind": "claude", "resume": {"source": "s", "agent": "a", "argv": ["/bin/a"]}}),
        ] {
            let store = Fake::with(&[("t1", document)]);
            let decision = decide(&store, "t1", &waiting(&["t1"])).unwrap();
            assert_eq!(decision, Decision::default());
        }
    }
}
