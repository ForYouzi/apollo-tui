//! The hooks of agents. The crate `apollo-agents` knows what belongs into which file, and this does
//! it on this computer.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use apollo_agents::hooks::{self, Files, Machine, Plan, Step};
use apollo_agents::{Agent, Os};

use crate::api::schema::IntegrationTarget;

mod config_file;
mod env;

pub(crate) use apollo_agents::hooks::{Hook, HookState as IntegrationStatusKind};
#[cfg(test)]
pub(crate) use env::integration_env_lock;
pub(crate) use env::{
    apply_pane_base_env, home_dir, APOLLO_PANE_ID_ENV_VAR, APOLLO_TAB_ID_ENV_VAR,
    APOLLO_WORKSPACE_ID_ENV_VAR,
};

#[derive(Debug, Clone)]
pub(crate) struct IntegrationRecommendation {
    pub target: IntegrationTarget,
    pub label: &'static str,
    pub command: &'static str,
    pub available: bool,
    pub state: IntegrationStatusKind,
}

impl IntegrationRecommendation {
    pub(crate) fn needs_install(&self) -> bool {
        self.available && self.state != IntegrationStatusKind::Current
    }
}

/// The agent of a target of the API. Letta is none of them: only the command line has it.
fn agent_of(target: IntegrationTarget) -> Agent {
    match target {
        IntegrationTarget::Pi => Agent::Pi,
        IntegrationTarget::Omp => Agent::Omp,
        IntegrationTarget::Claude => Agent::Claude,
        IntegrationTarget::Codex => Agent::Codex,
        IntegrationTarget::Copilot => Agent::GithubCopilot,
        IntegrationTarget::Devin => Agent::Devin,
        IntegrationTarget::Droid => Agent::Droid,
        IntegrationTarget::Kimi => Agent::Kimi,
        IntegrationTarget::Opencode => Agent::OpenCode,
        IntegrationTarget::Kilo => Agent::Kilo,
        IntegrationTarget::Hermes => Agent::Hermes,
        IntegrationTarget::Qodercli => Agent::Qodercli,
        IntegrationTarget::Qwen => Agent::Qwen,
        IntegrationTarget::Cursor => Agent::Cursor,
        IntegrationTarget::Mastracode => Agent::Mastracode,
        IntegrationTarget::AntigravityCli => Agent::Antigravity,
        IntegrationTarget::Grok => Agent::Grok,
    }
}

pub(crate) fn integration_target_label(target: IntegrationTarget) -> &'static str {
    hooks::name(agent_of(target))
}

/// The agent whose hook has this name on the command line.
pub(crate) fn agent_with_hook(name: &str) -> Option<Agent> {
    let name = name.replace('_', "-");
    let mut agents = hooks::AGENTS.into_iter();
    agents.find(|agent| hooks::name(*agent) == name)
}

pub(crate) fn install_target(target: IntegrationTarget) -> io::Result<Vec<String>> {
    install(agent_of(target))
}

pub(crate) fn uninstall_target(target: IntegrationTarget) -> io::Result<Vec<String>> {
    uninstall(agent_of(target))
}

pub(crate) fn install(agent: Agent) -> io::Result<Vec<String>> {
    let warning = match hooks::needed_version(agent) {
        Some(needed) => {
            let asked = crate::noninteractive_process::command(needed.argv[0])
                .args(&needed.argv[1..])
                .output();
            let answer = asked.ok().filter(|output| output.status.success());
            let answer = answer.map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
            needed.check(answer.as_deref()).map_err(io::Error::other)?
        }
        None => None,
    };
    let plan = hooks::install(agent, &machine()?, &Disk).map_err(io::Error::other)?;
    let mut told = carry_out(plan)?;
    told.extend(warning);
    tracing::info!("installed the hooks of {}", hooks::name(agent));
    Ok(told)
}

pub(crate) fn uninstall(agent: Agent) -> io::Result<Vec<String>> {
    let plan = hooks::remove(agent, &machine()?, &Disk).map_err(io::Error::other)?;
    let told = carry_out(plan)?;
    tracing::info!("removed the hooks of {}", hooks::name(agent));
    Ok(told)
}

fn machine() -> io::Result<Machine> {
    let variable = |name: &&str| Some(((*name).to_owned(), std::env::var(name).ok()?));
    Ok(Machine {
        os: Os::HERE,
        home: home_dir()?.to_string_lossy().into_owned(),
        env: hooks::VARIABLES.iter().filter_map(variable).collect(),
    })
}

