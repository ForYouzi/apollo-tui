//! Which agents are installed where the panes are.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use apollo_agents::hooks::{self, Machine};
use apollo_agents::{Agent, Os};

use crate::place::{Place, Run, POWERSHELL};
use crate::start_program::StartProgram as _;

const LIMIT: Duration = Duration::from_secs(20);

/// Writes the names of `$APOLLO_NAMES` that are programs. Then it takes three arguments for each
/// program in the folder of an agent: the name to write, the folder, and the path in it with `*`.
const LOOK: &str = r#"
    for name in $APOLLO_NAMES; do
        command -v "$name" >/dev/null 2>&1 && echo "$name"
    done
    while [ $# -ge 3 ]; do
        for file in "$2"/$3; do
            [ -f "$file" ] && [ -x "$file" ] && echo "$1"
        done
        shift 3
    done
    exit 0"#;
/// The same. The three are the lines of `$env:APOLLO_FOLDERS`.
const LOOK_ON_WINDOWS: &str = r#"
    foreach ($name in $env:APOLLO_NAMES.Split(' ')) {
        if (Get-Command $name -CommandType Application, ExternalScript -ErrorAction Ignore) { $name }
    }
    $lines = $env:APOLLO_FOLDERS.Split([char]10)
    for ($at = 0; $at + 2 -lt $lines.Length; $at += 3) {
        $path = [Management.Automation.WildcardPattern]::Escape($lines[$at + 1]) + '\' + $lines[$at + 2]
        if (Test-Path -Path $path -PathType Leaf) { $lines[$at] }
    }
    exit 0"#;

pub(super) struct Installed {
    os: Os,
    /// The commands that another machine has. Here they are looked for one by one.
    there: Option<BTreeSet<String>>,
    machine: Machine,
}

impl Installed {
    pub(super) fn at(place: &Place, machine: Machine) -> io::Result<Self> {
        let there = match place {
            Place::Here(_) => None,
            Place::There { .. } => Some(look_there(place, &machine)?),
        };
        Ok(Self {
            os: machine.os,
            there,
            machine,
        })
    }

    /// The program to tell a person.
    pub(super) fn command_of(&self, agent: Agent) -> &'static str {
        agent.programs(self.os)[0]
    }

    pub(super) fn has(&self, agent: Agent) -> bool {
        let mut programs = agent.programs(self.os).iter();
        match &self.there {
            Some(there) => programs.any(|program| there.contains(*program)),
            None => {
                let folder = PathBuf::from(hooks::folder(agent, &self.machine));
                let mut beside = agent.programs_in_folder(self.os).iter();
                programs.any(|program| command_available(program))
                    || beside.any(|path| has_program(&folder, path))
            }
        }
    }
}

/// Whether there is a program with this path in a folder. A `*` is any folder.
fn has_program(folder: &Path, path: &str) -> bool {
    let Some((before, after)) = path.split_once("/*/") else {
        return is_program(&folder.join(path));
    };
    fs::read_dir(folder.join(before))
        .into_iter()
        .flatten()
        .flatten()
        .any(|one| has_program(&one.path(), after))
}

fn look_there(place: &Place, machine: &Machine) -> io::Result<BTreeSet<String>> {
    let os = machine.os;
    let names: Vec<&str> = hooks::AGENTS
        .iter()
        .flat_map(|agent| agent.programs(os))
        .copied()
        .collect();
    let names = names.join(" ");
    let mut beside = Vec::new();
    for agent in hooks::AGENTS {
        for path in agent.programs_in_folder(os) {
            let name = agent.programs(os)[0].to_owned();
            beside.extend([name, hooks::folder(agent, machine), (*path).to_owned()]);
        }
    }
    let folders = beside.join("\n");
    let beside: Vec<&str> = beside.iter().map(String::as_str).collect();
    let (argv, folders) = match os {
        Os::Windows => (
            [&POWERSHELL[..], &[LOOK_ON_WINDOWS]].concat(),
            folders.as_str(),
        ),
        _ => ([&["/bin/sh", "-c", LOOK, "sh"][..], &beside].concat(), ""),
    };
    let ended = place.run(&Run {
        argv: &argv,
        env: &[
            ("APOLLO_NAMES", names.as_str()),
            ("APOLLO_FOLDERS", folders),
        ],
        limit: LIMIT,
        ..Run::default()
    })?;
    if !ended.succeeded() {
        return Err(io::Error::other(ended.failure("the look for agents")));
    }
    Ok(ended
        .text()
        .lines()
        .map(|name| name.trim().to_owned())
        .collect())
}

/// What a program answers. `None`: it can't be asked, or it failed.
pub(super) fn ask(place: &Place, argv: &[&str]) -> Option<String> {
    if let Place::Here(_) = place {
        let asked = crate::noninteractive_process::command(argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .start_and_read();
        let output = asked.ok().filter(|output| output.status.success())?;
        return Some(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let ended = place.run(&Run {
        argv,
        limit: LIMIT,
        ..Run::default()
    });
    Some(ended.ok().filter(|ended| ended.succeeded())?.text())
}

fn command_available(command: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    let ends: &[&str] = if cfg!(windows) && !command.contains('.') {
        &["", ".exe", ".cmd", ".bat", ".ps1"]
    } else {
        &[""]
    };
    std::env::split_paths(&paths).any(|folder| {
        ends.iter()
            .any(|end| is_program(&folder.join(format!("{command}{end}"))))
    })
}

pub(super) fn is_program(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    let may_run = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let may_run = true;
    metadata.is_file() && may_run
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_program_in_the_folder_of_an_agent_is_found() {
        let folder = std::env::temp_dir().join(format!("apollo-beside-{}", std::process::id()));
        let path = Agent::Codex.programs_in_folder(Os::Linux)[0];
        assert!(!has_program(&folder, path), "there is no folder");
        let file = folder.join(path.replace('*', "1.2.3"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::create_dir_all(folder.join("packages/standalone/releases/empty")).unwrap();
        fs::write(&file, "").unwrap();
        assert!(!has_program(&folder, path), "nobody can start it");
        super::super::make_executable(&file).unwrap();
        assert!(has_program(&folder, path));
        fs::remove_dir_all(&folder).unwrap();
    }
}
