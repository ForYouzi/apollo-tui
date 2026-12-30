//! `apollo import`, and the word about an old server, with the real program on a real core.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs::Permissions;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

#[path = "support/desk.rs"]
mod desk;
use desk::{world::own_folders, Desk};

/// The folder of the old server's files for a session; a test runs in the one of its world.
fn old_folder(world: &Desk, session: &str) -> PathBuf {
    let config = if cfg!(debug_assertions) {
        "c/apollo-dev"
    } else {
        "c/apollo"
    };
    world.root.join(config).join("sessions").join(session)
}

/// Saves what the old server wrote: a workspace with a split and an agent, one whose folder is
/// gone, and an agent in the background.
fn save(world: &Desk, session: &str) {
    let claude =
        |id: &str| json!({"source": "apollo:claude", "agent": "claude", "kind": "id", "value": id});
    let (one, two) = (world.folder("one"), world.folder("two"));
    let split = json!({"Split": {"direction": "Horizontal", "ratio": 0.25,
        "first": {"Pane": 3}, "second": {"Pane": 4}}});
    let saved = json!({
        "version": 3, "active": 0, "selected": 0,
        "workspaces": [{
            "id": "w2", "custom_name": "shop", "identity_cwd": one,
            "public_pane_numbers": {"3": 1, "4": 6}, "next_public_pane_number": 7,
            "public_tab_numbers": [2], "next_public_tab_number": 3,
            "tabs": [{"custom_name": "code", "layout": split, "zoomed": false, "focused": 4,
                "root_pane": 3, "panes": {
                    "3": {"cwd": one, "label": "left"},
                    "4": {"cwd": two, "agent_session": claude("front"),
                          "unmanaged_alias": {"name": "builder", "owner": "claude"}}}}]
        }, {
            "id": "w5", "identity_cwd": "/not/there",
            "tabs": [{"layout": {"Pane": 9}, "panes": {"9": {"cwd": "/not/there"}},
                      "zoomed": false}]
        }],
        "detached_agents": [{"pane_id": 12, "origin_public_pane_id": "w2:p3",
            "origin_workspace_id": "w2", "detached_at_unix_ms": 77,
            "pane": {"cwd": one, "agent_session": claude("back")}}]
    });
    let folder = old_folder(world, session);
    std::fs::create_dir_all(folder.join("session-snapshots")).unwrap();
    std::fs::write(folder.join("session.json"), saved.to_string()).unwrap();
    std::fs::write(folder.join("session-history.json"), "{}").unwrap();
    std::fs::write(folder.join("plugins.json"), "[]").unwrap();
}

/// Every old file with its text and time.
fn files(folder: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut files = BTreeMap::new();
    for name in ["session.json", "session-history.json", "plugins.json"] {
        let path = folder.join(name);
        if let Ok(bytes) = std::fs::read(&path) {
            let time = std::fs::metadata(&path).unwrap().modified().unwrap();
            files.insert(path, (bytes, time));
        }
    }
    files
}

fn import(world: &Desk, args: &[&str]) -> String {
    let output = world.run(args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Answers as an old server does, as long as the test runs.
fn old_server(world: &Desk) {
    let socket = old_folder(world, &world.session).join("apollo.sock");
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).is_err() {
                continue;
            }
            let request: Value = serde_json::from_str(&line).unwrap_or_default();
            let result = match request["method"].as_str() {
                Some("ping") => json!({"type": "pong", "version": "0.5.8", "protocol": 22}),
                Some("workspace.list") => json!({"type": "workspace_list", "workspaces": [
                    {"workspace_id": "w2", "label": "shop", "pane_count": 2},
                    {"workspace_id": "w5", "label": "there", "pane_count": 1}]}),
                Some("agent.list") => json!({"type": "agent_list", "agents": [
                    {"workspace_id": "w2", "agent": "claude", "name": "builder"}]}),
                other => panic!("the old server was asked for {other:?}"),
            };
            let answer = json!({"id": request["id"], "result": result});
            let _ = writeln!(&stream, "{answer}");
        }
    });
}

