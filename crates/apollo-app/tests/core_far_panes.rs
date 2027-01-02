//! A tab with panes of several machines: each engine draws its own, and the window puts them together.
//! Needs `APOLLO_TEST_CORE`, see `support/computers.rs`.

#![cfg(unix)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::process::Stdio;
use std::time::{Duration, Instant};

use apollo_layout::{Intent, Layout, Source, Split, Spot, DOCUMENT};
use portable_pty::PtySize;
use serde_json::{json, Value};

#[path = "support/computers.rs"]
mod computers;
use computers::*;

const SOON: Duration = Duration::from_secs(20);

struct Mixed {
    world: World,
    window: Window,
    /// Of the window.
    size: (u16, u16),
    /// How much of its output was for another size.
    old: usize,
}

fn beside(pane: &str) -> Spot {
    Spot::Beside {
        pane: pane.into(),
        split: Split::Right,
        ratio: 0.5,
        before: false,
    }
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_else(|| panic!("{value}"))
        .to_owned()
}

impl Mixed {
    fn new(name: &str) -> Option<Self> {
        let world = World::new(name)?;
        world.add_machine();
        let office = ["--machine", "office"];
        let far = world.shell(&office, None, "faraway");
        let near = world.shell(&[], None, "nearby");
        world.shows(("there", &far), ("here", beside(&near)));
        let window = world.window(&[]);
        let mixed = Self {
            world,
            window,
            size: (200, 30),
            old: 0,
        };
        mixed.sees("nearby>");
        mixed.sees("faraway>");
        Some(mixed)
    }

    fn bytes(&self) -> usize {
        self.window.screen.lock().unwrap().len()
    }

    fn shown(&self) -> String {
        let drawn = self.window.screen.lock().unwrap()[self.old..].to_vec();
        terminal_screen::text(&drawn, self.size.0, self.size.1)
    }

