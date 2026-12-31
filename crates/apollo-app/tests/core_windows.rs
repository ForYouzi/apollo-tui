//! Windows and commands at the same time, with the real program on a real core.
#![cfg(unix)]

use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/world.rs"]
mod world;
use world::{wait_until, Window, World};

#[path = "support/slow_line.rs"]
mod slow_line;
use slow_line::slow_line;

/// The leader key of control mode, which `esc` leaves.
const CONTROL: &str = "\x11";

fn names(world: &World, list: &str, field: &str) -> Vec<String> {
    let listed = world.result(&[list, "list", "--json"]);
    listed[format!("{list}s")]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one[field].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// The folder with the sockets inside a window's process.
fn folders_of_windows() -> Vec<std::path::PathBuf> {
    std::fs::read_dir("/tmp")
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("apollo.sock").exists())
        .collect()
}

#[test]
fn two_windows_and_a_command_share_the_layout() {
    let Some(world) = World::new("two") else {
        return;
    };
    let mut first = Window::open(&world, &[]);
    first.wait_for("$");
    let mut second = Window::open(&world, &[]);
    second.wait_for("$");
    assert_eq!(
        names(&world, "workspace", "workspace_id").len(),
        1,
        "the second made none"
    );

    // What one types, the other shows.
    first.types("echo one-$((40+2))\r");
    first.wait_for("one-42");
    second.wait_for("one-42");

    // What a command changes, both show.
    let root = world.root.to_str().unwrap().to_owned();
    world.json(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "shop",
        "--no-focus",
    ]);
    world.json(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "lab",
        "--no-focus",
    ]);
    for window in [&first, &second] {
        window.types(&format!("{CONTROL}w"));
        window.wait_for("shop");
        window.wait_for("lab");
        window.types("\x1b");
        window.wait_without("shop");
    }

    // Many changes at once, none lost.
    std::thread::scope(|scope| {
        for name in ["a", "b", "c", "d"] {
            let (world, root) = (&world, &root);
            scope.spawn(move || {
                for number in 0..5 {
                    let label = format!("{name}{number}");
                    world.json(&["workspace", "create", "--cwd", root, "--label", &label]);
                }
            });
        }
    });
    let labels = names(&world, "workspace", "label");
    for name in ["a", "b", "c", "d"] {
        for number in 0..5 {
            assert!(labels.contains(&format!("{name}{number}")), "{labels:?}");
        }
    }
    let mut ids = names(&world, "workspace", "workspace_id");
    assert_eq!(ids.len(), 23);
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 23, "an id was used twice");

    // One window ends and takes no program with it.
    let before = world.programs(&world.session).len();
    assert_eq!(before, 23);
    first.types(&format!("{CONTROL}d"));
    assert!(first.end().success());
    assert_eq!(world.programs(&world.session).len(), before);
    second.types("echo two-$((40+2))\r");
    second.wait_for("two-42");
    second.child.kill().unwrap();
    second.end();
    assert_eq!(world.programs(&world.session).len(), before);
}

#[test]
fn a_command_moves_the_window_used_last_and_no_other() {
    let Some(world) = World::new("focus") else {
        return;
    };
    let first = Window::open(&world, &[]);
    first.wait_for("$");
    first.types("echo home-$((40+2))\r");
    first.wait_for("home-42");
    let second = Window::open(&world, &[]);
    second.wait_for("home-42");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    second.types("\r");

    let root = world.root.to_str().unwrap().to_owned();
    let made = world.result(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "new",
        "--focus",
    ]);
    second.wait_without("home-42");
    assert!(first.screen().contains("home-42"), "{}", first.screen());

    // A command sees what that window looks at.
    let current = world.result(&["pane", "current"]);
    assert_eq!(current["pane"]["pane_id"], made["root_pane"]["pane_id"]);

    let home = world.result(&["workspace", "list", "--json"])["workspaces"][0].clone();
    world.json(&["workspace", "focus", home["workspace_id"].as_str().unwrap()]);
    second.wait_for("home-42");
}