#[test]
fn a_saved_session_is_made_again_once() {
    let Some(world) = Desk::new("import") else {
        return;
    };
    save(&world, &world.session);
    let before = files(&old_folder(&world, &world.session));

    let told = import(&world, &["import", "--check"]);
    assert!(
        told.contains("what the panes show, and their history"),
        "{told}"
    );
    assert!(told.contains("the folder /not/there is gone"), "{told}");
    let would = "2 workspaces with 3 panes, 1 background agent";
    assert!(told.contains(&format!("Would make: {would}")), "{told}");
    assert_eq!(world.layout(), Value::Null);

    let told = import(&world, &["import"]);
    assert!(told.contains(&format!("Made: {would}")), "{told}");
    assert!(told.contains("w2:p6  claude --resume front"), "{told}");
    let layout = world.layout();
    let shop = &layout["workspaces"][0];
    assert_eq!((&shop["id"], &shop["name"]), (&json!("w2"), &json!("shop")));
    let tab = &shop["tabs"][0];
    assert_eq!(
        (&tab["id"], &tab["name"]),
        (&json!("w2:t2"), &json!("code"))
    );
    let split = json!({"split": "right", "ratio": 0.25,
        "first": {"pane": "w2:p1"}, "second": {"pane": "w2:p6"}});
    assert_eq!(tab["layout"], split);
    assert_eq!(tab["panes"]["w2:p1"]["label"], "left");
    assert_eq!(layout["detached"][0]["pane"], "w2:p3");
    let builder = world.terminal("w2:p6");
    let names = world.call("doc.get", json!({"name": "tui.names"}))["value"].clone();
    assert_eq!(
        names["dormant"][&builder],
        json!({"name": "builder", "kind": "claude"})
    );

    // Again: nothing is doubled, also when the import before was cut short.
    let again = import(&world, &["import"]);
    assert!(
        again.contains(&format!(
            "Everything of session {} is here already.",
            world.session
        )),
        "{again}"
    );
    world.put("tui.import", Value::Null);
    import(&world, &["import"]);
    assert_eq!(world.layout(), layout);
    assert_eq!(world.records().len(), 4);

    // The next window goes on with the conversations, in their folders.
    let window = world.window();
    world.until("both agents run", || world.starts().len() == 2);
    let mut starts = world.starts();
    starts.sort();
    let started =
        |session: &str, folder: &str| format!("--resume {session} in {}", world.folder(folder));
    assert_eq!(starts, [started("back", "one"), started("front", "two")]);
    window.wait_for("agent --resume front");
    world.json(&["workspace", "focus", "w5"]);
    window.wait_for("Saved directory is unavailable");
    assert_eq!(files(&old_folder(&world, &world.session)), before);
}

/// Another machine, which this core reaches as `box`. Its core ends with the test.
struct Box<'a>(&'a Desk);

const BOX_SESSION: &str = "acc-box";

impl<'a> Box<'a> {
    fn add(world: &'a Desk) -> Self {
        let there = Box(world);
        let folder = world.root.join("box");
        for name in ["h", "r"] {
            std::fs::create_dir_all(folder.join(name)).unwrap();
        }
        std::fs::set_permissions(folder.join("r"), Permissions::from_mode(0o700)).unwrap();
        let environment: Vec<String> = there
            .environment()
            .iter()
            .map(|(name, value)| format!("{name}='{value}'"))
            .collect();
        let via = format!("/usr/bin/env -i {} /bin/sh -c", environment.join(" "));
        let add = ["machine", "add", "--via", &via, "--name", "box"];
        world.core(&[&add[..], &["--session", BOX_SESSION]].concat());
        there
    }

    fn environment(&self) -> Vec<(&'static str, String)> {
        let folder = self.0.root.join("box");
        let path = |name: &str| folder.join(name).display().to_string();
        let mut environment = vec![
            ("HOME", path("h")),
            ("XDG_CONFIG_HOME", path("c")),
            ("XDG_STATE_HOME", path("s")),
            ("XDG_RUNTIME_DIR", path("r")),
            ("PATH", own_folders::path_with(&self.0.core)),
        ];
        environment.extend(own_folders::desktop());
        environment
    }
}

