//! One worktree of a repository is added or removed at a time, in all processes on a core.

use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::shared::lease::{give_back, Holder, Owner};
use crate::shared::sync::{Clock, Store};

const LOOK_EVERY_MS: u64 = 100;
const KEEP_EVERY: Duration = Duration::from_secs(1);

/// Dropping it gives the lease back.
#[derive(Debug)]
pub(crate) struct RepositoryLease {
    owner: Owner,
    stop: Option<mpsc::Sender<()>>,
    keeper: Option<JoinHandle<()>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum NotTaken {
    /// Somebody else works on the same checkout.
    InProgress,
    Failed(String),
}

fn what(repo_key: &str) -> String {
    // A path can be longer than the name of a document.
    let digest = Sha256::digest(repo_key.as_bytes());
    let short: String = digest[..12].iter().map(|byte| format!("{byte:02x}")).collect();
    format!("worktree.{short}")
}

impl RepositoryLease {
    /// Waits until nobody else has the lease, and keeps it. `me` names this operation; it starts
    /// with the process number.
    pub(super) fn take(
        store: Arc<dyn Store>,
        clock: Arc<dyn Clock>,
        repo_key: &str,
        me: &str,
        checkout: &Path,
    ) -> Result<Self, NotTaken> {
        let me = format!("{me} {}", checkout.display());
        let mut holder = Holder::new(&what(repo_key), &me);
        let document = holder.document().to_owned();
        while !(holder.keep(&*store, &*clock) && holder.may_act(&*clock)) {
            let (lease, _) = store.get(&document).map_err(NotTaken::Failed)?;
            let now = clock.now_ms();
            if lease["expires_ms"].as_u64().is_some_and(|end| end > now)
                && lease["holder"].as_str().is_some_and(|other| works_on(other, checkout))
            {
                return Err(NotTaken::InProgress);
            }
            clock.sleep_ms(LOOK_EVERY_MS);
            holder.look_again();
        }
        let (stop, stopped) = mpsc::channel();
        let (kept, name) = (store.clone(), me.clone());
        let keeper = crate::thread_spawn::spawn_named("apollo-worktree-lease", move || {
            while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(KEEP_EVERY) {
                holder.keep(&*kept, &*clock);
            }
            give_back(&*kept, holder.document(), &name);
        });
        match keeper {
            Ok(keeper) => Ok(Self {
                owner: Owner {
                    lease: document,
                    holder: me,
                    process: crate::engine::mark(),
                },
                stop: Some(stop),
                keeper: Some(keeper),
            }),
            Err(error) => {
                give_back(&*store, &document, &me);
                Err(NotTaken::Failed(error.to_string()))
            }
        }
    }
}

impl RepositoryLease {
    /// Who has this lease, for what must not outlive the work.
    pub(super) fn owner(&self) -> &Owner {
        &self.owner
    }
}

/// Whether a holder that still runs works on `checkout`.
fn works_on(holder: &str, checkout: &Path) -> bool {
    let (process, about) = holder.split_once(' ').unwrap_or_default();
    let pid = process.split('-').next().and_then(|pid| pid.parse().ok());
    Path::new(about) == checkout && pid.is_some_and(crate::platform::process_exists)
}

impl Drop for RepositoryLease {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(keeper) = self.keeper.take() {
            let _ = keeper.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use serde_json::{json, Value};

    use super::*;
    use crate::shared::sync::{Emit, SetError, SystemClock};

    #[derive(Default)]
    struct Documents(Mutex<HashMap<String, (Value, u64)>>);

    impl Store for Documents {
        fn get(&self, name: &str) -> Result<(Value, u64), String> {
            let documents = self.0.lock().unwrap();
            Ok(documents.get(name).cloned().unwrap_or((Value::Null, 0)))
        }

        fn set(&self, name: &str, value: Value, version: u64, _: &[Emit]) -> Result<u64, SetError> {
            if self.get(name).unwrap().1 != version {
                return Err(SetError::Conflict);
            }
            let next = (value, version + 1);
            self.0.lock().unwrap().insert(name.into(), next);
            Ok(version + 1)
        }
    }

    fn take(store: &Arc<Documents>, me: &str, checkout: &str) -> Result<RepositoryLease, NotTaken> {
        let me = format!("{}-{me}", std::process::id());
        RepositoryLease::take(
            store.clone(),
            Arc::new(SystemClock),
            "/a/repo/.git",
            &me,
            Path::new(checkout),
        )
    }

    #[test]
    fn the_second_waits_for_the_first_unless_it_wants_the_same_checkout() {
        let store = Arc::new(Documents::default());
        let first = take(&store, "1", "/trees/a b").unwrap();
        assert_eq!(take(&store, "2", "/trees/a b").unwrap_err(), NotTaken::InProgress);

        let waiting = {
            let store = store.clone();
            std::thread::spawn(move || take(&store, "3", "/trees/b").unwrap())
        };
        std::thread::sleep(Duration::from_millis(300));
        assert!(!waiting.is_finished());
        drop(first);
        drop(waiting.join().unwrap());
        drop(take(&store, "4", "/trees/a b").unwrap());
    }

    #[test]
    fn a_holder_that_died_is_waited_for_and_not_called_busy() {
        let store = Arc::new(Documents::default());
        let document = crate::shared::lease::document(&what("/a/repo/.git"));
        assert!(document.len() <= 128);
        let end = SystemClock.now_ms() + 400;
        let dead = json!({"holder": "999999999-1 /trees/a", "epoch": 3, "expires_ms": end});
        store.set(&document, dead, 0, &[]).unwrap();
        let lease = take(&store, "1", "/trees/a").unwrap();
        assert!(SystemClock.now_ms() >= end);
        assert_eq!(store.get(&document).unwrap().0["epoch"], 4);
        drop(lease);
        assert_eq!(store.get(&document).unwrap().0["expires_ms"], 0);
    }
}
