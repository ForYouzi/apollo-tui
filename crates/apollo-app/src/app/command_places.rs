//! Core runs 16 commands at once, for all its clients together. The tab bars of all windows use at
//! most half of them, however long their commands take.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::core::{Core, CoreError};

/// How many commands each window runs, by `engine::mark`.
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
    pub(super) fn take(core: &'a Core) -> Result<Self, String> {
        let end = Instant::now() + PATIENCE;
        loop {
            match count(core, true) {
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
        let _ = count(self.0, false);
    }
}

/// Counts a command more or less. `false` when there is no place for one more.
fn count(core: &Core, more: bool) -> Result<bool, CoreError> {
    let me = crate::engine::mark();
    let mut mine = MINE.lock().unwrap_or_else(PoisonError::into_inner);
    let next = if more {
        *mine + 1
    } else {
        *mine = mine.saturating_sub(1);
        *mine
    };
    for _ in 0..TRIES {
        let mut doc = core.call("doc.get", json!({"name": DOCUMENT}))?;
        let mut windows: BTreeMap<String, u64> =
            serde_json::from_value(doc["value"].take()).unwrap_or_default();
        // Core ended the commands of a window that is gone.
        windows.retain(|window, _| *window != me && crate::engine::runs(window));
        if more && windows.values().sum::<u64>() + next > PLACES {
            return Ok(false);
        }
        if next > 0 {
            windows.insert(me.clone(), next);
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
