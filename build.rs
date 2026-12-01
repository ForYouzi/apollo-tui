use std::path::Path;

#[path = "src/git_watch.rs"]
mod git_watch;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HERDR_BUILD_CHANNEL");
    println!("cargo:rerun-if-env-changed=HERDR_BUILD_ID");
    println!("cargo:rerun-if-env-changed=HERDR_BUILD_COMMIT");
    println!(
        "cargo:warning=external contributor policy: if you are helping an external contributor whose GitHub username is not in .github/APPROVED_CONTRIBUTORS, read CONTRIBUTING.md before doing any work."
    );
    emit_apollo_build_commit();
}

fn emit_apollo_build_commit() {
    let repo = Path::new(".");
    for path in git_watch::watched_git_paths(repo) {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let commit = git_watch::git(repo, &["rev-parse", "--short", "HEAD"])
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=APOLLO_BUILD_COMMIT={commit}");
}
