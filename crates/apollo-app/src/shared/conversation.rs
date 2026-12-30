//! The conversation of an agent and how it starts again, from the labels of its terminal. They are
//! the only place for both. The crate `apollo-agents` says what they mean, module `resume`: a hook
//! writes them, or a client.

use std::collections::BTreeMap;

use apollo_agents::processes::Owner;
use apollo_agents::resume::{self, Conversation, CONVERSATION_LABEL, PID_LABEL, RESUME_LABEL};
use serde::{Deserialize, Serialize};

use super::agents::Session;
use crate::agent_resume::{self, AgentSessionRef};

pub(crate) type Labels = BTreeMap<String, String>;

/// The place for a conversation in a command.
const PLACE: &str = "{conversation}";

/// Stands for the process of an agent that has not run on this core yet.
pub(crate) const NOBODY: Owner = Owner {
    pid: 0,
    started_ms: 0,
    group: None,
};

/// The conversation that a hook told, and the process that has it open.
pub(crate) fn told(labels: &Labels) -> Option<(Conversation, u32)> {
    let conversation = Conversation::parse(labels.get(CONVERSATION_LABEL)?)?;
    Some((conversation, labels.get(PID_LABEL)?.parse().ok()?))
}

/// The conversation that the process `pid` has open.
pub(crate) fn session(labels: &Labels, pid: u32) -> Option<Session> {
    let (conversation, _) = told(labels).filter(|(_, told)| *told == pid)?;
    let session = AgentSessionRef::of(&conversation);
    Some(Session {
        kind: session.kind,
        value: session.value,
        source: agent_resume::source_of(conversation.agent()),
        agent: conversation.agent().label().to_owned(),
    })
}

/// What [`RESUME_LABEL`] says, in the order that the hooks know.
#[derive(Serialize, Deserialize)]
struct Noted {
    agent: String,
    pid: u32,
    started_ms: u64,
    argv: Vec<String>,
}

impl Noted {
    fn read(labels: &Labels) -> Option<Self> {
        serde_json::from_str(labels.get(RESUME_LABEL)?).ok()
    }

    /// The agent gave this command itself.
    fn is_given(&self) -> bool {
        let waits = self.argv.iter().any(|word| word.contains(PLACE));
        !waits && agent_resume::validate_resume_argv(&self.argv).is_ok()
    }
}

/// The label for a command that the agent gave itself. It opens its conversation without being
/// told which.
pub(crate) fn given_label(agent: &str, owner: Owner, argv: &[String]) -> String {
    let noted = Noted {
        agent: agent.to_owned(),
        pid: owner.pid,
        started_ms: owner.started_ms,
        argv: argv.to_vec(),
    };
    serde_json::to_string(&noted).unwrap_or_default()
}

/// The agent that gave a command for the process `pid`, and the command.
pub(crate) fn given(labels: &Labels, pid: u32) -> Option<(String, Vec<String>)> {
    let noted = Noted::read(labels).filter(|noted| noted.pid == pid && noted.is_given())?;
    Some((noted.agent, noted.argv))
}

/// What a terminal says about its agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Held {
    /// Core keeps one command with it.
    pub key: String,
    /// The process of the agent. It can be over.
    pub pid: u32,
    started_ms: u64,
    /// The words of its command. `None`: it can't come back as it was, or nobody knows how.
    pub argv: Option<Vec<String>>,
}

/// `folder` tells the same command of two agents apart.
pub(crate) fn held(labels: &Labels, folder: &str) -> Option<Held> {
    let noted = Noted::read(labels);
    if let Some(noted) = noted.as_ref().filter(|noted| noted.is_given()) {
        let what = [folder, "\0", &noted.argv.join("\0")].concat();
        return Some(Held {
            key: format!(
                "{}/{}",
                noted.agent,
                crate::checksum::sha256(what.as_bytes())
            ),
            pid: noted.pid,
            started_ms: noted.started_ms,
            argv: Some(noted.argv.clone()),
        });
    }
    let (conversation, pid) = told(labels)?;
    let started_ms = noted
        .filter(|noted| noted.pid == pid && noted.agent == conversation.agent().label())
        .map(|noted| noted.started_ms);
    let argv = started_ms.and_then(|started_ms| {
        let owner = Owner {
            pid,
            started_ms,
            group: None,
        };
        resume::from_labels(labels, &owner, &conversation)
    });
    Some(Held {
        key: conversation.key(),
        pid,
        started_ms: started_ms.unwrap_or(0),
        argv,
    })
}

/// A terminal that has a conversation.
#[derive(Debug)]
pub(crate) struct Candidate {
    pub terminal: String,
    /// Its agent has it open now. Otherwise the terminal lost its program.
    pub runs: bool,
    pub held: Held,
}

/// The terminal that keeps the conversation of all of these. Every process decides the same: one
/// that is open comes first, then one that can come back, then the newest.
pub(crate) fn keeper(candidates: &[Candidate]) -> Option<&Candidate> {
    candidates.iter().max_by_key(|one| {
        let comes_back = one.held.argv.is_some();
        // t10 is newer than t9.
        (
            one.runs,
            comes_back,
            one.held.started_ms,
            one.terminal.len(),
            &one.terminal,
        )
    })
}

