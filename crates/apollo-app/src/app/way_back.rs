//! How each agent starts again, written on its terminal as soon as it is known. Its hook puts the
//! conversation there and gives core the command, also when nothing of Apollo runs.
//!
//! The rules are those of the crate `apollo-agents`. All that is read comes from core and from the
//! machine of the panes, so it is the same for a terminal on another machine.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use apollo_agents::processes::Owner;
use apollo_agents::resume::Conversation;
use apollo_agents::{resume, Agent, Os};
use serde_json::{json, Value};

use crate::core::{Core, CoreError};
use crate::place::place;
use crate::shared::conversation;

/// What is written on each terminal, or is being written: the agent, and whether it comes back.
#[derive(Clone, Default)]
pub(super) struct WaysBack(Arc<Mutex<HashMap<String, (Owner, bool)>>>);

impl WaysBack {
    /// Writes it once for each agent. `labels` are those of the terminal. Without `returns`, a
    /// shell comes instead of the agent.
    pub(super) fn write(
        &self,
        core: &Arc<Core>,
        terminal: &str,
        (agent, owner): (Agent, Owner),
        labels: &BTreeMap<String, String>,
        returns: bool,
    ) {
        let wanted = (owner, returns);
        if self.all().insert(terminal.to_owned(), wanted) == Some(wanted) {
            return;
        }
        let (all, core, labels) = (self.clone(), core.clone(), labels.clone());
        let id = terminal.to_owned();
        let spawned = crate::thread_spawn::spawn_named("apollo-way-back", move || {
            let label = match label(&core, &id, (agent, owner), &labels, returns) {
                Ok(Some(label)) => label,
                // It is tried again when somebody looks at the agent the next time.
                unknown => {
                    if let Err(error) = unknown {
                        tracing::debug!(
                            "cannot say how the agent in {} starts again: {}",
                            crate::logging::terminal(&id),
                            crate::logging::known(&error)
                        );
                    }
                    return all.forget(&id, wanted);
                }
            };
            let is_wanted = all.all().get(&id) == Some(&wanted);
            if !is_wanted
                || label
                    .iter()
                    .all(|(name, text)| labels.get(*name) == Some(text))
            {
                return;
            }
            let params = json!({"terminal": id, "labels": label});
            if core.call("terminal.label", params).is_err() {
                all.forget(&id, wanted);
            }
        });
        if spawned.is_err() {
            self.forget(terminal, wanted);
        }
    }

    fn forget(&self, terminal: &str, written: (Owner, bool)) {
        let mut all = self.all();
        if all.get(terminal) == Some(&written) {
            all.remove(terminal);
        }
    }

    fn all(&self) -> MutexGuard<'_, HashMap<String, (Owner, bool)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The labels to write. `None`: something isn't known yet.
fn label(
    core: &Core,
    terminal: &str,
    (agent, owner): (Agent, Owner),
    labels: &BTreeMap<String, String>,
    returns: bool,
) -> Result<Option<BTreeMap<&'static str, String>>, CoreError> {
    let answer = core.call("terminal.processes", json!({"terminal": terminal}))?;
    let known = owner;
    let Some((owner, argv)) = process_of(&answer, agent, known) else {
        return Ok(None);
    };
    let gave = |pid| conversation::given(labels, pid).is_some();
    if returns && (gave(owner.pid) || gave(known.pid)) {
        // It said itself how.
        return Ok(Some(BTreeMap::new()));
    }
    let lives = |pid| listed(&answer).iter().any(|(owner, _)| owner.pid == pid);
    let goes_on = conversation::told(labels)
        .filter(|(told, before)| !lives(*before) && opens(&argv, agent, told));
    let folder = folder_of(agent, owner.pid, &argv, labels).or_else(|| {
        let (_, before) = goes_on.as_ref()?;
        resume::told_folder(labels, *before).map(str::to_owned)
    });
    let start = if returns {
        let Some(folder) = &folder else {
            return Ok(None);
        };
        resume::start_again(agent, Os::read(&place().facts().os), &argv, folder)
    } else {
        None
    };
    let (label, why) = resume::resume_label(agent, &owner, start.as_deref());
    if let Some(why) = why.filter(|_| returns) {
        tracing::debug!(
            "the agent in {} does not come back: {why}",
            crate::logging::terminal(terminal)
        );
    }
    let mut changed = BTreeMap::from([(resume::RESUME_LABEL, label)]);
    if goes_on.is_some() {
        // Core started it again. Its hook says the same, but it can be lost once more before that.
        changed.insert(resume::PID_LABEL, owner.pid.to_string());
        changed.insert(resume::FOLDER_LABEL, folder.unwrap_or_default());
        // Core opened it, so it has a message.
        changed.insert(resume::NEW_LABEL, String::new());
    }
    Ok(Some(changed))
}

