//! New panes with the real program on a real core.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;

#[path = "support/desk.rs"]
mod desk;
use desk::Desk;

#[test]
fn a_program_that_fails_at_once_is_told_in_the_window() {
    let Some(world) = Desk::new("fails") else {
        return;
    };
    let window = world.window();
    window.wait_for("#1");
    let shell = world.root.join("h/broken");
    std::fs::write(&shell, "#!/bin/sh\necho no such thing\nexit 3\n").unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    world.configure(&format!(
        "onboarding = false\n[terminal]\ndefault_shell = \"{}\"\nshell_mode = \"non_login\"\n",
        shell.display()
    ));
    world.run(&["workspace", "create", "--cwd", &world.folder("one")]);
    window.wait_for("Terminal failed to start");
    window.wait_for("exit code 3: no such thing");
}

#[test]
fn a_new_pane_starts_at_home_when_the_folder_of_the_last_one_is_gone() {
    let Some(world) = Desk::new("gone") else {
        return;
    };
    let first = world.workspace("two");
    let gone = world.folder("two");
    std::fs::remove_dir(&gone).unwrap();
    let home = world.folder("");
    let split = world.json(&["pane", "split", &first, "--direction", "right"]);
    let tab = world.json(&["tab", "create"]);
    for pane in [
        &split["result"]["pane"]["pane_id"],
        &tab["result"]["root_pane"]["pane_id"],
    ] {
        let terminal = world.terminal(pane.as_str().unwrap());
        let record = world.record(&terminal);
        assert_eq!(
            record["cwd"].as_str().unwrap().trim_end_matches('/'),
            home.trim_end_matches('/'),
            "{record}"
        );
    }

    // Whoever asks for a folder gets it or nothing.
    let split = [
        "pane",
        "split",
        &first,
        "--direction",
        "down",
        "--cwd",
        &gone,
    ];
    assert!(!world.run(&split).status.success());
    assert_eq!(world.records().len(), 3);
}
