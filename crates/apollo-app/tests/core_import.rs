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
use desk::Desk;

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
                    "3": {"cwd": one, "label": "left", "agent_session": claude("typed")},
                    "4": {"cwd": two, "agent_session": claude("front"),
                          "launch_argv": ["claude", "--permission-mode", "plan", "go"],
                          "unmanaged_alias": {"name": "builder", "owner": "claude"}}}}]
        }, {
            "id": "w5", "identity_cwd": "/not/there",
            "tabs": [{"layout": {"Pane": 9}, "panes": {"9": {"cwd": "/not/there"}},
                      "zoomed": false}]
        }],
        "detached_agents": [{"pane_id": 12, "origin_public_pane_id": "w2:p3",
            "origin_workspace_id": "w2", "detached_at_unix_ms": 77,
            "pane": {"cwd": one, "agent_session": claude("back"), "launch_argv": ["claude"]}}]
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

fn old_socket(world: &Desk) -> PathBuf {
    let folder = old_folder(world, &world.session);
    std::fs::create_dir_all(&folder).unwrap();
    folder.join("apollo.sock")
}

/// Answers as an old server does, as long as the test runs.
fn old_server(world: &Desk) {
    let listener = UnixListener::bind(old_socket(world)).unwrap();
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
                // What a person typed there. This process stands for the agent.
                Some("pane.process_info") if request["params"]["pane_id"] == "w2:p1" => {
                    let argv = ["claude", "--add-dir", "/a", "--verbose", "go"];
                    json!({"type": "pane_process_info", "process_info": {"pane_id": "w2:p1",
                        "foreground_processes": [
                            {"pid": std::process::id(), "name": "claude", "argv": argv}]}})
                }
                Some("pane.process_info") => Value::Null,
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
    let front = "w2:p6  claude --permission-mode plan --resume front";
    let unknown = "could have more rights than before. To go on, start them in their pane:\n  w2:p1  claude --resume typed\n";
    assert!(told.contains(front), "{told}");
    assert!(told.contains(unknown), "{told}");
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
    let names = world.call("doc.get", json!({"name": "apollo.names"}))["value"].clone();
    assert_eq!(
        names["dormant"][&builder],
        json!({"name": "builder", "kind": "claude"})
    );

    // Again: nothing is doubled.
    let again = import(&world, &["import"]);
    assert!(
        again.contains(&format!(
            "Everything of session {} is here already.",
            world.session
        )),
        "{again}"
    );
    assert_eq!(world.layout(), layout);
    assert_eq!(world.records().len(), 4);

    // The next window goes on with the conversations, in their folders.
    let of_import = |record: &Value| record["labels"]["tui.import.run"].is_string();
    assert!(world.records().iter().all(of_import));
    let window = world.window();
    world.until("both agents run", || world.starts().len() == 2);
    // The app starts what an import parked, but not what a person parks later.
    world.until("what runs is of no import any more", || {
        let records = world.records();
        records
            .iter()
            .all(|record| record["pid"].is_null() == of_import(record))
    });
    let mut starts = world.starts();
    starts.sort();
    let started =
        |session: &str, folder: &str| format!("--resume {session} in {}", world.folder(folder));
    let front = format!("--permission-mode plan {}", started("front", "two"));
    assert_eq!(starts, [front, started("back", "one")]);
    window.wait_for("agent --permission-mode plan --resume front");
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

    /// That of the test, with folders and a session of its own.
    fn environment(&self) -> Vec<(&'static str, String)> {
        let world = self.0;
        let mut environment = world.environment();
        for (name, value) in &mut environment {
            let folder = match *name {
                "HOME" => "h",
                "XDG_CONFIG_HOME" => "c",
                "XDG_STATE_HOME" => "s",
                "XDG_RUNTIME_DIR" => "r",
                "APC_SESSION" => {
                    *value = BOX_SESSION.to_owned();
                    continue;
                }
                _ => continue,
            };
            *value = world.root.join("box").join(folder).display().to_string();
        }
        environment
    }
}

impl Drop for Box<'_> {
    fn drop(&mut self) {
        let _ = std::process::Command::new(self.0.core.join("apollo-core"))
            .env_clear()
            .envs(self.environment())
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
        let told = import(&world, args);
        assert_eq!(programs(), before, "{args:?}");
        assert!(!told.contains("box/"), "{told}");
    }
    let told = import(&world, &["import"]);
    for left in &others[1..3] {
        assert!(
            told.contains(&format!("  apollo-core kill {left}\n")),
            "{told}"
        );
    }
    assert!(!told.contains(&others[3]), "{told}");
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
fn the_plugins_of_before_come_along_once() {
    let Some(world) = Desk::new("addons") else {
        return;
    };
    let plugin = PathBuf::from(world.folder("plugin"));
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(
        plugin.join("apollo-plugin.toml"),
        "id = \"example.old\"\nname = \"Old\"\nversion = \"0.1.0\"\nmin_apollo_version = \"0.2.0\"\n",
    )
    .unwrap();
    // What v0.5.8 wrote about a plugin is what is written now, in a list alone.
    let linked = world.json(&["plugin", "link", plugin.to_str().unwrap()]);
    world.json(&["plugin", "unlink", "example.old"]);
    let sessions = old_folder(&world, &world.session);
    let old = sessions.ancestors().nth(2).unwrap().join("plugins.json");
    let text = json!([linked["result"]["plugin"]]).to_string();
    std::fs::write(&old, &text).unwrap();
    let listed = || {
        let answer = world.json(&["plugin", "list", "--json"]);
        answer["result"]["plugins"].as_array().unwrap().len()
    };

    // All sessions share them, so no saved session is needed.
    let told = |args: &[&str]| String::from_utf8(world.run(args).stdout).unwrap();
    assert_eq!(
        told(&["import", "--check"]),
        "Would add 1 plugin: example.old\n\n"
    );
    assert_eq!(listed(), 0);
    save(&world, &world.session);
    let added = import(&world, &["import"]);
    assert!(
        added.starts_with("Added 1 plugin: example.old\n"),
        "{added}"
    );
    assert_eq!(listed(), 1);
    assert!(!import(&world, &["import"]).contains("plugin"));
    assert_eq!(std::fs::read_to_string(&old).unwrap(), text);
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
    // As it runs there, not as it was saved.
    let typed = "w2:p1  claude --add-dir /a --verbose --resume typed";
    assert!(told.contains(typed), "{told}");
    no_agent_starts(&world);
}