/// Whether the command line of an agent names this conversation.
fn opens(argv: &[String], agent: Agent, conversation: &Conversation) -> bool {
    let names = |word: &String| {
        let start = word.strip_suffix(conversation.id());
        start.is_some_and(|start| start.is_empty() || start.ends_with('='))
    };
    conversation.agent() == agent && argv.iter().skip(1).any(names)
}

/// The processes that `terminal.processes` answered, and how each one was started.
pub(super) fn listed(answer: &Value) -> Vec<(Owner, Vec<String>)> {
    let processes = answer["processes"].as_array().into_iter().flatten();
    processes
        .filter_map(|process| {
            let argv = serde_json::from_value(process["argv"].clone()).ok()?;
            let number = |name: &str| process[name].as_u64();
            let owner = Owner {
                pid: number("pid")?.try_into().ok()?,
                started_ms: number("started_ms").unwrap_or(0),
                group: number("group").and_then(|group| group.try_into().ok()),
            };
            Some((owner, argv))
        })
        .collect()
}

/// The process that is the agent itself, and how it was started. The one that is known can be a
/// launcher such as `npx claude`: then it is the only other one that runs the agent.
pub(super) fn process_of(
    answer: &Value,
    agent: Agent,
    known: Owner,
) -> Option<(Owner, Vec<String>)> {
    let processes = listed(answer);
    let is_known = |owner: &Owner| (owner.pid, owner.started_ms) == (known.pid, known.started_ms);
    let first = processes.iter().find(|(owner, _)| is_known(owner))?;
    let mut others = processes
        .iter()
        .filter(|(_, argv)| resume::runs(agent, argv));
    let one = others.next().filter(|_| others.next().is_none());
    let itself = resume::runs(agent, &first.1);
    Some(if itself { first } else { one.unwrap_or(first) }.clone())
}

/// What the variable for the folder of the agent says: its hook told it, or its process shows it.
pub(super) fn folder_of(
    agent: Agent,
    pid: u32,
    argv: &[String],
    labels: &BTreeMap<String, String>,
) -> Option<String> {
    let Some(variable) = resume::folder_variable(agent) else {
        return Some(String::new());
    };
    let told = resume::told_folder(labels, pid).map(str::to_owned);
    told.or_else(|| place().process_variable(pid, variable, argv))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(processes: &[(u32, &[&str])]) -> Value {
        let process = |(pid, argv): &(u32, &[&str])| json!({"pid": pid, "started_ms": 5, "group": 7, "argv": argv});
        json!({"processes": processes.iter().map(process).collect::<Vec<_>>()})
    }

    #[test]
    fn a_launcher_gives_way_to_the_agent_that_it_started() {
        let known = Owner {
            pid: 7,
            started_ms: 5,
            group: Some(7),
        };
        let pid = |processes: &[(u32, &[&str])]| {
            let found = process_of(&answer(processes), Agent::Claude, known);
            found.map(|(owner, _)| owner.pid)
        };
        let launcher: (u32, &[&str]) = (7, &["npm", "exec", "claude"]);
        assert_eq!(pid(&[(7, &["claude"]), (8, &["claude"])]), Some(7));
        assert_eq!(
            pid(&[launcher, (8, &["claude", "--model", "opus"])]),
            Some(8)
        );
        // Two of them: nobody can tell which one it is.
        assert_eq!(
            pid(&[launcher, (8, &["claude"]), (9, &["claude"])]),
            Some(7)
        );
        assert_eq!(pid(&[(8, &["claude"])]), None);
    }

    #[test]
    fn a_command_line_names_its_conversation() {
        let opens = |argv: &[&str], agent, id: &str| {
            let argv: Vec<String> = argv.iter().map(|word| (*word).to_owned()).collect();
            super::opens(&argv, agent, &Conversation::parse(id).unwrap())
        };
        let claude = ["claude", "--verbose", "--resume", "s1"];
        assert!(opens(&claude, Agent::Claude, "claude/s1"));
        assert!(opens(
            &["copilot", "--resume=s1"],
            Agent::GithubCopilot,
            "copilot/s1"
        ));
        assert!(!opens(&claude, Agent::Claude, "claude/s2"));
        assert!(!opens(&claude, Agent::Claude, "claude/1"));
        assert!(!opens(&claude, Agent::Claude, "codex/s1"));
        assert!(!opens(&["claude"], Agent::Claude, "claude/s1"));
    }

    #[test]
    fn the_word_of_the_hook_about_the_folder_comes_first() {
        let labels = BTreeMap::from([
            (resume::PID_LABEL.to_owned(), "8".to_owned()),
            (resume::FOLDER_LABEL.to_owned(), "/moved".to_owned()),
        ]);
        let folder = |agent| folder_of(agent, 8, &[], &labels);
        assert_eq!(folder(Agent::Claude).as_deref(), Some("/moved"));
        assert_eq!(folder(Agent::GithubCopilot).as_deref(), Some(""));
    }
}
