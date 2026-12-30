//! What busy panes cost: the window, core with its holders, and the helper, added up.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`. `just bench-panes` runs it.
#![cfg(unix)]

use std::collections::{BTreeMap, HashMap};
use std::process::Command;
use std::time::Duration;

use serde_json::json;

#[path = "support/world.rs"]
mod world;
use world::{Window, World};

/// A long history first, then 40 lines with colors ten times a second, as from an agent that
/// streams its answer.
const BUSY: &str = r#"perl -e '$|=1; for(1..90000){print "line $_ of an old log that nobody reads but that stays in the history\n"} while(1){for(1..40){$n++; printf "\e[3%dm%06d\e[0m the quick brown fox jumps over the lazy dog\n", $n%8, $n} select(undef,undef,undef,0.1)}'"#;
/// How long the panes have for their history.
const WARM_UP: Duration = Duration::from_secs(25);
const MEASURED: Duration = Duration::from_secs(20);

struct Process {
    parent: u32,
    megabytes: f64,
    seconds: f64,
    command: String,
}

impl Process {
    fn part(&self) -> Option<&'static str> {
        let mut words = self.command.split_whitespace();
        let program = words.next()?.rsplit('/').next()?;
        match (program, words.next()) {
            ("apollo", Some("helper")) => Some("helper"),
            ("apollo", _) => Some("window"),
            ("apollo-core", _) => Some("core"),
            _ => None,
        }
    }
}

fn processes() -> HashMap<u32, Process> {
    let output = Command::new("ps")
        .args(["-axo", "pid=,ppid=,rss=,time=,command="])
        .output()
        .unwrap();
    let read = |line: &str| {
        let mut words = line.split_whitespace();
        let pid = words.next()?.parse().ok()?;
        let parent = words.next()?.parse().ok()?;
        let kilobytes: f64 = words.next()?.parse().ok()?;
        let seconds = words
            .next()?
            .split([':', '-'])
            .fold(0.0, |sum, part| sum * 60.0 + part.parse().unwrap_or(0.0));
        let command = words.collect::<Vec<_>>().join(" ");
        let process = Process {
            parent,
            megabytes: kilobytes / 1024.0,
            seconds,
            command,
        };
        Some((pid, process))
    };
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().filter_map(read).collect()
}

/// Whether one of `roots` started this process, or it is one.
fn belongs(all: &HashMap<u32, Process>, mut pid: u32, roots: &[u32]) -> bool {
    loop {
        if roots.contains(&pid) {
            return true;
        }
        match all.get(&pid) {
            Some(process) if process.parent > 1 => pid = process.parent,
            _ => return false,
        }
    }
}

#[test]
#[ignore = "measures for minutes: just bench-panes"]
fn what_busy_panes_cost() {
    for count in [1, 15] {
        let Some(world) = World::new("load") else {
            return;
        };
        let first = world.api("workspace.create", json!({"cwd": world.root}));
        let mut panes = vec![first["root_pane"]["pane_id"].clone()];
        let window = Window::sized(&world, &[], (160, 45));
        window.wait_for("$");
        while panes.len() < count {
            let tab = world.api("tab.create", json!({"focus": false}));
            panes.push(tab["root_pane"]["pane_id"].clone());
        }
        for pane in &panes {
            world.says(&["pane", "run", pane.as_str().unwrap(), BUSY]);
        }
        let list = world.core(&["server", "ls"]);
        let mut roots = vec![window.child.process_id().unwrap()];
        for session in list["sessions"].as_array().unwrap() {
            if session["session"] == world.session.as_str() {
                roots.extend(session["pid"].as_u64().map(|pid| pid as u32));
            }
        }

        std::thread::sleep(WARM_UP);
        let before = processes();
        std::thread::sleep(MEASURED);
        let after = processes();
        let mut parts = BTreeMap::<_, (f64, f64)>::new();
        for (pid, process) in &after {
            let Some(part) = process.part().filter(|_| belongs(&after, *pid, &roots)) else {
                continue;
            };
            let spent = process.seconds - before.get(pid).map_or(0.0, |before| before.seconds);
            for name in [part, "all"] {
                let sum = parts.entry(name).or_default();
                sum.0 += spent / MEASURED.as_secs_f64() * 100.0;
                sum.1 += process.megabytes;
            }
        }
        for (part, (percent, megabytes)) in parts {
            println!(
                "{count:2} panes, {part:6}: {percent:5.1} % of a processor, {megabytes:4.0} MB"
            );
        }
    }
}