/// A window asks its terminal what it can do before it draws anything. Who types at once must not
/// wait for that.
#[test]
fn what_is_typed_while_a_window_starts_is_not_lost() {
    let Some(world) = World::new("early") else {
        return;
    };
    let tabs = || {
        world.json(&["tab", "list"])["result"]["tabs"]
            .as_array()
            .unwrap()
            .len()
    };
    let asks = |window: &Window| {
        wait_until("the window asks its terminal", || {
            let shown = window.shown.lock().unwrap();
            shown.windows(3).any(|bytes| bytes == b"\x1b[c")
        });
    };
    // The first one makes the first workspace too.
    let window = Window::open(&world, &[]);
    asks(&window);
    window.types("echo fir''st\r");
    window.wait_for("first");
    drop(window);

    let window = Window::open(&world, &[]);
    asks(&window);
    window.types(&format!("{CONTROL}c"));
    wait_until("a new tab", || tabs() == 2);
    drop(window);

    let window = Window::open(&world, &[]);
    asks(&window);
    window.types("echo ear''ly\r");
    window.wait_for("early");
}

/// A command knows where the window was when it began. A person can go on meanwhile, so only a
/// command that goes somewhere itself may move the window.
#[test]
fn a_command_that_goes_nowhere_asks_nothing_of_the_window() {
    let Some(world) = World::new("stay") else {
        return;
    };
    let window = Window::open_known(&world);
    let folder = world.root.to_str().unwrap();
    // It can't answer, and what it tells about itself gets old.
    let pid = window.child.process_id().unwrap() as i32;
    // SAFETY: the window that this test started.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    let asked = world.root.join("asked");
    let mut events = world
        .command(
            world.core.join("apollo-core"),
            &["events", "--doc", "apollo.layout", "--topic", "tui.ask"],
        )
        .stdout(std::fs::File::create(&asked).unwrap())
        .spawn()
        .unwrap();
    let heard = || std::fs::read_to_string(&asked).unwrap();
    let follows = || heard().matches("\"follow\"").count();
    // Until core tells this one something.
    wait_until("somebody listens", || {
        world.json(&["workspace", "rename", "w1", "here"]);
        heard().contains("apollo.layout")
    });

    world.json(&["tab", "create", "--no-focus"]);
    world.json(&["workspace", "create", "--cwd", folder, "--no-focus"]);
    world.json(&[
        "pane",
        "split",
        "w1:p1",
        "--direction",
        "right",
        "--no-focus",
    ]);
    world.json(&["agent", "list"]);
    world.json(&["tab", "list"]);
    // Where the focus falls then, the window finds out itself.
    world.json(&["pane", "close", "w1:p1"]);
    let created = world.json(&["tab", "create", "--focus"]);
    wait_until("the window is asked to go there", || follows() > 0);
    // SAFETY: as above.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
    assert_eq!(follows(), 1, "{}", heard());
    let _ = events.kill();
    let _ = events.wait();
    let tab = &created["result"]["tab"]["tab_id"];
    wait_until("the window goes there", || {
        let tabs = world.json(&["tab", "list"]);
        let mut tabs = tabs["result"]["tabs"].as_array().unwrap().iter();
        tabs.any(|one| one["tab_id"] == *tab && one["focused"] == true)
    });
}

#[test]
fn closing_and_ending_a_pane_reaches_every_window() {
    let Some(world) = World::new("close") else {
        return;
    };
    let first = Window::open(&world, &[]);
    first.wait_for("$");
    let second = Window::open(&world, &[]);
    second.wait_for("$");
    let root = world.root.to_str().unwrap().to_owned();
    let shop = world.result(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "shop",
        "--no-focus",
    ]);
    let lab = world.result(&[
        "workspace",
        "create",
        "--cwd",
        &root,
        "--label",
        "lab",
        "--no-focus",
    ]);
    let id = |made: &Value, part: &str, field: &str| made[part][field].as_str().unwrap().to_owned();
    let terminal = id(&shop, "root_pane", "terminal_id");

    world.json(&[
        "workspace",
        "close",
        &id(&shop, "workspace", "workspace_id"),
    ]);
    assert!(!names(&world, "workspace", "label").contains(&"shop".into()));
    wait_until("its program ended", || {
        let list = world.core(&["ls", "--all"]);
        !list["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|one| one["address"] == *terminal)
    });

    // A shell that ends takes its workspace along, once, though two windows see it.
    world.run(&[
        "pane",
        "send-text",
        &id(&lab, "root_pane", "pane_id"),
        "exit\n",
    ]);
    wait_until("the workspace is gone", || {
        !names(&world, "workspace", "label").contains(&"lab".into())
    });
    assert_eq!(names(&world, "workspace", "label").len(), 1);
}

/// A program in this pane that asked for the focus, and what it heard of that so far.
fn hears_the_focus(world: &World, pane: &str) -> impl Fn() -> String {
    let heard = world.root.join("heard");
    let reads = format!(
        "printf '\\033[?1004h'; stty raw -echo; cat >{}",
        heard.display()
    );
    let output = world.run(&["pane", "run", pane, &reads]);
    assert!(output.status.success(), "{output:?}");
    wait_until("the program reads", || heard.exists());
    std::thread::sleep(Duration::from_millis(500));
    move || String::from_utf8_lossy(&std::fs::read(&heard).unwrap()).into_owned()
}

