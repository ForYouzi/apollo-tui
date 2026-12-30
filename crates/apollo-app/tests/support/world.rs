//! The real program on a real core, with folders and sessions of its own for each test.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`.
#![allow(dead_code)] // Each test file uses a part of it.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "own_folders.rs"]
pub mod own_folders;
#[path = "terminal_screen.rs"]
pub mod terminal_screen;

pub const PATIENCE: Duration = Duration::from_secs(20);

pub struct World {
    pub root: PathBuf,
    /// The folder with core, first in `PATH`.
    pub core: PathBuf,
    pub session: String,
    /// More variables, which win over those of every test.
    pub more: Vec<(&'static str, String)>,
}

impl World {
    /// `None` without a core to test with.
    pub fn new(name: &str) -> Option<Self> {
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

    pub fn with_core(name: &str, core: PathBuf) -> Self {
        let root = own_folders::world(name);
        for folder in ["h", "c/apollo", "c/apollo-dev", "s", "r"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::set_permissions(root.join("r"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let world = Self {
            root,
            core,
            session: format!("acc-{name}"),
            more: Vec::new(),
        };
        world.configure("onboarding = false\n");
        world
    }

    pub fn configure(&self, text: &str) {
        for folder in ["apollo", "apollo-dev"] {
            std::fs::write(self.root.join("c").join(folder).join("config.toml"), text).unwrap();
        }
    }

    pub fn environment(&self) -> Vec<(&'static str, String)> {
        let path = |name: &str| self.root.join(name).display().to_string();
        let mut environment = vec![
            ("HOME", path("h")),
            ("XDG_CONFIG_HOME", path("c")),
            ("XDG_STATE_HOME", path("s")),
            ("XDG_RUNTIME_DIR", path("r")),
            (
                "PATH",
                format!("{}:{}", path("h/bin"), own_folders::path_with(&self.core)),
            ),
            ("APC_SESSION", self.session.clone()),
            ("SHELL", "/bin/sh".into()),
            ("TERM", "xterm-256color".into()),
        ];
        environment.extend(own_folders::desktop());
        environment.extend(self.more.iter().cloned());
        environment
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

    pub fn apollo(&self, args: &[&str]) -> Command {
        self.command(env!("CARGO_BIN_EXE_apollo"), args)
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.apollo(args).output().unwrap()
    }

    /// Runs a command that must work, and gives the JSON it prints.
    pub fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{args:?}: {output:?}"))
    }

    /// Runs a command that must fail, and gives its code and what it says.
    pub fn fails(&self, args: &[&str]) -> (i32, String) {
        let output = self.run(args);
        let code = output.status.code().unwrap();
        assert_ne!(code, 0, "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        (code, String::from_utf8(output.stderr).unwrap())
    }

    /// Runs a command of core itself.
    pub fn core(&self, args: &[&str]) -> Value {
        self.core_in(&self.session, args)
    }

    pub fn core_in(&self, session: &str, args: &[&str]) -> Value {
        let output = self
            .command(self.core.join("apollo-core"), &["--json"])
            .args(args)
            .env("APC_SESSION", session)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// The terminals of a session, without that of Apollo's own helper.
    pub fn programs(&self, session: &str) -> Vec<Value> {
        let mut list = self.core_in(session, &["ls", "--all"]);
        let mut found: Vec<Value> = serde_json::from_value(list["terminals"].take()).unwrap();
        found.retain(|one| one["name"] != "tui-helper");
        found
    }

    /// Calls a method of core.
    pub fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    /// All that is known about a terminal, for the message of a test that fails: what core says, its
    /// screen, and its processes as the system lists them.
    pub fn about_terminal(&self, address: &str) -> String {
        let [record, processes] = ["terminal.get", "terminal.processes"]
            .map(|method| self.try_call(method, json!({"terminal": address})));
        let mut read = self.command(self.core.join("apollo-core"), &["read", address]);
        let screen = read.output().unwrap();
        let screen = String::from_utf8_lossy(&screen.stdout).into_owned();
        let system = |script: &str| {
            let output = self.command("/bin/sh", &["-c", script]).output().unwrap();
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        let list = system("ps -A -o pid= -o ppid= -o pgid= -o tpgid= -o comm= -o args=");
        let number = |line: &str, at| line.split_whitespace().nth(at)?.parse::<u64>().ok();
        let shell = record
            .as_ref()
            .ok()
            .and_then(|record| record["pid"].as_u64());
        let mut tree: Vec<_> = shell.into_iter().collect();
        let mut at = 0;
        while let Some(&parent) = tree.get(at) {
            let children = list.lines().filter(|line| number(line, 1) == Some(parent));
            tree.extend(children.filter_map(|line| number(line, 0)));
            at += 1;
        }
        let tree: Vec<_> = list
            .lines()
            .filter(|line| number(line, 0).is_some_and(|pid| tree.contains(&pid)))
            .collect();
        let env = system("readlink -f /usr/bin/env; /usr/bin/env --version 2>&1 | head -1");
        // What the shell in the pane would start, if it is in front.
        let sees = self.root.join(format!("sees-{address}"));
        let line = format!(
            r#"{{ echo "PATH=$PATH"; type node; readlink -f /bin/bash; bash --version | head -1; }} >'{}' 2>&1"#,
            sees.display()
        );
        let program = self.core.join("apollo-core");
        let _ = self.command(program, &["send", address, &line]).output();
        std::thread::sleep(Duration::from_secs(1));
        let sees = std::fs::read_to_string(sees).unwrap_or_else(|_| "it doesn't answer".into());
        format!(
            "core: {record:?}\nits processes: {processes:?}\nits screen: {screen}\n\
             pid ppid pgid tpgid comm args\n{}\nenv: {env}\nits shell: {sees}",
            tree.join("\n")
        )
    }

    /// Calls a method of core, which may refuse.
    pub fn try_call(&self, method: &str, params: Value) -> Result<Value, Value> {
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
        if line.is_empty() {
            return Err(json!({"code": "no_answer", "message": "core ended before it answered"}));
        }
        let mut answer: Value = serde_json::from_str(&line).unwrap();
        if answer["error"].is_null() {
            Ok(answer["result"].take())
        } else {
            Err(answer["error"].take())
        }
    }

    /// Calls a method of Apollo's API, and gives its result.
    pub fn api(&self, method: &str, params: Value) -> Value {
        self.result(&["api", "call", method, &params.to_string()])
    }

    /// What core says about a session: `running`, `stopped`, or null when there is none.
    pub fn state(&self, session: &str) -> Value {
        let list = self.core(&["server", "ls"]);
        let sessions = list["sessions"].as_array().unwrap();
        let found = sessions.iter().find(|one| one["session"] == session);
        found.map_or(Value::Null, |one| one["state"].clone())
    }

    /// A program that isn't Apollo's.
    pub fn start_other(&self) -> String {
        let terminal = self.core(&["run", "--bg", "--keep", "sleep", "300"]);
        terminal["address"].as_str().unwrap().to_owned()
    }

    /// The result of a command, such as `workspace list`.
    pub fn result(&self, args: &[&str]) -> Value {
        self.json(args)["result"].take()
    }

    pub fn create_workspace(&self) -> String {
        let made = self.json(&["workspace", "create", "--cwd", self.root.to_str().unwrap()]);
        made["result"]["root_pane"]["terminal_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Runs a method of the API that must fail, and gives the code of its error.
    pub fn api_fails(&self, method: &str, params: Value) -> String {
        let (_, said) = self.fails(&["api", "call", method, &params.to_string()]);
        let answer: Value = serde_json::from_str(&said).unwrap_or_else(|_| panic!("{said}"));
        answer["error"]["code"].as_str().unwrap().to_owned()
    }

    /// Runs a command that must work, and gives the text it prints.
    pub fn says(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    pub fn terminal(&self, address: &str) -> Value {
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
        own_folders::remove_world(&self.root);
    }
}

pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A window in a terminal of 120 columns and 30 rows, if nothing else is said.
pub struct Window {
    size: (u16, u16),
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
    pub shown: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    input: std::sync::Mutex<Box<dyn Write + Send>>,
    pub _master: Box<dyn portable_pty::MasterPty + Send>,
}

impl Drop for Window {
    /// It ends before its input closes: that sends ctrl+d, which would end the shell in front.
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("A window at that moment:\n{}", self.screen());
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Window {
    pub fn open(world: &World, args: &[&str]) -> Self {
        Self::sized(world, args, (120, 30))
    }

    pub fn sized(world: &World, args: &[&str], (cols, rows): (u16, u16)) -> Self {
        let pair = portable_pty::native_pty_system()
            .openpty(portable_pty::PtySize {
                rows,
                cols,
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
            size: (cols, rows),
            child,
            shown,
            input: std::sync::Mutex::new(pair.master.take_writer().unwrap()),
            _master: pair.master,
        }
    }

    /// Opens a window and waits until the others know where it looks.
    pub fn open_known(world: &World) -> Self {
        let window = Self::open(world, &[]);
        let start = format!("apollo.window.{}-", window.child.process_id().unwrap());
        wait_until("the window tells about itself", || {
            let known = world.call("doc.list", json!({"prefix": start}));
            known["docs"].as_array().into_iter().flatten().any(|doc| {
                let window = world.call("doc.get", json!({"name": doc["name"]}));
                window["value"]["shows"]
                    .as_array()
                    .is_some_and(|shows| !shows.is_empty())
            })
        });
        window
    }

    /// The terminal around the window gets another size.
    pub fn resizes(&mut self, (cols, rows): (u16, u16)) {
        self.size = (cols, rows);
        let size = portable_pty::PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        self._master.resize(size).unwrap();
    }

    pub fn types(&self, text: &str) {
        self.input
            .lock()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    /// The screen as a person sees it.
    pub fn screen(&self) -> String {
        terminal_screen::text(&self.shown.lock().unwrap(), self.size.0, self.size.1)
    }

    pub fn wait_for(&self, text: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.screen().contains(text) {
            assert!(
                Instant::now() < deadline,
                "no {text:?} on:\n{}",
                self.screen()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn wait_without(&self, text: &str) {
        wait_until(&format!("no {text:?} on the screen"), || {
            !self.screen().contains(text)
        });
    }

    /// Closes the terminal around the window.
    pub fn hang_up(self) -> Self {
        let pid = self.child.process_id().unwrap();
        // SAFETY: the window that this test started. A closed terminal sends the same signal.
        unsafe { libc::kill(pid as i32, libc::SIGHUP) };
        self
    }

    pub fn end(&mut self) -> portable_pty::ExitStatus {
        let mut status = None;
        wait_until("the window ends", || {
            status = self.child.try_wait().unwrap();
            status.is_some()
        });
        status.unwrap()
    }

    pub fn shows(&self, text: &str) -> bool {
        String::from_utf8_lossy(&self.shown.lock().unwrap()).contains(text)
    }
}
