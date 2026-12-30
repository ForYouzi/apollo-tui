//! `apollo session delete` with names that core doesn't take and with one it doesn't know.
//!
//! Deleting a session that is there: `core_commands.rs`.

use std::process::{Command, Output};

#[path = "support/own_folders.rs"]
mod own_folders;

fn delete(name: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_apollo"))
        .args(["session", "delete", name, "--json"])
        .output()
        .unwrap()
}

#[test]
fn a_name_that_core_does_not_take_is_refused_and_deletes_nothing() {
    let app = if cfg!(debug_assertions) {
        "apollo-dev"
    } else {
        "apollo"
    };
    // Version 0.5.8 had sessions with such names.
    let old = own_folders::root().join("c").join(app).join("sessions/Foo");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("session.json"), b"saved session").unwrap();
    for name in ["Foo", "a/b", &"a".repeat(33)] {
        let output = delete(name);
        assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        assert!(output.stdout.is_empty(), "{name}: {output:?}");
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["code"], "session_delete_failed");
        let said = error["error"]["message"].as_str().unwrap();
        assert!(said.contains("use 1 to 32 of a-z 0-9 - _ ."), "{said}");
    }
    assert_eq!(
        std::fs::read(old.join("session.json")).unwrap(),
        b"saved session"
    );
}

#[test]
fn a_session_that_is_not_there_is_not_said_to_be_deleted() {
    let output = delete("missing");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], "session_delete_failed");
    assert_eq!(error["error"]["message"], "there is no session missing");
}
