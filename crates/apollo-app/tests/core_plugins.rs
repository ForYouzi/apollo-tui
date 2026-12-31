//! Plugins, with the real program on a real core.
#![cfg(unix)]

#[path = "support/subscriber.rs"]
mod subscriber;
#[path = "support/world.rs"]
mod world;

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{json, Value};
use subscriber::Subscriber;
use world::{wait_until, Window, World};

const HEAD: &str = "version = \"0.1.0\"\nmin_apollo_version = \"0.2.0\"\n";

/// A manifest with this id, and what follows in it.
fn manifest(id: &str, more: &str) -> String {
    format!("id = \"{id}\"\nname = \"{id}\"\n{HEAD}\n{more}\n")
}

/// Makes a plugin in a folder of its own and links it.
fn link(world: &World, id: &str, more: &str) -> PathBuf {
    let file = write(
        world,
        &format!("plugins/{id}/apollo-plugin.toml"),
        &manifest(id, more),
    );
    let folder = file.parent().unwrap().to_path_buf();
    let linked = world.json(&["plugin", "link", folder.to_str().unwrap()]);
    assert_eq!(linked["result"]["plugin"]["plugin_id"], id);
    folder
}

fn plugins(world: &World, session: &str) -> Vec<Value> {
    let listed = world.json(&["--session", session, "plugin", "list", "--json"]);
    listed["result"]["plugins"].as_array().unwrap().clone()
}

fn ids(plugins: &[Value]) -> Vec<&str> {
    plugins
        .iter()
        .map(|plugin| plugin["plugin_id"].as_str().unwrap())
        .collect()
}

fn logs(world: &World) -> Vec<Value> {
    let logs = world.json(&["plugin", "log", "list", "--limit", "200"]);
    logs["result"]["logs"].as_array().unwrap().clone()
}

/// Waits until `count` runs ended, and gives them.
fn finished(world: &World, count: usize) -> Vec<Value> {
    let mut all = Vec::new();
    wait_until("the commands of plugins end", || {
        all = logs(world);
        let ended = all.iter().filter(|log| log["status"] != "running");
        ended.count() >= count
    });
    all
}

