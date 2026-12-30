//! Plugins of another machine, which has apollo-core and no Apollo: the real program on a real core
//! at both ends.
#![cfg(unix)]

use std::io::Write as _;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};

#[path = "support/computers.rs"]
mod computers;
use computers::*;

const HEAD: &str = "version = \"0.1.0\"\nmin_apollo_version = \"0.2.0\"\n";

/// Long enough for something that comes twice to be seen.
const QUIET: Duration = Duration::from_secs(2);

fn manifest(id: &str, more: &str) -> String {
    format!("id = \"{id}\"\nname = \"{id}\"\n{HEAD}\n{more}\n")
}

impl World {
    /// Runs a command for the other machine that must work, and gives the JSON it prints.
    fn there(&self, args: &[&str]) -> Value {
        self.json(&[&["--machine", "office"], args].concat())
    }

    fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Makes a plugin on the other machine and links it. Gives its folder.
    fn link_there(&self, id: &str, more: &str) -> PathBuf {
        let file = self.write(
            &format!("there/h/plugins/{id}/apollo-plugin.toml"),
            &manifest(id, more),
        );
        let folder = file.parent().unwrap().canonicalize().unwrap();
        let linked = self.there(&["plugin", "link", folder.to_str().unwrap()]);
        assert_eq!(linked["result"]["plugin"]["plugin_id"], id, "{linked}");
        folder
    }

    fn logs_there(&self) -> Vec<Value> {
        let logs = self.there(&["plugin", "log", "list", "--limit", "200"]);
        logs["result"]["logs"].as_array().unwrap().clone()
    }

