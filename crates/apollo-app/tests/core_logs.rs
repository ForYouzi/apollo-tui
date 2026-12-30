//! `apollo.log`: what windows and commands write there, with the real program on a real core.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`. Every test has folders and a session of its
//! own.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde_json::{json, Value};

const PATIENCE: Duration = Duration::from_secs(20);
/// In everything that no log may have.
const SECRET: &str = "xyzzy-geheim";

struct World {
    root: PathBuf,
    core: PathBuf,
    session: String,
}

/// A line of the log: its level, who wrote it, and its text.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    level: String,
    who: String,
    text: String,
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
        let world = Self {
            root: PathBuf::from(format!("/tmp/acl-{}-{name}", std::process::id())),
            core,
            session: format!("acl-{name}"),
        };
        for folder in ["h", "c/apollo", "c/apollo-dev", "s", "r", "bin"] {
            std::fs::create_dir_all(world.root.join(folder)).unwrap();
        }
        let private = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(world.root.join("r"), private.clone()).unwrap();
        world.configure("");
        // A machine that nobody reaches, and that says why.
        let ssh = world.root.join("bin/ssh");
        std::fs::write(
            &ssh,
            format!("#!/bin/sh\necho 'ssh: {SECRET}' >&2\nexit 255\n"),
        )
        .unwrap();
        std::fs::set_permissions(ssh, private).unwrap();
        Some(world)
    }

    fn configure(&self, text: &str) {
        for folder in ["apollo", "apollo-dev"] {
            let config = self.root.join("c").join(folder).join("config.toml");
            std::fs::write(config, format!("onboarding = false\n{text}")).unwrap();
        }
    }

    fn environment(&self) -> Vec<(&'static str, String)> {
        let path = |name: &str| self.root.join(name).display().to_string();
        vec![
            ("HOME", path("h")),
            ("XDG_CONFIG_HOME", path("c")),
            ("XDG_STATE_HOME", path("s")),
            ("XDG_RUNTIME_DIR", path("r")),
            (
                "PATH",
                format!("{}:{}:/usr/bin:/bin", path("bin"), self.core.display()),
            ),
            ("APC_SESSION", self.session.clone()),
            ("SHELL", "/bin/sh".into()),
            ("TERM", "xterm-256color".into()),
            ("APOLLO_DISABLE_SOUND", "1".into()),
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

    /// Runs a command of Apollo that logs all it can.
    fn run(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_apollo"), args)
            .env("APOLLO_LOG", "debug")
            .output()
            .unwrap()
    }

    /// Runs a command that must work, and gives the JSON it prints.
    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap_or(Value::Null)
    }

    /// Runs a command of core itself.
    fn core(&self, args: &[&str]) -> Value {
        let output = self
            .command(self.core.join("apollo-core"), &["--json"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap_or(Value::Null)
    }

    /// Makes many calls of core on one connection.
    fn calls(&self, calls: impl IntoIterator<Item = (&'static str, Value)>) {
        let mut connection = self
            .command(self.core.join("apollo-core"), &["connect"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut requests = connection.stdin.take().unwrap();
        let mut answers = BufReader::new(connection.stdout.take().unwrap()).lines();
        for (method, params) in calls {
            let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
            writeln!(requests, "{request}").unwrap();
            let answer: Value = serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap();
            assert!(answer["error"].is_null(), "{method}: {answer}");
        }
        drop(requests);
        connection.wait().unwrap();
    }

    fn window(&self, args: &[&str], level: Option<&str>) -> Window {
        let size = PtySize {
            rows: 30,
            cols: 120,
            ..PtySize::default()
        };
        let pair = native_pty_system().openpty(size).unwrap();
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_apollo"));
        command.args(args);
        command.env_clear();
        for (name, value) in self.environment() {
            command.env(name, value);
        }
        if let Some(level) = level {
            command.env("APOLLO_LOG", level);
        }
        command.cwd(&self.root);
        let child = pair.slave.spawn_command(command).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let screen = Arc::<Mutex<String>>::default();
        let seen = Arc::clone(&screen);
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = reader.read(&mut bytes) {
                let text = String::from_utf8_lossy(&bytes[..count]);
                seen.lock().unwrap().push_str(&text);
            }
        });
        let window = Window {
            child,
            keys: pair.master.take_writer().unwrap(),
            _master: pair.master,
            screen,
        };
        wait_until("the window has a pane", || {
            let list = self
                .command(self.core.join("apollo-core"), &["--json", "ls"])
                .output()
                .unwrap();
            let list: Value = serde_json::from_slice(&list.stdout).unwrap_or_default();
            list["terminals"]
                .as_array()
                .is_some_and(|terminals| !terminals.is_empty())
        });
        window
    }

    fn log(&self) -> String {
        let name = if cfg!(debug_assertions) {
            "apollo-dev"
        } else {
            "apollo"
        };
        std::fs::read_to_string(self.root.join("s").join(name).join("apollo.log"))
            .unwrap_or_default()
    }

    /// All lines, each in the one format there is.
    fn entries(&self) -> Vec<Entry> {
        let log = self.log();
        // The last line can be on its way.
        let whole = log.rfind('\n').map_or("", |end| &log[..end]);
        whole.lines().map(entry).collect()
    }

    fn said(&self, who: &str, level: &str) -> Vec<String> {
        let mut entries = self.entries();
        entries.retain(|entry| entry.who == who && entry.level == level);
        entries.into_iter().map(|entry| entry.text).collect()
    }
}

fn entry(line: &str) -> Entry {
    let entry = (|| {
        let shape: String = line
            .get(..25)?
            .chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect();
        let (level, rest) = line.get(25..)?.split_at_checked(6)?;
        let (who, text) = rest.split_once("]: ")?;
        let (who, pid) = who.split_once('[')?;
        let good = shape == "0000-00-00T00:00:00.000Z "
            && ["error ", "info  ", "debug "].contains(&level)
            && ["tui", "cmd", "helper"].contains(&who)
            && pid.parse::<u32>().is_ok()
            && !text.is_empty()
            && !text.contains(char::is_control);
        good.then(|| Entry {
            level: level.trim_end().to_owned(),
            who: who.to_owned(),
            text: text.to_owned(),
        })
    })();
    entry.unwrap_or_else(|| panic!("not a line of the log: {line:?}"))
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self
            .command(self.core.join("apollo-core"), &["server", "stop"])
            .output();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Window {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    keys: Box<dyn Write + Send>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
    screen: Arc<Mutex<String>>,
}

impl Window {
    /// Types a line, and again if the shell was not there yet, until the screen has `text`.
    fn enter(&mut self, line: &str, text: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.shows(text) {
            let screen = self.screen.lock().unwrap().clone();
            assert!(
                Instant::now() < deadline,
                "no {text:?} after {line:?}: {screen:?}"
            );
            self.keys.write_all(format!("{line}\r").as_bytes()).unwrap();
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn shows(&self, text: &str) -> bool {
        self.screen.lock().unwrap().contains(text)
    }

    fn ends(&mut self) {
        wait_until("the window ends", || {
            self.child.try_wait().unwrap().is_some()
        });
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Everybody reads the settings again, as after `apollo server reload-config`.
fn read_settings() -> (&'static str, Value) {
    (
        "events.emit",
        json!({"topic": "tui.config", "data": {"from": "test"}}),
    )
}

#[test]
fn what_nobody_may_read_is_in_no_log_even_at_debug() {
    let Some(world) = World::new("secret") else {
        return;
    };
    let added = world.run(&["machine", "add", SECRET, "--label", "office"]);
    assert!(!added.status.success(), "{added:?}");
    let folder = world.root.to_str().unwrap();
    let mut window = world.window(&[], Some("debug"));

    // Typed, printed, a title, the clipboard, and the arguments of a program.
    let copied = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(SECRET)
    };
    window.enter(
        &format!("printf '%s=%s\\n' {SECRET} typed"),
        &format!("{SECRET}=typed"),
    );
    window.enter(
        &format!(
            "printf '\\033]0;{SECRET}-title\\007\\033]52;c;{copied}\\007\\033]7;file:///{SECRET}\\007'; echo o''k"
        ),
        "ok",
    );
    world.json(&["workspace", "create", "--cwd", folder, "--label", "shop"]);
    let panes = world.json(&["pane", "list"]);
    let pane = panes["result"]["panes"][0]["pane_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let arguments = format!("sh -c 'exit 3' {SECRET}-argument");
    world.json(&["pane", "run", &pane, &arguments]);
    // A prompt, a message, and text that a call has.
    for wrong in [
        &["agent", "prompt", SECRET, SECRET][..],
        &["agent", "start", SECRET, "--", SECRET],
        &[
            "api",
            "call",
            "pane.edges",
            &json!({"pane_id": SECRET}).to_string(),
        ],
        &["api", "call", SECRET],
    ] {
        assert!(!world.run(wrong).status.success(), "{wrong:?}");
    }
    let _ = world.run(&["notification", "show", SECRET, "--body", SECRET]);
    // Settings and documents that are damaged.
    world.configure(&format!(
        "[theme]\nname = \"{SECRET}\"\n[ui]\naccent = \"{SECRET}\"\n"
    ));
    world.calls([read_settings()]);
    wait_until("the mistake is in the log", || {
        !world.said("tui", "error").is_empty()
    });
    world.configure(&format!("{SECRET} = = {SECRET}\n"));
    world.calls([read_settings()]);
    let event = json!({"topic": "tui.event", "data": {"from": "x", "event": {"event": SECRET}}});
    let ask = json!({"topic": "tui.ask", "data": {"window": SECRET, "request": SECRET}});
    let get = world
        .command(world.core.join("apollo-core"), &["schema"])
        .output()
        .unwrap();
    assert!(get.status.success());
    world.calls([("events.emit", event), ("events.emit", ask)]);
    std::thread::sleep(Duration::from_millis(500));

    let log = world.log();
    assert!(!world.said("tui", "debug").is_empty(), "{log}");
    assert!(!world.said("cmd", "debug").is_empty(), "{log}");
    for secret in [SECRET, copied.as_str(), "exit 3"] {
        let found: Vec<_> = log.lines().filter(|line| line.contains(secret)).collect();
        assert!(found.is_empty(), "{found:#?}");
    }
}

#[test]
fn a_hundred_failures_in_a_row_are_one_error_and_one_line_when_they_are_over() {
    let Some(world) = World::new("row") else {
        return;
    };
    let _window = world.window(&[], Some("debug"));
    world.configure("[theme\n");
    let mistake = |level: &str| {
        let mut said = world.said("tui", level);
        said.retain(|text| text == "config.toml isn't valid at line 2");
        said.len()
    };
    // A few at a time: core leaves out news for a program that is slow.
    wait_until("a hundred failures", || {
        world.calls((0..10).map(|_| read_settings()));
        mistake("debug") + mistake("error") >= 100
    });
    assert_eq!(mistake("error"), 1);
    world.configure("");
    world.calls((0..3).map(|_| read_settings()));
    let over = || {
        let mut said = world.said("tui", "info");
        said.retain(|text| text == "config.toml has no mistakes any more");
        said.len()
    };
    wait_until("it is over", || over() > 0);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(over(), 1);
}

#[test]
fn the_level_changes_while_a_window_runs_and_the_variable_is_for_one_start() {
    let Some(world) = World::new("level") else {
        return;
    };
    world.configure("log = \"error\"\n");
    let mut window = world.window(&[], None);
    assert_eq!(world.log(), "", "nothing failed");
    let again = |world: &World| {
        let before = world.said("tui", "debug").len();
        world.calls([read_settings()]);
        std::thread::sleep(Duration::from_millis(500));
        world.said("tui", "debug").len() > before
    };
    assert!(!again(&world));
    world.configure("log = \"debug\"\n");
    assert!(again(&world), "debug, without a new start");
    world.configure("log = \"loud\"\n");
    assert!(!again(&world) && !again(&world));
    let wrong = "the setting log must be error, info or debug; it counts as info";
    let said = |text: &str| {
        world
            .said("tui", "error")
            .iter()
            .filter(|said| *said == text)
            .count()
    };
    assert_eq!(said(wrong), 1);
    wait_until("the window says so too", || window.shows("config.toml"));

    // A program in a pane, and what it starts, don't get the level of the window around it.
    world.configure("");
    let _ = world.run(&["server", "stop"]);
    window.ends();
    let mut window = world.window(&[], Some("debug"));
    window.enter("echo level=${APOLLO_LOG-none}", "level=none");
    world.configure("log = \"error\"\n");
    assert!(again(&world), "the variable wins");
}

#[test]
fn an_everyday_session_is_a_few_lines() {
    let Some(world) = World::new("day") else {
        return;
    };
    let mut window = world.window(&["--session", &world.session], None);
    let quiet = |args: &[&str]| {
        let output = world
            .command(env!("CARGO_BIN_EXE_apollo"), args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap_or(Value::Null)
    };
    let folder = world.root.to_str().unwrap();
    let made = quiet(&["workspace", "create", "--cwd", folder, "--label", "店面"]);
    let pane = made["result"]["root_pane"]["pane_id"].as_str().unwrap();
    let terminal = made["result"]["root_pane"]["terminal_id"].as_str().unwrap();
    quiet(&["pane", "rename", pane, "server"]);
    world.core(&["label", terminal, "apollo.name=Fix login"]);
    quiet(&["pane", "run", pane, "true"]);
    quiet(&["pane", "close", pane]);
    quiet(&["server", "reload-config"]);
    quiet(&["server", "stop"]);
    window.ends();

    let entries = world.entries();
    assert!(
        entries.iter().all(|entry| entry.who == "tui"),
        "{entries:#?}"
    );
    assert!(
        entries.iter().all(|entry| entry.level == "info"),
        "{entries:#?}"
    );
    let version = format!("session {}", world.session);
    assert!(
        entries[0].text.starts_with("started, apollo "),
        "{entries:#?}"
    );
    assert!(entries[0].text.ends_with(&version), "{entries:#?}");
    let last = &entries[entries.len() - 1];
    assert_eq!(last.text, "ended: the session was stopped", "{entries:#?}");
    assert!(entries.len() <= 6, "{entries:#?}");
}
