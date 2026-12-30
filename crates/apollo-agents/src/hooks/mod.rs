//! The hooks that agents run to tell core what they do and which conversation they have open.
//!
//! [`install`], [`check`] and [`remove`] only plan: they read the files of the machine through
//! [`Files`], and answer what to write there. So the same works on this computer and over the core
//! of another one. What a person has in the settings of an agent stays as it is.

use std::collections::BTreeMap;

use crate::agent::{Agent, Os};

mod agents;
mod command;
mod config_edit;
mod draft;
mod folders;
mod json_text;
mod opencode;
mod scripts;
mod version;

pub use folders::VARIABLES;
pub use version::{needed_version, NeededVersion};

/// The computer that the agent runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub os: Os,
    pub home: String,
    /// The variables that move the folder of an agent, those of [`VARIABLES`] that are set there.
    pub env: BTreeMap<String, String>,
}

/// Reads files of that computer.
pub trait Files {
    /// `None`: there is no file.
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String>;
    fn is_folder(&self, path: &str) -> Result<bool, String>;
}

/// Something to do, in the order of the plan. Folders above a file are made when they are missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A file that is ours. `program`: a person could start it, where files have such a mark. Agents
    /// start it with its interpreter, so it also works without.
    Put {
        path: String,
        bytes: Vec<u8>,
        program: bool,
    },
    /// A file of the person. When it has something else than `before` now, plan again.
    Change {
        path: String,
        before: Option<Vec<u8>>,
        after: Vec<u8>,
    },
    Remove {
        path: String,
    },
    /// Only when nothing is in it.
    RemoveFolder {
        path: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// What to tell the person when it is done.
    pub say: Vec<String>,
    /// What can't be done. The steps are right without it, but in the end it is a failure.
    pub trouble: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookState {
    NotInstalled,
    Current,
    Outdated,
}

/// The hook of an agent on a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    /// The file that shows whether it is installed.
    pub path: String,
    pub state: HookState,
    /// `None`: it doesn't say one.
    pub installed: Option<u32>,
    pub expected: u32,
}

/// The agents that have a hook, in the order to list them.
pub const AGENTS: [Agent; 18] = [
    Agent::Pi,
    Agent::Omp,
    Agent::Claude,
    Agent::Codex,
    Agent::GithubCopilot,
    Agent::Devin,
    Agent::Droid,
    Agent::Kimi,
    Agent::OpenCode,
    Agent::Kilo,
    Agent::Hermes,
    Agent::Qodercli,
    Agent::Qwen,
    Agent::Cursor,
    Agent::Mastracode,
    Agent::Antigravity,
    Agent::Grok,
    Agent::Letta,
];

/// The name of the hook of an agent, in commands and in the hook itself.
pub fn name(agent: Agent) -> &'static str {
    match agent {
        Agent::Antigravity => "antigravity-cli",
        _ => agent.label(),
    }
}

/// Whether the hook of this agent tells its state too, and not only its conversation.
pub fn tells_state(agent: Agent) -> bool {
    matches!(
        agent,
        Agent::Pi | Agent::Omp | Agent::Mastracode | Agent::OpenCode | Agent::Kilo | Agent::Kimi
    )
}

/// Every file that the functions below can ask for, and the folder of the agent, which must be
/// there. A client that reads over a network can get them all at once.
pub fn needs(agent: Agent, machine: &Machine) -> Vec<String> {
    agents::paths(agent, machine)
}

/// `None`: this agent has no hook.
pub fn check(agent: Agent, machine: &Machine, files: &dyn Files) -> Result<Option<Hook>, String> {
    AGENTS
        .contains(&agent)
        .then(|| agents::check(agent, machine, files))
        .transpose()
}

/// Also replaces an older one.
pub fn install(agent: Agent, machine: &Machine, files: &dyn Files) -> Result<Plan, String> {
    agents::install(agent, draft::Draft::new(machine, files))
}

pub fn remove(agent: Agent, machine: &Machine, files: &dyn Files) -> Result<Plan, String> {
    agents::remove(agent, draft::Draft::new(machine, files))
}

#[cfg(test)]
mod examples;
#[cfg(test)]
mod tests;
