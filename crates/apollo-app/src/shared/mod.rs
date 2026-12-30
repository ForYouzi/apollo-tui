//! The layout that all apollo processes share, a document in apollo-core.
//!
//! Every process has its own `AppState`. The document is the truth: `apply`
//! brings it into the state, `capture` writes the state back, and `sync` runs
//! a change under the lease and the version check.

pub(crate) mod apply;
pub(crate) mod capture;
pub(crate) mod conversation;
pub(crate) mod events;
pub(crate) mod layout;
pub(crate) mod names;
pub(crate) mod repair;
pub(crate) mod sync;

#[cfg(test)]
mod tests;
