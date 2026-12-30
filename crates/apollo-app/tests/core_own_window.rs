//! What a window has for itself: popups, overlays, images, its title, its tab bar and what a
//! person dismissed. The real program in a terminal, on a real core.
#![cfg(unix)]

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ghostty_vt::Terminal;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};

#[path = "support/rogue.rs"]
mod rogue;
#[path = "support/world.rs"]
mod world;
use rogue::{connect, Rogue};
use world::{wait_until, World, PATIENCE};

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

/// A core of its own, with the keys of `CONFIG`.
fn new_world(name: &str) -> Option<World> {
    let world = World::new(name)?;
    world.configure(CONFIG);
    Some(world)
}

/// Runs a command that must fail, and gives the error it prints.
fn error(world: &World, args: &[&str]) -> Value {
    let (code, said) = world.fails(args);
    assert_eq!(code, 1, "{args:?}: {said}");
    let mut said: Value = serde_json::from_str(&said).unwrap_or_else(|_| panic!("{said}"));
    said["error"].take()
}

/// What runs in panes, popups and overlays, of every window.
fn terminals(world: &World) -> Vec<Value> {
    let list = world.call("terminal.list", json!({"all": true}));
    let mut terminals = list["terminals"].as_array().unwrap().clone();
    terminals.retain(|terminal| terminal["labels"]["tui.helper"].is_null());
    terminals
}

/// Popups and overlays, of every window.
fn private(world: &World) -> Vec<Value> {
    let mut private = terminals(world);
    private.retain(|terminal| terminal["labels"]["tui.popup"] == "1");
    private
}

fn windows_told(world: &World) -> usize {
    let list = world.call("doc.list", json!({"prefix": "apollo.window."}));
    list["docs"].as_array().unwrap().len()
}

/// Kills core. The programs run on in its holder, and the window starts core again.
fn lose_core(world: &World) {
    let pid = || {
        let status = world.try_call("server.status", json!({})).ok()?;
        status["pid"].as_i64()
    };
    let old = pid().unwrap();
    // SAFETY: core of this test only.
    unsafe { libc::kill(old as i32, libc::SIGKILL) };
    // One that ends takes a connection now and then, and doesn't answer.
    wait_until("core is back", || pid().is_some_and(|new| new != old));
}

/// How often each program of a key started.
fn started(world: &World) -> String {
    let mut started: Vec<char> = std::fs::read_to_string(world.root.join("h/started"))
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    started.sort_unstable();
    started.into_iter().collect()
}

