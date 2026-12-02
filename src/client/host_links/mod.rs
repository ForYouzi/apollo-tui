//! apollo host links: find plain URLs and existing file paths in pane text and
//! wrap them in OSC 8 so the host terminal (SonicTerm) can open them on click.
//! Gated by `[apollo.ui] link_detect`; unset keeps stock frames byte-identical.

mod cache;
mod scan;
mod worker;

pub(crate) use cache::{Lookup, PathCache};
