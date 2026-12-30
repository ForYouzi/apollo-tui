//! The layout that all apollo processes share, a document in apollo-core.
//!
//! Every process has its own `AppState`. The document is the truth: `apply`
//! brings it into the state, `capture` writes the state back, and `sync` runs
//! a change under the lease and the version check.

pub(crate) mod agents;
pub(crate) mod apply;
pub(crate) mod capture;
pub(crate) mod clock;
pub(crate) mod conversation;
pub(crate) mod events;
pub(crate) mod given_names;
pub(crate) mod layout;
pub(crate) mod lease;
pub(crate) mod metadata;
pub(crate) mod names;
pub(crate) mod records;
pub(crate) mod repair;
pub(crate) mod sync;

#[cfg(test)]
mod tests;
