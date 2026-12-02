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
    // Ignore an inherited repository selection so the stamp always names this checkout.
    let output = Command::new("git")
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .output()
        .ok()?;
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
    let mut watched = vec!["HEAD".to_string(), "logs/HEAD".to_string()];
    if let Some(branch_ref) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watched.push(branch_ref);
    }
    for file in &watched {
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
    // The herdr version exactly as build_info::version() forms it, so the
    // embedded identity names the same build `--version` prints.
    let base = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let non_empty = |key: &str| {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let herdr = match non_empty("HERDR_BUILD_CHANNEL").as_deref() {
        None | Some("stable") => base,
        Some(channel) => match non_empty("HERDR_BUILD_ID") {
            Some(id) => format!("{base}-{channel}.{id}"),
            None => format!("{base}-{channel}"),
        },
    };
    println!("cargo:rustc-env=APOLLO_IDENTITY_HERDR={herdr}");
}
