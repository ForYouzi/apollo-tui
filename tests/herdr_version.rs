//! The herdr bin stays stock in every build, including `--features apollo`,
//! where both bins are built together.

use std::process::Command;

#[test]
fn herdr_version_is_stock() {
    let output = Command::new(env!("CARGO_BIN_EXE_herdr"))
        .arg("--version")
        .output()
        .expect("run herdr --version");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8 version"),
        format!("herdr {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn cargo_run_defaults_to_herdr() {
    let manifest: toml::Value = toml::from_str(include_str!("../Cargo.toml")).unwrap();
    assert_eq!(
        manifest["package"]["default-run"].as_str(),
        Some("herdr"),
        "`cargo run` must pick herdr when the apollo bin is built too"
    );
}
