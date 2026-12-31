//! Two clients on one layout: one is closed and the other goes on, and what one changes the other
//! shows at once. The Apollo app is played by a small client that uses the same crate.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use apollo_layout::{
    label_changes, start_labels, Done, Intent, Layout, Pane, Split, Spot, What, Writer, DOCUMENT,
};
use base64::Engine as _;
use serde_json::{json, Value};

#[path = "support/slow_line.rs"]
mod slow_line;
#[path = "support/subscriber.rs"]
mod subscriber;
#[path = "support/world.rs"]
mod world;
use slow_line::{change_line, cut_line, slow_line};
use subscriber::Subscriber;
use world::{Window, World, PATIENCE};

/// How long a change may take from one client to the picture of the other one.
const AT_ONCE: Duration = Duration::from_secs(1);
/// The leader key.
const CONTROL: &str = "\x11";

/// One connection to core, on which the answers come as lines.
struct Line {
    child: Child,
    input: ChildStdin,
    lines: Receiver<(Instant, Value)>,
}

impl Line {
    fn open(world: &World) -> Self {
        let mut child = world
            .command("apollo-core", &["connect"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (tell, lines) = channel();
        let output = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let _ = tell.send((Instant::now(), serde_json::from_str(&line).unwrap()));
            }
        });
        Self {
            input: child.stdin.take().unwrap(),
            child,
            lines,
        }
    }

    fn send(&mut self, id: u64, method: &str, params: &Value) {
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.input, "{request}").unwrap();
    }

    fn next(&self) -> (Instant, Value) {
        self.lines
            .recv_timeout(PATIENCE)
            .expect("core says nothing")
    }
}