impl Drop for Box<'_> {
    fn drop(&mut self) {
        let _ = std::process::Command::new(self.0.core.join("apollo-core"))
            .env_clear()
            .envs(self.environment())
            .env("APC_SESSION", BOX_SESSION)
            .args(["server", "stop"])
            .output();
    }
}

#[test]
fn an_import_ends_no_program_that_it_did_not_make() {
    let Some(world) = Desk::new("others") else {
        return;
    };
    save(&world, &world.session);
    let _box = Box::add(&world);
    let run = |on: &[&str], label: Option<String>| {
        let program = ["--bg", "--keep", "sleep", "300"];
        let made = world.core(&[&["run"], on, &program[..]].concat());
        let terminal = made["address"].as_str().unwrap().to_owned();
        if let Some(label) = label {
            let labels = json!({"tui.import": label});
            let params = json!({"terminal": terminal, "labels": labels});
            world.call("terminal.label", params);
        }
        terminal
    };
    let of_this_session = format!("{}/w2", world.session);
    let others = [
        run(&["--on", "box"], Some(of_this_session.clone())),
        run(&[], Some(of_this_session)),
        run(&[], Some("other/w1".to_owned())),
        run(&[], None),
    ];
    assert!(others[0].starts_with("box/"), "{others:?}");
    let programs = || {
        others
            .each_ref()
            .map(|one| world.record(one)["pid"].clone())
    };
    let before = programs();
    assert!(before.iter().all(Value::is_u64), "{before:?}");

    for args in [&["import", "--check"][..], &["import"], &["import"]] {
        import(&world, args);
        assert_eq!(programs(), before, "{args:?}");
    }
    assert_eq!(world.records().len(), 4);
}

#[test]
fn a_look_at_what_an_import_would_do_writes_nothing() {
    let Some(world) = Desk::new("check") else {
        return;
    };
    save(&world, &world.session);
    let documents = || world.call("doc.list", json!({}))["docs"].clone();
    let before = documents();
    import(&world, &["import", "--check"]);
    assert_eq!(documents(), before);
}

#[test]
fn a_named_session_can_get_another_name() {
    let Some(world) = Desk::new("named") else {
        return;
    };
    save(&world, "Old_Work");
    let output = world.run(&["import"]);
    assert_eq!(output.status.code(), Some(1));
    let told = String::from_utf8(output.stderr).unwrap();
    let command = "apollo --session <new-name> import --from Old_Work";
    assert!(told.contains(command), "{told}");
    let (code, told) = world.fails(&["--session", "Old_Work", "import"]);
    assert_eq!(code, 2);
    assert!(told.contains(command), "{told}");
    assert!(told.contains("1 to 32 of a-z 0-9 - _ ."), "{told}");
    let told = import(&world, &["import", "--from", "Old_Work"]);
    assert!(told.contains("Import of session Old_Work"), "{told}");
    assert_eq!(world.records().len(), 4);
}

#[test]
fn agents_of_a_running_server_are_not_started_a_second_time() {
    let Some(world) = Desk::new("runs") else {
        return;
    };
    save(&world, &world.session);
    old_server(&world);
    let told = import(&world, &["import"]);
    assert!(
        told.contains("These agents still run in the old server."),
        "{told}"
    );
    // Only the one without a folder waits.
    let waiting = |record: &&Value| record["waiting"] == true;
    assert_eq!(world.records().iter().filter(waiting).count(), 1);
    let window = world.window();
    window.wait_for("code");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(world.starts(), Vec::<String>::new());
}

#[test]
fn a_window_says_once_what_runs_in_the_old_server() {
    let Some(world) = Desk::new("notice") else {
        return;
    };
    old_server(&world);
    let window = world.window();
    window.wait_for("Press Enter to open Apollo.");
    let screen = window.screen();
    for line in [
        "The old Apollo server 0.5.8 still runs, with 2 workspaces and 1 agent:",
        "  shop: 2 panes, claude (builder)",
        "  there: 1 pane",
        &format!("  apollo --session {} import", world.session),
    ] {
        assert!(screen.contains(line), "{line}:\n{screen}");
    }
    window.types("\r");
    window.wait_without("Press Enter");
    window.wait_for("#1");
    let second = world.window();
    second.wait_for("#1");
    assert!(!second.screen().contains("Press Enter"));
}
