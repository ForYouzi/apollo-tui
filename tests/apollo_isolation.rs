use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// A fresh directory this test owns: random name, and never reused.
fn exclusive_temp_dir() -> PathBuf {
    let suffix = RandomState::new().build_hasher().finish();
    let dir = std::env::temp_dir().join(format!(
        "apollo-isolation-{}-{suffix:016x}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).expect("temp dir must not already exist");
    dir
}

fn run_apollo(args: &[&str]) -> Output {
    let base = exclusive_temp_dir();
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .args(args)
        .env("HERDR_SOCKET_PATH", base.join("missing.sock"))
        .env("XDG_CONFIG_HOME", &base)
        .env("XDG_RUNTIME_DIR", &base)
        .env_remove("HERDR_CLIENT_SOCKET_PATH")
        .env_remove("HERDR_ENV")
        .env_remove("HERDR_PANE_ID")
        .env_remove("HERDR_SESSION")
        .stdin(Stdio::null())
        .output()
        .expect("run apollo");
    let _ = std::fs::remove_dir_all(&base);
    output
}

/// Runs git in the source tree, ignoring any repo the caller's env points at.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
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

enum ExpectedCommit {
    Exact(String),
    /// Dev build with only a packed ref and no HEAD reflog (the build.rs shortcut): check the SHA shape.
    AnyShortSha,
}

fn expected_commit() -> ExpectedCommit {
    if let Some(value) = option_env!("APOLLO_BUILD_COMMIT_OVERRIDE")
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return ExpectedCommit::Exact(value.chars().take(12).collect());
    }
    let Some(sha) = git(&["rev-parse", "--short", "HEAD"]) else {
        return ExpectedCommit::Exact("unknown".to_string());
    };
    let has_head_reflog = git(&["rev-parse", "--git-path", "logs/HEAD"])
        .is_some_and(|path| Path::new(env!("CARGO_MANIFEST_DIR")).join(path).exists());
    // build.rs watches the loose branch ref, so a loose ref also gives an exact SHA.
    let has_loose_branch_ref = git(&["symbolic-ref", "-q", "HEAD"])
        .and_then(|branch_ref| git(&["rev-parse", "--git-path", &branch_ref]))
        .is_some_and(|path| Path::new(env!("CARGO_MANIFEST_DIR")).join(path).exists());
    if has_head_reflog || has_loose_branch_ref {
        ExpectedCommit::Exact(sha)
    } else {
        ExpectedCommit::AnyShortSha
    }
}

#[test]
fn version_matches_independent_git() {
    let output = run_apollo(&["--version"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let prefix = format!("apollo 0.1.0 (herdr {} ", env!("CARGO_PKG_VERSION"));
    let commit = stdout
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(")\n"))
        .unwrap_or_else(|| panic!("unexpected version line: {stdout:?}"));
    match expected_commit() {
        ExpectedCommit::Exact(expected) => assert_eq!(commit, expected, "{stdout:?}"),
        ExpectedCommit::AnyShortSha => assert!(
            commit.len() >= 4 && commit.chars().all(|c| c.is_ascii_hexdigit()),
            "{stdout:?}"
        ),
    }
}

#[test]
fn nested_help_says_apollo() {
    for (args, usage) in [
        (&["--help"][..], "Usage: apollo"),
        (&["session", "--help"][..], "Usage: apollo session"),
        (&["pane", "--help"][..], "Usage: apollo pane"),
        (&["pane", "help"][..], "Usage: apollo pane"),
        (
            &["pane", "send-text", "--help"][..],
            "Usage: apollo pane send-text",
        ),
    ] {
        let output = run_apollo(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.contains(usage), "{args:?} missing {usage:?}: {help}");
        assert!(
            !help.contains("herdr "),
            "{args:?} still names herdr commands: {help}"
        );
    }
}

#[test]
fn usage_error_says_apollo() {
    let output = run_apollo(&["pane", "run"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Usage: apollo pane run"), "{stderr}");

    let output = run_apollo(&["pane", "unknown-command"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Usage: apollo pane"), "{stderr}");
    assert!(!stderr.contains("Usage: pane"), "{stderr}");
}