/// A window gives every pane a shell, but for the one whose folder is gone.
fn no_agent_starts(world: &Desk) {
    let window = world.window();
    window.wait_for("code");
    let runs = |record: &&Value| record["pid"].is_u64();
    world.until("the shells run", || {
        world.records().iter().filter(runs).count() == 3
    });
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(world.starts(), Vec::<String>::new());
}

#[test]
fn agents_of_a_server_that_does_not_answer_are_not_started_either() {
    let Some(world) = Desk::new("silent") else {
        return;
    };
    save(&world, &world.session);
    // It takes connections and says nothing, as one that is stopped or very busy.
    let listener = UnixListener::bind(old_socket(&world)).unwrap();
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        for connection in listener.incoming() {
            kept.push(connection);
        }
    });
    let told = import(&world, &["import", "--check"]);
    assert!(told.contains("the old server does not answer"), "{told}");
    let told = import(&world, &["import"]);
    assert!(told.contains("None was started here."), "{told}");
    assert!(told.contains("w2:p1  claude --resume typed"), "{told}");
    no_agent_starts(&world);
}

#[test]
fn an_import_that_is_killed_is_made_good_by_the_next_one() {
    // At the same time: each one waits until the lease of the dead one ends.
    std::thread::scope(|scope| {
        for (at, name) in ["cut1", "cut2", "cut3", "cut4", "cut5"]
            .into_iter()
            .enumerate()
        {
            scope.spawn(move || killed_and_made_good(at, name));
        }
    });
}

fn killed_and_made_good(at: usize, name: &str) {
    let Some(world) = Desk::new(name) else {
        return;
    };
    save(&world, &world.session);
    let _core = world.call("terminal.list", json!({}));
    let mut first = world.apollo(&["import"]).spawn().unwrap();
    // It ends at another step each time.
    world.until("the import works", || {
        let list = world.call("terminal.list", json!({}));
        list["terminals"].as_array().unwrap().len() > at.min(3)
    });
    if at == 4 {
        world.until("the panes are there", || {
            world.layout()["imported"].is_object()
        });
    }
    let _ = first.kill();
    first.wait().unwrap();
    // The dead one has its lease for some seconds.
    world.until("the next import works", || {
        world.run(&["import"]).status.success()
    });
    assert_eq!(world.records().len(), 4, "{name}");
    assert_eq!(world.layout()["workspaces"].as_array().unwrap().len(), 2);
    let _window = world.window();
    world.until("both agents run", || world.starts().len() == 2);
    std::thread::sleep(Duration::from_secs(1));
    let mut starts = world.starts();
    starts.sort();
    let started =
        |session: &str, folder: &str| format!("--resume {session} in {}", world.folder(folder));
    let front = format!("--permission-mode plan {}", started("front", "two"));
    assert_eq!(starts, [front, started("back", "one")]);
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
    window.wait_for(" #1 ");
    let second = world.window();
    second.wait_for(" #1 ");
    assert!(!second.screen().contains("Press Enter"));
}

#[test]
fn a_start_that_ends_at_the_question_does_not_ask_again() {
    let Some(world) = Desk::new("asked") else {
        return;
    };
    old_server(&world);
    let window = world.window();
    window.wait_for("Press Enter to open Apollo.");
    drop(window);
    let second = world.window();
    second.wait_for(" #1 ");
    assert!(!second.screen().contains("Press Enter"));
}

#[test]
fn neither_a_command_nor_a_script_is_told_about_the_old_server() {
    let Some(world) = Desk::new("script") else {
        return;
    };
    old_server(&world);
    let notes = || world.call("doc.get", json!({"name": "tui.import"}))["value"].clone();
    let told = |output: std::process::Output| {
        String::from_utf8(output.stdout).unwrap() + &String::from_utf8(output.stderr).unwrap()
    };
    let output = world.run(&["workspace", "list"]);
    assert!(output.status.success(), "{output:?}");
    assert!(!told(output).contains("old Apollo server"));
    // Without a terminal.
    assert!(!told(world.run(&[])).contains("old Apollo server"));
    assert_eq!(notes(), Value::Null);

    // In a terminal, but with its input from elsewhere: nobody can press Enter.
    let line = format!(
        "{} </dev/null; echo over; exec sleep 300",
        env!("CARGO_BIN_EXE_apollo")
    );
    let ran = world.core(&["run", "--bg", "--keep", "/bin/sh", "-c", &line]);
    let terminal = ran["address"].as_str().unwrap();
    let text = || world.text(terminal);
    world.until("the script opens a window or fails", || {
        let text = text();
        text.contains("over") || text.contains(" #1 ")
    });
    assert!(!text().contains("Press Enter"), "{}", text());
    assert_eq!(notes(), Value::Null);
}
