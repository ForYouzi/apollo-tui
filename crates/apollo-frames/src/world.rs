//! A computer of its own for one scene: home, folders, programs, core and fake `ssh`, all in one
//! temporary folder. Nothing of the person's Apollo is read or touched.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use portable_pty::CommandBuilder;
use serde_json::Value;

/// Where the temporary folders are. Paths show on some screens, so they are equally long on every
/// system: macOS reports `/tmp` as `/private/tmp`.
const PARENT: &str = if cfg!(target_os = "macos") {
    "/private/tmp"
} else {
    "/tmp/frames0"
};
/// The parent that frames show.
const SHOWN_PARENT: &str = "/tmp/frames0";
/// The folder's name in frames. The real one ends in six random letters.
const SHOWN_NAME: &str = "af-000000";

pub struct World {
    apollo: PathBuf,
    /// The folder of `apollo-core`.
    core: String,
    root: PathBuf,
    remote: bool,
}

/// An agent that reports what it is told to: each line it reads is `<state> <title>`.
const AGENT: &str = r#"#!/bin/sh
app=$(basename "$0")
[ "$app" = claude ] && app=claude-code
say() { printf '\033]7501;state=%s:app=%s\007\033]0;%s\007' "$1" "$app" "$2"; }
say idle Ready
echo "$app is ready"
while read -r state title; do
    say "$state" "$title"
    echo "$state: $title"
done
"#;

/// Prints the escape sequence given second and writes every byte it receives to the file given
/// first, at once.
const KEYS: &str = r#"#!/bin/sh
stty raw -echo
printf "$2"
printf 'listening'
exec dd bs=1 of="$1" 2>/dev/null
"#;

/// A `ssh` that runs the command in the folder of the other computer. `offline` never answers.
const SSH: &str = r#"#!/bin/sh
query= host=
while [ $# -gt 0 ]; do
    case "$1" in
        -G) query=1; shift ;;
        -O) exit 255 ;;
        -[BbcDEeFIiJLlmoPpQRSWw]) shift 2 ;;
        -[BbcDEeFIiJLlmoPpQRSWw]?*) shift ;;
        -*) shift ;;
        # Options can stand behind the host too.
        *) [ -z "$host" ] || break; host=$1; shift ;;
    esac
done
[ "$host" = demo-host ] || { echo "ssh: connect to host $host: Connection refused" >&2; exit 255; }
[ -z "$query" ] || exit 0
[ $# -gt 0 ] || exit 255
cd 'REMOTE' || exit 255
# No exec: when a connection breaks, its program there only sees the end of its input.
/usr/bin/env -i ENVIRONMENT /bin/sh -c "$*"
"#;

/// Where `apollo-core` is: `APOLLO_FRAMES_CORE` or `APOLLO_TEST_CORE`, else in `PATH`.
fn core_folder() -> Option<String> {
    let named = ["APOLLO_FRAMES_CORE", "APOLLO_TEST_CORE"];
    named
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .or_else(|| {
            std::env::split_paths(&std::env::var_os("PATH")?)
                .find(|folder| folder.join("apollo-core").is_file())
                .map(|folder| folder.to_string_lossy().into_owned())
        })
}

/// The programs of a desktop, whose place a script takes. Version 0.5.8 finds them in `PATH`.
const DESKTOP: [&str; 12] = [
    "afplay",
    "launchctl",
    "notify-send",
    "open",
    "osascript",
    "pbcopy",
    "pbpaste",
    "terminal-notifier",
    "wl-copy",
    "xclip",
    "xdg-open",
    "xsel",
];
const STAND_IN: &str = include_str!("../../apollo-app/tests/support/stand-in.sh");

fn io(what: &str) -> impl Fn(std::io::Error) -> String + '_ {
    move |error| format!("{what}: {error}")
}

