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
command = ["sh", "-c", "env"]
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
    let file = world.root.join("s/apollo-dev/sessions/acc-act/plugin-logs");
    assert_eq!(read_json(&file.join("example.act/1.json")), log);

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
    wait_until("the helper takes the hooks", || {
        let terminals = world.call("terminal.list", json!({}));
        let terminals = terminals["terminals"].as_array().unwrap();
        let helper = terminals
            .iter()
            .find(|one| one["labels"]["tui.helper"] == "1");
        let lease = world.call("doc.get", json!({"name": "apollo.lease.hooks"}));
        let holder = lease["value"]["holder"].as_str().unwrap_or_default();
        helper.is_some_and(|helper| holder.starts_with(&format!("{}-", helper["pid"])))
    });
    world.api("workspace.create", json!({"cwd": world.root}));
    wait_until("both hear it", || {
        subscribers
            .iter()
            .all(|one| one.names().contains(&"workspace_created".to_owned()))
    });
    wait_until("the hook runs", || count("workspace.created") >= 2);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(count("workspace.created"), 2);

    // The windows are gone, and the helper goes on.
    drop(windows);
    drop(subscribers);
    world.api("workspace.create", json!({"cwd": world.root}));
    wait_until("the helper runs the hook", || {
        count("workspace.created") >= 3
    });
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(count("workspace.created"), 3);
    assert_eq!(count("startup"), 1, "once for each start of core");
}

#[test]
fn hooks_run_in_the_process_that_has_their_lease() {
    let Some(world) = World::new("lease") else {
        return;
    };
    link(&world, "example.lease", HOOKS);
    // A process that is alive, but isn't Apollo: it takes the hooks, and none runs.
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 60_000;
    let take = |pid: u32, version: u64| {
        let holder = format!("{pid}-test");
        world.call(
            "doc.set",
            json!({"name": "apollo.lease.hooks", "version": version, "ephemeral": true,
                   "value": {"holder": holder, "epoch": 1, "expires_ms": expires}}),
        );
    };
    world.json(&["workspace", "list"]);
    take(std::process::id(), 0);
    world.api("workspace.create", json!({"cwd": world.root}));
    std::thread::sleep(std::time::Duration::from_secs(1));
    let events = |world: &World| -> Vec<Value> {
        let logs = logs(world).into_iter();
        logs.map(|mut log| log["event"].take()).collect()
    };
    assert_eq!(events(&world), [json!("startup")]);

    // The one who had them died without giving them back.
    let mut gone = world.command("true", &[]).spawn().unwrap();
    gone.wait().unwrap();
    take(gone.id(), 1);
    world.api("workspace.create", json!({"cwd": world.root}));
    finished(&world, 2);
    assert!(events(&world).contains(&json!("workspace.created")));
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
command = ["sh", "-c", "echo built > built.txt; env > env.txt"]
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

/// Keeps every command of a plugin from starting while this is there.
fn no_start(world: &World) -> std::fs::File {
    let state = world.root.join("s/apollo-dev/sessions");
    let runs = state.join(&world.session).join("plugin-logs");
    std::fs::create_dir_all(&runs).unwrap();
    let mut counter = std::fs::OpenOptions::new();
    let counter = counter.create(true).truncate(false).write(true);
    let counter = counter.open(runs.join(".next")).unwrap();
    counter.lock().unwrap();
    counter
}

/// Whether hooks wait for the process with this number.
fn waits_for(world: &World, pid: u32) -> bool {
    let hooks = world.call("doc.get", json!({"name": "apollo.hooks"}));
    let waiting = hooks["value"]["waiting"].as_object();
    waiting.into_iter().flatten().any(|(_, waiting)| {
        let owner = waiting["owner"].as_str().unwrap();
        owner.starts_with(&format!("{pid}-"))
    })
}

fn events_of(logs: &[Value]) -> Vec<&str> {
    logs.iter()
        .map(|log| log["event"].as_str().unwrap_or_default())
        .collect()
}

#[test]
fn a_hook_runs_although_the_process_that_had_it_died() {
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
    world.call("server.status", json!({}));

    // The first command on this core dies while it starts the start hook.
    let blocked = no_start(&world);
    let mut command = world.apollo(&["workspace", "list"]);
    let mut command = command.stdout(Stdio::null()).spawn().unwrap();
    wait_until("the start hooks wait", || waits_for(&world, command.id()));
    command.kill().unwrap();
    command.wait().unwrap();
    drop(blocked);
    world.json(&["workspace", "list"]);
    assert_eq!(events_of(&finished(&world, 1)), ["startup"]);

    // The helper dies while it starts a hook, and no window is open.
    let helper = helper_with_hooks(&world);
    let blocked = no_start(&world);
    create();
    assert!(waits_for(&world, helper as u32));
    // SAFETY: the helper of this test's own core.
    unsafe { libc::kill(helper, libc::SIGKILL) };
    drop(blocked);
    wait_until("the next command runs the hook", || {
        world.json(&["workspace", "list"]);
        count("workspace.created") == 1
    });

    // The next helper dies before it hears about a workspace, and a window is there.
    let window = Window::open_known(&world);
    let next = helper_with_hooks(&world);
    assert_ne!(next, helper);
    // SAFETY: as above.
    unsafe { libc::kill(next, libc::SIGSTOP) };
    create();
    assert!(waits_for(&world, next as u32));
    // SAFETY: as above.
    unsafe { libc::kill(next, libc::SIGKILL) };
    wait_until("another one runs its hooks", || {
        count("workspace.created") >= 2
    });
    assert_ne!(helper_with_hooks(&world), next, "there is a new helper");
    drop(window);
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(count("workspace.created"), 2);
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

/// The processes that carry the connection of this one to core.
fn connections(pid: i32) -> Vec<i32> {
    let list = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,args="])
        .output()
        .unwrap();
    let list = String::from_utf8_lossy(&list.stdout).into_owned();
    let found: Vec<i32> = list
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let one = words.next()?.parse().ok()?;
            let parent: i32 = words.next()?.parse().ok()?;
            (parent == pid && words.any(|word| word == "connect")).then_some(one)
        })
        .collect();
    assert!(!found.is_empty(), "{list}");
    found
}

