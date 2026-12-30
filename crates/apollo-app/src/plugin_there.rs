//! Plugins of another machine. They live there and their commands run there, though only
//! apollo-core is there and no Apollo: a script that this program brings along does the rest. Its
//! short jobs run with `machine.exec`, one trip each. One job, `follow`, runs in a terminal of core
//! and starts hooks while no helper of Apollo is connected.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde_json::{json, Value};

use crate::api::schema::{
    InstalledPluginInfo, PluginCommandLogInfo, PluginCommandStatus, PluginPlatform,
};
use crate::core::Core;
use crate::place::{Facts, Place};

mod runner;
pub(crate) use runner::{once, Done as Built, Manifest};
use runner::{Command, End, Folders, Hook, Machine, Names, NotStarted, Refused, Run, Runner};

/// The code of an error after which nobody knows whether a command started.
pub(crate) const UNKNOWN: &str = "plugin_start_unknown";
/// The event of hooks that run when core starts.
const STARTUP: &str = "startup";

/// The machine of this process, if it is another one.
#[derive(Clone)]
pub(crate) struct There {
    core: Arc<Core>,
    facts: Facts,
}

static FOLDERS: OnceLock<Folders> = OnceLock::new();

/// The machine whose plugins this process works with, unless it is this computer.
pub(crate) fn there() -> Option<There> {
    crate::core::machines::elsewhere()?;
    // It is known once there is a connection.
    crate::core::connect().ok()?;
    match crate::place::place() {
        Place::There { core, facts } => Some(There {
            core: core.clone(),
            facts: facts.clone(),
        }),
        Place::Here(_) => None,
    }
}

impl Machine for Arc<Core> {
    fn ask(&self, method: &str, params: Value, limit: Duration) -> Result<Value, Refused> {
        self.call_for(method, params, limit)
            .map_err(|error| Refused {
                kind: error.kind.to_string(),
                error: error.into(),
            })
    }
}

/// A command of a plugin to start.
pub(crate) struct Start<'a> {
    pub(crate) plugin: &'a InstalledPluginInfo,
    pub(crate) log: PluginCommandLogInfo,
    pub(crate) env: Vec<(String, String)>,
    /// What it is for. The same words never start it twice.
    pub(crate) once: String,
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

impl There {
    fn place(&self) -> Place {
        Place::There {
            core: self.core.clone(),
            facts: self.facts.clone(),
        }
    }

    pub(crate) fn platform(&self) -> PluginPlatform {
        match self.facts.os.as_str() {
            "macos" => PluginPlatform::Macos,
            "windows" => PluginPlatform::Windows,
            _ => PluginPlatform::Linux,
        }
    }