/// Many terminals never say whether they have the focus. Such a window counts as if it had it.
#[test]
fn a_program_hears_of_the_focus_in_a_window_whose_terminal_says_nothing() {
    let Some(world) = World::new("silent") else {
        return;
    };
    let window = Window::open_known(&world);
    window.wait_for("$");
    world.json(&["pane", "split", "w1:p1", "--direction", "right"]);
    std::thread::sleep(Duration::from_secs(1));
    let goes = |key: &str| {
        window.types(&format!("{CONTROL}{key}"));
        std::thread::sleep(Duration::from_millis(300));
        // On its own: with the next byte, Escape would be another key.
        window.types("\x1b");
        window.wait_without("Control Mode");
    };
    goes("h");
    let heard = hears_the_focus(&world, "w1:p1");
    let before = heard();
    goes("l");
    wait_until("it lost the focus", || heard() == format!("{before}\x1b[O"));
    goes("h");
    wait_until("it has it again", || {
        heard() == format!("{before}\x1b[O\x1b[I")
    });
}

/// So a key there goes to a program that knows that somebody looks.
#[test]
fn another_window_takes_no_focus_from_one_whose_terminal_says_nothing() {
    let Some(world) = World::new("beside") else {
        return;
    };
    let other = Window::open_known(&world);
    other.wait_for("$");
    let heard = hears_the_focus(&world, "w1:p1");
    let window = Window::open_known(&world);
    std::thread::sleep(Duration::from_secs(1));
    other.types("\x1b[O");
    std::thread::sleep(Duration::from_secs(1));
    window.types("x\r");
    wait_until("the key", || heard().ends_with("x\r"));
    assert!(!heard().contains("\x1b[O"), "{:?}", heard());
}

/// Core tells the window something before anybody looks into it.
#[test]
fn a_new_window_takes_the_focus_from_no_program() {
    let Some(world) = World::new("starts") else {
        return;
    };
    world.create_workspace();
    let heard = hears_the_focus(&world, "w1:p1");
    for round in 0..6 {
        let before = heard().len();
        let window = Window::open_known(&world);
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(&heard()[before..], "\x1b[I", "window {round}");
        window.hang_up().end();
    }
}

/// Core knows nothing about the windows of before.
#[test]
fn a_program_has_the_focus_again_when_core_is_back() {
    let Some(world) = World::new("again") else {
        return;
    };
    let window = Window::open_known(&world);
    window.wait_for("$");
    let heard = hears_the_focus(&world, "w1:p1");
    window.types("\x1b[O");
    wait_until("it lost it", || heard().ends_with("\x1b[O"));
    window.types("\x1b[I");
    wait_until("it has it", || heard().ends_with("\x1b[I"));
    let before = heard();
    let status = world.call("server.status", serde_json::json!({}));
    let core = status["pid"].as_i64().unwrap();
    // SAFETY: the core that this test started.
    unsafe { libc::kill(core as i32, libc::SIGKILL) };
    wait_until("it hears it once more", || {
        heard() == format!("{before}\x1b[I")
    });
}

/// The person goes from one window to the other, and the first one says so last.
#[test]
fn a_program_keeps_the_focus_while_one_of_two_windows_has_it() {
    let Some(world) = World::new("focus") else {
        return;
    };
    let first = Window::open_known(&world);
    first.wait_for("$");
    let heard = world.root.join("heard");
    let reads = format!(
        "printf '\\033[?1004h'; stty raw -echo; cat >{}",
        heard.display()
    );
    let output = world.run(&["pane", "run", "w1:p1", &reads]);
    assert!(output.status.success(), "{output:?}");
    wait_until("the program reads", || heard.exists());
    std::thread::sleep(Duration::from_millis(500));
    let second = Window::open_known(&world);
    let last = || {
        let heard = std::fs::read(&heard).unwrap();
        String::from_utf8_lossy(&heard[heard.len().saturating_sub(3)..]).into_owned()
    };
    // Each says at first that it hasn't the focus.
    for window in [&first, &second] {
        window.types("\x1b[O");
    }
    std::thread::sleep(Duration::from_secs(1));
    first.types("\x1b[I");
    wait_until("the focus", || last() == "\x1b[I");
    for (from, to) in [(&first, &second), (&second, &first)] {
        to.types("\x1b[I");
        std::thread::sleep(Duration::from_millis(700));
        from.types("\x1b[O");
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(last(), "\x1b[I");
    }
    first.types("\x1b[O");
    wait_until("nobody looks", || last() == "\x1b[O");
}

