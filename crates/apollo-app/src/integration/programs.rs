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

/// Writes the names that it finds. The last two are programs in the folder of their settings.
const LOOK: &str = r#"
    for name in $APOLLO_NAMES; do
        command -v "$name" >/dev/null 2>&1 && echo "$name"
    done
    for file in "$APOLLO_CODEX"/packages/standalone/releases/*/bin/codex; do
        [ -f "$file" ] && [ -x "$file" ] && echo codex
    done
    exit 0"#;
const LOOK_ON_WINDOWS: &str = r#"
    foreach ($name in $env:APOLLO_NAMES.Split(' ')) {
        if (Get-Command $name -CommandType Application, ExternalScript -ErrorAction Ignore) { $name }
    }
    $releases = $env:APOLLO_CODEX + '\packages\standalone\releases'
    foreach ($release in Get-ChildItem -LiteralPath $releases -Directory -ErrorAction Ignore) {
        if (Test-Path -LiteralPath ($release.FullName + '\bin\codex.exe') -PathType Leaf) { 'codex' }
    }
    foreach ($folder in '', '\bin', '\Scripts') {
        $file = $env:APOLLO_HERMES + $folder + '\hermes.exe'
        if (Test-Path -LiteralPath $file -PathType Leaf) { 'hermes' }
    }
    exit 0"#;

pub(super) struct Installed {
    os: Os,
    /// The commands that another machine has. Here they are looked for one by one.
    there: Option<BTreeSet<String>>,
    codex: PathBuf,
    hermes: PathBuf,
}

impl Installed {
    pub(super) fn at(place: &Place, machine: &Machine) -> io::Result<Self> {
        // The last file that a hook needs is the folder of its agent.
        let folder = |agent| hooks::needs(agent, machine).pop().unwrap_or_default();
        let (codex, hermes) = (folder(Agent::Codex), folder(Agent::Hermes));
        let there = match place {
            Place::Here(_) => None,
            Place::There { .. } => Some(look_there(place, machine.os, &codex, &hermes)?),
        };
        Ok(Self {
            os: machine.os,
            there,
            codex: codex.into(),
            hermes: hermes.into(),
        })
    }

    pub(super) fn commands_of(&self, agent: Agent) -> &'static [&'static str] {
        commands_of(agent, self.os)
    }

    pub(super) fn has(&self, agent: Agent) -> bool {
        let commands = self.commands_of(agent);
        match &self.there {
            Some(there) => commands.iter().any(|command| there.contains(*command)),
            None => {
                commands.iter().any(|command| command_available(command))
                    || self.is_beside_path(agent)
            }
        }
    }

    /// Installers that keep the program in the folder of its settings.
    fn is_beside_path(&self, agent: Agent) -> bool {
        match agent {
            Agent::Codex => {
                let name = if cfg!(windows) { "codex.exe" } else { "codex" };
                fs::read_dir(self.codex.join("packages/standalone/releases"))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|release| is_program(&release.path().join("bin").join(name)))
            }
            Agent::Hermes if cfg!(windows) => {
                ["hermes.exe", "bin/hermes.exe", "Scripts/hermes.exe"]
                    .iter()
                    .any(|name| is_program(&self.hermes.join(name)))
            }
            _ => false,
        }
    }
}

fn look_there(place: &Place, os: Os, codex: &str, hermes: &str) -> io::Result<BTreeSet<String>> {
    let names: Vec<&str> = hooks::AGENTS
        .iter()
        .flat_map(|agent| commands_of(*agent, os))
        .copied()
        .collect();
    let names = names.join(" ");
    let argv = match os {
        Os::Windows => [&POWERSHELL[..], &[LOOK_ON_WINDOWS]].concat(),
        _ => vec!["/bin/sh", "-c", LOOK],
    };
    let ended = place.run(&Run {
        argv: &argv,
        env: &[
            ("APOLLO_NAMES", names.as_str()),
            ("APOLLO_CODEX", codex),
            ("APOLLO_HERMES", hermes),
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

/// The programs that show that an agent is installed.
pub(super) fn commands_of(agent: Agent, os: Os) -> &'static [&'static str] {
    match agent {
        Agent::Pi => &["pi"],
        Agent::Omp => &["omp"],
        Agent::Claude => &["claude"],
        Agent::Codex => &["codex"],
        Agent::GithubCopilot => &["copilot"],
        Agent::Devin => &["devin"],
        Agent::Droid => &["droid"],
        Agent::Kimi => &["kimi"],
        Agent::OpenCode => &["opencode"],
        Agent::Kilo => &["kilo", "kilo-code"],
        Agent::Hermes => &["hermes"],
        Agent::Qodercli if os == Os::Windows => &["qodercli", "qoder", "qoderclicn", "qodercn"],
        Agent::Qodercli => &["qodercli"],
        Agent::Qwen => &["qwen"],
        Agent::Cursor => &["cursor-agent"],
        Agent::Mastracode => &["mastracode"],
        Agent::Antigravity => &["agy"],
        Agent::Grok => &["grok"],
        _ => &["letta"],
    }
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
