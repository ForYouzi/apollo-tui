//! Which agent runs in a terminal, from core's list of its processes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::Agent;
use crate::jobs::{ForegroundJob, ForegroundProcess, System, agent_in_job};

/// The process that is the agent. A later one can get the same number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    pub pid: u32,
    #[serde(default)]
    pub started_ms: u64,
    /// Its process group. Windows has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
}

#[derive(Debug, Clone)]
struct Process {
    group: Option<u32>,
    started_ms: u64,
    in_front: bool,
    info: ForegroundProcess,
}

/// What `terminal.processes` answered.
#[derive(Debug, Clone, Default)]
pub struct Processes {
    list: Vec<Process>,
    /// Nothing is missing.
    complete: bool,
}

/// Where the agent of a terminal is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sight {
    /// It has the terminal.
    InFront(Agent, Owner),
    /// It lives, but another program has the terminal, such as the shell after Ctrl+Z.
    Behind,
    /// It is part of what is in front, which doesn't look like an agent this time.
    Unclear,
    Gone,
}

/// Whether a program is a shell that a person types in.
pub fn is_shell(name: &str) -> bool {
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim_start_matches('-')
        .trim_end_matches(".exe")
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "fish"
            | "ksh"
            | "mksh"
            | "csh"
            | "tcsh"
            | "elvish"
            | "xonsh"
            | "nu"
            | "pwsh"
            | "powershell"
            | "cmd"
    )
}

fn number(value: &Value) -> Option<u32> {
    value.as_u64()?.try_into().ok()
}