    /// Until the window wrote this to its terminal.
    fn writes(&self, text: &str, after: usize) {
        let begun = Instant::now();
        let has = || {
            let all = self.window.screen.lock().unwrap();
            all[after..]
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        };
        while !has() {
            assert!(begun.elapsed() < SOON, "no {text:?} on:\n{}", self.shown());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn sees(&self, text: &str) -> Duration {
        let begun = Instant::now();
        while !self.shown().contains(text) {
            assert!(begun.elapsed() < SOON, "no {text:?} on:\n{}", self.shown());
            std::thread::sleep(Duration::from_millis(2));
        }
        begun.elapsed()
    }

    fn misses(&self, text: &str) {
        let begun = Instant::now();
        while self.shown().contains(text) {
            assert!(
                begun.elapsed() < SOON,
                "still {text:?} on:\n{}",
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Where the screen has this text, from 1.
    fn at(&self, text: &str) -> (u16, u16) {
        let shown = self.shown();
        let found = shown.lines().enumerate().find_map(|(row, line)| {
            let at = line.find(text)?;
            Some((line[..at].chars().count() as u16 + 1, row as u16 + 1))
        });
        found.unwrap_or_else(|| panic!("no {text:?} on:\n{shown}"))
    }

    fn goes_to(&mut self, text: &str) {
        let (x, y) = self.at(text);
        self.window
            .press(&format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m"));
        // A click is for the pane that it is on. What follows belongs to the one that has the focus
        // in the answer of its engine.
        std::thread::sleep(Duration::from_millis(400));
    }

    /// A key of control mode, and back to typing.
    fn command(&mut self, key: &str) {
        for part in ["\x11", key, "\x1b"] {
            self.window.press(part);
            // An escape alone is one only after a while.
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// Types it, and gives the time until its answer is there.
    fn says(&mut self, line: &str, answer: &str) -> Duration {
        self.window.press(&format!("{line}\r"));
        self.sees(answer)
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.old = self.bytes();
        self.size = (cols, rows);
        // Cells of 10 by 20 pixels.
        let size = PtySize {
            rows,
            cols,
            pixel_width: cols * 10,
            pixel_height: rows * 20,
        };
        self.window._master.resize(size).unwrap();
    }

    /// The size of the program there, as core has it.
    fn far_size(&self) -> String {
        let mut core = self.world.command("there", "apollo-core");
        let output = core.args(["--json", "get", "t1"]).output().unwrap();
        let record: Value = serde_json::from_slice(&output.stdout).unwrap();
        let record = record.get("terminal").unwrap_or(&record);
        format!("{} {} {}", record["rows"], record["cols"], record["size"])
    }
}

impl World {
    /// A shell in a workspace, or beside a pane, whose prompt is its name.
    fn shell(&self, machine: &[&str], beside: Option<&str>, name: &str) -> String {
        let pane = match beside {
            None => {
                let made =
                    self.json(&[machine, &["workspace", "create", "--label", name]].concat());
                text(&made["result"]["root_pane"]["pane_id"])
            }
            Some(pane) => {
                let made = self.json(&["pane", "split", pane, "--direction", "right"]);
                text(&made["result"]["pane"]["pane_id"])
            }
        };
        let prompt = format!("PS1='{name}> '; here={name}; clear");
        self.says(&[machine, &["pane", "run", &pane, &prompt]].concat());
        pane
    }

    /// Asks the core of a computer as a plain client.
    fn ask(&self, computer: &str, method: &str, params: Value) -> Value {
        let mut client = self.command(computer, "apollo-core");
        client
            .arg("connect")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut client = client.spawn().unwrap();
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(client.stdin.as_mut().unwrap(), "{call}").unwrap();
        let mut answer = String::new();
        BufReader::new(client.stdout.take().unwrap())
            .read_line(&mut answer)
            .unwrap();
        drop(client.stdin.take());
        client.wait().unwrap();
        let mut answer: Value = serde_json::from_str(&answer).unwrap();
        assert!(answer["error"].is_null(), "{method}: {answer}");
        answer["result"].take()
    }

    fn core_id(&self, computer: &str) -> String {
        text(&self.ask(computer, "server.status", json!({}))["core"]["id"])
    }

    fn layout(&self, computer: &str) -> (Layout, Value) {
        let mut doc = self.ask(computer, "doc.get", json!({"name": DOCUMENT}));
        (
            Layout::read(doc["value"].take()).unwrap(),
            doc["version"].take(),
        )
    }

    /// Changes the shared layout of a computer, as another client does.
    fn intends(&self, computer: &str, intent: &Intent) {
        for _ in 0..20 {
            let (layout, version) = self.layout(computer);
            let next = layout
                .apply(intent)
                .unwrap_or_else(|error| panic!("{intent:?}: {error}"))
                .layout;
            let params = json!({"name": DOCUMENT, "value": next, "version": version});
            if self.tries(computer, "doc.set", params) {
                return;
            }
        }
        panic!("somebody else always writes");
    }

    fn tries(&self, computer: &str, method: &str, params: Value) -> bool {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.ask(computer, method, params)
        }))
        .is_ok()
    }

    /// The pane on one computer that shows a program of the other one.
    fn place(&self, on: &str, of: &str) -> String {
        let (layout, core) = (self.layout(on).0, self.core_id(of));
        let shows =
            |pane: &apollo_layout::Pane| pane.shows().is_some_and(|shows| shows.core == core);
        let id = layout
            .panes()
            .find(|(.., pane)| shows(pane))
            .unwrap()
            .2
            .to_owned();
        id
    }

    /// Shows the program of a real pane in a tab of another computer.
    fn shows(&self, (from, real): (&str, &str), (into, to): (&str, Spot)) {
        let computers = ["here", "there", "third"];
        let known: Vec<_> = computers
            .iter()
            .filter(|computer| self.path(computer).exists())
            .map(|computer| (self.core_id(computer), self.layout(computer).0))
            .collect();
        let now_ms = || {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            now.unwrap().as_millis() as u64
        };
        let sources: Vec<_> = known
            .iter()
            .map(|(core, layout)| Source {
                core,
                layout,
                fresh: true,
                now_ms: now_ms(),
            })
            .collect();
        let at = |computer: &str| computers.iter().position(|one| *one == computer).unwrap();
        let writes = apollo_layout::show(&sources, (at(from), real), (at(into), to), now_ms());
        for (at, intent) in writes.unwrap() {
            self.intends(computers[at], &intent);
        }
    }
}

#[test]
fn a_tab_has_panes_of_two_machines_and_keys_reach_the_right_one() {
    let Some(mut mixed) = Mixed::new("mix") else {
        return;
    };
    // A line over each says what it is, and on which machine.
    mixed.sees(" office");
    let heads = mixed.shown().lines().next().unwrap().to_owned();
    assert_eq!(heads.matches("~ #1").count(), 2, "{heads}");
    assert_eq!(heads.matches("office").count(), 1, "{heads}");
    for round in 1..=3 {
        mixed.goes_to("faraway>");
        mixed.says(&format!("echo {round}-$here"), &format!("{round}-faraway"));
        mixed.goes_to("nearby>");
        mixed.says(&format!("echo {round}-$here"), &format!("{round}-nearby"));
    }
    // Both go on without a key, side by side.
    let counts = "for n in 1 2 3 4 5 6 7 8 9; do echo $here-$n; sleep 0.2; done";
    mixed.goes_to("faraway>");
    mixed.says("clear; cat >/dev/null <<E\rE", "faraway>");
    mixed.window.press(&format!("{counts}\r"));
    mixed.goes_to("nearby>");
    mixed.window.press(&format!("{counts}\r"));
    mixed.sees("faraway-9");
    mixed.sees("nearby-9");

    // A paste in one piece, and the mouse of a program that wants it.
    mixed.goes_to("faraway>");
    mixed.window.press("\x1b[200~echo pas''ted\x1b[201~");
    mixed.says("", "pasted");
    mixed.says("clear; printf '\\033[?1000h\\033[?1006h'; cat -v", "");
    std::thread::sleep(Duration::from_millis(500));
    let (left, _) = mixed.at("│");
    let (x, y) = (left + 10, 5);
    mixed
        .window
        .press(&format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m"));
    // In the cells of the pane: 10 from its left edge, and below its header.
    mixed.says("", "^[[<0;10;4M");
}

/// Draws its whole screen again for each size, with that and a frame of `#` at its edges.
const SIZES: &str = r##"
import os, signal
def draw():
    cols, rows = os.get_terminal_size(0)
    edge = "#" * cols
    lines = [edge] + ["#" + " " * (cols - 2) + "#"] * (rows - 2) + [edge]
    lines[2] = "#" + f"{rows} {cols}".ljust(cols - 2) + "#"
    os.write(1, ("\x1b[?2026h\x1b[H" + "\r\n".join(lines) + "\x1b[?2026l").encode())
os.write(1, b"\x1b[?1049h\x1b[?25l")
# One size after the other: a signal in the middle of a picture would draw another one into it.
signal.signal(signal.SIGWINCH, lambda *_: None)
signal.pthread_sigmask(signal.SIG_BLOCK, [signal.SIGWINCH])
draw()
while True:
    signal.sigwait([signal.SIGWINCH])
    draw()
"##;

impl Mixed {
    fn draws_sizes(&mut self) {
        std::fs::write(self.world.path("there/h/sizes.py"), SIZES).unwrap();
        self.goes_to("faraway>");
        // Its own screen has no bar for scrolling, so one column more.
        self.says("stty -echo; python3 sizes.py", "#28 99 ");
    }

    /// Whether the last column of the window is the right edge of the picture from there, and the
    /// border is its left one.
    fn is_whole(&self, size: &str) -> bool {
        let shown = self.shown();
        // The first row is the header.
        let rows = shown.lines().take(usize::from(self.size.1) - 1).skip(1);
        let whole = |line: &str| {
            line.split_once('│')
                .is_some_and(|(_, far)| far.starts_with('#') && far.ends_with('#'))
                && line.chars().count() == usize::from(self.size.0)
        };
        shown.contains(&format!("#{size} ")) && rows.into_iter().all(whole)
    }

    #[track_caller]
    fn whole_after(&self, size: &str) -> Duration {
        let begun = Instant::now();
        while !self.is_whole(size) {
            let late = begun.elapsed() >= SOON;
            assert!(
                !late,
                "no whole {size:?}, core has {}, on:\n{}",
                self.far_size(),
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        begun.elapsed()
    }
}

#[test]
fn a_program_there_gets_the_size_of_its_place() {
    let Some(mut mixed) = Mixed::new("siz") else {
        return;
    };
    mixed.draws_sizes();
    for (cols, rows) in [(150, 24), (181, 33), (120, 20), (200, 30)] {
        mixed.resize(cols, rows);
        mixed.sees("nearby>");
        mixed.whole_after(&format!("{} {}", rows - 2, cols / 2 - 1));
        assert_eq!(
            mixed.far_size(),
            format!("{} {} null", rows - 2, cols / 2 - 1)
        );
    }
    let (border, _) = mixed.at("│");
    mixed.window.press(&format!("\x1b[<0;{border};9M"));
    for x in (border - 40..border).rev().step_by(4) {
        mixed.window.press(&format!("\x1b[<32;{x};9M"));
        std::thread::sleep(Duration::from_millis(16));
    }
    let end = border - 40;
    mixed
        .window
        .press(&format!("\x1b[<32;{end};9M\x1b[<0;{end};9m"));
    mixed.whole_after("28 139");
}

/// Another window shows the same program in its own tab there, in another size.
#[test]
fn two_windows_show_the_same_program_in_two_sizes() {
    let Some(mut mixed) = Mixed::new("two") else {
        return;
    };
    mixed.draws_sizes();
    mixed.world.select("office");
    let mut whole = mixed.world.window(&[]);
    whole.sees("#29 200");
    std::thread::sleep(Duration::from_millis(500));
    mixed.window.press("x");
    mixed.whole_after("28 99");
    whole.press("x");
    wait("the size of the other window", || {
        (!mixed.far_size().starts_with("28 99 ")).then_some(())
    });
    std::thread::sleep(Duration::from_millis(300));
    // A person goes on in the mixed tab, in the far pane.
    mixed.window.press("x");
    mixed.whole_after("28 99");
    // And in the pane beside it, which is another program.
    whole.press("x");
    wait("the size of the other window", || {
        (!mixed.far_size().starts_with("28 99 ")).then_some(())
    });
    mixed.goes_to("nearby>");
    mixed.says("echo typed-$here", "typed-nearby");
    // Whoever uses a tab uses all of it.
    mixed.whole_after("28 99");
    whole.press("x");
    wait("the size of the other window", || {
        (!mixed.far_size().starts_with("28 99 ")).then_some(())
    });
    drop(whole);
    mixed.whole_after("28 99");
}

/// The hangup reaches the engine for that machine as well as the window.
#[test]
fn a_closed_terminal_gives_the_size_of_a_far_program_back() {
    let Some(mut mixed) = Mixed::new("hup") else {
        return;
    };
    mixed.draws_sizes();
    mixed.world.select("office");
    let mut whole = mixed.world.window(&[]);
    whole.sees("#29 200");
    std::thread::sleep(Duration::from_millis(500));
    mixed.window.press("x");
    mixed.whole_after("28 99");
    whole.press("x");
    wait("the size of the other window", || {
        (!mixed.far_size().starts_with("28 99 ")).then_some(())
    });
    std::thread::sleep(Duration::from_millis(500));
    let group = -(whole.child.process_id().unwrap() as i32);
    // SAFETY: the window that this test started leads this group.
    assert_eq!(unsafe { libc::kill(group, libc::SIGHUP) }, 0);
    mixed.whole_after("28 99");
}

impl World {
    /// Lets the next window start with this machine in front.
    fn select(&self, label: &str) {
        let machines = self.json(&["machine", "list", "--json"]);
        let found = machines
            .as_array()
            .unwrap()
            .iter()
            .find(|one| one["label"] == label)
            .unwrap();
        let choice = json!({"version": 1, "selected_profile": found["id"]});
        for app in ["apollo", "apollo-dev"] {
            let folder = self.path("here/s").join(app).join("client");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("endpoint-selection.json"), choice.to_string()).unwrap();
        }
    }

    fn bridges(&self) -> Vec<i32> {
        let end = self.path("there/bin/apollo-core").display().to_string();
        let output = std::process::Command::new("pgrep")
            .args(["-f", &format!("{end} connect")])
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        text.split_whitespace()
            .map(|pid| pid.parse().unwrap())
            .collect()
    }

    /// Cuts the line. With `locked` nobody gets another one.
    fn cuts_line(&self, locked: bool) {
        if locked {
            self.program("here/bin/ssh-away", "#!/bin/sh\nexit 255\n");
            std::fs::rename(self.path("here/bin/ssh"), self.path("here/bin/ssh-real")).unwrap();
            std::fs::rename(self.path("here/bin/ssh-away"), self.path("here/bin/ssh")).unwrap();
        }
        let bridges = self.bridges();
        assert!(!bridges.is_empty());
        for pid in bridges {
            // SAFETY: a program of this test.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }

    fn line_is_back(&self) {
        std::fs::rename(self.path("here/bin/ssh-real"), self.path("here/bin/ssh")).unwrap();
    }
}

#[test]
fn a_cut_line_stops_only_the_far_pane() {
    let Some(mut mixed) = Mixed::new("cut") else {
        return;
    };
    mixed.goes_to("faraway>");
    mixed.says("echo before-$here", "before-faraway");
    // Short: what is typed meanwhile waits.
    mixed.world.cuts_line(true);
    mixed.window.press("echo meanwhile-$here\r");
    mixed.sees("◐ office is away. Its programs run on. Apollo connects again by itself.");
    assert!(!mixed.shown().contains("meanwhile-"), "{}", mixed.shown());
    mixed.goes_to("nearby>");
    mixed.says("echo alone-$here", "alone-nearby");
    assert!(mixed.shown().contains("before-faraway"));
    mixed.world.line_is_back();
    mixed.sees("meanwhile-faraway");
    mixed.misses("is away");

    // Long: the process of that machine ends, and another one comes.
    mixed.world.cuts_line(true);
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(14) {
        let number = begun.elapsed().as_millis();
        mixed.says(&format!("echo {number}-$here"), &format!("{number}-nearby"));
        let shown = mixed.shown();
        assert!(shown.contains("meanwhile-faraway"), "{shown}");
        let veil = begun.elapsed() > Duration::from_secs(4);
        assert!(!veil || shown.contains("office is away"), "{shown}");
        mixed.window.press("clear\r");
        std::thread::sleep(Duration::from_millis(500));
    }
    mixed.goes_to("nearby>");
    // A close would end only what is here, and says so.
    let layout = mixed.world.layout("here").0;
    mixed.window.press("\x11X");
    mixed.sees("Runs on");
    mixed.window.press("\x1b");
    mixed.misses("Runs on");
    assert_eq!(mixed.world.layout("here").0, layout);
    mixed.goes_to("faraway>");
    mixed.says("echo lost-$here", "Your keys were not sent");
    mixed.world.line_is_back();
    let begun = Instant::now();
    let end = begun + Duration::from_secs(90);
    let mut number = 0;
    while !mixed.shown().contains("-again-faraway") {
        assert!(Instant::now() < end, "{}", mixed.shown());
        number += 1;
        mixed.window.press(&format!("echo {number}-again-$here\r"));
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(!mixed.shown().contains("lost-"), "{}", mixed.shown());
    assert!(mixed.shown().contains("meanwhile-faraway"));
}

/// Two pictures of 100 by 100 pixels without any order, for the same number.
const IMAGE: &str = r#"
import base64, os, random
random.seed(7)
data = base64.b64encode(bytes(random.randrange(256) for _ in range(30000))).decode()
parts = [data[at:at + 4096] for at in range(0, len(data), 4096)]
for number, part in enumerate(parts):
    first = "a=T,f=24,s=100,v=100,i=1," if number == 0 else ""
    more = int(number < len(parts) - 1)
    os.write(1, f"\x1b_G{first}q=2,m={more};{part}\x1b\\".encode())
os.write(1, b"\r\n")
"#;

impl Mixed {
    /// The left upper cells and the sizes of the pictures on the screen.
    fn pictures(&self) -> Vec<(i32, i32, u32, u32)> {
        let drawn = self.window.screen.lock().unwrap()[self.old..].to_vec();
        let mut screen = ghostty_vt::Terminal::new(self.size.0, self.size.1, 0).unwrap();
        screen.resize(self.size.0, self.size.1, 10, 20).unwrap();
        screen.enable_kitty_graphics().unwrap();
        screen.write(&drawn);
        let placed = screen.kitty_image_placements().unwrap();
        let mut pictures: Vec<_> = placed
            .iter()
            .map(|one| {
                let at = &one.render;
                (at.viewport_col, at.viewport_row, at.grid_cols, at.grid_rows)
            })
            .collect();
        pictures.sort();
        pictures
    }

    fn has_pictures(&self, wanted: &[(i32, i32, u32, u32)]) {
        let begun = Instant::now();
        while self.pictures() != wanted {
            assert!(
                begun.elapsed() < SOON,
                "{:?}\n{}",
                self.pictures(),
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn pictures_of_two_machines_with_one_number_stay_apart() {
    let Some(mut mixed) = Mixed::new("pic") else {
        return;
    };
    for computer in ["here", "there"] {
        std::fs::write(mixed.world.path(computer).join("h/image.py"), IMAGE).unwrap();
    }
    // A terminal that says how large its cells are.
    mixed.resize(200, 30);
    mixed.sees("faraway>");
    mixed.sees("nearby>");
    mixed.goes_to("faraway>");
    mixed.window.press("clear; python3 image.py\r");
    // Below the header of the pane, or below the line with the command.
    mixed.has_pictures(&[(101, 1, 10, 5)]);
    mixed.goes_to("nearby>");
    mixed.window.press("clear; python3 image.py\r");
    mixed.has_pictures(&[(0, 1, 10, 5), (101, 1, 10, 5)]);
    mixed.window.press("clear\r");
    mixed.has_pictures(&[(101, 1, 10, 5)]);
}

#[test]
fn the_wheel_and_a_selection_are_for_the_far_pane() {
    let Some(mut mixed) = Mixed::new("sel") else {
        return;
    };
    mixed.goes_to("faraway>");
    mixed.says(
        "for n in 1 2 3 4 5 6 7 8 9; do for m in 0 1 2 3 4 5 6 7 8 9; do echo row-$n$m; done; done",
        "row-99",
    );
    std::thread::sleep(Duration::from_millis(300));
    let (x, y) = (130, 10);
    for _ in 0..10 {
        mixed.window.press(&format!("\x1b[<64;{x};{y}M"));
        std::thread::sleep(Duration::from_millis(50));
    }
    // The first row after all ten: before, the rows still move below the click.
    mixed.sees("row-43");
    assert!(!mixed.shown().contains("row-99"), "{}", mixed.shown());
    let (x, y) = mixed.at("row-50");
    let after = mixed.bytes();
    mixed.window.press(&format!("\x1b[<0;{x};{y}M"));
    std::thread::sleep(Duration::from_millis(100));
    mixed
        .window
        .press(&format!("\x1b[<32;{};{y}M\x1b[<0;{};{y}m", x + 5, x + 5));
    // `row-50`, for the clipboard.
    mixed.writes("cm93LTUw", after);
    // A key goes to the end again.
    mixed.says("echo typed-$here", "typed-faraway");
}

/// What goes to a program goes to its machine, and the rest stays with the tab.
#[test]
fn all_that_a_person_does_with_a_far_pane_reaches_its_machine() {
    let Some(mut mixed) = Mixed::new("all") else {
        return;
    };
    mixed.goes_to("faraway>");
    let (x, _) = mixed.at("faraway>");

    // Its name.
    mixed.window.press("\x11P");
    std::thread::sleep(Duration::from_millis(300));
    mixed.window.press("\x15Store\r");
    mixed.sees(">_ Store");
    mixed.window.press("\x1b");
    std::thread::sleep(Duration::from_millis(300));
    let named = |computer: &str| {
        let layout = mixed.world.layout(computer).0;
        let found = layout
            .panes()
            .any(|(.., pane)| pane.label.as_deref() == Some("Store"));
        found
    };
    assert!(named("there") && !named("here"));

    // The whole tab for it.
    mixed.command("z");
    mixed.misses("nearby>");
    mixed.says("stty size", "28 199");
    mixed.sees(">_ Store");
    mixed.command("z");
    mixed.sees("nearby>");
    mixed.says("clear; stty size", "28 98");

    // A link opens here.
    mixed.says(
        "printf '\\nhttps://example.invalid/%s\\n' page",
        "https://example.invalid/page",
    );
    let (x_link, y) = mixed.at("https://example.invalid/page");
    assert_eq!(x_link, x);
    for end in ["M", "m"] {
        mixed.window.press(&format!("\x1b[<16;{};{y}{end}", x + 3));
    }
    let begun = Instant::now();
    while !own_folders::asked_of_the_desktop()
        .iter()
        .any(|line| line.contains("example.invalid/page"))
    {
        assert!(begun.elapsed() < SOON, "no browser: {}", mixed.shown());
        std::thread::sleep(Duration::from_millis(50));
    }

    // Its history in the editor, over its place only.
    mixed.says("clear; echo in-his''tory", "in-history");
    mixed.command("e");
    mixed.sees("│~");
    mixed.sees("in-history");
    mixed.sees("nearby>");
    mixed.window.press(":q!\r");
    mixed.misses("│~");
    // The editor cleans its screen before it ends.
    std::thread::sleep(Duration::from_millis(500));
    mixed.says("echo again-$here", "again-faraway");

    // A mark with keys, for the clipboard.
    let after = mixed.bytes();
    mixed.window.press("\x11v");
    std::thread::sleep(Duration::from_millis(300));
    for key in ["k", "0", "v", "$", "y"] {
        mixed.window.press(key);
        std::thread::sleep(Duration::from_millis(100));
    }
    mixed.writes("YWdhaW4tZmFyYXdheQ", after);
    mixed.says("echo typed-$here", "typed-faraway");
}

/// A file of this computer that is dropped on a far pane is copied to the machine of its program.
#[test]
fn a_dropped_file_goes_to_the_machine_of_the_far_pane() {
    let Some(world) = World::new("drop") else {
        return;
    };
    // Both computers have one disk here, so only the processes of the window have this one open.
    let plan = world.path("here/201");
    std::fs::write(&plan, "a plan").unwrap();
    std::os::unix::fs::symlink("/dev/fd/201", world.path("here/h/plan.txt")).unwrap();
    let opens = format!(
        "#!/bin/bash\nexec 201<'{}'\nexec apollo \"$@\"\n",
        plan.display()
    );
    world.program("here/bin/with-files", &opens);
    world.add_machine();
    let far = world.shell(&["--machine", "office"], None, "faraway");
    let near = world.shell(&[], None, "nearby");
    world.shows(("there", &far), ("here", beside(&near)));
    let window = world.window_of("with-files", &[]);
    let mut mixed = Mixed {
        world,
        window,
        size: (200, 30),
        old: 0,
    };
    mixed.sees("nearby>");
    mixed.sees("faraway>");
    mixed.goes_to("faraway>");
    let file = mixed.world.path("here/h/plan.txt").display().to_string();
    mixed.window.press("cp ");
    mixed.window.press(&format!("\x1b[200~{file}\x1b[201~"));
    mixed.window.press(" here.txt && cat here.txt\r");
    mixed.sees("a plan");
    let copy = mixed.world.path("there/h/here.txt");
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "a plan");
}

/// What a person sees in a far pane is no news in the list.
#[test]
fn an_agent_that_gets_done_in_a_far_pane_in_front_is_seen() {
    let Some(mut mixed) = Mixed::new("seen") else {
        return;
    };
    mixed.world.program("there/bin/claude", AGENT);
    mixed.goes_to("faraway>");
    mixed.says("exec claude", " · Idle");
    mixed.says("working", " · Working");
    mixed.says("idle", " · Idle");
    std::thread::sleep(Duration::from_secs(1));
    assert!(!mixed.shown().contains("Done"), "{}", mixed.shown());
}

#[test]
fn a_person_goes_to_the_other_machine_and_back() {
    let Some(mut mixed) = Mixed::new("go") else {
        return;
    };
    mixed.draws_sizes();
    for app in ["apollo", "apollo-dev"] {
        let config = mixed.world.path("here/c").join(app).join("config.toml");
        std::fs::write(
            config,
            "onboarding = false\n[ui]\nsidebar_start_collapsed = false\n",
        )
        .unwrap();
    }
    mixed.window = mixed.world.window(&[]);
    mixed.sees("nearby>");
    for _ in 1..=3 {
        mixed.sees("│#28 79 ");
        mixed.goes_to("faraway");
        mixed.sees("#29 160 ");
        mixed.sees("office");
        mixed.goes_to("nearby");
        mixed.sees("nearby>");
    }
}

/// One tab on `office` with its own program, one of this computer, and two of a third one.
#[test]
fn a_tab_of_another_machine_has_panes_of_three() {
    let Some(world) = World::new("three") else {
        return;
    };
    world.add_machine();
    world.add_third();
    world.says(&[
        "machine",
        "add",
        "crate",
        "--label",
        "barn",
        "--remote-session",
        &world.session,
    ]);
    let (office, barn) = (["--machine", "office"], ["--machine", "barn"]);
    let tab = world.shell(&office, None, "faraway");
    let near = world.shell(&[], None, "nearby");
    let one = world.shell(&barn, None, "hay");
    let other = world.shell(&barn, None, "straw");
    let below = |pane: &str| Spot::Beside {
        pane: pane.into(),
        split: Split::Down,
        ratio: 0.5,
        before: false,
    };
    world.shows(("here", &near), ("there", beside(&tab)));
    world.shows(("third", &one), ("there", below(&tab)));
    let hay = world.place("there", "third");
    world.shows(
        ("third", &other),
        ("there", below(&world.place("there", "here"))),
    );
    world.select("office");
    let window = world.window(&[]);
    let mut mixed = Mixed {
        world,
        window,
        size: (200, 30),
        old: 0,
    };
    for name in ["faraway>", "nearby>", "hay>", "straw>"] {
        mixed.sees(name);
    }
    for name in ["straw", "nearby", "hay", "faraway", "straw"] {
        mixed.goes_to(&format!("{name}>"));
        mixed.says("echo in-$here", &format!("in-{name}"));
    }
    // Its program goes on, and is seen in its own tab again.
    let (layout, _) = mixed.world.layout("third");
    let (_, _, real, pane) = layout.panes().find(|(_, _, id, _)| *id == one).unwrap();
    let view = pane.shown().unwrap().view;
    let home = Intent::SeenHome {
        pane: real.into(),
        view: view.clone(),
    };
    mixed.world.intends("third", &home);
    mixed.sees("Moved away");
    assert!(!mixed.shown().contains("in-hay"), "{}", mixed.shown());
    mixed.world.intends("there", &Intent::Hide { view });
    let begun = Instant::now();
    while mixed.shown().contains("Moved away") {
        assert!(begun.elapsed() < SOON, "{}", mixed.shown());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(mixed
        .world
        .layout("there")
        .0
        .panes()
        .all(|(_, _, id, _)| id != hay));
    mixed.goes_to("straw>");
    mixed.says("echo still-$here", "still-straw");
}

/// In its own tab the neighbours of a pane that is seen elsewhere have its room.
/// The engine of the tab is gone then. Its picture stays, and the other programs go on.
#[test]
fn a_tab_whose_machine_is_away_goes_on_with_the_others() {
    let Some(world) = World::new("own") else {
        return;
    };
    world.add_machine();
    let far = world.shell(&["--machine", "office"], None, "faraway");
    let near = world.shell(&[], None, "nearby");
    world.shows(("here", &near), ("there", beside(&far)));
    world.select("office");
    let window = world.window(&[]);
    let mut mixed = Mixed {
        world,
        window,
        size: (200, 30),
        old: 0,
    };
    mixed.sees("faraway>");
    mixed.sees("nearby>");
    mixed.goes_to("nearby>");
    mixed.says("echo before-$here", "before-nearby");
    mixed.world.cuts_line(true);
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(16) {
        let number = begun.elapsed().as_millis();
        mixed.says(&format!("echo {number}-$here"), &format!("{number}-nearby"));
        std::thread::sleep(Duration::from_millis(700));
        mixed.window.press("clear\r");
    }
    mixed.sees("office is away");
    mixed.goes_to("nearby>");
    mixed.says("echo after-$here", "after-nearby");
    mixed.world.line_is_back();
    mixed.misses("is away");
    // Its new engine draws the tab first.
    std::thread::sleep(Duration::from_secs(1));
    mixed.goes_to("faraway>");
    mixed.says("echo back-$here", "back-faraway");
}

#[test]
fn a_real_pane_that_is_seen_elsewhere_has_no_room_in_its_own_tab() {
    let Some(world) = World::new("own") else {
        return;
    };
    world.add_machine();
    let office = ["--machine", "office"];
    let far = world.shell(&office, None, "faraway");
    let made = world.json(&[
        "--machine",
        "office",
        "pane",
        "split",
        &far,
        "--direction",
        "right",
    ]);
    let other = text(&made["result"]["pane"]["pane_id"]);
    world.says(&[
        "--machine",
        "office",
        "pane",
        "run",
        &other,
        "PS1='other> '; here=other; clear",
    ]);
    let near = world.shell(&[], None, "nearby");
    world.select("office");
    let window = world.window(&[]);
    let mut mixed = Mixed {
        world,
        window,
        size: (200, 30),
        old: 0,
    };
    mixed.sees("faraway>");
    // The change to that machine takes no click before it is over.
    std::thread::sleep(Duration::from_secs(1));
    mixed.goes_to("other>");
    mixed.says("stty size", "29 98");
    mixed.world.shows(("there", &far), ("here", beside(&near)));
    let begun = Instant::now();
    while mixed.shown().contains("faraway>") {
        assert!(begun.elapsed() < SOON, "{}", mixed.shown());
        std::thread::sleep(Duration::from_millis(20));
    }
    mixed.says("clear; stty size", "29 199");
    mixed
        .world
        .says(&["--machine", "office", "pane", "zoom", &other, "--on"]);
    mixed.says("echo zoomed-$here", "zoomed-other");
}

impl Mixed {
    fn has_no_place(&self) {
        let begun = Instant::now();
        while self
            .world
            .layout("here")
            .0
            .panes()
            .any(|(.., pane)| pane.shows().is_some())
        {
            assert!(
                begun.elapsed() < SOON,
                "a place is left on:\n{}",
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn programs(&self, computer: &str) -> usize {
        self.world
            .layout(computer)
            .0
            .panes()
            .filter(|(.., pane)| pane.terminal.is_some())
            .count()
    }
}

#[test]
fn a_far_program_and_its_place_go_together() {
    let Some(mut mixed) = Mixed::new("end") else {
        return;
    };
    let office = ["--machine", "office"];
    let near = mixed
        .world
        .layout("here")
        .0
        .panes()
        .find(|(.., pane)| pane.terminal.is_some())
        .unwrap()
        .2
        .to_owned();
    let second = mixed.world.shell(&office, None, "second");
    let third = mixed.world.shell(&office, None, "third");
    mixed.world.shell(&office, None, "stays");
    let all = mixed.programs("there");
    assert_eq!(all, 4);

    // A person closes it.
    mixed.goes_to("faraway>");
    mixed.window.press("\x11x\x1b");
    mixed.has_no_place();
    assert_eq!((mixed.programs("here"), mixed.programs("there")), (1, 3));
    mixed.sees("nearby>");

    // It ends by itself.
    mixed.old = mixed.bytes();
    mixed
        .world
        .shows(("there", &second), ("here", beside(&near)));
    mixed.sees("second>");
    std::thread::sleep(Duration::from_secs(10));
    mixed.goes_to("second>");
    mixed.window.press("exit\r");
    mixed.has_no_place();
    assert_eq!((mixed.programs("here"), mixed.programs("there")), (1, 2));

    // The whole tab.
    mixed.world.shell(&[], None, "other");
    mixed
        .world
        .shows(("there", &third), ("here", beside(&near)));
    mixed.sees("third>");
    mixed.goes_to("third>");
    mixed.window.press("\x11X");
    mixed.sees("nearby — 2 panes");
    mixed.window.press("\r");
    mixed.has_no_place();
    assert_eq!((mixed.programs("here"), mixed.programs("there")), (1, 1));
}

/// A far agent goes on when its tab closes that way, also one that no window saw yet. A far shell ends.
#[test]
fn a_tab_that_keeps_its_agents_keeps_those_of_other_machines() {
    let Some(mut mixed) = Mixed::new("keep") else {
        return;
    };
    mixed.world.program("there/bin/claude", AGENT);
    mixed.goes_to("faraway>");
    let real = mixed.world.layout("there").0;
    let (pane, terminal) = real
        .panes()
        .find_map(|(_, _, id, pane)| Some((id.to_owned(), pane.terminal.clone()?)))
        .unwrap();
    let here = mixed.world.layout("here").0;
    let near = here
        .panes()
        .find_map(|(.., pane)| pane.terminal.clone())
        .unwrap();
    mixed.window.press("exec claude\r");
    mixed.runs("close tab (keep");
    mixed.sees("Ends now");
    mixed.window.press("\r");
    mixed.has_no_place();
    let here = mixed.world.layout("here").0;
    assert!(
        here.panes().all(|(.., pane)| !pane.has(&near)),
        "a shell ends: {here:?}"
    );
    let after = mixed.world.layout("there").0;
    assert!(after.panes().all(|(_, _, id, _)| id != pane));
    assert!(
        after.detached.iter().any(|one| one.terminal == terminal),
        "it goes on: {after:?}"
    );
    assert!(after.closing.is_empty());
}

/// A script closes what it names on one machine, and hears what that means for the others.
#[test]
fn a_script_hears_what_its_close_means_elsewhere() {
    let Some(mixed) = Mixed::new("script") else {
        return;
    };
    let here = mixed.world.layout("here").0;
    let tab = here
        .panes()
        .find(|(.., pane)| pane.shows().is_some())
        .unwrap()
        .1
        .id
        .clone();
    let closed = mixed.world.json(&["tab", "close", &tab]);
    let notes = closed["result"]["notes"].to_string();
    assert!(
        notes.contains("showed a program of ") && notes.contains(" runs on there."),
        "{closed}"
    );
    assert_eq!(mixed.programs("there"), 1);

    let second = mixed.world.shell(&["--machine", "office"], None, "second");
    let near = mixed.world.shell(&[], None, "other");
    mixed
        .world
        .shows(("there", &second), ("here", beside(&near)));
    let closed = mixed
        .world
        .json(&["--machine", "office", "pane", "close", &second]);
    let notes = closed["result"]["notes"].to_string();
    assert!(notes.contains("ended too. It was shown on"), "{closed}");

    // Of a tab it closes only what one sees in it.
    let office = ["--machine", "office"];
    let tab_of = |pane: &str| {
        let layout = mixed.world.layout("there").0;
        let (_, tab, _, one) = layout.panes().find(|(_, _, id, _)| *id == pane).unwrap();
        (tab.id.clone(), one.terminal.clone().unwrap())
    };
    for keep in [false, true] {
        let moved = mixed.world.shell(&office, None, "moved");
        let split = [
            &office[..],
            &["pane", "split", &moved, "--direction", "right"],
        ]
        .concat();
        let made = mixed.world.json(&split);
        let stays_not = text(&made["result"]["pane"]["pane_id"]);
        mixed
            .world
            .shows(("there", &moved), ("here", beside(&near)));
        let ((tab, goes_on), (_, ends)) = (tab_of(&moved), tab_of(&stays_not));
        let how: &[&str] = if keep { &["--keep-agents"] } else { &[] };
        let close = [&office[..], &["tab", "close", &tab], how].concat();
        let closed = mixed.world.json(&close);
        let notes = closed["result"]["notes"].to_string();
        assert!(notes.contains("runs on. It is shown on"), "{closed}");
        let after = mixed.world.layout("there").0;
        assert!(
            after
                .panes()
                .any(|(_, _, id, pane)| id == moved && pane.has(&goes_on)),
            "{after:?}"
        );
        assert!(
            after.panes().all(|(.., pane)| !pane.has(&ends))
                && !after.closing.contains_key(&goes_on)
        );
        let refused = mixed.world.fails(&close);
        assert!(refused.contains("close them there"), "{refused}");
    }
}

/// Somebody puts the workspace into another group while a person writes its new name.
#[test]
fn a_name_is_only_for_the_group_that_the_person_saw() {
    let Some(mut mixed) = Mixed::new("name") else {
        return;
    };
    let id = mixed.world.layout("here").0.workspaces[0].id.clone();
    let group = |id: &str, name: &str| {
        serde_json::from_value(json!({"id": format!("g-{id}"), "name": name, "named_ms": 5}))
            .unwrap()
    };
    let puts = |mixed: &Mixed, mark| {
        let intent = Intent::Group {
            workspace: id.clone(),
            group: Some(mark),
        };
        mixed.world.intends("here", &intent);
    };
    puts(&mixed, group("4be1c09a7d2f6635", "Shop"));
    // The window hears it from its engine.
    std::thread::sleep(Duration::from_secs(1));
    mixed.runs("rename workspace");
    mixed.sees("Shop");
    puts(&mixed, group("00000000000000aa", "Docs"));
    std::thread::sleep(Duration::from_secs(1));
    mixed.window.press("\x15Market\r");
    mixed.sees("another group");
    let space = &mixed.world.layout("here").0.workspaces[0];
    assert_eq!(space.name.as_deref(), Some("Docs"));
    assert_eq!(space.group().unwrap().name.as_deref(), Some("Docs"));
}

impl Mixed {
    /// Runs a line of the command palette.
    fn runs(&mut self, line: &str) {
        for part in ["\x11", "p", line] {
            self.window.press(part);
            std::thread::sleep(Duration::from_millis(300));
        }
        self.sees(line);
        self.window.press("\r");
        std::thread::sleep(Duration::from_millis(300));
    }

    /// Back to typing.
    fn types(&mut self) {
        self.window.press("\x1b");
        std::thread::sleep(Duration::from_millis(400));
    }

    /// The names of the workspaces of a computer, with the number of their tabs.
    fn spaces(&self, computer: &str) -> Vec<(String, usize)> {
        let layout = self.world.layout(computer).0;
        let spaces = layout.workspaces.iter();
        spaces
            .map(|one| (one.name.clone().unwrap_or_default(), one.tabs.len()))
            .collect()
    }

    fn has_spaces(&self, computer: &str, wanted: &[(&str, usize)]) {
        let wanted: Vec<_> = wanted
            .iter()
            .map(|(name, tabs)| ((*name).to_owned(), *tabs))
            .collect();
        let begun = Instant::now();
        while self.spaces(computer) != wanted {
            let late = begun.elapsed() > SOON;
            assert!(
                !late,
                "{computer}: {:?} on:\n{}",
                self.spaces(computer),
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A workspace gets a part on another machine, which leaves and comes back, has the same name, and
/// closes alone or with the rest.
#[test]
fn a_workspace_is_on_two_machines() {
    let Some(world) = World::new("wsp") else {
        return;
    };
    world.add_machine();
    world.says(&["--machine", "office", "workspace", "list"]);
    world.shell(&[], None, "nearby");
    let window = world.window(&[]);
    let mut mixed = Mixed {
        world,
        window,
        size: (200, 30),
        old: 0,
    };
    mixed.sees("nearby>");
    std::fs::create_dir_all(mixed.world.path("there/h/shop")).unwrap();
    mixed.command("b");
    mixed.command("m");

    // The first start there asks for the folder, and again when it is not there.
    mixed.runs("New terminal on office");
    mixed.sees("Start a terminal on office in nearby");
    mixed.window.press("\x15~/nowhere\r");
    mixed.sees("There is no folder ~/nowhere");
    mixed.has_spaces("there", &[("", 1)]);
    mixed.window.press("\x15~/shop\r");
    mixed.sees("2 shop #1");
    mixed.types();
    mixed.says("pwd", "there/h/shop");
    mixed.has_spaces("there", &[("", 1), ("nearby", 1)]);

    // The next one does not.
    mixed.command("1");
    mixed.sees("nearby>");
    mixed.runs("New terminal on office");
    // What is typed meanwhile is for that one.
    mixed.window.press("\x1b[27uecho early-$((40+2)) $(pwd)\r");
    mixed.sees("3 shop #2");
    mixed.sees("early-42 ");
    assert!(mixed.shown().contains("there/h/shop"), "{}", mixed.shown());
    mixed.types();

    // One name for both.
    mixed.window.press("\x11");
    std::thread::sleep(Duration::from_millis(300));
    mixed.window.press("$");
    std::thread::sleep(Duration::from_millis(300));
    mixed.window.press("\x15Store\r");
    mixed.has_spaces("here", &[("Store", 1)]);
    mixed.has_spaces("there", &[("", 1), ("Store", 2)]);
    mixed.types();

    mixed.runs("Separate office again");
    mixed.misses("3 shop #2");
    mixed.sees("2 shop #2");
    mixed.types();
    mixed.runs("Join with another workspace");
    mixed.sees("Store · ");
    mixed.window.press("\r");
    mixed.sees("3 shop #2");
    mixed.types();

    // What runs there ends, and the rest stays.
    mixed.runs("Close on office");
    mixed.sees("Close on office?");
    mixed.window.press("\r");
    mixed.has_spaces("there", &[("", 1)]);
    mixed.has_spaces("here", &[("Store", 1)]);
    // The person stays in what is left of it.
    mixed.sees("nearby>");
    mixed.types();

    // All of it.
    mixed.runs("New terminal on office");
    mixed.sees("Folder");
    mixed.window.press("\x15~/shop\r");
    mixed.sees("2 shop #1");
    mixed.types();
    mixed.runs("Close Store on all machines");
    mixed.sees("Close workspace?");
    mixed.window.press("\r");
    mixed.has_spaces("there", &[("", 1)]);
    mixed.has_spaces("here", &[]);
    std::thread::sleep(Duration::from_secs(1));
}

/// A person drags a tab of another machine onto a pane here, and takes it out again.
#[test]
fn a_tab_of_another_machine_is_dragged_into_a_tab_here_and_back() {
    let Some(world) = World::new("drg") else {
        return;
    };
    world.add_machine();
    world.says(&["--machine", "office", "workspace", "list"]);
    world.shell(&[], None, "nearby");
    let window = world.window(&[]);
    let mut mixed = Mixed {
        world,
        window,
        size: (200, 30),
        old: 0,
    };
    mixed.sees("nearby>");
    mixed.command("b");
    mixed.command("m");
    mixed.runs("New terminal on office");
    mixed.sees("Folder");
    mixed.window.press("\x15~\r");
    mixed.sees("2 ~ #1");
    mixed.types();
    mixed.window.press("PS1='faraway> '; here=faraway; clear\r");
    mixed.sees("faraway>");
    mixed.command("1");
    mixed.sees("nearby>");
    std::thread::sleep(Duration::from_secs(1));
    let (x, y) = mixed.at("2 ~ #1");
    let drag = |mixed: &mut Mixed, from: (u16, u16), to: (u16, u16)| {
        mixed
            .window
            .press(&format!("\x1b[<0;{};{}M", from.0, from.1));
        for step in 1..=10u16 {
            let at = |a: u16, b: u16| {
                (i32::from(a) + (i32::from(b) - i32::from(a)) * i32::from(step) / 10) as u16
            };
            let (x, y) = (at(from.0, to.0), at(from.1, to.1));
            mixed.window.press(&format!("\x1b[<32;{x};{y}M"));
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    drag(&mut mixed, (x + 2, y), (140, 12));
    mixed.sees("goes here, at the right of");
    mixed.window.press("\x1b[<0;140;12m");
    mixed.sees("faraway>");
    mixed.sees("nearby>");
    mixed.misses("2 ~ #1");
    mixed.goes_to("faraway>");
    mixed.says("echo together-$here", "together-faraway");
    mixed.goes_to("nearby>");
    mixed.says("echo together-$here", "together-nearby");
    mixed.goes_to("faraway>");
    mixed.runs("Move pane to new tab");
    mixed.sees("2 ~ #1");
    mixed.misses("nearby>");
    mixed.types();
    mixed.says("echo back-$here", "back-faraway");
    mixed.command("1");
    mixed.sees("nearby>");
}

/// Says how it is by OSC 7501. `start office codex` starts another agent there.
const AGENT: &str = r#"#!/bin/sh
app=$(basename "$0")
state=working
[ "$app" = claude ] && { app=claude-code; state=idle; }
printf '\033]7501;state=%s:app=%s\007' "$state" "$app"
while read -r word machine program; do
  case "$word" in
    working | idle) printf '\033]7501;state=%s:app=%s\007' "$word" "$app" ;;
    start) apollo-core run --on "$machine" --bg "$program" >/dev/null 2>&1 ;;
    *) echo "got: $word" ;;
  esac
done
"#;

impl Mixed {
    /// Clicks on the last of these words in the sidebar.
    fn lists(&mut self, text: &str) {
        self.sees(text);
        let shown = self.shown();
        let found = shown.lines().enumerate().filter_map(|(row, line)| {
            let at = line.rfind(text)?;
            Some((line[..at].chars().count() + 1, row + 1))
        });
        let (x, y) = found.last().unwrap();
        let at = format!("\x1b[<0;{x};{y}");
        self.window.press(&format!("{at}M{at}m"));
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// An agent here starts two on another machine. They are below it. One gets a tab of its own, and
/// the other one ends with it.
#[test]
fn a_helper_on_another_machine_belongs_to_the_one_that_started_it() {
    let Some(world) = World::new("hlp") else {
        return;
    };
    world.program("here/bin/claude", AGENT);
    world.program("there/bin/codex", AGENT);
    world.add_machine();
    world.says(&["--machine", "office", "workspace", "list"]);
    world.shell(&[], None, "nearby");
    let window = world.window(&[]);
    let mut mixed = Mixed {
        world,
        window,
        size: (200, 30),
        old: 0,
    };
    mixed.sees("nearby>");
    mixed.command("b");
    mixed.command("m");
    mixed.window.press("exec claude\r");
    mixed.sees("Idle");
    mixed.window.press("start office codex\r");
    mixed.sees("↳");
    let helpers = |mixed: &Mixed| {
        let all = mixed.world.ask("there", "terminal.list", json!({}));
        let all = all["terminals"].as_array().unwrap().clone();
        let lives = |one: &&Value| {
            one["state"] == "live" && one["parent"].as_str().is_some_and(|by| by.contains('/'))
        };
        all.iter().filter(lives).count()
    };
    mixed.sees("Working");
    assert_eq!(helpers(&mixed), 1);
    // Its card, and a message to it.
    mixed.lists("codex");
    mixed.sees("ctrl+q x close");
    mixed.says("hello", "got: hello");
    // It gets a tab, and then is not below another one any more.
    mixed.command("t");
    mixed.misses("↳");
    mixed.says("tab", "got: tab");
    // Its starter is before it in the list.
    mixed.command("\x1b[A");
    mixed.sees("nearby>");
    mixed.window.press("start office codex\r");
    mixed.sees("↳");
    // The question for its starter names it, with its machine.
    mixed.window.press("\x11");
    std::thread::sleep(Duration::from_millis(300));
    mixed.window.press("x");
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(helpers(&mixed), 2);
    mixed.sees("Ends now");
    mixed.window.press("\r");
    let begun = Instant::now();
    // The one with a tab runs on, and the person stays in its workspace.
    while helpers(&mixed) > 1 {
        assert!(
            begun.elapsed() < SOON,
            "{} helpers run on:\n{}",
            helpers(&mixed),
            mixed.shown()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    mixed.sees("got: tab");
    assert!(!mixed
        .spaces("here")
        .iter()
        .any(|(name, _)| name == "nearby"));
}
