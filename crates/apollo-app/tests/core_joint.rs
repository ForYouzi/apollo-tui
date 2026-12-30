//! The Apollo app and this program on one core: a person closes one and goes on in the other, and
//! what one changes the other draws within half a second.
//!
//! `APOLLO_APP_TEST_PROGRAM` is the test program of the app (`cargo test --no-run` there). It has the
//! real window, which draws into images, so nothing opens on a screen: `src/window/look/joint.rs`
//! there reads what to do and says what it shows. Without it these tests say that they are skipped.
#![cfg(target_os = "macos")] // The keys of the app are those of a Mac.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/slow_line.rs"]
mod slow_line;
#[path = "support/world.rs"]
mod world;
use slow_line::slow_line;
use world::{terminal_screen, wait_until, Window, World, PATIENCE};

/// From the key to the picture of the other one. The owner's number: it doesn't grow with the load.
const AT_ONCE: Duration = Duration::from_millis(500);
const ROUNDS: usize = 5;
/// The leader key.
const CONTROL: &str = "\x11";
const CONFIG: &str = r#"onboarding = false
[keys]
move_tab_next = "prefix+y"
move_tab_previous = "prefix+t"
swap_pane_right = "prefix+u"
swap_pane_left = "prefix+i"
[ui]
confirm_close = false
sidebar_start_collapsed = false
"#;

fn new_world(name: &str) -> Option<World> {
    if std::env::var_os("APOLLO_APP_TEST_PROGRAM").is_none() {
        eprintln!("not tested: APOLLO_APP_TEST_PROGRAM is not set to the test program of the app");
        return None;
    }
    let mut world = World::new(name)?;
    // The app's test takes no session that could be a person's.
    world.session = format!("dev-{name}");
    world.configure(CONFIG);
    for folder in ["app", "pictures"] {
        std::fs::create_dir(world.root.join(folder)).unwrap();
    }
    Some(world)
}

/// The window of the app.
struct App {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<(Instant, Value)>,
    shows: Value,
}

