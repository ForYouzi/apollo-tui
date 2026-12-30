//! Times of the documents, in milliseconds since 1970, and times of this process.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// One moment in both. A time that comes from a document goes back as the same number.
fn anchor() -> (Instant, u64) {
    static ANCHOR: OnceLock<(Instant, u64)> = OnceLock::new();
    *ANCHOR.get_or_init(|| (Instant::now(), crate::app::current_unix_ms()))
}

pub(crate) fn instant(ms: u64) -> Instant {
    let (instant, now) = anchor();
    if ms >= now {
        instant
            .checked_add(Duration::from_millis(ms - now))
            .unwrap_or(instant)
    } else {
        // A computer that runs for a shorter time knows no earlier moment.
        instant
            .checked_sub(Duration::from_millis(now - ms))
            .unwrap_or(instant)
    }
}

pub(crate) fn ms(instant: Instant) -> u64 {
    let (at, now) = anchor();
    match instant.checked_duration_since(at) {
        Some(after) => now.saturating_add(after.as_millis() as u64),
        None => now.saturating_sub(at.duration_since(instant).as_millis() as u64),
    }
}

/// A time of this process, or several, and what a document has for them.
pub(crate) trait Times {
    type Saved;
    fn save(&self) -> Self::Saved;
    fn load(saved: Self::Saved) -> Self;
}

impl Times for Instant {
    type Saved = u64;
    fn save(&self) -> u64 {
        ms(*self)
    }
    fn load(saved: u64) -> Self {
        instant(saved)
    }
}

impl Times for Option<Instant> {
    type Saved = Option<u64>;
    fn save(&self) -> Option<u64> {
        self.map(ms)
    }
    fn load(saved: Option<u64>) -> Self {
        saved.map(instant)
    }
}

impl Times for HashMap<String, Instant> {
    type Saved = BTreeMap<String, u64>;
    fn save(&self) -> Self::Saved {
        self.iter().map(|(key, at)| (key.clone(), ms(*at))).collect()
    }
    fn load(saved: Self::Saved) -> Self {
        saved.into_iter().map(|(key, at)| (key, instant(at))).collect()
    }
}

/// For `serde(with = …)`.
pub(crate) mod serde_ms {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Times;

    pub(crate) fn serialize<T, S>(times: &T, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: Times<Saved: Serialize>,
        S: Serializer,
    {
        times.save().serialize(serializer)
    }

    pub(crate) fn deserialize<'de, T, D>(from: D) -> Result<T, D::Error>
    where
        T: Times<Saved: Deserialize<'de>>,
        D: Deserializer<'de>,
    {
        T::Saved::deserialize(from).map(T::load)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_of_a_document_goes_back_as_the_same_number() {
        let now = crate::app::current_unix_ms();
        for at in [now, now + 90_000, now.saturating_sub(5_000)] {
            assert_eq!(ms(instant(at)), at);
        }
    }
}
