//! A core of its own for one test, with the real program on it.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde_json::{json, Value};

pub const PATIENCE: Duration = Duration::from_secs(30);

/// An agent that notes each start with its arguments and its folder.
const AGENT: &str = r#"#!/bin/sh
echo "$* in $(pwd -P)" >>"$HOME/starts"
echo "agent $*"
exec sleep 300
"#;

pub struct World {
    pub root: PathBuf,
    pub core: PathBuf,
}

impl World {
    /// `None` without a core to test with.
    pub fn new(name: &str) -> Option<Self> {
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

    pub fn configure(&self, more: &str) {
        for folder in ["apollo", "apollo-dev"] {
            let config = self.root.join("c").join(folder).join("config.toml");
            std::fs::write(config, format!("onboarding = false\n{more}")).unwrap();
        }
    }

    pub fn folder(&self, name: &str) -> String {
        self.root.join("h").join(name).display().to_string()
    }

    pub fn environment(&self) -> Vec<(&'static str, String)> {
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

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(self.environment())
            .current_dir(&self.root)
            .stdin(Stdio::null());
        command
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_apollo"), args)
            .output()
            .unwrap()
    }

    /// Runs a command that must work, and gives the JSON it prints.
    pub fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap_or(Value::Null)
    }

    /// Calls a method of core.
    pub fn call(&self, method: &str, params: Value) -> Value {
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

    pub fn layout(&self) -> Value {
        self.call("doc.get", json!({"name": "tui.layout"}))["value"].clone()
    }

    pub fn put(&self, name: &str, value: Value) {
        let version = self.call("doc.get", json!({"name": name}))["version"].clone();
        let params = json!({"name": name, "value": value, "version": version});
        self.call("doc.set", params);
    }

    /// A workspace in a folder; gives the id of its pane.
    pub fn workspace(&self, folder: &str) -> String {
        let created = self.json(&["workspace", "create", "--cwd", &self.folder(folder)]);
        created["result"]["root_pane"]["pane_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{created}"))
            .to_owned()
    }

    pub fn split(&self, pane: &str, folder: &str) -> String {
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

    pub fn pane(&self, id: &str) -> Value {
        let layout = self.layout();
        let tabs = layout["workspaces"].as_array().into_iter().flatten();
        let mut tabs = tabs.flat_map(|space| space["tabs"].as_array().into_iter().flatten());
        tabs.find_map(|tab| tab["panes"].get(id).cloned())
            .unwrap_or_else(|| panic!("no {id} in {layout}"))
    }

    pub fn terminal(&self, pane: &str) -> String {
        self.pane(pane)["terminal"].as_str().unwrap().to_owned()
    }

    pub fn record(&self, terminal: &str) -> Value {
        self.call("terminal.get", json!({"terminal": terminal}))
    }

    pub fn records(&self) -> Vec<Value> {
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

    pub fn all_run(&self, count: usize) {
        self.until("every terminal runs", || {
            let records = self.records();
            records.len() == count && records.iter().all(|record| record["pid"].is_u64())
        });
    }

    pub fn text(&self, terminal: &str) -> String {
        self.call("terminal.read", json!({"terminal": terminal}))["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    pub fn starts(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.folder("starts")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// What the hook of an agent writes.
    pub fn conversation(&self, pane: &str, session: &str, started_ms: u64) {
        let name = format!("tui.agent.{}", self.terminal(pane));
        let session = json!({"kind": "id", "value": session, "source": "apollo:claude"});
        let owner = json!({"pid": 1, "started_ms": started_ms});
        self.put(
            &name,
            json!({"kind": "claude", "incarnation": 1, "session": session, "owner": owner}),
        );
    }

    /// Core and the process that holds its programs end at once, as when the power goes.
    pub fn crash(&self) {
        let status = self.call("server.status", json!({}));
        for pid in [&status["pid"], &status["holder"]["pid"]] {
            let pid = pid.as_i64().unwrap();
            // SAFETY: only sends a signal.
            assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGKILL) }, 0);
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    pub fn stop(&self) {
        let _ = self
            .command(self.core.join("apollo-core"), &["server", "stop"])
            .output();
    }

    pub fn until(&self, what: &str, mut done: impl FnMut() -> bool) {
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

    pub fn window(&self) -> Window {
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
        let writer = pair.master.take_writer().unwrap();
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
            writer,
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

pub struct Window {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    output: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}

#[path = "terminal_screen.rs"]
mod terminal_screen;

impl Window {
    pub fn screen(&self) -> String {
        terminal_screen::text(&self.output.lock().unwrap(), 100, 30)
    }

    pub fn typed(&mut self, text: &str) {
        self.writer.write_all(text.as_bytes()).unwrap();
    }

    pub fn shows(&self, text: &str) {
        self.until(text, |screen| screen.contains(text));
    }

    pub fn shows_no(&self, text: &str) {
        self.until(text, |screen| !screen.contains(text));
    }

    pub fn until(&self, what: &str, done: impl Fn(&str) -> bool) {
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
