//! The commands about core and its sessions, with the real program on a real core.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::Duration;

use serde_json::{json, Value};

#[path = "support/world.rs"]
mod world;
use world::{wait_until, Window, World};

fn ends(child: &mut Child) -> std::process::ExitStatus {
    let mut status = None;
    wait_until("the program ends", || {
        status = child.try_wait().unwrap();
        status.is_some()
    });
    status.unwrap()
}

fn error_of(said: &str) -> Value {
    let answer: Value = serde_json::from_str(said).unwrap_or_else(|_| panic!("{said}"));
    answer["error"]["code"].clone()
}

#[test]
fn api_call_prints_the_answer_or_the_error_of_a_method() {
    let Some(world) = World::new("call") else {
        return;
    };
    let folder = world.root.to_str().unwrap();
    let made = world.json(&[
        "api",
        "call",
        "workspace.create",
        &json!({"cwd": folder, "label": "by script"}).to_string(),
    ]);
    assert_eq!(made["result"]["type"], "workspace_created");
    assert_eq!(made["result"]["workspace"]["label"], "by script");
    // Another process answers about the pane that the first one made.
    let pane = json!({"pane_id": made["result"]["root_pane"]["pane_id"]}).to_string();
    let edges = world.json(&["api", "call", "pane.edges", &pane]);
    assert_eq!(edges["result"]["type"], "pane_edges", "{edges}");
    let listed = world.json(&["api", "call", "session.snapshot"]);
    let workspaces = listed["result"]["snapshot"]["workspaces"]
        .as_array()
        .unwrap();
    assert_eq!(workspaces.len(), 1, "{listed}");

    let (code, said) = world.fails(&["api", "call", "pane.edges", r#"{"pane_id":"w99:p1"}"#]);
    assert_eq!((code, error_of(&said)), (1, json!("pane_not_found")));
    let (code, said) = world.fails(&["api", "call", "workspace.get"]);
    assert_eq!((code, error_of(&said)), (1, json!("invalid_request")));
    for inner in ["ping", "client_shell.surface.set"] {
        let (code, said) = world.fails(&["api", "call", inner]);
        assert_eq!(
            (code, error_of(&said)),
            (1, json!("unknown_method")),
            "{inner}"
        );
    }
    for wrong in [
        &["api", "call"][..],
        &["api", "call", "workspace.list", "{"],
        &["api", "call", "events.subscribe"],
    ] {
        assert_eq!(world.fails(wrong).0, 2, "{wrong:?}");
    }

    for wrong in ["123", "[]", "null"] {
        let (code, said) = world.fails(&["api", "call", "server.stop", wrong]);
        assert_eq!(
            (code, error_of(&said)),
            (1, json!("invalid_request")),
            "{wrong}"
        );
        assert_eq!(world.state(&world.session), "running", "{wrong}");
    }
    let stopped = world.json(&["api", "call", "server.stop"]);
    assert_eq!(stopped["result"]["type"], "ok");
    assert_eq!(world.state(&world.session), "stopped");
    let (code, said) = world.fails(&["api", "call", "server.stop"]);
    assert_eq!((code, error_of(&said)), (1, json!("server_stop_failed")));
}

#[test]
fn api_subscribe_runs_until_its_output_closes() {
    let Some(world) = World::new("subs") else {
        return;
    };
    let subscribe = |params: &[&str]| {
        world
            .apollo(&[&["api", "subscribe"], params].concat())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut events = subscribe(&[]);
    let mut output = BufReader::new(events.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let first: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(first["result"]["type"], "subscription_started");
    world.create_workspace();
    line.clear();
    while !line.contains("workspace_created") && !line.contains("workspace.created") {
        line.clear();
        assert_ne!(output.read_line(&mut line).unwrap(), 0, "the events ended");
        let _: Value = serde_json::from_str(&line).unwrap();
    }
    drop(output);
    assert!(
        ends(&mut events).success(),
        "nothing happened, but nobody listens"
    );

    let mut wrong = subscribe(&[r#"{"subscriptions":[{"type":"nothing"}]}"#]);
    assert_eq!(ends(&mut wrong).code(), Some(1));
    let mut said = String::new();
    wrong
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .unwrap();
    assert_eq!(error_of(&said), "invalid_request");

    let mut stopped = subscribe(&[]);
    let mut output = BufReader::new(stopped.stdout.take().unwrap());
    output.read_line(&mut line).unwrap();
    // SAFETY: the process is the one that was just started, and nobody waited for it yet.
    unsafe { libc::kill(stopped.id() as i32, libc::SIGINT) };
    assert_eq!(ends(&mut stopped).code(), Some(130), "it ends by itself");

    // A core that ends takes the subscription along, which must not start it again.
    let mut events = subscribe(&[]);
    let mut output = BufReader::new(events.stdout.take().unwrap());
    output.read_line(&mut line).unwrap();
    assert!(world.run(&["server", "stop"]).status.success());
    assert_eq!(ends(&mut events).code(), Some(1));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(world.state(&world.session), "stopped");
}

#[test]
fn status_and_about_look_and_start_nothing() {
    let Some(world) = World::new("look") else {
        return;
    };
    let status = world.json(&["status", "--json"]);
    assert_eq!(status["server"]["status"], "not_running");
    assert_eq!(status["client"]["session"], world.session.as_str());
    let about = world.json(&["about", "--json"]);
    assert_eq!(about["connection"], "Offline");
    assert!(about["panes"].is_null() && about["server_version"].is_null());
    assert!(world.run(&["plugin", "list"]).status.success());
    assert_eq!(
        world.state(&world.session),
        Value::Null,
        "one of them started core"
    );

    let started = world.run(&["server"]);
    let said = String::from_utf8(started.stdout).unwrap();
    assert!(
        said.starts_with("apollo-core ") && said.contains(&world.session),
        "{said}"
    );
    let core = world.core(&["server", "status"]);
    let status = world.json(&["status", "server", "--json"]);
    assert_eq!(status["status"], "running");
    assert_eq!(status["version"], core["version"]);
    assert_eq!(status["endpoint_compatible"], true);
    assert_eq!(status["restart_needed"], false);
    assert_eq!(status["server_binary_stale"], false);
    let socket = status["socket"].as_str().unwrap();
    assert!(socket.starts_with(world.root.to_str().unwrap()), "{socket}");
    let about = world.json(&["about", "--json"]);
    assert_eq!(about["connection"], "Local");
    assert_eq!(about["server_version"], core["version"]);
    assert_eq!(about["version_mismatch"], false);
    assert_eq!(about["protocol_compatible"], true);
    assert!(about["panes"].is_number(), "{about}");
}

#[test]
fn server_stop_ends_what_apollo_runs_and_leaves_the_rest() {
    let Some(world) = World::new("stop") else {
        return;
    };
    let (code, said) = world.fails(&["server", "stop"]);
    assert_eq!(code, 1);
    assert_eq!(
        said,
        format!("apollo: session {} is not running\n", world.session)
    );

    let ours = world.create_workspace();
    let popup = world.core(&["run", "--bg", "--label", "tui.popup=1", "sleep", "300"]);
    let other = world.start_other();
    let stopped = world.run(&["server", "stop"]);
    assert!(
        stopped.status.success() && stopped.stdout.is_empty(),
        "{stopped:?}"
    );
    let said = String::from_utf8(stopped.stderr).unwrap();
    let command = format!("apollo --session {} server stop --all", world.session);
    assert!(
        said.contains("1 terminal of other programs") && said.contains(&command),
        "{said}"
    );

    assert_eq!(
        world.terminal(&ours)["waiting"],
        true,
        "a pane comes back later"
    );
    assert_eq!(world.terminal(&other)["waiting"], false);
    let all = world.call("terminal.list", json!({"all": true}));
    let all = all["terminals"].as_array().unwrap();
    assert!(
        all.iter().all(|one| one["address"] != popup["address"]),
        "{all:?}"
    );
    assert_eq!(world.state(&world.session), "running");

    let stopped = world.run(&["server", "stop", "--all"]);
    assert!(stopped.status.success(), "{stopped:?}");
    let said = String::from_utf8(stopped.stderr).unwrap();
    assert!(said.contains(&format!("{other} (sleep 300)")), "{said}");
    assert_eq!(world.state(&world.session), "stopped");
}

#[test]
fn server_stop_ends_core_when_only_apollo_runs_there() {
    let Some(world) = World::new("alone") else {
        return;
    };
    let ours = world.create_workspace();
    let version = world.call(
        "doc.set",
        json!({"name": "tui.test", "value": 1, "version": 0}),
    );
    let stopped = world.run(&["server", "stop"]);
    assert!(
        stopped.status.success() && stopped.stderr.is_empty(),
        "{stopped:?}"
    );
    assert_eq!(world.state(&world.session), "stopped");
    // The next start brings the panes back, and finds the documents.
    world.core(&["server", "start"]);
    wait_until("the pane is back", || {
        world.terminal(&ours)["pid"].is_number()
    });
    let kept = world.call("doc.get", json!({"name": "tui.test"}));
    assert_eq!(
        (&kept["value"], &kept["version"]),
        (&json!(1), &version["version"])
    );
}

#[test]
fn sessions_share_nothing_and_are_deleted_only_when_stopped() {
    let Some(world) = World::new("sess") else {
        return;
    };
    for name in ["Work", "a/b", &"a".repeat(33)] {
        let (code, said) = world.fails(&["--session", name, "workspace", "list"]);
        assert_eq!(code, 2, "{said}");
        assert!(said.contains("use 1 to 32 of a-z 0-9 - _ ."), "{said}");
    }

    world.create_workspace();
    world.json(&["--session", "second", "workspace", "list"]);
    assert!(
        world.programs("second").is_empty(),
        "two sessions share nothing"
    );

    let folder = world.root.to_str().unwrap();
    let made = world.json(&["--session=second", "workspace", "create", "--cwd", folder]);
    assert_eq!(made["result"]["type"], "workspace_created");
    let list = world.json(&["session", "list", "--json"]);
    let states: Vec<_> = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| {
            (
                one["name"].as_str().unwrap(),
                one["state"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        states,
        [
            ("default", "stopped"),
            (world.session.as_str(), "running"),
            ("second", "running")
        ]
    );

    let (code, said) = world.fails(&["session", "delete", "second"]);
    assert_eq!(code, 1);
    assert!(
        said.contains("session second is running; stop it before deleting"),
        "{said}"
    );
    let stopped = world.json(&["session", "stop", "second", "--json"]);
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["session"]["state"], "stopped");
    assert_eq!(
        world.state(&world.session),
        "running",
        "the other one goes on"
    );
    let deleted = world.json(&["session", "delete", "second", "--json"]);
    assert_eq!(deleted["deleted"], true);
    assert_eq!(world.state("second"), Value::Null);
    let (_, said) = world.fails(&["session", "delete", "default"]);
    assert!(
        said.contains("deleting the default session is not supported"),
        "{said}"
    );
}

/// The app shows the same workspaces, so a session is one thing for both.
#[test]
fn a_stopped_session_is_deleted_as_a_whole_and_a_running_one_is_not() {
    let Some(world) = World::new("del") else {
        return;
    };
    world.create_workspace();
    world.call(
        "doc.set",
        json!({"name": "apollo-app", "value": {}, "version": 0}),
    );
    let name = world.session.as_str();
    let other = world.start_other();
    // The panes wait now, and core goes on for the other program.
    assert!(world.run(&["session", "stop", name]).status.success());
    let (_, said) = world.fails(&["session", "delete", name]);
    assert!(
        said.contains("is running; stop it before deleting"),
        "{said}"
    );
    assert_eq!(world.terminal(&other)["state"], "live");

    world.core(&["server", "stop"]);
    let deleted = world.run(&["session", "delete", name]);
    assert!(deleted.status.success(), "{deleted:?}");
    assert_eq!(world.state(name), Value::Null);
    // Nothing of it is there in a new one with this name.
    world.core(&["server", "start"]);
    assert_eq!(world.call("doc.list", json!({}))["docs"], json!([]));
    let left = world.call("terminal.list", json!({"all": true}));
    assert_eq!(left["terminals"], json!([]));
}

#[test]
fn two_starts_at_once_give_one_core_and_a_dead_one_is_replaced() {
    let Some(world) = World::new("race") else {
        return;
    };
    let start = || {
        world
            .apollo(&["workspace", "list"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    };
    let mut starts = [start(), start(), start()];
    for one in &mut starts {
        assert!(ends(one).success());
    }
    let running = world.core(&["server", "ls"]);
    assert_eq!(running["sessions"].as_array().unwrap().len(), 1);
    let first = running["sessions"][0]["pid"].as_i64().unwrap();

    // SAFETY: the process is the core that this test started.
    unsafe { libc::kill(first as i32, libc::SIGKILL) };
    wait_until("core is dead", || world.state(&world.session) != "running");
    let socket = running["sessions"][0]["socket"].as_str().unwrap();
    assert!(Path::new(socket).exists(), "it left its socket");
    world.json(&["workspace", "list"]);
    let now = world.core(&["server", "ls"]);
    assert_eq!(now["sessions"][0]["state"], "running");
    assert_ne!(now["sessions"][0]["pid"], first);
}

#[test]
fn no_access_to_the_sockets_of_core_is_one_plain_sentence() {
    let Some(world) = World::new("denied") else {
        return;
    };
    let sockets = world.root.join("r");
    let allow = |mode| {
        std::fs::set_permissions(&sockets, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o500);
    // SAFETY: it only reads the number of the user.
    if unsafe { libc::geteuid() } != 0 {
        let (code, said) = world.fails(&["workspace", "list"]);
        assert_eq!(code, 1);
        assert!(
            said.starts_with("apollo: ") && said.contains("ermission denied"),
            "{said}"
        );
        assert_eq!(said.lines().count(), 1, "{said}");
    }
    allow(0o700);
}

/// A program that says it is core. `hello` is all it can.
fn fake(folder: &Path, name: &str, version: &str, hello: &Value) {
    std::fs::create_dir_all(folder).unwrap();
    let path = folder.join(name);
    let sessions = json!({"sessions": [
        {"session": "acc-fake", "state": "running", "socket": "/s", "version": "0.0.1"}]});
    let reply = json!({"jsonrpc": "2.0", "id": 0, "result": hello});
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n--version) echo '{version}';;\nconnect) read line; echo '{reply}'; cat >/dev/null;;\n*) echo '{sessions}';;\nesac\n"
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_missing_or_old_core_is_said_with_the_command_that_helps() {
    let mut world = World::with_core("fake", PathBuf::from("/nowhere"));
    world.core = world.root.join("bin");
    let install = "apollo: apollo-core is not installed; install it with: curl -fsSL https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.sh | sh\n";
    assert_eq!(world.fails(&["workspace", "list"]), (1, install.into()));
    assert_eq!(world.fails(&["server"]), (1, install.into()));

    // Another program with that name is not core.
    fake(&world.core, "apc", "apc UPS daemon 3.14", &Value::Null);
    assert_eq!(world.fails(&["workspace", "list"]), (1, install.into()));
    // `status` still says all it can.
    let status = world.run(&["status", "server", "--json"]);
    assert!(status.status.success());
    assert_eq!(String::from_utf8(status.stderr).unwrap(), install);
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["status"], "not_running");

    let old = json!({"generation": 1, "version": "0.0.1", "methods": ["terminal.run"]});
    fake(&world.core, "apollo-core", "apollo-core 0.0.1", &old);
    let said = "apollo: apollo-core 0.0.1 is too old for this apollo; run `apollo-core update`\n";
    assert_eq!(world.fails(&["workspace", "list"]), (1, said.into()));
    fake(&world.core, "apc", "apollo-core 0.0.1", &old);
    let said = "apollo: apollo-core 0.0.1 is too old for this apollo; run `apc update`\n";
    assert_eq!(world.fails(&["workspace", "list"]), (1, said.into()));
    let status = world.json(&["status", "server", "--json"]);
    assert_eq!(status["status"], "running");
    assert_eq!(status["endpoint_compatible"], false);
    assert_eq!(status["restart_needed"], true);

    let new = json!({"generation": 3, "version": "9.0.0", "methods": []});
    fake(&world.core, "apollo-core", "apollo-core 9.0.0", &new);
    let (code, said) = world.fails(&["workspace", "list"]);
    assert_eq!(code, 1);
    assert!(
        said.starts_with("apollo: apollo-core 9.0.0 is too new for this apollo;"),
        "{said}"
    );
}

#[test]
fn a_window_reads_the_settings_again_and_leaves_a_session_that_stops() {
    let Some(world) = World::new("win") else {
        return;
    };
    let mut window = Window::open(&world, &["session", "attach", "shown"]);
    let has_pane = || {
        world.state("shown") == "running"
            && world.core_in("shown", &["ls"])["terminals"]
                .as_array()
                .is_some_and(|terminals| !terminals.is_empty())
    };
    wait_until("the window has a pane", has_pane);

    world.configure("onboarding = false\n[theme\n");
    let answer = world.json(&["--session", "shown", "server", "reload-config"]);
    assert_eq!(answer["result"]["status"], "failed");
    let mistake = answer["result"]["diagnostics"][0].as_str().unwrap();
    assert!(mistake.contains("config parse error"), "{mistake}");
    wait_until("the window shows the mistake", || {
        window.shows("config.toml invalid")
    });

    let (_, said) = world.fails(&["session", "delete", "shown"]);
    assert!(said.contains("is running"), "{said}");
    assert!(world.run(&["session", "stop", "shown"]).status.success());
    let mut status = None;
    wait_until("the window ends", || {
        status = window.child.try_wait().unwrap();
        status.is_some()
    });
    wait_until("it says why", || window.shows("server shut down"));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        world.state("shown"),
        "stopped",
        "the window must not start core again"
    );
}

#[test]
fn a_window_without_a_terminal_or_inside_a_pane_starts_nothing() {
    use std::os::unix::process::CommandExt;

    let Some(world) = World::new("notty") else {
        return;
    };
    let mut attach = world.apollo(&["session", "attach", "no-tty"]);
    // Pipes alone leave the terminal of the person who runs the tests in reach.
    // SAFETY: the function is safe to call between fork and exec.
    unsafe {
        attach.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    let output = attach.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains("run inside a terminal"), "{said}");

    let inside = world.apollo(&[]).env("APOLLO_ENV", "1").output().unwrap();
    assert!(!inside.status.success(), "{inside:?}");
    let said = String::from_utf8(inside.stderr).unwrap();
    assert!(
        said.contains("nested apollo is disabled by default"),
        "{said}"
    );
    assert_eq!(world.core(&["server", "ls"])["sessions"], json!([]));
}

/// The two would lay out the same panes for two sizes. Commands work there: agents use them.
#[test]
fn a_window_does_not_open_in_a_terminal_of_the_apollo_app() {
    use std::os::unix::process::CommandExt;

    let Some(world) = World::new("in-the-app") else {
        return;
    };
    let app = [
        ("TERM_PROGRAM", "kitty"),
        ("TERM_PROGRAM_VERSION", "apollo 1.1.0"),
        ("APC_TERMINAL_ID", "t1"),
    ];
    let run = |args: &[&str], variables: &[(&str, &str)]| {
        let mut command = world.command(env!("CARGO_BIN_EXE_apollo"), args);
        // Without the terminal of the person who runs the tests.
        // SAFETY: the function is safe to call between fork and exec.
        unsafe {
            command.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        let output = command.envs(variables.iter().copied()).output().unwrap();
        let said = String::from_utf8(output.stderr).unwrap();
        (output.status.code(), output.stdout, said)
    };
    let refused = "Can't open Apollo TUI in the Apollo app. Open it in another terminal.\n";
    for args in [
        &[][..],
        &["--session", "x"],
        &["session", "attach", "x"],
        &["--remote", "nowhere.invalid"],
    ] {
        let (code, shown, said) = run(args, &app);
        assert_eq!((code, &*said), (Some(1), refused), "{args:?}");
        assert!(shown.is_empty(), "{args:?}");
    }
    assert_eq!(world.core(&["server", "ls"])["sessions"], json!([]));

    // Each of them alone says nothing, and neither do two.
    for left_out in 0..app.len() {
        let mut some = app.to_vec();
        some.remove(left_out);
        let (_, _, said) = run(&[], &some);
        assert!(!said.contains("Apollo app"), "{some:?}: {said}");
    }
    for args in [&["--version"][..], &["--help"], &["agent", "list"]] {
        let (code, shown, said) = run(args, &app);
        assert!(code == Some(0) && !shown.is_empty(), "{args:?}: {said}");
    }
}

/// Two repositories with a worktree each, of which one doesn't answer any more: whoever reads its
/// config waits, as for a disk of the network that is gone.
struct Stuck {
    world: World,
    stuck: String,
    healthy: String,
    config: std::path::PathBuf,
    held: Option<std::fs::File>,
}

impl Stuck {
    fn new(name: &str) -> Option<Self> {
        use std::os::unix::fs::OpenOptionsExt;

        let world = World::new(name)?;
        let repository = |name: &str| {
            let folder = world.root.join(name);
            std::fs::create_dir(&folder).unwrap();
            for args in [
                &["init", "--quiet", "--initial-branch=main"][..],
                &["config", "user.email", "apollo@example.invalid"],
                &["config", "user.name", "Apollo Test"],
                &["commit", "--quiet", "--allow-empty", "-m", "initial"],
            ] {
                let mut git = world.command("git", args);
                assert!(git.current_dir(&folder).status().unwrap().success());
            }
            let main = folder.to_str().unwrap().to_owned();
            world.json(&[
                "worktree",
                "create",
                "--cwd",
                &main,
                "--branch",
                "side",
                "--path",
                &format!("{main}-side"),
            ]);
            let listed = world.result(&["workspace", "list"]);
            let workspaces = listed["workspaces"].as_array().unwrap();
            let found = workspaces.iter().find(|one| {
                let tree = &one["worktree"];
                tree["is_linked_worktree"] == false
                    && tree["checkout_path"].as_str().unwrap().ends_with(name)
            });
            found.unwrap_or_else(|| panic!("no {name} in {listed}"))["workspace_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let (stuck, healthy) = (repository("stuck"), repository("healthy"));
        let config = world.root.join("stuck/.git/config");
        std::fs::remove_file(&config).unwrap();
        let made = world
            .command("mkfifo", &[config.to_str().unwrap()])
            .status();
        assert!(made.unwrap().success());
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&config)
            .unwrap();
        Some(Self {
            world,
            stuck,
            healthy,
            config,
            held: Some(held),
        })
    }

    /// What a command says within `patience`, also when it says no.
    fn answers(&self, args: &[&str], patience: Duration) -> Value {
        let mut command = self
            .world
            .apollo(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + patience;
        while command.try_wait().unwrap().is_none() {
            if std::time::Instant::now() > deadline {
                command.kill().unwrap();
                command.wait().unwrap();
                panic!("{args:?} waits for the repository");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let output = command.wait_with_output().unwrap();
        let text = [output.stdout, output.stderr].concat();
        serde_json::from_slice(&text).unwrap_or_else(|_| panic!("{args:?}: {text:?}"))
    }
}

impl Drop for Stuck {
    fn drop(&mut self) {
        // Every git that still waits goes on and ends.
        let _ = std::fs::remove_file(&self.config);
        let _ = std::fs::write(&self.config, "");
        self.held.take();
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn a_repository_that_does_not_answer_holds_up_nobody_else() {
    let Some(all) = Stuck::new("stuck") else {
        return;
    };
    let world = &all.world;
    let answers = |args: &[&str]| all.answers(args, world::PATIENCE);
    let workspaces = |list: &Value| -> Vec<Value> {
        let all = list["result"]["workspaces"].as_array().unwrap();
        all.iter()
            .map(|one| json!([one["workspace_id"], one["label"], one["worktree"]]))
            .collect()
    };
    let before = workspaces(&answers(&["workspace", "list"]));
    assert!(before.iter().any(|one| one[0] == *all.stuck));
    // The second time the session starts again, and the repository still doesn't answer.
    for _ in 0..2 {
        let window = Window::open(world, &[]);
        window.wait_for("$");
        window.types("echo he''llo\r");
        window.wait_for("hello");
        assert_eq!(workspaces(&answers(&["workspace", "list"])), before);
        answers(&["api", "snapshot"]);
        let trees = answers(&["worktree", "list", "--workspace", &all.healthy, "--json"]);
        let trees = trees["result"]["worktrees"].as_array().unwrap();
        assert_eq!(trees.len(), 2, "{trees:?}");
        assert!(world.run(&["server", "stop"]).status.success());
    }
}

#[test]
fn worktree_commands_say_soon_that_their_repository_does_not_answer() {
    let Some(all) = Stuck::new("mute") else {
        return;
    };
    // The session starts again: nobody knows yet whether the worktrees are as they were.
    assert!(all.world.run(&["server", "stop"]).status.success());
    let window = Window::open(&all.world, &[]);
    window.wait_for("$");
    let ways = [
        &["list"][..],
        &["create", "--branch", "more"],
        &["open", "--branch", "side"],
        &["remove", "--force"],
    ];
    // A question that a person waits for may take half a minute.
    let answers = |way: &[&str]| {
        let args = [&["worktree", way[0], "--workspace", &all.stuck], &way[1..]].concat();
        all.answers(&args, Duration::from_secs(60))
    };
    let said: Vec<Value> = std::thread::scope(|scope| {
        let all: Vec<_> = ways.map(|way| scope.spawn(move || answers(way))).into();
        all.into_iter().map(|one| one.join().unwrap()).collect()
    });
    for (way, said) in ways.iter().zip(&said) {
        assert!(said["error"]["code"].is_string(), "{way:?}: {said}");
    }
}

#[test]
fn a_new_pane_runs_the_shell_of_the_config() {
    let Some(world) = World::new("shell") else {
        return;
    };
    // The person has another one: `SHELL` is /bin/sh.
    for (mode, argv) in [
        ("login", json!(["/bin/bash", "-l"])),
        ("non_login", json!(["/bin/bash"])),
    ] {
        world.configure(&format!(
            "onboarding = false\n[terminal]\ndefault_shell = \"/bin/bash\"\nshell_mode = \"{mode}\"\n"
        ));
        let terminal = world.create_workspace();
        assert_eq!(world.terminal(&terminal)["argv"], argv);
    }
    let pane = world.result(&["pane", "list"])["panes"][0]["pane_id"].take();
    let pane = pane.as_str().unwrap();
    let ask = "shopt -q login_shell && echo \"login of $SHELL\"";
    assert!(world.run(&["pane", "run", pane, ask]).status.success());
    let said = "login of /bin/bash";
    world.json(&[
        "pane",
        "wait-output",
        pane,
        "--match",
        said,
        "--timeout",
        "10000",
    ]);
}
