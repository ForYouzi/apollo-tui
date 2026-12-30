//! What a person starts of a plugin, and the list of all that ran.

use std::sync::Arc;

use crate::api::schema::{InstalledPluginInfo, PluginCommandLogInfo};
use crate::core::Core;
use crate::plugin_hooks::Plugins;

/// A command to run.
pub(crate) struct Command<'a> {
    pub plugin: &'a InstalledPluginInfo,
    pub action_id: Option<String>,
    #[cfg_attr(not(test), expect(dead_code, reason = "the script runs hooks"))]
    pub event: Option<String>,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// The runs of the session of this process.
#[derive(Clone, Default)]
pub(crate) struct Runs {
    core: Option<Arc<Core>>,
    #[cfg(test)]
    alone: alone::Runs,
}

fn no_core<T>() -> Result<T, (&'static str, String)> {
    Err((
        "plugin_log_unwritable",
        "apollo-core does not answer".to_owned(),
    ))
}

impl Runs {
    pub(crate) fn of(core: &Arc<Core>) -> Self {
        Self {
            core: Some(core.clone()),
            #[cfg(test)]
            alone: alone::Runs::default(),
        }
    }

    /// As many runs that go on as there can be.
    #[cfg(test)]
    pub(crate) fn fill_for_test(&self) {
        self.alone.fill();
    }

    /// Starts a command, which goes on without this process. Gives the log that says that it runs,
    /// or why it can't.
    pub(crate) fn start(
        &self,
        command: Command<'_>,
    ) -> Result<PluginCommandLogInfo, (&'static str, String)> {
        #[cfg(test)]
        if self.core.is_none() {
            return self.alone.start(command);
        }
        let Some(core) = &self.core else {
            return no_core();
        };
        let Command {
            plugin,
            action_id,
            argv,
            env,
            ..
        } = command;
        let id = &plugin.plugin_id;
        let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
        let command = apollo_hooks::Command {
            plugin: id.clone(),
            action: action_id.clone(),
            root: plugin.plugin_root.clone(),
            config: text(crate::plugin_paths::plugin_config_dir(id)),
            state: text(crate::plugin_paths::plugin_state_dir(id)),
            bin: crate::plugin_hooks::program(),
            argv: argv.clone(),
            env: env.into_iter().collect(),
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let once = crate::engine::name(&now.unwrap_or_default().as_nanos().to_string());
        let started = Plugins::of(core).hooks().start(&once, &command);
        let started = started.map_err(|error| ("plugin_log_unwritable", error.message))?;
        if started.refused {
            return Err((
                "plugin_command_limit_reached",
                crate::plugin_hooks::too_many(),
            ));
        }
        let mut log = crate::plugin_hooks::log_of(id, action_id, None, argv);
        log.log_id = crate::plugin_hooks::log_id(started.number);
        log.started_unix_ms = started.since_ms;
        Ok(log)
    }

    /// The last runs, or those of one plugin, the oldest first.
    pub(crate) fn list(&self, plugin_id: Option<&str>, limit: usize) -> Vec<PluginCommandLogInfo> {
        #[cfg(test)]
        if self.core.is_none() {
            return self.alone.list(plugin_id, limit);
        }
        let Some(core) = &self.core else {
            return Vec::new();
        };
        match Plugins::of(core).hooks().runs(plugin_id, limit) {
            Ok(runs) => runs
                .into_iter()
                .filter_map(crate::plugin_hooks::log_from)
                .collect(),
            Err(error) => {
                tracing::error!(
                    "cannot read what plugins ran: {}",
                    crate::plugin_hooks::known(&error)
                );
                Vec::new()
            }
        }
    }
}

/// Runs commands without a core, for tests of what is around them.
#[cfg(test)]
mod alone;