#[test]
fn a_window_survives_the_death_of_core() {
    let Some(world) = World::new("death") else {
        return;
    };
    let mut window = Window::open(&world, &[]);
    window.wait_for("$");
    window.types("echo before-$((40+2))\r");
    window.wait_for("before-42");
    let status = world.call("server.status", serde_json::json!({}));
    let core = status["pid"].as_i64().unwrap();
    // SAFETY: the core that this test started.
    unsafe { libc::kill(core as i32, libc::SIGKILL) };
    wait_until("core is back with the pane", || {
        window.types("echo after-$((40+2))\r");
        std::thread::sleep(std::time::Duration::from_millis(300));
        window.screen().contains("after-42")
    });
    assert_eq!(names(&world, "workspace", "workspace_id").len(), 1);
    window.types(&format!("{CONTROL}d"));
    assert!(window.end().success());
}

/// Somebody stops core without Apollo. The window must not start it again.
#[test]
fn a_window_ends_when_core_was_stopped_and_leaves_it_stopped() {
    let Some(world) = World::new("gone") else {
        return;
    };
    let mut window = Window::open(&world, &[]);
    window.wait_for("$");
    let core = |args: &[&str]| {
        let output = world.command(world.core.join("apollo-core"), args).output();
        String::from_utf8(output.unwrap().stdout).unwrap()
    };
    core(&["server", "stop"]);
    let begun = std::time::Instant::now();
    while window.child.try_wait().unwrap().is_none() {
        assert!(!core(&["--json", "server", "ls"]).contains("\"running\":true"));
        assert!(begun.elapsed().as_secs() < 30, "{}", window.screen());
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(window.shows("server shut down"), "it says why");
}

#[test]
fn what_is_typed_while_core_restarts_arrives_whole_and_once() {
    let Some(world) = World::new("typed") else {
        return;
    };
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let file = world.root.join("lines");
    window.types(&format!("cat >'{}'\r", file.display()));
    let read = || std::fs::read_to_string(&file).unwrap_or_default();
    wait_until("cat runs", || file.exists());
    let mut lines = String::new();
    for round in 0..6 {
        let pid = world.call("server.status", serde_json::json!({}))["pid"].take();
        let line: String = (0..200)
            .map(|at| char::from(b'a' + (at + round) % 26))
            .collect();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100 + 70 * u64::from(round)));
                if round % 2 == 0 {
                    // SAFETY: the core that this test started.
                    unsafe { libc::kill(pid.as_i64().unwrap() as i32, libc::SIGKILL) };
                } else {
                    world.core(&["server", "restart"]);
                }
            });
            for letter in line.chars().chain(['\r']) {
                window.types(&letter.to_string());
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        lines += &format!("{line}\n");
        wait_until("the line arrived", || read().lines().count() > round.into());
        assert_eq!(read(), lines, "round {round}");
    }
}

/// The programs that carry the connections of the window with this process.
fn lines(window: u32) -> Vec<i32> {
    let pid = window.to_string();
    let mut list = std::process::Command::new("pgrep");
    let output = list
        .args(["-P", &pid, "-f", "apollo-core connect"])
        .output();
    let text = String::from_utf8(output.unwrap().stdout).unwrap();
    text.split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect()
}

/// Ends the connections of a window, and waits until it tries to get others.
fn cut(window: u32) {
    let lost = lines(window);
    assert!(!lost.is_empty());
    for pid in &lost {
        // SAFETY: a program of this test.
        unsafe { libc::kill(*pid, libc::SIGKILL) };
    }
    wait_until("another connection", || {
        let now = lines(window);
        !now.is_empty() && now.iter().all(|pid| !lost.contains(pid))
    });
}

/// Each new connection ends too, always a little later: while core opens the pane, while the window
/// asks which program it has, and while what waited goes in.
#[test]
fn typing_goes_on_when_each_new_connection_ends_too() {
    let Some(mut world) = World::new("cuts") else {
        return;
    };
    slow_line(&mut world, Duration::from_millis(100));
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let file = world.root.join("lines");
    window.types(&format!("cat >'{}'\r", file.display()));
    wait_until("cat runs", || file.exists());
    let line = |number: u32| format!("line {number} of sixty\n");
    let pid = window.child.process_id().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for later in 0..6 {
                cut(pid);
                std::thread::sleep(Duration::from_millis(300 + 50 * later));
            }
        });
        for number in 1..=60 {
            window.types(&line(number).replace('\n', "\r"));
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let typed = || std::fs::read_to_string(&file).unwrap_or_default();
    let end = Instant::now() + Duration::from_secs(15);
    while !typed().ends_with(&line(60)) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(typed(), (1..=60).map(line).collect::<String>());
}