    fn runner(&self) -> Runner<'_, Arc<Core>> {
        Runner {
            machine: &self.core,
            windows: self.facts.is_windows(),
            names: Names {
                app: crate::config::app_dir_name(),
                hidden: (crate::shared::repair::HELPER_LABEL, "plugins"),
            },
        }
    }

    /// What the script needs of a command that begins.
    fn command<'a>(
        &self,
        plugin: &'a InstalledPluginInfo,
        log: &PluginCommandLogInfo,
        argv: &'a [String],
    ) -> io::Result<Command<'a>> {
        let id = &plugin.plugin_id;
        Ok(Command {
            id,
            plugin: crate::plugin_paths::plugin_path_component(id),
            root: &plugin.plugin_root,
            config: text(&crate::plugin_paths::plugin_config_dir(id)),
            about: serde_json::to_string(log)?,
            argv,
        })
    }

    /// The folder of Apollo's settings.
    pub(crate) fn config_dir(&self) -> PathBuf {
        let app = crate::config::app_dir_name();
        self.place().join(&self.facts.config_home, app)
    }

    /// Where things are there. Asks for it once.
    fn folders(&self) -> io::Result<&'static Folders> {
        if FOLDERS.get().is_none() {
            self.manifests(&[])?;
        }
        FOLDERS.get().ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// The folder of Apollo's state.
    pub(crate) fn state_dir(&self) -> PathBuf {
        match self.folders() {
            Ok(folders) => PathBuf::from(&folders.state),
            Err(error) => {
                tracing::debug!(
                    "the state folder is a guess: {}",
                    crate::logging::known(&error)
                );
                let app = format!(".local/state/{}", crate::config::app_dir_name());
                self.place().join(&self.facts.home, &app)
            }
        }
    }

    /// What plugins there get as `APOLLO_BIN_PATH`: it only says that Apollo isn't there.
    pub(crate) fn stand_in(&self) -> io::Result<PathBuf> {
        let name = if self.facts.is_windows() {
            "apollo.cmd"
        } else {
            "apollo"
        };
        let base = Path::new(&self.folders()?.base);
        Ok(self.place().join(base, name))
    }

    /// Reads manifests, each given by its path or its folder.
    pub(crate) fn manifests(&self, paths: &[&str]) -> io::Result<Vec<Manifest>> {
        let (folders, manifests) = self.runner().manifests(paths)?;
        let _ = FOLDERS.set(folders);
        Ok(manifests)
    }

    /// Makes folders and those above them.
    pub(crate) fn make_folders(&self, folders: &[&Path]) -> io::Result<()> {
        for folder in folders {
            self.place().make_folder(folder)?;
        }
        Ok(())
    }

    pub(crate) fn read(&self, path: &Path) -> io::Result<String> {
        self.place().read_text(path)
    }

    /// Writes a file that still is `before`; `None` is one that isn't there. Core says `conflict`
    /// when it is not.
    pub(crate) fn replace(
        &self,
        path: &Path,
        before: Option<&str>,
        content: &str,
    ) -> io::Result<()> {
        let mut write = json!({"path": text(path), "data": BASE64.encode(content)});
        match before {
            Some(before) => write["replaces"] = json!(BASE64.encode(before)),
            None => write["create"] = json!(true),
        }
        self.core.call("file.write", write)?;
        Ok(())
    }

    /// Starts a command, which goes on without this process. Gives its log.
    pub(crate) fn start(
        &self,
        start: Start<'_>,
    ) -> Result<PluginCommandLogInfo, (&'static str, String)> {
        let Start {
            plugin,
            mut log,
            env,
            once,
        } = start;
        let started = self
            .command(plugin, &log, &log.command)
            .map_err(NotStarted::Failed)
            .and_then(|command| self.runner().start(&once, &command, &env))
            .map_err(|error| match error {
                NotStarted::Failed(error) => ("plugin_log_unwritable", error.to_string()),
                NotStarted::Unknown(error) => (UNKNOWN, error.to_string()),
            })?;
        if started.refused {
            return Err(("plugin_command_limit_reached", too_many()));
        }
        log.log_id = format!("plugin-log-{}", started.number);
        log.started_unix_ms = started.since_ms;
        Ok(log)
    }

    /// The last runs, or those of one plugin, the oldest first.
    pub(crate) fn logs(
        &self,
        plugin_id: Option<&str>,
        limit: usize,
    ) -> io::Result<Vec<PluginCommandLogInfo>> {
        let plugin = plugin_id.map(crate::plugin_paths::plugin_path_component);
        let runs = self.runner().runs(plugin.as_deref(), limit)?;
        Ok(runs.into_iter().filter_map(log_from).collect())
    }

    /// Gets a repository into a new folder. Gives that and the commit.
    pub(crate) fn get(&self, url: &str, reference: &str) -> io::Result<(PathBuf, String)> {
        let plugins = text(&crate::plugin_paths::managed_plugins_dir());
        let (folder, commit) = self.runner().get(&plugins, url, reference)?;
        Ok((folder.into(), commit))
    }

    /// Moves what `get` made to where plugins stay. Gives the folder of the installation, with the
    /// repository in `checkout`.
    pub(crate) fn place_checkout(&self, plugin_id: &str, checkout: &Path) -> io::Result<PathBuf> {
        let plugins = text(&crate::plugin_paths::managed_plugins_dir());
        let name = crate::api::schema::plugin_managed_path_component(plugin_id);
        let folder = self.runner().place(&plugins, &name, &text(checkout))?;
        Ok(folder.into())
    }

    /// Nobody works at this installation any more.
    pub(crate) fn built(&self, installation: &Path) -> io::Result<()> {
        self.runner().built(&text(installation))
    }

    /// Removes what `get` or `place_checkout` made.
    pub(crate) fn remove(&self, folder: &Path) -> io::Result<()> {
        self.runner().remove(&text(folder))
    }

    pub(crate) fn build(&self, folder: &Path, command: &[String]) -> io::Result<Built> {
        self.runner().build(&text(folder), command)
    }

    /// Removes installed files that no plugin, no command and no terminal uses.
    pub(crate) fn clean(&self, plugins: &[InstalledPluginInfo]) -> io::Result<()> {
        let all = text(&crate::plugin_paths::managed_plugins_dir());
        let terminals = self.core.call("terminal.list", json!({}))?;
        let terminals = terminals["terminals"].as_array().into_iter().flatten();
        let folders = terminals.flat_map(|terminal| {
            let folders = [&terminal["cwd"], &terminal["foreground"]["cwd"]];
            folders.map(|folder| folder.as_str().unwrap_or_default())
        });
        let roots = plugins.iter().map(|plugin| plugin.plugin_root.as_str());
        let used = roots.chain(folders).filter(|folder| !folder.is_empty());
        self.runner().clean(&all, &used.collect::<Vec<_>>())
    }

    /// Lets the script run the hooks of these plugins while no helper does, or ends it when there
    /// are none.
    pub(crate) fn follow(&self, plugins: &[InstalledPluginInfo]) -> io::Result<()> {
        let table = |plugins: &[InstalledPluginInfo]| {
            self.hooks_of(plugins)
                .map(|hooks| self.runner().table(&hooks))
        };
        self.runner().follow(self.folders()?, table(plugins)?, || {
            let plugins = crate::persist::plugin_registry::try_load_anew()?;
            table(&crate::app::reload_plugin_manifests(plugins))
        })
    }

    /// The same in a process that doesn't know the plugins.
    pub(crate) fn follow_all(&self) -> io::Result<()> {
        let plugins = crate::persist::plugin_registry::try_load()?;
        self.follow(&crate::app::reload_plugin_manifests(plugins))
    }

    /// The hooks that the script runs.
    fn hooks_of<'a>(&self, plugins: &'a [InstalledPluginInfo]) -> io::Result<Vec<Hook<'a>>> {
        let mut plugins: Vec<_> = plugins.iter().filter(|plugin| plugin.enabled).collect();
        plugins.sort_by(|left, right| left.plugin_id.cmp(&right.plugin_id));
        let supported = |platforms: &Option<Vec<PluginPlatform>>| {
            platforms
                .as_ref()
                .is_none_or(|platforms| platforms.contains(&self.platform()))
        };
        let mut hooks = Vec::new();
        for plugin in &plugins {
            let wanted = plugin.startup.iter().enumerate().filter(|(_, hook)| {
                let platforms = hook.platforms.as_ref();
                supported(platforms.map_or(&plugin.platforms, |_| &hook.platforms))
            });
            hooks.extend(wanted.map(|(place, hook)| (STARTUP, *plugin, place, &hook.command)));
        }
        // The script finds out some events itself, and runs the hooks for others when the process
        // that made them died.
        let events = crate::api::schema::PLUGIN_HOOK_EVENT_KINDS;
        for event in events.iter().map(|kind| kind.dot_name()) {
            for plugin in &plugins {
                let wanted = plugin.events.iter().enumerate().filter(|(_, hook)| {
                    let platforms = if hook.platforms.is_some() {
                        &hook.platforms
                    } else {
                        &plugin.platforms
                    };
                    hook.on == event && supported(platforms)
                });
                hooks.extend(wanted.map(|(place, hook)| (event, *plugin, place, &hook.command)));
            }
        }
        let hooks = hooks.into_iter().map(|(event, plugin, place, argv)| {
            let log = log_of(&plugin.plugin_id, None, Some(event.to_owned()), argv.clone());
            Ok(Hook {
                event,
                place,
                command: self.command(plugin, &log, argv)?,
            })
        });
        hooks.collect()
    }
}

