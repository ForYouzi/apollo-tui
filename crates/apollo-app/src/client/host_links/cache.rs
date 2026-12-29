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

struct Entry {
    /// The last answer, kept past its TTL and served while a refresh runs.
    known: Option<bool>,
    checked: Instant,
    /// When a check was queued; a lost answer is re-queued after the TTL.
    in_flight: Option<Instant>,
    used: u64,
}

pub(crate) struct PathCache {
    tx: SyncSender<PathBuf>,
    entries: HashMap<PathBuf, Entry>,
    /// Last-use tick to path, oldest first, for LRU eviction.
    order: BTreeMap<u64, PathBuf>,
    tick: u64,
    evictions: u64,
}

impl PathCache {
    pub(crate) fn new(tx: SyncSender<PathBuf>) -> Self {
        Self {
            tx,
            entries: HashMap::new(),
            order: BTreeMap::new(),
            tick: 0,
            evictions: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn lookup(&mut self, path: &Path, now: Instant) -> Lookup {
        let mut unlimited = usize::MAX;
        self.lookup_within(path, now, &mut unlimited)
    }

    /// Answers from memory. A miss or an expired answer queues one check
    /// when `sends` allows (each queue send spends one); hits spend nothing.
    /// An expired answer is still served until the refresh lands.
    pub(crate) fn lookup_within(&mut self, path: &Path, now: Instant, sends: &mut usize) -> Lookup {
        let Some(entry) = self.entries.get(path) else {
            if self.try_queue(path, sends) {
                self.store(path.to_path_buf(), None, now, Some(now));
            }
            return Lookup::Pending;
        };
        let known = entry.known;
        let fresh = known.is_some() && now.saturating_duration_since(entry.checked) < TTL;
        let waiting = entry
            .in_flight
            .is_some_and(|since| now.saturating_duration_since(since) < TTL);
        if !fresh && !waiting && self.try_queue(path, sends) {
            if let Some(entry) = self.entries.get_mut(path) {
                entry.in_flight = Some(now);
            }
        }
        self.touch(path);
        known.map_or(Lookup::Pending, Lookup::Exists)
    }

    /// When the answer for `path` must be checked again; `None` without an answer.
    pub(super) fn answer_expires(&self, path: &Path) -> Option<Instant> {
        let entry = self.entries.get(path)?;
        entry.known.map(|_| entry.checked + TTL)
    }

    /// How many paths were forgotten so far. An answer kept outside the cache is
    /// only as good as the cache's own, so it ends when this changes.
    pub(super) fn evictions(&self) -> u64 {
        self.evictions
    }

    /// Whether `path` has an answer or a queued check.
    pub(crate) fn tracks(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
    }

    /// The answer in memory, fresh or stale, without queuing anything.
    pub(crate) fn peek(&self, path: &Path) -> Lookup {
        self.entries
            .get(path)
            .and_then(|entry| entry.known)
            .map_or(Lookup::Pending, Lookup::Exists)
    }

    /// Full or gone: stay as is and retry on a later frame.
    fn try_queue(&mut self, path: &Path, sends: &mut usize) -> bool {
        if *sends == 0 {
            return false;
        }
        match self.tx.try_send(path.to_path_buf()) {
            Ok(()) => {
                *sends -= 1;
                true
            }
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }

    /// Stores worker answers. Returns true only when an answer changed, so
    /// a TTL refresh with the same answer costs no frame.
    pub(crate) fn absorb(&mut self, results: Vec<(PathBuf, bool)>, now: Instant) -> bool {
        let mut changed = false;
        for (path, exists) in results {
            changed |= self.entries.get(&path).and_then(|entry| entry.known) != Some(exists);
            self.store(path, Some(exists), now, None);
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

    fn store(
        &mut self,
        path: PathBuf,
        known: Option<bool>,
        checked: Instant,
        in_flight: Option<Instant>,
    ) {
        let used = self.next_tick();
        let entry = Entry {
            known,
            checked,
            in_flight,
            used,
        };
        if let Some(old) = self.entries.insert(path.clone(), entry) {
            self.order.remove(&old.used);
        }
        self.order.insert(used, path);
        while self.entries.len() > CAPACITY {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            self.entries.remove(&oldest);
            self.evictions += 1;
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
    fn expired_entry_serves_the_stale_answer_while_it_refreshes() {
        let (mut cache, rx) = cache();
        let now = Instant::now();
        cache.absorb(vec![(PathBuf::from("/a/yes"), true)], now);
        let later = now + TTL - Duration::from_millis(1);
        assert_eq!(
            cache.lookup(Path::new("/a/yes"), later),
            Lookup::Exists(true)
        );
        assert!(rx.try_recv().is_err());
        let expired = now + TTL;
        assert_eq!(
            cache.lookup(Path::new("/a/yes"), expired),
            Lookup::Exists(true)
        );
        assert_eq!(rx.try_recv().unwrap(), PathBuf::from("/a/yes"));
        assert_eq!(
            cache.lookup(Path::new("/a/yes"), expired),
            Lookup::Exists(true)
        );
        assert!(rx.try_recv().is_err(), "one refresh in flight at a time");
    }

    #[test]
    fn only_a_changed_refresh_answer_reports_a_change() {
        let (mut cache, _rx) = cache();
        let now = Instant::now();
        cache.absorb(vec![(PathBuf::from("/a/yes"), true)], now);
        let expired = now + TTL;
        cache.lookup(Path::new("/a/yes"), expired);
        assert!(!cache.absorb(vec![(PathBuf::from("/a/yes"), true)], expired));
        assert_eq!(
            cache.lookup(Path::new("/a/yes"), expired),
            Lookup::Exists(true)
        );
        let again = expired + TTL;
        cache.lookup(Path::new("/a/yes"), again);
        assert!(cache.absorb(vec![(PathBuf::from("/a/yes"), false)], again));
        assert_eq!(
            cache.lookup(Path::new("/a/yes"), again),
            Lookup::Exists(false)
        );
    }

    #[test]
    fn a_full_queue_still_serves_the_stale_answer() {
        let (mut cache, rx) = cache();
        let now = Instant::now();
        cache.absorb(vec![(PathBuf::from("/a/yes"), true)], now);
        for index in 0..QUEUE_CAP {
            cache.lookup(&PathBuf::from(format!("/q/{index}")), now);
        }
        assert_eq!(
            cache.lookup(Path::new("/a/yes"), now + TTL),
            Lookup::Exists(true)
        );
        rx.try_recv().unwrap();
        cache.lookup(Path::new("/a/yes"), now + TTL);
        assert!(
            rx.try_iter().any(|path| path == Path::new("/a/yes")),
            "retried"
        );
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