impl Drop for Other {
    /// Whoever closes this client finds all it did.
    fn drop(&mut self) {
        if !std::thread::panicking() && !self.unheard.is_empty() {
            let _ = self.layout();
        }
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A client of core as the app is one: it writes intents, and hears of new layouts.
struct Other {
    line: Line,
    news: Line,
    id: u64,
    /// The newest layout this client knows. It works on that, and reads it again on a conflict.
    known: Option<(Layout, u64)>,
    /// Calls whose answers nobody waits for.
    unheard: Vec<u64>,
}

impl Other {
    fn open(world: &World) -> Self {
        // A connection without frames that follows something takes no other calls.
        let mut news = Line::open(world);
        news.send(1, "events.subscribe", &json!({"docs": [DOCUMENT]}));
        let (_, answer) = news.next();
        assert!(answer["error"].is_null(), "{answer}");
        Self {
            line: Line::open(world),
            news,
            id: 0,
            known: None,
            unheard: Vec::new(),
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        self.id += 1;
        self.line.send(self.id, method, &params);
        let mut answer = loop {
            let (_, answer) = self.line.next();
            let id = answer["id"].as_u64().unwrap();
            if id == self.id {
                break answer;
            }
            assert!(answer["error"].is_null(), "{answer}");
            self.unheard.retain(|one| *one != id);
        };
        match answer["error"].take() {
            Value::Null => Ok(answer["result"].take()),
            error => Err(error),
        }
    }

    /// A call that must work, and whose answer nothing waits for.
    fn tell(&mut self, method: &str, params: &Value) {
        self.id += 1;
        self.line.send(self.id, method, params);
        self.unheard.push(self.id);
    }

    fn layout(&mut self) -> (Layout, u64) {
        let mut doc = self.call("doc.get", json!({"name": DOCUMENT})).unwrap();
        let version = doc["version"].as_u64().unwrap();
        let read = (Layout::read(doc["value"].take()).unwrap(), version);
        self.known = Some(read.clone());
        read
    }

    /// Writes one intent, on whatever is there when it gets in.
    fn does(&mut self, intent: &Intent) -> Done {
        loop {
            let (before, version) = match self.known.take() {
                Some(known) => known,
                None => self.layout(),
            };
            let done = before.apply(intent).unwrap();
            let write = json!({"name": DOCUMENT, "value": done.layout, "version": version});
            match self.call("doc.set", write) {
                Err(error) => assert_eq!(error["data"]["kind"], "conflict", "{error}"),
                Ok(answer) => {
                    let version = answer["version"].as_u64().unwrap();
                    self.known = Some((done.layout.clone(), version));
                    for (terminal, labels) in label_changes(&before, &done.layout) {
                        let labels: serde_json::Map<_, _> = labels
                            .into_iter()
                            .map(|(name, value)| {
                                (name.to_owned(), json!(value.unwrap_or_default()))
                            })
                            .collect();
                        let label = json!({"terminal": terminal, "labels": labels});
                        self.tell("terminal.label", &label);
                    }
                    for terminal in &done.kill {
                        self.tell("terminal.kill", &json!({"terminal": terminal}));
                    }
                    return done;
                }
            }
        }
    }

    /// Starts a shell that says `text` in a new pane.
    fn starts(&mut self, op: &str, text: &str, cwd: &str, to: Spot) -> (String, String) {
        let begin = Intent::Begin {
            op: op.into(),
            content: Box::new(Pane::default()),
            to,
            by: Writer::here("another"),
            now_ms: now_ms(),
        };
        let begun = self.does(&begin);
        let mut labels = start_labels(&begun.layout, op);
        labels.insert("apollo.by".into(), "app".into());
        let shell = format!("echo {text}; exec /bin/sh");
        let run = json!({"argv": ["/bin/sh", "-c", shell], "cwd": cwd, "labels": labels,
                         "keep": true, "recovery": "auto", "no_parent": true});
        let record = self.call("terminal.run", run).unwrap();
        let terminal = record["address"].as_str().unwrap().to_owned();
        let started = self.does(&Intent::Started {
            op: op.into(),
            terminal: terminal.clone(),
            now_ms: now_ms(),
        });
        (started.made.pane.unwrap(), terminal)
    }

    /// Since `begun`, how long until this client heard of a layout that `fits`.
    fn hears(&mut self, begun: Instant, mut fits: impl FnMut(&Layout) -> bool) -> Duration {
        loop {
            let (at, line) = self.news.next();
            assert!(
                begun.elapsed() < PATIENCE,
                "it never came: {:#?}",
                self.layout().0
            );
            // One that waited is of a change before.
            if at >= begun && line["params"]["data"]["name"] == DOCUMENT {
                // The next answers are later, but this is when it could draw.
                if fits(&self.layout().0) {
                    return at.duration_since(begun);
                }
            }
        }
    }
}

/// An old time would say that the one who wrote it died.
fn now_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.unwrap().as_millis() as u64
}

fn shows_after(window: &Window, begun: Instant, text: &str) -> Duration {
    after(window, begun, text, || window.shows(text))
}

fn after(window: &Window, begun: Instant, what: &str, is_there: impl Fn() -> bool) -> Duration {
    while !is_there() {
        assert!(begun.elapsed() < PATIENCE, "{what}: {}", window.screen());
        std::thread::sleep(Duration::from_millis(2));
    }
    begun.elapsed()
}

/// On its own: with the next byte, Escape would be another key.
fn leave_control_mode(window: &Window) {
    // Nothing may be typed right behind the escape, or both are one key. So its end has to be seen.
    window.wait_for("Control Mode");
    window.types("\x1b");
    world::wait_until("the end of the control mode", || {
        !window.screen().contains("Control Mode")
    });
}

fn beside(pane: &str, split: Split, ratio: f32) -> Spot {
    Spot::Beside {
        pane: pane.into(),
        split,
        ratio,
        before: false,
    }
}

/// The programs of the session, by what they are and that they are still the same.
fn programs(world: &World) -> Vec<(String, Value)> {
    let mut all: Vec<_> = world
        .programs(&world.session)
        .iter()
        .map(|one| {
            (
                one["address"].as_str().unwrap().to_owned(),
                one["pid"].clone(),
            )
        })
        .collect();
    all.sort_by(|one, other| one.0.cmp(&other.0));
    all
}

/// Where each program is: workspace, tab and the way through the splits.
fn places(layout: &Layout) -> Vec<Value> {
    let spaces = layout.workspaces.iter();
    spaces
        .map(|space| {
            let tabs: Vec<_> = space
                .tabs
                .iter()
                .map(|tab| {
                    let panes = tab
                        .panes
                        .iter()
                        .map(|(id, pane)| (id, &pane.terminal, &pane.label));
                    json!([tab.id, tab.name, tab.layout, panes.collect::<Vec<_>>()])
                })
                .collect();
            json!([space.id, space.name, tabs])
        })
        .collect()
}

#[test]
fn a_person_closes_one_client_and_goes_on_in_the_other() {
    let Some(world) = World::new("goon") else {
        return;
    };
    let folder = world.root.to_str().unwrap().to_owned();
    // The app has two workspaces, one with a split in a split, and a page beside a program.
    let (first, second, places_of_app) = {
        let mut app = Other::open(&world);
        let new = |name: &str| Spot::NewWorkspace {
            cwd: folder.clone(),
            name: Some(name.into()),
            tab_name: Some("code".into()),
            worktree: None,
            asked_for: None,
            tab_asked_for: None,
            at: None,
        };
        let (shop, one) = app.starts("op-1", "one-of-app", &folder, new("shop"));
        let (right, _) = app.starts(
            "op-2",
            "two-of-app",
            &folder,
            beside(&shop, Split::Right, 0.4),
        );
        app.starts(
            "op-3",
            "three-of-app",
            &folder,
            beside(&right, Split::Down, 0.3),
        );
        app.does(&Intent::Show {
            content: Box::new(Pane {
                app: Some(json!({"mod": "files", "props": {"open": ["src"]}})),
                ..Pane::default()
            }),
            to: beside(&right, Split::Right, 0.5),
        });
        app.does(&Intent::Rename {
            what: What::Pane(shop.clone()),
            name: Some("server".into()),
        });
        app.does(&Intent::Rename {
            what: What::Tab("w1:t1".into()),
            name: Some("shop-tab".into()),
        });
        let (_, second) = app.starts("op-4", "lab-of-app", &folder, new("lab"));
        (one, second, places(&app.layout().0))
    };
    let before = programs(&world);
    assert_eq!(before.len(), 4);

    // The person closed the app and opens the TUI.
    let mut window = Window::open(&world, &[]);
    for text in ["one-of-app", "two-of-app", "three-of-app", "shop-tab"] {
        window.wait_for(text);
    }
    assert_eq!(programs(&world), before, "no program was started or ended");
    // It changed nothing by opening.
    let mut app = Other::open(&world);
    assert_eq!(places(&app.layout().0), places_of_app);
    drop(app);
    // The person types on in the program of the app, and makes a split and a tab here.
    let send = |terminal: &str, text: &str| {
        world.call(
            "terminal.write",
            json!({"terminal": terminal,
                   "data": base64::engine::general_purpose::STANDARD.encode(text)}),
        );
    };
    send(&first, "echo typed-$((40+2))\r");
    window.wait_for("typed-42");
    window.types(&format!("{CONTROL}-"));
    leave_control_mode(&window);
    world::wait_until("the split of the TUI", || programs(&world).len() == 5);
    window.types(&format!("{CONTROL}c"));
    leave_control_mode(&window);
    world::wait_until("the tab of the TUI", || programs(&world).len() == 6);
    // Before the tab is in front, keys are for the pane of the old one.
    world::wait_until("the new tab is in front", || {
        !window.screen().contains("typed-42")
    });
    window.types("echo here-$((40+2))\r");
    window.wait_for("here-42");
    let after = programs(&world);
    assert!(before.iter().all(|one| after.contains(one)));
    window.types(&format!("{CONTROL}d"));
    assert!(window.end().success());

    // And back: the app finds all of it, with its page where it was.
    let mut app = Other::open(&world);
    let (layout, _) = app.layout();
    assert_eq!(programs(&world), after);
    let named: Vec<_> = layout
        .panes()
        .filter_map(|(_, _, _, pane)| pane.terminal.clone())
        .collect();
    assert_eq!(named.len(), 6);
    assert!(
        after.iter().all(|(terminal, _)| named.contains(terminal)),
        "{named:?}"
    );
    assert!(layout.pending.is_empty() && layout.closing.is_empty() && layout.detached.is_empty());
    let shop = &layout.workspaces[0];
    assert_eq!((shop.name.as_deref(), shop.tabs.len()), (Some("shop"), 2));
    let page = layout
        .panes()
        .find(|(_, _, _, pane)| pane.app.is_some())
        .unwrap();
    assert_eq!(
        page.3.app.as_ref().unwrap()["props"]["open"],
        json!(["src"])
    );
    assert_eq!(page.1.id, shop.tabs[0].id);
    // Every program says for the lists of core where it is.
    for (terminal, _) in &after {
        let labels = &world.terminal(terminal)["labels"];
        assert!(
            labels["apollo.pane"].is_string() && labels["apollo.order"].is_string(),
            "{labels}"
        );
    }
    assert_eq!(
        world.terminal(&first)["labels"]["apollo.given-pane"],
        "server"
    );
    assert_eq!(
        world.terminal(&second)["labels"]["apollo.given-space"],
        "lab"
    );
}

/// The times of a change from one client to the other, both ways, printed.
fn measure(world: &World, line: Duration) {
    let folder = world.root.to_str().unwrap().to_owned();
    let window = Window::open(world, &[]);
    window.wait_for("$");
    let mut app = Other::open(world);
    let mut slowest = Duration::ZERO;
    let mut note = |what: &str, took: Duration| {
        eprintln!(
            "{what}: {} ms, the line has {} ms",
            took.as_millis(),
            line.as_millis()
        );
        slowest = slowest.max(took);
    };

    // The app changes something, and the window draws it.
    let tab = app.layout().0.workspaces[0].tabs[0].clone();
    let first = tab.root;
    let begun = Instant::now();
    app.does(&Intent::Rename {
        what: What::Tab(tab.id),
        name: Some("renamed-by-app".into()),
    });
    note(
        "a new name in the window",
        shows_after(&window, begun, "renamed-by-app"),
    );
    let borders = || window.screen().matches('│').count();
    let before = borders();
    let begun = Instant::now();
    app.starts(
        "op-1",
        "split-by-app",
        &folder,
        beside(&first, Split::Right, 0.5),
    );
    // As in the joint test. What its program says crosses the line once more.
    let place = after(&window, begun, "a border", || borders() > before + 20);
    note("a new pane in the window", place);
    let text = shows_after(&window, begun, "split-by-app");
    eprintln!("its text in the window: {} ms", text.as_millis());

    // A key in the window, and the app hears of the layout.
    let count = |layout: &Layout| layout.panes().count();
    window.types(CONTROL);
    let begun = Instant::now();
    window.types("-");
    note(
        "a split in the app",
        app.hears(begun, |layout| {
            count(layout) == 3 && layout.pending.is_empty()
        }),
    );
    let begun = Instant::now();
    window.types("c");
    note(
        "a tab in the app",
        app.hears(begun, |layout| {
            count(layout) == 4 && layout.pending.is_empty()
        }),
    );
    leave_control_mode(&window);
    // The same as in the joint test with the app.
    // The Macs of GitHub are slow, and the times count on a Mac of a person.
    let hosted_mac = cfg!(target_os = "macos") && std::env::var_os("CI").is_some();
    let limit = if hosted_mac { AT_ONCE * 3 } else { AT_ONCE };
    assert!(slowest < limit + line, "{slowest:?}");
}

#[test]
fn a_change_is_in_the_other_client_within_a_second() {
    let Some(world) = World::new("fast") else {
        return;
    };
    measure(&world, Duration::ZERO);
}

#[test]
fn a_long_line_adds_only_its_own_time() {
    let Some(mut world) = World::new("slow") else {
        return;
    };
    let line = Duration::from_millis(100);
    slow_line(&mut world, line);
    measure(&world, line);
}

/// A window whose line can change, and another client with a short one.
fn window_with_a_line(name: &str) -> Option<(World, Window, u32, Other)> {
    let mut world = World::new(name)?;
    slow_line(&mut world, Duration::from_millis(20));
    // As on another machine, the helper watches the agents and not the window.
    world.json(&["pane", "list"]);
    world::wait_until("the helper", || {
        let lease = world.call("doc.get", json!({"name": "tui.lease.detect"}));
        lease["value"]["expires_ms"].as_u64() > Some(now_ms())
    });
    let window = Window::open_known(&world);
    window.wait_for("$");
    let app = Other::open(&world);
    let client = window.child.process_id().unwrap();
    Some((world, window, client, app))
}

fn renames(app: &mut Other, name: &str) {
    let tab = app.layout().0.workspaces[0].tabs[0].id.clone();
    app.does(&Intent::Rename {
        what: What::Tab(tab),
        name: Some(name.into()),
    });
}

fn control_mode_comes_after(window: &Window) -> Duration {
    let begun = Instant::now();
    window.types(CONTROL);
    let took = after(window, begun, "the control mode", || {
        window.screen().contains("Control Mode")
    });
    leave_control_mode(window);
    took
}

/// The window has to look at core for each change, and the person goes on.
#[test]
fn keys_and_the_screen_do_not_wait_for_an_answer_of_core() {
    let Some((world, window, client, mut app)) = window_with_a_line("late") else {
        return;
    };
    let line = Duration::from_secs(2);
    change_line(&world, client, line);
    let mut slowest = Duration::ZERO;
    for name in ["late-1", "late-2"] {
        renames(&mut app, name);
        // The news are there after half of the line, and the answer after a whole one more.
        std::thread::sleep(line * 5 / 8);
        for _ in 0..3 {
            slowest = slowest.max(control_mode_comes_after(&window));
        }
        assert!(
            !window.screen().contains(name),
            "the answer is here already"
        );
        let typed = world.root.join(name);
        let begun = Instant::now();
        window.types(&format!("touch {}\r", typed.display()));
        let took = after(&window, begun, "what was typed", || typed.exists());
        eprintln!("typed over a line with 2 s: {} ms", took.as_millis());
        assert!(took < line * 3 / 4, "{took:?}");
        window.wait_for(name);
    }
    eprintln!("the slowest key: {} ms", slowest.as_millis());
    assert!(slowest < line / 4, "{slowest:?}");
}

/// What a program wrote for the old size is on its way while the window gets another one. It has its
/// place on the old screen.
#[test]
fn output_from_before_a_new_size_is_drawn_for_the_old_one() {
    let Some((world, mut window, client, mut app)) = window_with_a_line("sizes") else {
        return;
    };
    let writes = world.root.join("writes");
    std::fs::write(
        &writes,
        "printf '\\033[?1049h'; read -r go; printf '\\033[10;100HX'; exec sleep 60",
    )
    .unwrap();
    window.types(&format!("sh {}\r", writes.display()));
    std::thread::sleep(Duration::from_secs(1));
    let line = Duration::from_secs(2);
    change_line(&world, client, line);
    let terminal = app
        .layout()
        .0
        .terminals()
        .into_iter()
        .next()
        .unwrap()
        .to_owned();
    world.call(
        "terminal.send",
        json!({"terminal": terminal, "text": "go", "enter": true}),
    );
    // It is there after a second, and the new size after two.
    std::thread::sleep(line / 8);
    window.resizes((90, 30));
    std::thread::sleep(line * 2);
    let screen = window.screen();
    assert!(!screen.contains('X'), "{screen}");
    let cols = world.terminal(&terminal)["cols"].as_u64().unwrap();
    assert!((60..=90).contains(&cols), "{cols}");
}

#[test]
fn what_a_person_does_while_an_answer_is_late_stays() {
    let Some((world, window, client, mut app)) = window_with_a_line("own") else {
        return;
    };
    let line = Duration::from_millis(600);
    change_line(&world, client, line);
    for round in 1..=3 {
        let name = format!("own-{round}");
        renames(&mut app, &name);
        std::thread::sleep(line * 5 / 8);
        window.types(CONTROL);
        window.types("-");
        world::wait_until("the split with the new name", || {
            let (layout, _) = app.layout();
            layout.panes().count() == round + 1 && layout.pending.is_empty()
        });
        leave_control_mode(&window);
        window.wait_for(&name);
        // Whatever was on its way is here now.
        std::thread::sleep(line * 2);
        let (layout, _) = app.layout();
        assert_eq!(layout.panes().count(), round + 1);
        assert_eq!(layout.workspaces[0].tabs[0].name.as_deref(), Some(&*name));
        assert!(window.screen().contains(&name), "{}", window.screen());
    }
}

#[test]
fn a_line_that_is_cut_before_the_answer_leaves_nothing_waiting() {
    let Some((world, window, client, mut app)) = window_with_a_line("cut") else {
        return;
    };
    for name in ["cut-1", "cut-2"] {
        let line = Duration::from_secs(2);
        change_line(&world, client, line);
        renames(&mut app, name);
        std::thread::sleep(line * 5 / 8);
        change_line(&world, client, Duration::from_millis(20));
        cut_line(&world, client);
        window.wait_for(name);
        control_mode_comes_after(&window);
    }
    renames(&mut app, "after-it");
    window.wait_for("after-it");
}

#[test]
fn a_script_hears_each_change_once_and_in_order_beside_a_slow_window() {
    let Some((world, window, client, mut app)) = window_with_a_line("order") else {
        return;
    };
    let script = Subscriber::start(&world, &[]);
    change_line(&world, client, Duration::from_millis(600));
    let mut names = Vec::new();
    for round in 0..4 {
        let name = format!("from-app-{round}");
        renames(&mut app, &name);
        names.push(name);
        std::thread::sleep(Duration::from_millis(375));
        // In between, the person makes a tab, and the window has an answer on its way.
        window.types(CONTROL);
        window.types("c");
        world::wait_until("a new tab", || {
            let (layout, _) = app.layout();
            layout.workspaces[0].tabs.len() == round + 2 && layout.pending.is_empty()
        });
        leave_control_mode(&window);
    }
    std::thread::sleep(Duration::from_secs(3));
    let heard = script.take();
    let of = |kind: &str| -> Vec<&Value> {
        heard
            .iter()
            .filter(|event| event["event"] == kind)
            .collect()
    };
    let renamed: Vec<String> = of("tab_renamed")
        .iter()
        .map(|event| event.to_string())
        .collect();
    assert_eq!(renamed.len(), names.len(), "{heard:#?}");
    for (event, name) in renamed.iter().zip(&names) {
        assert!(event.contains(name.as_str()), "{name}: {event}");
    }
    let made: Vec<_> = of("tab_created")
        .iter()
        .map(|event| event["data"]["tab"]["tab_id"].clone())
        .collect();
    let tabs = app.layout().0.workspaces[0].tabs.clone();
    let there: Vec<_> = tabs[1..].iter().map(|tab| json!(tab.id)).collect();
    assert_eq!(made, there, "{heard:#?}");
}

/// What a script subscribed to comes also for a change of the app, which tells no events.
#[test]
fn a_script_hears_what_the_app_changes() {
    let Some(world) = World::new("hear") else {
        return;
    };
    world.create_workspace();
    let mut listener = world
        .apollo(&["api", "subscribe"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(listener.stdout.take().unwrap());
    let (tell, heard) = channel();
    std::thread::spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            let _ = tell.send((Instant::now(), line));
        }
    });
    let hears = |what: &[&str]| loop {
        let (at, line) = heard.recv_timeout(PATIENCE).expect("no such event");
        if what.iter().all(|what| line.contains(what)) {
            return at;
        }
    };
    hears(&["subscription_started"]);
    let mut app = Other::open(&world);
    let tab = app.layout().0.workspaces[0].tabs[0].clone();
    app.does(&Intent::Rename {
        what: What::Tab(tab.id.clone()),
        name: Some("renamed-by-app".into()),
    });
    let written = Instant::now();
    let at = hears(&["tab", "renamed-by-app"]);
    let took = at.saturating_duration_since(written);
    eprintln!("a script heard it after {} ms", took.as_millis());
    assert!(took < AT_ONCE, "{took:?}");
    // Those of our own changes come once, and not again from the layout.
    world.json(&["tab", "rename", &tab.id, "renamed-here"]);
    hears(&["renamed-here"]);
    app.does(&Intent::Close {
        what: What::Tab(tab.id),
        by: Writer::here("another"),
        layout: None,
        now_ms: now_ms(),
    });
    let mut again = 0;
    let mut said = Vec::new();
    loop {
        let Ok((_, line)) = heard.recv_timeout(PATIENCE) else {
            panic!("nobody said that the workspace closed: {said:#?}");
        };
        said.push(line.clone());
        again += usize::from(line.contains("renamed-here") && line.contains("renamed\""));
        if line.contains("workspace_closed") || line.contains("workspace.closed") {
            break;
        }
    }
    assert_eq!(again, 0);
    let _ = listener.kill();
    let _ = listener.wait();
}

/// Somebody starts a program for a workspace while a window is open.
#[test]
fn a_program_that_was_started_for_a_workspace_gets_its_pane_at_once() {
    let Some(world) = World::new("asked") else {
        return;
    };
    let _window = Window::open_known(&world);
    let mut app = Other::open(&world);
    let begun = Instant::now();
    let run = json!({"argv": ["/bin/sh", "-c", "echo for-review; exec /bin/sh"],
                     "labels": {"apollo.space": "review"}, "no_parent": true});
    let started = app.call("terminal.run", run).unwrap();
    let terminal = started["address"].as_str().unwrap().to_owned();
    let took = app.hears(begun, |layout| {
        layout
            .panes()
            .any(|(_, _, _, pane)| pane.terminal.as_ref() == Some(&terminal))
    });
    eprintln!("a pane for it after {} ms", took.as_millis());
    assert!(took < AT_ONCE, "{took:?}");
    let (layout, _) = app.layout();
    assert_eq!(layout.workspaces.len(), 2, "one more, for the unknown name");
    let made = layout.workspaces.last().unwrap();
    assert_eq!(made.asked_for.as_deref(), Some("review"));
    world::wait_until("it is kept", || world.terminal(&terminal)["keep"] == true);
}

/// No window, but the helper on a line that takes a second. What others do meanwhile is certain to
/// come while it repairs the layout.
fn with_a_slow_helper(name: &str) -> Option<(World, Other)> {
    let mut world = World::new(name)?;
    slow_line(&mut world, Duration::from_millis(20));
    world.create_workspace();
    let mut helper = None;
    world::wait_until("the helper", || {
        let lease = world.call("doc.get", json!({"name": "tui.lease.detect"}));
        let all = world.call("terminal.list", json!({}))["terminals"].take();
        let mut all = all.as_array().unwrap().iter();
        helper = all
            .find(|one| one["name"] == "tui-helper")
            .map(|one| one["pid"].clone());
        helper.is_some() && lease["value"]["expires_ms"].as_u64() > Some(now_ms())
    });
    let helper = helper.unwrap().as_u64().unwrap() as u32;
    std::thread::sleep(Duration::from_secs(1));
    change_line(&world, helper, Duration::from_secs(1));
    let app = Other::open(&world);
    Some((world, app))
}

/// Somebody starts a program for the first workspace.
fn starts_for_the_first(app: &mut Other) -> String {
    let run = json!({"argv": ["/bin/sh"], "labels": {"apollo.space": "w1"}, "no_parent": true});
    let started = app.call("terminal.run", run).unwrap();
    started["address"].as_str().unwrap().to_owned()
}

#[test]
fn a_program_that_comes_while_the_layout_is_repaired_is_kept_too() {
    let Some((world, mut app)) = with_a_slow_helper("during") else {
        return;
    };
    let first = starts_for_the_first(&mut app);
    // The helper knows the terminals by now, and lists them once more for the change.
    std::thread::sleep(Duration::from_millis(2_500));
    let second = starts_for_the_first(&mut app);
    std::thread::sleep(Duration::from_secs(6));
    for terminal in [first, second] {
        let record = world.terminal(&terminal);
        assert!(record["labels"]["apollo.pane"].is_string(), "{record}");
        assert_eq!(record["keep"], true, "{record}");
    }
}

#[test]
fn a_repair_gives_no_label_of_an_old_layout() {
    let Some((world, mut app)) = with_a_slow_helper("labels") else {
        return;
    };
    let layout = app.layout().0;
    let (_, _, pane, content) = layout.panes().next().unwrap();
    let (pane, terminal) = (pane.to_owned(), content.terminal.clone().unwrap());
    starts_for_the_first(&mut app);
    // The helper asks for the terminals now, and has not heard of this yet when they come.
    std::thread::sleep(Duration::from_millis(1_600));
    app.does(&Intent::Rename {
        what: What::Pane(pane),
        name: Some("later".into()),
    });
    std::thread::sleep(Duration::from_secs(6));
    let record = world.terminal(&terminal);
    assert_eq!(record["labels"]["apollo.given-pane"], "later", "{record}");
}

/// The helper starts while a pane is there whose program is over, and somebody opens another one.
#[test]
fn a_pane_that_comes_while_the_helper_starts_stays() {
    let Some(mut world) = World::new("joins") else {
        return;
    };
    slow_line(&mut world, Duration::from_millis(20));
    let folder = world.root.to_str().unwrap().to_owned();
    let mut app = Other::open(&world);
    let to = serde_json::from_value(json!({"new_workspace": {"cwd": folder}})).unwrap();
    let (first, _) = app.starts("op-1", "first", &folder, to);
    let (_, over) = app.starts("op-2", "over", &folder, beside(&first, Split::Right, 0.5));
    world.call("terminal.kill", json!({"terminal": over}));

    let env: std::collections::BTreeMap<_, _> = world.environment().into_iter().collect();
    let run = json!({"argv": [env!("CARGO_BIN_EXE_apollo"), "helper"], "literal": true, "env": env,
                     "name": "tui-helper", "labels": {"tui.helper": "1"}, "no_parent": true});
    let helper = app.call("terminal.run", run).unwrap()["pid"].as_u64();
    let begun = Instant::now();
    change_line(&world, helper.unwrap() as u32, Duration::from_secs(2));
    // It asked for the terminals after five seconds. After seven it closes the pane that is over,
    // which it does on the layout of then.
    std::thread::sleep(Duration::from_millis(6_000));
    let (new, _) = app.starts("op-3", "new", &folder, beside(&first, Split::Down, 0.5));
    let mut layout = app.layout().0;
    while begun.elapsed() < Duration::from_secs(18) {
        layout = app.layout().0;
        assert!(layout.panes().any(|(_, _, id, _)| id == new), "{layout:#?}");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(layout.panes().count(), 2, "{layout:#?}");
}

/// Whoever gave a program its pane died before it kept it, and before it gave it a label.
#[test]
fn a_program_with_a_pane_stays_when_its_starter_ends() {
    let Some(world) = World::new("unkept") else {
        return;
    };
    let core = world.core.join("apollo-core");
    let start = format!("{} run --bg sleep 300; exec sleep 300", core.display());
    let run = json!({"argv": ["/bin/sh", "-c", start], "no_parent": true});
    let starter = world.call("terminal.run", run)["address"].take();
    let mut found = None;
    world::wait_until("the program that it started", || {
        let list = world.call("terminal.list", json!({}));
        let mut all = list["terminals"].as_array().unwrap().iter();
        found = all.find(|one| one["parent"] == starter).cloned();
        found.is_some()
    });
    let found = found.unwrap();
    assert_eq!(
        (&found["keep"], &found["die_with_parent"]),
        (&json!(false), &json!(true))
    );
    let terminal = found["address"].as_str().unwrap();

    let adopt = Intent::Adopt {
        terminal: terminal.into(),
        content: Box::new(Pane::default()),
        to: Spot::NewWorkspace {
            cwd: "/tmp".into(),
            name: Some("given".into()),
            tab_name: None,
            worktree: None,
            asked_for: None,
            tab_asked_for: None,
            at: None,
        },
    };
    let given = Layout::default().apply(&adopt).unwrap().layout;
    world.call(
        "doc.set",
        json!({"name": DOCUMENT, "value": given, "version": 0}),
    );

    let _window = Window::open_known(&world);
    let is = || world.terminal(terminal);
    world::wait_until("it is kept", || {
        let is = is();
        is["keep"] == true && is["die_with_parent"] == false
    });
    world::wait_until("its label", || is()["labels"]["apollo.pane"] == "w1:p1");
    world.call("terminal.kill", json!({"terminal": starter}));
    std::thread::sleep(AT_ONCE);
    assert_eq!(is()["state"], "live");
    assert_eq!(Other::open(&world).layout().0.panes().count(), 1);
}

/// A person drags the border between two panes, slowly enough to see each step.
#[test]
fn a_dragged_border_is_written_with_pauses_and_ends_where_it_was_left() {
    let Some(world) = World::new("drag") else {
        return;
    };
    let window = Window::open_known(&world);
    window.wait_for("$");
    window.types(&format!("{CONTROL}|"));
    leave_control_mode(&window);
    let mut app = Other::open(&world);
    world::wait_until("two panes", || {
        let layout = app.layout().0;
        layout.panes().count() == 2 && layout.pending.is_empty()
    });
    let border = || {
        let screen = window.screen();
        let row = screen.lines().nth(9).unwrap().to_owned();
        row.chars().position(|one| one == '│')
    };
    world::wait_until("the border", || border().is_some());
    let at = border().unwrap() + 1;
    let before = app.layout().1;
    let begun = Instant::now();
    window.types(&format!("\x1b[<0;{at};10M"));
    for step in 1..=20 {
        window.types(&format!("\x1b[<32;{};10M", at - step));
        std::thread::sleep(Duration::from_millis(20));
    }
    window.types(&format!("\x1b[<0;{};10m", at - 20));
    world::wait_until("the border is where it was left", || {
        border().is_some_and(|now| now.abs_diff(at - 21) <= 1)
    });
    let took = begun.elapsed();
    let ratio = |layout: &Layout| match &layout.workspaces[0].tabs[0].layout {
        apollo_layout::Tree::Split { ratio, .. } => *ratio,
        tree => panic!("{tree:?}"),
    };
    world::wait_until("the last step is written", || {
        let (layout, _) = app.layout();
        (ratio(&layout) - 0.5).abs() > 0.1
    });
    std::thread::sleep(AT_ONCE);
    let (layout, version) = app.layout();
    let writes = version - before;
    eprintln!(
        "{writes} writes in {} ms, ratio {}",
        took.as_millis(),
        ratio(&layout)
    );
    let most = took.as_millis() as u64 / 100 + 3;
    assert!((2..=most).contains(&writes), "{writes} writes in {took:?}");
}

/// The last step waits a moment until it is written, and a person goes on in that moment.
#[test]
fn what_a_person_does_right_after_a_dragged_border_stays() {
    let Some(world) = World::new("after") else {
        return;
    };
    let window = Window::open_known(&world);
    window.wait_for("$");
    window.types(&format!("{CONTROL}|"));
    leave_control_mode(&window);
    let mut app = Other::open(&world);
    world::wait_until("two panes", || {
        let layout = app.layout().0;
        layout.panes().count() == 2 && layout.pending.is_empty()
    });
    let border = || {
        let screen = window.screen();
        let row = screen.lines().nth(9).unwrap().to_owned();
        row.chars().position(|one| one == '│')
    };
    world::wait_until("the border", || border().is_some());
    let at = border().unwrap() + 1;
    let drags = |from: usize, to: usize| {
        window.types(&format!("\x1b[<0;{from};10M"));
        for part in 1..=4 {
            let now = (from * (4 - part) + to * part) / 4;
            window.types(&format!("\x1b[<32;{now};10M"));
            std::thread::sleep(Duration::from_millis(5));
        }
        window.types(&format!("\x1b[<0;{to};10m"));
    };
    let mut settled = || {
        std::thread::sleep(Duration::from_secs(1));
        match &app.layout().0.workspaces[0].tabs[0].layout {
            apollo_layout::Tree::Split { ratio, .. } => *ratio,
            tree => panic!("{tree:?}"),
        }
    };
    drags(at, at - 20);
    let dragged = settled();
    drags(at - 20, at);
    assert!((settled() - dragged).abs() > 0.1);
    drags(at, at - 20);
    window.types(&format!("{CONTROL}H"));
    let resized = settled();
    assert!((resized - dragged).abs() > 0.01, "{dragged} {resized}");
}

/// A window gives a pane its size only when no other client shows it.
#[test]
fn a_tab_that_only_the_other_client_shows_keeps_its_size() {
    let Some(world) = World::new("sizes") else {
        return;
    };
    let mut first = Window::open_known(&world);
    first.wait_for("$");
    let mut app = Other::open(&world);
    let space = app.layout().0.workspaces[0].id.clone();
    let to = Spot::NewTab {
        workspace: space,
        name: Some("one".into()),
        automatic: false,
        asked_for: None,
        at: None,
    };
    let one = app.starts("one", "one", "/tmp", to).1;
    let size = || {
        let is = world.terminal(&one);
        (is["cols"].clone(), is["rows"].clone())
    };
    let given = size();
    let keeps = |when: &str| {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_millis(1500) {
            assert_eq!(size(), given, "{when}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // Nothing says yet that another window is there.
    keeps("a new tab");

    let mut told = Line::open(&world);
    let name = "apollo.window.another";
    let shows = json!({"shows": [one], "focused": true, "used_ms": now_ms(),
                       "expires_ms": now_ms() + 60_000});
    told.send(
        1,
        "doc.set",
        &json!({"name": name, "value": shows, "ephemeral": true, "version": 0}),
    );
    assert!(told.next().1["error"].is_null());
    let _second = Window::open_known(&world);
    keeps("a window that opens on another tab");

    told.send(
        2,
        "doc.set",
        &json!({"name": name, "value": null, "ephemeral": true, "version": 1}),
    );
    assert!(told.next().1["error"].is_null());
    first.types(&format!("{CONTROL}d"));
    assert!(first.end().success());
    world::wait_until("the window that is left gives it its size", || {
        size() != given
    });
}
