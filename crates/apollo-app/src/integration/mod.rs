//! The hooks of agents. The crate `apollo-agents` knows what belongs into which file, and this does
//! it where the panes are.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use apollo_agents::hooks::{self, Files, Machine, Plan, Step};
use apollo_agents::{Agent, Os};

use crate::api::schema::IntegrationTarget;
use crate::place::{place, Found, Place, CHANGED};

mod config_file;
mod env;
mod programs;

pub(crate) use apollo_agents::hooks::{Hook, HookState as IntegrationStatusKind};
pub(crate) use config_file::{check_config_target, has_more_names, write_config};
#[cfg(test)]
pub(crate) use env::integration_env_lock;
pub(crate) use env::{
    apply_pane_base_env, home_dir, APOLLO_PANE_ID_ENV_VAR, APOLLO_TAB_ID_ENV_VAR,
    APOLLO_WORKSPACE_ID_ENV_VAR,
};

/// How often to plan when somebody else changes a file meanwhile.
const TRIES: usize = 3;

type Planner = fn(Agent, &Machine, &dyn Files) -> Result<Plan, String>;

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

/// Whether the agent is new enough for its hook. What is not clear is only a warning.
fn check_version(place: &Place, agent: Agent) -> io::Result<Option<String>> {
    let Some(needed) = hooks::needed_version(agent) else {
        return Ok(None);
    };
    let answer = programs::ask(place, needed.argv);
    needed.check(answer.as_deref()).map_err(io::Error::other)
}

pub(crate) fn install(agent: Agent) -> io::Result<Vec<String>> {
    let place = place();
    let warning = check_version(place, agent)?;
    let mut told = change(place, agent, hooks::install)?;
    told.extend(warning);
    tracing::info!("installed the hooks of {}", hooks::name(agent));
    Ok(told)
}

/// Writes the hooks of an older Apollo again on this computer, and gives their agents. The settings
/// of a person stay as they are: a hook that needs something there waits for the person.
pub(crate) fn renew_outdated() -> io::Result<Vec<Agent>> {
    let place = place();
    if !place.is_here() {
        return Ok(Vec::new());
    }
    let mut renewed = Vec::new();
    for (agent, hook) in hook_states()? {
        // One of a newer Apollo stays, and so does one that is broken in another way.
        let is_old = hook.installed.is_some_and(|version| version < hook.expected);
        if hook.state != IntegrationStatusKind::Outdated || !is_old {
            continue;
        }
        let name = hooks::name(agent);
        match renew(place, agent) {
            Ok(true) => {
                tracing::info!("renewed the hooks of {name}");
                renewed.push(agent);
            }
            Ok(false) => tracing::info!("the hooks of {name} are old and need more than our files"),
            Err(error) => tracing::info!(
                "cannot renew the hooks of {name}: {}",
                crate::logging::known(&error)
            ),
        }
    }
    Ok(renewed)
}

/// Whether it did: only when every file it takes is ours and there already.
fn renew(place: &Place, agent: Agent) -> io::Result<bool> {
    let machine = machine(place)?;
    let files = Looked::at(place, hooks::needs(agent, &machine));
    let plan = hooks::install(agent, &machine, &files).map_err(io::Error::other)?;
    let is_ours = |step: &Step| matches!(step, Step::Put { before: Some(_), .. });
    if !plan.trouble.is_empty() || !plan.steps.iter().all(is_ours) {
        return Ok(false);
    }
    check_version(place, agent)?;
    carry_out(place, plan)?;
    Ok(true)
}

pub(crate) fn uninstall(agent: Agent) -> io::Result<Vec<String>> {
    let told = change(place(), agent, hooks::remove)?;
    tracing::info!("removed the hooks of {}", hooks::name(agent));
    Ok(told)
}

fn machine(place: &Place) -> io::Result<Machine> {
    let facts = place.facts();
    let home = match place {
        Place::Here(_) => home_dir()?,
        Place::There { .. } => facts.home.clone(),
    };
    Ok(Machine {
        os: Os::read(&facts.os),
        home: home.to_string_lossy().into_owned(),
        env: place.variables(hooks::VARIABLES)?,
    })
}

/// The files that a plan can ask for, read in one trip.
struct Looked(BTreeMap<String, Result<Found, String>>);

