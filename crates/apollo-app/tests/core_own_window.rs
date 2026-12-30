//! What a window has for itself: popups, overlays, images, its title, its tab bar and what a
//! person dismissed. The real program in a terminal, on a real core.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`. Every test has folders and a session of its
//! own.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ghostty_vt::Terminal;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};

const PATIENCE: Duration = Duration::from_secs(20);
const CONFIG: &str = r#"onboarding = false
[update]
version_check = false
manifest_check = false
[terminal]
shell_mode = "non_login"
[[keys.command]]
key = "prefix+alt+g"
type = "popup"
command = "echo g >>~/started; echo in the popup; exec cat"
[[keys.command]]
key = "prefix+alt+t"
type = "pane"
command = "echo t >>~/started; echo in the overlay; exec cat"
[[keys.command]]
key = "prefix+alt+s"
type = "shell"
command = "echo s >>~/started"
"#;
/// 2 by 2 pixels over 12 by 6 cells.
const PICTURE: &str = r"printf '\033_Ga=T,f=24,s=2,v=2,c=12,r=6,i=7,q=2;/wAAAP8AAAD///8A\033\\'";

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
        let root = PathBuf::from(format!("/tmp/aco-{}-{name}", std::process::id()));
        for folder in ["h", "c/apollo", "c/apollo-dev", "s", "r", "t"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::set_permissions(root.join("r"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let world = Self { root, core };
        world.configure(CONFIG);
        Some(world)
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
            ("TMPDIR", path("t")),
            ("PATH", format!("{}:/usr/bin:/bin", self.core.display())),
            ("APC_SESSION", "own-window".into()),
            ("SHELL", "/bin/sh".into()),
            ("PS1", "$ ".into()),
            ("EDITOR", "f() { echo the editor has:; cat \"$1\"; cat; }; f".into()),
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
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{args:?}: {output:?}"))
    }

    /// Runs a command that must fail, and gives the error it prints.
    fn error(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        let mut said: Value = serde_json::from_slice(&output.stderr)
            .unwrap_or_else(|_| panic!("{args:?}: {output:?}"));
        said["error"].take()
    }

    fn apc(&self, args: &[&str]) -> Output {
        self.command(self.core.join("apollo-core"), args)
            .output()
            .unwrap()
    }

    fn connect(&self) -> Line {
        let mut child = self
            .command(self.core.join("apollo-core"), &["connect"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Line {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }

    /// Calls a method of core that must work.
    fn call(&self, method: &str, params: Value) -> Value {
        let answer = self.connect().call(method, params);
        assert!(answer["error"].is_null(), "{method}: {answer}");
        answer["result"].clone()
    }

    fn terminals(&self, labels: Value) -> Vec<Value> {
        let list = self.call("terminal.list", json!({"labels": labels, "all": true}));
        list["terminals"].as_array().unwrap().clone()
    }

    /// Popups and overlays, of every window.
    fn private(&self) -> usize {
        self.terminals(json!({"tui.popup": "1"})).len()
    }

    fn windows_told(&self) -> usize {
        let list = self.call("doc.list", json!({"prefix": "tui.window."}));
        list["docs"].as_array().unwrap().len()
    }

    /// Kills core. The programs run on in its holder, and the window starts core again.
    fn lose_core(&self) {
        let pid = || self.call("server.status", json!({}))["pid"].as_i64().unwrap();
        let old = pid();
        // SAFETY: core of this test only.
        unsafe { libc::kill(old as i32, libc::SIGKILL) };
        wait_until("core is back", || pid() != old);
    }

    /// How often each program of a key started.
    fn started(&self) -> String {
        let mut started: Vec<char> = std::fs::read_to_string(self.root.join("h/started"))
            .unwrap_or_default()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        started.sort_unstable();
        started.into_iter().collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.apc(&["server", "stop"]);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// One connection to core.
struct Line {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Line {
    fn call(&mut self, method: &str, params: Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(self.input, "{request}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
}

impl Drop for Line {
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

/// A window in a terminal of 120 by 30 cells, which are 10 by 20 pixels.
struct Window {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    screen: Arc<Mutex<Terminal>>,
    /// Everything the window wrote.
    output: Arc<Mutex<Vec<u8>>>,
    input: Arc<Mutex<Box<dyn Write + Send>>>,
    _master: Box<dyn MasterPty + Send>,
}

impl Window {
    fn open(world: &World, images: bool) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 30,
                cols: 120,
                pixel_width: 1200,
                pixel_height: 600,
            })
            .unwrap();
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_apollo"));
        command.env_clear();
        for (name, value) in world.environment() {
            command.env(name, value);
        }
        command.cwd(&world.root);
        let child = pair.slave.spawn_command(command).unwrap();
        let input = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let mut screen = Terminal::new(120, 30, 0).unwrap();
        screen.resize(120, 30, 10, 20).unwrap();
        if images {
            screen.enable_kitty_graphics().unwrap();
        }
        let answers = input.clone();
        screen
            .set_write_pty_callback(move |bytes| {
                let _ = answers.lock().unwrap().write_all(bytes);
            })
            .unwrap();
        let screen = Arc::new(Mutex::new(screen));
        let output = Arc::<Mutex<Vec<u8>>>::default();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let (seen, all) = (screen.clone(), output.clone());
        std::thread::spawn(move || {
            let mut bytes = [0; 16 * 1024];
            while let Ok(count @ 1..) = reader.read(&mut bytes) {
                all.lock().unwrap().extend_from_slice(&bytes[..count]);
                seen.lock().unwrap().write(&bytes[..count]);
            }
        });
        let window = Self {
            child,
            screen,
            output,
            input,
            _master: pair.master,
        };
        window.waits_for("$");
        window
    }

    fn text(&self) -> String {
        let screen = self.screen.lock().unwrap();
        screen.read_text_viewport((0, 0), (119, 29), false).unwrap()
    }

    fn waits_for(&self, text: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.text().contains(text) {
            assert!(Instant::now() < deadline, "no {text:?} on:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// What a person typed, and the program that gives it back.
    fn echoes(&self, text: &str) {
        self.types(&format!("{text}\r"));
        let deadline = Instant::now() + PATIENCE;
        while self.text().matches(text).count() < 2 {
            assert!(Instant::now() < deadline, "no {text:?} on:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn loses(&self, text: &str) {
        let deadline = Instant::now() + PATIENCE;
        while self.text().contains(text) {
            assert!(Instant::now() < deadline, "still {text:?} on:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn types(&self, text: &str) {
        self.input.lock().unwrap().write_all(text.as_bytes()).unwrap();
    }

    /// Ctrl+q, then the key.
    fn command(&self, key: &str) {
        self.types("\x11");
        std::thread::sleep(Duration::from_millis(200));
        self.types(key);
    }

    fn popup(&self) {
        self.command("\x1bg");
        self.waits_for("in the popup");
    }

    fn overlay(&self) {
        self.command("\x1bt");
        self.waits_for("in the overlay");
        // The keys go to the program again.
        self.types("\x1b");
        std::thread::sleep(Duration::from_millis(300));
    }

    /// The colors of the pictures on the screen.
    fn pictures(&self) -> Vec<u64> {
        let screen = self.screen.lock().unwrap();
        let pictures = screen.kitty_image_placements().unwrap();
        pictures.iter().map(|picture| picture.data_fingerprint).collect()
    }

    fn signal(&self, signal: i32) {
        let pid = self.child.process_id().unwrap() as i32;
        // SAFETY: the process is the one that was just started, and nobody waited for it yet.
        unsafe { libc::kill(pid, signal) };
    }

    fn ends(&mut self) {
        wait_until("the window ends", || self.child.try_wait().unwrap().is_some());
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_popup_and_an_overlay_end_with_their_window() {
    let Some(world) = World::new("end") else {
        return;
    };
    for (round, close) in [None, Some(libc::SIGTERM), Some(libc::SIGHUP)].iter().enumerate() {
        let mut window = Window::open(&world, false);
        window.overlay();
        window.popup();
        assert_eq!(world.private(), 2);
        for terminal in world.terminals(json!({"tui.popup": "1"})) {
            assert_eq!((&terminal["rm"], &terminal["keep"]), (&json!(true), &json!(false)));
        }
        let layout = world.call("doc.get", json!({"name": "tui.layout"}));
        let panes = &layout["value"]["workspaces"][0]["tabs"][0]["panes"];
        assert_eq!(panes.as_object().unwrap().len(), 1, "{layout}");
        assert_eq!(world.windows_told(), 1);

        window.echoes("only here");
        match close {
            Some(signal) => window.signal(*signal),
            None => {
                // The keys of Apollo work over a popup only after it closed.
                window.types("\x04");
                window.loses("in the popup");
                assert_eq!(world.private(), 1);
                window.command("d");
            }
        }
        window.ends();
        wait_until("its programs ended", || world.private() == 0);
        wait_until("nobody takes it for open", || world.windows_told() == 0);
        let panes = world.terminals(json!({}));
        assert_eq!(panes.len(), 1, "{panes:?}");
        let pane = panes[0]["address"].as_str().unwrap();
        let read = world.call("terminal.read", json!({"terminal": pane}));
        assert!(!read["text"].as_str().unwrap().contains("only here"), "{read}");
        assert_eq!(world.started().len(), 2 * (round + 1));
    }
}

#[test]
fn a_killed_window_leaves_nothing_for_long() {
    let Some(world) = World::new("kill") else {
        return;
    };
    let mut window = Window::open(&world, false);
    let other = Window::open(&world, false);
    other.popup();
    window.overlay();
    window.popup();
    assert_eq!(world.private(), 3);
    window.signal(libc::SIGKILL);
    window.ends();
    let panes = world.json(&["pane", "list"]);
    assert_eq!(panes["result"]["panes"].as_array().unwrap().len(), 1, "{panes}");
    wait_until("the next process ends its programs", || world.private() == 1);
    // The popup of the window that is open stays.
    other.echoes("still here");
    assert_eq!(world.private(), 1);
}

#[test]
fn a_popup_lives_through_a_lost_core_and_ends_with_its_window() {
    let Some(world) = World::new("lost") else {
        return;
    };
    let mut window = Window::open(&world, false);
    window.popup();
    world.lose_core();
    // A command that comes first must not take the window for gone.
    world.json(&["pane", "list"]);
    window.echoes("after the loss");
    wait_until("the window tells about itself again", || world.windows_told() == 1);
    window.signal(libc::SIGTERM);
    window.ends();
    wait_until("nothing is left", || world.private() == 0);
}

/// Writes the layout again and again without asking for the lease, so that changes of others
/// meet a conflict and run again.
struct Rogue {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<usize>>,
}

impl Rogue {
    fn start(world: &World) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, mut line) = (stop.clone(), world.connect());
        let thread = std::thread::spawn(move || {
            let mut written = 0;
            while !stopped.load(Ordering::Relaxed) {
                let mut doc = line.call("doc.get", json!({"name": "tui.layout"}))["result"].take();
                doc["value"]["rogue"] = json!(written);
                let write = json!({"name": "tui.layout", "value": doc["value"], "version": doc["version"]});
                if line.call("doc.set", write)["error"].is_null() {
                    written += 1;
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            written
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }

    fn stop(&mut self) -> usize {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap()
    }
}

#[test]
fn a_command_of_a_key_runs_once_when_the_layout_changes_meanwhile() {
    let Some(world) = World::new("once") else {
        return;
    };
    let window = Window::open(&world, false);
    let mut rogue = Rogue::start(&world);
    for opened in 1..=6 {
        window.overlay();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(world.private(), 1, "overlay {opened}");
        window.types("\x04");
        window.loses("in the overlay");
        window.command("\x1bs");
        window.types("\x1b");
        wait_until("the program ran", || {
            world.started().len() == 2 * opened
        });
    }
    window.popup();
    window.types("\x04");
    window.loses("in the popup");
    assert!(rogue.stop() > 50);
    assert_eq!(world.started(), "gsssssstttttt");
    wait_until("nothing is left", || world.private() == 0);
    let layout = world.call("doc.get", json!({"name": "tui.layout"}))["value"].take();
    let workspace = &layout["workspaces"][0];
    assert_eq!(workspace["tabs"][0]["panes"].as_object().unwrap().len(), 1, "{layout}");
    assert_eq!(workspace["next_pane"], 8, "each overlay had an id of its own");
}

#[test]
fn the_history_in_an_editor_leaves_no_file() {
    let Some(world) = World::new("edit") else {
        return;
    };
    let files = || std::fs::read_dir(world.root.join("t")).unwrap().count();
    let mut window = Window::open(&world, false);
    window.types("echo a line of history\r");
    window.waits_for("\na line of history");
    window.command("e");
    window.waits_for("the editor has:");
    assert_eq!((world.private(), files()), (1, 1));
    window.signal(libc::SIGKILL);
    window.ends();
    world.json(&["pane", "list"]);
    wait_until("nothing is left", || world.private() == 0 && files() == 0);
}

fn link_plugin(world: &World) {
    let folder = world.root.join("plugin");
    std::fs::create_dir_all(&folder).unwrap();
    let pane = |id: &str, placement: &str| {
        format!(
            "[[panes]]\nid = \"{id}\"\ntitle = \"The {id}\"\nplacement = \"{placement}\"\n\
             command = [\"sh\", \"-c\", \"echo this is {id}; exec cat\"]\n"
        )
    };
    let manifest = format!(
        "id = \"example.panes\"\nname = \"Panes\"\nversion = \"0.1.0\"\n\
         min_apollo_version = \"0.2.0\"\n{}{}{}{}",
        pane("small", "popup"),
        pane("over", "overlay"),
        pane("beside", "split"),
        pane("front", "zoomed"),
    );
    std::fs::write(folder.join("apollo-plugin.toml"), manifest).unwrap();
    world.json(&["plugin", "link", folder.to_str().unwrap()]);
}

#[test]
fn panes_of_plugins_are_in_the_layout_or_in_one_window() {
    let Some(world) = World::new("plug") else {
        return;
    };
    let folder = world.root.to_str().unwrap();
    world.json(&["workspace", "create", "--cwd", folder]);
    link_plugin(&world);
    let open = |entry: &str| {
        let params = json!({"plugin_id": "example.panes", "entrypoint": entry});
        ["api".to_owned(), "call".into(), "plugin.pane.open".into(), params.to_string()]
    };
    let run = |args: &[String]| world.json(&args.iter().map(String::as_str).collect::<Vec<_>>());

    for entry in ["small", "over"] {
        let args = open(entry);
        let error = world.error(&args.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(error["code"], "plugin_pane_open_failed", "{error}");
        assert_eq!(error["message"], "no apollo window is open");
    }
    assert_eq!(world.private(), 0);

    let mut window = Window::open(&world, false);
    run(&open("small"));
    window.waits_for("this is small");
    world.json(&["api", "call", "popup.close"]);
    window.loses("this is small");
    assert_eq!(world.error(&["api", "call", "popup.close"])["code"], "popup_not_open");

    let opened = run(&open("over"));
    window.waits_for("this is over");
    let overlay = opened["result"]["plugin_pane"]["pane"]["pane_id"].as_str().unwrap();
    // The window answers about a pane that only it has.
    world.json(&["pane", "get", overlay]);
    let target = json!({"pane_id": overlay}).to_string();
    let focused = world.json(&["api", "call", "plugin.pane.focus", &target]);
    assert_eq!(focused["result"]["plugin_pane"]["entrypoint"], "over");
    world.json(&["api", "call", "plugin.pane.close", &target]);
    window.loses("this is over");
    wait_until("both programs ended", || world.private() == 0);

    for entry in ["beside", "front"] {
        run(&open(entry));
        window.waits_for(&format!("this is {entry}"));
    }
    assert_eq!(world.private(), 0);
    window.command("d");
    window.ends();
    let layout = world.call("doc.get", json!({"name": "tui.layout"}))["value"].take();
    let panes = layout["workspaces"][0]["tabs"][0]["panes"].as_object().unwrap().clone();
    let entries: Vec<_> = panes.values().map(|pane| pane["plugin"]["entrypoint"].clone()).collect();
    assert_eq!(panes.len(), 3, "{layout}");
    assert!(entries.contains(&json!("beside")) && entries.contains(&json!("front")));
    assert_eq!(world.terminals(json!({})).len(), 3);
}

#[test]
fn an_image_is_there_after_a_new_window_and_a_lost_core() {
    let Some(world) = World::new("image") else {
        return;
    };
    let mut window = Window::open(&world, true);
    window.types(&format!("{PICTURE}; echo; echo below\r"));
    wait_until("the picture shows", || window.pictures().len() == 1);
    let picture = window.pictures();
    window.command("d");
    window.ends();

    let window = Window::open(&world, true);
    window.waits_for("\nbelow");
    wait_until("the picture is back", || window.pictures() == picture);

    world.lose_core();
    wait_until("the window is back too", || world.windows_told() == 1);
    window.types("echo after the loss\r");
    window.waits_for("\nafter the loss");
    wait_until("the picture stays", || window.pictures() == picture);

    window.types("printf '\\033_Ga=d,d=A\\033\\\\'\r");
    wait_until("the program took it away", || window.pictures().is_empty());
}

#[test]
fn a_terminal_without_images_gets_none() {
    let Some(world) = World::new("plain") else {
        return;
    };
    let window = Window::open(&world, false);
    let before = window.output.lock().unwrap().len();
    window.types(&format!("{PICTURE}; echo; echo below\r"));
    window.waits_for("\nbelow");
    std::thread::sleep(Duration::from_millis(500));
    let output = window.output.lock().unwrap()[before..].to_vec();
    assert!(!output.windows(3).any(|bytes| bytes == b"\x1b_G"));
    drop(window);

    let window = Window::open(&world, true);
    wait_until("a window that can shows it", || window.pictures().len() == 1);
}

#[test]
fn a_title_reaches_every_window_also_a_later_one() {
    let Some(world) = World::new("title") else {
        return;
    };
    let title = |window: &Window, title: &str| {
        let title = format!("\x1b]0;{title}\x07");
        let output = window.output.lock().unwrap();
        String::from_utf8_lossy(&output).contains(&title)
    };
    let set = world.json(&["terminal", "title", "set", "early"]);
    assert_eq!(set["result"]["reason"], "no_foreground_client", "{set}");
    let mut first = Window::open(&world, false);
    wait_until("it takes the title of before", || title(&first, "early"));
    let second = Window::open(&world, false);
    let set = world.json(&["terminal", "title", "set", "deploying"]);
    assert_eq!(set["result"]["changed"], true, "{set}");
    wait_until("both show it", || title(&first, "deploying") && title(&second, "deploying"));
    first.command("d");
    first.ends();
    let third = Window::open(&world, false);
    wait_until("a new one shows it", || title(&third, "deploying"));
    let output = second.output.lock().unwrap().len();
    let cleared = world.json(&["terminal", "title", "clear"]);
    assert_eq!(cleared["result"]["reason"], "cleared", "{cleared}");
    wait_until("the configured title is back", || {
        let output = second.output.lock().unwrap()[output..].to_vec();
        String::from_utf8_lossy(&output).contains("\x1b]0;")
    });
}

#[test]
fn only_a_window_runs_the_commands_of_its_tab_bar() {
    let Some(world) = World::new("bar") else {
        return;
    };
    world.configure(&format!(
        "{CONFIG}[ui]\ntab_bar_right = [\n\
         {{ type = \"command\", command = \"echo x >>{0}/ran; echo old; echo pane $APOLLO_ACTIVE_PANE_ID\", interval_seconds = 3600 }},\n\
         {{ type = \"command\", command = \"echo wrong; exit 3\", interval_seconds = 3600 }},\n]\n",
        world.root.display()
    ));
    let folder = world.root.to_str().unwrap();
    let made = world.json(&["workspace", "create", "--cwd", folder]);
    let pane = made["result"]["root_pane"]["pane_id"].as_str().unwrap();
    assert!(!world.root.join("ran").exists());
    let window = Window::open(&world, false);
    window.waits_for(&format!("pane {pane}"));
    assert!(!window.text().contains("wrong"));
    world.json(&["pane", "list"]);
    let ran = std::fs::read_to_string(world.root.join("ran")).unwrap();
    assert_eq!(ran, "x\n");
}

#[test]
fn what_one_window_dismissed_no_other_shows() {
    let Some(world) = World::new("seen") else {
        return;
    };
    let version = String::from_utf8(world.run(&["--version"]).stdout).unwrap();
    let version = version.split_whitespace().nth(1).unwrap().trim_start_matches('v').to_owned();
    let announcement = json!({"latest": {
        "version": version, "id": "keys", "title": "New keys", "body": "Look at the new keys",
    }});
    for folder in ["apollo", "apollo-dev"] {
        let folder = world.root.join("s").join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("product-announcements.json"), announcement.to_string()).unwrap();
        let notes = json!({"version": version, "body": "- One"}).to_string();
        for folder in ["apollo", "apollo-dev"] {
            std::fs::write(world.root.join("c").join(folder).join("release-notes.json"), &notes).unwrap();
        }
    }
    let dismiss = |method: &str, params: Value| {
        world.run(&["api", "call", method, &params.to_string()])
    };
    for (method, params, code) in [
        ("release_notes.dismiss", json!({"version": "0.0.1"}), "stale_release_notes"),
        (
            "product_announcement.dismiss",
            json!({"version": version, "id": "old"}),
            "stale_announcement",
        ),
    ] {
        let said = dismiss(method, params);
        assert_eq!(said.status.code(), Some(1));
        let said: Value = serde_json::from_slice(&said.stderr).unwrap();
        assert_eq!(said["error"]["code"], code);
    }
    let seen = || world.call("doc.get", json!({"name": "tui.seen"}))["value"].take();
    assert_eq!(seen(), Value::Null);

    let window = Window::open(&world, false);
    window.waits_for("Look at the new keys");
    window.types("\r");
    window.loses("Look at the new keys");
    let announcements = json!([format!("{version}/keys")]);
    wait_until("it is noted", || seen()["announcements"] == announcements);
    drop(window);
    let window = Window::open(&world, false);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!window.text().contains("new keys"), "{}", window.text());

    assert!(dismiss("release_notes.dismiss", json!({"version": version})).status.success());
    assert_eq!(seen(), json!({"announcements": announcements, "release_notes": [version]}));
}
