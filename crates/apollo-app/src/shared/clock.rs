//! Times of the documents, in milliseconds since 1970, and times of this process.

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

/// For `serde(with = …)`.
pub(crate) mod serde_ms {
    use std::time::Instant;

    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(at: &Instant, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(super::ms(*at))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Instant, D::Error> {
        u64::deserialize(from).map(super::instant)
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
