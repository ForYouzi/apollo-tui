//! Path existence cache for host links. It never touches the filesystem: a
//! miss queues the path for the `apollo-link-stat` worker and answers
//! `Pending`, so a frame never waits on a stat.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

/// Bound of the path queue to the worker.
pub(super) const QUEUE_CAP: usize = 256;
/// Most paths remembered; the least recently used is evicted first.
pub(super) const CAPACITY: usize = 4096;
/// How long an answer is trusted before the path is checked again.
pub(super) const TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lookup {
    Exists(bool),
    Pending,
}

#[derive(Clone, Copy)]
enum State {
    Known(bool),
    InFlight,
}

struct Entry {
    state: State,
    since: Instant,
    used: u64,
}

pub(crate) struct PathCache {
    tx: SyncSender<PathBuf>,
    entries: HashMap<PathBuf, Entry>,
    /// Last-use tick to path, oldest first, for LRU eviction.
    order: BTreeMap<u64, PathBuf>,
    tick: u64,
}

impl PathCache {
    pub(crate) fn new(tx: SyncSender<PathBuf>) -> Self {
        Self {
            tx,
            entries: HashMap::new(),
            order: BTreeMap::new(),
            tick: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn lookup(&mut self, path: &Path, now: Instant) -> Lookup {
        let fresh = self.entries.get(path).and_then(|entry| {
            (now.saturating_duration_since(entry.since) < TTL).then_some(entry.state)
        });
        match fresh {
            Some(State::Known(exists)) => {
                self.touch(path);
                Lookup::Exists(exists)
            }
            Some(State::InFlight) => {
                self.touch(path);
                Lookup::Pending
            }
            None => {
                match self.tx.try_send(path.to_path_buf()) {
                    Ok(()) => self.insert(path.to_path_buf(), State::InFlight, now),
                    // Full or gone: stay plain and retry on a later frame.
                    Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
                }
                Lookup::Pending
            }
        }
    }

    /// Stores worker answers. Returns true when any answer may change what a
    /// frame links, so the caller presents once.
    pub(crate) fn absorb(&mut self, results: Vec<(PathBuf, bool)>, now: Instant) -> bool {
        let mut changed = false;
        for (path, exists) in results {
            let same = self
                .entries
                .get(&path)
                .is_some_and(|entry| matches!(entry.state, State::Known(known) if known == exists));
            changed |= !same;
            self.insert(path, State::Known(exists), now);
        }
        changed
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    fn touch(&mut self, path: &Path) {
        let tick = self.next_tick();
        if let Some(entry) = self.entries.get_mut(path) {
            if let Some(path) = self.order.remove(&entry.used) {
                self.order.insert(tick, path);
            }
            entry.used = tick;
        }
    }

    fn insert(&mut self, path: PathBuf, state: State, since: Instant) {
        let used = self.next_tick();
        if let Some(old) = self
            .entries
            .insert(path.clone(), Entry { state, since, used })
        {
            self.order.remove(&old.used);
        }
        self.order.insert(used, path);
        while self.entries.len() > CAPACITY {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{sync_channel, Receiver};

    fn cache() -> (PathCache, Receiver<PathBuf>) {
        let (tx, rx) = sync_channel(QUEUE_CAP);
        (PathCache::new(tx), rx)
    }

    #[test]
    fn miss_is_pending_and_queued_once() {
        let (mut cache, rx) = cache();
        let now = Instant::now();
        assert_eq!(
            cache.lookup(Path::new("/a/notes.txt"), now),
            Lookup::Pending
        );
        assert_eq!(
            cache.lookup(Path::new("/a/notes.txt"), now),
            Lookup::Pending
        );
        assert_eq!(rx.try_recv().unwrap(), PathBuf::from("/a/notes.txt"));
        assert!(
            rx.try_recv().is_err(),
            "an in-flight path is not queued twice"
        );
    }

    #[test]
    fn absorb_gives_exists() {
        let (mut cache, _rx) = cache();
        let now = Instant::now();
        cache.lookup(Path::new("/a/yes"), now);
        cache.absorb(
            vec![
                (PathBuf::from("/a/yes"), true),
                (PathBuf::from("/a/no"), false),
            ],
            now,
        );
        assert_eq!(cache.lookup(Path::new("/a/yes"), now), Lookup::Exists(true));
        assert_eq!(cache.lookup(Path::new("/a/no"), now), Lookup::Exists(false));
    }

    #[test]
    fn known_entry_is_pending_again_after_the_ttl() {
        let (mut cache, rx) = cache();
        let now = Instant::now();
        cache.absorb(vec![(PathBuf::from("/a/yes"), true)], now);
        let later = now + TTL - Duration::from_millis(1);
        assert_eq!(
            cache.lookup(Path::new("/a/yes"), later),
            Lookup::Exists(true)
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(
            cache.lookup(Path::new("/a/yes"), now + TTL),
            Lookup::Pending
        );
        assert_eq!(rx.try_recv().unwrap(), PathBuf::from("/a/yes"));
    }

    #[test]
    fn full_queue_returns_at_once_and_retries_later() {
        let (mut cache, rx) = cache();
        let now = Instant::now();
        for index in 0..QUEUE_CAP {
            cache.lookup(&PathBuf::from(format!("/q/{index}")), now);
        }
        // try_send never blocks: the 257th miss returns while nobody drains.
        assert_eq!(cache.lookup(Path::new("/q/overflow"), now), Lookup::Pending);
        rx.try_recv().unwrap();
        assert_eq!(cache.lookup(Path::new("/q/overflow"), now), Lookup::Pending);
        let queued: Vec<PathBuf> = rx.try_iter().collect();
        assert_eq!(queued.last(), Some(&PathBuf::from("/q/overflow")));
    }

    #[test]
    fn cache_is_bounded_and_keeps_recent_entries() {
        let (mut cache, _rx) = cache();
        let now = Instant::now();
        cache.absorb(vec![(PathBuf::from("/keep"), true)], now);
        for index in 0..CAPACITY + 10 {
            cache.absorb(vec![(PathBuf::from(format!("/e/{index}")), true)], now);
            if index % 100 == 0 {
                cache.lookup(Path::new("/keep"), now);
            }
        }
        assert!(cache.len() <= CAPACITY);
        assert_eq!(cache.lookup(Path::new("/keep"), now), Lookup::Exists(true));
    }
}
