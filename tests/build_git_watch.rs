#[path = "../src/git_watch.rs"]
mod git_watch;

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A fresh directory this test owns: random name, and never reused.
fn exclusive_temp_dir() -> PathBuf {
    let suffix = RandomState::new().build_hasher().finish();
    let dir = std::env::temp_dir().join(format!(
        "apollo-git-watch-{}-{suffix:016x}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).expect("temp dir must not already exist");
    dir
}

fn run_git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        // Keep the user's global hooks, signing and templates out of the repo.
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn packed_branch_ref_is_watched_without_reflog() {
    let repo = exclusive_temp_dir();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    run_git(&repo, &["config", "core.logAllRefUpdates", "false"]);
    run_git(&repo, &["config", "user.email", "apollo@example.invalid"]);
    run_git(&repo, &["config", "user.name", "Apollo Test"]);
    run_git(&repo, &["commit", "-q", "--allow-empty", "-m", "initial"]);
    run_git(&repo, &["pack-refs", "--all"]);

    let watched = git_watch::watched_git_paths(&repo);
    let canonical: Vec<PathBuf> = watched
        .iter()
        .map(|path| path.canonicalize().expect("watched path exists"))
        .collect();
    let git_dir = repo.join(".git").canonicalize().unwrap();
    let _ = std::fs::remove_dir_all(&repo);

    assert!(
        canonical.contains(&git_dir.join("packed-refs")),
        "packed-refs missing from {watched:?}"
    );
    assert!(canonical.contains(&git_dir.join("HEAD")), "{watched:?}");
    assert!(
        !canonical.contains(&git_dir.join("refs/heads/main")),
        "loose ref was packed away: {watched:?}"
    );
}