pub(crate) fn too_many() -> String {
    format!(
        "maximum concurrent plugin commands reached ({})",
        crate::plugin_runs::MAX_IN_FLIGHT
    )
}

/// The log of a command that begins.
pub(crate) fn log_of(
    plugin_id: &str,
    action_id: Option<String>,
    event: Option<String>,
    command: Vec<String>,
) -> PluginCommandLogInfo {
    PluginCommandLogInfo {
        log_id: String::new(),
        plugin_id: plugin_id.to_owned(),
        action_id,
        event,
        command,
        status: PluginCommandStatus::Running,
        started_unix_ms: 0,
        finished_unix_ms: None,
        exit_code: None,
        stdout: None,
        stderr: None,
        error: None,
    }
}

/// `None` when nobody can read what this program noted about it.
fn log_from(run: Run) -> Option<PluginCommandLogInfo> {
    let mut log: PluginCommandLogInfo = serde_json::from_str(&run.about).ok()?;
    log.log_id = format!("plugin-log-{}", run.number);
    log.started_unix_ms = run.started_ms;
    if run.end == End::Running {
        return Some(log);
    }
    log.finished_unix_ms = run.ended_ms.or(Some(run.started_ms));
    (log.stdout, log.stderr) = (Some(run.stdout), Some(run.stderr));
    (log.status, log.exit_code, log.error) = match run.end {
        End::Code(0) => (PluginCommandStatus::Succeeded, Some(0), None),
        End::Code(code) => (PluginCommandStatus::Failed, code.try_into().ok(), None),
        End::Refused => (PluginCommandStatus::Failed, None, Some(too_many())),
        End::Lost | End::Running => {
            let error = "the plugin command was interrupted".to_owned();
            (PluginCommandStatus::Failed, None, Some(error))
        }
    };
    Some(log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_becomes_the_log_of_its_command() {
        let command = vec!["x".to_owned()];
        let about = log_of("a.b", Some("go".to_owned()), None, command);
        let run = |about: &str, end| Run {
            number: 7,
            about: about.to_owned(),
            started_ms: 100_000,
            ended_ms: Some(101_000),
            end,
            stdout: "ab".to_owned(),
            stderr: String::new(),
        };
        let about = serde_json::to_string(&about).unwrap();
        let log = log_from(run(&about, End::Code(3))).unwrap();
        assert_eq!(log.log_id, "plugin-log-7");
        assert_eq!(
            (log.exit_code, log.status, log.finished_unix_ms),
            (Some(3), PluginCommandStatus::Failed, Some(101_000))
        );
        assert_eq!(log.stdout.as_deref(), Some("ab"));
        let running = log_from(run(&about, End::Running)).unwrap();
        assert_eq!(
            (running.status, running.stdout),
            (PluginCommandStatus::Running, None)
        );
        assert!(log_from(run("not JSON", End::Lost)).is_none());
    }
}
