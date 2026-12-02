#![cfg(not(feature = "apollo"))]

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
