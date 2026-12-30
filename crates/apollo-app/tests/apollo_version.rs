//! Apollo reports its branded version and build commit.

use std::process::Command;

#[path = "support/own_folders.rs"]
mod own_folders;

#[test]
fn apollo_reports_a_branded_version() {
    let version = regex::escape(env!("CARGO_PKG_VERSION"));
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf-8 version");
    let pattern = regex::Regex::new(&format!(
        r"^apollo {version} \(([0-9a-f]{{7,12}}|unknown)\)\n$"
    ))
    .unwrap();
    assert!(pattern.is_match(&stdout), "{stdout:?}");
}

#[test]
fn cargo_run_defaults_to_apollo() {
    let manifest: toml::Value = toml::from_str(include_str!("../Cargo.toml")).unwrap();
    assert_eq!(
        manifest["package"]["default-run"].as_str(),
        Some("apollo"),
        "`cargo run` must pick apollo when the apollo bin is built too"
    );
}