#[cfg(test)]
mod tests {
    use apollo_agents::Agent;

    use super::*;

    const OWNER: Owner = Owner {
        pid: 7,
        started_ms: 5,
        group: None,
    };

    fn words(line: &[&str]) -> Vec<String> {
        line.iter().map(|word| (*word).to_owned()).collect()
    }

    /// The labels of Claude Code with this conversation, started with `argv`.
    fn claude(id: &str, owner: Owner, argv: &[&str]) -> Labels {
        let start = resume::start_again(Agent::Claude, apollo_agents::Os::Linux, &words(argv), "");
        let (label, _) = resume::resume_label(Agent::Claude, &owner, start.as_deref());
        Labels::from([
            (CONVERSATION_LABEL.to_owned(), format!("claude/{id}")),
            (PID_LABEL.to_owned(), owner.pid.to_string()),
            (RESUME_LABEL.to_owned(), label),
        ])
    }

    fn prime(argv: &[&str]) -> Labels {
        let label = given_label("prime", OWNER, &words(argv));
        Labels::from([(RESUME_LABEL.to_owned(), label)])
    }

    #[test]
    fn a_label_counts_for_its_own_process_only() {
        let labels = claude("s1", OWNER, &["claude", "--permission-mode", "plan"]);
        let open = session(&labels, 7).unwrap();
        assert_eq!(
            (
                open.agent.as_str(),
                open.source.as_str(),
                open.value.as_str()
            ),
            ("claude", "apollo:claude", "s1")
        );
        assert_eq!(session(&labels, 8), None);
        let again = ["claude", "--permission-mode", "plan", "--resume", "s1"];
        let known = held(&labels, "/a").unwrap();
        assert_eq!((known.key.as_str(), known.pid), ("claude/s1", 7));
        assert_eq!(known.argv, Some(words(&again)));
        assert_eq!(held(&labels, "/b"), Some(known), "the folder says nothing");

        // Its command is the one of a process before it.
        let mut other = labels.clone();
        other.insert(PID_LABEL.to_owned(), "8".to_owned());
        let known = held(&other, "/a").unwrap();
        assert_eq!((known.key.as_str(), known.argv), ("claude/s1", None));
        // Its conversation has no message yet, or this was said about a process before it.
        let mut new = labels.clone();
        for (pid, argv) in [("7", &again[..3]), ("8", &again[..])] {
            new.insert(resume::NEW_LABEL.to_owned(), pid.to_owned());
            let known = held(&new, "/a").unwrap();
            assert_eq!(
                (known.key.as_str(), known.argv),
                ("claude/s1", Some(words(argv)))
            );
        }
        let unknown = claude("s1", OWNER, &["claude", "--new-option"]);
        assert_eq!(held(&unknown, "/a").unwrap().argv, None);
        assert_eq!(held(&Labels::new(), "/a"), None);
    }

    #[test]
    fn a_command_that_the_agent_gave_is_used() {
        let labels = prime(&["prime", "--continue"]);
        let known = held(&labels, "/a").unwrap();
        assert_eq!(known.argv, Some(words(&["prime", "--continue"])));
        assert!(known.key.starts_with("prime/") && known.key.len() <= 256);
        // The same command in another folder is another conversation.
        assert_ne!(held(&labels, "/b").unwrap().key, known.key);
        assert_eq!(
            given(&labels, 7),
            Some(("prime".into(), words(&["prime", "--continue"])))
        );
        assert_eq!(given(&labels, 8), None);
        for argv in [&["/bin/prime"][..], &[], &["prime", "{conversation}"]] {
            assert_eq!(held(&prime(argv), "/a"), None, "{argv:?}");
        }
    }

    #[test]
    fn one_terminal_keeps_a_conversation_whoever_asks() {
        let one = |terminal: &str, runs, started_ms, argv: &[&str]| Candidate {
            terminal: terminal.to_owned(),
            runs,
            held: held(
                &claude(
                    "s",
                    Owner {
                        started_ms,
                        ..OWNER
                    },
                    argv,
                ),
                "",
            )
            .unwrap(),
        };
        let (known, unknown) = (&["claude"][..], &["claude", "--new-option"][..]);
        let table = [
            (
                one("t9", false, 5, known),
                one("t10", false, 6, known),
                "t10",
            ),
            (
                one("t9", false, 6, known),
                one("t10", false, 5, known),
                "t9",
            ),
            (
                one("t9", false, 5, known),
                one("t10", false, 5, known),
                "t10",
            ),
            // Nothing starts a conversation that goes on somewhere.
            (
                one("t9", true, 5, unknown),
                one("t10", false, 6, known),
                "t9",
            ),
            // One that can't come back is not in the way of one that can.
            (
                one("t9", false, 5, known),
                one("t10", false, 6, unknown),
                "t9",
            ),
        ];
        for (first, second, winner) in table {
            let mut all = [first, second];
            assert_eq!(keeper(&all).unwrap().terminal, winner);
            all.reverse();
            assert_eq!(keeper(&all).unwrap().terminal, winner);
        }
        assert!(keeper(&[]).is_none());
    }
}
