//! Plugins when several processes run on one core. The script of `apollo_hooks` runs the hooks for all
//! of them. This tells it which hooks there are, and what this process did.

use std::time::{Duration, Instant};

use apollo_hooks::{Event, Table};
use serde_json::{json, Value};

use super::App;
use crate::api::schema::EventEnvelope;
use crate::engine::Role;
use crate::plugin_hooks::Plugins;

/// How often a process that goes on looks whether the script has the hooks of the plugins as they
/// are. A person can change a manifest, and another session can change the plugins.
const LOOK_EVERY: Duration = Duration::from_secs(60);

/// What this process has to do with the hooks of plugins.
pub(super) struct PluginHooks {
    look_at: Instant,
    /// The plugins of another machine did not change since they were read.
    known: bool,
    /// What the script had when this process last looked.
    table: Option<Table>,
    /// Changes of the layout that are not written, though core still has their hooks.
    forget: Vec<String>,
}

impl PluginHooks {
    pub(super) fn new() -> Self {
        Self {
            look_at: Instant::now() + LOOK_EVERY,
            known: false,
            table: None,
            forget: Vec::new(),
        }
    }
}

impl App {
    /// This process joined a core.
    pub(super) fn start_plugins(&mut self) {
        if let Some(core) = self.core() {
            self.plugin_runs = crate::plugin_runs::Runs::of(&core);
        }
        // A pane can still run from files of a plugin that was updated since.
        let folders: Vec<_> = self
            .state
            .terminals
            .values()
            .map(|terminal| terminal.cwd.clone())
            .collect();
        self.plugin_installation_cleanup_allowed &= crate::plugin_installations::retain_startup(
            &mut self.plugin_installation_leases,
            &folders,
        );
        self.set_plugin_hooks();
        if crate::engine::role() != Some(Role::Command) {
            self.clean_up_plugin_files();
        }
    }

    pub(super) fn knows_plugins(&mut self, known: bool) {
        if let Some(on) = &mut self.on_core {
            on.hooks.known = known;
        }
    }

    /// Whether the plugins are as they were read. A person can change files here at any time.
    pub(super) fn plugins_are_known(&self) -> bool {
        let on = self.on_core.as_ref();
        on.is_some_and(|on| on.hooks.known) && crate::core::machines::elsewhere().is_some()
    }

    /// The installed plugins changed: this keeps the files of the new ones. Whoever changed them
    /// told the script.
    pub(super) fn hear_plugins(&mut self) {
        self.knows_plugins(false);
        let _ = self.refresh_installed_plugins();
    }

    /// Makes the script run the hooks of the plugins that this process knows, if it doesn't yet.
    pub(super) fn set_plugin_hooks(&mut self) {
        if !self.policy.persist_plugin_registry || self.know_installed_plugins().is_err() {
            return;
        }
        let Some(core) = self.core() else { return };
        let plugins = Plugins::of(&core);
        let table = plugins.table(self.state.installed_plugins.values());
        let terminal = core.call("terminal.get", json!({"terminal": apollo_hooks::NAME}));
        let terminal = match terminal {
            Ok(record) => record,
            Err(error) if error.kind == "not_found" => Value::Null,
            // It is asked again later.
            Err(_) => return,
        };
        // Without hooks this process notes that the session began. Else hooks that come later take that
        // moment for the beginning.
        let is_set = plugins.hooks().is_set(&terminal, &table)
            && (!table.is_empty() || plugins.hooks().is_begun().unwrap_or(true));
        let set = if is_set { Ok(()) } else { plugins.set() };
        let Some(on) = &mut self.on_core else { return };
        match set {
            Ok(()) => {
                crate::logging::works("hooks of plugins");
                on.hooks.table = Some(table);
            }
            Err(error) => crate::logging::failing!(
                "hooks of plugins",
                "the hooks of plugins do not run: {}",
                crate::plugin_hooks::known(&error)
            ),
        }
    }

