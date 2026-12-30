use super::manifest::{effective_platforms, ensure_platform_supported};
use super::plugin_manifest_available;
use crate::api::schema::{InstalledPluginInfo, PluginCommandLogInfo, PluginInvocationContext};
use crate::app::App;
use crate::plugin_runs::{Command, TERMINAL_VARIABLE};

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
        super::env::ensure_plugin_user_dirs(plugin)
            .map_err(|err| ("plugin_user_dir_create_failed", err.to_string()))?;
        let mut env = super::env::plugin_path_env(plugin);
        env.extend(crate::api::socket_env());
        env.extend([
            ("APOLLO_ENV".to_string(), "1".to_string()),
            ("APOLLO_PLUGIN_ID".to_string(), plugin.plugin_id.clone()),
            ("APOLLO_PLUGIN_CONTEXT_JSON".to_string(), context_json),
        ]);
        if let Ok(current_exe) = crate::platform::launch_executable() {
            env.push((
                "APOLLO_BIN_PATH".to_string(),
                current_exe.display().to_string(),
            ));
        }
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
            tracing::warn!("plugin cleanup skipped: some installations could not be pinned");
        } else if self.policy.persist_plugin_registry {
            if let Err(err) = crate::plugin_installations::cleanup() {
                tracing::warn!(%err, "plugin cleanup deferred");
            }
        }
    }

    pub(crate) fn run_plugin_startup_hooks(&mut self) {
        self.clean_up_plugin_files();
        let mut context = self.current_plugin_context("plugin.startup");
        context.invocation_source = Some("startup".to_string());
        let mut plugins = self
            .state
            .installed_plugins
            .values()
            .filter(|plugin| {
                plugin.enabled && plugin_manifest_available(plugin) && !plugin.startup.is_empty()
            })
            .cloned()
            .collect::<Vec<_>>();
        plugins.sort_by(|left, right| left.plugin_id.cmp(&right.plugin_id));
        for plugin in plugins {
            for startup in plugin.startup.clone() {
                if ensure_platform_supported(
                    &effective_platforms(&startup.platforms, &plugin.platforms).clone(),
                    "startup",
                )
                .is_err()
                {
                    continue;
                }
                let _ = self.start_plugin_command(
                    &plugin,
                    None,
                    Some("startup".to_string()),
                    startup.command,
                    &context,
                    None,
                );
            }
        }
    }

    /// Whether an installed plugin wants to hear about this.
    pub(crate) fn has_plugin_hooks(&mut self, event: crate::api::schema::EventKind) -> bool {
        if !crate::api::schema::PLUGIN_HOOK_EVENT_KINDS.contains(&event) {
            return false;
        }
        if let Err(err) = self.refresh_installed_plugins() {
            tracing::warn!(err = %err, "failed to refresh plugin registry before event hooks");
            return false;
        }
        self.state.installed_plugins.values().any(|plugin| {
            plugin.enabled && plugin.events.iter().any(|hook| hook.on == event.dot_name())
        })
    }

    pub(crate) fn run_plugin_event_hooks(&mut self, event: &crate::api::schema::EventEnvelope) {
        let event_name = event.event.dot_name();
        if !crate::api::schema::PLUGIN_HOOK_EVENT_KINDS.contains(&event.event) {
            return;
        }
        if let Err(err) = self.refresh_installed_plugins() {
            tracing::warn!(err = %err, "failed to refresh plugin registry before event hooks");
            return;
        }
        let plugins = self
            .state
            .installed_plugins
            .values()
            .filter(|plugin| {
                plugin.enabled
                    && plugin_manifest_available(plugin)
                    && plugin.events.iter().any(|hook| hook.on == event_name)
            })
            .cloned()
            .collect::<Vec<_>>();
        if plugins.is_empty() {
            return;
        }
        let event_json = serde_json::to_string(event).ok();
        let context = self.plugin_context_for_event(event, event_name);
        for plugin in plugins {
            for hook in plugin.events.clone() {
                if hook.on != event_name {
                    continue;
                }
                if ensure_platform_supported(
                    &effective_platforms(&hook.platforms, &plugin.platforms).clone(),
                    event_name,
                )
                .is_err()
                {
                    continue;
                }
                let _ = self.start_plugin_command(
                    &plugin,
                    None,
                    Some(event_name.to_string()),
                    hook.command.clone(),
                    &context,
                    event_json.clone(),
                );
            }
        }
    }
}
