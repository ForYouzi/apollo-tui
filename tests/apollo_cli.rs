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

fn command(bin: &str, root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(bin);
    command
        .args(args)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env_remove("HERDR_CONFIG_PATH")
        .env_remove("HERDR_ENV");
    command
}

fn run(bin: &str, root: &Path, args: &[&str]) -> Output {
    let output = command(bin, root, args).output().expect("run cli");
    assert!(output.status.success(), "{bin} {args:?}: {output:?}");
    output
}

/// `apollo config check` against `config` written under the temp root.
fn config_check(root: &Path, config: &str) -> (Option<i32>, String) {
    let path = root.join("check.toml");
    std::fs::write(&path, config).expect("write config");
    let output = command(env!("CARGO_BIN_EXE_apollo"), root, &["config", "check"])
        .env("HERDR_CONFIG_PATH", &path)
        .output()
        .expect("run config check");
    (
        output.status.code(),
        String::from_utf8(output.stdout).expect("utf-8 check output"),
    )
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

#[test]
fn config_check_names_apollo_key_paths() {
    let root = temp_root("check-issues");
    let (code, stdout) = config_check(
        &root,
        "[apollo.ui]\nlink_detectt = \"urls\"\ntab_bar_left = [{ type = \"session\", pad = 20 }]\n",
    );
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.contains("unknown config key apollo.ui.link_detectt; ignoring key"),
        "{stdout}"
    );
    assert!(
        stdout.contains("apollo.ui.tab_bar_left[0].pad 20 is above 16; clamped to 16"),
        "{stdout}"
    );
    assert!(!stdout.contains("[apollo]"), "{stdout}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn config_check_accepts_every_apollo_key() {
    let root = temp_root("check-full");
    let (code, stdout) = config_check(&root, include_str!("fixtures/apollo_full.toml"));
    assert_eq!((code, stdout.as_str()), (Some(0), "config: ok\n"));
    let _ = std::fs::remove_dir_all(root);
}