impl Processes {
    pub fn read(answer: &Value) -> Self {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let list = answer["processes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|process| {
                let argv: Option<Vec<String>> = serde_json::from_value(process["argv"].clone())
                    .ok()
                    .flatten();
                Some(Process {
                    group: number(&process["group"]),
                    started_ms: process["started_ms"].as_u64().unwrap_or(0),
                    in_front: process["foreground"] == true,
                    info: ForegroundProcess {
                        pid: number(&process["pid"])?,
                        name: text(&process["name"]).unwrap_or_default(),
                        argv0: text(&process["argv0"]),
                        cmdline: text(&process["command_line"])
                            .or_else(|| argv.as_ref().map(|argv| argv.join(" "))),
                        argv,
                    },
                })
            })
            .collect();
        Self {
            list,
            complete: answer["complete"] == true,
        }
    }

    /// What has the terminal: a whole process group or, on Windows, one program.
    fn job(&self) -> Option<ForegroundJob> {
        let processes: Vec<_> = self
            .list
            .iter()
            .filter(|process| process.in_front)
            .collect();
        let first = processes.first()?;
        Some(ForegroundJob {
            process_group_id: first.group.unwrap_or(first.info.pid),
            processes: processes
                .iter()
                .map(|process| process.info.clone())
                .collect(),
        })
    }

    fn agent_in_front(&self, system: &dyn System) -> Option<(Agent, Owner)> {
        let (agent, pid) = agent_in_job(&self.job()?, system)?;
        let process = self.list.iter().find(|process| process.info.pid == pid)?;
        Some((
            agent,
            Owner {
                pid,
                started_ms: process.started_ms,
                group: process.group,
            },
        ))
    }

    /// Whether a process of the terminal has this number.
    pub fn lives(&self, pid: u32) -> bool {
        self.list.iter().any(|process| process.info.pid == pid)
    }

    fn alive(&self, owner: &Owner) -> Option<&Process> {
        self.list
            .iter()
            .find(|process| process.info.pid == owner.pid && process.started_ms == owner.started_ms)
    }

    /// Looks for the agent that is known to run here, or for a new one.
    pub fn look_for(&self, known: Option<(Agent, Owner)>, system: &dyn System) -> Sight {
        let seen = self.agent_in_front(system);
        let Some((agent, owner)) = known else {
            return seen.map_or(Sight::Gone, |(agent, owner)| Sight::InFront(agent, owner));
        };
        let old = self.alive(&owner);
        if let Some((new, process)) = seen {
            // A launcher and its child are the same agent. The first one that was seen counts
            // while it lives.
            let same = new == agent && old.is_some_and(|old| old.in_front);
            return Sight::InFront(new, if same { owner } else { process });
        }
        match old {
            Some(old) if old.in_front => Sight::Unclear,
            Some(_) => Sight::Behind,
            None if !self.complete => Sight::Unclear,
            None => Sight::Gone,
        }
    }

    /// Whether an agent runs anywhere in the terminal, in front or behind. None when the list is
    /// not whole and shows none.
    pub fn has_agent(&self, system: &dyn System) -> Option<bool> {
        let group = |process: &Process| process.group.unwrap_or(process.info.pid);
        let mut jobs: BTreeMap<u32, Vec<ForegroundProcess>> = BTreeMap::new();
        for process in &self.list {
            jobs.entry(group(process))
                .or_default()
                .push(process.info.clone());
        }
        let found = jobs.into_iter().any(|(process_group_id, processes)| {
            let job = ForegroundJob {
                process_group_id,
                processes,
            };
            agent_in_job(&job, system).is_some()
        });
        (found || self.complete).then_some(found)
    }

    /// The name of the terminal's shell, when it waits for a command and nothing else runs in
    /// front.
    pub fn idle_shell(&self, shell: u32) -> Option<String> {
        let job = self.job()?;
        let [process] = job.processes.as_slice() else {
            return None;
        };
        (process.pid == shell && is_shell(&process.name)).then(|| process.name.clone())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::jobs::Elsewhere;

    const SHELL: u32 = 10;

    fn process(pid: u32, group: u32, in_front: bool, argv: &[&str]) -> Value {
        json!({"pid": pid, "parent": 1, "group": group, "foreground": in_front,
               "name": argv[0].rsplit('/').next(), "argv": argv, "started_ms": u64::from(pid) * 10})
    }

    fn processes(list: &[Value]) -> Processes {
        Processes::read(&json!({"processes": list, "complete": true}))
    }

    fn owner(pid: u32, group: u32) -> Owner {
        Owner {
            pid,
            started_ms: u64::from(pid) * 10,
            group: Some(group),
        }
    }

    #[test]
    fn an_agent_is_found_behind_its_launcher() {
        let seen = processes(&[
            process(SHELL, 10, false, &["zsh"]),
            process(20, 20, true, &["npm", "exec", "@anthropic-ai/claude-code"]),
            process(21, 20, true, &["node", "/usr/local/bin/claude"]),
        ]);
        assert_eq!(
            seen.look_for(None, &Elsewhere),
            Sight::InFront(Agent::Claude, owner(21, 20))
        );
        assert_eq!(seen.idle_shell(SHELL), None);
    }

    #[test]
    fn a_suspended_agent_is_behind_and_an_ended_one_gone() {
        let known = Some((Agent::Claude, owner(20, 20)));
        let shell = process(SHELL, 10, true, &["zsh"]);
        let suspended = processes(&[shell.clone(), process(20, 20, false, &["claude"])]);
        assert_eq!(suspended.look_for(known, &Elsewhere), Sight::Behind);
        let ended = processes(std::slice::from_ref(&shell));
        assert_eq!(ended.look_for(known, &Elsewhere), Sight::Gone);
        assert_eq!(ended.idle_shell(SHELL), Some("zsh".into()));
        // Nothing can be said when a part of the list is missing.
        let partly = Processes::read(&json!({"processes": [shell], "complete": false}));
        assert_eq!(partly.look_for(known, &Elsewhere), Sight::Unclear);
    }

    #[test]
    fn an_agent_behind_the_shell_is_there_and_a_part_of_a_list_says_nothing() {
        let shell = process(SHELL, 10, true, &["zsh"]);
        let behind = processes(&[shell.clone(), process(20, 20, false, &["claude"])]);
        assert_eq!(behind.has_agent(&Elsewhere), Some(true));
        assert_eq!(
            processes(std::slice::from_ref(&shell)).has_agent(&Elsewhere),
            Some(false)
        );
        let partly = Processes::read(&json!({"processes": [shell], "complete": false}));
        assert_eq!(partly.has_agent(&Elsewhere), None);
        assert_eq!(Processes::read(&json!({})).has_agent(&Elsewhere), None);
    }

    #[test]
    fn a_later_process_with_the_same_number_is_another_agent() {
        let mut list = [process(20, 20, true, &["claude"])];
        let known = Some((Agent::Claude, owner(20, 20)));
        assert_eq!(
            processes(&list).look_for(known, &Elsewhere),
            Sight::InFront(Agent::Claude, owner(20, 20))
        );
        list[0]["started_ms"] = json!(9_000);
        let later = Owner {
            started_ms: 9_000,
            ..owner(20, 20)
        };
        assert_eq!(
            processes(&list).look_for(known, &Elsewhere),
            Sight::InFront(Agent::Claude, later)
        );
    }

    #[test]
    fn the_child_of_a_launcher_is_no_second_agent() {
        let known = Some((Agent::Claude, owner(20, 20)));
        let seen = processes(&[
            process(20, 20, true, &["sh", "/usr/bin/claude"]),
            process(21, 20, true, &["claude"]),
        ]);
        assert_eq!(
            seen.look_for(known, &Elsewhere),
            Sight::InFront(Agent::Claude, owner(20, 20))
        );
    }
}
