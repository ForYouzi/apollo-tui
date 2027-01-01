//! A trial: one tab with panes of two machines, each drawn by its own engine.
//! Needs `APOLLO_TEST_CORE`, see `support/computers.rs`.

#![cfg(unix)]

use std::time::{Duration, Instant};

use portable_pty::PtySize;
use serde_json::Value;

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
    far: String,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_else(|| panic!("{value}")).to_owned()
}

impl Mixed {
    fn new(name: &str, line: Option<Duration>) -> Option<Self> {
        let world = World::new(name)?;
        if let Some(delay) = line {
            world.counts_and_delays(delay);
        }
        world.add_machine();
        let office = ["--machine", "office"];
        let far = world.shell(&office, None, "faraway");
        let near = world.shell(&[], None, "nearby");
        let place = world.shell(&[], Some(&near), "hidden");
        world.opens("apollo-mixed", &format!("{place}=office={far}"));
        let window = world.window_of("apollo-mixed", &[]);
        let mixed = Self { world, window, size: (200, 30), old: 0, far };
        mixed.sees("nearby>");
        mixed.sees("faraway>");
        assert!(!mixed.shown().contains("hidden>"), "{}", mixed.shown());
        Some(mixed)
    }

    fn bytes(&self) -> usize {
        self.window.screen.lock().unwrap().len()
    }

    fn shown(&self) -> String {
        let drawn = self.window.screen.lock().unwrap()[self.old..].to_vec();
        terminal_screen::text(&drawn, self.size.0, self.size.1)
    }

