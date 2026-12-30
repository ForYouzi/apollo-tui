//! Plugins when several processes run on one core: who runs which hook, and whose files stay.

use serde_json::json;

use super::App;
use crate::api::schema::EventEnvelope;
use crate::engine::Role;
use crate::shared::lease;
use crate::shared::sync::SystemClock;

/// The lease of the process that runs the hooks of plugins for all others: the helper.
pub(super) const HOOKS_LEASE: &str = "hooks";
/// Who ran the start hooks. It ends with core, so they run once for each start of core.
const STARTED: &str = "tui.lease.start-hooks";

impl App {
    /// This process joined a core.
    pub(super) fn start_plugins(&mut self) {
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
            false,
        );
        if self.is_first_on_core() {
            self.run_plugin_startup_hooks();
        } else if crate::engine::role() != Some(Role::Command) {
            self.clean_up_plugin_files();
        }
    }

    fn is_first_on_core(&self) -> bool {
        let (Some(core), Some(me)) = (self.core(), self.my_name()) else {
            return false;
        };
        core.call(
            "doc.set",
            json!({"name": STARTED, "value": {"holder": me}, "version": 0, "ephemeral": true}),
        )
        .is_ok()
    }

    /// The installed plugins changed: this keeps the files of the new ones.
    pub(super) fn hear_plugins(&mut self) {
        if let Err(error) = self.refresh_installed_plugins() {
            tracing::warn!(%error, "could not read the installed plugins again");
        }
    }

    /// The process that runs the hooks of plugins for an event of this one, if there are any.
    /// Naming one with the event is what makes a hook run once, however many hear the event.
    pub(super) fn who_runs_hooks(&mut self, event: &EventEnvelope) -> Option<String> {
        if !self.has_plugin_hooks(event.event) {
            return None;
        }
        if self.holds_hooks() {
            return self.my_name();
        }
        self.hooks_holder().or_else(|| self.my_name())
    }

    /// Whether this process runs the hooks for an event that every process finds out by itself.
    pub(super) fn runs_own_hooks(&mut self, event: &EventEnvelope) -> bool {
        self.on_core.is_none() || (self.holds_hooks() && self.has_plugin_hooks(event.event))
    }

    /// Runs the hooks for all from now on, and goes on with it.
    pub(super) fn take_hooks(&mut self) {
        let (Some(store), Some(me)) = (self.store(), self.my_name()) else {
            return;
        };
        let held = self.holds_hooks();
        let Some(on) = &mut self.on_core else { return };
        if on.hooks.keep(store.as_ref(), &SystemClock) && !held {
            let document = on.hooks.document().to_owned();
            crate::engine::at_exit(move || lease::give_back(store.as_ref(), &document, &me));
        }
    }

    /// Who has the lease for the hooks of plugins, and still runs.
    fn hooks_holder(&self) -> Option<String> {
        let mut answer = self
            .core()?
            .call("doc.get", json!({"name": lease::document(HOOKS_LEASE)}))
            .ok()?;
        let lease = answer["value"].take();
        let holder = lease["holder"].as_str()?;
        // Its number is in its name.
        let pid = holder.split('-').next()?.parse().ok()?;
        let holds = lease["expires_ms"].as_u64()? > crate::app::current_unix_ms()
            && crate::platform::process_exists(pid);
        holds.then(|| holder.to_owned())
    }

    pub(super) fn holds_hooks(&self) -> bool {
        let on = self.on_core.as_ref();
        on.is_some_and(|on| on.hooks.may_act(&SystemClock))
    }
}
