//! Git paths that decide the embedded build commit.
//!
//! Shared by `build.rs` and `tests/build_git_watch.rs` through `#[path]`;
//! it is not a module of the apollo crate.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Runs `git -C repo <args>` and returns trimmed stdout, or None on failure.
pub fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Existing files whose change can move HEAD's commit. A linked worktree has
/// a `.git` file, so ask git where HEAD and the refs live.
pub fn watched_git_paths(repo: &Path) -> Vec<PathBuf> {
    let Some(git_dir) = git(repo, &["rev-parse", "--git-dir"]).map(|dir| repo.join(dir)) else {
        return Vec::new();
    };
    let common_dir = git(repo, &["rev-parse", "--git-common-dir"])
        .map(|dir| repo.join(dir))
        .unwrap_or_else(|| git_dir.clone());
    let mut watched = vec![git_dir.join("HEAD"), git_dir.join("logs/HEAD")];
    if let Some(reference) = std::fs::read_to_string(git_dir.join("HEAD"))
        .ok()
        .and_then(|head| head.strip_prefix("ref: ").map(|r| r.trim().to_string()))
    {
        watched.push(common_dir.join(reference));
    }
    // `git pack-refs` or gc can move the branch ref here and drop the loose file.
    watched.push(common_dir.join("packed-refs"));
    watched.retain(|path| path.exists());
    watched
}
