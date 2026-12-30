use crate::api::schema::{InstalledPluginInfo, PluginCommandLogInfo, PluginInvocationContext};
use crate::app::App;
use crate::plugin_hooks::TERMINAL_VARIABLE;
use crate::plugin_runs::Command;

impl App {
    pub(super) fn start_plugin_command(
        &mut self,
        plugin: &InstalledPluginInfo,
        action_id: Option<String>,
        event: Option<String>,
        command: Vec<String>,
        context: &PluginInvocationContext,
        event_json: Option<String>,
    ) -> Result<PluginCommandLogInfo, (&'static str, String)> {
        if command.is_empty() {
            return Err((
                "invalid_plugin_command",
                "command must not be empty".to_string(),
            ));
        }
        let context_json = serde_json::to_string(context)
            .map_err(|err| ("invalid_plugin_context", err.to_string()))?;
        // The script sets the rest, and makes the folders. One can come from an older version.
        if crate::plugin_there::there().is_none() {
            super::env::ensure_plugin_user_dirs(plugin)
                .map_err(|err| ("plugin_user_dir_create_failed", err.to_string()))?;
        }
        let mut env = vec![("APOLLO_PLUGIN_CONTEXT_JSON".to_string(), context_json)];
        #[cfg(test)]
        env.extend(self.on_core.is_none().then(|| super::env::plugin_env(plugin)).into_iter().flatten());
        let terminal = context
            .focused_pane_id
            .as_deref()
            .and_then(|pane_id| self.parse_pane_id(pane_id))
            .and_then(|(ws_idx, pane_id)| self.state.terminal_id_for_pane(ws_idx, pane_id));
        let more = [
            ("APOLLO_PLUGIN_ACTION_ID", &action_id),
            ("APOLLO_PLUGIN_EVENT", &event),
            ("APOLLO_PLUGIN_EVENT_JSON", &event_json),
            ("APOLLO_WORKSPACE_ID", &context.workspace_id),
            ("APOLLO_TAB_ID", &context.tab_id),
            ("APOLLO_PANE_ID", &context.focused_pane_id),
            ("APOLLO_PLUGIN_CLICKED_URL", &context.clicked_url),
            ("APOLLO_PLUGIN_LINK_HANDLER_ID", &context.link_handler_id),
            (
                TERMINAL_VARIABLE,
                &terminal.map(|terminal| terminal.to_string()),
            ),
        ];
        for (name, value) in more {
            if let Some(value) = value {
                env.push((name.to_string(), value.clone()));
            }
        }
        self.plugin_runs.start(Command {
            plugin,
            action_id,
            event,
            argv: command,
            env,
        })
    }

    /// Removes the files of plugins that nothing uses any more.
    pub(crate) fn clean_up_plugin_files(&self) {
        if self.policy.persist_plugin_registry && !self.plugin_installation_cleanup_allowed {
            tracing::debug!("files of old plugins stay: not all plugins in use are known");
        } else if self.policy.persist_plugin_registry {
            if let Err(err) = crate::plugin_installations::cleanup() {
                tracing::debug!("files of old plugins stay: {}", crate::logging::known(&err));
            }
        }
    }

    /// Starts hooks without the script, for tests that have no core.
    #[cfg(test)]
    fn start_hooks_here(
        &mut self,
        event: &str,
        context: &PluginInvocationContext,
        event_json: Option<String>,
    ) {
        if self.know_installed_plugins().is_err() {
            return;
        }
        let mut plugins: Vec<_> = self.state.installed_plugins.values().cloned().collect();
        plugins.sort_by(|left, right| left.plugin_id.cmp(&right.plugin_id));
        for plugin in plugins {
            for hook in crate::plugin_hooks::hooks_of(&plugin) {
                if hook.event == event {
                    let _ = self.start_plugin_command(
                        &plugin,
                        None,
                        Some(event.to_owned()),
                        hook.argv,
                        context,
                        event_json.clone(),
                    );
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn run_plugin_startup_hooks(&mut self) {
        let mut context = self.current_plugin_context("plugin.startup");
        context.invocation_source = Some("startup".to_string());
        self.start_hooks_here("startup", &context, None);
    }

    #[cfg(test)]
    pub(crate) fn run_plugin_event_hooks(&mut self, event: &crate::api::schema::EventEnvelope) {
        let context = self.plugin_context_for_event(event, event.event.dot_name());
        let json = serde_json::to_string(event).ok();
        self.start_hooks_here(event.event.dot_name(), &context, json);
    }
}
