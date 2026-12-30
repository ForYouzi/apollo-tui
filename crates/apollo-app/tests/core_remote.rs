//! Other machines, with the real program on a real core at both ends and a fake `ssh` between.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`. Every test has two computers of its own,
//! `here` and `there`, each with its folders.
#![cfg(unix)]

use std::io::{Read, Write};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde_json::{json, Value};

#[path = "support/own_folders.rs"]
mod own_folders;
#[path = "support/terminal_screen.rs"]
mod terminal_screen;

const PATIENCE: Duration = Duration::from_secs(60);

/// Runs the command on the computer `there` and notes it. Only the address `box` exists.
const SSH: &str = r#"#!/bin/sh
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
[ "$host" = box ] || { echo "ssh: connect to host $host port 22: Connection refused" >&2; exit 255; }
printf '%s\n' "$*" >>'ROOT/ssh.log'
cd 'ROOT/there/h' || exit 255
# No exec: when a connection breaks, its program there only sees the end of its input.
/usr/bin/env -i ENVIRONMENT /bin/sh -c "$*"
"#;

struct World {
    root: PathBuf,
    core: PathBuf,
    /// Of both cores. A window started with `--remote` uses the same session there as here.
    session: String,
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
            world.link(env!("CARGO_BIN_EXE_apollo"), computer, "apollo");
            world.link(world.core.join("apollo-core"), computer, "apollo-core");
        }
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

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    fn link(&self, program: impl AsRef<Path>, computer: &str, name: &str) {
        symlink(program, self.path(computer).join("bin").join(name)).unwrap();
    }

    fn program(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn environment(&self, computer: &str) -> Vec<(&'static str, String)> {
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
        if computer == "there" {
            // The test makes this lead to an agent, as a login with a forwarded one has it.
            environment.push(("SSH_AUTH_SOCK", path("agent")));
        }
        environment
    }

    fn command(&self, computer: &str, program: &str) -> Command {
        let mut command = Command::new(self.path(computer).join("bin").join(program));
        command
            .env_clear()
            .envs(self.environment(computer))
            .current_dir(self.path(computer).join("h"))
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command("here", "apollo").args(args).output().unwrap()
    }

    /// Runs a command that must work, and gives what it prints.
    fn says(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Saves the other computer as `office`.
    fn add_machine(&self) {
        let session = ["--remote-session", &self.session];
        self.says(
            &[
                &["machine", "add", "box", "--label", "office"],
                &session[..],
            ]
            .concat(),
        );
    }

    fn json(&self, args: &[&str]) -> Value {
        let text = self.says(args);
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("{args:?}: {text}"))
    }

    /// Runs a command that must fail, and gives what it says.
    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    /// Whether a core runs there.
    fn runs(&self, computer: &str) -> bool {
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
    fn panes(&self, computer: &str) -> Vec<Value> {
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
        // The helper runs beside them.
        terminals.retain(|terminal| terminal["name"] != "tui-helper");
        terminals
    }

    fn window(&self, args: &[&str]) -> Window {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 200,
                ..PtySize::default()
            })
            .unwrap();
        let mut command = CommandBuilder::new(self.path("here/bin/apollo"));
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
        for computer in ["here", "there"] {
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
        own_folders::remove_world(&self.root);
    }
}

struct Window {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    keys: Box<dyn Write + Send>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
    screen: Arc<Mutex<Vec<u8>>>,
}