/// A window that lives long sees many connections.
#[test]
fn a_new_connection_costs_a_window_no_thread() {
    let Some(world) = World::new("threads") else {
        return;
    };
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let pid = window.child.process_id().unwrap();
    let threads = || {
        let list = if cfg!(target_os = "macos") {
            "-M"
        } else {
            "-L"
        };
        let mut threads = std::process::Command::new("ps");
        let output = threads
            .args([list, "-p", &pid.to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).lines().count()
    };
    let cuts = |count: u32| {
        for _ in 0..count {
            cut(pid);
            // It opens its streams again, and what works only for a moment is over.
            std::thread::sleep(Duration::from_secs(1));
        }
        threads()
    };
    let first = cuts(1);
    let last = cuts(5);
    // One thread waits ten seconds after each cut, and may tell the person then. One more for each
    // stream would make it 20 on top.
    assert!(last <= first + 8, "{first} threads became {last}");
}

#[test]
fn a_window_whose_terminal_goes_leaves_nothing_behind() {
    let Some(world) = World::new("hangup") else {
        return;
    };
    let before = folders_of_windows();
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let new: Vec<_> = folders_of_windows()
        .into_iter()
        .filter(|folder| !before.contains(folder))
        .collect();
    let mut window = window.hang_up();
    wait_until("the window ends", || {
        window.child.try_wait().unwrap().is_some()
    });
    assert!(!new.is_empty());
    let pid = window.child.process_id();
    assert!(
        new.iter().any(|folder| !folder.exists()),
        "{new:?} of {pid:?} is still there"
    );
    assert_eq!(world.programs(&world.session).len(), 1);
}

/// The bytes that a window sent to its terminal since `start`.
fn sent_since(window: &Window, start: usize) -> String {
    String::from_utf8_lossy(&window.shown.lock().unwrap()[start..]).into_owned()
}

fn sent(window: &Window) -> usize {
    window.shown.lock().unwrap().len()
}

#[test]
fn a_window_that_ends_gives_its_terminal_back() {
    let Some(world) = World::new("back") else {
        return;
    };
    for signal in [None, Some(libc::SIGHUP), Some(libc::SIGTERM)] {
        let mut window = Window::open(&world, &[]);
        window.wait_for("$");
        assert!(window.shows("\x1b[?1000h"), "it takes the mouse");
        let start = sent(&window);
        match signal {
            None => window.types(&format!("{CONTROL}d")),
            // SAFETY: the window that this test started.
            Some(signal) => unsafe {
                libc::kill(window.child.process_id().unwrap() as i32, signal);
            },
        }
        assert!(window.end().success(), "{signal:?}");
        for off in ["\x1b[?1000l", "\x1b[?1003l", "\x1b[?2004l", "\x1b[?1049l"] {
            wait_until(&format!("{off:?} after {signal:?}"), || {
                sent_since(&window, start).contains(off)
            });
        }
    }
}

#[test]
fn a_terminal_shown_alone_takes_the_mouse_only_when_the_setting_says_so() {
    let Some(world) = World::new("alone") else {
        return;
    };
    let terminal = world.create_workspace();
    for capture in [false, true] {
        world.configure(&format!(
            "onboarding = false\n[ui]\nmouse_capture = {capture}\n"
        ));
        let mut window = Window::open(&world, &["terminal", "attach", &terminal]);
        window.wait_for("$");
        assert_eq!(window.shows("\x1b[?1000h"), capture);
        assert!(window.shows("\x1b[?2004h"), "a paste comes in one piece");
        assert!(!window.shows("\x1b[?u"), "only a whole window asks this");
        let start = sent(&window);
        window.types("\x02q");
        assert!(window.end().success());
        wait_until("a paste is as before", || {
            sent_since(&window, start).contains("\x1b[?2004l")
        });
    }
}

#[test]
fn a_window_asks_for_the_colors_again_when_its_terminal_says_that_it_changed() {
    let Some(world) = World::new("colors") else {
        return;
    };
    world.configure("onboarding = false\n[theme]\nname = \"terminal\"\n");
    let window = Window::open(&world, &[]);
    let questions = "\x1b]10;?\x1b\\\x1b]11;?\x1b\\";
    wait_until("it asks at the start", || window.shows(questions));
    let mut light =
        String::from("\x1b]10;rgb:0000/0000/0000\x1b\\\x1b]11;rgb:ffff/ffff/ffff\x1b\\");
    for index in 0..=u8::MAX {
        light.push_str(&format!("\x1b]4;{index};rgb:ffff/ffff/ffff\x1b\\"));
    }
    window.types(&light);
    window.wait_for("$");
    for _ in 0..2 {
        let start = sent(&window);
        // SAFETY: the window that this test started.
        unsafe { libc::kill(window.child.process_id().unwrap() as i32, libc::SIGWINCH) };
        wait_until("it asks again, though the size is the same", || {
            let sent = sent_since(&window, start);
            sent.contains(questions) && sent.contains("\x1b]4;15;?\x1b\\")
        });
        window.types("\x1b]10;rgb:eeee/eeee/eeee\x1b\\\x1b]11;rgb:1111/2222/3333\x1b\\");
    }
}

/// The titles that a window gave its terminal.
fn titles(window: &Window) -> Vec<String> {
    sent_since(window, 0)
        .split("\x1b]0;")
        .skip(1)
        .filter_map(|rest| rest.split_once('\x07'))
        .map(|(title, _)| title.to_owned())
        .collect()
}

#[test]
fn the_title_of_a_window_follows_what_it_shows() {
    let Some(world) = World::new("title") else {
        return;
    };
    world.configure(
        "onboarding = false\n[ui]\nwindow_title = \"H={hostname}|W={workspace}|T={tab}|P={pane}|O={terminal_title}\"\n",
    );
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let root = world.root.to_str().unwrap();
    let made = world.result(&["workspace", "create", "--cwd", root, "--focus"]);
    let id = |part: &str, field: &str| made[part][field].as_str().unwrap().to_owned();
    let (workspace, tab, pane) = (
        id("workspace", "workspace_id"),
        id("tab", "tab_id"),
        id("root_pane", "pane_id"),
    );
    world.json(&["workspace", "rename", &workspace, "space-a"]);
    world.json(&["tab", "rename", &tab, "tab-a"]);
    world.json(&["pane", "rename", &pane, "pane-a"]);
    let wait = |end: &str| {
        let deadline = std::time::Instant::now() + world::PATIENCE;
        while !titles(&window).last().is_some_and(|t| t.ends_with(end)) {
            assert!(
                std::time::Instant::now() < deadline,
                "no {end:?} in {:?}",
                titles(&window)
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    let says = |pane: &str, title: &str| {
        let command = format!("printf '\\033]0;{title}\\007'");
        assert!(world.run(&["pane", "run", pane, &command]).status.success());
    };
    wait("|W=space-a|T=tab-a|P=pane-a|O=");
    let title = titles(&window).pop().unwrap();
    assert!(
        title.starts_with("H=") && !title.starts_with("H=|"),
        "{title}"
    );
    says(&pane, "building");
    wait("|W=space-a|T=tab-a|P=pane-a|O=building");

    let second = world.result(&["tab", "create", "--workspace", &workspace, "--focus"]);
    wait("|W=space-a|T=title #2|P=|O=");
    let before = titles(&window).len();
    says(&pane, "hidden update");
    wait_until("the hidden pane has its title", || {
        world.result(&["pane", "get", &pane])["pane"]["terminal_title"] == "hidden update"
    });
    says(second["root_pane"]["pane_id"].as_str().unwrap(), "in front");
    wait("|W=space-a|T=title #2|P=|O=in front");
    assert!(titles(&window)[before..]
        .iter()
        .all(|title| !title.ends_with("|O=hidden update")));
    world.json(&["tab", "focus", &tab]);
    wait("|W=space-a|T=tab-a|P=pane-a|O=hidden update");
}

#[test]
fn a_window_says_at_its_start_what_is_wrong_in_the_settings() {
    let Some(world) = World::new("wrong") else {
        return;
    };
    world.configure("[keys\nprefix = \"ctrl+a\"\n");
    let window = Window::open(&world, &[]);
    window.wait_for("config.toml");
    window.wait_for("apollo config check");
}

#[test]
fn a_window_says_that_the_saved_layout_was_damaged_until_it_is_right_again() {
    let Some(world) = World::new("damaged") else {
        return;
    };
    let told = "the saved layout was damaged";
    let file = world
        .root
        .join("s/apollo-core")
        .join(&world.session)
        .join("docs.json");
    let core = |args: &[&str]| {
        let done = world.command(world.core.join("apollo-core"), args).output();
        assert!(done.unwrap().status.success(), "{args:?}");
    };
    let new_core = || {
        // One that ends just now gives no answer.
        let pid = || {
            let status = world.try_call("server.status", serde_json::json!({}));
            status.ok()?["pid"].as_i64()
        };
        let old = pid().unwrap();
        // SAFETY: the core that this test started.
        unsafe { libc::kill(old as i32, libc::SIGKILL) };
        wait_until("another core runs", || pid().is_some_and(|new| new != old));
    };
    let mut window = Window::open(&world, &[]);
    window.wait_for("$");
    world.create_workspace();
    assert!(!window.screen().contains(told));
    window.types(&format!("{CONTROL}d"));
    window.end();

    // At its start.
    core(&["server", "stop"]);
    std::fs::write(&file, "{broken").unwrap();
    let window = Window::open(&world, &[]);
    window.wait_for(told);
    // New settings don't take it away.
    world.configure("onboarding = false\n[ui]\nmouse_captur = false\n");
    assert!(world.run(&["server", "reload-config"]).status.success());
    window.wait_for("has unknown keys");
    window.wait_for(told);

    // After a change it is saved, and the next core has it.
    world.create_workspace();
    new_core();
    window.wait_without(told);
    window.wait_for("has unknown keys");

    // And when it happens to an open window.
    std::fs::write(&file, "{broken").unwrap();
    new_core();
    window.wait_for(told);
}

#[test]
fn what_happens_without_a_window_is_there_for_the_next_one() {
    let Some(world) = World::new("between") else {
        return;
    };
    world.configure(
        "onboarding = false\n[server]\nheadless_cols = 132\nheadless_rows = 41\n[ui]\npane_scrollbars = false\n",
    );
    let size = |terminal: &str| {
        let terminal = world.terminal(terminal);
        (terminal["cols"].clone(), terminal["rows"].clone())
    };
    let without = (132.into(), 41.into());
    let first = world.create_workspace();
    assert_eq!(size(&first), without);

    let mut window = Window::open(&world, &[]);
    window.wait_for("$");
    wait_until("the pane has the size of the window", || {
        size(&first) != without
    });
    let shown = size(&first);
    window.types(&format!("{CONTROL}d"));
    assert!(window.end().success());

    let pane = world.result(&["pane", "list"])["panes"][0]["pane_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = |command: &str| {
        assert!(world.run(&["pane", "run", &pane, command]).status.success());
    };
    run("echo mean''while; sleep 1; echo and la''ter");
    let second = world.create_workspace();
    assert_eq!(size(&second), without, "nobody sees the new one");
    assert_eq!(size(&first), shown, "the old one stays as it was");

    let window = Window::open(&world, &[]);
    window.wait_for("meanwhile");
    window.wait_for("and later");

    // Windows that come and go change nothing.
    for _ in 0..5 {
        let mut short = Window::open(&world, &[]);
        short.wait_for("$");
        short.types(&format!("{CONTROL}d"));
        assert!(short.end().success());
    }
    assert_eq!(names(&world, "workspace", "workspace_id").len(), 2);
    window.types("echo still he''re\r");
    window.wait_for("still here");
}

#[test]
fn a_machine_that_is_down_does_not_hold_up_the_local_one() {
    use std::os::unix::fs::PermissionsExt;

    for (name, selected) in [("down", false), ("downsel", true)] {
        let Some(mut world) = World::new(name) else {
            return;
        };
        let bin = world.root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(world.core.join("apollo-core"), bin.join("apollo-core"))
            .unwrap();
        std::fs::write(bin.join("ssh"), "#!/bin/sh\nexit 255\n").unwrap();
        std::fs::set_permissions(bin.join("ssh"), std::fs::Permissions::from_mode(0o700)).unwrap();
        world.core = bin;
        world.configure("onboarding = false\n[ui]\nsidebar_start_collapsed = false\n");
        let profile = "0123456789abcdef0123456789abcdef";
        for app in ["apollo", "apollo-dev"] {
            let folder = world.root.join("s").join(app).join("client");
            std::fs::create_dir_all(&folder).unwrap();
            let machines = serde_json::json!({
                "version": 1, "selected_profile": selected.then_some(profile),
                "ssh": [{"id": profile, "label": "Far away", "target": "test-only",
                    "session": "default", "enabled": true}],
            });
            std::fs::write(folder.join("endpoints.json"), machines.to_string()).unwrap();
        }
        // The first one starts core, the second finds it.
        for _ in 0..2 {
            let window = Window::open(&world, &[]);
            window.wait_for("$");
            window.wait_for("Local");
            window.types("echo here''with\r");
            window.wait_for("herewith");
            assert!(!window.shows("Local: connecting"), "{}", window.screen());
            assert!(!window.shows("Local: reconnecting"), "{}", window.screen());
        }
    }
}

#[test]
fn a_view_of_the_agents_reaches_an_open_window_and_goes_again() {
    let Some(world) = World::new("view") else {
        return;
    };
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    window.types(&format!("{CONTROL}b"));
    window.wait_for("Local");
    let view = serde_json::json!({
        "source": "demo", "label": "waiting",
        "filter": {"op": "eq", "field": "status", "value": "blocked"},
    });
    let set = world.json(&["api", "call", "agent.view.set", &view.to_string()]);
    assert_eq!(set["result"]["active"], true);
    window.wait_for("waiting");
    let cleared = world.json(&["api", "call", "agent.view.clear", "{}"]);
    assert_eq!(cleared["result"]["active"], false);
    window.wait_without("waiting");
}

/// Until 1.0.2 a program of Apollo worked in the background. Core does its work now.
#[test]
fn a_window_ends_the_helpers_of_an_older_apollo_and_no_program_of_somebody_else() {
    let Some(world) = World::new("name") else {
        return;
    };
    let start = |name: &str, labels: Value| {
        let run = json!({"argv": ["sleep", "300"], "name": name, "labels": labels, "keep": true,
                         "rm": true, "no_parent": true});
        world.call("terminal.run", run)["address"].take()
    };
    let old = [
        start(
            "tui-helper-2",
            json!({"tui.helper": "1", "tui.helper-version": "1.0.2"}),
        ),
        start("tui-helper-1234abcd", json!({"tui.helper": "1"})),
    ];
    let other = start("tui-helper", json!({}));
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let live = || -> Vec<Value> {
        let list = world.programs(&world.session).into_iter();
        let live = list.filter(|one| one["state"] == "live");
        live.map(|one| one["address"].clone()).collect()
    };
    wait_until("the helpers end", || {
        let live = live();
        old.iter().all(|one| !live.contains(one))
    });
    assert!(live().contains(&other));
}

#[test]
fn a_closed_pane_ends_its_program_and_leaves_the_background_alone() {
    let Some(world) = World::new("behind") else {
        return;
    };
    let runs = |pid: i32| {
        // SAFETY: signal 0 only asks whether the process is there.
        unsafe { libc::kill(pid, 0) == 0 }
    };
    // Typed into a shell, as a person does: the shell itself, and two that shall outlive it.
    let script = "echo $$ >first; nohup sleep 300 >/dev/null 2>&1 & echo $! >second; \
        perl -e 'use POSIX; fork and exit; setsid; open F, \">third\"; print F $$; close F; sleep 300'";
    for how in ["pane", "tab", "workspace", "stop"] {
        let made = world.result(&["workspace", "create", "--cwd", world.root.to_str().unwrap()]);
        let pane = made["root_pane"]["pane_id"].as_str().unwrap();
        world.run(&["pane", "run", pane, script]);
        let pids = ["first", "second", "third"].map(|file| {
            let file = world.root.join(file);
            let read = || std::fs::read_to_string(&file).unwrap_or_default();
            let screen = || String::from_utf8(world.run(&["pane", "read", pane]).stdout).unwrap();
            let until = Instant::now() + Duration::from_secs(20);
            while read().trim().parse::<i32>().is_err() {
                assert!(Instant::now() < until, "{how}, {file:?}: {}", screen());
                std::thread::sleep(Duration::from_millis(50));
            }
            let pid = read().trim().parse::<i32>().unwrap();
            std::fs::remove_file(&file).unwrap();
            pid
        });
        assert!(pids.iter().all(|pid| runs(*pid)), "{how}: {pids:?}");
        let closed = match how {
            "pane" => world.run(&["pane", "close", pane]),
            "tab" => world.run(&["tab", "close", made["tab"]["tab_id"].as_str().unwrap()]),
            "workspace" => world.run(&[
                "workspace",
                "close",
                made["workspace"]["workspace_id"].as_str().unwrap(),
            ]),
            _ => world.run(&["server", "stop"]),
        };
        assert!(closed.status.success(), "{how}: {closed:?}");
        wait_until(how, || !runs(pids[0]));
        std::thread::sleep(Duration::from_millis(500));
        for pid in &pids[1..] {
            assert!(runs(*pid), "{how}: a program in the background goes on");
            // SAFETY: a program that this test started.
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
    }
}
