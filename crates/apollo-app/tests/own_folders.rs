//! Every program that a test starts has folders and a session of its own.

use std::path::Path;
use std::process::Command;

#[path = "support/own_folders.rs"]
mod own_folders;

/// `support/own_folders.rs`, or a file that has it.
const WAYS: [&str; 4] = [
    "#[path = \"support/own_folders.rs\"]\nmod own_folders;",
    "#[path = \"support/world.rs\"]\nmod world;",
    "#[path = \"support/desk.rs\"]\nmod desk;",
    "#[path = \"support/computers.rs\"]\nmod computers;",
];

#[test]
fn every_test_file_gives_its_programs_folders_of_their_own() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let read = |path: &Path| {
        let text = std::fs::read_to_string(path).unwrap();
        text.replace("\r\n", "\n")
    };
    assert!(read(&tests.join("support/world.rs"))
        .contains("\n#[path = \"own_folders.rs\"]\npub mod own_folders;"));
    assert!(
        read(&tests.join("support/desk.rs")).contains("\n#[path = \"world.rs\"]\npub mod world;")
    );
    assert!(read(&tests.join("support/computers.rs"))
        .contains("\n#[path = \"own_folders.rs\"]\npub mod own_folders;"));
    let mut without = Vec::new();
    for entry in std::fs::read_dir(&tests).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|kind| kind == "rs") {
            let text = read(&path);
            if !WAYS.iter().any(|way| text.contains(way)) {
                without.push(path);
            }
        }
    }
    assert!(
        without.is_empty(),
        "add support/own_folders.rs to {without:?}, or its programs can reach a person's core"
    );
}

#[test]
fn no_test_file_takes_the_stand_ins_of_the_desktop_away() {
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")];
    let mut around = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let ours = path.ends_with("tests/own_folders.rs")
                || path.ends_with("tests/support/own_folders.rs");
            if ours || path.extension().is_none_or(|kind| kind != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            // Who starts with nothing has to add them, or to copy an environment that has them.
            let ways = [
                "own_folders::desktop()",
                "world.environment(",
                "iter_full_env_as_str()",
            ];
            let keeps = ways.iter().any(|way| text.contains(way));
            let clears = text.contains("env_clear()") && !keeps;
            let changes = ["APOLLO_TEST_DESKTOP", "\"DISPLAY\"", "WAYLAND_DISPLAY"]
                .iter()
                .any(|name| text.contains(name))
                || text.contains("env_remove(\"SSH_CONNECTION\")");
            if clears || changes {
                around.push(path);
            }
        }
    }
    assert!(
        around.is_empty(),
        "these can reach the clipboard, sound or browser of a person: {around:?}"
    );
}

#[test]
#[cfg(unix)]
fn a_shell_in_a_test_finds_the_stand_ins_too() {
    let script = "printf copied | pbcopy; pbpaste; open page; launchctl list || echo refused";
    let output = Command::new("sh").args(["-c", script]).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "copiedrefused\n",
        "{output:?}"
    );
    let asked = own_folders::asked_of_the_desktop();
    assert_eq!(asked[0], "pbcopy  copied");
    assert_eq!(asked[2], "open page ");
    assert_eq!(asked[3], "launchctl list ");
}

#[test]
fn a_program_that_a_test_starts_finds_nothing_of_the_person_around_it() {
    let root = own_folders::root();
    let output = if cfg!(windows) {
        Command::new("cmd").args(["/d", "/c", "set"]).output()
    } else {
        Command::new("env").output()
    };
    let said = String::from_utf8_lossy(&output.unwrap().stdout).into_owned();
    let variables: Vec<_> = said
        .lines()
        .filter_map(|line| line.trim_end().split_once('='))
        .collect();
    let value = |name: &str| {
        let found = variables.iter().find(|(known, _)| *known == name);
        found.map(|(_, value)| *value)
    };
    for folder in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
    ] {
        let value = value(folder).unwrap_or_default();
        assert!(Path::new(value).starts_with(root), "{folder} is {value:?}");
    }
    assert_eq!(value("APC_SESSION"), Some(own_folders::session().as_str()));
    let known = [
        "APC_SESSION",
        "APOLLO_TEST_CORE",
        "APOLLO_TEST_DESKTOP",
        "APOLLO_TEST_PROCESS",
    ];
    for (name, value) in variables {
        let ours = ["APC_", "HC_", "APOLLO_"]
            .iter()
            .any(|start| name.starts_with(start));
        assert!(!ours || known.contains(&name), "{name}={value}");
    }
}