impl Window {
    fn see(&self, text: &str) {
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

    fn press(&mut self, keys: &str) {
        self.keys.write_all(keys.as_bytes()).unwrap();
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < end, "never came: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_machine_runs_commands_on_its_own_core_and_keeps_its_address_after_a_wrong_edit() {
    let Some(world) = World::new("cmd") else {
        return;
    };
    world.add_machine();
    let made = world.json(&[
        "--machine",
        "office",
        "workspace",
        "create",
        "--label",
        "far",
    ]);
    let pane = made["result"]["root_pane"]["pane_id"].as_str().unwrap();
    let file = world.path("there/h/made");
    world.says(&[
        "--machine",
        "office",
        "pane",
        "run",
        pane,
        "pwd > made; exec cat",
    ]);
    wait("a file of the program there", || {
        file.exists().then_some(())
    });

    // Every command had an engine of its own; the program outlives them, on that core only.
    let listed = world.json(&["--machine", "office", "workspace", "list"]);
    let workspaces = listed["result"]["workspaces"].as_array().unwrap();
    // The first window there, which adding the machine opened, made one too.
    assert_eq!(workspaces.len(), 2, "{listed}");
    assert!(
        workspaces.iter().any(|one| one["label"] == "far"),
        "{listed}"
    );
    assert_eq!(world.panes("there").len(), 2);
    assert_eq!(world.panes("here").len(), 0);

    let status = world.says(&["machine", "status", "office"]);
    assert!(status.contains("reachable"), "{status}");

    let before = world.json(&["machine", "list", "--json"]);
    let refused = world.fails(&["machine", "edit", "office", "--target", "nowhere"]);
    assert!(refused.contains("machine was not changed"), "{refused}");
    assert_eq!(world.json(&["machine", "list", "--json"]), before);

    // A stop there ends what runs there, and nothing here.
    world.says(&["workspace", "create"]);
    world.says(&["--machine", "office", "server", "stop"]);
    wait("the end of the core there", || {
        (!world.runs("there")).then_some(())
    });
    assert_eq!(world.panes("here").len(), 1);
}

#[test]
fn the_bridge_writes_nothing_but_the_answers_of_the_window_there() {
    let Some(world) = World::new("out") else {
        return;
    };
    let output = world
        .command("there", "apollo")
        .arg("remote-client-bridge")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn a_host_that_lacks_something_says_the_command_to_run_there() {
    let Some(world) = World::new("lack") else {
        return;
    };
    std::fs::remove_file(world.path("there/bin/apollo-core")).unwrap();
    for args in [&["machine", "add", "box"][..], &["--remote", "box"][..]] {
        let said = world.fails(args);
        assert!(
            said.contains("apollo-core is not installed on box; install it there with: curl "),
            "{said}"
        );
    }

    // What v0.5.8 answers. It would start its own server for a window.
    world.program(
        "there/bin/apollo",
        r#"#!/bin/sh
case "$*" in
    'status client --json') echo '{"version":"0.5.8","protocol":1,"endpoint_protocol_generation":1,"endpoint_capabilities":["surface_interest","presentation_effects_fence","health_check"],"remote_host_bridge":true,"remote_bridge_idle_timeout":true}' ;;
    'session list --json') echo '{"sessions":[]}' ;;
    *) sleep 60 ;;
esac
"#,
    );
    for args in [&["machine", "add", "box"][..], &["--remote", "box"][..]] {
        let said = world.fails(args);
        assert!(
            said.contains("Apollo 0.5.8 on box is too old for Apollo"),
            "{said}"
        );
    }
    assert_eq!(world.json(&["machine", "list", "--json"]), json!([]));
}

/// The guided setup as the window runs it: a line for each step, and an answer to some.
struct Guided {
    child: Child,
    lines: std::io::Lines<std::io::BufReader<std::process::ChildStdout>>,
}

impl Guided {
    fn start(world: &World, args: &[&str]) -> Self {
        let mut child = world
            .command("here", "apollo")
            .args(args)
            .args(["--progress", "json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = std::io::BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            lines: std::io::BufRead::lines(output),
        }
    }

    /// The next step called `name`, or the last one.
    fn step(&mut self, name: &str) -> Value {
        let mut steps = Vec::new();
        for line in &mut self.lines {
            let step: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if step["step"] == name {
                return step;
            }
            steps.push(step);
        }
        panic!("no step {name}: {steps:?}");
    }

    fn answer(&mut self, text: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{text}").unwrap();
    }
}

#[test]
fn the_guided_setup_installs_both_programs_after_one_yes() {
    let Some(world) = World::new("both") else {
        return;
    };
    for name in ["apollo", "apollo-core"] {
        std::fs::rename(
            world.path("there/bin").join(name),
            world.path("there").join(name),
        )
        .unwrap();
    }
    // What the installer of each program does, without the network.
    world.program(
        "there/bin/curl",
        &r#"#!/bin/sh
case "$*" in
    *apollo-core*) name=apollo-core ;;
    *) name=apollo ;;
esac
echo "$name" >>'THERE/installed'
echo "ln -s 'THERE/$name' '$HOME/.local/bin/$name'"
"#
        .replace("THERE", &world.path("there").display().to_string()),
    );

    let mut cancelled = Guided::start(&world, &["machine", "add", "box"]);
    let missing = cancelled.step("missing");
    let commands: Vec<_> = missing["command"].as_str().unwrap().lines().collect();
    assert_eq!(commands.len(), 2, "{missing}");
    assert!(commands[0].contains("apollo-core/releases/latest/download/install.sh"));
    assert!(commands[1].contains("apollo-tui/v"));
    drop(cancelled.child.stdin.take());
    cancelled.child.wait().unwrap();
    assert!(
        !world.path("there/installed").exists(),
        "nothing runs without a yes"
    );

    let add = ["machine", "add", "box", "--label", "office"];
    let session = ["--remote-session", &world.session];
    let mut setup = Guided::start(&world, &[&add, &session[..]].concat());
    setup.step("missing");
    setup.answer("install");
    setup.step("ready");
    let installed = std::fs::read_to_string(world.path("there/installed")).unwrap();
    assert_eq!(installed, "apollo-core\napollo\n");
    assert_eq!(
        world.json(&["machine", "list", "--json"]),
        json!([]),
        "not saved without a yes"
    );
    setup.answer("save");
    assert_eq!(setup.step("saved")["label"], "office");
}

