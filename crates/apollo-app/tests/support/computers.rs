//! Two computers, `here` and `there`, each with its folders and a real core, and a fake `ssh`
//! between them.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`.
#![allow(dead_code)] // Each test file uses a part of it.

use std::io::{Read, Write};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde_json::Value;

#[path = "own_folders.rs"]
pub mod own_folders;
#[path = "terminal_screen.rs"]
pub mod terminal_screen;

pub const PATIENCE: Duration = Duration::from_secs(60);

/// Runs the command on the computer `there` and notes it. Only the addresses `box` and `crate`
/// exist. With a file `locked` it wants a person, whose login takes that file away.
pub const SSH: &str = r#"#!/bin/sh
host=
while [ $# -gt 0 ]; do
    case "$1" in
        -G) exit 0 ;;
        -O) exit 255 ;;
        -[BbcDEeFIiJLlmoPpQRSWw]) shift 2 ;;
        -*) shift ;;
        *) [ -z "$host" ] || break; host=$1; shift ;;
    esac
done
[ "$host" = box ] || [ "$host" = crate ] || { echo "ssh: connect to host $host port 22: Connection refused" >&2; exit 255; }
# How core lets a person sign in.
[ "$*" != 'exit 0' ] || rm -f 'ROOT/locked'
[ ! -e 'ROOT/locked' ] || { echo "you@$host: Permission denied (publickey,password)." >&2; exit 255; }
printf '%s\n' "$*" >>'ROOT/ssh.log'
cd 'ROOT/there/h' || exit 255
# No exec: when a connection breaks, its program there only sees the end of its input.
/usr/bin/env -i ENVIRONMENT /bin/sh -c "$*"
"#;

pub struct World {
    pub root: PathBuf,
    pub core: PathBuf,
    /// Of both cores. A window started with `--remote` uses the same session there as here.
    pub session: String,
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
        let world = Self {
            root: own_folders::world(name),
            core,
            session: format!("acr-{name}"),
        };
        for computer in ["here", "there"] {
            for folder in [
                "h/.local/bin",
                "c/apollo",
                "c/apollo-dev",
                "s",
                "r",
                "bin",
                "t",
            ] {
                std::fs::create_dir_all(world.path(computer).join(folder)).unwrap();
            }
            for folder in ["r", "t"] {
                let folder = world.path(computer).join(folder);
                std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            for folder in ["apollo", "apollo-dev"] {
                let config = world
                    .path(computer)
                    .join("c")
                    .join(folder)
                    .join("config.toml");
                std::fs::write(config, "onboarding = false\n").unwrap();
            }
            world.link(world.core.join("apollo-core"), computer, "apollo-core");
        }
        world.link(env!("CARGO_BIN_EXE_apollo"), "here", "apollo");
        // Nobody may start an Apollo that is there.
        let trap = format!("#!/bin/sh\necho \"$*\" >>'{}'\n", world.trap().display());
        world.program("there/bin/apollo", &trap);
        let environment: Vec<_> = world
            .environment("there")
            .iter()
            .map(|(name, value)| format!("{name}='{value}'"))
            .collect();
        let ssh = SSH
            .replace("ROOT", &world.root.display().to_string())
            .replace("ENVIRONMENT", &environment.join(" "));
        world.program("here/bin/ssh", &ssh);
        Some(world)
    }

    /// Makes a third computer, to which the address `crate` leads from now on.
    pub fn add_third(&self) {
        let ssh = self.path("here/bin/ssh");
        for folder in ["h", "c", "s", "r", "bin", "t"] {
            std::fs::create_dir_all(self.path("third").join(folder)).unwrap();
        }
        let private = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(self.path("third/r"), private).unwrap();
        self.link(self.core.join("apollo-core"), "third", "apollo-core");
        let to = |computer: &str| self.path(computer).display().to_string();
        let script = std::fs::read_to_string(&ssh).unwrap();
        self.program("here/bin/ssh-there", &script);
        self.program(
            "here/bin/ssh-third",
            &script.replace(&to("there"), &to("third")),
        );
        let here = self.path("here/bin").display().to_string();
        let choose = format!(
            "#!/bin/sh\ncase \" $* \" in *' crate '*) exec '{here}/ssh-third' \"$@\" ;; esac\n\
             exec '{here}/ssh-there' \"$@\"\n"
        );
        self.program("here/bin/ssh", &choose);
    }

