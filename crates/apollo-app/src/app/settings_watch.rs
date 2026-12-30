//! Settings that change while this process runs. The helper lives long and nobody sees it, so it
//! reads them again whenever their file changed. A window keeps its own until somebody reloads
//! them, but what it does for all others, it does as the file says now.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use serde_json::json;

use super::on_core::CONFIG_TOPIC;
use super::App;
use crate::core::machines;
use crate::engine::Role;
use crate::events::{AppEvent, CoreNews};

const LOOK_EVERY: Duration = Duration::from_secs(5);
/// The settings of another machine come over its line.
const LOOK_THERE_EVERY: Duration = Duration::from_secs(30);

pub(super) type Asks = Sender<Look>;

/// Asks for a look at the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    Now,
    /// Whatever is known of them: they could not be read, or somebody did not look.
    Anew,
    /// Whether this process does for all others what only one does.
    Leads(bool),
}

impl App {
    pub(super) fn watch_settings(&mut self) -> std::io::Result<()> {
        let is_helper = match crate::engine::role() {
            Some(Role::Helper) => true,
            Some(Role::Window) => false,
            _ => return Ok(()),
        };
        let (ask, asked) = std::sync::mpsc::channel();
        let events = self.event_tx.clone();
        crate::thread_spawn::spawn_named("apollo-settings", move || {
            follow(&asked, is_helper, |returns| {
                let news = CoreNews::Settings(returns);
                events.blocking_send(AppEvent::Core(news)).is_ok()
            });
        })?;
        if let Some(on) = &mut self.on_core {
            on.settings = Some(ask);
        }
        Ok(())
    }

    pub(super) fn look_at_settings(&self, look: Look) {
        let ask = self.on_core.as_ref().and_then(|on| on.settings.as_ref());
        if let Some(ask) = ask {
            let _ = ask.send(look);
        }
    }

    /// A window that opens has read the settings. Whoever works for all has to know them too, and
    /// not only after a while.
    pub(super) fn ask_others_about_settings(&self) {
        if let (Some(core), Some(me)) = (self.core(), self.my_name()) {
            let data = json!({"from": me, "about": "opened"});
            core.post("events.emit", json!({"topic": CONFIG_TOPIC, "data": data}));
        }
    }

    /// Another process opened a window.
    pub(crate) fn hear_of_window(&mut self) {
        self.look_at_settings(Look::Now);
        self.follow_all_conversations();
    }

    /// The file says now whether agents come back; `None` when that can't be read.
    pub(crate) fn hear_settings(&mut self, returns: Option<bool>) {
        if let Some(returns) = returns {
            self.set_resumes_agents(returns);
        }
    }
}

/// Says `changed` when the text of the settings is another one, until that finds nobody.
fn follow(asked: &Receiver<Look>, is_helper: bool, changed: impl Fn(Option<bool>) -> bool) {
    let every = match machines::elsewhere() {
        Some(_) => LOOK_THERE_EVERY,
        None => LOOK_EVERY,
    };
    let mut leads = is_helper;
    let mut known = None;
    loop {
        let heard = if leads {
            asked.recv_timeout(every)
        } else {
            asked.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match heard {
            Ok(Look::Leads(now)) => leads = is_helper || now,
            Ok(Look::Anew) => known = None,
            Ok(Look::Now) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if !leads {
            known = None;
            continue;
        }
        // While they can't be read, what is known stays.
        let Ok(text) = machines::settings_text() else {
            continue;
        };
        if known.as_ref() != Some(&text) {
            known = Some(text);
            if !changed(agents_return()) {
                return;
            }
        }
    }
}

fn agents_return() -> Option<bool> {
    let loaded = machines::with_settings(crate::config::load_live_config().ok()?);
    let is_valid = !loaded.invalid_sections.iter().any(|one| one == "session");
    is_valid.then_some(loaded.config.session.resume_agents_on_restore)
}