impl World {
    pub fn new(apollo: &Path, config: &str) -> Result<Self, String> {
        let core = core_folder().ok_or("apollo-core is not in PATH: set APOLLO_FRAMES_CORE")?;
        fs::create_dir_all(PARENT).map_err(io(PARENT))?;
        let mut template = format!("{PARENT}/af-XXXXXX\0").into_bytes();
        // SAFETY: the template is writable and ends with NUL.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        if made.is_null() {
            return Err(io("mkdtemp")(std::io::Error::last_os_error()));
        }
        template.pop();
        let root = PathBuf::from(String::from_utf8(template).map_err(|e| e.to_string())?);
        let world = Self {
            apollo: apollo.to_owned(),
            core,
            root,
            remote: false,
        };
        for dir in [
            "home/bin",
            "home/project/src",
            "run",
            "state",
            "data",
            "cache",
            "tmp",
        ] {
            fs::create_dir_all(world.path(dir)).map_err(io(dir))?;
        }
        fs::set_permissions(world.path("run"), fs::Permissions::from_mode(0o700))
            .map_err(io("run"))?;
        world.configure("", config)?;
        world.write("home/.shrc", "PS1='$ '\n")?;
        world.write("home/project/README.md", "# project\n")?;
        world.write("home/project/src/main.rs", "fn main() {}\n")?;
        for agent in ["claude", "codex", "pi"] {
            world.program(&format!("home/bin/{agent}"), AGENT)?;
        }
        world.program("home/bin/keys", KEYS)?;
        for name in DESKTOP {
            world.program(&format!("home/bin/{name}"), STAND_IN)?;
        }
        Ok(world)
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Writes the config of this computer, or of `remote/`. A debug build has a folder of its own.
    pub fn configure(&self, computer: &str, config: &str) -> Result<(), String> {
        for folder in ["apollo", "apollo-dev"] {
            self.write(&format!("{computer}config/{folder}/config.toml"), config)?;
        }
        Ok(())
    }

