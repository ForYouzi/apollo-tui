use std::path::Path;
use std::process::Command;

#[path = "src/build_commit.rs"]
mod build_commit;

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

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

// shortcut: local dev builds may show a stale short SHA after a commit with no HEAD reflog on a packed ref; release builds set APOLLO_BUILD_COMMIT_OVERRIDE; upgrade if dev builds need exact SHAs
fn emit_apollo_build_commit() {
    println!("cargo:rerun-if-env-changed=APOLLO_BUILD_COMMIT_OVERRIDE");
    // `--git-path` resolves the right files in a linked worktree too.
    for file in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&["rev-parse", "--git-path", file]) {
            if Path::new(&path).exists() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }
    let override_value = std::env::var("APOLLO_BUILD_COMMIT_OVERRIDE").ok();
    let commit = build_commit::resolve(override_value.as_deref(), || {
        git(&["rev-parse", "--short", "HEAD"])
    });
    println!("cargo:rustc-env=APOLLO_BUILD_COMMIT={commit}");
}