#[test]
fn an_intel_mac_gets_no_offer_to_install_what_does_not_run_there() {
    let Some(world) = World::new("intel") else {
        return;
    };
    for name in ["apollo", "apollo-core"] {
        std::fs::remove_file(world.path("there/bin").join(name)).unwrap();
    }
    world.program(
        "there/bin/uname",
        "#!/bin/sh\ncase \"$1\" in -s) echo Darwin ;; -m) echo x86_64 ;; -v) echo RELEASE_X86_64 ;; esac\n",
    );
    world.program(
        "there/bin/curl",
        &format!(
            "#!/bin/sh\necho >>'{}'\n",
            world.path("there/ran").display()
        ),
    );
    let reason = "box is an Intel Mac. Apollo 0.5.8 is the last version for Intel Macs; there is no newer build for them.";

    for args in [&["machine", "add", "box"][..], &["--remote", "box"][..]] {
        let said = world.fails(args);
        assert!(said.contains(reason), "{said}");
        assert!(!said.contains("curl "), "{said}");
    }
    let mut setup = Guided::start(&world, &["machine", "add", "box"]);
    assert_eq!(setup.step("failed")["message"], reason);
    setup.child.wait().unwrap();
    assert!(!world.path("there/ran").exists());
    assert_eq!(world.json(&["machine", "list", "--json"]), json!([]));
}

#[test]
fn a_window_can_use_the_keys_of_the_other_machine() {
    let Some(world) = World::new("keys") else {
        return;
    };
    for folder in ["apollo", "apollo-dev"] {
        let config = world.path("there/c").join(folder).join("config.toml");
        std::fs::write(config, "onboarding = false\n[keys]\nprefix = \"ctrl+g\"\n").unwrap();
    }
    let mut window = world.window(&["--remote", "box", "--remote-keybindings", "server"]);
    window.see("$");
    window.press("\x07c");
    wait("the new tab", || {
        (world.panes("there").len() == 2).then_some(())
    });
}

#[test]
fn a_window_and_a_command_use_the_session_of_a_machine_whatever_its_login_says() {
    let Some(world) = World::new("sess") else {
        return;
    };
    // The login there names other sessions; the machine is saved with the default one.
    let ssh = std::fs::read_to_string(world.path("here/bin/ssh")).unwrap();
    let login = format!(
        "APOLLO_SESSION=other APC_SOCKET='{}' /bin/sh -c",
        world.path("there/r/other.sock").display()
    );
    world.program("here/bin/ssh", &ssh.replace("/bin/sh -c", &login));
    world.says(&["machine", "add", "box", "--label", "office"]);
    world.says(&[
        "--machine",
        "office",
        "workspace",
        "create",
        "--label",
        "bycommand",
    ]);
    let mut window = world.window(&[]);
    window.see("$");
    window.press("\x11b");
    window.see("bycommand");
}

#[test]
fn a_machine_with_an_old_and_a_new_apollo_uses_the_new_one() {
    let Some(world) = World::new("two") else {
        return;
    };
    // What v0.5.8 answers. It notes what would have reached its server.
    let old = r#"#!/bin/sh
case "$*" in
    'status client --json') echo '{"version":"0.5.8","protocol":22,"endpoint_protocol_generation":1,"endpoint_capabilities":["surface_interest","presentation_effects_fence","health_check"],"remote_host_bridge":true,"remote_bridge_idle_timeout":true}' ;;
    *'remote-api-bridge --check') echo apollo-api-bridge-v1 ;;
    *) echo "$*" >>'NOTES'; sleep 60 ;;
esac
"#;
    let notes = world.path("there/old");
    let old = old.replace("NOTES", &notes.display().to_string());
    world.add_machine();
    let workspace = ["--machine", "office", "workspace", "create", "--label"];
    world.says(&[&workspace[..], &["first"]].concat());

    // The path that this computer knows leads to the old one now, which is also first in PATH.
    symlink(
        env!("CARGO_BIN_EXE_apollo"),
        world.path("there/h/.local/bin/apollo"),
    )
    .unwrap();
    world.program("there/bin/apollo", &old);
    world.says(&[&workspace[..], &["second"]].concat());
    let mut window = world.window(&[]);
    window.see("$");
    window.press("\x11b");
    window.see("first");
    window.see("second");
    drop(window);
    world.says(&["machine", "status", "office"]);
    world.says(&["--machine", "office", "server", "stop"]);
    wait("the end of the core there", || {
        (!world.runs("there")).then_some(())
    });
    assert!(!notes.exists(), "{:?}", std::fs::read_to_string(notes));
}

