//! Picks the commit `apollo --version` reports.
//!
//! Shared by `build.rs` and `tests/build_commit.rs` through `#[path]`;
//! it is not a module of the apollo crate.

/// The build commit: a non-blank override, else `git_short_head()`, else `unknown`.
pub fn resolve(
    override_value: Option<&str>,
    git_short_head: impl FnOnce() -> Option<String>,
) -> String {
    match override_value
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => value.to_string(),
        None => git_short_head().unwrap_or_else(|| "unknown".to_string()),
    }
}
