//! The commands about core and its sessions, with the real program on a real core.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`. Every test has folders and a session of its
//! own.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const PATIENCE: Duration = Duration::from_secs(20);

struct World {
    root: PathBuf,
    /// The folder with core, first in `PATH`.
    core: PathBuf,
    session: String,
}

impl World {
    /// `None` without a core to test with.
    fn new(name: &str) -> Option<Self> {
        let Some(core) = std::env::var_os("APOLLO_TEST_CORE") else {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI must set APOLLO_TEST_CORE to the folder of apollo-core"
            );
            eprintln!("not tested: APOLLO_TEST_CORE is not set to the folder of apollo-core");
            return None;
        };
        Some(Self::with_core(name, PathBuf::from(core)))
    }

    fn with_core(name: &str, core: PathBuf) -> Self {
        // Short: a path of a socket has at most 104 bytes on macOS.
        let root = PathBuf::from(format!("/tmp/acc-{}-{name}", std::process::id()));
        for folder in ["h", "c/apollo", "c/apollo-dev", "s", "r"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::set_permissions(root.join("r"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let world = Self {
            root,
            core,
            session: format!("acc-{name}"),
        };
        world.configure("onboarding = false\n");
        world
    }

    fn configure(&self, text: &str) {
        for folder in ["apollo", "apollo-dev"] {
            std::fs::write(self.root.join("c").join(folder).join("config.toml"), text).unwrap();
        }
    }

    fn environment(&self) -> Vec<(&'static str, String)> {
        let path = |name: &str| self.root.join(name).display().to_string();
        vec![
            ("HOME", path("h")),
            ("XDG_CONFIG_HOME", path("c")),
            ("XDG_STATE_HOME", path("s")),
            ("XDG_RUNTIME_DIR", path("r")),
            ("PATH", format!("{}:/usr/bin:/bin", self.core.display())),
            ("APC_SESSION", self.session.clone()),
            ("SHELL", "/bin/sh".into()),
            ("TERM", "xterm-256color".into()),
        ]
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(self.environment())
            .current_dir(&self.root)
            .stdin(Stdio::null());
        command
    }

    fn apollo(&self, args: &[&str]) -> Command {
        self.command(env!("CARGO_BIN_EXE_apollo"), args)
    }

    fn run(&self, args: &[&str]) -> Output {
        self.apollo(args).output().unwrap()
    }

    /// Runs a command that must work, and gives the JSON it prints.
    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{args:?}: {output:?}"))
    }

    /// Runs a command that must fail, and gives its code and what it says.
    fn fails(&self, args: &[&str]) -> (i32, String) {
        let output = self.run(args);
        let code = output.status.code().unwrap();
        assert_ne!(code, 0, "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        (code, String::from_utf8(output.stderr).unwrap())
    }

    /// Runs a command of core itself.
    fn core(&self, args: &[&str]) -> Value {
        self.core_in(&self.session, args)
    }

    fn core_in(&self, session: &str, args: &[&str]) -> Value {
        let output = self
            .command(self.core.join("apollo-core"), &["--json"])
            .args(args)
            .env("APC_SESSION", session)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Calls a method of core.
    fn call(&self, method: &str, params: Value) -> Value {
        let mut connection = self
            .command(self.core.join("apollo-core"), &["connect"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(connection.stdin.take().unwrap(), "{request}").unwrap();
        let mut line = String::new();
        BufReader::new(connection.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        connection.wait().unwrap();
        let mut answer: Value = serde_json::from_str(&line).unwrap();
        assert!(answer["error"].is_null(), "{method}: {answer}");
        answer["result"].take()
    }

    /// What core says about a session: `running`, `stopped`, or null when there is none.
    fn state(&self, session: &str) -> Value {
        let list = self.core(&["server", "ls"]);
        let sessions = list["sessions"].as_array().unwrap();
        let found = sessions.iter().find(|one| one["session"] == session);
        found.map_or(Value::Null, |one| one["state"].clone())
    }

    /// A program that isn't Apollo's.
    fn start_other(&self) -> String {
        let terminal = self.core(&["run", "--bg", "--keep", "sleep", "300"]);
        terminal["address"].as_str().unwrap().to_owned()
    }

    fn create_workspace(&self) -> String {
        let made = self.json(&["workspace", "create", "--cwd", self.root.to_str().unwrap()]);
        made["result"]["root_pane"]["terminal_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn terminal(&self, address: &str) -> Value {
        self.call("terminal.get", json!({"terminal": address}))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let list = self
            .command(self.core.join("apollo-core"), &["--json", "server", "ls"])
            .output();
        let list: Value = list
            .ok()
            .and_then(|output| serde_json::from_slice(&output.stdout).ok())
            .unwrap_or_default();
        for session in list["sessions"].as_array().into_iter().flatten() {
            let _ = self
                .command(self.core.join("apollo-core"), &["server", "stop"])
                .env(
                    "APC_SESSION",
                    session["session"].as_str().unwrap_or_default(),
                )
                .output();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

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
    for gone in ["ping", "server.live_handoff", "client_shell.surface.set"] {
        let (code, said) = world.fails(&["api", "call", gone]);
        assert_eq!(
            (code, error_of(&said)),
            (1, json!("unknown_method")),
            "{gone}"
        );
    }
    for wrong in [
        &["api", "call"][..],
        &["api", "call", "workspace.list", "{"],
        &["api", "call", "events.subscribe"],
    ] {
        assert_eq!(world.fails(wrong).0, 2, "{wrong:?}");
    }

    let stopped = world.json(&["api", "call", "server.stop"]);
    assert_eq!(stopped["result"]["type"], "ok");
    assert_eq!(world.state(&world.session), "stopped");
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
    // The next start finds the panes and the documents.
    world.core(&["server", "start"]);
    assert_eq!(world.terminal(&ours)["waiting"], true);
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
    let in_second = world.core_in("second", &["ls", "--all"]);
    assert_eq!(
        in_second["terminals"],
        json!([]),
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

#[test]
fn session_delete_leaves_what_other_programs_have_in_it() {
    let Some(world) = World::new("del") else {
        return;
    };
    world.create_workspace();
    // The workspace made `tui.layout` already.
    world.call(
        "doc.set",
        json!({"name": "apollo-app", "value": {}, "version": 0}),
    );
    let name = world.session.as_str();
    assert!(world.run(&["session", "stop", name]).status.success());
    let deleted = world.run(&["session", "delete", name]);
    assert!(deleted.status.success(), "{deleted:?}");
    let said = String::from_utf8(deleted.stdout).unwrap();
    assert!(
        said.contains("it stays, as other programs use it"),
        "{said}"
    );
    assert_eq!(world.state(name), "stopped");

    world.core(&["server", "start"]);
    let docs = world.call("doc.list", json!({}));
    let docs = docs["docs"].as_array().unwrap();
    assert_eq!(docs.len(), 1, "{docs:?}");
    assert_eq!(docs[0]["name"], "apollo-app");
    let left = world.call("terminal.list", json!({"all": true}));
    assert_eq!(left["terminals"], json!([]));

    // Core runs for somebody else now: Apollo's part goes, the rest isn't touched.
    let other = world.start_other();
    world.call(
        "doc.set",
        json!({"name": "tui.names", "value": {}, "version": 0}),
    );
    assert!(world.run(&["session", "delete", name]).status.success());
    assert_eq!(world.terminal(&other)["state"], "live");
    assert_eq!(
        world.call("doc.list", json!({"prefix": "tui."}))["docs"],
        json!([])
    );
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
    let install = "apollo: apollo-core is not installed; install it with: curl -fsSL https://github.com/ForYouzi/apollo-core/releases/latest/download/install.sh | sh\n";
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

    let new = json!({"generation": 2, "version": "9.0.0", "methods": []});
    fake(&world.core, "apollo-core", "apollo-core 9.0.0", &new);
    let (code, said) = world.fails(&["workspace", "list"]);
    assert_eq!(code, 1);
    assert!(
        said.starts_with("apollo: apollo-core 9.0.0 is too new for this apollo;"),
        "{said}"
    );
}

/// A window in a terminal of 30 rows.
struct Window {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    shown: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
}

impl Window {
    fn open(world: &World, args: &[&str]) -> Self {
        let pair = portable_pty::native_pty_system()
            .openpty(portable_pty::PtySize {
                rows: 30,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut command = portable_pty::CommandBuilder::new(env!("CARGO_BIN_EXE_apollo"));
        command.args(args);
        command.env_clear();
        for (name, value) in world.environment() {
            command.env(name, value);
        }
        command.cwd(&world.root);
        let child = pair.slave.spawn_command(command).unwrap();
        let shown = std::sync::Arc::<std::sync::Mutex<Vec<u8>>>::default();
        let (mut output, seen) = (pair.master.try_clone_reader().unwrap(), shown.clone());
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = output.read(&mut bytes) {
                seen.lock().unwrap().extend_from_slice(&bytes[..count]);
            }
        });
        Self {
            child,
            shown,
            _master: pair.master,
        }
    }

    fn shows(&self, text: &str) -> bool {
        String::from_utf8_lossy(&self.shown.lock().unwrap()).contains(text)
    }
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