fn registry(world: &World) -> PathBuf {
    world.root.join("c/apollo-dev/plugins/registry.json")
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn write(world: &World, path: &str, text: &str) -> PathBuf {
    let path = world.root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

fn git(world: &World, folder: &Path, args: &[&str]) {
    let mut git = world.command("git", args);
    let output = git.current_dir(folder).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// Whether a core runs in any session.
fn runs(world: &World) -> bool {
    let list = world.core(&["server", "ls"]);
    let sessions = list["sessions"].as_array().unwrap();
    sessions.iter().any(|one| one["state"] == "running")
}

/// What core has of the registry.
fn document(world: &World) -> Value {
    world.call("doc.get", json!({"name": "tui.plugins"}))
}

/// `example/<name>` on GitHub is this folder.
fn repository(world: &World, name: &str) -> PathBuf {
    let folder = world.root.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    git(world, &folder, &["init", "--quiet"]);
    let config = format!(
        "[user]\n    name = a\n    email = a@example.com\n\
         [url \"file://{}\"]\n    insteadOf = https://github.com/example/{name}.git\n",
        folder.display()
    );
    write(world, "h/.gitconfig", &config);
    folder
}

fn commit(world: &World, repository: &Path) {
    git(world, repository, &["add", "."]);
    git(world, repository, &["commit", "--quiet", "-m", "change"]);
}

/// The code of a command that must fail, and what it says about that.
fn fails(world: &World, args: &[&str]) -> (i32, String) {
    let output = world.run(args);
    let code = output.status.code().unwrap();
    assert_ne!(code, 0, "{args:?}: {output:?}");
    (code, String::from_utf8(output.stderr).unwrap())
}

fn works(world: &World, args: &[&str]) -> String {
    let output = world.run(args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn plugins_are_changed_without_a_running_core_and_shared_by_sessions() {
    let Some(world) = World::new("off") else {
        return;
    };
    // The file of v0.5.8, which it may still use.
    let old = write(&world, "c/apollo-dev/plugins.json", "[{\"not\": \"read\"}]");
    let folder = write(
        &world,
        "offline/apollo-plugin.toml",
        &manifest("example.off", ""),
    );
    let folder = folder.parent().unwrap().to_str().unwrap();
    let linked = world.json(&["--session", "one", "plugin", "link", folder, "--disabled"]);
    assert_eq!(linked["result"]["type"], "plugin_linked");
    assert_eq!(linked["result"]["plugin"]["enabled"], false);
    assert_eq!(linked["result"]["plugin"]["source"]["kind"], "local");
    assert_eq!(ids(&plugins(&world, "two")), ["example.off"]);
    assert!(!runs(&world), "one of them started core");

    // The next start reads the file, and core gets a copy.
    world.json(&["workspace", "list"]);
    let copy = document(&world);
    assert_eq!(copy["value"], read_json(&registry(&world)));
    assert_eq!(copy["value"]["plugins"][0]["enabled"], false);

    // Another session changes it, and this one follows.
    let other = |args: &[&str]| world.json(&[&["--session", "two"], args].concat());
    other(&["plugin", "enable", "example.off"]);
    assert_eq!(plugins(&world, &world.session)[0]["enabled"], true);
    assert_eq!(document(&world)["value"], read_json(&registry(&world)));

    // The file is gone, for example with the settings: core still has it.
    std::fs::remove_file(registry(&world)).unwrap();
    assert_eq!(ids(&plugins(&world, &world.session)), ["example.off"]);
    let uninstalled = works(&world, &["plugin", "uninstall", "example.off"]);
    assert_eq!(uninstalled, "Uninstalled example.off.\n");
    assert_eq!(plugins(&world, "two"), Vec::<Value>::new());
    assert_eq!(
        std::fs::read_to_string(old).unwrap(),
        "[{\"not\": \"read\"}]"
    );
}

#[test]
fn many_processes_change_the_plugins_at_once() {
    let Some(world) = World::new("many") else {
        return;
    };
    world.json(&["--session", "two", "workspace", "list"]);
    world.json(&["workspace", "list"]);
    let children: Vec<_> = (0..12)
        .map(|number| {
            let id = format!("example.p{number:02}");
            let file = write(
                &world,
                &format!("{id}/apollo-plugin.toml"),
                &manifest(&id, ""),
            );
            let folder = file.parent().unwrap().to_str().unwrap().to_owned();
            let session = if number % 2 == 0 {
                "two"
            } else {
                &world.session
            };
            world
                .apollo(&["--session", session, "plugin", "link", &folder])
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(plugins(&world, &world.session).len(), 12);
    let file = read_json(&registry(&world));
    assert_eq!(file["revision"], 12);
    assert_eq!(document(&world)["value"], file);
}

/// A window that was killed left no place, or one that is gone. A command still knows where it is.
#[test]
fn an_action_without_a_window_has_a_workspace() {
    let Some(world) = World::new("where") else {
        return;
    };
    link(
        &world,
        "example.where",
        "[[actions]]\nid = \"say\"\ntitle = \"Say\"\n\
         command = [\"sh\", \"-c\", \"echo $APOLLO_WORKSPACE_ID $APC_TERMINAL_ID\"]\n",
    );
    let first = world.create_workspace();
    let own = world.create_workspace();
    let mut window = Window::open_known(&world);
    window.child.kill().unwrap();
    window.child.wait().unwrap();
    let place = world.root.join("c/apollo-dev/sessions/acc-where/view.json");
    let action = ["plugin", "action", "invoke", "say"];
    for (count, saved) in [None, Some("w99")].into_iter().enumerate() {
        for (caller, expected) in [(None, ("w1", &first)), (Some(&own), ("w2", &own))] {
            match saved {
                None => drop(std::fs::remove_file(&place)),
                Some(gone) => {
                    std::fs::write(&place, json!({"workspace": gone}).to_string()).unwrap();
                }
            }
            let mut command = world.apollo(&action);
            command.envs(caller.map(|terminal| ("APC_TERMINAL_ID", terminal)));
            assert!(command.output().unwrap().status.success());
            let number = 2 * count + usize::from(caller.is_some());
            let log = finished(&world, number + 1).remove(number);
            assert_eq!(log["stdout"], format!("{} {}\n", expected.0, expected.1));
        }
    }
}

#[test]
fn an_action_is_logged_and_goes_on_without_the_window_that_ran_it() {
    let Some(world) = World::new("act") else {
        return;
    };
    let folder = link(
        &world,
        "example.act",
        r#"
[[actions]]
id = "slow"
title = "Slow"
command = ["sh", "-c", "echo begun; touch begun; while [ ! -e go ]; do sleep 0.05; done; echo done; echo problem >&2; exit 3"]
[[actions]]
id = "env"
title = "Env"
command = ["/bin/sh", "-c", "env"]
"#,
    );
    world.create_workspace();
    let window = Window::open_known(&world);
    let invoked = world.json(&["plugin", "action", "invoke", "slow"]);
    assert_eq!(invoked["result"]["type"], "plugin_action_invoked");
    assert_eq!(invoked["result"]["log"]["status"], "running");
    wait_until("the action begins", || folder.join("begun").exists());
    assert_eq!(logs(&world)[0]["status"], "running");
    drop(window);
    std::fs::write(folder.join("go"), "").unwrap();
    let log = finished(&world, 1).remove(0);
    assert_eq!(log["log_id"], invoked["result"]["log"]["log_id"]);
    assert_eq!(log["status"], "failed");
    assert_eq!(log["exit_code"], 3);
    assert_eq!(log["stdout"], "begun\ndone\n");
    assert_eq!(log["stderr"], "problem\n");

    world.json(&["plugin", "action", "invoke", "env"]);
    let log = finished(&world, 2).remove(1);
    let env = log["stdout"].as_str().unwrap();
    let variable = |name: &str| {
        env.lines()
            .find_map(|line| line.strip_prefix(&format!("{name}=")))
    };
    assert_eq!(variable("APOLLO_PLUGIN_ID"), Some("example.act"));
    assert_eq!(variable("APOLLO_PLUGIN_ACTION_ID"), Some("env"));
    assert_eq!(variable("APOLLO_ENV"), Some("1"));
    assert_eq!(variable("APOLLO_SOCKET_PATH"), None);
    assert_eq!(variable("APC_SESSION"), Some(world.session.as_str()));
    let pane = variable("APOLLO_PANE_ID").unwrap();
    let pane = world.json(&["pane", "get", pane]);
    assert_eq!(
        variable("APC_TERMINAL_ID"),
        pane["result"]["pane"]["terminal_id"].as_str()
    );
}

/// Every hook writes the number of its event and its variables into its log.
const HOOKS: &str = r#"
[[startup]]
command = ["sh", "-c", "echo started"]
[[events]]
on = "workspace.created"
command = ["sh", "-c", "echo $APOLLO_WORKSPACE_ID"]
[[events]]
on = "workspace.focused"
command = ["sh", "-c", "echo focused"]
"#;

#[test]
fn a_hook_runs_once_however_many_processes_hear_the_event() {
    let Some(world) = World::new("hook") else {
        return;
    };
    link(&world, "example.hook", HOOKS);
    let count = |event: &str| {
        logs(&world)
            .iter()
            .filter(|log| log["event"] == event)
            .count()
    };

    // No window is open, and other processes hear the event.
    let made = world.api("workspace.create", json!({"cwd": world.root}));
    let first = finished(&world, 3);
    assert_eq!(count("startup"), 1, "{first:?}");
    assert_eq!(count("workspace.created"), 1, "{first:?}");
    let log = first
        .iter()
        .find(|log| log["event"] == "workspace.created")
        .unwrap();
    let id = made["workspace"]["workspace_id"].as_str().unwrap();
    assert_eq!(log["stdout"], format!("{id}\n"));
    assert_eq!(log["status"], "succeeded");

    let subscribers = [
        Subscriber::start(&world, &[]),
        Subscriber::start(&world, &[]),
    ];
    let windows = [Window::open_known(&world), Window::open_known(&world)];
    world.api("workspace.create", json!({"cwd": world.root}));
    wait_until("both hear it", || {
        subscribers
            .iter()
            .all(|one| one.names().contains(&"workspace_created".to_owned()))
    });
    wait_until("the hook runs", || count("workspace.created") >= 2);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(count("workspace.created"), 2);

    // The windows are gone.
    drop(windows);
    drop(subscribers);
    world.api("workspace.create", json!({"cwd": world.root}));
    wait_until("the hook runs", || count("workspace.created") >= 3);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(count("workspace.created"), 3);
    assert_eq!(count("startup"), 1, "once for each start of core");
}

/// The terminal in which the script runs that starts the hooks.
fn script(world: &World) -> Option<Value> {
    let terminals = world.call("terminal.list", json!({}));
    let terminals = terminals["terminals"].as_array().unwrap();
    let mut scripts = terminals.iter().filter(|one| one["name"] == "apollo-hooks");
    let script = scripts.next().cloned();
    assert!(scripts.next().is_none(), "{terminals:?}");
    script
}

#[test]
fn each_session_runs_the_hooks_for_what_happens_in_it() {
    let Some(world) = World::new("each") else {
        return;
    };
    let folder = link(&world, "example.each", HOOKS);
    let other = |args: &[&str]| world.json(&[&["--session", "two"], args].concat());
    let logs = |session: &str, count: usize| {
        let mut events = Vec::new();
        wait_until("the hooks of a session run", || {
            let args = ["--session", session, "plugin", "log", "list"];
            let logs = world.json(&args)["result"]["logs"].take();
            let logs = logs.as_array().unwrap();
            events = events_of(logs).into_iter().map(str::to_owned).collect();
            logs.iter().filter(|log| log["status"] != "running").count() >= count
        });
        std::thread::sleep(std::time::Duration::from_secs(1));
        events.sort();
        events
    };
    world.json(&["workspace", "create"]);
    other(&["workspace", "create"]);
    other(&["workspace", "create"]);
    // The first workspace gets the focus unasked.
    let one = ["startup", "workspace.created", "workspace.focused"];
    let two = [
        "startup",
        "workspace.created",
        "workspace.created",
        "workspace.focused",
    ];
    assert_eq!(logs(&world.session, 3), one);
    assert_eq!(logs("two", 4), two);

    // One of them removes the plugin, and the next command of the other one ends its hooks.
    works(&world, &["plugin", "unlink", "example.each"]);
    assert_eq!(script(&world), None);
    other(&["workspace", "create"]);
    assert_eq!(logs("two", 4), two);
    let list = world.core_in("two", &["ls", "--all"]);
    assert!(!list.to_string().contains("apollo-hooks"), "{list}");
    assert!(folder.exists());
}

/// How long it takes from a change to its hook, which writes the time into a file.
#[test]
fn a_hook_runs_soon() {
    let Some(world) = World::new("soon") else {
        return;
    };
    let folder = link(
        &world,
        "example.soon",
        "[[events]]\non = \"tab.renamed\"\ncommand = [\"sh\", \"-c\", \": >> ran\"]\n",
    );
    let made = world.api("workspace.create", json!({"cwd": world.root}));
    let tab = made["tab"]["tab_id"].as_str().unwrap();
    let ran = folder.join("ran");
    let mut all = Vec::new();
    for number in 0..10 {
        let mut command = world.apollo(&["tab", "rename", tab, &format!("name {number}")]);
        let begun = std::time::SystemTime::now();
        assert!(command.output().unwrap().status.success());
        let told = begun.elapsed().unwrap();
        wait_until("the hook runs", || ran.exists());
        let at = std::fs::metadata(&ran).unwrap().modified().unwrap();
        all.push((at.duration_since(begun).unwrap(), told));
        std::fs::remove_file(&ran).unwrap();
    }
    println!("the hook ran, and the command that caused it ended, after {all:?}");
    all.sort();
    let median = all[all.len() / 2].0;
    assert!(median < std::time::Duration::from_secs(2), "{all:?}");
}

/// A plugin written for v0.5.8 calls the program that `APOLLO_BIN_PATH` names.
#[test]
fn a_plugin_calls_apollo_from_an_action_and_a_hook() {
    let Some(world) = World::new("bin") else {
        return;
    };
    let folder = link(
        &world,
        "example.bin",
        r#"
[[actions]]
id = "call"
title = "Call"
command = ["sh", "call.sh"]
[[events]]
on = "tab.created"
command = ["sh", "call.sh"]
"#,
    );
    std::fs::write(
        folder.join("call.sh"),
        r#"set -e
by=${APOLLO_PLUGIN_ACTION_ID:-hook}
"$APOLLO_BIN_PATH" workspace list
"$APOLLO_BIN_PATH" pane send-text "$APOLLO_PANE_ID" "echo $by-\$((40 + 2))
"
"$APOLLO_BIN_PATH" workspace report-metadata "$APOLLO_WORKSPACE_ID" --source test --token "by=$by"
"#,
    )
    .unwrap();
    let made = world.api("workspace.create", json!({"cwd": world.root}));
    let workspace = made["workspace"]["workspace_id"].as_str().unwrap();
    let pane = made["root_pane"]["pane_id"].as_str().unwrap().to_owned();
    let _window = Window::open_known(&world);
    let typed = |pane: &str, text: &str| {
        world.api("pane.read", json!({"pane_id": pane, "source": "recent"}))["read"]["text"]
            .as_str()
            .unwrap()
            .contains(&format!("\n{text}"))
    };
    let worked = |log: &Value| {
        assert_eq!(log["status"], "succeeded", "{log}");
        let list = log["stdout"].as_str().unwrap().lines().next().unwrap();
        let list: Value = serde_json::from_str(list).unwrap();
        assert_eq!(list["result"]["type"], "workspace_list");
    };
    let reported = |by: &str| {
        let workspace = world.api("workspace.get", json!({"workspace_id": workspace}));
        workspace["workspace"]["tokens"]["by"] == by
    };
    // The workspace came with a tab. Every run has to end before the test does: a call of
    // `apollo` that comes later starts core again.
    worked(&finished(&world, 1)[0]);
    wait_until("the hook typed", || typed(&pane, "hook-42"));
    wait_until("the hook reported", || reported("hook"));
    world.json(&["plugin", "action", "invoke", "call"]);
    worked(&finished(&world, 2)[1]);
    wait_until("the action typed", || typed(&pane, "call-42"));
    wait_until("the action reported", || reported("call"));

    let made = world.api("tab.create", json!({"workspace_id": workspace}));
    let pane = made["root_pane"]["pane_id"].as_str().unwrap().to_owned();
    worked(&finished(&world, 3)[2]);
    wait_until("the hook typed", || typed(&pane, "hook-42"));
}

#[test]
fn a_plugin_is_linked_listed_invoked_opened_and_unlinked() {
    let Some(world) = World::new("tour") else {
        return;
    };
    world.create_workspace();
    let linked = {
        link(
            &world,
            "example.layout",
            r#"
[[actions]]
id = "apply"
title = "Apply layout"
contexts = ["workspace"]
command = ["sh", "-c", "echo layout"]
[[events]]
on = "worktree.created"
command = ["sh", "-c", "echo worktree"]
[[panes]]
id = "board"
title = "Board"
placement = "tab"
command = ["sh", "-c", "echo role $APOLLO_ROLE; sleep 60"]
"#,
        );
        plugins(&world, &world.session).remove(0)
    };
    assert_eq!(linked["actions"][0]["id"], "apply");
    assert_eq!(linked["events"][0]["on"], "worktree.created");
    assert_eq!(linked["panes"][0]["id"], "board");
    assert!(works(&world, &["plugin", "list"]).contains("example.layout"));
    let actions = world.json(&["plugin", "action", "list"]);
    assert_eq!(actions["result"]["actions"][0]["title"], "Apply layout");

    let invoke = [
        "plugin",
        "action",
        "invoke",
        "apply",
        "--plugin",
        "example.layout",
    ];
    let invoked = world.json(&invoke);
    assert_eq!(invoked["result"]["action"]["action_id"], "apply");
    assert_eq!(finished(&world, 1)[0]["stdout"], "layout\n");
    world.json(&["--session", "two", "plugin", "disable", "example.layout"]);
    let (code, said) = fails(&world, &invoke);
    assert_eq!(code, 1);
    assert!(said.contains("disabled"), "{said}");
    world.json(&["plugin", "enable", "example.layout"]);

    let opened = world.json(&[
        "plugin",
        "pane",
        "open",
        "--plugin",
        "example.layout",
        "--entrypoint",
        "board",
        "--env",
        "APOLLO_ROLE=board",
        "--no-focus",
    ]);
    assert_eq!(opened["result"]["type"], "plugin_pane_opened");
    assert_eq!(opened["result"]["plugin_pane"]["entrypoint"], "board");
    let pane = opened["result"]["plugin_pane"]["pane"]["pane_id"]
        .as_str()
        .unwrap();
    wait_until("the pane of the plugin prints", || {
        world.api("pane.read", json!({"pane_id": pane, "source": "recent"}))["read"]["text"]
            .as_str()
            .unwrap()
            .contains("role board")
    });
    let focused = world.json(&["plugin", "pane", "focus", pane]);
    assert_eq!(focused["result"]["type"], "plugin_pane_focused");
    let closed = world.json(&["plugin", "pane", "close", pane]);
    assert_eq!(closed["result"]["type"], "plugin_pane_closed");
    let (_, said) = fails(&world, &["pane", "get", pane]);
    assert!(said.contains("pane_not_found"), "{said}");

    let (code, said) = fails(&world, &["plugin", "list", "--plugin"]);
    assert_eq!(code, 2);
    assert!(
        said.contains("a value is required for '--plugin <ID>' but none was supplied"),
        "{said}"
    );
    let (code, said) = fails(
        &world,
        &["plugin", "log", "list", "--limit", "not-a-number"],
    );
    assert_eq!(code, 2);
    assert!(said.contains("invalid --limit value"), "{said}");

    let unlinked = world.json(&["plugin", "unlink", "example.layout"]);
    assert_eq!(unlinked["result"]["removed"], true);
    assert_eq!(plugins(&world, &world.session), Vec::<Value>::new());
    assert_eq!(finished(&world, 1).len(), 1, "what it did stays in the log");
}

#[test]
fn a_plugin_from_github_is_installed_updated_and_uninstalled() {
    let Some(world) = World::new("git") else {
        return;
    };
    let source = repository(&world, "tools");
    let build = r#"
[[build]]
command = ["/bin/sh", "-c", "echo built > built.txt; env > env.txt"]
"#;
    let put = |world: &World, name: &str, version: &str, more: &str| {
        let text = manifest(&format!("example.{name}"), more).replace("0.1.0", version);
        write(world, &format!("tools/{name}/apollo-plugin.toml"), &text);
    };
    put(&world, "first", "0.1.0", build);
    put(&world, "second", "0.1.0", "");
    commit(&world, &source);
    git(&world, &source, &["tag", "v1"]);

    // The usage says what is missing and nothing is made.
    for args in [&["plugin", "install"][..], &["plugin", "install", "owner"]] {
        let (code, said) = fails(&world, args);
        assert_eq!(code, 2);
        assert!(said.contains("usage: apollo plugin install"), "{said}");
        assert!(said.contains("[--ref REF] [--yes|-y]"), "{said}");
        assert!(!world.root.join("c/apollo-dev/plugins").exists());
    }

    let more = write(
        &world,
        "more/apollo-plugin.toml",
        &manifest("example.more", ""),
    );
    std::os::unix::fs::symlink(more.parent().unwrap(), source.join("more")).unwrap();
    commit(&world, &source);
    let plugin = ["plugin", "install", "example/tools/more", "--yes"];
    let (_, said) = fails(&world, &plugin);
    assert!(said.contains("is not in the repository"), "{said}");
    let (_, said) = fails(&world, &[&plugin[..], &["--ref", "-x"]].concat());
    assert!(said.contains("invalid ref: -x"), "{said}");
    assert_eq!(plugins(&world, "two"), Vec::<Value>::new());

    // Without a running core.
    works(
        &world,
        &[
            "plugin",
            "install",
            "example/tools/first",
            "--ref",
            "v1",
            "--yes",
        ],
    );
    works(
        &world,
        &["plugin", "install", "example/tools/second", "--yes"],
    );
    assert!(!runs(&world));
    let first = plugins(&world, "two").remove(0);
    let source_of = &first["source"];
    assert_eq!(source_of["kind"], "github");
    assert_eq!(source_of["owner"], "example");
    assert_eq!(source_of["repo"], "tools");
    assert_eq!(source_of["subdir"], "first");
    assert_eq!(source_of["requested_ref"], "v1");
    assert!(source_of["resolved_commit"].is_string());
    let old = PathBuf::from(first["plugin_root"].as_str().unwrap());
    assert!(old.join("built.txt").exists(), "what the build made stays");
    let env = std::fs::read_to_string(old.join("env.txt")).unwrap();
    assert!(!env.contains("APC_SESSION="), "{env}");

    // With one: what is disabled stays so.
    let _window = Window::open_known(&world);
    world.json(&["plugin", "disable", "example.first"]);
    works(
        &world,
        &["plugin", "install", "example/tools/first", "--yes"],
    );
    let first = plugins(&world, &world.session).remove(0);
    assert_eq!(first["enabled"], false);
    let new = PathBuf::from(first["plugin_root"].as_str().unwrap());
    assert_ne!(old, new);
    assert!(old.join("apollo-plugin.toml").exists(), "the window has it");
    let (code, said) = fails(&world, &["plugin", "update", "example/tools/..", "--yes"]);
    assert_eq!(code, 2);
    assert!(said.contains("invalid plugin subdir segment"), "{said}");

    put(&world, "first", "0.2.0", "");
    put(&world, "second", "0.2.0", "");
    commit(&world, &source);
    let updated = works(
        &world,
        &[
            "plugin",
            "update",
            "EXAMPLE/TOOLS/first",
            "example.first",
            "--yes",
        ],
    );
    assert!(updated.contains("Updated example.first"), "{updated}");
    let versions = |world: &World| -> Vec<Value> {
        let plugins = plugins(world, &world.session).into_iter();
        plugins.map(|mut plugin| plugin["version"].take()).collect()
    };
    assert_eq!(versions(&world), [json!("0.2.0"), json!("0.1.0")]);
    let local = link(&world, "example.local", "");
    let updated = works(&world, &["plugin", "update", "--yes"]);
    assert!(
        updated.contains("example.first is already up to date")
            && updated.contains("Updated example.second"),
        "{updated}"
    );
    assert_eq!(
        versions(&world),
        [json!("0.2.0"), json!("0.1.0"), json!("0.2.0")]
    );

    drop(_window);
    works(&world, &["server", "stop"]);
    works(&world, &["plugin", "update", "--yes"]);
    assert!(!old.exists() && !new.exists(), "nobody uses the old files");
    assert!(local.exists(), "a linked plugin is the person's own");
    works(&world, &["plugin", "uninstall", "example/tools/second"]);
    assert_eq!(
        ids(&plugins(&world, "two")),
        ["example.first", "example.local"]
    );
}

#[test]
fn a_build_that_fails_installs_nothing() {
    let Some(world) = World::new("build") else {
        return;
    };
    let source = repository(&world, "bad");
    let mutated = manifest("example.mutate", "").replace("0.2.0", "0.0.1");
    write(&world, "bad/mutate/other.toml", &mutated);
    let cases = [
        (
            "fail",
            r#"["sh", "-c", "echo before-fail && echo failed-build >&2 && exit 7"]"#,
            &[
                "error: plugin build failed",
                "  plugin: example.fail",
                "  build: 1/1",
                "  cwd: ",
                "  command: sh -c echo before-fail && echo failed-build >&2 && exit 7",
                "  status: exit status: 7",
                "stdout:\nbefore-fail",
                "stderr:\nfailed-build",
                "Plugin was not installed.",
            ][..],
        ),
        (
            "tool",
            r#"["definitely-missing-apollo-build-tool-xyz"]"#,
            &[
                "error: plugin build failed",
                "  command: definitely-missing-apollo-build-tool-xyz",
                "  error: failed to start:",
                "Plugin was not installed.",
            ],
        ),
        (
            "mutate",
            r#"["cp", "other.toml", "apollo-plugin.toml"]"#,
            &["plugin build changed apollo-plugin.toml after install preview"],
        ),
    ];
    for (name, command, _) in &cases {
        let text = manifest(
            &format!("example.{name}"),
            &format!("[[build]]\ncommand = {command}"),
        );
        write(&world, &format!("bad/{name}/apollo-plugin.toml"), &text);
    }
    commit(&world, &source);
    for (name, _, expected) in &cases {
        let plugin = format!("example/bad/{name}");
        let (code, said) = fails(&world, &["plugin", "install", &plugin, "--yes"]);
        assert_eq!(code, 1, "{name}");
        for text in *expected {
            assert!(said.contains(text), "{name}: {text}: {said}");
        }
        assert!(!said.contains("Error: Custom"), "{said}");
    }
    assert_eq!(plugins(&world, "two"), Vec::<Value>::new());
    let installations = world.root.join("c/apollo-dev/plugins/installations");
    for plugin in std::fs::read_dir(installations).unwrap() {
        let left = std::fs::read_dir(plugin.unwrap().path()).unwrap().count();
        assert_eq!(left, 0, "a build that failed left its files");
    }
}

#[test]
fn an_update_loses_against_an_unlink_during_its_build() {
    let Some(world) = World::new("race") else {
        return;
    };
    let source = repository(&world, "race");
    write(
        &world,
        "race/apollo-plugin.toml",
        &manifest("example.race", ""),
    );
    commit(&world, &source);
    works(&world, &["plugin", "install", "example/race", "--yes"]);
    world.json(&["workspace", "list"]);
    let installed = plugins(&world, &world.session).remove(0);
    let installed = PathBuf::from(installed["plugin_root"].as_str().unwrap());

    let (begun, go) = (world.root.join("begun"), world.root.join("go"));
    let build = format!(
        "[[build]]\ncommand = [\"sh\", \"-c\", \"touch {}; while [ ! -e {} ]; do sleep 0.05; done\"]",
        begun.display(),
        go.display()
    );
    let text = manifest("example.race", &build).replace("0.1.0", "0.2.0");
    write(&world, "race/apollo-plugin.toml", &text);
    commit(&world, &source);
    let update = world
        .apollo(&["plugin", "update", "example.race", "--yes"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until("the build begins", || begun.exists());
    world.json(&["plugin", "unlink", "example.race"]);
    std::fs::write(go, "").unwrap();
    let updated = update.wait_with_output().unwrap();
    let said = String::from_utf8(updated.stderr).unwrap();
    assert!(!updated.status.success());
    assert!(
        said.contains("changed while its update was in progress"),
        "{said}"
    );
    assert_eq!(plugins(&world, &world.session), Vec::<Value>::new());
    // Nobody uses the files any more, so they can be gone, but the update didn't change them.
    if let Ok(text) = std::fs::read_to_string(installed.join("apollo-plugin.toml")) {
        assert!(text.contains("0.1.0"), "{text}");
    }
}

#[test]
fn an_update_leaves_the_files_of_what_runs() {
    let Some(world) = World::new("live") else {
        return;
    };
    let source = repository(&world, "live");
    let text = manifest(
        "example.live",
        r#"
[[actions]]
id = "read"
title = "Read"
command = ["sh", "./read.sh", "action"]
[[panes]]
id = "read"
title = "Read"
placement = "tab"
command = ["sh", "./read.sh", "pane"]
"#,
    );
    write(&world, "live/apollo-plugin.toml", &text);
    write(&world, "live/version", "old");
    write(
        &world,
        "live/read.sh",
        r#"
kind="$1"
touch "$APOLLO_PLUGIN_ROOT/ready-$kind"
while [ ! -e "$APOLLO_PLUGIN_ROOT/release" ]; do sleep 0.05; done
printf '%s:%s' "$(cat version)" "$(cat "$APOLLO_PLUGIN_ROOT/version")" > "$APOLLO_PLUGIN_ROOT/result-$kind.tmp"
mv "$APOLLO_PLUGIN_ROOT/result-$kind.tmp" "$APOLLO_PLUGIN_ROOT/result-$kind"
[ "$kind" = action ] || sleep 60
"#,
    );
    commit(&world, &source);
    works(&world, &["plugin", "install", "example/live", "--yes"]);
    world.create_workspace();
    let root = || {
        let plugin = plugins(&world, "two").remove(0);
        PathBuf::from(plugin["plugin_root"].as_str().unwrap())
    };
    // No window is open: the action and the pane are all that uses the files.
    let launch = |root: &Path| {
        world.json(&["plugin", "action", "invoke", "read"]);
        let pane = ["--plugin", "example.live", "--entrypoint", "read"];
        world.json(&[&["plugin", "pane", "open"], &pane[..]].concat());
        for kind in ["action", "pane"] {
            wait_until("it runs", || root.join(format!("ready-{kind}")).exists());
        }
    };
    let old = root();
    launch(&old);
    write(&world, "live/version", "new");
    commit(&world, &source);
    works(&world, &["plugin", "update", "--yes"]);
    let new = root();
    assert_ne!(old, new);
    launch(&new);
    for (root, version) in [(&old, "old:old"), (&new, "new:new")] {
        std::fs::write(root.join("release"), "").unwrap();
        for kind in ["action", "pane"] {
            let result = root.join(format!("result-{kind}"));
            wait_until("it ends", || result.exists());
            assert_eq!(std::fs::read_to_string(result).unwrap(), version);
        }
    }

    // The registry can't be written after the build: the plugin stays as it is.
    let registry = registry(&world);
    let before = std::fs::read(&registry).unwrap();
    let block = format!("mkdir '{}'", registry.with_extension("json.tmp").display());
    let build = json!(["sh", "-c", block]);
    write(
        &world,
        "live/apollo-plugin.toml",
        &format!("{text}\n[[build]]\ncommand = {build}\n"),
    );
    commit(&world, &source);
    let (_, said) = fails(&world, &["plugin", "update", "--yes"]);
    assert!(said.contains("plugin files retained at"), "{said}");
    assert_eq!(std::fs::read(&registry).unwrap(), before);
    assert_eq!(root(), new);
    for (root, version) in [(&old, "old"), (&new, "new")] {
        let text = std::fs::read_to_string(root.join("version")).unwrap();
        assert_eq!(text, version);
    }
}

#[test]
fn an_update_leaves_the_files_of_a_hook_that_runs() {
    let Some(world) = World::new("late") else {
        return;
    };
    let source = repository(&world, "late");
    let text = manifest(
        "example.late",
        "[[events]]\non = \"tab.renamed\"\ncommand = [\"./read.sh\"]\n",
    );
    write(&world, "late/apollo-plugin.toml", &text);
    write(&world, "late/version", "old");
    let script = write(
        &world,
        "late/read.sh",
        "#!/bin/sh\ntouch ready\nwhile [ ! -e release ]; do sleep 0.05; done\ncat version\n",
    );
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(script, mode).unwrap();
    commit(&world, &source);
    let made = world.api("workspace.create", json!({"cwd": world.root}));
    let tab = made["tab"]["tab_id"].as_str().unwrap();
    // No window is open: the script has to hear of each installation from the command.
    works(&world, &["plugin", "install", "example/late", "--yes"]);
    let root = || {
        let plugin = plugins(&world, &world.session).remove(0);
        PathBuf::from(plugin["plugin_root"].as_str().unwrap())
    };
    let old = root();
    let rename = |name: &str| world.json(&["tab", "rename", tab, name]);
    rename("one");
    wait_until("the hook begins", || old.join("ready").exists());

    write(&world, "late/version", "new");
    commit(&world, &source);
    works(&world, &["plugin", "update", "--yes"]);
    let new = root();
    assert_ne!(old, new);
    rename("two");
    wait_until("the new hook begins", || new.join("ready").exists());
    for root in [&old, &new] {
        std::fs::write(root.join("release"), "").unwrap();
    }
    let logs = finished(&world, 2);
    let said: Vec<_> = logs.iter().map(|log| &log["stdout"]).collect();
    assert_eq!(said, ["old", "new"], "{logs:?}");

    // Without core only the hooks of the session name the files that it used last. They go when it has
    // other hooks.
    works(&world, &["server", "stop"]);
    write(&world, "late/version", "newest");
    commit(&world, &source);
    works(&world, &["plugin", "update", "--yes"]);
    assert!(!old.exists() && new.exists());
    world.json(&["workspace", "list"]);
    wait_until("the files that nothing uses go", || !new.exists());
    assert!(root().exists());
}

fn events_of(logs: &[Value]) -> Vec<&str> {
    logs.iter()
        .map(|log| log["event"].as_str().unwrap_or_default())
        .collect()
}

#[test]
fn a_hook_runs_although_the_script_and_the_helper_died() {
    let Some(world) = World::new("died") else {
        return;
    };
    link(&world, "example.died", HOOKS);
    let count = |event: &str| {
        let logs = logs(&world);
        let events = events_of(&logs);
        events.iter().filter(|name| **name == event).count()
    };
    let create = || world.api("workspace.create", json!({"cwd": world.root}));
    create();
    wait_until("the hook runs", || count("workspace.created") == 1);
    // Core puts a shell in the place of a program that dies again and again.
    for number in 2..5 {
        let pid = script(&world).unwrap()["pid"].as_i64().unwrap() as i32;
        // SAFETY: programs of this test's own core.
        unsafe {
            libc::kill(helper(&world), libc::SIGKILL);
            libc::kill(pid, libc::SIGKILL);
        }
        create();
        wait_until("the hook runs", || count("workspace.created") >= number);
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert_eq!(count("workspace.created"), number);
    }
    assert_eq!(count("startup"), 1);
}

/// A session begins when core starts and no program ran before it.
#[test]
fn start_hooks_run_when_a_session_begins_and_not_when_core_restarts() {
    let Some(world) = World::new("begin") else {
        return;
    };
    link(&world, "example.begin", HOOKS);
    let starts = || {
        let logs = logs(&world);
        let events = events_of(&logs);
        events.into_iter().filter(|name| *name == "startup").count()
    };
    world.json(&["workspace", "create"]);
    wait_until("the start hook runs", || starts() == 1);
    // Linux says only in which second a program started, so younger ones prove nothing.
    std::thread::sleep(std::time::Duration::from_millis(1500));

    // Its programs live on, whether core restarts as planned or crashes.
    world.core(&["server", "restart"]);
    world.json(&["workspace", "list"]);
    let list = world.core(&["server", "ls"]);
    let sessions = list["sessions"].as_array().unwrap();
    let session = sessions.iter().find(|one| one["state"] == "running");
    let core = session.unwrap()["pid"].as_i64().unwrap() as i32;
    // SAFETY: the core of this test.
    assert_eq!(unsafe { libc::kill(core, libc::SIGKILL) }, 0);
    world.json(&["workspace", "list"]);
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(starts(), 1);

    world.core(&["server", "stop"]);
    world.json(&["workspace", "list"]);
    wait_until("the start hook runs again", || starts() == 2);
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(starts(), 2);
}

/// Waits until the helper runs, and gives its process.
fn helper(world: &World) -> i32 {
    let mut found = 0;
    wait_until("the helper runs", || {
        let terminals = world.call("terminal.list", json!({}));
        let terminals = terminals["terminals"].as_array().unwrap();
        let mut terminals = terminals.iter();
        let helper = terminals.find(|one| one["labels"]["tui.helper"] == "1");
        found = helper.map_or(0, |helper| {
            helper["pid"].as_i64().unwrap_or_default() as i32
        });
        found != 0
    });
    found
}

#[test]
fn a_helper_that_died_twice_is_replaced() {
    let Some(world) = World::new("twice") else {
        return;
    };
    let _window = Window::open_known(&world);
    let mut helpers = vec![helper(&world)];
    for _ in 0..2 {
        // Core starts the first one again. The next one ends too early for that.
        // SAFETY: the helper of this test's own core.
        unsafe { libc::kill(helpers[helpers.len() - 1], libc::SIGKILL) };
        wait_until("the dead one is gone", || {
            let terminals = world.call("terminal.list", json!({}));
            let terminals = terminals["terminals"].as_array().unwrap();
            let mut pids = terminals.iter().map(|one| one["pid"].as_i64());
            pids.all(|pid| pid != Some(helpers[helpers.len() - 1].into()))
        });
        helpers.push(helper(&world));
    }
    helpers.sort_unstable();
    helpers.dedup();
    assert_eq!(helpers.len(), 3);
}

#[test]
fn hooks_hear_what_an_agent_does_without_a_helper() {
    let Some(world) = World::new("gap") else {
        return;
    };
    link(
        &world,
        "example.gap",
        r#"
[[events]]
on = "pane.agent_status_changed"
command = ["sh", "-c", "echo \"$APOLLO_PLUGIN_EVENT_JSON\""]
[[events]]
on = "pane.agent_detected"
command = ["sh", "-c", "echo found"]
"#,
    );
    let made = world.api("workspace.create", json!({"cwd": world.root}));
    let pane = made["root_pane"]["pane_id"].as_str().unwrap().to_owned();
    let agent = write(
        &world,
        "h/bin/pi",
        "#!/bin/sh\nwhile read -r state; do printf '\\033]7501;state=%s:app=pi\\007' $state; done\n",
    );
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(agent, mode).unwrap();
    let report = |state: &str| {
        works(&world, &["pane", "run", &pane, state]);
    };
    let heard = || -> Vec<String> {
        logs(&world)
            .iter()
            .filter_map(|log| serde_json::from_str::<Value>(log["stdout"].as_str()?).ok())
            .map(|event| event["data"]["agent_status"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut window = Window::open_known(&world);
    let helper = helper(&world);
    report("pi");
    wait_until("the agent is known", || {
        world.run(&["agent", "get", &pane]).status.success()
    });
    report("working");
    wait_until("the hook runs", || heard() == ["working"]);
    // SAFETY: the helper of this test's own core.
    unsafe { libc::kill(helper, libc::SIGKILL) };
    report("blocked");
    wait_until("the hook runs again", || heard().len() >= 2);
    // Without this, the end of the terminal around it types Ctrl-D for the agent.
    window.child.kill().unwrap();
    window.child.wait().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(heard(), ["working", "blocked"]);
    let logs = logs(&world);
    let found = events_of(&logs).into_iter();
    let found = found.filter(|event| *event == "pane.agent_detected");
    assert_eq!(found.count(), 1, "{logs:?}");
}

#[test]
fn a_command_is_over_when_it_ends_and_not_when_what_it_left_does() {
    let Some(world) = World::new("left") else {
        return;
    };
    let folder = link(
        &world,
        "example.left",
        r#"
[[actions]]
id = "leave"
title = "Leave something"
command = ["sh", "-c", "echo said; (sleep 6; echo later; touch done) &"]
"#,
    );
    world.json(&["plugin", "action", "invoke", "leave"]);
    let log = finished(&world, 1).remove(0);
    assert!(!folder.join("done").exists(), "it waited for what goes on");
    assert_eq!(log["status"], "succeeded");
    assert_eq!(log["stdout"], "said\n");
    // What goes on can still write.
    wait_until("the rest goes on", || folder.join("done").exists());
    assert_eq!(logs(&world), [log]);
}

/// Stands between each client and core. It notes the calls of every client, and holds back what core
/// says for as long as the file `late` has it, and what a client asks about the script of the hooks
/// for as long as `busy` has it. Other calls go on meanwhile.
const LINE: &str = r#"#!/usr/bin/env python3
import json, os, queue, struct, subprocess, sys, threading, time
real, folder = "REAL", "FOLDER"
if sys.argv[1:] != ["connect"]:
    os.execv(real, [real] + sys.argv[1:])
core = subprocess.Popen([real, "connect"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
person, lock = sys.stdin.buffer, threading.Lock()
calls = f"{folder}/calls-{os.getppid()}"
open(f"{folder}/line-{os.getppid()}", "w").write(str(os.getpid()))
def seconds(name):
    try:
        return float(open(f"{folder}/{name}").read())
    except (OSError, ValueError):
        return 0
def back():
    line = queue.Queue()
    def late():
        while True:
            at, data = line.get()
            time.sleep(max(0, at - time.monotonic()))
            if not data:
                os._exit(0)
            os.write(1, data)
    threading.Thread(target=late).start()
    while True:
        data = os.read(core.stdout.fileno(), 65536)
        line.put((time.monotonic() + seconds("late"), data))
        if not data:
            return
threading.Thread(target=back).start()
def tell(data):
    with lock:
        core.stdin.write(data)
        core.stdin.flush()
tell(person.readline())
while True:
    head = person.read(9)
    if len(head) < 9:
        # Who asks only once still gets the answer.
        core.stdin.close()
        break
    channel, kind, size = struct.unpack("<IBI", head)
    data = person.read(size)
    if channel == 0:
        call = json.loads(data)
        about = call["params"].get("name") or call["params"].get("terminal") or ""
        open(calls, "a").write(f"{call['method']} {about}\n")
        if about == "apollo-hooks" and seconds("busy"):
            threading.Timer(seconds("busy"), tell, [head + data]).start()
            continue
    tell(head + data)
"#;

/// The line above for all clients from now on, and its folder.
fn put_line_between(world: &mut World) -> PathBuf {
    let folder = world.root.join("line");
    std::fs::create_dir(&folder).unwrap();
    let real = world.core.join("apollo-core");
    let line = LINE
        .replace("REAL", real.to_str().unwrap())
        .replace("FOLDER", folder.to_str().unwrap());
    let program = folder.join("apollo-core");
    std::fs::write(&program, line).unwrap();
    let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&program, runs).unwrap();
    world.core.clone_from(&folder);
    folder
}

/// What the process of this window asked core so far.
fn calls(line: &Path, window: &Window) -> Vec<String> {
    let calls = line.join(format!("calls-{}", window.child.process_id().unwrap()));
    let calls = std::fs::read_to_string(calls).unwrap_or_default();
    calls.lines().map(str::to_owned).collect()
}

fn tabs(world: &World) -> usize {
    world.api("tab.list", json!({}))["tabs"]
        .as_array()
        .unwrap()
        .len()
}

/// Waits until this window asks nothing more.
fn is_quiet(line: &Path, window: &Window) -> usize {
    let mut before = 0;
    wait_until("the window has nothing to ask", || {
        std::thread::sleep(std::time::Duration::from_millis(700));
        let now = calls(line, window).len();
        std::mem::replace(&mut before, now) == now
    });
    before
}

/// Makes a tab in a window.
fn new_tab(world: &World, window: &Window) {
    let before = tabs(world);
    window.types("\x11c");
    wait_until("the tab is there", || tabs(world) == before + 1);
}

const TAB_HOOK: &str =
    "[[events]]\non = \"tab.created\"\ncommand = [\"sh\", \"-c\", \"echo $APOLLO_TAB_ID\"]\n";

#[test]
fn a_change_without_a_hook_asks_nothing_about_hooks_and_a_hook_linked_since_runs() {
    let Some(mut world) = World::new("asks") else {
        return;
    };
    world.create_workspace();
    let real = world.core.clone();
    let line = put_line_between(&mut world);
    let window = Window::open_known(&world);
    let before = is_quiet(&line, &window);
    new_tab(&world, &window);
    new_tab(&world, &window);
    is_quiet(&line, &window);
    let asked = calls(&line, &window).split_off(before);
    assert!(
        asked.iter().any(|call| call == "doc.set apollo.layout"),
        "{asked:?}"
    );
    let about_hooks = asked.iter().filter(|call| call.contains("apollo.hooks"));
    assert_eq!(about_hooks.count(), 0, "{asked:?}");

    // One that is for something else changes nothing.
    world.core.clone_from(&real);
    let other = TAB_HOOK.replace("tab.created", "workspace.closed");
    link(&world, "example.other", &other);
    is_quiet(&line, &window);
    new_tab(&world, &window);
    is_quiet(&line, &window);
    let before = calls(&line, &window).len();
    new_tab(&world, &window);
    is_quiet(&line, &window);
    let asked = calls(&line, &window).split_off(before);
    assert!(
        !asked.iter().any(|call| call.contains("apollo.hooks")),
        "{asked:?}"
    );

    // The window hears a second later that there is a hook now.
    std::fs::write(line.join("late"), "1").unwrap();
    link(&world, "example.late", TAB_HOOK);
    new_tab(&world, &window);
    std::fs::remove_file(line.join("late")).unwrap();
    assert_eq!(events_of(&finished(&world, 1)), ["tab.created"]);
    new_tab(&world, &window);
    finished(&world, 2);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(events_of(&logs(&world)), ["tab.created"; 2]);
}

#[test]
fn no_hook_gets_lost_when_core_starts_again_or_the_line_breaks() {
    let Some(mut world) = World::new("anew") else {
        return;
    };
    world.create_workspace();
    let real = world.core.clone();
    let line = put_line_between(&mut world);
    let window = Window::open_known(&world);
    is_quiet(&line, &window);
    world.core.clone_from(&real);
    let core = || {
        let status = world.try_call("server.status", json!({})).ok()?;
        status["pid"].as_i64()
    };
    let carrier = line.join(format!("line-{}", window.child.process_id().unwrap()));
    let connection = || std::fs::read_to_string(&carrier).unwrap_or_default();
    let has_another = |old: &str| {
        wait_until(
            "the window has another line",
            || !matches!(connection(), now if now.is_empty() || now == old),
        );
    };
    let end_core = || {
        let (old, line) = (core().unwrap(), connection());
        // SAFETY: the core of this test, whose programs run on.
        assert_eq!(unsafe { libc::kill(old as i32, libc::SIGKILL) }, 0);
        wait_until("core is back", || core().is_some_and(|new| new != old));
        has_another(&line);
    };

    // Core knows nothing about hooks now, and somebody links one.
    end_core();
    link(&world, "example.anew", TAB_HOOK);
    new_tab(&world, &window);
    finished(&world, 1);
    end_core();
    new_tab(&world, &window);
    finished(&world, 2);

    // The hook goes and comes while the window has no line.
    works(&world, &["plugin", "unlink", "example.anew"]);
    is_quiet(&line, &window);
    new_tab(&world, &window);
    let old = connection();
    // SAFETY: the line of this window.
    unsafe { libc::kill(old.parse().unwrap(), libc::SIGSTOP) };
    link(&world, "example.anew", TAB_HOOK);
    // SAFETY: the same.
    unsafe { libc::kill(old.parse().unwrap(), libc::SIGKILL) };
    wait_until(
        "another line",
        || !matches!(connection(), now if now.is_empty() || now == old),
    );
    new_tab(&world, &window);
    finished(&world, 3);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(events_of(&logs(&world)), ["tab.created"; 3]);
}

/// Core needs up to three seconds after its start to say what runs in the terminal of the script.
#[test]
fn a_window_takes_keys_while_the_script_gets_its_hooks_and_no_hook_gets_lost() {
    let Some(mut world) = World::new("busy") else {
        return;
    };
    // Without a core: the window starts it.
    link(&world, "example.busy", TAB_HOOK);
    let line = put_line_between(&mut world);
    // It asks more than once.
    std::fs::write(line.join("busy"), "1.2").unwrap();
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    window.types("echo ty''ped\r");
    window.wait_for("typed");
    let asked = calls(&line, &window);
    assert!(
        asked.contains(&"terminal.get apollo-hooks".to_owned()),
        "{asked:?}"
    );
    assert!(script(&world).is_none(), "the script runs already");

    // The person leaves before the script has its hooks.
    window.types("\x11c");
    // A command of Apollo would give the script its hooks.
    wait_until("the tab is there", || {
        world.programs(&world.session).len() == 2
    });
    assert!(script(&world).is_none(), "the script runs already");
    window.hang_up().end();
    finished(&world, 1);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(events_of(&logs(&world)), ["tab.created"]);
}