/// Puts a gate into the way of core's answers, for every process of `world`. A closed gate holds
/// them back, while core still gets the calls.
fn gate_answers(world: &mut World) {
    use std::os::unix::fs::PermissionsExt;

    let folder = world.root.join("gate");
    std::fs::create_dir(&folder).unwrap();
    let program = folder.join("apollo-core");
    let script = format!(
        r#"#!/bin/sh
CORE='{0}/apollo-core'
[ "$1" = connect ] || exec "$CORE" "$@"
export CORE AT='{1}'/$PPID
sh -c 'echo $$ >"$AT.line"; exec "$CORE" connect' | sh -c 'echo $$ >"$AT.gate"; exec cat'
"#,
        world.core.display(),
        folder.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    world.core = folder;
}

/// Sends a signal to a part of the gate of this window: `gate`, or `line` behind it.
fn signal_gate(world: &World, window: &Window, part: &str, signal: i32) {
    let window = window.child.process_id().unwrap();
    let pid = std::fs::read_to_string(world.core.join(format!("{window}.{part}"))).unwrap();
    // SAFETY: a process of the script above.
    let sent = unsafe { libc::kill(pid.trim().parse().unwrap(), signal) };
    assert_eq!(sent, 0, "no {part} of the window");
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
        command.env("TMPDIR", world.root.join("t"));
        command.env(
            "EDITOR",
            "f() { echo the editor has:; cat \"$1\"; cat; }; f",
        );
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
            assert!(
                Instant::now() < deadline,
                "no {text:?} on:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// What a person typed, and the program that gives it back.
    fn echoes(&self, text: &str) {
        self.types(&format!("{text}\r"));
        let deadline = Instant::now() + PATIENCE;
        while self.text().matches(text).count() < 2 {
            assert!(
                Instant::now() < deadline,
                "no {text:?} on:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn loses(&self, text: &str) {
        let deadline = Instant::now() + PATIENCE;
        while self.text().contains(text) {
            assert!(
                Instant::now() < deadline,
                "still {text:?} on:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn types(&self, text: &str) {
        self.input
            .lock()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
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
        pictures
            .iter()
            .map(|picture| picture.data_fingerprint)
            .collect()
    }

    fn signal(&self, signal: i32) {
        let pid = self.child.process_id().unwrap() as i32;
        // SAFETY: the process is the one that was just started, and nobody waited for it yet.
        unsafe { libc::kill(pid, signal) };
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

#[test]
fn a_popup_and_an_overlay_end_with_their_window() {
    let Some(world) = new_world("end") else {
        return;
    };
    for (round, close) in [None, Some(libc::SIGTERM), Some(libc::SIGHUP)]
        .iter()
        .enumerate()
    {
        let mut window = Window::open(&world, false);
        window.overlay();
        window.popup();
        assert_eq!(private(&world).len(), 2);
        for terminal in private(&world) {
            assert_eq!(
                (&terminal["rm"], &terminal["keep"]),
                (&json!(true), &json!(false))
            );
        }
        let layout = world.call("doc.get", json!({"name": "apollo.layout"}));
        let panes = &layout["value"]["workspaces"][0]["tabs"][0]["panes"];
        assert_eq!(panes.as_object().unwrap().len(), 1, "{layout}");
        assert_eq!(windows_told(&world), 1);

        window.echoes("only here");
        match close {
            Some(signal) => window.signal(*signal),
            None => {
                // The keys of Apollo work over a popup only after it closed.
                window.types("\x04");
                window.loses("in the popup");
                assert_eq!(private(&world).len(), 1);
                window.command("d");
            }
        }
        window.ends();
        wait_until("its programs ended", || private(&world).is_empty());
        wait_until("nobody takes it for open", || windows_told(&world) == 0);
        let panes = terminals(&world);
        assert_eq!(panes.len(), 1, "{panes:?}");
        let pane = panes[0]["address"].as_str().unwrap();
        let read = world.call("terminal.read", json!({"terminal": pane}));
        assert!(
            !read["text"].as_str().unwrap().contains("only here"),
            "{read}"
        );
        assert_eq!(started(&world).len(), 2 * (round + 1));
    }
}

#[test]
fn a_killed_window_leaves_nothing_for_long() {
    let Some(world) = new_world("kill") else {
        return;
    };
    let mut window = Window::open(&world, false);
    let other = Window::open(&world, false);
    other.popup();
    window.overlay();
    window.popup();
    assert_eq!(private(&world).len(), 3);
    window.signal(libc::SIGKILL);
    window.ends();
    let panes = world.json(&["pane", "list"]);
    assert_eq!(
        panes["result"]["panes"].as_array().unwrap().len(),
        1,
        "{panes}"
    );
    wait_until("the next process ends its programs", || {
        private(&world).len() == 1
    });
    // The popup of the window that is open stays.
    other.echoes("still here");
    assert_eq!(private(&world).len(), 1);
}

#[test]
fn a_popup_lives_through_a_lost_core_and_ends_with_its_window() {
    let Some(world) = new_world("lost") else {
        return;
    };
    let mut window = Window::open(&world, false);
    window.popup();
    lose_core(&world);
    // A command that comes first must not take the window for gone.
    world.json(&["pane", "list"]);
    window.echoes("after the loss");
    wait_until("the window tells about itself again", || {
        windows_told(&world) == 1
    });
    window.signal(libc::SIGTERM);
    window.ends();
    wait_until("nothing is left", || private(&world).is_empty());
}

/// Opens a popup whose program starts while core's answer to that stays behind the gate.
fn popup_without_an_answer(world: &World, window: &Window) {
    window.types("\x11");
    // The window told core that a person uses it, so it has nothing else to ask now.
    std::thread::sleep(Duration::from_millis(1500));
    signal_gate(world, window, "gate", libc::SIGSTOP);
    window.types("\x1bg");
    wait_until("the program runs", || started(world) == "g");
}

#[test]
fn a_popup_whose_answer_is_lost_with_the_connection_opens() {
    let Some(mut world) = new_world("answer") else {
        return;
    };
    gate_answers(&mut world);
    let window = Window::open(&world, false);
    popup_without_an_answer(&world, &window);
    signal_gate(&world, &window, "gate", libc::SIGKILL);
    signal_gate(&world, &window, "line", libc::SIGKILL);
    window.waits_for("in the popup");
    window.echoes("typed after that");
    assert_eq!((private(&world).len(), started(&world).as_str()), (1, "g"));
    window.types("\x04");
    window.loses("in the popup");
    wait_until("nothing is left", || private(&world).is_empty());
}

#[test]
fn a_popup_whose_answer_comes_much_too_late_ends_unseen() {
    let Some(mut world) = new_world("late") else {
        return;
    };
    gate_answers(&mut world);
    let window = Window::open(&world, false);
    popup_without_an_answer(&world, &window);
    // Longer than a window waits for core, and then for the popup.
    std::thread::sleep(Duration::from_secs(26));
    assert_eq!(private(&world).len(), 1);
    signal_gate(&world, &window, "gate", libc::SIGCONT);
    wait_until("nobody sees it, so it ends", || private(&world).is_empty());
    assert!(!window.text().contains("in the popup"));
    window.types("\x1b");
    std::thread::sleep(Duration::from_millis(300));
    window.popup();
    assert_eq!((private(&world).len(), started(&world).as_str()), (1, "gg"));
}

#[test]
fn a_command_of_a_key_runs_once_when_the_layout_changes_meanwhile() {
    let Some(world) = new_world("once") else {
        return;
    };
    let window = Window::open(&world, false);
    let mut rogue = Rogue::start(&world);
    for opened in 1..=6 {
        window.overlay();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(private(&world).len(), 1, "overlay {opened}");
        window.types("\x04");
        window.loses("in the overlay");
        window.command("\x1bs");
        window.types("\x1b");
        wait_until("the program ran", || started(&world).len() == 2 * opened);
    }
    window.popup();
    window.types("\x04");
    window.loses("in the popup");
    assert!(rogue.stop() > 50);
    assert_eq!(started(&world), "gsssssstttttt");
    wait_until("nothing is left", || private(&world).is_empty());
    let layout = world.call("doc.get", json!({"name": "apollo.layout"}))["value"].take();
    let workspace = &layout["workspaces"][0];
    assert_eq!(
        workspace["tabs"][0]["panes"].as_object().unwrap().len(),
        1,
        "{layout}"
    );
    assert_eq!(
        workspace["next_pane"], 8,
        "each overlay had an id of its own"
    );
}

/// A world with a `claude`, one more agent that says nothing, and a key for a shell over the tab.
fn world_with_shell_overlay(name: &str) -> Option<World> {
    let world = World::new(name)?;
    let key = "[[keys.command]]\nkey = \"prefix+alt+o\"\ntype = \"pane\"\n\
               command = \"echo in the overlay; exec /bin/sh\"\n";
    world.configure(&format!("{CONFIG}{key}"));
    let folder = world.root.join("h/bin");
    std::fs::create_dir_all(&folder).unwrap();
    let idle = "printf '\\033]7501;state=idle:app=claude-code\\007'\n";
    for (name, says) in [("claude", idle), ("pi", "")] {
        let file = folder.join(name);
        std::fs::write(
            &file,
            format!("#!/bin/sh\n{says}while read -r line; do echo \"got: $line\"; done\n"),
        )
        .unwrap();
        let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&file, runs).unwrap();
    }
    Some(world)
}

/// Opens it and gives its pane, once the window told of it and the shell waits.
fn open_shell_overlay(world: &World, window: &Window) -> String {
    window.command("\x1bo");
    window.waits_for("in the overlay");
    window.types("\x1b");
    std::thread::sleep(Duration::from_millis(1200));
    let docs = world.call("doc.list", json!({"prefix": "apollo.window."}));
    let told = world.call("doc.get", json!({"name": docs["docs"][0]["name"]}));
    told["value"]["private"][0].as_str().unwrap().to_owned()
}

/// Only the window knows an overlay, so it answers what commands ask about the agent there.
#[test]
fn commands_find_an_agent_in_an_overlay() {
    let Some(world) = world_with_shell_overlay("over-agent") else {
        return;
    };
    let window = Window::open(&world, false);
    let pane = open_shell_overlay(&world, &window);
    let start = [
        "agent", "start", "reviewer", "--kind", "claude", "--pane", &pane,
    ];
    let started = world.result(&start);
    assert_eq!(started["agent"]["interactive_ready"], true, "{started}");
    for target in ["reviewer", &pane] {
        let agent = world.result(&["agent", "get", target])["agent"].take();
        assert_eq!(
            (&agent["name"], &agent["pane_id"]),
            (&json!("reviewer"), &json!(pane))
        );
    }
    assert!(world
        .run(&["agent", "prompt", "reviewer", "hello"])
        .status
        .success());
    window.waits_for("got: hello");
    let nobody = error(&world, &["agent", "get", "nobody"]);
    assert_eq!(nobody["code"], "agent_not_found");

    window.types("\x04");
    std::thread::sleep(Duration::from_millis(300));
    window.types("pi\r");
    wait_until("one that says nothing is known too", || {
        let known = world.run(&["agent", "get", &pane]);
        String::from_utf8_lossy(&known.stdout).contains("\"agent\":\"pi\"")
    });
}

/// The change of the layout runs again then, but the shell must not get the command again.
#[test]
fn an_agent_starts_once_in_an_overlay_when_the_layout_changes_meanwhile() {
    let Some(world) = world_with_shell_overlay("start-over") else {
        return;
    };

    let window = Window::open(&world, false);
    // Its folder changes all the time, which the window writes only when nobody starts a program.
    window.types(
        "exec perl -e 'while (1) { for (qw(/usr /etc /var /bin)) \
         { chdir $_; select undef, undef, undef, 0.4 } }'\r",
    );
    let mut layout = world.call("doc.get", json!({"name": "apollo.layout"}));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    layout["value"]["pending"]["another"] = json!({
        "pane": "w1:p90", "since_ms": now.unwrap().as_millis() as u64,
        "content": {"argv": ["true"]},
    });
    layout["name"] = json!("apollo.layout");
    world.call("doc.set", layout);
    let mut rogue = Rogue::start(&world);
    for at in 0..4 {
        let pane = open_shell_overlay(&world, &window);
        let name = format!("agent-{at}");
        let start = json!({"name": name, "kind": "claude", "pane_id": pane});
        let started = world.api("agent.start", start);
        assert_eq!(started["agent"]["name"], name.as_str(), "{started}");
        window.types("\x04");
        std::thread::sleep(Duration::from_millis(300));
        window.types("\x04");
        window.loses("in the overlay");
    }
    rogue.stop();
}

#[test]
fn the_history_in_an_editor_leaves_no_file() {
    let Some(world) = new_world("edit") else {
        return;
    };
    std::fs::create_dir(world.root.join("t")).unwrap();
    let files = || std::fs::read_dir(world.root.join("t")).unwrap().count();
    let mut window = Window::open(&world, false);
    window.types("echo a line of history\r");
    window.waits_for("\na line of history");
    window.command("e");
    window.waits_for("the editor has:");
    assert_eq!((private(&world).len(), files()), (1, 1));
    let told = world.call("doc.list", json!({"prefix": "apollo.window."}));
    let told = world.call("doc.get", json!({"name": told["docs"][0]["name"]}));
    world.json(&[
        "pane",
        "close",
        told["value"]["private"][0].as_str().unwrap(),
    ]);
    wait_until("closing it leaves nothing", || {
        private(&world).is_empty() && files() == 0
    });

    window.command("e");
    window.waits_for("the editor has:");
    assert_eq!((private(&world).len(), files()), (1, 1));
    window.signal(libc::SIGKILL);
    window.ends();
    world.json(&["pane", "list"]);
    wait_until("nothing is left", || {
        private(&world).is_empty() && files() == 0
    });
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
    let Some(world) = new_world("plug") else {
        return;
    };
    let folder = world.root.to_str().unwrap();
    world.json(&["workspace", "create", "--cwd", folder]);
    link_plugin(&world);
    let open = |entry: &str| {
        let params = json!({"plugin_id": "example.panes", "entrypoint": entry});
        [
            "api".to_owned(),
            "call".into(),
            "plugin.pane.open".into(),
            params.to_string(),
        ]
    };
    let run = |args: &[String]| world.json(&args.iter().map(String::as_str).collect::<Vec<_>>());

    for entry in ["small", "over"] {
        let args = open(entry);
        let error = error(&world, &args.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(error["code"], "plugin_pane_open_failed", "{error}");
        assert_eq!(error["message"], "no apollo window is open");
    }
    assert_eq!(private(&world).len(), 0);

    let mut window = Window::open(&world, false);
    run(&open("small"));
    window.waits_for("this is small");
    world.json(&["api", "call", "popup.close"]);
    window.loses("this is small");
    assert_eq!(
        error(&world, &["api", "call", "popup.close"])["code"],
        "popup_not_open"
    );

    let opened = run(&open("over"));
    window.waits_for("this is over");
    let overlay = opened["result"]["plugin_pane"]["pane"]["pane_id"]
        .as_str()
        .unwrap();
    // The window answers about a pane that only it has.
    world.json(&["pane", "get", overlay]);
    let target = json!({"pane_id": overlay}).to_string();
    let focused = world.json(&["api", "call", "plugin.pane.focus", &target]);
    assert_eq!(focused["result"]["plugin_pane"]["entrypoint"], "over");
    world.json(&["api", "call", "plugin.pane.close", &target]);
    window.loses("this is over");
    wait_until("both programs ended", || private(&world).is_empty());

    for entry in ["beside", "front"] {
        run(&open(entry));
        window.waits_for(&format!("this is {entry}"));
    }
    assert_eq!(private(&world).len(), 0);
    window.command("d");
    window.ends();
    let layout = world.call("doc.get", json!({"name": "apollo.layout"}))["value"].take();
    let panes = layout["workspaces"][0]["tabs"][0]["panes"]
        .as_object()
        .unwrap()
        .clone();
    let entries: Vec<_> = panes
        .values()
        .map(|pane| pane["plugin"]["entrypoint"].clone())
        .collect();
    assert_eq!(panes.len(), 3, "{layout}");
    assert!(entries.contains(&json!("beside")) && entries.contains(&json!("front")));
    assert_eq!(terminals(&world).len(), 3);
}

#[test]
fn an_image_is_there_after_a_new_window_and_a_lost_core() {
    let Some(world) = new_world("image") else {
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

    lose_core(&world);
    wait_until("the window is back too", || windows_told(&world) == 1);
    window.types("echo after the loss\r");
    window.waits_for("\nafter the loss");
    wait_until("the picture stays", || window.pictures() == picture);

    window.types("printf '\\033_Ga=d,d=A\\033\\\\'\r");
    wait_until("the program took it away", || window.pictures().is_empty());
}

#[test]
fn a_terminal_without_images_gets_none() {
    let Some(world) = new_world("plain") else {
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
    wait_until("a window that can shows it", || {
        window.pictures().len() == 1
    });
}

#[test]
fn a_title_reaches_every_window_also_a_later_one() {
    let Some(world) = new_world("title") else {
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
    wait_until("both show it", || {
        title(&first, "deploying") && title(&second, "deploying")
    });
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
    let Some(world) = new_world("bar") else {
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
fn new_settings_end_a_running_command_of_the_tab_bar() {
    let Some(world) = new_world("stopbar") else {
        return;
    };
    // The longest time that the setting allows.
    world.configure(&format!(
        "{CONFIG}[ui]\ntab_bar_right = [{{ type = \"command\", interval_seconds = 1, \
         timeout_seconds = 3600, command = \"(while :; do echo . >>~/runs; sleep 0.1; done) & wait\" }}]\n"
    ));
    let runs = || std::fs::read_to_string(world.root.join("h/runs")).map_or(0, |text| text.len());
    let window = Window::open(&world, false);
    wait_until("the command runs", || runs() > 10);
    world.configure(&format!(
        "{CONFIG}[ui]\ntab_bar_right = [{{ type = \"command\", command = \"echo the new one\" }}]\n"
    ));
    world.json(&["server", "reload-config"]);
    window.waits_for("the new one");
    let last = runs();
    std::thread::sleep(Duration::from_secs(1));
    // One could be on its way.
    assert!(runs() <= last + 2, "it runs on: {last}, then {}", runs());
}

/// `count` commands of the right end of the tab bar.
fn tab_bar(count: usize, command: &str, interval: u32) -> String {
    let command = format!(
        "{{ type = \"command\", command = \"{command}\", interval_seconds = {interval}, \
         timeout_seconds = 3600 }}"
    );
    let commands = vec![command; count].join(", ");
    format!("{CONFIG}[ui]\ntab_bar_right = [{commands}]\n")
}

#[test]
fn long_commands_of_tab_bars_leave_places_in_core() {
    let Some(world) = new_world("places") else {
        return;
    };
    let runs = || {
        std::fs::read_to_string(world.root.join("h/runs")).map_or(0, |text| text.lines().count())
    };
    world.configure(&tab_bar(5, "echo x >>~/runs; sleep 300", 1));
    let mut windows = [(); 3].map(|()| Window::open(&world, false));
    wait_until("they run", || runs() == 8);
    // The others gave up by now, and tried again.
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(runs(), 8, "a command runs once in a window, and 8 in all");
    let free = connect(&world).call("machine.exec", json!({"argv": ["/bin/echo", "free"]}));
    assert_eq!(free["result"]["code"], 0, "{free}");

    // A window that is killed gives its places back.
    windows[0].signal(libc::SIGKILL);
    windows[0].ends();
    wait_until("others take its places", || runs() > 8);
}

#[test]
fn a_command_that_core_refuses_is_tried_again_at_its_next_time() {
    let Some(world) = new_world("refused") else {
        return;
    };
    world.create_workspace();
    // Somebody else uses all places of core.
    let mut others: Vec<_> = (0..16).map(|_| connect(&world)).collect();
    for other in &mut others {
        let sleep = json!({"argv": ["/bin/sleep", "300"], "timeout": 300});
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "machine.exec", "params": sleep});
        writeln!(other.input, "{call}").unwrap();
    }
    std::thread::sleep(Duration::from_secs(1));
    world.configure(&tab_bar(1, "echo x >>~/runs; echo at last", 8));
    let window = Window::open(&world, false);
    std::thread::sleep(Duration::from_secs(2));
    drop(others);
    std::thread::sleep(Duration::from_secs(2));
    assert!(!world.root.join("h/runs").exists(), "not at once");
    assert!(!window.text().contains("at last"));
    window.waits_for("at last");
}

/// What a program in the pane hears when `ask` asks the terminal something.
fn asks_about_images(world: &World, window: &Window) -> String {
    let said = world.root.join("h/said");
    let _ = std::fs::remove_file(&said);
    window.types("sh ~/ask\r");
    wait_until("the program was answered", || said.exists());
    String::from_utf8_lossy(&std::fs::read(said).unwrap()).into_owned()
}

/// The name is that of its variables, which can't change any more.
#[test]
fn a_pane_keeps_the_name_that_it_started_with() {
    let Some(world) = new_world("name") else {
        return;
    };
    std::fs::write(
        world.root.join("h/ask"),
        r"stty raw -echo min 0 time 15
printf '\033[>q'
dd bs=1 count=200 of=$HOME/new 2>/dev/null
stty sane
mv $HOME/new $HOME/said
",
    )
    .unwrap();
    let off = CONFIG.replace("[terminal]\n", "[terminal]\nkitty_graphics = false\n");
    for config in [off.as_str(), CONFIG] {
        world.configure(config);
        let mut window = Window::open(&world, true);
        let said = asks_about_images(&world, &window);
        assert!(said.starts_with("\x1bP>|apollo "), "{said:?}");
        window.command("d");
        window.ends();
    }
}

#[test]
fn a_program_hears_about_images_only_when_the_setting_is_on() {
    let Some(world) = new_world("ask") else {
        return;
    };
    std::fs::write(
        world.root.join("h/ask"),
        r"stty raw -echo min 0 time 15
printf '\033_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\033\\\033[c'
dd bs=1 count=200 of=$HOME/new 2>/dev/null
stty sane
mv $HOME/new $HOME/said
",
    )
    .unwrap();
    let off = CONFIG.replace("[terminal]\n", "[terminal]\nkitty_graphics = false\n");
    // The setting, whether the terminal around Apollo shows images, and whether a program may
    // send them. Only the setting counts, as before core. The pane is the same each time.
    for (config, terminal, images) in [
        (CONFIG, true, true),
        (off.as_str(), true, false),
        (CONFIG, true, true),
        (CONFIG, false, true),
        (CONFIG, true, true),
    ] {
        world.configure(config);
        let mut window = Window::open(&world, terminal);
        let said = asks_about_images(&world, &window);
        assert_eq!(said.contains("\x1b_Gi=31;OK"), images, "{said:?}");
        assert!(said.contains("\x1b[?62;"), "{said:?}");
        if !images {
            lose_core(&world);
            wait_until("the window is back too", || windows_told(&world) == 1);
            let said = asks_about_images(&world, &window);
            assert!(!said.contains("\x1b_G"), "after a lost core: {said:?}");
        }
        window.command("d");
        window.ends();
    }
}

#[test]
fn what_one_window_dismissed_no_other_shows() {
    let Some(world) = new_world("seen") else {
        return;
    };
    let version = String::from_utf8(world.run(&["--version"]).stdout).unwrap();
    let version = version
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_start_matches('v')
        .to_owned();
    let announcement = json!({"latest": {
        "version": version, "id": "keys", "title": "New keys", "body": "Look at the new keys",
    }});
    for folder in ["apollo", "apollo-dev"] {
        let folder = world.root.join("s").join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("product-announcements.json"),
            announcement.to_string(),
        )
        .unwrap();
        let notes = json!({"version": version, "body": "- One"}).to_string();
        for folder in ["apollo", "apollo-dev"] {
            std::fs::write(
                world.root.join("c").join(folder).join("release-notes.json"),
                &notes,
            )
            .unwrap();
        }
    }
    let dismiss =
        |method: &str, params: Value| world.run(&["api", "call", method, &params.to_string()]);
    for (method, params, code) in [
        (
            "release_notes.dismiss",
            json!({"version": "0.0.1"}),
            "stale_release_notes",
        ),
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

    assert!(
        dismiss("release_notes.dismiss", json!({"version": version}))
            .status
            .success()
    );
    assert_eq!(
        seen(),
        json!({"announcements": announcements, "release_notes": [version]})
    );
}
