//! A computer of its own for one test on a real core: folders, a session, commands and windows.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "terminal_screen.rs"]
mod terminal_screen;

const PATIENCE: Duration = Duration::from_secs(30);

pub struct World {
    pub root: PathBuf,
    core: PathBuf,
    session: String,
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
        // Short: a path of a socket has at most 104 bytes on macOS.
        let root = PathBuf::from(format!("/tmp/acw-{}-{name}", std::process::id()));
        for folder in ["h", "c/apollo", "c/apollo-dev", "s", "r", "t"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::set_permissions(root.join("r"), std::fs::Permissions::from_mode(0o700)).unwrap();
        for folder in ["apollo", "apollo-dev"] {
            let config = root.join("c").join(folder).join("config.toml");
            std::fs::write(config, "onboarding = false\n").unwrap();
        }
        std::fs::write(root.join("h/.shrc"), "PS1='$ '\n").unwrap();
        let world = Self {
            root,
            core: PathBuf::from(core),
            session: format!("acw-{name}"),
        };
        // Programs get these variables only from whoever starts core by name.
        world.core(&["server", "start"]);
        Some(world)
    }

    pub fn environment(&self) -> Vec<(&'static str, String)> {
        let path = |name: &str| self.root.join(name).display().to_string();
        vec![
            ("HOME", path("h")),
            ("ENV", path("h/.shrc")),
            ("XDG_CONFIG_HOME", path("c")),
            ("XDG_STATE_HOME", path("s")),
            ("XDG_RUNTIME_DIR", path("r")),
            ("TMPDIR", path("t")),
            ("PATH", format!("{}:/usr/bin:/bin", self.core.display())),
            ("APC_SESSION", self.session.clone()),
            ("SHELL", "/bin/sh".into()),
            ("TERM", "xterm-256color".into()),
            ("LANG", "en_US.UTF-8".into()),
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

    pub fn apollo(&self, args: &[&str]) -> Command {
        self.command(env!("CARGO_BIN_EXE_apollo"), args)
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.apollo(args).output().unwrap()
    }

    /// Runs a command that must work, and gives what it prints.
    pub fn says(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Runs a method of the API that must work, and gives its result.
    pub fn api(&self, method: &str, params: Value) -> Value {
        let output = self.run(&["api", "call", method, &params.to_string()]);
        assert!(
            output.status.success(),
            "{method} {params}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut answer: Value = serde_json::from_slice(&output.stdout).unwrap();
        answer["result"].take()
    }

    /// Runs a method of the API that must fail, and gives the code of its error.
    pub fn api_fails(&self, method: &str, params: Value) -> String {
        let output = self.run(&["api", "call", method, &params.to_string()]);
        assert_eq!(output.status.code(), Some(1), "{method} {params}: {output:?}");
        let answer: Value = serde_json::from_slice(&output.stderr).unwrap();
        answer["error"]["code"].as_str().unwrap().to_owned()
    }

    /// Runs a command of core itself.
    pub fn core(&self, args: &[&str]) -> Value {
        let output = self
            .command(self.core.join("apollo-core"), &["--json"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap_or(Value::Null)
    }

    /// Makes a workspace and waits for its shell. Gives the ids of its pane and terminal.
    pub fn workspace(&self) -> (String, String) {
        let made = self.api("workspace.create", json!({"cwd": self.root}));
        let id = |name: &str| made["root_pane"][name].as_str().unwrap().to_owned();
        let (pane, terminal) = (id("pane_id"), id("terminal_id"));
        self.prompt(&pane);
        (pane, terminal)
    }

    pub fn prompt(&self, pane: &str) {
        wait_until("the shell waits", || self.read(pane).contains('$'));
    }

    pub fn read(&self, pane: &str) -> String {
        self.says(&["pane", "read", pane])
    }

    pub fn window(&self, args: &[&str], cols: u16, rows: u16) -> Window {
        Window::open(self, args, cols, rows)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self
            .command(self.core.join("apollo-core"), &["server", "stop"])
            .output();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `apollo` in a terminal of its own.
pub struct Window {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    shown: Arc<Mutex<Vec<u8>>>,
    input: Box<dyn Write + Send>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    size: (u16, u16),
}

impl Window {
    fn open(world: &World, args: &[&str], cols: u16, rows: u16) -> Self {
        let pair = portable_pty::native_pty_system()
            .openpty(size(cols, rows))
            .unwrap();
        let mut command = portable_pty::CommandBuilder::new(env!("CARGO_BIN_EXE_apollo"));
        command.args(args);
        command.env_clear();
        for (name, value) in world.environment() {
            command.env(name, value);
        }
        command.cwd(&world.root);
        let child = pair.slave.spawn_command(command).unwrap();
        let shown = Arc::<Mutex<Vec<u8>>>::default();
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
            input: pair.master.take_writer().unwrap(),
            master: pair.master,
            size: (cols, rows),
        }
    }

    pub fn screen(&self) -> String {
        let (cols, rows) = self.size;
        terminal_screen::text(&self.shown.lock().unwrap(), cols, rows)
    }

    pub fn wait_for(&self, text: &str) {
        self.wait(text, |screen| screen.contains(text));
    }

    pub fn wait_without(&self, text: &str) {
        self.wait(text, |screen| !screen.contains(text));
    }

    fn wait(&self, what: &str, done: impl Fn(&str) -> bool) {
        let end = Instant::now() + PATIENCE;
        loop {
            let screen = self.screen();
            if done(&screen) {
                return;
            }
            assert!(Instant::now() < end, "waited too long: {what}\n{screen}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn press(&mut self, keys: &str) {
        self.input.write_all(keys.as_bytes()).unwrap();
        self.input.flush().unwrap();
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.size = (cols, rows);
        self.master.resize(size(cols, rows)).unwrap();
    }

    /// How it ended, once it did.
    pub fn code(&mut self) -> u32 {
        let mut code = None;
        wait_until("the window ends", || {
            code = self.child.try_wait().unwrap();
            code.is_some()
        });
        code.unwrap().exit_code()
    }

    /// Ends it as a crash does.
    pub fn kill(&mut self) {
        let pid = self.child.process_id().unwrap();
        // SAFETY: nobody waited for this child yet, so the number is still its own.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn size(cols: u16, rows: u16) -> portable_pty::PtySize {
    portable_pty::PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < end, "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