#[test]
fn a_saved_machine_comes_back_after_a_lost_connection() {
    let Some(world) = World::new("back") else {
        return;
    };
    world.add_machine();
    world.says(&[
        "--machine",
        "office",
        "workspace",
        "create",
        "--label",
        "faraway",
    ]);
    let mut window = world.window(&[]);
    window.see("$");
    window.press("\x11b");
    window.see("faraway");

    let bridge = format!(
        "{}/there/bin/apollo.*remote-client-bridge",
        world.root.display()
    );
    let find = || {
        let output = Command::new("pgrep")
            .args(["-f", &bridge])
            .output()
            .unwrap();
        String::from_utf8(output.stdout)
            .unwrap()
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    };
    let lost: Vec<String> = find();
    assert!(!lost.is_empty());
    assert!(Command::new("kill")
        .arg("-9")
        .args(&lost)
        .status()
        .unwrap()
        .success());
    wait("another connection", || {
        let now: Vec<String> = find();
        (!now.is_empty() && now.iter().all(|pid| !lost.contains(pid))).then_some(())
    });
    world.says(&[
        "--machine",
        "office",
        "workspace",
        "create",
        "--label",
        "afterwards",
    ]);
    window.see("afterwards");
}

#[test]
fn a_picture_dropped_on_a_window_reaches_the_program_there_whole() {
    let Some(world) = World::new("img") else {
        return;
    };
    // The most that a picture can have.
    let picture: Vec<u8> = (0..16 * 1024 * 1024_u32).map(|n| (n / 7) as u8).collect();
    let dropped = world.path("here/h/picture.png");
    std::fs::write(&dropped, &picture).unwrap();

    let mut window = world.window(&["--remote", "box"]);
    window.see("$");
    window.press("cp ");
    window.press(&format!("\x1b[200~{}\x1b[201~", dropped.display()));
    window.see("clipboard.png");
    window.press(" copy; mv copy whole\r");
    let whole = world.path("there/h/whole");
    wait("the picture there", || whole.exists().then_some(()));
    assert!(
        std::fs::read(whole).unwrap() == picture,
        "not the same bytes"
    );
}

struct SshAgent(Child);

impl SshAgent {
    /// A real agent with one key of its own.
    fn start(folder: &Path, name: &str) -> (Self, PathBuf) {
        let socket = folder.join(format!("{name}.sock"));
        let agent = Command::new("ssh-agent")
            .args(["-D", "-a"])
            .arg(&socket)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let agent = Self(agent);
        wait("the SSH agent", || socket.exists().then_some(()));
        let key = folder.join(name);
        let made = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", name, "-f"])
            .arg(&key)
            .status()
            .unwrap();
        assert!(made.success());
        let added = Command::new("ssh-add")
            .arg(&key)
            .env("SSH_AUTH_SOCK", &socket)
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(added.success());
        (agent, socket)
    }
}

impl Drop for SshAgent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn programs_there_use_the_ssh_agent_from_here_also_after_a_reconnect() {
    let Some(world) = World::new("agt") else {
        return;
    };
    let keys = world.path("keys");
    std::fs::create_dir(&keys).unwrap();
    let agent_link = world.path("there/agent");
    let (first, socket) = SshAgent::start(&keys, "first-key");
    symlink(&socket, &agent_link).unwrap();

    let mut window = world.window(&["--remote", "box"]);
    window.see("$");
    // The same program looks again and again.
    window.press("while :; do ssh-add -l >k 2>&1; mv k keys; sleep 0.1; done\r");
    let listed = world.path("there/h/keys");
    let has = |key: &str| {
        wait(key, || {
            let text = std::fs::read_to_string(&listed).unwrap_or_default();
            text.contains(key).then_some(())
        });
    };
    has("first-key");

    drop(window);
    drop(first);
    std::fs::remove_file(&agent_link).unwrap();
    let (_second, socket) = SshAgent::start(&keys, "second-key");
    symlink(&socket, &agent_link).unwrap();
    let window = world.window(&["--remote", "box"]);
    has("second-key");
    window.see("ssh-add");
    assert_eq!(world.panes("there").len(), 1, "the program ran on");
}