    pub fn trap(&self) -> PathBuf {
        self.path("there/started")
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    pub fn link(&self, program: impl AsRef<Path>, computer: &str, name: &str) {
        symlink(program, self.path(computer).join("bin").join(name)).unwrap();
    }

    pub fn program(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn environment(&self, computer: &str) -> Vec<(&'static str, String)> {
        let path = |name: &str| self.path(computer).join(name).display().to_string();
        let mut environment = vec![
            ("HOME", path("h")),
            ("XDG_CONFIG_HOME", path("c")),
            ("XDG_STATE_HOME", path("s")),
            ("XDG_RUNTIME_DIR", path("r")),
            ("TMPDIR", path("t")),
            (
                "PATH",
                own_folders::path_with(&self.path(computer).join("bin")),
            ),
            ("APC_SESSION", self.session.clone()),
            ("SHELL", "/bin/sh".into()),
            ("PS1", "$ ".into()),
            ("TERM", "xterm-256color".into()),
        ];
        environment.extend(own_folders::desktop());
        if computer == "here" {
            // Core runs this in place of ssh.
            let ssh = self.path("here/bin/ssh").display().to_string();
            environment.push(("APC_SSH", ssh));
        } else {
            // The test makes this lead to an agent, as a login with a forwarded one has it.
            environment.push(("SSH_AUTH_SOCK", path("agent")));
        }
        environment
    }

    pub fn command(&self, computer: &str, program: &str) -> Command {
        let mut command = Command::new(self.path(computer).join("bin").join(program));
        command
            .env_clear()
            .envs(self.environment(computer))
            .current_dir(self.path(computer).join("h"))
            .stdin(Stdio::null());
        command
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command("here", "apollo").args(args).output().unwrap()
    }

    /// Runs a command that must work, and gives what it prints.
    pub fn says(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Saves the other computer as `office`.
    pub fn add_machine(&self) {
        let session = ["--remote-session", &self.session];
        self.says(
            &[
                &["machine", "add", "box", "--label", "office"],
                &session[..],
            ]
            .concat(),
        );
    }

    pub fn json(&self, args: &[&str]) -> Value {
        let text = self.says(args);
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("{args:?}: {text}"))
    }

    /// Runs a command that must fail, and gives what it says.
    pub fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    /// Whether a core runs there.
    pub fn runs(&self, computer: &str) -> bool {
        let output = self
            .command(computer, "apollo-core")
            .args(["--json", "server", "ls"])
            .output()
            .unwrap();
        let list: Value = serde_json::from_slice(&output.stdout).unwrap();
        let sessions = list["sessions"].as_array().unwrap();
        sessions.iter().any(|one| one["state"] == "running")
    }

    /// The panes that core on that computer has.
    pub fn panes(&self, computer: &str) -> Vec<Value> {
        let output = self
            .command(computer, "apollo-core")
            .args(["--json", "ls"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let mut answer: Value = serde_json::from_slice(&output.stdout).unwrap();
        let Value::Array(mut terminals) = answer["terminals"].take() else {
            panic!("{answer}");
        };
        // The helper runs beside them, and `here` also lists those of `there`.
        terminals.retain(|terminal| {
            let address = terminal["address"].as_str().unwrap();
            let name = terminal["name"].as_str().unwrap_or_default();
            !name.starts_with("tui-helper") && !address.contains('/')
        });
        terminals
    }

    /// A window of `box` alone, in the session that the test looks at.
    pub fn remote_window(&self, args: &[&str]) -> Window {
        let session = ["--remote", "box", "--session", &self.session];
        self.window(&[&session[..], args].concat())
    }

    pub fn window(&self, args: &[&str]) -> Window {
        self.window_of("apollo", args)
    }

    /// The same, started by a program in `here/bin`.
    pub fn window_of(&self, program: &str, args: &[&str]) -> Window {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 200,
                ..PtySize::default()
            })
            .unwrap();
        let mut command = CommandBuilder::new(self.path("here/bin").join(program));
        command.args(args);
        command.env_clear();
        for (name, value) in self.environment("here") {
            command.env(name, value);
        }
        command.cwd(self.path("here/h"));
        let child = pair.slave.spawn_command(command).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let screen = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&screen);
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = reader.read(&mut bytes) {
                seen.lock().unwrap().extend_from_slice(&bytes[..count]);
            }
        });
        Window {
            child,
            keys: pair.master.take_writer().unwrap(),
            _master: pair.master,
            screen,
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for computer in ["here", "there", "third"] {
            if !self.path(computer).exists() {
                continue;
            }
            // Not through `bin`: a test may have taken core away there.
            let core = |session: &str, args: &[&str]| {
                Command::new(self.core.join("apollo-core"))
                    .env_clear()
                    .envs(self.environment(computer))
                    .env("APC_SESSION", session)
                    .args(args)
                    .output()
            };
            // Every session, also one that the test did not expect.
            let list = core(&self.session, &["--json", "server", "ls"]);
            let list: Value = list
                .ok()
                .and_then(|output| serde_json::from_slice(&output.stdout).ok())
                .unwrap_or_default();
            for session in list["sessions"].as_array().into_iter().flatten() {
                let name = session["session"].as_str().unwrap_or_default();
                let _ = core(name, &["server", "stop"]);
            }
        }
        let started = std::fs::read_to_string(self.trap()).unwrap_or_default();
        own_folders::remove_world(&self.root);
        if !std::thread::panicking() {
            assert_eq!(started, "", "an apollo there was started");
        }
    }
}