struct Disk;

impl Files for Disk {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        read(path).map_err(|error| format!("cannot read {path}: {error}"))
    }

    fn is_folder(&self, path: &str) -> Result<bool, String> {
        Ok(Path::new(path).is_dir())
    }
}

fn read(path: &str) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes what a plan says. Nothing is written when a file of the person can't be.
fn carry_out(plan: Plan) -> io::Result<Vec<String>> {
    for step in &plan.steps {
        if let Step::Change { path, before, .. } = step {
            config_file::check_config_target(Path::new(path))?;
            if read(path)? != *before {
                return Err(io::Error::other(format!(
                    "{path} was changed meanwhile; try again"
                )));
            }
        }
    }
    for step in plan.steps {
        match step {
            Step::Put {
                path,
                bytes,
                program,
            } => {
                make_folder_of(&path)?;
                fs::write(&path, bytes)?;
                if program {
                    make_executable(Path::new(&path))?;
                }
            }
            Step::Change { path, after, .. } => {
                make_folder_of(&path)?;
                config_file::write_config(Path::new(&path), after)?;
            }
            Step::Remove { path } => match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            },
            // Somebody may have put something there.
            Step::RemoveFolder { path } => drop(fs::remove_dir(path)),
        }
    }
    if plan.trouble.is_empty() {
        Ok(plan.say)
    } else {
        Err(io::Error::other(plan.trouble.join("; ")))
    }
}

fn make_folder_of(path: &str) -> io::Result<()> {
    Path::new(path).parent().map_or(Ok(()), fs::create_dir_all)
}

fn make_executable(_path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(_path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// The hook of each agent on this computer.
pub(crate) fn hook_states() -> Vec<(Agent, Hook)> {
    let Ok(machine) = machine() else {
        return Vec::new();
    };
    let state = |agent| Some((agent, hooks::check(agent, &machine, &Disk).ok()??));
    hooks::AGENTS.into_iter().filter_map(state).collect()
}

pub(crate) fn integration_recommendations() -> Vec<IntegrationRecommendation> {
    let hooks: BTreeMap<_, _> = hook_states()
        .into_iter()
        .map(|(agent, hook)| (agent.label(), hook))
        .collect();
    IntegrationTarget::ALL
        .iter()
        .filter_map(|target| {
            let agent = agent_of(*target);
            let hook = hooks.get(agent.label())?;
            let commands = commands_of(agent);
            Some(IntegrationRecommendation {
                target: *target,
                label: integration_target_label(*target),
                command: commands[0],
                available: hook.state != IntegrationStatusKind::NotInstalled
                    || commands.iter().any(|command| command_available(command))
                    || is_beside_path(agent),
                state: hook.state,
            })
        })
        .collect()
}

/// The programs that show that an agent is installed.
fn commands_of(agent: Agent) -> &'static [&'static str] {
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
        Agent::Qodercli if cfg!(windows) => &["qodercli", "qoder", "qoderclicn", "qodercn"],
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

fn is_program(path: &Path) -> bool {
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

/// Installers that keep the program in the folder of its settings.
fn is_beside_path(agent: Agent) -> bool {
    let folder = || Some(PathBuf::from(hooks::needs(agent, &machine().ok()?).pop()?));
    match agent {
        Agent::Codex => {
            let name = if cfg!(windows) { "codex.exe" } else { "codex" };
            folder()
                .and_then(|folder| fs::read_dir(folder.join("packages/standalone/releases")).ok())
                .into_iter()
                .flatten()
                .flatten()
                .any(|release| is_program(&release.path().join("bin").join(name)))
        }
        Agent::Hermes if cfg!(windows) => folder().is_some_and(|folder| {
            ["hermes.exe", "bin/hermes.exe", "Scripts/hermes.exe"]
                .iter()
                .any(|name| is_program(&folder.join(name)))
        }),
        _ => false,
    }
}

pub(crate) fn print_outdated_update_notice() -> bool {
    let commands: Vec<String> = hook_states()
        .into_iter()
        .filter(|(agent, hook)| {
            *agent != Agent::Letta && hook.state == IntegrationStatusKind::Outdated
        })
        .map(|(agent, _)| format!("apollo integration install {}", hooks::name(agent)))
        .collect();
    let commands = match commands.as_slice() {
        [] => return false,
        [command] => command.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    eprintln!("installed apollo integrations need updating; run {commands}.");
    true
}

#[cfg(test)]
mod tests;
