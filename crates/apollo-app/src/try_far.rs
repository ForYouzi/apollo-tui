//! A trial: one place of a tab on this computer shows a pane of another machine. Only tests set
//! `APOLLO_TRY_FAR_PANE`, to `<place>=<machine>=<pane there>`.

use std::sync::OnceLock;

pub(crate) struct Shown {
    /// A pane of this computer. It is left empty.
    pub(crate) place: String,
    pub(crate) machine: String,
    pub(crate) pane: String,
}

pub(crate) fn shown() -> Option<&'static Shown> {
    static SHOWN: OnceLock<Option<Shown>> = OnceLock::new();
    SHOWN
        .get_or_init(|| {
            let text = std::env::var("APOLLO_TRY_FAR_PANE").ok()?;
            let mut parts = text.split('=').map(str::to_owned);
            let shown = Shown {
                place: parts.next()?,
                machine: parts.next()?,
                pane: parts.next()?,
            };
            Some(shown)
        })
        .as_ref()
}

/// With `APOLLO_TRY_COUNT`, a folder, notes there how many bytes each engine sent this window.
pub(crate) fn count(from_here: bool, bytes: usize) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static FOLDER: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    static SUMS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
    let folder = FOLDER.get_or_init(|| std::env::var_os("APOLLO_TRY_COUNT").map(Into::into));
    if let Some(folder) = folder {
        let sum = SUMS[usize::from(from_here)].fetch_add(bytes as u64, Ordering::Relaxed);
        let name = if from_here { "sum-here" } else { "sum-there" };
        let _ = std::fs::write(folder.join(name), (sum + bytes as u64).to_string());
    }
}