#[test]
fn a_hook_runs_once_when_the_connection_breaks_while_it_starts() {
    let Some(world) = World::new("once") else {
        return;
    };
    let folder = link(
        &world,
        "example.once",
        r#"
[[events]]
on = "workspace.created"
command = ["sh", "-c", "echo ran >> runs"]
"#,
    );
    let runs = || {
        let runs = std::fs::read_to_string(folder.join("runs"));
        runs.unwrap_or_default().lines().count()
    };
    world.json(&["workspace", "list"]);
    let helper = helper_with_hooks(&world);
    let blocked = no_start(&world);
    world.api("workspace.create", json!({"cwd": world.root}));
    assert!(waits_for(&world, helper as u32));
    // Until the helper starts the hook, which has to wait.
    std::thread::sleep(std::time::Duration::from_secs(2));
    // Nobody can tell core any more that the hook ran.
    let connections = connections(helper);
    let list = world.core(&["server", "ls"]);
    let sessions = list["sessions"].as_array().unwrap();
    let session = sessions.iter().find(|one| one["state"] == "running");
    let core = session.unwrap()["pid"].as_i64().unwrap() as i32;
    // SAFETY: the core of this test, and the connections of its helper.
    let signal = |pid: i32, signal: i32| assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
    signal(core, libc::SIGSTOP);
    drop(blocked);
    wait_until("the hook runs", || runs() == 1);
    for connection in connections {
        signal(connection, libc::SIGKILL);
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    signal(core, libc::SIGCONT);
    wait_until("core hears that it ran", || {
        !waits_for(&world, helper as u32)
    });
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(runs(), 1);
    assert_eq!(
        helper_with_hooks(&world),
        helper,
        "it is still the same one"
    );
}

/// Waits until the helper runs the hooks, and gives its process.
fn helper_with_hooks(world: &World) -> i32 {
    let mut found = 0;
    wait_until("the helper takes the hooks", || {
        let terminals = world.call("terminal.list", json!({}));
        let terminals = terminals["terminals"].as_array().unwrap();
        let mut terminals = terminals.iter();
        let Some(helper) = terminals.find(|one| one["labels"]["tui.helper"] == "1") else {
            return false;
        };
        found = helper["pid"].as_i64().unwrap_or_default() as i32;
        let lease = world.call("doc.get", json!({"name": "apollo.lease.hooks"}));
        let holder = lease["value"]["holder"].as_str().unwrap_or_default();
        holder.starts_with(&format!("{found}-"))
    });
    found
}

#[test]
fn a_helper_that_died_twice_is_replaced() {
    let Some(world) = World::new("twice") else {
        return;
    };
    link(&world, "example.twice", HOOKS);
    let _window = Window::open_known(&world);
    let mut helpers = vec![helper_with_hooks(&world)];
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
        helpers.push(helper_with_hooks(&world));
    }
    helpers.sort_unstable();
    helpers.dedup();
    assert_eq!(helpers.len(), 3);
}

#[test]
fn hooks_hear_what_an_agent_did_while_there_was_no_helper() {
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
    let helper = helper_with_hooks(&world);
    report("pi");
    wait_until("the agent is known", || {
        world.run(&["agent", "get", &pane]).status.success()
    });
    report("working");
    wait_until("the hook runs", || heard() == ["working"]);
    wait_until("the next helper can know it", || {
        let agents = world.call("doc.get", json!({"name": "apollo.hooks"}));
        let agents = agents["value"]["agents"].as_object().cloned();
        agents.is_some_and(|agents| agents.values().any(|agent| agent["status"] == "working"))
    });
    // SAFETY: the helper of this test's own core.
    unsafe { libc::kill(helper, libc::SIGKILL) };
    report("blocked");
    wait_until("the next helper tells it", || heard().len() >= 2);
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