    /// The runs of the other machine, once `count` of them are over.
    #[track_caller]
    fn finished(&self, count: usize) -> Vec<Value> {
        let end = std::time::Instant::now() + PATIENCE;
        loop {
            let logs = self.logs_there();
            let over = logs.iter().filter(|log| log["status"] != "running");
            if over.count() >= count {
                return logs;
            }
            let in_time = std::time::Instant::now() < end;
            assert!(in_time, "not {count} are over: {logs:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Runs a command of core on the other machine.
    fn core_there(&self, args: &[&str]) -> Value {
        let mut core = self.command("there", "apollo-core");
        let output = core.arg("--json").args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap_or_default()
    }

    /// Asks core on the other machine, and gives the whole answer.
    fn ask_there(&self, method: &str, params: Value) -> Value {
        let mut core = self.command("there", "apollo-core");
        core.arg("connect").stdin(Stdio::piped());
        let mut core = core.stdout(Stdio::piped()).spawn().unwrap();
        let ask = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let mut input = core.stdin.take().unwrap();
        input.write_all(format!("{ask}\n").as_bytes()).unwrap();
        drop(input);
        let output = core.wait_with_output().unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Whether core here may connect to the other machine. Without it, this computer is away.
    fn connected(&self, yes: bool) {
        let machines = self.json(&["machine", "list", "--json"]);
        let id = machines[0]["id"].as_str().unwrap();
        self.says(&["machine", if yes { "enable" } else { "disable" }, id]);
    }

    /// Ends core on the other machine at once, and with `all` also the programs that hold its
    /// terminals, as when the computer goes down. The next look starts it.
    fn kill_core_there(&self, all: bool) {
        let sessions = self.core_there(&["server", "ls"]);
        let sessions = sessions["sessions"].as_array().unwrap();
        let pids = sessions.iter().filter_map(|one| one["pid"].as_i64());
        let mut ended: Vec<_> = pids.map(|pid| pid as i32).collect();
        let list = std::process::Command::new("ps")
            .args(["-axo", "pid=,command="])
            .output()
            .unwrap();
        let list = String::from_utf8_lossy(&list.stdout).into_owned();
        let folder = self.path("there/r").display().to_string();
        let holders = list.lines().filter(|line| line.contains(&folder));
        let holders = holders.map(|line| line.split_whitespace().next().unwrap());
        let holders: Vec<i32> = holders.map(|pid| pid.parse().unwrap()).collect();
        assert!(!ended.is_empty() && !holders.is_empty(), "{list}");
        if all {
            ended.extend(holders);
        }
        for pid in ended {
            // SAFETY: a program that this test started, by its number.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        self.core_there(&["ls"]);
    }

    /// The terminals there in which the hooks run without a window.
    fn followers(&self) -> Vec<Value> {
        let mut terminals = self.panes("there");
        terminals.retain(|one| one["name"] == "apollo-hooks");
        terminals
    }
}

fn of(logs: &[Value], event: &str) -> Vec<Value> {
    let mut logs = logs.to_vec();
    logs.retain(|log| log["event"] == event);
    logs
}

#[test]
fn a_plugin_lives_and_acts_on_the_other_machine() {
    let Some(world) = World::new("pl-act") else {
        return;
    };
    world.add_machine();
    world.link(world.core.join("apollo-core"), "there", "apc");
    let folder = world.link_there(
        "example.far",
        r#"
[[startup]]
command = ["sh", "-c", "echo begun"]
[[actions]]
id = "show"
title = "Show"
command = ["./show.sh", "a b", "$HOME"]
[[actions]]
id = "old"
title = "Call Apollo"
command = ["sh", "-c", "\"$APOLLO_BIN_PATH\" workspace list"]
[[actions]]
id = "leave"
title = "Leave something"
command = ["sh", "-c", "echo said; (sleep 3; echo later; touch done) &"]
[[panes]]
id = "view"
title = "View"
placement = "tab"
command = ["sh", "-c", "env >env.new; mv env.new env; exec cat"]
[[events]]
on = "workspace.created"
command = ["sh", "-c", "echo $APOLLO_WORKSPACE_ID $APOLLO_PLUGIN_ID"]
"#,
    );
    let script = folder.join("show.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\necho \"$1|$2|$HOME|$PWD|$APOLLO_PLUGIN_ACTION_ID\"\necho \"$APOLLO_PLUGIN_STATE_DIR\" >&2\n\
         apc ls >/dev/null && exit 3\n",
    )
    .unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&script, mode).unwrap();

    // Its list and its folders are there, and this computer has none of them.
    let registry = "c/apollo-dev/plugins/registry.json";
    assert!(world.path("there").join(registry).exists());
    assert!(!world.path("here").join(registry).exists());
    let here = world.json(&["plugin", "list", "--json"]);
    assert_eq!(here["result"]["plugins"], json!([]));
    let there = world.there(&["plugin", "list", "--json"]);
    let root = &there["result"]["plugins"][0]["plugin_root"];
    assert_eq!(root.as_str(), folder.to_str());

    // The start hooks of a new plugin run when core starts again.
    world.core_there(&["server", "stop"]);
    let home = world.path("there/h").canonicalize().unwrap();
    let made = world.there(&["workspace", "create", "--cwd", home.to_str().unwrap()]);
    let workspace = made["result"]["workspace"]["workspace_id"]
        .as_str()
        .unwrap();
    let logs = world.finished(2);
    let created = of(&logs, "workspace.created");
    assert_eq!(created.len(), 1, "{logs:?}");
    assert_eq!(created[0]["stdout"], format!("{workspace} example.far\n"));
    assert_eq!(of(&logs, "startup").len(), 1, "{logs:?}");

    let ran = world.there(&["plugin", "action", "invoke", "show"]);
    let id = &ran["result"]["log"]["log_id"];
    let logs = world.finished(3);
    let log = logs.iter().find(|log| log["log_id"] == *id).unwrap();
    assert_eq!(
        (&log["exit_code"], &log["status"]),
        (&json!(3), &json!("failed"))
    );
    let home = world.path("there/h").display().to_string();
    let said = format!("a b|$HOME|{home}|{}|show\n", folder.display());
    assert_eq!(log["stdout"], said);
    let state = world.path("there/s/apollo-dev/plugins/example.far");
    assert_eq!(log["stderr"], format!("{}\n", state.display()));
    assert!(state.is_dir());

    // What an old plugin calls says what to do instead.
    world.there(&["plugin", "action", "invoke", "old"]);
    let logs = world.finished(4);
    let log = logs.last().unwrap();
    assert_eq!(log["exit_code"], 127);
    let said = log["stderr"].as_str().unwrap();
    assert!(said.contains("plugins here use apc"), "{said}");

    // What a command leaves behind goes on, and its run is over.
    world.there(&["plugin", "action", "invoke", "leave"]);
    let logs = world.finished(5);
    let log = logs.last().unwrap();
    assert_eq!(log["stdout"], "said\n");
    wait("the rest goes on", || {
        folder.join("done").exists().then_some(())
    });
    assert_eq!(world.logs_there().last(), Some(log));

    let pane = ["--plugin", "example.far", "--entrypoint", "view"];
    let opened = world.there(&[&["plugin", "pane", "open"], &pane[..]].concat());
    let info = &opened["result"]["plugin_pane"];
    assert_eq!(info["plugin_id"], "example.far", "{opened}");
    let variables = wait("the pane begins", || {
        std::fs::read_to_string(folder.join("env")).ok()
    });
    for line in [
        format!("HOME={home}"),
        format!("APOLLO_PLUGIN_ROOT={}", folder.display()),
        format!("APOLLO_PLUGIN_STATE_DIR={}", state.display()),
    ] {
        assert!(
            variables.lines().any(|one| one == line),
            "{line}: {variables}"
        );
    }
    let of_this_computer = world.path("here").display().to_string();
    assert!(!variables.contains(&of_this_computer), "{variables}");
    let program = variables
        .lines()
        .find_map(|line| line.strip_prefix("APOLLO_BIN_PATH="));
    let program = Path::new(program.unwrap());
    assert!(program.starts_with(world.path("there").canonicalize().unwrap()) && program.exists());

    let gone = world.there(&["plugin", "unlink", "example.far"]);
    assert_eq!(gone["result"]["removed"], true);
    let there = world.there(&["plugin", "list", "--json"]);
    assert_eq!(there["result"]["plugins"], json!([]));
    assert_eq!(world.followers(), Vec::<Value>::new());
}

#[test]
fn a_plugin_from_github_is_installed_updated_and_removed_there() {
    let Some(world) = World::new("pl-git") else {
        return;
    };
    world.add_machine();
    let source = world.path("there/h/source");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&source)
            .env_clear()
            .envs(world.environment("there"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    // Only the other computer can reach it.
    let config = format!(
        "[user]\n    name = a\n    email = a@example.com\n\
         [url \"file://{}\"]\n    insteadOf = https://github.com/example/far.git\n",
        source.display()
    );
    world.write("there/h/.gitconfig", &config);
    let publish = |version: &str, build: &str| {
        let text = manifest("example.far", &format!("[[build]]\ncommand = {build}"));
        let text = text.replace("0.1.0", version);
        world.write("there/h/source/apollo-plugin.toml", &text);
        if !source.join(".git").exists() {
            git(&["init", "--quiet"]);
        }
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", version]);
    };
    fn office<'a>(args: &[&'a str]) -> Vec<&'a str> {
        [&["--machine", "office", "plugin"], args].concat()
    }
    let installed = || {
        let list = world.there(&["plugin", "list", "--json"]);
        list["result"]["plugins"].as_array().unwrap().clone()
    };
    let installations = world.path("there/c/apollo-dev/plugins/installations");
    let left = || -> Vec<PathBuf> {
        let folders = |path: &Path| -> Vec<PathBuf> {
            let folders = std::fs::read_dir(path).into_iter().flatten().flatten();
            folders.map(|folder| folder.path()).collect()
        };
        folders(&installations)
            .iter()
            .flat_map(|plugin| folders(plugin))
            .collect()
    };

    publish("0.1.0", r#"["sh", "-c", "echo no >&2; exit 4"]"#);
    let said = world.fails(&office(&["install", "example/far", "--yes"]));
    assert!(
        said.contains("exit status: 4") && said.contains("no\n"),
        "{said}"
    );
    assert_eq!((installed().len(), left().len()), (0, 0));
    let said = world.fails(&office(&["install", "example/nothing", "--yes"]));
    assert!(said.contains("git failed"), "{said}");

    publish("0.1.0", r#"["sh", "-c", "pwd >built"]"#);
    let said = world.says(&office(&["install", "example/far", "--yes"]));
    assert!(said.contains("Installed example.far"), "{said}");
    let first = installed().remove(0);
    let root = PathBuf::from(first["plugin_root"].as_str().unwrap());
    assert!(
        root.starts_with(installations.canonicalize().unwrap()),
        "{first}"
    );
    assert!(root.join("built").exists());
    assert_eq!(first["source"]["kind"], "github");
    let said = world.says(&office(&["update", "--yes"]));
    assert!(said.contains("already up to date"), "{said}");

    // Another session there has a program in its folder.
    let other = |args: &[&str]| {
        let mut core = world.command("there", "apollo-core");
        core.env("APC_SESSION", "acr-pl-other").arg("--json");
        let output = core.args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    let folder = root.to_str().unwrap();
    other(&[
        "run", "--bg", "--name", "uses", "--cwd", folder, "sleep", "300",
    ]);

    publish("0.2.0", r#"["true"]"#);
    world.says(&office(&["update", "example.far", "--yes"]));
    let second = installed().remove(0);
    assert_eq!(second["version"], "0.2.0");
    assert_eq!(left().len(), 2, "that program needs the old one");
    other(&["kill", "uses"]);
    publish("0.3.0", r#"["true"]"#);
    world.says(&office(&["update", "example.far", "--yes"]));
    assert_eq!(left().len(), 1, "nothing uses the old ones");
    world.says(&office(&["uninstall", "example.far"]));
    assert_eq!(installed().len(), 0);
    let here = world.path("here/c/apollo-dev/plugins");
    assert!(!here.exists(), "nothing of it is on this computer");
}

const AGENT_HOOKS: &str = r#"
[[events]]
on = "pane.agent_detected"
command = ["sh", "-c", "echo $APOLLO_PANE_ID"]
[[events]]
on = "pane.agent_status_changed"
command = ["sh", "-c", "echo \"$APOLLO_PLUGIN_EVENT_JSON\""]
[[events]]
on = "pane.exited"
command = ["sh", "-c", "echo $APOLLO_PANE_ID"]
"#;

#[test]
fn hooks_run_there_once_with_and_without_a_window() {
    let Some(world) = World::new("pl-hook") else {
        return;
    };
    world.add_machine();
    assert_eq!(world.followers().len(), 0);
    world.link_there("example.hook", AGENT_HOOKS);
    let follower = world.followers();
    assert_eq!(follower.len(), 1);
    let address = follower[0]["address"].as_str().unwrap();
    // A newer client started it: this one leaves it alone. One of an older client goes.
    for (version, stays) in [("99", true), ("0", false)] {
        world.core_there(&["label", address, &format!("apollo.hooks={version}")]);
        world.there(&["workspace", "list"]);
        let now = world.followers();
        assert_eq!(now.len(), 1);
        assert_eq!(now[0]["address"] == address, stays, "{version}");
    }
    let follower = world.followers();
    // Nobody looks at the second workspace: the first one is in front.
    world.there(&["workspace", "create", "--label", "front"]);
    let made = world.there(&["workspace", "create", "--label", "far"]);
    let root = &made["result"]["root_pane"];
    let pane = root["pane_id"].as_str().unwrap();
    let terminal = root["terminal_id"].as_str().unwrap();
    let terminal = terminal.rsplit('/').next().unwrap().to_owned();
    let report = |state: &str| {
        let args = ["report", state, "--terminal", &terminal, "--app", "claude"];
        world.core_there(&args);
    };
    let statuses = || -> Vec<String> {
        of(&world.logs_there(), "pane.agent_status_changed")
            .iter()
            .filter_map(|log| serde_json::from_str::<Value>(log["stdout"].as_str()?).ok())
            .map(|event| {
                assert_eq!(event["data"]["pane_id"], pane, "{event}");
                event["data"]["agent_status"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    let heard = |expected: &[&str]| {
        wait(&format!("hooks hear {expected:?}"), || {
            (statuses().len() >= expected.len()).then_some(())
        });
        std::thread::sleep(QUIET);
        assert_eq!(statuses(), expected);
    };

    // An agent that says how it is when this test says so.
    let agent = "#!/bin/sh\nwhile read -r word; do [ \"$word\" != quit ] || exit; done\n";
    world.program("there/bin/claude", agent);
    let types = |text: &str| world.says(&["--machine", "office", "pane", "run", pane, text]);
    types("claude");
    wait("the agent runs", || {
        let programs = world.core_there(&["ps", &terminal]).to_string();
        programs.contains("bin/claude").then_some(())
    });

    // No window is open. The helper here runs them.
    std::thread::sleep(QUIET);
    for state in ["working", "blocked", "working", "idle"] {
        report(state);
    }
    heard(&["working", "blocked", "working", "done"]);

    // A window for that machine is open, and its helper takes over.
    // The list of machines is on the screen from the start.
    for app in ["apollo", "apollo-dev"] {
        let config = world.path("here/c").join(app).join("config.toml");
        let config_text = "onboarding = false\n[ui]\nsidebar_start_collapsed = false\n";
        std::fs::write(config, config_text).unwrap();
    }
    let mut window = world.window(&[]);
    window.sees("office");
    let holder = || {
        let lease = world.ask_there("doc.get", json!({"name": "apollo.lease.hooks"}));
        lease["result"]["value"]["expires_ms"].as_u64().unwrap_or(0)
    };
    wait("the helper runs the hooks", || (holder() > 0).then_some(()));
    report("working");
    report("blocked");
    heard(&[
        "working", "blocked", "working", "done", "working", "blocked",
    ]);

    // It is closed, and the helper goes on.
    window.child.kill().unwrap();
    window.child.wait().unwrap();
    report("working");
    heard(&[
        "working", "blocked", "working", "done", "working", "blocked", "working",
    ]);

    // This computer is away: the script goes on where the helper was.
    world.connected(false);
    // The script waits as long as the helper could come back.
    std::thread::sleep(Duration::from_secs(25));
    for state in ["blocked", "working", "idle", "working"] {
        report(state);
    }
    std::thread::sleep(QUIET);
    world.connected(true);
    heard(&[
        "working", "blocked", "working", "done", "working", "blocked", "working", "blocked",
        "working", "done", "working",
    ]);
    assert_eq!(of(&world.logs_there(), "pane.agent_detected").len(), 1);
    assert_eq!(world.followers()[0]["address"], follower[0]["address"]);

    // The end of the program is told once, though the next command closes its pane.
    types("quit");
    types("exit");
    wait("hooks hear of the end", || {
        let logs = world.logs_there();
        (!of(&logs, "pane.exited").is_empty()).then_some(())
    });
    world.there(&["workspace", "list"]);
    std::thread::sleep(QUIET);
    let ends = of(&world.logs_there(), "pane.exited");
    assert_eq!(ends.len(), 1, "{ends:?}");
    assert_eq!(ends[0]["stdout"], format!("{pane}\n"));

    // Nobody needs the script any more.
    world.there(&["plugin", "disable", "example.hook"]);
    assert_eq!(world.followers().len(), 0);
}

/// A session begins, and nobody else is there. A process that died left others.
#[test]
fn hooks_that_nobody_else_runs_run_there() {
    let Some(world) = World::new("pl-left") else {
        return;
    };
    world.add_machine();
    // This one can't start anything, and comes before the other.
    let bad = "[[startup]]\ncommand = [\"true\"]\n[[events]]\non = \"tab.renamed\"\ncommand = [\"true\"]\n";
    world.link_there("example.bad", bad);
    let config = world.path("there/c/apollo-dev/plugins/config/example.bad");
    let _ = std::fs::remove_dir_all(&config);
    std::fs::write(&config, "a file").unwrap();
    world.link_there(
        "example.left",
        r#"
[[startup]]
command = ["sh", "-c", "echo $APOLLO_PLUGIN_EVENT"]
[[events]]
on = "tab.renamed"
command = ["sh", "-c", "printf %s \"$APOLLO_PLUGIN_EVENT_JSON\"; echo $APOLLO_TAB_ID >&2"]
"#,
    );
    let follower = world.followers();
    assert_eq!(follower.len(), 1);

    world.connected(false);
    // The computer goes down: core comes back with the terminals it keeps.
    world.kill_core_there(true);
    let folder = format!("there/s/apollo.plugins/sessions/{}/runs", world.session);
    let run = |number: u32, file: &str| {
        let file = world.path(&format!("{folder}/{number}/{file}"));
        std::fs::read_to_string(file).ok()
    };
    wait("the start hook runs without Apollo", || {
        (run(1, "code")? == "0\n").then_some(())
    });
    assert_eq!(run(1, "out").unwrap(), "startup\n");

    // Core crashes and the programs live on, so nothing begins. When a program began is only known
    // to the second.
    std::thread::sleep(QUIET);
    let program = |world: &World| world.panes("there").len() + world.followers().len();
    assert_eq!(program(&world), 2);
    world.kill_core_there(false);
    wait("somebody looked whether a session begins", || {
        let hooks = world.ask_there("doc.get", json!({"name": "apollo.hooks"}));
        (hooks["result"]["value"]["started"] == true).then_some(())
    });
    std::thread::sleep(QUIET);
    assert!(run(2, "about").is_none());
    assert_eq!(world.followers()[0]["address"], follower[0]["address"]);

    // The owner of a hook is on another computer, so only time tells that it is gone.
    let event = |tab: &str| {
        json!({"event": "tab_renamed", "data": {
            "type": "tab_renamed", "tab_id": tab, "workspace_id": "w7", "label": "a \"b\" \\ c\nd é",
        }})
    };
    let waiting = |owner: &str, layout: u64, tab: &str| json!({"owner": owner, "teller": owner, "since_ms": 1, "layout": layout, "event": event(tab)});
    let hooks = world.ask_there("doc.get", json!({"name": "apollo.hooks"}));
    assert_eq!(hooks["result"]["value"]["waiting"], json!({}));
    // Somebody started this one, and died before it was noted as over.
    let mark = format!("004-{}-0", run(1, "plugin").unwrap().trim());
    let marks = world.path(&format!("{folder}/../once"));
    symlink("1", marks.join(mark)).unwrap();
    let left = json!({"started": true, "waiting": {
        "001": waiting("77-a.gone", 0, "w7:t1"),
        // The layout never got its change.
        "002": waiting("script", 9999, "w7:t2"),
        "003": waiting("script", 0, "w7:t3"),
        "004": waiting("script", 0, "w7:t4"),
    }});
    let version = &hooks["result"]["version"];
    let write =
        json!({"name": "apollo.hooks", "ephemeral": true, "version": version, "value": left});
    world.ask_there("doc.set", write);
    for (number, tab) in [(2, "w7:t3"), (3, "w7:t1")] {
        let end = std::time::Instant::now() + Duration::from_secs(100);
        while run(number, "code").is_none() {
            assert!(std::time::Instant::now() < end, "no hook for {tab}");
            std::thread::sleep(Duration::from_millis(100));
        }
        let heard: Value = serde_json::from_str(&run(number, "out").unwrap()).unwrap();
        assert_eq!(heard, event(tab));
        assert_eq!(run(number, "err").unwrap(), format!("{tab}\n"));
    }
    wait("they are noted as over", || {
        let hooks = world.ask_there("doc.get", json!({"name": "apollo.hooks"}));
        (hooks["result"]["value"]["waiting"] == json!({})).then_some(())
    });

    // The script dies twice in a short time, so core puts a shell in its place.
    let script = || {
        let follower = world.followers();
        let mut core = world.command("there", "apollo-core");
        let core = core.args(["--json", "ps", follower.first()?["address"].as_str()?]);
        // Core has no answer while the program is gone.
        let programs: Value = serde_json::from_slice(&core.output().unwrap().stdout).ok()?;
        let programs = programs["processes"].as_array()?.clone();
        let of_script = |one: &&Value| one["argv"].to_string().contains("follow");
        let programs: Vec<_> = programs.iter().filter(of_script).collect();
        // It has parts that are processes with the same words. This is the one that has the others.
        let is_part = |one: &Value| programs.iter().any(|all| all["pid"] == one["parent"]);
        let script = programs.iter().find(|one| !is_part(one))?;
        script["pid"].as_i64().map(|pid| pid as i32)
    };
    let mut deaths = 0;
    let mut pid = Some(wait("the script", script));
    while let Some(now) = pid {
        deaths += 1;
        // Core gives it another chance when it lived for ten seconds.
        assert!(deaths < 6, "core starts it again and again");
        // SAFETY: a program that this test started, by its number.
        unsafe { libc::kill(now, libc::SIGKILL) };
        wait("it is gone", || (script() != Some(now)).then_some(()));
        std::thread::sleep(QUIET);
        pid = script();
    }
    world.connected(true);
    world.there(&["workspace", "list"]);
    assert!(script().is_some(), "the next command repairs it");
    std::thread::sleep(QUIET);
    let logs = world.logs_there();
    assert_eq!(logs.len(), 3, "{logs:?}");
}

/// Each reads the list, adds its own and writes all of it.
#[test]
fn plugins_that_several_link_at_the_same_moment_are_all_there() {
    let Some(world) = World::new("pl-many") else {
        return;
    };
    world.add_machine();
    let ids: Vec<_> = (0..8)
        .map(|number| format!("example.many{number}"))
        .collect();
    let hook = "[[events]]\non = \"workspace.created\"\ncommand = [\"true\"]\n";
    let links: Vec<_> = ids
        .iter()
        .map(|id| {
            let path = format!("there/h/plugins/{id}/apollo-plugin.toml");
            let file = world.write(&path, &manifest(id, hook));
            let folder = file.parent().unwrap().canonicalize().unwrap();
            let mut link = world.command("here", "apollo");
            link.args(["--machine", "office", "plugin", "link"])
                .arg(folder);
            link.stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for link in links {
        let output = link.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let list = world.there(&["plugin", "list", "--json"]);
    let list = list["result"]["plugins"].as_array().unwrap();
    let mut linked: Vec<_> = list
        .iter()
        .map(|one| one["plugin_id"].as_str().unwrap())
        .collect();
    linked.sort_unstable();
    assert_eq!(linked, ids);
    // Their hooks are all in the list of the script too, once each.
    world.there(&["workspace", "create"]);
    let mut ran: Vec<_> = of(&world.finished(8), "workspace.created")
        .iter()
        .map(|log| log["plugin_id"].as_str().unwrap().to_owned())
        .collect();
    ran.sort_unstable();
    assert_eq!(ran, ids);
}

#[test]
fn at_most_32_commands_of_plugins_run_there_at_once() {
    let Some(world) = World::new("pl-most") else {
        return;
    };
    world.add_machine();
    world.link_there(
        "example.most",
        "[[actions]]\nid = \"go\"\ntitle = \"Go\"\ncommand = [\"true\"]\n",
    );
    // This test stands for 32 commands that go on.
    let me = std::process::id().to_string();
    // When it began, as the script there notes it.
    let since = match std::fs::read_to_string(format!("/proc/{me}/stat")) {
        Ok(stat) => {
            let after_name = stat.rsplit(") ").next().unwrap();
            after_name.split(' ').nth(19).unwrap().to_owned()
        }
        Err(_) => {
            let ps = std::process::Command::new("ps")
                .args(["-o", "lstart=", "-p", &me])
                .env("LC_ALL", "C")
                .env("TZ", "UTC0")
                .output()
                .unwrap();
            String::from_utf8(ps.stdout).unwrap()
        }
    };
    let runs = format!("there/s/apollo.plugins/sessions/{}/runs", world.session);
    for number in 1..=32 {
        let run = format!("{runs}/{number}");
        world.write(
            &format!("{run}/pid"),
            &format!("{me}\n{}\n", since.trim_end()),
        );
        world.write(&format!("{run}/plugin"), "example.other\n");
    }
    let invoke = ["--machine", "office", "plugin", "action", "invoke", "go"];
    let refused = world.run(&invoke);
    let said = format!("{refused:?}");
    assert!(said.contains("plugin_command_limit_reached"), "{said}");
    std::fs::write(world.path(&format!("{runs}/7/code")), "0\n").unwrap();
    world.says(&invoke);
    let logs = world.finished(2);
    let states: Vec<_> = logs
        .iter()
        .map(|log| log["status"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["failed", "succeeded"], "{logs:?}");
}
