//! Plugins when several processes run on one core. The script of `apollo_hooks` runs the hooks for all
//! of them. This tells it which hooks there are, and what this process did.

use std::time::{Duration, Instant};

use apollo_hooks::{Event, Table};
use serde_json::json;

use super::hooks_beside::{self, Beside, Job, Late};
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
    /// What the script has, or gets now.
    table: Option<Table>,
    /// Changes of the layout that are not written, though core still has their hooks.
    forget: Vec<String>,
    /// Not in a process that answers one command: that waits for all it does.
    beside: Option<Beside>,
}

/// What hooks hear of a change that is about to be written.
#[derive(Default)]
pub(super) enum Noted {
    #[default]
    Nothing,
    /// The script has it, under these ids.
    Ids(Vec<String>),
    /// It comes after the change: no hook seems to be for it, or the script has no hooks yet.
    Late(Late),
}

/// What became of a change.
pub(super) enum Fate {
    /// The number of the message that told all others.
    Happened(u64),
    Not,
    /// It happened if the layout has this version.
    Unclear(u64),
}

impl PluginHooks {
    pub(super) fn new() -> Self {
        Self {
            look_at: Instant::now() + LOOK_EVERY,
            known: false,
            table: None,
            forget: Vec::new(),
            beside: None,
        }
    }
}

impl App {
    /// This process joined a core.
    pub(super) fn start_plugins(&mut self) {
        if let Some(core) = self.core() {
            self.plugin_runs = crate::plugin_runs::Runs::of(&core);
            if crate::engine::role() != Some(Role::Command) {
                self.work_beside(&core);
            }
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

    fn work_beside(&mut self, core: &std::sync::Arc<crate::core::Core>) {
        let events = self.event_tx.clone();
        let Some(on) = &mut self.on_core else { return };
        match Beside::start(core, &on.me, events) {
            Ok(beside) => on.hooks.beside = Some(beside),
            Err(error) => tracing::error!(
                "hooks of plugins hold up this process: {}",
                crate::logging::known(&error)
            ),
        }
    }

    fn beside(&self) -> Option<&Beside> {
        self.on_core.as_ref()?.hooks.beside.as_ref()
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

    /// Makes the script run the hooks of the plugins that this process knows, if it doesn't yet. A
    /// process that goes on does it beside its main loop.
    pub(super) fn set_plugin_hooks(&mut self) {
        if !self.policy.persist_plugin_registry || self.know_installed_plugins().is_err() {
            return;
        }
        let Some(core) = self.core() else { return };
        let script = Plugins::of(&core);
        let plugins: Vec<_> = self.state.installed_plugins.values().cloned().collect();
        let table = script.table(&plugins);
        let works = match self.beside() {
            Some(beside) => {
                beside.add(Job::Set(plugins));
                true
            }
            None => hooks_beside::set(&core, &script, &plugins).is_ok(),
        };
        if let Some(on) = &mut self.on_core {
            on.hooks.table = works.then_some(table);
        }
    }

    /// The script did not get its hooks. The next change or look tries it again.
    pub(super) fn hooks_not_set(&mut self) {
        let sets = self.beside().is_some_and(Beside::sets);
        if let Some(on) = self.on_core.as_mut().filter(|_| !sets) {
            on.hooks.table = None;
        }
    }

    /// Notes for the script what this process does, if some hook is for it. `layout` is the version
    /// that the layout gets with it. Core is not asked when it told that no hook is for it: then
    /// [`Self::settle_hooks`] makes sure that this was so.
    pub(super) fn note_for_hooks(
        &mut self,
        events: &[EventEnvelope],
        layout: Option<u64>,
    ) -> Noted {
        let told_by_client = |event: &&EventEnvelope| {
            apollo_hooks::NAMES.contains(&(event.event.dot_name(), apollo_hooks::Teller::Client))
        };
        let events: Vec<_> = events.iter().filter(told_by_client).collect();
        let (Some(core), Some(me)) = (self.core(), self.my_name()) else {
            return Noted::Nothing;
        };
        if events.is_empty() {
            return Noted::Nothing;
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
        let late = |events, seen| Noted::Late(Late { events, seen, sent: 0, unclear: None });
        if self.beside().is_some_and(Beside::sets) {
            return late(events, None);
        }
        let known = core.followed(apollo_hooks::DOCUMENT);
        if let Some((_, seen)) = known.filter(|(doc, _)| hooks_beside::nobody_wants(doc, &events)) {
            return late(events, Some(seen));
        }
        if self.beside().is_some_and(Beside::is_busy) {
            // Hooks hear in their order what happened.
            return late(events, None);
        }
        let noted = Plugins::of(&core).hooks().note(&me, &events, layout);
        noted.map_or_else(
            |error| {
                tracing::error!(
                    "hooks of plugins do not hear what happened: {}",
                    crate::plugin_hooks::known(&error)
                );
                Noted::Nothing
            },
            Noted::Ids,
        )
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
    pub(super) fn settle_hooks(&mut self, noted: Noted, fate: Fate) {
        match (noted, fate) {
            (Noted::Ids(ids), Fate::Happened(_)) => self.settle_noted(&ids, true),
            (Noted::Ids(ids), Fate::Not) => self.settle_noted(&ids, false),
            (Noted::Late(late), Fate::Happened(sent)) => self.note_late(Late { sent, ..late }),
            (Noted::Late(late), Fate::Unclear(version)) => {
                self.note_late(Late { seen: None, unclear: Some(version), ..late });
            }
            // The script looks at the layout itself for what it has.
            (Noted::Nothing, _) | (Noted::Ids(_), Fate::Unclear(_)) | (Noted::Late(_), Fate::Not) => {}
        }
    }

    fn note_late(&self, late: Late) {
        let (Some(core), Some(me)) = (self.core(), self.my_name()) else {
            return;
        };
        match self.beside() {
            Some(beside) => beside.add(Job::Note(late)),
            None => hooks_beside::note_late(&core, &me, &late, false),
        }
    }

    fn settle_noted(&mut self, ids: &[String], happened: bool) {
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
        match self.beside() {
            Some(beside) => beside.add(Job::Show(terminal.to_string(), shown, event)),
            None => {
                let script = Plugins::of(&core);
                let _ = hooks_beside::show(&script, &me, terminal.as_str(), &shown, &event);
            }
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
        self.settle_noted(&forget.unwrap_or_default(), false);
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
