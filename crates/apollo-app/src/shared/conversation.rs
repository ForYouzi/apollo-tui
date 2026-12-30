//! Which terminal goes on with a conversation, from what the documents
//! `tui.agent.<terminal>` say: `{kind, session: {kind, value, source, agent},
//! resume: {source, agent, argv}, owner: {pid, started_ms},
//! options: {session, started_ms, argv, folder}}`.
//!
//! `options.argv` starts the agent as this process of it was started, without the conversation.
//! Null says that it can't come back as it was. It counts for that session and process only.
//! `options.folder` says whether the folder of the agent is known; else it is taken as the usual.
//!
//! For an agent that ended just now, `ended` has its `session`, `resume` and `owner`.

use serde_json::Value;

use super::names;
use super::sync::{SetError, Store};
use crate::agent_resume::{
    self, options, AgentResumePlan, PersistedAgentSession, ReportedAgentResume,
};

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
    /// Where the agent keeps the conversation is known.
    pub folder: bool,
    /// It has no message yet, so the plan begins another one.
    pub empty: bool,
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

/// What a document says about a conversation.
struct Held {
    /// The same for two terminals that have the same conversation.
    key: String,
    /// `None` when its agent can't come back as it was, or nobody noted how it was started.
    conversation: Option<Conversation>,
    /// It is known that the agent can't come back.
    refused: bool,
}

/// `folder` tells the same command of two agents apart.
fn read(document: &Value, folder: &str) -> Option<Held> {
    open(document, folder).or_else(|| {
        let mut ended = document["ended"].clone();
        ended.as_object_mut()?.insert("options".into(), document["options"].clone());
        open(&ended, folder)
    })
}

fn open(document: &Value, folder: &str) -> Option<Held> {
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
    if let Some(plan) = given() {
        return Some(Held {
            key: plan.dedupe_key.clone(),
            conversation: Some(Conversation {
                session,
                plan,
                folder: false,
                empty: false,
            }),
            refused: false,
        });
    }
    let session = session?;
    let plain = agent_resume::plan(&session.source, &session.agent, &session.session_ref)?;
    let key = plain.dedupe_key.clone();
    let (plan, refused) = if options::folder_variable(&session.agent).is_none() {
        (Some(plain), false)
    } else {
        // Without its options it could do more than it was allowed to.
        let noted = options_of(document);
        let start = noted
            .and_then(|noted| serde_json::from_value::<Vec<String>>(noted["argv"].clone()).ok());
        let plan = start.and_then(|start| options::plan(&session, &start));
        let refused = noted.is_some() && plan.is_none();
        (plan, refused)
    };
    let conversation = plan.map(|plan| Conversation {
        session: Some(session),
        plan,
        folder: document["options"]["folder"] == true,
        empty: false,
    });
    Some(Held {
        key,
        conversation,
        refused,
    })
}

/// What a document says about the options of the process and conversation that it has.
fn options_of(document: &Value) -> Option<&Value> {
    let options = &document["options"];
    let fits = options["session"] == document["session"]["value"]
        && options["started_ms"] == document["owner"]["started_ms"];
    (options.is_object() && fits).then_some(options)
}

/// The agent and its process whose options a document doesn't have yet.
pub(crate) fn without_options(document: &Value) -> Option<(&str, u64, u64)> {
    let session = &document["session"];
    let agent = session["agent"].as_str().or(document["kind"].as_str())?;
    options::folder_variable(agent)?;
    if !session["value"].is_string() || options_of(document).is_some() {
        return None;
    }
    let owner = &document["owner"];
    Some((agent, owner["pid"].as_u64()?, owner["started_ms"].as_u64()?))
}

/// Notes how the agent of a document starts again, and whether its folder is known.
pub(crate) fn note_options(document: &mut Value, argv: Option<Vec<String>>, folder: bool) {
    document["options"] = serde_json::json!({
        "session": document["session"]["value"],
        "started_ms": document["owner"]["started_ms"],
        "argv": argv,
        "folder": folder,
    });
}

