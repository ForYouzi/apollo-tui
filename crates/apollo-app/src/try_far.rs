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
