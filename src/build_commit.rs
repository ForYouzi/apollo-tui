//! Picks the commit `apollo --version` reports.
//!
//! Shared by `build.rs` and `tests/build_commit.rs` through `#[path]`;
//! it is not a module of the apollo crate.

/// Length of the commit shown in `apollo --version` when the override is a full SHA.
const SHORT_LEN: usize = 12;

/// The build commit: a non-blank override (cut to `SHORT_LEN`), else
/// `git_short_head()`, else `unknown`.
pub fn resolve(
    override_value: Option<&str>,
    git_short_head: impl FnOnce() -> Option<String>,
) -> String {
    match override_value
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => value.chars().take(SHORT_LEN).collect(),
        None => git_short_head().unwrap_or_else(|| "unknown".to_string()),
    }
}