/// Later is newer. One that runs comes before one that waits: nothing starts a conversation that
/// goes on somewhere. And one that can come back comes before one that can't.
fn rank(candidate: &Candidate, held: &Held, document: &Value) -> (bool, bool, u64, usize, String) {
    let owner = document["owner"].as_object().or(document["ended"]["owner"].as_object());
    let started = owner.and_then(|owner| owner["started_ms"].as_u64()).unwrap_or(0);
    let id = candidate.terminal.clone();
    // t10 is newer than t9.
    (candidate.runs, !held.refused, started, id.len(), id)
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
        if let Some(held) = read(&value, &candidate.cwd) {
            known.push((candidate, name, value, version, held));
        }
    }
    let Some(key) = known
        .iter()
        .find(|(candidate, ..)| candidate.terminal == terminal)
        .map(|(.., held)| held.key.clone())
    else {
        return Ok(decision);
    };
    known.retain(|(.., held)| held.key == key);
    known.sort_by_key(|(candidate, _, value, _, held)| rank(candidate, held, value));
    if let Some((candidate, .., held)) = known.pop() {
        if candidate.terminal == terminal {
            decision.keeps = held.conversation;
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
        if read(&value, folder).is_none_or(|now| now.key != key) {
            return Ok(false);
        }
        value["session"] = Value::Null;
        if let Some(fields) = value.as_object_mut() {
            fields.remove("resume");
        }
        if let Some(ended) = value.get_mut("ended").and_then(Value::as_object_mut) {
            ended.remove("session");
            ended.remove("resume");
            ended.remove("owner");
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
            "options": {"session": session, "started_ms": started_ms,
                        "argv": ["claude", "--permission-mode", "plan"]},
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
            let mut document = claude(session, 3);
            let (session, owner) = (document["session"].take(), document["owner"].take());
            document["kind"] = Value::Null;
            document["ended"] =
                json!({"kind": "claude", "at_ms": 5, "session": session, "owner": owner});
            document
        };
        let store = Fake::with(&[("t1", ended("s1")), ("t2", ended("s2")), ("t3", claude("s2", 6))]);
        let all = waiting(&["t1", "t2", "t3"]);
        let keeps = |terminal| {
            let decision = decide(&store, terminal, &all).unwrap();
            decision.keeps.map(|conversation| conversation.plan.argv)
        };
        let again = |session| ["claude", "--permission-mode", "plan", "--resume", session];
        assert_eq!(keeps("t1").unwrap(), again("s1"));
        assert_eq!(keeps("t2"), None);
        assert_eq!(keeps("t3").unwrap(), again("s2"));
        let given_up = store.get(&document("t2")).unwrap().0;
        assert_eq!(given_up["ended"], json!({"kind": "claude", "at_ms": 5}));

        // What is noted of an earlier process says nothing about this one.
        let mut other = ended("s1");
        other["ended"]["owner"]["started_ms"] = json!(4);
        let store = Fake::with(&[("t1", other)]);
        assert_eq!(decide(&store, "t1", &waiting(&["t1"])).unwrap().keeps, None);
    }

    #[test]
    fn an_agent_with_a_session_goes_on_with_its_own_command() {
        let store = Fake::with(&[("t1", claude("s1", 5)), ("t2", claude("s2", 6))]);
        let decision = decide(&store, "t1", &waiting(&["t1", "t2"])).unwrap();
        let keeps = decision.keeps.unwrap();
        assert_eq!(
            keeps.plan.argv,
            ["claude", "--permission-mode", "plan", "--resume", "s1"]
        );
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
    fn an_agent_comes_back_only_when_it_is_known_how_it_was_started() {
        let mut unknown = claude("s", 5);
        assert_eq!(without_options(&unknown), None);
        unknown["owner"]["started_ms"] = json!(6);
        assert_eq!(without_options(&unknown), Some(("claude", 7, 6)));
        let mut refused = unknown.clone();
        note_options(&mut refused, None, true);
        assert_eq!(without_options(&refused), None);
        for document in [&unknown, &refused] {
            let store = Fake::with(&[("t1", document.clone())]);
            let decision = decide(&store, "t1", &waiting(&["t1"])).unwrap();
            assert_eq!(decision, Decision::default());
            assert_eq!(store.session("t1"), "s");
        }

        // A folder that nobody could read is no reason to lose the conversation.
        for folder in [false, true] {
            let mut noted = unknown.clone();
            note_options(&mut noted, Some(vec!["claude".into()]), folder);
            let store = Fake::with(&[("t1", noted)]);
            let decision = decide(&store, "t1", &waiting(&["t1"])).unwrap();
            assert_eq!(decision.keeps.unwrap().folder, folder);
        }

        // While it runs, nothing else opens its conversation.
        let store = Fake::with(&[("t1", unknown.clone()), ("t2", claude("s", 9))]);
        let mut candidates = waiting(&["t1", "t2"]);
        candidates[0].runs = true;
        assert_eq!(decide(&store, "t2", &candidates).unwrap().keeps, None);
        // One that can't come back is not in the way of one that can.
        note_options(&mut unknown, None, true);
        let store = Fake::with(&[("t2", unknown), ("t1", claude("s", 1))]);
        let decision = decide(&store, "t1", &waiting(&["t1", "t2"])).unwrap();
        assert!(decision.keeps.is_some());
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
