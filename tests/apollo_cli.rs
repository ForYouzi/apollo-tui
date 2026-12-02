#![cfg(feature = "apollo")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh temp root so neither bin can see the user's live herdr config or state.
fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("apollo-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create temp root");
    root
}

fn run(bin: &str, root: &Path, args: &[&str]) -> Output {
    let output = Command::new(bin)
        .args(args)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env_remove("HERDR_CONFIG_PATH")
        .env_remove("HERDR_ENV")
        .output()
        .expect("run cli");
    assert!(output.status.success(), "{bin} {args:?}: {output:?}");
    output
}

#[test]
fn apollo_version_names_herdr_base_and_commit() {
    let root = temp_root("version");
    let output = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--version"]);
    let stdout = String::from_utf8(output.stdout).expect("utf-8 version");
    let pattern =
        regex::Regex::new(r"^apollo 0\.1\.0 \(herdr 0\.9\.5 [0-9a-f]{7,12}\)\n$").unwrap();
    assert!(pattern.is_match(&stdout), "{stdout:?}");
    let _ = std::fs::remove_dir_all(root);
}

/// Help stays herdr (R14): the text never prints argv[0], so apollo's help is
/// herdr's help byte for byte. Running both bins also proves they build together.
#[test]
fn apollo_help_matches_herdr_help() {
    let root = temp_root("help");
    let herdr = run(env!("CARGO_BIN_EXE_herdr"), &root, &["--help"]);
    let apollo = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--help"]);
    assert!(!herdr.stdout.is_empty());
    assert_eq!(
        String::from_utf8(apollo.stdout).expect("utf-8 help"),
        String::from_utf8(herdr.stdout).expect("utf-8 help")
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Cargo features apply to the whole package, so the herdr bin built next to
/// apollo (`--features apollo --bins`) must still print the stock version.
#[test]
fn herdr_bin_in_the_apollo_build_stays_stock() {
    let root = temp_root("herdr-version");
    let output = run(env!("CARGO_BIN_EXE_herdr"), &root, &["--version"]);
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8 version"),
        format!("herdr {}\n", env!("CARGO_PKG_VERSION"))
    );
    let _ = std::fs::remove_dir_all(root);
}