    fn sees(&self, text: &str) -> Duration {
        let begun = Instant::now();
        while !self.shown().contains(text) {
            assert!(begun.elapsed() < SOON, "no {text:?} on:\n{}", self.shown());
            std::thread::sleep(Duration::from_millis(2));
        }
        begun.elapsed()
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
        self.window.press(&format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m"));
        // A click is for the pane that it is on. What follows belongs to the one that has the focus
        // in the answer of its engine.
        std::thread::sleep(Duration::from_millis(400));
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
        let size = PtySize { rows, cols, pixel_width: cols * 10, pixel_height: rows * 20 };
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
                let made = self.json(&[machine, &["workspace", "create", "--label", name]].concat());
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

    fn opens(&self, program: &str, shows: &str) {
        let apollo = self.path("here/bin/apollo");
        let text = format!(
            "#!/bin/sh\nexport APOLLO_TRY_FAR_PANE='{shows}' APOLLO_TRY_COUNT='{}'\nexec '{}' \"$@\"\n",
            self.path("").display(),
            apollo.display()
        );
        self.program(&format!("here/bin/{program}"), &text);
    }

    /// The line to the other machine takes time, and notes how much goes over it.
    fn counts_and_delays(&self, there_and_back: Duration) {
        let line = self.path("line.py");
        let counted = self.path("counted");
        std::fs::create_dir_all(&counted).unwrap();
        let program = LINE
            .replace("HALF", &(there_and_back.as_secs_f64() / 2.0).to_string())
            .replace("COUNTED", counted.to_str().unwrap());
        std::fs::write(&line, program).unwrap();
        let ssh = std::fs::read_to_string(self.path("here/bin/ssh")).unwrap();
        let ssh = ssh.replace(
            "/usr/bin/env -i ",
            &format!("/usr/bin/env python3 '{}' /usr/bin/env -i ", line.display()),
        );
        self.program("here/bin/ssh", &ssh);
    }

    /// Bytes to the other machine and from it until now.
    fn counted(&self) -> (u64, u64) {
        let mut sums = (0, 0);
        for file in std::fs::read_dir(self.path("counted")).unwrap().flatten() {
            let size = file.metadata().unwrap().len();
            match file.file_name().to_str().unwrap().split_once('-').unwrap().0 {
                "to" => sums.0 += size,
                _ => sums.1 += size,
            }
        }
        sums
    }
}

const LINE: &str = r#"
import os, queue, subprocess, sys, threading, time
child = subprocess.Popen(sys.argv[1:], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
def way(name, read, write):
    line = queue.Queue()
    count = open(f"COUNTED/{name}-{os.getpid()}", "ab", buffering=0)
    def late():
        while True:
            at, data = line.get()
            time.sleep(max(0, at - time.monotonic()))
            if not data:
                return os.close(write)
            try:
                os.write(write, data)
            except OSError:
                return
    thread = threading.Thread(target=late, daemon=True)
    thread.start()
    while True:
        data = os.read(read, 65536)
        line.put((time.monotonic() + HALF, data))
        count.write(data)
        if not data:
            return thread.join()
threading.Thread(target=way, args=("to", 0, child.stdin.fileno()), daemon=True).start()
way("from", child.stdout.fileno(), 1)
os._exit(child.wait())
"#;

#[test]
fn a_tab_has_panes_of_two_machines_and_keys_reach_the_right_one() {
    let Some(mut mixed) = Mixed::new("mix", None) else {
        return;
    };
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
    let shown = mixed.shown();
    assert!(!shown.contains("-hidden") && !shown.contains("hidden>"), "{shown}");

    // A paste in one piece, and the mouse of a program that wants it.
    mixed.goes_to("faraway>");
    mixed.window.press("\x1b[200~echo pas''ted\x1b[201~");
    mixed.says("", "pasted");
    mixed.says("clear; printf '\\033[?1000h\\033[?1006h'; cat -v", "");
    std::thread::sleep(Duration::from_millis(500));
    mixed.old = mixed.bytes().min(mixed.old);
    let (left, _) = mixed.at("│");
    let (x, y) = (left + 10, 5);
    mixed.window.press(&format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m"));
    // In the cells of the pane: 10 from its left edge, and the row on the screen.
    mixed.says("", "^[[<0;10;5M");
    eprintln!("{}", mixed.shown());
}

/// Draws its whole screen again for each size, with that and a frame of `#` at its edges.
const SIZES: &str = r##"
import os, signal, time
def draw(*_):
    cols, rows = os.get_terminal_size(0)
    edge = "#" * cols
    lines = [edge] + ["#" + " " * (cols - 2) + "#"] * (rows - 2) + [edge]
    lines[2] = "#" + f"{rows} {cols}".ljust(cols - 2) + "#"
    os.write(1, ("\x1b[?2026h\x1b[H" + "\r\n".join(lines) + "\x1b[?2026l").encode())
os.write(1, b"\x1b[?1049h\x1b[?25l")
signal.signal(signal.SIGWINCH, draw)
draw()
while True:
    time.sleep(1)
"##;

impl Mixed {
    fn draws_sizes(&mut self) {
        std::fs::write(self.world.path("there/h/sizes.py"), SIZES).unwrap();
        self.goes_to("faraway>");
        // Its own screen has no bar for scrolling, so one column more.
        self.says("stty -echo; python3 sizes.py", "#29 99 ");
    }

    /// Whether the last column of the window is the right edge of the picture from there, and the
    /// border is its left one.
    fn is_whole(&self, size: &str) -> bool {
        let shown = self.shown();
        let rows = shown.lines().take(usize::from(self.size.1) - 1);
        let whole = |line: &str| {
            line.split_once('│').is_some_and(|(_, far)| far.starts_with('#') && far.ends_with('#'))
                && line.chars().count() == usize::from(self.size.0)
        };
        shown.contains(&format!("#{size} ")) && rows.into_iter().all(whole)
    }

    fn whole_after(&self, size: &str) -> Duration {
        let begun = Instant::now();
        while !self.is_whole(size) {
            assert!(begun.elapsed() < SOON, "no whole {size:?} on:\n{}", self.shown());
            std::thread::sleep(Duration::from_millis(1));
        }
        begun.elapsed()
    }
}

#[test]
fn a_program_there_gets_the_size_of_its_place() {
    let line = std::env::var("TRY_LINE");
    let Some(mut mixed) = Mixed::new("siz", line.ok().map(|ms| Duration::from_millis(ms.parse().unwrap()))) else {
        return;
    };
    mixed.draws_sizes();
    for (cols, rows) in [(150, 24), (181, 33), (120, 20), (200, 30)] {
        let begun = Instant::now();
        mixed.resize(cols, rows);
        mixed.sees("nearby>");
        let near = begun.elapsed();
        mixed.whole_after(&format!("{} {}", rows - 1, cols / 2 - 1));
        eprintln!("{cols}x{rows}: near {near:?}, far {:?}", begun.elapsed());
        assert_eq!(mixed.far_size(), format!("{} {} null", rows - 1, cols / 2 - 1));
    }
    let (border, _) = mixed.at("│");
    mixed.window.press(&format!("\x1b[<0;{border};9M"));
    for x in (border - 40..border).rev().step_by(4) {
        mixed.window.press(&format!("\x1b[<32;{x};9M"));
        std::thread::sleep(Duration::from_millis(16));
    }
    let end = border - 40;
    mixed.window.press(&format!("\x1b[<32;{end};9M\x1b[<0;{end};9m"));
    eprintln!("the end of a drag: {:?}", mixed.whole_after("29 139"));
}

/// Another window shows the same program in its own tab there, in another size.
#[test]
fn two_windows_show_the_same_program_in_two_sizes() {
    let Some(mut mixed) = Mixed::new("two", None) else {
        return;
    };
    mixed.draws_sizes();
    mixed.world.select_machine();
    let mut whole = mixed.world.window(&[]);
    whole.sees("#29 200");
    std::thread::sleep(Duration::from_millis(500));
    eprintln!("it opened:\n{}", mixed.shown());
    mixed.window.press("x");
    eprintln!("used here first: {:?}", mixed.whole_after("29 99"));
    std::thread::sleep(Duration::from_millis(300));
    eprintln!("the other window then:\n{}", whole.shown());
    whole.press("x");
    let begun = Instant::now();
    wait("the size of the other window", || {
        (!mixed.far_size().starts_with("29 99 ")).then_some(())
    });
    eprintln!("used there: {} after {:?}", mixed.far_size(), begun.elapsed());
    std::thread::sleep(Duration::from_millis(300));
    // A person goes on in the mixed tab, in the far pane.
    mixed.window.press("x");
    eprintln!("used here: {:?}", mixed.whole_after("29 99"));
    // And in the pane beside it, which is another program.
    whole.press("x");
    wait("the size of the other window", || {
        (!mixed.far_size().starts_with("29 99 ")).then_some(())
    });
    mixed.goes_to("nearby>");
    mixed.says("echo typed-$here", "typed-nearby");
    std::thread::sleep(Duration::from_millis(500));
    eprintln!("used beside it: {}", mixed.far_size());
    let begun = Instant::now();
    drop(whole);
    mixed.whole_after("29 99");
    eprintln!("the other window closed: {:?}", begun.elapsed());
}

impl World {
    /// Lets the next window start with the saved machine in front.
    fn select_machine(&self) {
        let machines = self.json(&["machine", "list", "--json"]);
        let choice = serde_json::json!({"version": 1, "selected_profile": machines[0]["id"]});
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
        text.split_whitespace().map(|pid| pid.parse().unwrap()).collect()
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
    let Some(mut mixed) = Mixed::new("cut", None) else {
        return;
    };
    mixed.goes_to("faraway>");
    mixed.says("echo before-$here", "before-faraway");
    // Short: what is typed meanwhile waits.
    mixed.world.cuts_line(true);
    mixed.window.press("echo meanwhile-$here\r");
    std::thread::sleep(Duration::from_secs(3));
    assert!(!mixed.shown().contains("meanwhile-"), "{}", mixed.shown());
    mixed.goes_to("nearby>");
    mixed.says("echo alone-$here", "alone-nearby");
    assert!(mixed.shown().contains("before-faraway"));
    mixed.world.line_is_back();
    eprintln!("back after 3 s: {:?}", mixed.sees("meanwhile-faraway"));

    // Long: the process of that machine ends, and another one comes.
    mixed.world.cuts_line(true);
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(14) {
        let number = begun.elapsed().as_millis();
        mixed.says(&format!("echo {number}-$here"), &format!("{number}-nearby"));
        let shown = mixed.shown();
        assert!(shown.contains("meanwhile-faraway"), "{shown}");
        mixed.window.press("clear\r");
        std::thread::sleep(Duration::from_millis(500));
    }
    eprintln!("away for 14 s:\n{}", mixed.shown());
    mixed.goes_to("faraway>");
    mixed.window.press("echo lost-$here\r");
    std::thread::sleep(Duration::from_millis(500));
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
    eprintln!("back after 14 s: {:?}", begun.elapsed());
    eprintln!("{}", mixed.shown());
    assert!(!mixed.shown().contains("lost-"), "{}", mixed.shown());
    assert!(mixed.shown().contains("meanwhile-faraway"));
}

/// What goes over each line, in bytes: to the other machine and from it, from each engine to the
/// window, and from the window to the terminal.
#[derive(Clone, Copy)]
struct Sums([u64; 5]);

impl Mixed {
    fn sums(&self) -> Sums {
        let (to, from) = self.world.counted();
        let engine = |name: &str| {
            let sum = std::fs::read_to_string(self.world.path(&format!("sum-{name}"))).unwrap_or_default();
            sum.parse().unwrap_or(0)
        };
        Sums([to, from, engine("there"), engine("here"), self.bytes() as u64])
    }

    fn tells(&self, what: &str, before: Sums, per: u64) {
        let now = self.sums();
        let each: Vec<_> = now.0.iter().zip(before.0).map(|(now, before)| (now - before) / per).collect();
        eprintln!(
            "  {what}: to there {}, from there {}, its engine {}, engine here {}, terminal {}",
            each[0], each[1], each[2], each[3], each[4]
        );
    }

    /// Until the window wrote this, without a look at the whole screen, which takes time.
    fn writes(&self, text: &str, after: usize) -> Duration {
        let begun = Instant::now();
        loop {
            let all = self.window.screen.lock().unwrap();
            if all[after..].windows(text.len()).any(|part| part == text.as_bytes()) {
                return begun.elapsed();
            }
            drop(all);
            assert!(begun.elapsed() < SOON, "no {text:?} on:\n{}", self.shown());
            std::thread::sleep(Duration::from_micros(300));
        }
    }

    /// The left upper cells and the sizes of the pictures on the screen.
    fn pictures(&self) -> Vec<(i32, i32, u32, u32)> {
        let drawn = self.window.screen.lock().unwrap()[self.old..].to_vec();
        let mut screen = ghostty_vt::Terminal::new(self.size.0, self.size.1, 0).unwrap();
        screen.resize(self.size.0, self.size.1, 10, 20).unwrap();
        screen.enable_kitty_graphics().unwrap();
        screen.write(&drawn);
        let mut pictures: Vec<_> = screen
            .kitty_image_placements()
            .unwrap()
            .iter()
            .map(|one| {
                let at = &one.render;
                (at.viewport_col, at.viewport_row, at.grid_cols, at.grid_rows)
            })
            .collect();
        pictures.sort();
        pictures
    }

    fn measure(&mut self, what: &str) {
        eprintln!("{what}");
        self.goes_to("faraway>");
        self.window.press("clear\r");
        std::thread::sleep(Duration::from_secs(1));
        let before = self.sums();
        let mut times = Vec::new();
        for key in "QWYVNQWYVNQWYVNQWYVNQWYVNQWYVNQWYVNQWYVN".chars() {
            let after = self.bytes();
            self.window.press(&key.to_string());
            times.push(self.writes(&key.to_string(), after));
            std::thread::sleep(Duration::from_millis(60));
        }
        times.sort();
        eprintln!("  a key: middle {:?}, slowest {:?}", times[times.len() / 2], times[times.len() - 1]);
        self.tells("a key", before, times.len() as u64);

        let lines = "clear; for a in 0 1 2 3 4 5 6 7 8 9; do for b in 0 1 2 3 4 5 6 7 8 9; do \
            echo \"line $a$b of a text that goes up, with $b$a words in it\"; sleep 0.03; done; done";
        self.window.press("\x15");
        self.says(lines, "line 29 of");
        std::thread::sleep(Duration::from_millis(300));
        let before = self.sums();
        self.sees("line 89 of");
        self.tells("a line that scrolls", before, 60);
        self.sees("line 99 of");
        std::thread::sleep(Duration::from_millis(500));

        // 100 by 100 pixels without any order.
        let before = self.sums();
        let begun = Instant::now();
        self.window.press("clear; python3 image.py\r");
        while !self.pictures().iter().any(|one| one.0 > 100) {
            assert!(begun.elapsed() < SOON, "{:?}\n{}", self.pictures(), self.shown());
            std::thread::sleep(Duration::from_millis(20));
        }
        eprintln!("  an image: {:?}, at {:?}", begun.elapsed(), self.pictures());
        std::thread::sleep(Duration::from_millis(500));
        self.tells("an image of 30000 bytes", before, 1);
        let before = self.sums();
        self.window.press("for a in 1 2 3 4 5; do echo $a; sleep 0.1; done\r");
        std::thread::sleep(Duration::from_secs(1));
        self.tells("a line below it", before, 7);
        eprintln!("  then at {:?}", self.pictures());
    }
}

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

fn measured(name: &str, delay: u64) {
    let line = Duration::from_millis(delay);
    let Some(mut mixed) = Mixed::new(name, Some(line)) else {
        return;
    };
    for computer in ["here", "there"] {
        std::fs::write(mixed.world.path(computer).join("h/image.py"), IMAGE).unwrap();
    }
    mixed.resize(200, 30);
    mixed.sees("faraway>");
    mixed.measure(&format!("{delay} ms, in a tab here:"));
    // The same picture with the same number beside it.
    mixed.goes_to("nearby>");
    mixed.window.press("python3 image.py\r");
    wait("two pictures", || (mixed.pictures().len() == 2).then_some(()));
    eprintln!("  both: {:?}", mixed.pictures());

    // The same pane in its own tab there, beside another one, so that it has the same width.
    let Mixed { world, window, far, .. } = mixed;
    drop(window);
    let split = ["--machine", "office", "pane", "split", &far, "--direction", "left"];
    if !world.run(&split).status.success() {
        let made = world.json(&["--machine", "office", "pane", "split", &far, "--direction", "right"]);
        let beside = text(&made["result"]["pane"]["pane_id"]);
        world.says(&["--machine", "office", "pane", "swap", "--source-pane", &far, "--target-pane", &beside]);
        world.says(&["--machine", "office", "pane", "run", &beside, "PS1='other> '; clear"]);
    }
    world.opens("apollo-whole", "");
    world.select_machine();
    let window = world.window_of("apollo-whole", &[]);
    let mut whole = Mixed { world, window, size: (200, 30), old: 0, far: String::new() };
    whole.sees("faraway>");
    whole.resize(200, 30);
    whole.sees("faraway>");
    whole.measure(&format!("{delay} ms, in its own tab there:"));
}

#[test]
fn what_it_costs() {
    let delays = std::env::var("TRY_DELAYS").unwrap_or_else(|_| "0".into());
    for delay in delays.split(',').map(|delay| delay.parse().unwrap()) {
        measured(&format!("m{delay}"), delay);
    }
}

#[test]
fn the_wheel_and_a_selection_are_for_the_far_pane() {
    let Some(mut mixed) = Mixed::new("sel", None) else {
        return;
    };
    mixed.goes_to("faraway>");
    mixed.says("for n in 1 2 3 4 5 6 7 8 9; do for m in 0 1 2 3 4 5 6 7 8 9; do echo row-$n$m; done; done", "row-99");
    std::thread::sleep(Duration::from_millis(300));
    let (x, y) = (130, 10);
    for _ in 0..10 {
        mixed.window.press(&format!("\x1b[<64;{x};{y}M"));
        std::thread::sleep(Duration::from_millis(50));
    }
    mixed.sees("row-50");
    assert!(!mixed.shown().contains("row-99"), "{}", mixed.shown());
    eprintln!("{}", mixed.shown());
    let (x, y) = mixed.at("row-50");
    let after = mixed.bytes();
    mixed.window.press(&format!("\x1b[<0;{x};{y}M"));
    std::thread::sleep(Duration::from_millis(100));
    mixed.window.press(&format!("\x1b[<32;{};{y}M\x1b[<0;{};{y}m", x + 5, x + 5));
    // `row-50`, for the clipboard.
    eprintln!("copied after {:?}", mixed.writes("cm93LTUw", after));
    // A key goes to the end again.
    mixed.says("echo typed-$here", "typed-faraway");
}

#[test]
fn a_person_goes_to_the_other_machine_and_back() {
    let Some(mut mixed) = Mixed::new("go", None) else {
        return;
    };
    mixed.draws_sizes();
    for app in ["apollo", "apollo-dev"] {
        let config = mixed.world.path("here/c").join(app).join("config.toml");
        std::fs::write(config, "onboarding = false\n[ui]\nsidebar_start_collapsed = false\n").unwrap();
    }
    mixed.window = mixed.world.window_of("apollo-mixed", &[]);
    mixed.sees("nearby>");
    for round in 1..=3 {
        mixed.sees("│#29 79 ");
        eprintln!("{round}\n{}", mixed.shown());
        mixed.goes_to("faraway");
        mixed.sees("#29 160 ");
        mixed.sees("office");
        mixed.goes_to("nearby");
        mixed.sees("nearby>");
    }
}
