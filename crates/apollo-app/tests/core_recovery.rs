//! Terminals that lost their program come back, with the real program on a real core.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`. Every test has folders and a session of its
//! own.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde_json::{json, Value};

const PATIENCE: Duration = Duration::from_secs(30);

/// An agent that notes each start with its arguments and its folder.
const AGENT: &str = r#"#!/bin/sh
echo "$* in $(pwd -P)" >>"$HOME/starts"
echo "agent $*"
exec sleep 300
"#;

struct World {
    root: PathBuf,
    core: PathBuf,
}

impl World {
    /// `None` without a core to test with.
    fn new(name: &str) -> Option<Self> {
        let Some(core) = std::env::var_os("APOLLO_TEST_CORE").map(PathBuf::from) else {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI must set APOLLO_TEST_CORE to the folder of apollo-core"
            );
            eprintln!("not tested: APOLLO_TEST_CORE is not set to the folder of apollo-core");
            return None;
        };
        // Short: a path of a socket has at most 104 bytes on macOS.
        let root = PathBuf::from(format!("/tmp/acy-{}-{name}", std::process::id()));
        for folder in [
            "h/one",
            "h/two",
            "bin",
            "c/apollo",
            "c/apollo-dev",
            "s",
            "r",
        ] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::set_permissions(root.join("r"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let world = Self { root, core };
        world.configure("");
        let agent = world.root.join("bin/claude");
        std::fs::write(&agent, AGENT).unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        Some(world)
    }

    fn configure(&self, more: &str) {
        for folder in ["apollo", "apollo-dev"] {
            let config = self.root.join("c").join(folder).join("config.toml");
            std::fs::write(config, format!("onboarding = false\n{more}")).unwrap();
        }
    }

    fn folder(&self, name: &str) -> String {
        self.root.join("h").join(name).display().to_string()
    }

    fn environment(&self) -> Vec<(&'static str, String)> {
        let path = |name: &str| self.root.join(name).display().to_string();
        let path_variable = format!("{}:{}:/usr/bin:/bin", path("bin"), self.core.display());
        vec![
            ("HOME", path("h")),
            ("XDG_CONFIG_HOME", path("c")),
            ("XDG_STATE_HOME", path("s")),
            ("XDG_RUNTIME_DIR", path("r")),
            ("PATH", path_variable),
            ("APC_SESSION", "acy".into()),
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

    fn run(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_apollo"), args)
            .output()
            .unwrap()
    }

    /// Runs a command that must work, and gives the JSON it prints.
    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap_or(Value::Null)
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

    fn layout(&self) -> Value {
        self.call("doc.get", json!({"name": "tui.layout"}))["value"].clone()
    }

    fn put(&self, name: &str, value: Value) {
        let version = self.call("doc.get", json!({"name": name}))["version"].clone();
        let params = json!({"name": name, "value": value, "version": version});
        self.call("doc.set", params);
    }

    /// A workspace in a folder; gives the id of its pane.
    fn workspace(&self, folder: &str) -> String {
        let created = self.json(&["workspace", "create", "--cwd", &self.folder(folder)]);
        created["result"]["root_pane"]["pane_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{created}"))
            .to_owned()
    }

    fn split(&self, pane: &str, folder: &str) -> String {
        let folder = self.folder(folder);
        let args = [
            "pane",
            "split",
            pane,
            "--direction",
            "right",
            "--cwd",
            &folder,
        ];
        let split = self.json(&args);
        split["result"]["pane"]["pane_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{split}"))
            .to_owned()
    }

    fn pane(&self, id: &str) -> Value {
        let layout = self.layout();
        let tabs = layout["workspaces"].as_array().into_iter().flatten();
        let mut tabs = tabs.flat_map(|space| space["tabs"].as_array().into_iter().flatten());
        tabs.find_map(|tab| tab["panes"].get(id).cloned())
            .unwrap_or_else(|| panic!("no {id} in {layout}"))
    }

    fn terminal(&self, pane: &str) -> String {
        self.pane(pane)["terminal"].as_str().unwrap().to_owned()
    }

    fn record(&self, terminal: &str) -> Value {
        self.call("terminal.get", json!({"terminal": terminal}))
    }

    fn records(&self) -> Vec<Value> {
        let list = self.call("terminal.list", json!({}));
        let all = list["terminals"].as_array().unwrap();
        // Not the helper.
        let mut own: Vec<_> = all
            .iter()
            .filter(|record| record["labels"]["tui.pane"].is_string())
            .cloned()
            .collect();
        own.sort_by_key(|record| record["address"].to_string());
        own
    }

    fn all_run(&self, count: usize) {
        self.until("every terminal runs", || {
            let records = self.records();
            records.len() == count && records.iter().all(|record| record["pid"].is_u64())
        });
    }

    fn text(&self, terminal: &str) -> String {
        self.call("terminal.read", json!({"terminal": terminal}))["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn starts(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.folder("starts")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// What the hook of an agent writes.
    fn conversation(&self, pane: &str, session: &str, started_ms: u64) {
        let name = format!("tui.agent.{}", self.terminal(pane));
        let session = json!({"kind": "id", "value": session, "source": "apollo:claude"});
        let owner = json!({"pid": 1, "started_ms": started_ms});
        self.put(
            &name,
            json!({"kind": "claude", "incarnation": 1, "session": session, "owner": owner}),
        );
    }

    /// Core and the process that holds its programs end at once, as when the power goes.
    fn crash(&self) {
        let status = self.call("server.status", json!({}));
        for pid in [&status["pid"], &status["holder"]["pid"]] {
            let pid = pid.as_i64().unwrap();
            // SAFETY: only sends a signal.
            assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGKILL) }, 0);
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    fn stop(&self) {
        let _ = self
            .command(self.core.join("apollo-core"), &["server", "stop"])
            .output();
    }

    fn until(&self, what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + PATIENCE;
        while !done() {
            if Instant::now() >= end {
                let records = self.records();
                let short = records.iter().map(|record| {
                    let keys = ["address", "pid", "waiting", "cwd", "argv", "labels"];
                    let short: Vec<_> = keys.iter().map(|key| record[key].to_string()).collect();
                    short.join(" ")
                });
                panic!("{what}:\n{}", short.collect::<Vec<_>>().join("\n"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn window(&self) -> Window {
        let size = PtySize {
            rows: 30,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system().openpty(size).unwrap();
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_apollo"));
        command.env_clear();
        for (name, value) in self.environment() {
            command.env(name, value);
        }
        command.cwd(&self.root);
        let child = pair.slave.spawn_command(command).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let output = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = output.clone();
        std::thread::spawn(move || {
            let mut bytes = [0; 8192];
            while let Ok(count @ 1..) = reader.read(&mut bytes) {
                kept.lock().unwrap().extend_from_slice(&bytes[..count]);
            }
        });
        let window = Window {
            child,
            _master: pair.master,
            output,
        };
        self.until("the window draws", || {
            !window.output.lock().unwrap().is_empty()
        });
        window
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.stop();
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

struct Window {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
    output: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}

#[path = "support/terminal_screen.rs"]
mod terminal_screen;

impl Window {
    fn screen(&self) -> String {
        terminal_screen::text(&self.output.lock().unwrap(), 100, 30)
    }

    fn shows(&self, text: &str) {
        self.until(text, |screen| screen.contains(text));
    }

    fn shows_no(&self, text: &str) {
        self.until(text, |screen| !screen.contains(text));
    }

    fn until(&self, what: &str, done: impl Fn(&str) -> bool) {
        let end = Instant::now() + PATIENCE;
        loop {
            let screen = self.screen();
            if done(&screen) {
                return;
            }
            assert!(Instant::now() < end, "{what}:\n{screen}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn physical(path: &str) -> PathBuf {
    std::fs::canonicalize(Path::new(path)).unwrap()
}

#[test]
fn layout_names_and_folders_stay_after_a_crash_and_a_stop() {
    for clean in [false, true] {
        let Some(world) = World::new(if clean { "stop" } else { "crash" }) else {
            return;
        };
        let first = world.workspace("one");
        let second = world.split(&first, "two");
        world.json(&["pane", "rename", &second, "builder"]);
        world.json(&["workspace", "rename", "w1", "shop"]);
        let third = world.workspace("two");
        let before = world.layout();
        let list = world.json(&["pane", "list"]);
        if clean {
            world.stop();
        } else {
            world.crash();
        }

        // Commands find everything, and leave the terminals to a window.
        for _ in 0..2 {
            let now = world.json(&["pane", "list"]);
            let names = |list: &Value| -> Vec<Value> {
                let panes = list["result"]["panes"].as_array().unwrap();
                let name = |pane: &Value| json!([pane["pane_id"], pane["label"], pane["cwd"]]);
                panes.iter().map(name).collect()
            };
            assert_eq!(names(&now), names(&list));
        }
        assert_eq!(world.layout(), before);
        let records = world.records();
        assert_eq!(records.len(), 3);
        assert!(
            records.iter().all(|record| record["waiting"] == true),
            "{records:#?}"
        );

        let _window = world.window();
        world.all_run(3);
        assert_eq!(world.layout(), before);
        for (pane, folder) in [(&first, "one"), (&second, "two"), (&third, "two")] {
            let record = world.record(&world.terminal(pane));
            assert_eq!(record["cwd"], world.folder(folder), "{record:#}");
        }
    }
}

#[test]
fn a_pane_comes_back_in_the_folder_where_its_shell_was() {
    let Some(world) = World::new("cd") else {
        return;
    };
    let pane = world.workspace("one");
    let terminal = world.terminal(&pane);
    let window = world.window();
    world.json(&["pane", "run", &pane, &format!("cd {}", world.folder("two"))]);
    world.until("the new folder is known", || {
        let cwd = world.pane(&pane)["cwd"].clone();
        cwd.as_str()
            .is_some_and(|cwd| physical(cwd) == physical(&world.folder("two")))
    });
    drop(window);
    world.crash();
    let _window = world.window();
    world.all_run(1);
    let cwd = world.record(&terminal)["cwd"].as_str().unwrap().to_owned();
    assert_eq!(physical(&cwd), physical(&world.folder("two")));
}

#[test]
fn a_pane_whose_folder_is_gone_waits_and_says_so() {
    let Some(world) = World::new("gone") else {
        return;
    };
    let gone = world.workspace("two");
    let other = world.workspace("one");
    world.crash();
    std::fs::remove_dir(world.folder("two")).unwrap();

    let window = world.window();
    let (gone, other) = (world.terminal(&gone), world.terminal(&other));
    world.until("the other pane runs", || {
        world.record(&other)["pid"].is_u64()
    });
    world.json(&["workspace", "focus", "w1"]);
    window.shows("Saved directory is unavailable");
    assert_eq!(world.record(&gone)["waiting"], true);

    std::fs::create_dir(world.folder("two")).unwrap();
    let _second = world.window();
    world.all_run(2);
    assert_eq!(world.record(&gone)["cwd"], world.folder("two"));
    window.shows_no("Saved directory is unavailable");
}

#[test]
fn an_agent_goes_on_with_its_conversation_once() {
    let Some(world) = World::new("agent") else {
        return;
    };
    let old = world.workspace("one");
    let new = world.split(&old, "two");
    let plain = world.split(&new, "one");
    world.conversation(&old, "same", 1000);
    world.conversation(&new, "same", 2000);
    world.crash();

    // Two windows and a command decide at the same time.
    std::thread::scope(|scope| {
        let windows = [(); 2].map(|()| scope.spawn(|| world.window()));
        scope.spawn(|| world.json(&["pane", "list"]));
        let _windows = windows.map(|window| window.join().unwrap());
        world.all_run(3);
        world.until("the agent runs", || !world.starts().is_empty());
        std::thread::sleep(Duration::from_secs(1));
    });
    let folder = physical(&world.folder("two"));
    assert_eq!(
        world.starts(),
        [format!("--resume same in {}", folder.display())]
    );
    assert!(world
        .text(&world.terminal(&new))
        .contains("agent --resume same"));
    assert!(!world.text(&world.terminal(&plain)).contains("agent"));
    let left = format!("tui.agent.{}", world.terminal(&old));
    let left = world.call("doc.get", json!({"name": left}))["value"].clone();
    assert_eq!(left["session"], Value::Null);
}

#[test]
fn the_shell_of_the_config_runs_the_agent_and_stays() {
    let Some(world) = World::new("shell") else {
        return;
    };
    world.configure("[terminal]\ndefault_shell = \"/bin/bash\"\nshell_mode = \"non_login\"\n");
    let agent = world.workspace("one");
    let plain = world.split(&agent, "two");
    world.conversation(&agent, "mine", 1000);
    world.crash();
    let _window = world.window();
    world.all_run(2);
    world.until("the agent runs", || !world.starts().is_empty());
    assert_eq!(
        world.record(&world.terminal(&plain))["argv"],
        json!(["/bin/bash"])
    );
    let terminal = world.terminal(&agent);
    world.call("terminal.interrupt", json!({"terminal": terminal}));
    world.until("the shell is there after the agent", || {
        let foreground = world.record(&terminal)["foreground"].clone();
        foreground["argv"] == json!(["/bin/bash"])
    });
}

#[test]
fn agents_stay_away_when_the_setting_is_off() {
    let Some(world) = World::new("off") else {
        return;
    };
    let pane = world.workspace("one");
    // Core knows the command from before.
    world.conversation(&pane, "mine", 1000);
    let terminal = world.terminal(&pane);
    let resume = json!({"terminal": terminal, "argv": ["claude", "--resume", "mine"]});
    world.call("terminal.resume", resume);
    world.configure("[session]\nresume_agents_on_restore = false\n");
    world.crash();
    let _window = world.window();
    world.all_run(1);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(world.starts(), Vec::<String>::new());
}

#[test]
fn an_open_window_brings_its_panes_back() {
    let Some(world) = World::new("open") else {
        return;
    };
    let first = world.workspace("one");
    world.split(&first, "two");
    let window = world.window();
    let before = world.layout();
    world.json(&["pane", "run", &first, "echo be''fore"]);
    window.shows("before");
    for clean in [false, true, false] {
        if clean {
            world.stop();
        } else {
            world.crash();
        }
        world.all_run(2);
        assert_eq!(world.layout()["workspaces"], before["workspaces"]);
        let terminal = world.terminal(&first);
        world.until("the shell reads", || world.text(&terminal).contains('$'));
        world.json(&["pane", "run", &first, "echo af''ter"]);
        window.shows("after");
        world.json(&["pane", "run", &first, "clear"]);
        window.shows_no("after");
    }
}

#[test]
fn a_command_brings_the_pane_back_that_it_uses() {
    let Some(world) = World::new("command") else {
        return;
    };
    let first = world.workspace("one");
    let second = world.split(&first, "two");
    world.crash();
    world.json(&["pane", "run", &second, "echo he''re"]);
    let (first, second) = (world.terminal(&first), world.terminal(&second));
    world.until("the command ran", || world.text(&second).contains("here"));
    assert_eq!(world.record(&first)["waiting"], true);
}

#[test]
fn twenty_panes_come_back_and_the_window_can_be_used_meanwhile() {
    let Some(world) = World::new("many") else {
        return;
    };
    let mut panes = Vec::new();
    for _ in 0..20 {
        panes.push(world.workspace("one"));
    }
    world.json(&[
        "workspace",
        "focus",
        panes.last().unwrap().split(':').next().unwrap(),
    ]);
    world.crash();
    let window = world.window();
    let shown = world.terminal(panes.last().unwrap());
    world.until("the pane in front runs", || {
        world.record(&shown)["pid"].is_u64()
    });
    let started = Instant::now();
    world.json(&["pane", "run", panes.last().unwrap(), "echo us''able"]);
    window.shows("usable");
    eprintln!("used after {:?}", started.elapsed());
    world.all_run(20);
}

#[test]
fn the_layout_follows_what_happened_behind_its_back() {
    let Some(world) = World::new("repair") else {
        return;
    };
    let kept = world.workspace("one");
    let killed = world.split(&kept, "two");
    let closing = world.workspace("two");
    let (killed, closed) = (world.terminal(&killed), world.terminal(&closing));
    world.call("terminal.kill", json!({"terminal": killed}));

    // A process ended in the middle of a close, and one in the middle of a new pane.
    let started = world.call(
        "terminal.run",
        json!({"argv": ["/bin/sh"], "keep": true, "recovery": "manual", "no_parent": true,
               "labels": {"tui.pane": "w1:p9", "tui.op": "op-late"}}),
    );
    let mut layout = world.layout();
    layout["workspaces"]
        .as_array_mut()
        .unwrap()
        .retain(|space| space["id"] == "w1");
    layout["closing"][&closed] = json!(1);
    layout["pending"]["op-late"] = json!({"pane": "w1:p9", "since_ms": 1});
    layout["later"] = json!("kept");
    world.put("tui.layout", layout);

    let list = world.json(&["pane", "list"]);
    let panes: Vec<_> = list["result"]["panes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pane| pane["pane_id"].clone())
        .collect();
    assert_eq!(panes, [json!(kept), json!("w1:p9")]);
    assert_eq!(world.pane("w1:p9")["terminal"], started["address"]);
    let layout = world.layout();
    assert_eq!(
        (&layout["pending"], &layout["later"]),
        (&json!({}), &json!("kept"))
    );
    world.until("the closed terminal ends", || {
        !world
            .records()
            .iter()
            .any(|record| record["address"] == closed.as_str() && record["state"] == "live")
    });
    world.json(&["pane", "list"]);
    assert_eq!(world.layout()["closing"], json!({}));
}