impl App {
    fn open(world: &World) -> Self {
        let log = std::fs::File::create(world.root.join("app.log")).unwrap();
        let program = std::env::var_os("APOLLO_APP_TEST_PROGRAM").unwrap();
        let args = [
            "--exact",
            "window::look::joint::plays_along",
            "--nocapture",
            "--test-threads=1",
        ];
        let mut child = world
            .command(program, &args)
            .env("APOLLO_JOINT", "1")
            .env("APOLLO_ON_CORE", world.root.join("pictures"))
            .env("APOLLO_APP_HOME", world.root.join("app"))
            .env("APOLLO_APP_NO_UPDATE", "1")
            .env("APOLLO_APP_NO_SOUND", "1")
            .env("TMPDIR", &world.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .unwrap();
        let (tell, lines) = channel();
        let output = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let at = Instant::now();
                // The name of the test can be before the first one.
                if let Some((_, said)) = line.split_once("JOINT ") {
                    let _ = tell.send((at, serde_json::from_str(said).unwrap()));
                }
            }
        });
        let input = child.stdin.take();
        Self {
            child,
            input,
            lines,
            shows: Value::Null,
        }
    }

    /// When it was told.
    fn tell(&mut self, order: &Value) -> Instant {
        let at = Instant::now();
        writeln!(self.input.as_mut().unwrap(), "{order}").unwrap();
        at
    }

    fn keys(&mut self, keys: &str) -> Instant {
        self.tell(&json!({"keys": keys}))
    }

    /// Runs a command of the app, which must work.
    fn run(&mut self, command: &str, args: Value) -> Instant {
        let at = self.tell(&json!({"run": command, "args": args}));
        let end = Instant::now() + PATIENCE;
        loop {
            let line = self.next(end, command).1;
            if line["did"]["run"] == command {
                assert!(line["reply"]["error"].is_null(), "{command}: {line}");
                return at;
            }
        }
    }

    /// The next line. What it shows is kept.
    fn next(&mut self, end: Instant, what: &str) -> (Instant, Value) {
        let left = end.saturating_duration_since(Instant::now());
        match self.lines.recv_timeout(left) {
            Ok((at, line)) => {
                if !line["shows"].is_null() {
                    self.shows = line["shows"].clone();
                }
                (at, line)
            }
            Err(RecvTimeoutError::Timeout) => panic!("the app never showed {what}: {}", self.shows),
            Err(RecvTimeoutError::Disconnected) => panic!("the app ended: {what}"),
        }
    }

    /// How long after `begun` it had drawn something that `fits`.
    fn draws(&mut self, begun: Instant, what: &str, fits: impl Fn(&Value) -> bool) -> Duration {
        let end = begun + PATIENCE;
        loop {
            let (at, line) = self.next(end, what);
            if !line["shows"].is_null() && fits(&line["shows"]) {
                return at.saturating_duration_since(begun);
            }
        }
    }

    /// Waits until it shows what the layout in core says.
    fn agrees(&mut self, world: &World) {
        let end = Instant::now() + PATIENCE;
        loop {
            while let Ok((_, mut line)) = self.lines.try_recv() {
                if !line["shows"].is_null() {
                    self.shows = line["shows"].take();
                }
            }
            let layout = document(world);
            let entries = |name: &str| layout[name].as_object().cloned().unwrap_or_default();
            // A program that takes long to end leaves its entry for a repair, but it has to end.
            let ended = |terminal: &String| {
                let record = world.try_call("terminal.get", json!({"terminal": terminal}));
                record.is_err() || record.is_ok_and(|record| record["state"] == "finished")
            };
            let settled = entries("pending").is_empty() && entries("closing").keys().all(ended);
            if settled && places(&self.shows["layout"]) == places(&layout) {
                return;
            }
            assert!(
                Instant::now() < end,
                "the app shows {}\nand the layout is {}\npending: {}, closing: {}",
                places(&self.shows["layout"]),
                places(&layout),
                layout["pending"],
                layout["closing"]
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A person closes the window.
    fn close(mut self) {
        self.input.take();
        let end = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                return;
            }
            assert!(Instant::now() < end, "the app doesn't end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn document(world: &World) -> Value {
    world.call("doc.get", json!({"name": "apollo.layout"}))["value"].take()
}

/// The panes under a split in one direction, with their shares of the room: a row of three is two
/// splits in the layout, and which two is up to who writes it.
fn row(node: &Value, split: &Value, share: f64, into: &mut Vec<Value>) {
    if node["split"] != *split || node["pane"].is_string() {
        into.push(json!([(share * 1000.0).round(), tree(node)]));
        return;
    }
    let first = node["ratio"].as_f64().unwrap();
    row(&node["first"], split, share * first, into);
    row(&node["second"], split, share * (1.0 - first), into);
}

fn tree(node: &Value) -> Value {
    if node["split"].is_null() {
        return node["pane"].clone();
    }
    let mut parts = Vec::new();
    row(node, &node["split"], 1.0, &mut parts);
    json!([node["split"], parts])
}

/// Where everything is: ids, names, the splits with their ratios, and the program of each pane.
fn places(layout: &Value) -> Value {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    list(&layout["workspaces"])
        .iter()
        .map(|space| {
            let tabs: Vec<_> = list(&space["tabs"])
                .iter()
                .map(|tab| {
                    let panes = tab["panes"].as_object().cloned().unwrap_or_default();
                    let panes: Vec<_> = panes
                        .iter()
                        .map(|(id, pane)| json!([id, pane["terminal"], pane["label"]]))
                        .collect();
                    json!([tab["id"], tab["name"], tree(&tab["layout"]), panes])
                })
                .collect();
            json!([space["id"], space["name"], tabs])
        })
        .collect()
}

/// The programs of the session with their process numbers. Core lists a terminal
/// a moment before its program runs, so this waits until each of them has one.
fn programs(world: &World) -> Vec<(String, u64)> {
    let mut own = Vec::new();
    wait_until("every pane has its program", || {
        let list = world.call("terminal.list", json!({}));
        let all = list["terminals"].as_array().unwrap().iter();
        let found: Option<Vec<_>> = all
            .filter(|one| one["labels"]["apollo.pane"].is_string())
            .map(|one| Some((one["address"].as_str()?.to_owned(), one["pid"].as_u64()?)))
            .collect();
        own = found.unwrap_or_default();
        !own.is_empty()
    });
    own.sort();
    own
}

/// The window of this program, and when each part of its output came.
struct Tui {
    window: Window,
    came: Arc<Mutex<Vec<(Instant, usize)>>>,
    over: Arc<AtomicBool>,
}

impl Tui {
    fn open(world: &World) -> Self {
        let window = Window::open(world, &[]);
        let came = Arc::<Mutex<Vec<(Instant, usize)>>>::default();
        let over = Arc::<AtomicBool>::default();
        let (shown, times, ends) = (window.shown.clone(), came.clone(), over.clone());
        std::thread::spawn(move || {
            let mut known = 0;
            while !ends.load(Ordering::Relaxed) {
                let now = shown.lock().unwrap().len();
                if now != known {
                    known = now;
                    times.lock().unwrap().push((Instant::now(), now));
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        Self { window, came, over }
    }

    /// Types in control mode, and gives when the last key was typed.
    fn command(&self, keys: &str) -> Instant {
        if !self.window.screen().contains("Control Mode") {
            self.window.types(CONTROL);
            self.window.wait_for("Control Mode");
        }
        let at = Instant::now();
        self.window.types(keys);
        at
    }

    fn leaves_control_mode(&self) {
        if self.window.screen().contains("Control Mode") {
            self.window.types("\x1b");
            self.window.wait_without("Control Mode");
        }
    }

    /// Fills in the field that `keys` opens, and gives when the last key was typed.
    fn fills(&self, keys: &str, text: &str) -> Instant {
        self.command(keys);
        std::thread::sleep(Duration::from_millis(300));
        self.window.types("\x15");
        self.window.types(text);
        std::thread::sleep(Duration::from_millis(100));
        let at = Instant::now();
        self.window.types("\r");
        at
    }

    /// How long after `begun` it had drawn something that `fits`. The screen is worked out
    /// afterwards, so that this takes no time from it.
    fn draws(&self, begun: Instant, what: &str, fits: impl Fn(&str) -> bool) -> Duration {
        wait_until(what, || fits(&self.window.screen()));
        // Its output can be here a moment before the time of it is noted.
        let mut drawn = None;
        wait_until(what, || {
            let came = self.came.lock().unwrap().clone();
            let bytes = self.window.shown.lock().unwrap().clone();
            drawn = came
                .iter()
                .filter(|(at, _)| *at >= begun)
                .find(|(_, end)| fits(&terminal_screen::text(&bytes[..*end], 120, 30)))
                .map(|(at, _)| *at);
            drawn.is_some()
        });
        let at = drawn.unwrap();
        at.duration_since(begun)
    }

    fn close(mut self) {
        self.command("d");
        assert!(self.window.end().success());
    }
}

impl Drop for Tui {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        let _ = self.window.child.kill();
        let _ = self.window.child.wait();
    }
}

/// Two workspaces, two tabs, and two programs side by side that wait for a person.
fn arrange(world: &World) {
    let folder = world.root.to_str().unwrap();
    let does = |args: &[&str]| {
        let output = world.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    does(&["workspace", "create", "--cwd", folder, "--label", "shop"]);
    does(&[
        "pane",
        "split",
        "w1:p1",
        "--direction",
        "right",
        "--ratio",
        "0.4",
    ]);
    does(&["tab", "rename", "w1:t1", "code"]);
    does(&["tab", "create", "--workspace", "w1", "--label", "logs"]);
    does(&["workspace", "create", "--cwd", folder, "--label", "lab"]);
    does(&["pane", "rename", "w1:p2", "builder"]);
    for (pane, text) in [("w1:p1", "left"), ("w1:p2", "right")] {
        let line = format!("PS1='{text}> '; kept={text}-kept; clear");
        does(&["pane", "run", pane, &line]);
    }
    does(&["workspace", "focus", "w1"]);
    does(&["tab", "focus", "w1:t1"]);
}

fn has(text: &str) -> impl Fn(&str) -> bool + '_ {
    // The name of a workspace is in capitals.
    move |screen| screen.to_uppercase().contains(&text.to_uppercase())
}

#[test]
fn a_person_closes_one_of_the_two_programs_and_goes_on_in_the_other() {
    let Some(world) = new_world("goon") else {
        return;
    };
    arrange(&world);
    let window = Tui::open(&world);
    window.window.wait_for("left> ");
    let before = programs(&world);
    assert_eq!(before.len(), 4);
    window.close();

    // On in the app: everything is there, in its place, and nothing was started again.
    let mut app = App::open(&world);
    app.agrees(&world);
    assert_eq!(programs(&world), before);
    let id = json!({"pane": "w1:p1"});
    app.run("pane.focus", id);
    app.keys("cmd-shift-d");
    wait_until("a pane from the app", || programs(&world).len() == 5);
    app.run("tab.rename", json!({"id": "w1:t2", "name": "from the app"}));
    app.agrees(&world);
    let after = programs(&world);
    assert!(before.iter().all(|one| after.contains(one)), "{after:?}");
    app.close();

    // And back.
    let window = Tui::open(&world);
    window.window.wait_for("from the app");
    window.window.wait_for("left> ");
    assert_eq!(programs(&world), after);
    let typed = world.run(&["pane", "run", "w1:p1", "echo $kept-on"]);
    assert!(typed.status.success(), "{typed:?}");
    window.window.wait_for("left-kept-on");
    window.command("c");
    wait_until("a tab from here", || programs(&world).len() == 6);
    let last = programs(&world);
    window.close();
    let mut app = App::open(&world);
    app.agrees(&world);
    assert_eq!(programs(&world), last);
    let tabs = &app.shows["layout"]["workspaces"][0]["tabs"];
    assert_eq!(tabs.as_array().unwrap().len(), 3, "{tabs}");
    app.close();
}

/// A person looks at a tab in the app only. The window here has another size, but doesn't show it.
#[test]
fn a_tab_that_only_the_app_shows_keeps_its_size() {
    let Some(world) = new_world("size") else {
        return;
    };
    arrange(&world);
    let mut app = App::open(&world);
    app.agrees(&world);
    app.run("pane.focus", json!({"pane": "w1:p1"}));
    let size = |terminal: &str| {
        let record = world.call("terminal.get", json!({"terminal": terminal}));
        (record["cols"].clone(), record["rows"].clone())
    };
    let new_tab = |app: &mut App| {
        let before = programs(&world);
        app.keys("cmd-t");
        wait_until("a tab from the app", || {
            programs(&world).len() == before.len() + 1
        });
        app.agrees(&world);
        let mut now = programs(&world).into_iter();
        now.find(|one| !before.contains(one)).unwrap().0
    };
    let stays = |terminal: &str, wanted: &(Value, Value), when: &str| {
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            assert_eq!(size(terminal), *wanted, "{when}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    // The app is alone, so this is the size that it gives a tab.
    let first = new_tab(&mut app);
    let alone = size(&first);
    stays(&first, &alone, "the app is alone");

    let tui = Tui::open(&world);
    tui.window.wait_for("left> ");
    stays(&first, &alone, "a window opened on another tab");

    let second = new_tab(&mut app);
    stays(&second, &alone, "a new tab while the window is open");
    assert!(tui.window.screen().contains("left> "));
    app.close();
    tui.close();
}

/// What was measured: from which of the two, what, and how long.
#[derive(Default)]
struct Times(Vec<(&'static str, &'static str, Duration)>);

impl Times {
    fn note(&mut self, from: &'static str, what: &'static str, took: Duration) {
        eprintln!("{what} from {from}: {} ms", took.as_millis());
        self.0.push((from, what, took));
    }

    /// Prints the middle and the longest time of each action, and gives those that took longer than `limit`.
    fn table(&self, limit: Duration) -> Vec<String> {
        let mut kinds: Vec<(&str, &str)> = Vec::new();
        for (from, what, _) in &self.0 {
            if !kinds.contains(&(*from, *what)) {
                kinds.push((*from, *what));
            }
        }
        let mut late = Vec::new();
        eprintln!("from         action             median    longest");
        for (from, what) in kinds {
            let mut all: Vec<_> = self
                .0
                .iter()
                .filter(|one| (one.0, one.1) == (from, what))
                .map(|one| one.2)
                .collect();
            all.sort();
            // Of an even number of times, the one between the two in the middle.
            let median = (all[(all.len() - 1) / 2] + all[all.len() / 2]) / 2;
            let longest = all[all.len() - 1];
            eprintln!(
                "{from:12} {what:18} {:4} ms   {:4} ms",
                median.as_millis(),
                longest.as_millis()
            );
            if longest > limit {
                late.push(format!("{what} from {from}: {} ms", longest.as_millis()));
            }
        }
        late
    }
}

/// The tabs of the first workspace that the app shows.
fn tabs(shows: &Value) -> &[Value] {
    let tabs = shows["layout"]["workspaces"][0]["tabs"].as_array();
    tabs.map_or(&[], Vec::as_slice)
}

fn panes(shows: &Value) -> usize {
    let first = tabs(shows).iter().find(|tab| tab["id"] == "w1:t1");
    first.map_or(0, |tab| tab["panes"].as_object().map_or(0, |all| all.len()))
}

/// The last row of the screen, without the clock.
fn bar(screen: &str) -> String {
    let last = screen.lines().last().unwrap_or_default();
    last.chars()
        .filter(|one| !one.is_ascii_digit() && *one != ':')
        .collect()
}

fn lines_between(screen: &str) -> usize {
    screen.matches('│').count()
}

#[test]
fn what_one_of_the_two_programs_changes_the_other_draws_within_half_a_second() {
    if let Some(world) = new_world("both") {
        measure(&world, ROUNDS, Duration::ZERO);
    }
}

/// As both are on one machine and core on another: the line adds only its own time.
#[test]
fn a_line_of_100_ms_to_core_adds_no_more_than_itself() {
    if let Some(mut world) = new_world("line") {
        let line = Duration::from_millis(100);
        slow_line(&mut world, line);
        measure(&world, 2, line);
    }
}

/// Does each action in each of the two, and measures until the other one has drawn it. More than
/// half a second, and the time of the line, is too long.
fn measure(world: &World, rounds: usize, line: Duration) {
    arrange(world);
    let tui = Tui::open(world);
    tui.window.wait_for("left> ");
    tui.window.wait_for("right> ");
    let mut app = App::open(world);
    app.agrees(world);
    let begin = programs(world);
    let mut times = Times::default();
    // Both look at the same tab.
    let front = |app: &mut App| {
        app.agrees(world);
        app.run("tab.select", json!({"id": "w1:t1"}));
        app.run("pane.focus", json!({"pane": "w1:p1"}));
        world.json(&["tab", "focus", "w1:t1"]);
        world.json(&["api", "call", "pane.focus", r#"{"pane_id": "w1:p1"}"#]);
        tui.window.wait_for("left> ");
        app.tell(&json!({"hold": true}));
        std::thread::sleep(Duration::from_millis(300));
    };

    for round in 0..rounds {
        // From this program.
        let from = "apollo";
        front(&mut app);
        let lines = lines_between(&tui.window.screen());
        let at = tui.command("|");
        let took = app.draws(at, "the split", |shows| panes(shows) == 3);
        times.note(from, "split", took);
        app.agrees(world);
        // The next key is for what is on the screen when it is typed.
        wait_until("the split here", || {
            lines_between(&tui.window.screen()) > lines + 20
        });
        let at = tui.command("x");
        let took = app.draws(at, "no split", |shows| panes(shows) == 2);
        times.note(from, "close a pane", took);

        front(&mut app);
        let count = tabs(&app.shows).len();
        let before = bar(&tui.window.screen());
        let at = tui.command("c");
        let took = app.draws(at, "the tab", |shows| tabs(shows).len() == count + 1);
        times.note(from, "new tab", took);
        app.agrees(world);
        wait_until("the tab here", || bar(&tui.window.screen()) != before);
        let at = tui.command("&");
        let took = app.draws(at, "no tab", |shows| tabs(shows).len() == count);
        times.note(from, "close a tab", took);

        front(&mut app);
        let name = format!("pane {round}");
        let at = tui.fills("P", &name);
        let took = app.draws(at, "the name of a pane", |shows| {
            tabs(shows)
                .iter()
                .any(|tab| tab["panes"]["w1:p1"]["label"] == *name)
        });
        times.note(from, "rename a pane", took);
        let name = format!("tab {round}");
        let at = tui.fills(",", &name);
        let took = app.draws(at, "the name of a tab", |shows| {
            tabs(shows).iter().any(|tab| tab["name"] == *name)
        });
        times.note(from, "rename a tab", took);
        let name = format!("space {round}");
        let at = tui.fills("$", &name);
        let took = app.draws(at, "the name of a workspace", |shows| {
            shows["layout"]["workspaces"][0]["name"] == *name
        });
        times.note(from, "rename a workspace", took);

        front(&mut app);
        let before = bar(&tui.window.screen());
        let at = tui.command("y");
        let took = app.draws(at, "the other order", |shows| {
            tabs(shows).last().is_some_and(|tab| tab["id"] == "w1:t1")
        });
        times.note(from, "move a tab", took);
        app.agrees(world);
        wait_until("the other order here", || {
            bar(&tui.window.screen()) != before
        });
        let at = tui.command("t");
        let took = app.draws(at, "the first order", |shows| {
            tabs(shows).first().is_some_and(|tab| tab["id"] == "w1:t1")
        });
        times.note(from, "move a tab", took);
        front(&mut app);
        let first = |shows: &Value| tabs(shows)[0]["layout"]["first"]["pane"].clone();
        let was = first(&app.shows);
        let at = tui.command("u");
        let took = app.draws(at, "the panes swapped", |shows| first(shows) != was);
        times.note(from, "move a pane", took);
        app.agrees(world);
        wait_until("the panes swapped here", || {
            in_order(&tui.window.screen()) == Some(false)
        });
        let at = tui.command("i");
        let took = app.draws(at, "the panes back", |shows| first(shows) == was);
        times.note(from, "move a pane", took);
        tui.leaves_control_mode();

        // From the app.
        let from = "the app";
        front(&mut app);
        app.tell(&json!({"hold": false}));
        let lines = lines_between(&tui.window.screen());
        let at = app.keys("cmd-d");
        let took = tui.draws(at, "a line between panes", |screen| {
            lines_between(screen) > lines + 20
        });
        times.note(from, "split", took);
        app.agrees(world);
        let at = app.keys("cmd-shift-w");
        let took = tui.draws(at, "no line between panes", |screen| {
            lines_between(screen) <= lines + 5
        });
        times.note(from, "close a pane", took);

        app.agrees(world);
        app.run("pane.focus", json!({"pane": "w1:p1"}));
        let before = bar(&tui.window.screen());
        let known: Vec<_> = tabs(&app.shows)
            .iter()
            .map(|tab| tab["id"].clone())
            .collect();
        let at = app.keys("cmd-t");
        let took = tui.draws(at, "a tab in the bar", |screen| bar(screen) != before);
        times.note(from, "new tab", took);
        app.agrees(world);
        let mut new = tabs(&app.shows).iter().map(|tab| tab["id"].clone());
        let new = new.find(|id| !known.contains(id)).unwrap();
        let name = format!("fresh{round}");
        app.run("tab.rename", json!({"id": new, "name": name}));
        tui.window.wait_for(&name);
        // The app asks before it ends a program.
        let at = app.run("tab.close", json!({"id": new, "confirmed": true}));
        let took = tui.draws(at, "no tab in the bar", |screen| !has(&name)(screen));
        times.note(from, "close a tab", took);

        app.agrees(world);
        app.run("tab.select", json!({"id": "w1:t1"}));
        for (keys, what, name) in [
            ("f2", "rename a pane", format!("apane{round}")),
            ("alt-f2", "rename a tab", format!("atab{round}")),
            ("shift-f2", "rename a workspace", format!("aspace{round}")),
        ] {
            app.keys(keys);
            std::thread::sleep(Duration::from_millis(500));
            app.keys("cmd-a");
            app.tell(&json!({"type": name}));
            std::thread::sleep(Duration::from_millis(200));
            let at = app.keys("enter");
            times.note(from, what, tui.draws(at, &name, has(&name)));
            app.agrees(world);
        }

        // The tab that is second gets first, and the other way round.
        for index in [2, 1] {
            let before = bar(&tui.window.screen());
            let at = app.run("tab.move", json!({"id": "w1:t1", "index": index}));
            let took = tui.draws(at, "another order", |screen| bar(screen) != before);
            times.note(from, "move a tab", took);
            app.agrees(world);
        }
        for keys in ["cmd-alt-shift-right", "cmd-alt-shift-left"] {
            let before = in_order(&tui.window.screen()).unwrap();
            app.run("pane.focus", json!({"pane": "w1:p1"}));
            let at = app.keys(keys);
            let took = tui.draws(at, "the panes swapped", |screen| {
                in_order(screen) == Some(!before)
            });
            times.note(from, "move a pane", took);
            app.agrees(world);
        }
        assert_eq!(programs(world), begin, "round {round}");
    }
    let late = times.table(AT_ONCE + line);
    assert!(late.is_empty(), "too late: {late:#?}");
    app.close();
    tui.close();
}

/// Whether the pane that was left at first is left of the other one.
fn in_order(screen: &str) -> Option<bool> {
    let left = column(screen, screen.find("left> ")?);
    let right = column(screen, screen.find("right> ")?);
    Some(left < right)
}

fn column(screen: &str, at: usize) -> usize {
    let start = screen[..at].rfind('\n').map_or(0, |end| end + 1);
    screen[start..at].chars().count()
}