    /// Notes for the script what this process did, and gives the ids of what some hook is for.
    /// `layout` is the version that the layout gets with it.
    pub(super) fn note_for_hooks(
        &mut self,
        events: &[EventEnvelope],
        layout: Option<u64>,
    ) -> Vec<String> {
        let told_by_client = |event: &&EventEnvelope| {
            apollo_hooks::NAMES.contains(&(event.event.dot_name(), apollo_hooks::Teller::Client))
        };
        let events: Vec<_> = events.iter().filter(told_by_client).collect();
        let (Some(core), Some(me)) = (self.core(), self.my_name()) else {
            return Vec::new();
        };
        if events.is_empty() {
            return Vec::new();
        }
        self.keep_plugin_hooks(&core);
        let events: Vec<_> = events
            .into_iter()
            .map(|event| Event {
                event: json!(event),
                context: Some(json!(
                    self.plugin_context_for_event(event, event.event.dot_name())
                )),
            })
            .collect();
        let noted = Plugins::of(&core).hooks().note(&me, &events, layout);
        noted.unwrap_or_else(|error| {
            tracing::error!(
                "hooks of plugins do not hear what happened: {}",
                crate::plugin_hooks::known(&error)
            );
            Vec::new()
        })
    }

    /// The manifest of a plugin here can have changed since the script got its hooks.
    fn keep_plugin_hooks(&mut self, core: &std::sync::Arc<crate::core::Core>) {
        if self.know_installed_plugins().is_err() {
            return;
        }
        let table = Plugins::of(core).table(self.state.installed_plugins.values());
        let on = self.on_core.as_ref();
        if on.is_some_and(|on| on.hooks.table.as_ref() != Some(&table)) {
            self.set_plugin_hooks();
        }
    }

    /// What became of a change of the layout with these events. The hooks run now, or never.
    pub(super) fn settle_hooks(&mut self, ids: &[String], happened: bool) {
        let Some(core) = self.core().filter(|_| !ids.is_empty()) else {
            return;
        };
        let plugins = Plugins::of(&core);
        if happened {
            // Without this the script finds it out from the layout, a little later.
            if let Err(error) = plugins.hooks().happened(ids) {
                tracing::debug!(
                    "hooks of plugins run a little later: {}",
                    crate::plugin_hooks::known(&error)
                );
            }
        } else if plugins.hooks().forget(ids).is_err() {
            if let Some(on) = &mut self.on_core {
                on.hooks.forget.extend_from_slice(ids);
            }
        }
    }

    /// Lets hooks hear how the agent of a pane is shown, which `about` has. Every process finds that
    /// out, and the first one tells it. `event` is what they hear when nothing else changed.
    pub(super) fn show_hooks(
        &mut self,
        workspace: usize,
        pane: crate::layout::PaneId,
        event: Option<EventEnvelope>,
        about: &EventEnvelope,
    ) {
        let terminal = self.state.terminal_id_for_pane(workspace, pane);
        let (Some(core), Some(me), Some(terminal)) = (self.core(), self.my_name(), terminal) else {
            return;
        };
        let mut shown = json!(about.data);
        if let Some(shown) = shown.as_object_mut() {
            shown.retain(|name, _| matches!(name.as_str(), "title" | "display_agent" | "state_labels"));
        }
        let event = event.map(|event| Event {
            context: Some(json!(
                self.plugin_context_for_event(&event, event.event.dot_name())
            )),
            event: json!(event),
        });
        if let Err(error) = Plugins::of(&core).hooks().show(&me, terminal.as_str(), shown, event) {
            tracing::debug!(
                "hooks of plugins do not hear how an agent is shown: {}",
                crate::plugin_hooks::known(&error)
            );
        }
    }

    /// From time to time, in a process that goes on.
    pub(super) fn look_after_hooks(&mut self) {
        let now = Instant::now();
        match &mut self.on_core {
            Some(on) if now >= on.hooks.look_at => on.hooks.look_at = now + LOOK_EVERY,
            _ => return,
        }
        if crate::engine::role() != Some(Role::Helper) {
            return;
        }
        let forget = self.on_core.as_mut().map(|on| std::mem::take(&mut on.hooks.forget));
        self.settle_hooks(&forget.unwrap_or_default(), false);
        // Only the file has what another session on that machine changed.
        if crate::core::machines::elsewhere().is_some() {
            if crate::persist::plugin_registry::try_load_anew().is_err() {
                return;
            }
            self.knows_plugins(false);
        }
        self.set_plugin_hooks();
    }
}
