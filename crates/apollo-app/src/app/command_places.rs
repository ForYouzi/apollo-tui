//! Core runs 16 commands at once, for all its clients together. The tab bars of all windows use at
//! most half of them, however long their commands take.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::core::{Core, CoreError};

/// How many commands each window runs, by `engine::mark`, and when they are over at the latest.
const DOCUMENT: &str = "tui.lease.tab-bar";
const PLACES: u64 = 8;
/// How long a command waits for its place, as short ones often start together.
const PATIENCE: Duration = Duration::from_secs(10);
const LOOK_AGAIN: Duration = Duration::from_millis(200);
const TRIES: usize = 20;

/// The commands of this window.
static MINE: Mutex<u64> = Mutex::new(0);

/// Held while a command runs.
pub(super) struct Place<'a>(&'a Core);

impl<'a> Place<'a> {
    pub(super) fn take(core: &'a Core, lasts: Duration) -> Result<Self, String> {
        let end = Instant::now() + PATIENCE;
        loop {
            match count(core, Some(lasts)) {
                Ok(true) => return Ok(Self(core)),
                Ok(false) if Instant::now() < end => std::thread::sleep(LOOK_AGAIN),
                Ok(false) => return Err("too many commands of tab bars run already".into()),
                Err(error) => return Err(error.to_string()),
            }
        }
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        // If core doesn't hear it, the next command of this window says it.
        let _ = count(self.0, None);
    }
}

/// Counts a command more, which lasts as long as this at most, or one less. `false` when there is
/// no place for one more.
fn count(core: &Core, more: Option<Duration>) -> Result<bool, CoreError> {
    let me = crate::engine::mark();
    let mut mine = MINE.lock().unwrap_or_else(PoisonError::into_inner);
    let next = if more.is_some() {
        *mine + 1
    } else {
        *mine = mine.saturating_sub(1);
        *mine
    };
    for _ in 0..TRIES {
        let mut doc = core.call("doc.get", json!({"name": DOCUMENT}))?;
        let mut windows: BTreeMap<String, (u64, u64)> =
            serde_json::from_value(doc["value"].take()).unwrap_or_default();
        let now_ms = crate::app::current_unix_ms();
        let before = windows.remove(&me);
        // Core ended the commands of a window that is gone.
        windows.retain(|window, (_, end)| *end > now_ms && crate::engine::runs(window));
        let others: u64 = windows.values().map(|(count, _)| count).sum();
        if more.is_some() && others + next > PLACES {
            return Ok(false);
        }
        if next > 0 {
            let end = more.map_or(0, |lasts| now_ms + lasts.as_millis() as u64);
            let end = before.map_or(end, |(_, last)| last.max(end));
            windows.insert(me.clone(), (next, end));
        }
        let write = json!({
            "name": DOCUMENT, "value": windows, "version": doc["version"], "ephemeral": true,
        });
        match core.call("doc.set", write) {
            Ok(_) => {
                *mine = next;
                return Ok(true);
            }
            Err(error) if error.kind == "conflict" => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}