    pub fn write(&self, relative: &str, content: &str) -> Result<(), String> {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap_or(&self.root)).map_err(io(relative))?;
        fs::write(path, content).map_err(io(relative))
    }

    pub fn program(&self, relative: &str, content: &str) -> Result<(), String> {
        self.write(relative, content)?;
        fs::set_permissions(self.path(relative), fs::Permissions::from_mode(0o755))
            .map_err(io(relative))
    }

    /// The names that differ between runs and systems, each with what frames show instead.
    pub fn names(&self) -> [(String, String); 2] {
        let name = self.root.file_name().unwrap_or_default().to_string_lossy();
        [
            (name.into_owned(), SHOWN_NAME.to_owned()),
            (PARENT.to_owned(), SHOWN_PARENT.to_owned()),
        ]
    }

    /// The folder and the version of the program that is recorded, and the core it runs on.
    pub fn build(&self) -> Vec<(String, String)> {
        let folder = self.apollo.parent().unwrap_or(Path::new("/"));
        let version = self
            .command(&self.apollo)
            .arg("--version")
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default();
        let version = version.split(' ').nth(1).unwrap_or("no version");
        let core = core_folder().map(|folder| {
            let program = Path::new(&folder).join("apollo-core");
            (
                program.to_string_lossy().into_owned(),
                "/core/apollo-core".to_owned(),
            )
        });
        [
            (folder.to_string_lossy().into_owned(), "/apollo".to_owned()),
            (version.to_owned(), "VERSION".to_owned()),
        ]
        .into_iter()
        .chain(core)
        .collect()
    }

    fn environment(&self) -> Vec<(&'static str, String)> {
        let path = |relative: &str| self.path(relative).to_string_lossy().into_owned();
        vec![
            ("HOME", path("home")),
            ("ENV", path("home/.shrc")),
            ("USER", "demo".into()),
            ("LOGNAME", "demo".into()),
            ("SHELL", "/bin/sh".into()),
            (
                "PATH",
                format!(
                    "{}:{}:/usr/bin:/bin:/usr/sbin:/sbin",
                    path("home/bin"),
                    self.core
                ),
            ),
            ("LANG", "en_US.UTF-8".into()),
            ("TERM", "xterm-256color".into()),
            ("COLORTERM", "truecolor".into()),
            ("XDG_CONFIG_HOME", path("config")),
            ("XDG_STATE_HOME", path("state")),
            ("XDG_DATA_HOME", path("data")),
            ("XDG_CACHE_HOME", path("cache")),
            ("XDG_RUNTIME_DIR", path("run")),
            ("TMPDIR", path("tmp")),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("APOLLO_DISABLE_SOUND", "1".into()),
            // Nothing reaches the clipboard, the notifications or the browser of the person.
            ("APOLLO_TEST_DESKTOP", path("home/bin")),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/no-bus".into()),
            ("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/no-bus".into()),
            // As over SSH: nothing is started in the person's launchd.
            ("SSH_CONNECTION", "127.0.0.1 1 127.0.0.1 2".into()),
        ]
    }

    /// Adds another computer, `demo-host`, which `ssh` reaches.
    pub fn add_remote(&mut self) -> Result<(), String> {
        self.write("remote/.shrc", "PS1='demo-host$ '\n")?;
        self.configure("remote/", "onboarding = false\n")?;
        for dir in ["bin", "run", "state", "data", "cache", "tmp"] {
            fs::create_dir_all(self.path("remote").join(dir)).map_err(io(dir))?;
        }
        fs::set_permissions(self.path("remote/run"), fs::Permissions::from_mode(0o700))
            .map_err(io("remote/run"))?;
        let environment: Vec<_> = self
            .remote_environment()
            .iter()
            .map(|(key, value)| format!("{key}='{value}'"))
            .collect();
        let remote = self.path("remote");
        self.program(
            "home/bin/ssh",
            &SSH.replace("REMOTE", &remote.to_string_lossy())
                .replace("ENVIRONMENT", &environment.join(" ")),
        )?;
        self.remote = true;
        self.core_server("start", self.remote_environment());
        // A core that nobody starts by name looks for `ssh` where a login does.
        self.core_server("start", self.environment());
        Ok(())
    }

    fn remote_environment(&self) -> Vec<(&'static str, String)> {
        let remote = self.path("remote").to_string_lossy().into_owned();
        let path = |relative: &str| format!("{remote}/{relative}");
        self.environment()
            .into_iter()
            .map(|(key, value)| {
                let value = match key {
                    "HOME" => remote.clone(),
                    "ENV" => path(".shrc"),
                    "PATH" => {
                        value.replace(&self.path("home/bin").to_string_lossy()[..], &path("bin"))
                    }
                    "XDG_CONFIG_HOME" => path("config"),
                    "XDG_STATE_HOME" => path("state"),
                    "XDG_DATA_HOME" => path("data"),
                    "XDG_CACHE_HOME" => path("cache"),
                    "XDG_RUNTIME_DIR" => path("run"),
                    "TMPDIR" => path("tmp"),
                    _ => value,
                };
                (key, value)
            })
            .collect()
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .envs(self.environment())
            .current_dir(self.path("home"));
        command
    }

    /// The program in the terminal: `apollo` with `args`.
    pub fn client(&self, args: &[&str]) -> CommandBuilder {
        let mut command = CommandBuilder::new(&self.apollo);
        command.args(args);
        command.env_clear();
        for (key, value) in self.environment() {
            command.env(key, value);
        }
        command.cwd(self.path("home"));
        command
    }

    /// Runs a command of core itself, as an agent does.
    pub fn apc(&self, args: &[&str]) -> Result<(), String> {
        let core = core_folder().ok_or("this scene needs apollo-core")?;
        let output = self
            .command(&Path::new(&core).join("apollo-core"))
            .args(args)
            .output()
            .map_err(io("apollo-core"))?;
        let said = || format!("{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        output.status.success().then_some(()).ok_or_else(said)
    }

    /// `apollo-core server <verb>` with the environment of one of the computers.
    fn core_server(&self, verb: &str, environment: Vec<(&'static str, String)>) {
        let _ = Command::new(Path::new(&self.core).join("apollo-core"))
            .env_clear()
            .envs(environment)
            .current_dir(self.path("home"))
            .args(["server", verb])
            .output();
    }

    /// Starts core before the scene, so that a program is there at once.
    pub fn start_core(&self) {
        // Programs get the variables of whoever starts core by name, else those of a login.
        self.core_server("start", self.environment());
    }

    /// Ends core and every program in it.
    pub fn stop_core(&self) {
        self.core_server("stop", self.environment());
    }

    /// Runs `apollo <args>` as a script would, and gives its JSON answer, or null without one.
    pub fn cli(&self, args: &[&str]) -> Result<Value, String> {
        Ok(serde_json::from_str(&self.output(args)?).unwrap_or(Value::Null))
    }

    /// What a command of apollo prints.
    pub fn output(&self, args: &[&str]) -> Result<String, String> {
        let output = self
            .command(&self.apollo)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(io("apollo"))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if !output.status.success() {
            return Err(format!(
                "apollo {}: {}{stdout}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        Ok(stdout.into_owned())
    }

    /// A method of the JSON API that has no command of its own.
    pub fn api(&self, method: &str, params: Value) -> Result<Value, String> {
        let mut answer = self.cli(&["api", "call", method, &params.to_string()])?;
        Ok(answer["result"].take())
    }

    pub fn git(&self, folder: &str, args: &[&str]) -> Result<(), String> {
        let output = self
            .command(Path::new("/usr/bin/git"))
            .current_dir(self.path(folder))
            .envs([
                ("GIT_AUTHOR_NAME", "demo"),
                ("GIT_AUTHOR_EMAIL", "demo@example.invalid"),
                ("GIT_COMMITTER_NAME", "demo"),
                ("GIT_COMMITTER_EMAIL", "demo@example.invalid"),
                ("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z"),
                ("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z"),
            ])
            .args(args)
            .output()
            .map_err(io("git"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).into_owned())
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        // The core here dials the other one again when that is gone, and so starts it.
        self.stop_core();
        if self.remote {
            self.core_server("stop", self.remote_environment());
        }
        if std::env::var_os("APOLLO_FRAMES_KEEP").is_none() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