impl Looked {
    fn at(place: &Place, paths: impl IntoIterator<Item = String>) -> Self {
        let paths: BTreeSet<String> = paths.into_iter().collect();
        let files: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let found = place.look_at(&files).into_iter();
        let found = found.map(|found| found.map_err(|error| error.to_string()));
        Self(paths.into_iter().zip(found).collect())
    }

    fn found(&self, path: &str) -> Result<&Found, String> {
        match self.0.get(path) {
            Some(Ok(found)) => Ok(found),
            Some(Err(why)) => Err(format!("cannot read {path}: {why}")),
            None => Err(format!("nobody looked at {path}")),
        }
    }
}

impl Files for Looked {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        match self.found(path)? {
            Found::File(bytes) => Ok(Some(bytes.clone())),
            Found::Nothing => Ok(None),
            Found::Folder | Found::Other => Err(format!("cannot read {path}: it is no file")),
        }
    }

    fn is_folder(&self, path: &str) -> Result<bool, String> {
        Ok(*self.found(path)? == Found::Folder)
    }
}

/// Plans and does it. When somebody else writes meanwhile, it plans again.
fn change(place: &Place, agent: Agent, planner: Planner) -> io::Result<Vec<String>> {
    let machine = machine(place)?;
    let mut tries = 0;
    loop {
        tries += 1;
        let files = Looked::at(place, hooks::needs(agent, &machine));
        let plan = planner(agent, &machine, &files).map_err(io::Error::other)?;
        match carry_out(place, plan) {
            Err(error) if error.kind() == CHANGED && tries < TRIES => {}
            done => return done,
        }
    }
}

/// Writes what a plan says, up to a file that has something else than the plan was made for. Nothing is written when one of them can't be.
fn carry_out(place: &Place, plan: Plan) -> io::Result<Vec<String>> {
    for step in &plan.steps {
        if let Step::Put { path, before, .. } | Step::Change { path, before, .. } = step {
            // A link that leads nowhere yet is checked when it is written.
            if place.is_here() || before.is_some() {
                place.may_replace(Path::new(path))?;
            }
        }
    }
    for step in plan.steps {
        match step {
            Step::Put {
                path,
                before,
                bytes,
                program,
            } => {
                let path = Path::new(&path);
                place.replace(path, before.as_deref(), &bytes)?;
                if program {
                    place.make_executable(path)?;
                }
            }
            Step::Change {
                path,
                before,
                after,
            } => place.replace(Path::new(&path), before.as_deref(), &after)?,
            Step::Remove { path, before } => place.remove_same(Path::new(&path), &before)?,
            // Somebody may have put something there.
            Step::RemoveFolder { path } => place.remove_empty_folder(Path::new(&path)),
        }
    }
    if plan.trouble.is_empty() {
        Ok(plan.say)
    } else {
        Err(io::Error::other(plan.trouble.join("; ")))
    }
}

pub(crate) fn make_executable(_path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// The hook of each agent, where the panes are.
pub(crate) fn hook_states() -> io::Result<Vec<(Agent, Hook)>> {
    let place = place();
    let machine = machine(place)?;
    let paths = hooks::AGENTS.map(|agent| hooks::needs(agent, &machine));
    let files = Looked::at(place, paths.into_iter().flatten());
    let state = |agent| Some((agent, hooks::check(agent, &machine, &files).ok()??));
    Ok(hooks::AGENTS.into_iter().filter_map(state).collect())
}

/// Takes trips when the panes are on another machine: not for the thread that draws there.
pub(crate) fn integration_recommendations() -> io::Result<Vec<IntegrationRecommendation>> {
    let hooks: BTreeMap<_, _> = hook_states()?
        .into_iter()
        .map(|(agent, hook)| (agent.label(), hook))
        .collect();
    let place = place();
    let installed = programs::Installed::at(place, machine(place)?)?;
    let recommend = |target: &IntegrationTarget| {
        let agent = agent_of(*target);
        let hook = hooks.get(agent.label())?;
        Some(IntegrationRecommendation {
            target: *target,
            label: integration_target_label(*target),
            command: installed.command_of(agent),
            available: hook.state != IntegrationStatusKind::NotInstalled || installed.has(agent),
            state: hook.state,
        })
    };
    Ok(IntegrationTarget::ALL
        .iter()
        .filter_map(recommend)
        .collect())
}

pub(crate) fn print_outdated_update_notice() -> bool {
    let commands: Vec<String> = hook_states()
        .unwrap_or_default()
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