pub struct Window {
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
    pub keys: Box<dyn Write + Send>,
    pub _master: Box<dyn portable_pty::MasterPty + Send>,
    pub screen: Arc<Mutex<Vec<u8>>>,
}

impl Window {
    pub fn see(&self, text: &str) {
        let end = Instant::now() + PATIENCE;
        loop {
            // A copy: the thread that reads must go on, also when this fails.
            let drawn = self.screen.lock().unwrap().clone();
            let screen = terminal_screen::text(&drawn, 200, 30);
            if screen.contains(text) {
                return;
            }
            assert!(Instant::now() < end, "never came: {text:?} in {screen:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn press(&mut self, keys: &str) {
        self.keys.write_all(keys.as_bytes()).unwrap();
    }

    /// The screen as a person sees it.
    pub fn shown(&self) -> String {
        let screen = self.screen.lock().unwrap().clone();
        terminal_screen::text(&screen, 200, 30)
    }

    /// Waits until the screen has `text`, for at most `patience`.
    pub fn sees_within(&self, text: &str, patience: Duration) {
        let end = Instant::now() + patience;
        // The name of a workspace is in capitals.
        while !self.shown().to_uppercase().contains(&text.to_uppercase()) {
            assert!(Instant::now() < end, "no {text:?} on:\n{}", self.shown());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn sees(&self, text: &str) {
        self.sees_within(text, PATIENCE);
    }

    /// Types a command again until its output is there: a window that connects takes no keys.
    pub fn types_until(&mut self, command: &str, text: &str, patience: Duration) {
        let end = Instant::now() + patience;
        while !self.shown().contains(text) {
            assert!(Instant::now() < end, "no {text:?} on:\n{}", self.shown());
            self.press(&format!("{command}\r"));
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// Clicks on what the screen shows as `text`, at its last place in a row.
    pub fn click(&mut self, text: &str) {
        let screen = self.shown().to_uppercase();
        let (row, column) = screen
            .lines()
            .enumerate()
            .find_map(|(row, line)| {
                let at = line.rfind(&text.to_uppercase())?;
                Some((row + 1, line[..at].chars().count() + 1))
            })
            .unwrap_or_else(|| panic!("no {text:?} on:\n{screen}"));
        self.press(&format!("\x1b[<0;{column};{row}M\x1b[<0;{column};{row}m"));
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn wait<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < end, "never came: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The panes with a program that runs.
pub fn running(panes: &[Value]) -> usize {
    panes
        .iter()
        .filter(|pane| pane["state"] == "live" && pane["waiting"] != true)
        .count()
}
