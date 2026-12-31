//! Other machines, with the real program on a real core at both ends and a fake `ssh` between.
//!
//! `APOLLO_TEST_CORE` is a folder with `apollo-core`. Every test has two computers of its own,
//! `here` and `there`, each with its folders.
#![cfg(unix)]

use std::io::{BufRead as _, BufReader, Write};
use std::os::unix::fs::{symlink, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/computers.rs"]
mod computers;
use computers::*;

#[test]
fn a_machine_runs_commands_on_its_own_core_and_keeps_its_address_after_a_wrong_edit() {
    let Some(world) = World::new("cmd") else {
        return;
    };
    world.add_machine();
    assert_eq!(world.panes("there").len(), 0, "adding opens nothing");
    let home = world.path("there/h").display().to_string();
    let office = ["--machine", "office"];
    let create = ["workspace", "create", "--label", "far", "--cwd", &home];
    let made = world.json(&[&office[..], &create[..]].concat());
    let pane = made["result"]["root_pane"]["pane_id"].as_str().unwrap();
    let file = world.path("there/h/made");
    let run = [
        "pane",
        "run",
        pane,
        "env >made.part; mv made.part made; exec cat",
    ];
    world.says(&[&office[..], &run[..]].concat());
    wait("a file of the program there", || {
        file.exists().then_some(())
    });
    let variables = std::fs::read_to_string(&file).unwrap();
    let ours: Vec<_> = variables
        .lines()
        .filter(|line| line.starts_with("APOLLO_") && !line.starts_with("APOLLO_TEST_"))
        .collect();
    assert_eq!(ours, Vec::<&str>::new(), "no program there may look for us");

    // Every command had an engine of its own; the program outlives them, on that core only.
    let listed = world.json(&[&office[..], &["workspace", "list"]].concat());
    assert_eq!(
        listed["result"]["workspaces"][0]["label"], "far",
        "{listed}"
    );
    assert_eq!(world.panes("there").len(), 1);
    assert_eq!(world.panes("here").len(), 0);

    let status = world.says(&["machine", "status", "office"]);
    assert!(status.contains("reachable"), "{status}");
    let there = world.json(&[&office[..], &["status", "server", "--json"]].concat());
    assert_eq!(there["session"], world.session, "{there}");

    let before = world.json(&["machine", "list", "--json"]);
    let refused = world.fails(&["machine", "edit", "office", "--target", "nowhere"]);
    assert!(refused.contains("machine was not changed"), "{refused}");
    assert_eq!(world.json(&["machine", "list", "--json"]), before);

    // A stop there ends what runs there, and neither that core nor anything here.
    world.says(&["workspace", "create"]);
    world.says(&[&office[..], &["server", "stop"]].concat());
    assert_eq!(running(&world.panes("there")), 0);
    assert!(world.runs("there"));
    assert_eq!(running(&world.panes("here")), 1);
}

#[test]
fn the_list_of_machines_is_that_of_core() {
    let Some(world) = World::new("list") else {
        return;
    };
    world.add_machine();
    let machine = |world: &World| world.json(&["machine", "list", "--json"])[0].clone();
    let id = machine(&world)["id"].as_str().unwrap().to_owned();
    let of_core = || {
        let output = world
            .command("here", "apollo-core")
            .args(["--json", "machine", "ls"])
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["machines"][0].clone()
    };
    assert_eq!(of_core()["name"], "office");
    world.says(&["machine", "rename", &id, "--label", "lab"]);
    assert_eq!(of_core()["name"], "lab");
    world.says(&["machine", "rename", "lab", "--label", "Build Box"]);
    assert_eq!(machine(&world)["label"], "build-box");
    assert_eq!(of_core()["name"], "build-box");

    for one in [&id, "build-box"] {
        world.says(&["machine", "disable", one]);
        assert_eq!(machine(&world)["enabled"], false);
        assert_eq!(of_core()["paused"], true);
        world.says(&["machine", "enable", one]);
        assert_eq!(machine(&world)["enabled"], true);
    }
    world.says(&["machine", "disable", "build-box"]);
    let refused = world.fails(&["--machine", "build-box", "workspace", "list"]);
    assert!(refused.contains("disabled"), "{refused}");
    world.says(&["machine", "enable", &id]);
    world.says(&["--machine", "build-box", "workspace", "list"]);

    let code = |args: &[&str]| world.run(&[&["machine"], args].concat()).status.code();
    for wrong in ["update", "remove", "enable", "disable"] {
        let refused = world.fails(&["machine", wrong, "office"]);
        assert!(refused.contains("unknown machine 'office'"), "{refused}");
        assert_eq!(code(&[wrong, "office"]), Some(1), "{wrong}");
        assert_eq!(code(&[wrong]), Some(2), "{wrong}");
    }
    assert_eq!(code(&["rename", "office", "--label", "x"]), Some(1));
    assert_eq!(code(&["rename", "build-box", "--label", "a/b"]), Some(2));
    world.says(&["machine", "remove", "build-box"]);
    assert_eq!(world.json(&["machine", "list", "--json"]), json!([]));
    assert_eq!(of_core(), Value::Null);
    world.add_machine();
    world.says(&["machine", "remove", &world.machine_id()]);
    assert_eq!(of_core(), Value::Null);
}

/// The commands of its tab bar run there too, on the line that it has anyway.
#[test]
fn a_window_and_the_helper_have_one_line_each_to_a_machine() {
    let Some(world) = World::new("lines") else {
        return;
    };
    let command = "(while :; do echo . >>~/runs; sleep 0.1; done) & echo status; wait";
    let settings = |command: &str| {
        format!(
            "[ui]\ntab_bar_right = [{{ type = \"command\", interval_seconds = 1, \
             timeout_seconds = 3600, command = \"{command}\" }}]\n"
        )
    };
    world.configure("here", &settings(command));
    world.add_machine();
    world.says(&["--machine", "office", "workspace", "create"]);
    let runs = || std::fs::read(world.path("there/h/runs")).map_or(0, |text| text.len());
    let mut window = world.remote_window(&[]);
    wait("the command runs there", || (runs() > 5).then_some(()));
    // By the process that works there, and its parent.
    let lines = || {
        let list = Command::new("ps")
            .args(["-axo", "pid=,ppid=,command="])
            .output()
            .unwrap();
        let list = String::from_utf8_lossy(&list.stdout).into_owned();
        let core = world.path("here/bin/apollo-core").display().to_string();
        let mut parents: Vec<String> = list
            .lines()
            .filter(|line| line.contains(&format!("{core} connect --on ")))
            .map(|line| line.split_whitespace().nth(1).unwrap().to_owned())
            .collect();
        parents.sort();
        parents
    };
    let both = wait("two lines", || {
        Some(lines()).filter(|lines| lines.len() >= 2)
    });
    assert_eq!(both.len(), 2, "{both:?}");
    assert_ne!(both[0], both[1], "one process has two");
    window.types_until("echo ty''ped", "typed", PATIENCE);

    // New settings end it there.
    world.configure("here", &settings("echo the new one"));
    world.says(&["--machine", "office", "server", "reload-config"]);
    window.sees("the new one");
    let last = runs();
    std::thread::sleep(Duration::from_secs(1));
    assert!(runs() <= last + 4, "it runs on: {last}, then {}", runs());
}

#[test]
fn core_is_updated_here_and_on_the_other_machine() {
    let Some(world) = World::new("fresh") else {
        return;
    };
    // The update replaces this file, so it is a copy.
    let there = world.path("there/bin/apollo-core");
    std::fs::remove_file(&there).unwrap();
    std::fs::copy(world.core.join("apollo-core"), &there).unwrap();
    world.add_machine();
    world.says(&["--machine", "office", "workspace", "create"]);
    let pane = world.panes("there")[0]["pid"].clone();
    let core = |world: &World| {
        let output = world
            .command("there", "apollo-core")
            .args(["--json", "server", "status"])
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["pid"].clone()
    };
    for one in ["office", &world.machine_id()] {
        let before = core(&world);
        world.says(&["machine", "update", one]);
        assert_ne!(core(&world), before, "its core was started again");
    }
    assert_eq!(
        world.panes("there")[0]["pid"],
        pane,
        "what runs there runs on"
    );

    world.says(&["machine", "disable", "office"]);
    world.program("here/bin/ssh", "#!/bin/sh\necho 'no route' >&2; exit 255\n");
    let failed = world.run(&["machine", "update", "office"]);
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");

    // Here core gets the newest release by itself. This one only says what it was asked.
    std::fs::remove_file(world.path("here/bin/apollo-core")).unwrap();
    let asked = world.path("here/asked");
    let core = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && echo apollo-core 1.0.0 && exit\necho \"$*\" >>'{}'\n",
        asked.display()
    );
    world.program("here/bin/apollo-core", &core);
    world.says(&["machine", "update", "local"]);
    assert_eq!(std::fs::read_to_string(&asked).unwrap(), "--json update\n");
    let failing = core.replace("echo \"$*\"", "echo 'no release' >&2; exit 3; echo");
    world.program("here/bin/apollo-core", &failing);
    let failed = world.run(&["machine", "update", "local"]);
    assert_eq!(failed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("no release"));
}

#[test]
fn a_host_without_core_or_that_does_not_answer_is_not_saved() {
    let Some(world) = World::new("lack") else {
        return;
    };
    std::fs::remove_file(world.path("there/bin/apollo-core")).unwrap();
    for args in [
        &["machine", "add", "box"][..],
        &["machine", "add", "nowhere"],
        &["--remote", "box"],
    ] {
        world.fails(args);
        assert_eq!(
            world.json(&["machine", "list", "--json"]),
            json!([]),
            "{args:?}"
        );
    }
}

/// The first picture of another machine takes longer.
#[test]
fn what_is_typed_while_a_remote_window_starts_is_not_lost() {
    let Some(world) = World::new("early") else {
        return;
    };
    for text in ["first", "second"] {
        let mut window = world.remote_window(&[]);
        wait("the question to its terminal", || {
            let shown = window.screen.lock().unwrap();
            shown
                .windows(3)
                .any(|bytes| bytes == b"\x1b[c")
                .then_some(())
        });
        let (one, two) = text.split_at(3);
        window.press(&format!("echo {one}''{two}\r"));
        window.sees(text);
    }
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
fn the_guided_setup_saves_and_installs_nothing_without_a_yes() {
    let Some(world) = World::new("guide") else {
        return;
    };
    let nothing = |world: &World| {
        assert_eq!(world.json(&["machine", "list", "--json"]), json!([]));
    };
    let mut cancelled = Guided::start(&world, &["machine", "add", "box"]);
    cancelled.step("ready");
    drop(cancelled.child.stdin.take());
    cancelled.child.wait().unwrap();
    nothing(&world);

    let core = world.path("there/bin/apollo-core");
    std::fs::rename(&core, world.path("there/away")).unwrap();
    let mut cancelled = Guided::start(&world, &["machine", "add", "box"]);
    let missing = cancelled.step("missing");
    let command = missing["command"].as_str().unwrap();
    assert!(
        command.starts_with("apollo-core machine add --install"),
        "{missing}"
    );
    drop(cancelled.child.stdin.take());
    cancelled.child.wait().unwrap();
    assert!(!world.path("there/h/.local/bin/apollo-core").exists());
    nothing(&world);

    std::fs::rename(world.path("there/away"), core).unwrap();
    let add = ["machine", "add", "box", "--label", "My Office"];
    let mut setup = Guided::start(&world, &add);
    setup.step("ready");
    setup.answer("save");
    assert_eq!(setup.step("saved")["label"], "my-office");
    assert_eq!(
        world.json(&["machine", "list", "--json"])[0]["label"],
        "my-office"
    );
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
    let mut window = world.remote_window(&["--remote-keybindings", "server"]);
    window.see("$");
    window.press("\x07c");
    let tabs = |count: usize| {
        wait("the new tab", || {
            (world.panes("there").len() == count).then_some(())
        });
    };
    tabs(2);

    // Everybody reads the settings again, and the keys of there stay.
    world.add_machine();
    let mut window = world.remote_window(&["--remote-keybindings", "server"]);
    window.see(" #1 ");
    world.says(&["--machine", "office", "server", "reload-config"]);
    std::thread::sleep(Duration::from_millis(500));
    window.press("\x07c");
    tabs(3);
}

impl World {
    fn configure(&self, computer: &str, text: &str) {
        for folder in ["apollo", "apollo-dev"] {
            let folder = self.path(computer).join("c").join(folder);
            let text = format!("onboarding = false\n{text}");
            std::fs::write(folder.join("config.toml"), text).unwrap();
        }
    }

    /// Runs a line in a pane there, and gives what is in the file `made` after it.
    fn makes(&self, pane: &str, line: &str) -> String {
        let made = self.path("there/h/made");
        let _ = std::fs::remove_file(&made);
        let line = format!("{{ {line}; }} >~/part; mv ~/part ~/made");
        self.says(&["--machine", "office", "pane", "run", pane, &line]);
        wait("what the line made", || made.exists().then_some(()));
        std::fs::read_to_string(made).unwrap().trim().to_owned()
    }
}

fn pane_of(made: &Value) -> &str {
    made["result"]["root_pane"]["pane_id"].as_str().unwrap()
}

#[test]
fn shells_and_folders_there_come_from_the_settings_there() {
    let Some(world) = World::new("set") else {
        return;
    };
    let folder = world.path("there/h/work");
    std::fs::create_dir(&folder).unwrap();
    world.configure("here", "[terminal]\ndefault_shell = \"/nowhere/fish\"\n");
    world.add_machine();
    let office = ["--machine", "office"];
    let create = ["workspace", "create"];
    let made = world.json(&[&office[..], &create[..]].concat());
    assert_ne!(
        world.makes(pane_of(&made), "echo $0"),
        "",
        "its login shell"
    );

    let settings = format!(
        "[terminal]\ndefault_shell = \"/bin/bash\"\nnew_cwd = \"{}\"\n",
        folder.display()
    );
    world.configure("there", &settings);
    let made = world.json(&[&office[..], &create[..]].concat());
    let shell = world.makes(pane_of(&made), "echo $BASH; pwd");
    assert!(shell.starts_with("/bin/bash\n"), "{shell}");
    assert!(shell.ends_with("/work"), "{shell}");
}

#[test]
fn settings_there_that_nobody_can_read_are_told_once() {
    let Some(world) = World::new("deny") else {
        return;
    };
    for folder in ["apollo", "apollo-dev"] {
        let config = world.path("there/c").join(folder).join("config.toml");
        std::fs::set_permissions(config, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    let window = world.remote_window(&[]);
    window.sees("the settings there can't be read");
    let told = || -> Vec<String> {
        let logs = ["apollo", "apollo-dev"].map(|app| {
            let log = world.path("here/s").join(app).join("apollo.log");
            std::fs::read_to_string(log).unwrap_or_default()
        });
        let all = logs.concat();
        let lines = all.lines().filter(|line| {
            line.contains("error tui") && line.contains("cannot read the settings of a machine")
        });
        lines.map(str::to_owned).collect()
    };
    assert_eq!(told().len(), 1, "{:?}", told());
}

#[test]
fn a_new_tab_beside_a_folder_that_is_gone_starts_at_home() {
    let Some(world) = World::new("gone") else {
        return;
    };
    world.add_machine();
    let folder = world.path("there/h/old");
    std::fs::create_dir(&folder).unwrap();
    let office = ["--machine", "office"];
    let at = folder.to_str().unwrap();
    let made = world.json(&[&office[..], &["workspace", "create", "--cwd", at]].concat());
    // Its shell stays in the folder that is no more.
    assert!(world.makes(pane_of(&made), "pwd").ends_with("/old"));
    std::fs::remove_dir(&folder).unwrap();
    let made = world.json(&[&office[..], &["tab", "create"]].concat());
    assert!(world.makes(pane_of(&made), "pwd").ends_with("/h"));

    let asked = [&office[..], &["tab", "create", "--cwd", at]].concat();
    assert!(!world.run(&asked).status.success(), "somebody asked for it");
}

#[test]
fn a_machine_is_known_by_all_its_addresses_and_its_default_session() {
    let Some(world) = World::new("addr") else {
        return;
    };
    world.says(&["machine", "add", "box", "--label", "office"]);
    world.configure("here", "[ui]\nsidebar_start_collapsed = false\n");
    let id = world.machine_id();
    let create = [
        "--machine",
        "office",
        "workspace",
        "create",
        "--label",
        "faraway",
    ];
    world.says(&create);
    for remote in [
        &["--remote", "box"][..],
        &["--remote", "box", "--session", "default"],
        // The same machine by another address, which nobody saved.
        &["--remote", "crate"],
    ] {
        let window = world.window(remote);
        window.sees("faraway");
    }
    let again = world.fails(&["machine", "add", "crate", "--label", "second"]);
    assert!(again.contains("'office'"), "{again}");
    assert!(!again.contains("core.json"), "{again}");

    world.says(&["machine", "edit", "office", "--target", "crate"]);
    let list = world.json(&["machine", "list", "--json"]);
    assert_eq!(list[0]["target"], "crate", "{list}");
    assert_eq!(list[0]["id"], id.as_str());
    assert_eq!(list.as_array().unwrap().len(), 1);
}

#[test]
fn a_machine_that_did_not_get_its_new_address_stays_as_it_was() {
    let Some(world) = World::new("keep") else {
        return;
    };
    world.add_machine();
    let list = |world: &World| {
        let list = world.json(&["machine", "list", "--json"]);
        let list = list.as_array().unwrap().iter();
        let mut list: Vec<_> = list
            .map(|one| format!("{} {}", one["label"], one["target"]).replace('"', ""))
            .collect();
        list.sort();
        list
    };
    // Another machine with a session of its own has the name already.
    let other = ["machine", "add", "box", "--label", "second"];
    world.says(&[&other[..], &["--remote-session", "acr-other"]].concat());
    world.add_third();
    let before = ["office box", "second box"];
    assert_eq!(list(&world), before);
    let edit = ["machine", "edit", "office", "--target", "crate"];
    let refused = world.fails(&[&edit[..], &["--label", "second"]].concat());
    assert!(refused.contains("already called 'second'"), "{refused}");
    assert_eq!(list(&world), before);

    // A person who changes their mind on the way keeps the old one too.
    let quick = world.slow_ssh();
    let mut cancelled = Guided::start(&world, &edit);
    cancelled.step("signing_in");
    drop(cancelled.child.stdin.take());
    cancelled.child.wait().unwrap();
    assert_eq!(list(&world), before);
    world.program("here/bin/ssh-third", &quick);

    world.says(&[&edit[..], &["--label", "third"]].concat());
    assert_eq!(list(&world), ["second box", "third crate"]);
}

impl World {
    /// From now on `ssh` reaches only these addresses.
    fn reaches(&self, hosts: &[&str]) {
        let ssh = std::fs::read_to_string(self.path("here/bin/ssh")).unwrap();
        let (before, rest) = ssh.split_once("[ \"$host\"").unwrap();
        let (_, after) = rest.split_once('\n').unwrap();
        let hosts: String = hosts
            .iter()
            .map(|host| format!("[ \"$host\" = {host} ] || "))
            .collect();
        let refused =
            "{ echo \"ssh: connect to host $host port 22: Connection refused\" >&2; exit 255; }";
        self.program(
            "here/bin/ssh",
            &format!("{before}[ \"$host\" = none ] || {hosts}{refused}\n{after}"),
        );
    }

    /// The only saved machine: how a person sees it, and whether it is the same one.
    fn office(&self) -> Value {
        let list = self.json(&["machine", "list", "--json"]);
        assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
        list[0].clone()
    }
}

#[test]
fn a_machine_whose_new_address_does_not_work_stays_as_it_was() {
    let Some(world) = World::new("same") else {
        return;
    };
    world.add_machine();
    world.says(&["machine", "disable", "office"]);
    let before = world.office();
    assert_eq!(before["enabled"], false);
    // The old address does not answer any more, and the new one is the same machine.
    world.reaches(&["crate"]);
    let edit = ["machine", "edit", "office", "--target", "crate"];

    let mut refused = Guided::start(
        &world,
        &["machine", "edit", "office", "--target", "nowhere"],
    );
    refused.step("failed");
    refused.child.wait().unwrap();
    assert_eq!(world.office(), before, "no login");
    let said = world.fails(&["machine", "edit", "office", "--target", "nowhere"]);
    assert!(said.contains("was not changed"), "{said}");
    assert_eq!(world.office(), before, "no login in a terminal");

    let quick = world.slow_ssh();
    for end in ["cancelled", "killed", "core gone"] {
        let mut setup = Guided::start(&world, &edit);
        setup.step("signing_in");
        match end {
            "cancelled" => drop(setup.child.stdin.take()),
            "killed" => setup.end(&world),
            _ => world.kill_core_here(),
        }
        setup.child.wait().unwrap();
        assert_eq!(world.office(), before, "{end}");
    }

    world.program("here/bin/ssh", &quick);
    let mut saved = Guided::start(&world, &edit);
    saved.step("saved");
    let after = world.office();
    assert_eq!(
        (&after["id"], &after["label"]),
        (&before["id"], &before["label"])
    );
    assert_eq!(after["target"], "crate");
}

impl Guided {
    /// Ends it and what it started, as a person who ends all of Apollo.
    fn end(&mut self, world: &World) {
        let core = world.path("here/bin/apollo-core").display().to_string();
        let mut all = vec![self.child.id() as i32];
        all.extend(pids(&format!("{core} --json machine add")));
        for pid in all {
            // SAFETY: programs of this test: the folder of its world is in their command line.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

impl World {
    fn kill_core_here(&self) {
        // SAFETY: the core that this test started.
        unsafe { libc::kill(self.core_pid("here"), libc::SIGKILL) };
    }

    /// Every login takes a while from now on. Gives what `ssh` was before.
    fn slow_ssh(&self) -> String {
        let third = self.path("here/bin/ssh-third");
        let program = if third.exists() {
            "here/bin/ssh-third"
        } else {
            "here/bin/ssh"
        };
        let quick = std::fs::read_to_string(self.path(program)).unwrap();
        let slow = quick.replacen("printf ", "sleep 0.3\nprintf ", 1);
        assert_ne!(quick, slow);
        self.program(program, &slow);
        quick
    }
}

#[test]
fn a_machine_is_always_there_while_its_address_changes() {
    let Some(world) = World::new("gap") else {
        return;
    };
    world.add_machine();
    let before = world.office();
    world.slow_ssh();
    // Something ends at any moment of the change: it is the old one or the new one.
    let mut seen = std::collections::BTreeSet::new();
    for round in 0..16 {
        let old = world.office()["target"].as_str().unwrap().to_owned();
        let new = if old == "box" { "crate" } else { "box" };
        let mut setup = Guided::start(&world, &["machine", "edit", "office", "--target", new]);
        setup.step("signing_in");
        std::thread::sleep(Duration::from_millis(200 * (round / 2)));
        if round % 2 == 0 {
            setup.end(&world);
        } else {
            world.kill_core_here();
        }
        setup.child.wait().unwrap();
        let now = world.office();
        for same in ["id", "label", "session"] {
            assert_eq!(now[same], before[same], "round {round}: {now}");
        }
        let target = now["target"].as_str().unwrap();
        assert!(
            [old.as_str(), new].contains(&target),
            "round {round}: {now}"
        );
        seen.insert(target == new);
    }
    assert_eq!(seen.len(), 2, "it ended before the change and after it");
}

#[test]
fn a_machine_needs_a_name() {
    let Some(world) = World::new("noname") else {
        return;
    };
    world.add_machine();
    let before = world.office();
    for target in [&["--target", "crate"][..], &[]] {
        for label in ["", "  "] {
            let edit = [&["machine", "edit", "office", "--label", label], target].concat();
            let output = world.run(&edit);
            let said = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(2), "{said}");
            assert!(said.contains("cannot be empty"), "{said}");
        }
    }
    assert_eq!(world.office(), before);
}

#[test]
fn a_command_finds_its_machine_in_the_session_that_apollo_session_names() {
    let Some(world) = World::new("name") else {
        return;
    };
    world.add_machine();
    world.add_third();
    // Another session here has the same name for another computer.
    let in_other = |args: &[&str]| {
        let mut command = world.command("here", "apollo");
        command
            .env_remove("APC_SESSION")
            .env("APOLLO_SESSION", "acr-other");
        let output = command.args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    let session = ["--remote-session", &world.session];
    in_other(
        &[
            &["machine", "add", "crate", "--label", "office"],
            &session[..],
        ]
        .concat(),
    );
    let create = ["workspace", "create", "--label", "far"];
    in_other(&[&["--machine", "office"], &create[..]].concat());
    assert_eq!(world.panes("third").len(), 1);
    assert_eq!(world.panes("there").len(), 0);
}

#[test]
fn nothing_for_another_machine_happens_here_when_the_line_to_it_is_gone() {
    let Some(world) = World::new("fall") else {
        return;
    };
    world.add_machine();
    // Core here has the machine, and nobody gets a line to it.
    let core = world.path("here/bin/apollo-core");
    let real = world.core.join("apollo-core");
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *' --on '*) echo 'no line' >&2; exit 1 ;; esac\n\
         exec '{}' \"$@\"\n",
        real.display()
    );
    std::fs::remove_file(&core).unwrap();
    world.program("here/bin/apollo-core", &script);
    let plugin = world.path("here/h/plugin");
    std::fs::create_dir_all(&plugin).unwrap();
    let manifest = "id = \"example.near\"\nname = \"near\"\nversion = \"0.1.0\"\n\
                    min_apollo_version = \"0.2.0\"\n";
    std::fs::write(plugin.join("apollo-plugin.toml"), manifest).unwrap();
    for args in [
        &["plugin", "config-dir", "example.far"][..],
        &["plugin", "link", plugin.to_str().unwrap()],
        &["plugin", "install", "example/far", "--yes"],
        &["plugin", "uninstall", "example.far"],
        &["plugin", "list"],
        &["workspace", "list"],
    ] {
        let said = world.fails(&[&["--machine", "office"], args].concat());
        assert!(said.contains("no line"), "{args:?}: {said}");
    }
    for app in ["apollo", "apollo-dev"] {
        assert!(!world.path("here/c").join(app).join("plugins").exists());
    }
}

/// The session of the saved machine.
fn session_of(world: &World) -> String {
    let list = world.json(&["machine", "list", "--json"]);
    list[0]["session"].as_str().unwrap_or("default").to_owned()
}

#[test]
fn a_person_chooses_a_session_when_more_than_one_runs_there() {
    let Some(world) = World::new("many") else {
        return;
    };
    let runs = |session: &str| {
        let made = world
            .command("there", "apollo-core")
            .args(["run", "--bg", "sleep", "300"])
            .env("APC_SESSION", session)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    };
    let added = |keys: Option<&str>| {
        let mut window = world.window(&["machine", "add", "box"]);
        if let Some(keys) = keys {
            window.see("Enter confirm");
            window.press(keys);
        }
        window.see("It is ready");
        let session = session_of(&world);
        world.says(&["machine", "remove", &world.machine_id()]);
        session
    };
    assert_eq!(added(None), "default");
    runs("work");
    assert_eq!(added(None), "work", "the only one with a program");
    runs("home");
    let first = added(Some("\r"));
    let second = added(Some("\x1b[B\r"));
    let mut both = [first, second];
    both.sort();
    assert_eq!(both, ["home", "work"]);

    let mut window = world.window(&["machine", "add", "box"]);
    window.see("Enter confirm");
    window.press("\x1b");
    window.see("no session was chosen");
    assert_eq!(world.json(&["machine", "list", "--json"]), json!([]));
}

#[test]
fn a_window_signs_in_again_when_the_login_is_over() {
    let Some(world) = World::new("sign") else {
        return;
    };
    drop({
        let window = world.remote_window(&[]);
        window.see("$");
        window
    });
    std::fs::write(world.path("locked"), "").unwrap();
    signal(&world.bridges(), libc::SIGKILL);
    let window = world.remote_window(&[]);
    window.see("$");
    assert!(!world.path("locked").exists(), "a person was asked");
}

#[test]
fn a_worktree_that_git_forgot_there_is_removed_there() {
    let Some(world) = World::new("tree") else {
        return;
    };
    world.add_machine();
    let repository = world.path("there/h/repo");
    let git = |arguments: &[&str]| {
        let done = Command::new("git")
            .env_clear()
            .envs(world.environment("there"))
            .args(["-c", "user.name=a", "-c", "user.email=a@example.invalid"])
            .args(["-C", repository.to_str().unwrap()])
            .args(arguments)
            .output()
            .unwrap();
        assert!(done.status.success(), "{arguments:?}: {done:?}");
    };
    std::fs::create_dir(&repository).unwrap();
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    let office = ["--machine", "office"];
    let at = repository.to_str().unwrap();
    world.says(&[&office[..], &["workspace", "create", "--cwd", at]].concat());
    let checkout = world.path("there/h/side");
    let create = [
        "worktree", "create", "--cwd", at, "--branch", "side", "--path",
    ];
    let made = world.json(&[&office[..], &create, &[checkout.to_str().unwrap()]].concat());
    let workspace = made["result"]["workspace"]["workspace_id"]
        .as_str()
        .unwrap();
    std::fs::remove_dir_all(repository.join(".git/worktrees/side")).unwrap();
    assert!(checkout.join(".git").exists());
    let remove = ["worktree", "remove", "--workspace", workspace, "--force"];
    world.says(&[&office[..], &remove].concat());
    assert!(!checkout.exists());
}

#[test]
fn a_window_shows_a_machine_and_comes_back_after_a_lost_connection() {
    let Some(world) = World::new("back") else {
        return;
    };
    world.is_called_far_host();
    world.add_machine();
    let create = ["--machine", "office", "workspace", "create", "--label"];
    world.says(&[&create[..], &["faraway"]].concat());
    world.select_machine();
    let window = world.window(&[]);
    window.see("office");
    // The pill at the tabs has the name of the machine that the panes run on.
    window.see("far-host");
    window.see("faraway");

    // The list follows what others do.
    world.says(&["machine", "rename", &world.machine_id(), "--label", "lab"]);
    window.see("lab");
    let create = ["--machine", "lab", "workspace", "create", "--label"];

    let lost = world.signal_bridges(libc::SIGKILL);
    wait("another connection", || {
        let now = world.bridges();
        (!now.is_empty() && now.iter().all(|pid| !lost.contains(pid))).then_some(())
    });
    world.says(&[&create[..], &["afterwards"]].concat());
    window.see("afterwards");
}

/// Whether the helper for the machine runs here.
fn has_helper(world: &World) -> bool {
    let output = world
        .command("here", "apollo-core")
        .args(["--json", "ls"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).contains(r#""name":"tui-helper-"#)
}

#[test]
fn a_helper_here_stays_with_a_machine_until_that_is_off_or_somebody_stops_apollo_there() {
    let Some(world) = World::new("help") else {
        return;
    };
    world.add_machine();
    let office = ["--machine", "office"];
    let made = world.json(&[&office[..], &["workspace", "create", "--label", "far"]].concat());
    let pane = made["result"]["root_pane"]["pane_id"].as_str().unwrap();
    let helps = |yes: bool| wait("the helper", || (has_helper(&world) == yes).then_some(()));
    let with_a_window = |tab: &str| {
        let window = world.remote_window(&[]);
        window.see(tab);
        helps(true);
    };
    with_a_window(" #1 ");
    // Nobody looks, and still the pane of a program that ends is closed.
    world.says(
        &[
            &office[..],
            &["pane", "split", pane, "--direction", "right"],
        ]
        .concat(),
    );
    world.says(&[&office[..], &["pane", "run", pane, "exit"]].concat());
    wait("one pane there", || {
        let left = world.panes("there").len() == 1;
        left.then_some(())
    });

    let id = world.machine_id();
    world.says(&["machine", "disable", &id]);
    helps(false);
    world.says(&["machine", "enable", &id]);
    with_a_window(" #2 ");
    world.says(&[&office[..], &["server", "stop"]].concat());
    helps(false);
    assert!(world.runs("there"));
}

#[test]
fn a_helper_that_is_still_on_its_way_ends_when_somebody_stops_apollo_there() {
    let Some(world) = World::new("late") else {
        return;
    };
    world.add_machine();
    let office = ["--machine", "office"];
    world.json(&[&office[..], &["workspace", "create"]].concat());
    world.says(&["machine", "disable", &world.machine_id()]);
    let helps = |yes: bool| wait("the helper", || (has_helper(&world) == yes).then_some(()));
    helps(false);
    world.says(&["machine", "enable", &world.machine_id()]);
    // The helper gets its line to the other computer when this test says so.
    let (held, go) = (world.path("held"), world.path("go"));
    let core = world.path("here/bin/apollo-core");
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *' --on '*) case $(ps -o args= -p $PPID) in *--now*)\n\
         : >'{}'; while [ ! -e '{}' ]; do sleep 0.05; done ;; esac ;; esac\nexec '{}' \"$@\"\n",
        held.display(),
        go.display(),
        world.core.join("apollo-core").display()
    );
    std::fs::remove_file(&core).unwrap();
    world.program("here/bin/apollo-core", &script);
    let window = world.remote_window(&[]);
    wait("the helper asks for its line", || {
        held.exists().then_some(())
    });
    drop(window);
    world.says(&[&office[..], &["server", "stop"]].concat());
    std::fs::write(go, "").unwrap();
    helps(false);
}

#[test]
fn files_dropped_on_a_window_reach_the_program_there_whole() {
    let Some(world) = World::new("img") else {
        return;
    };
    // The most that a file can have.
    let whole: Vec<u8> = (0..16 * 1024 * 1024_u32).map(|n| (n / 7) as u8).collect();
    let larger = [&whole[..], b"x"].concat();
    let folder = world.path("here/h");
    std::fs::write(folder.join("same.txt"), "here and there").unwrap();
    std::fs::write(folder.join(".secret"), "a key").unwrap();
    // Both computers have one disk here. A file that only this one has is a link to what only the
    // processes of the window have open.
    // The other computer has its own open files with small numbers.
    let mut opens = "#!/bin/bash\n".to_owned();
    let only_here = [
        ("larger.zip", &larger[..]),
        ("whole.zip", &whole),
        ("the plan.txt", b"a plan"),
    ];
    for (number, (name, bytes)) in (201..).zip(only_here) {
        let bytes_of = world.path(&format!("here/{number}"));
        std::fs::write(&bytes_of, bytes).unwrap();
        symlink(format!("/dev/fd/{number}"), folder.join(name)).unwrap();
        opens += &format!("exec {number}<'{}'\n", bytes_of.display());
    }
    opens += "exec apollo \"$@\"\n";
    world.program("here/bin/with-files", &opens);
    // So the core of each computer runs before.
    world.add_machine();
    world.says(&["--machine", "office", "workspace", "list"]);
    let folder = folder.display();

    let mut window = world.window_of(
        "with-files",
        &["--remote", "box", "--session", &world.session],
    );
    window.see("$");
    window.press("cp ");
    // What is typed at once comes behind the paths, and one of the files is too large.
    window.press(&format!(
        "\x1b[200~{folder}/larger.zip {folder}/whole.zip {folder}/the\\ plan.txt\x1b[201~"
    ));
    window.press(" . && touch copied\r");
    window.see("copied whole.zip and 1 more to");
    window.see("larger.zip was not copied");
    let there = world.path("there/h");
    wait("the files there", || {
        there.join("copied").exists().then_some(())
    });
    assert!(
        std::fs::read(there.join("whole.zip")).unwrap() == whole,
        "not the same bytes"
    );
    let plan = std::fs::read_to_string(there.join("the_plan.txt")).unwrap();
    assert_eq!(plan, "a plan");

    // A path that is there too stays as it was pasted, and so does one with a hidden part.
    for path in [format!("{folder}/same.txt"), format!("{folder}/.secret")] {
        window.press("echo is:");
        window.press(&format!("\x1b[200~{path}\x1b[201~"));
        window.press("\r");
        window.see(&format!("\nis:{path}"));
    }

    // The copies go with the terminal.
    let copies = world
        .path("there/s/apollo-core")
        .join(&world.session)
        .join("files");
    let left = || std::fs::read_dir(&copies).map_or(0, Iterator::count);
    assert_eq!(left(), 1, "one terminal has copies in {copies:?}");
    let list = world.json(&["--machine", "office", "pane", "list"]);
    let pane = list["result"]["panes"][0]["pane_id"].as_str().unwrap();
    world.says(&["--machine", "office", "pane", "close", pane]);
    wait("no copy there", || (left() == 0).then_some(()));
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

    let mut window = world.remote_window(&[]);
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
    let window = world.remote_window(&[]);
    has("second-key");
    window.see("ssh-add");
    assert_eq!(world.panes("there").len(), 1, "the program ran on");
}

impl World {
    /// Lets the next window start with the saved machine in front, and with all machines in view.
    fn select_machine(&self) {
        let choice = json!({"version": 1, "selected_profile": self.machine_id()});
        for app in ["apollo", "apollo-dev"] {
            std::fs::write(
                self.path("here/c").join(app).join("config.toml"),
                "onboarding = false\n[ui]\nsidebar_start_collapsed = false\n",
            )
            .unwrap();
            let folder = self.path("here/s").join(app).join("client");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("endpoint-selection.json"), choice.to_string()).unwrap();
        }
    }

    /// Both computers are this one, so core there needs another name to tell them apart.
    fn is_called_far_host(&self) {
        let core = |args: &[&str]| {
            let output = self
                .command("there", "apollo-core")
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
        };
        core(&["server", "start"]);
        core(&["server", "stop"]);
        let file = self
            .path("there/s/apollo-core")
            .join(&self.session)
            .join("core.json");
        let mut known: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        known["name"] = json!("far-host");
        std::fs::write(&file, known.to_string()).unwrap();
    }

    fn machine_id(&self) -> String {
        let machines = self.json(&["machine", "list", "--json"]);
        machines[0]["id"].as_str().unwrap().to_owned()
    }

    /// The other end of every connection to the other machine. The rest ends with it.
    fn bridges(&self) -> Vec<i32> {
        let end = self.path("there/bin/apollo-core").display().to_string();
        pids(&format!("{end} connect"))
    }

    fn signal_bridges(&self, with: i32) -> Vec<i32> {
        let bridges = self.bridges();
        signal(&bridges, with);
        bridges
    }

    fn core_pid(&self, computer: &str) -> i32 {
        let output = self
            .command(computer, "apollo-core")
            .args(["--json", "server", "ls"])
            .output()
            .unwrap();
        let list: Value = serde_json::from_slice(&output.stdout).unwrap();
        list["sessions"][0]["pid"].as_i64().unwrap() as i32
    }

    /// Makes a workspace whose shell has its name as the prompt.
    fn workspace(&self, more: &[&str], label: &str) {
        let made = self.json(&[more, &["workspace", "create", "--label", label]].concat());
        let pane = made["result"]["root_pane"]["pane_id"].as_str().unwrap();
        let prompt = format!("PS1='{label}> '; clear");
        self.says(&[more, &["pane", "run", pane, &prompt]].concat());
    }
}

/// The programs of this test whose command line has `text`.
fn pids(text: &str) -> Vec<i32> {
    let output = Command::new("pgrep").args(["-f", text]).output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    text.split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect()
}

fn signal(pids: &[i32], with: i32) {
    assert!(!pids.is_empty());
    for pid in pids {
        // SAFETY: a program of this test.
        unsafe { libc::kill(*pid, with) };
    }
}

const SOON: Duration = Duration::from_secs(5);

#[test]
fn a_person_types_on_in_the_same_shell_after_the_connection_came_back() {
    let Some(world) = World::new("typ") else {
        return;
    };
    world.add_machine();
    world.workspace(&["--machine", "office"], "faraway");
    world.select_machine();
    let mut window = world.window(&[]);
    window.sees("faraway");
    window.goes_to("faraway", PATIENCE);
    window.types_until("kept=alive; echo now-$kept", "now-alive", PATIENCE);
    let shells = world.panes("there");
    for cycle in 1..=3 {
        let lost = world.signal_bridges(libc::SIGKILL);
        wait("another connection", || {
            let now = world.bridges();
            (!now.is_empty() && now.iter().all(|pid| !lost.contains(pid))).then_some(())
        });
        window.types_until(
            &format!("echo {cycle}-$kept"),
            &format!("{cycle}-alive"),
            PATIENCE,
        );
    }
    let addresses = |panes: &[Value]| -> Vec<Value> {
        let addresses = panes.iter().map(|pane| pane["address"].clone());
        addresses.collect()
    };
    assert_eq!(addresses(&world.panes("there")), addresses(&shells));
    assert!(world.panes("here").len() <= 1, "nothing was typed here");
}

/// A person types on without a pause while the connection of `window` breaks and comes back.
fn every_line_typed_arrives_once(world: &World, mut window: Window, breaks: fn(&World)) {
    window.types_until("echo rea''dy", "ready", PATIENCE);
    let file = world.path("there/h/typed");
    window.press(&format!("cat >'{}'\r", file.display()));
    wait("cat there", || file.exists().then_some(()));
    let panes = world.panes("there").len();

    let line = |number: usize| format!("line {number} of forty");
    std::thread::scope(|scope| {
        for number in 1..=40 {
            window.press(&format!("{}\r", line(number)));
            if number == 15 {
                scope.spawn(|| breaks(world));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });

    let expected: Vec<_> = (1..=40).map(line).collect();
    let typed = || std::fs::read_to_string(&file).unwrap();
    let end = Instant::now() + PATIENCE;
    while !typed().ends_with("line 40 of forty\n") {
        let gone = window.child.try_wait().unwrap();
        let what = format!("{gone:?} {:?}\n{}", typed(), window.shown());
        assert!(gone.is_none() && Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(100));
    }
    let typed = typed();
    assert_eq!(typed.lines().collect::<Vec<_>>(), expected);
    assert!(
        window.child.try_wait().unwrap().is_none(),
        "the window stays"
    );
    assert_eq!(world.panes("there").len(), panes, "{}", window.shown());
}

fn core_there_restarts(world: &World) {
    let before = world.core_pid("there");
    let output = world
        .command("there", "apollo-core")
        .args(["--json", "server", "restart"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_ne!(world.core_pid("there"), before);
}

fn the_line_is_cut(world: &World) {
    world.signal_bridges(libc::SIGKILL);
}

/// A window with a saved machine in front.
fn on_a_saved_machine(world: &World) -> Window {
    world.add_machine();
    world.workspace(&["--machine", "office"], "faraway");
    world.select_machine();
    let mut window = world.window(&[]);
    window.sees("faraway");
    window.goes_to("faraway", PATIENCE);
    window
}

#[test]
fn typing_goes_on_while_core_on_a_saved_machine_restarts() {
    if let Some(world) = World::new("trs") {
        let window = on_a_saved_machine(&world);
        every_line_typed_arrives_once(&world, window, core_there_restarts);
    }
}

#[test]
fn typing_goes_on_while_the_line_to_a_saved_machine_is_cut() {
    if let Some(world) = World::new("tcs") {
        let window = on_a_saved_machine(&world);
        every_line_typed_arrives_once(&world, window, the_line_is_cut);
    }
}

#[test]
fn typing_goes_on_in_a_remote_window_while_core_there_restarts() {
    if let Some(world) = World::new("trr") {
        let window = world.remote_window(&[]);
        every_line_typed_arrives_once(&world, window, core_there_restarts);
    }
}

#[test]
fn typing_goes_on_in_a_remote_window_while_the_line_is_cut() {
    if let Some(world) = World::new("tcr") {
        let window = world.remote_window(&[]);
        every_line_typed_arrives_once(&world, window, the_line_is_cut);
    }
}

/// The line hangs, a person types a command, and the machine is away for longer than typing waits.
#[test]
fn a_command_that_core_never_confirmed_does_not_run_much_later() {
    let Some(world) = World::new("late") else {
        return;
    };
    let mut window = world.remote_window(&[]);
    window.types_until("kept=alive; echo now-$kept", "now-alive", PATIENCE);
    let made = world.path("there/h/made");
    world.signal_bridges(libc::SIGSTOP);
    window.press(&format!("touch '{}'\r", made.display()));
    std::thread::sleep(Duration::from_millis(500));

    let ssh = std::fs::read_to_string(world.path("here/bin/ssh")).unwrap();
    world.program("here/bin/ssh", "#!/bin/sh\nexit 255\n");
    world.signal_bridges(libc::SIGKILL);
    std::thread::sleep(Duration::from_secs(11));
    assert!(!made.exists(), "it never went there");
    world.program("here/bin/ssh", &ssh);
    window.types_until("echo back-$kept", "back-alive", PATIENCE);
    assert!(!made.exists(), "{}", window.shown());
}

/// It waits for a dropped file first, and then for the line.
#[test]
fn a_command_behind_a_file_does_not_run_much_later_either() {
    let Some(world) = World::new("both") else {
        return;
    };
    let file = world.path("here/h/plan.txt");
    std::fs::write(&file, "a plan").unwrap();
    let mut window = world.remote_window(&[]);
    window.types_until("kept=alive; echo now-$kept", "now-alive", PATIENCE);
    let made = world.path("there/h/made");
    world.signal_bridges(libc::SIGSTOP);
    window.press(&format!("\x1b[200~{}\x1b[201~", file.display()));
    window.press(&format!("\rtouch '{}'\r", made.display()));
    std::thread::sleep(Duration::from_secs(7));

    let ssh = std::fs::read_to_string(world.path("here/bin/ssh")).unwrap();
    world.program("here/bin/ssh", "#!/bin/sh\nexit 255\n");
    world.signal_bridges(libc::SIGKILL);
    std::thread::sleep(Duration::from_secs(5));
    assert!(!made.exists(), "it never went there");
    world.program("here/bin/ssh", &ssh);
    window.types_until("echo back-$kept", "back-alive", PATIENCE);
    assert!(!made.exists(), "{}", window.shown());
}

#[test]
fn a_remote_window_waits_for_a_machine_that_is_away_for_long() {
    let Some(world) = World::new("awy") else {
        return;
    };
    let mut window = world.remote_window(&[]);
    window.types_until("kept=alive; echo now-$kept", "now-alive", PATIENCE);

    let ssh = std::fs::read_to_string(world.path("here/bin/ssh")).unwrap();
    let away = "ssh: connect to host box port 22: Connection refused";
    world.program(
        "here/bin/ssh",
        &format!("#!/bin/sh\necho '{away}' >&2\nexit 255\n"),
    );
    world.signal_bridges(libc::SIGKILL);
    let back = Instant::now() + Duration::from_secs(15);
    window.sees_within("reconnecting", Duration::from_secs(14));
    while Instant::now() < back {
        let ended = window.child.try_wait().unwrap();
        assert!(ended.is_none(), "{ended:?}:\n{}", window.shown());
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        window.shown().contains("reconnecting"),
        "{}",
        window.shown()
    );

    world.program("here/bin/ssh", &ssh);
    window.types_until("echo back-$kept", "back-alive", PATIENCE);
    wait("the end of the message", || {
        (!window.shown().contains("reconnecting")).then_some(())
    });
}

/// Stops the session here, as a person does in another terminal. Nobody may start it again.
fn core_here_stays_stopped(world: &World) {
    let output = world.run(&["server", "stop"]);
    assert!(output.status.success(), "{output:?}");
    wait("the end of core here", || {
        (!world.runs("here")).then_some(())
    });
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        assert!(!world.runs("here"), "somebody started core here again");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_remote_window_outlives_the_session_here_and_does_not_start_it_again() {
    let Some(world) = World::new("srr") else {
        return;
    };
    let mut window = world.remote_window(&[]);
    window.types_until("echo rea''dy", "ready", PATIENCE);
    // Its line needs no core here until it is lost.
    core_here_stays_stopped(&world);
    window.types_until("echo go''es-on", "goes-on", PATIENCE);
    signal(&world.bridges(), libc::SIGKILL);
    wait("the end of the window", || window.child.try_wait().unwrap());
    assert!(!world.runs("here"), "somebody started core here again");
    assert_eq!(world.panes("there").len(), 1, "the program there goes on");
}

#[test]
fn a_window_on_a_saved_machine_does_not_start_a_stopped_core_here_again() {
    let Some(world) = World::new("srs") else {
        return;
    };
    let _window = on_the_other_machine(&world);
    core_here_stays_stopped(&world);
}

impl Window {
    /// Clicks on a workspace of [`World::workspace`] until it is in front.
    fn goes_to(&mut self, label: &str, patience: Duration) {
        let end = Instant::now() + patience;
        let prompt = format!("{label}> ");
        while !self.shown().contains(&prompt) {
            assert!(Instant::now() < end, "not in {label}:\n{}", self.shown());
            self.click(label);
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

/// A window with a workspace of each machine, in which a person types on the other one.
fn on_the_other_machine(world: &World) -> Window {
    world.add_machine();
    world.workspace(&["--machine", "office"], "faraway");
    world.workspace(&[], "nearby");
    world.select_machine();
    let mut window = world.window(&[]);
    window.sees("faraway");
    window.sees("nearby");
    window.goes_to("faraway", PATIENCE);
    window.types_until("kept=alive; echo now-$kept", "now-alive", PATIENCE);
    window
}

/// Looks like Claude Code in the list of processes, and notes how it was started.
fn agent(world: &World) -> String {
    // By its path: the shell of a pane can have a real Node before it in `PATH`.
    let node = world.path("there/bin/node");
    let script = "echo \"$*\" >>\"$HOME/starts\"\nwhile :; do sleep 1; done\n";
    format!("#!{}\n{script}", node.display())
}

impl World {
    /// Asks the core there as a plain client, again while one that just ended or starts says nothing.
    fn core_there(&self, method: &str, params: Value) -> Value {
        wait("core there answers", || {
            self.ask_core_there(method, &params)
        })
    }

    fn ask_core_there(&self, method: &str, params: &Value) -> Option<Value> {
        let mut client = self.command("there", "apollo-core");
        client
            .arg("connect")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut client = client.spawn().unwrap();
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        // It can have ended before it reads the call.
        let _ = writeln!(client.stdin.as_mut().unwrap(), "{call}");
        let mut answer = String::new();
        BufReader::new(client.stdout.take().unwrap())
            .read_line(&mut answer)
            .unwrap();
        drop(client.stdin.take());
        client.wait().unwrap();
        if answer.is_empty() {
            return None;
        }
        Some(serde_json::from_str::<Value>(&answer).unwrap()["result"].take())
    }

    /// Core there and its holders end at once, as when the power goes.
    fn crash_there(&self) {
        let status = self.core_there("server.status", json!({}));
        let pid = |of: &Value| of["pid"].as_i64().unwrap() as i32;
        let holders = status["holders"].as_array().unwrap().iter().map(pid);
        for pid in std::iter::once(pid(&status)).chain(holders) {
            // SAFETY: core and its holders on the other computer of this test.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

/// The agent runs there, core there ends as when the power goes, and the window is open here.
#[test]
fn an_agent_on_another_machine_comes_back_with_its_conversation_and_its_options() {
    const ID: &str = "98eb3f24-ff28-46d9-b8ef-923a94959ad1";
    const OTHER: &str = "11eb3f24-ff28-46d9-b8ef-923a94959ad1";
    let Some(world) = World::new("agt") else {
        return;
    };
    symlink("/bin/bash", world.path("there/bin/node")).unwrap();
    world.program("there/bin/claude", &agent(&world));
    let window = on_the_other_machine(&world);
    let office = |args: &[&str]| world.run(&[&["--machine", "office"], args].concat());
    let starts = || -> Vec<String> {
        let text = std::fs::read_to_string(world.path("there/h/starts")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    };
    let bin = world.path("there/bin").display().to_string();
    let agents = [
        ("w1:p1", "--permission-mode plan --verbose", ID),
        ("w1:p2", "--model opus", OTHER),
    ];
    assert!(office(&["pane", "split", "w1:p1", "--direction", "right"])
        .status
        .success());
    for (pane, options, id) in agents {
        let line = format!("PATH='{bin}':$PATH claude {options}");
        assert!(office(&["pane", "run", pane, &line]).status.success());
        wait("the agent is known there", || {
            office(&["agent", "get", pane])
                .status
                .success()
                .then_some(())
        });
        let session = [
            "pane",
            "report-agent-session",
            pane,
            "--source",
            "apollo:claude",
        ];
        let session = [
            &session[..],
            &["--agent", "claude", "--agent-session-id", id],
        ]
        .concat();
        let output = office(&session);
        assert!(output.status.success(), "{output:?}");
    }
    assert_eq!(starts().len(), 2);
    // Its terminal says it, for the hooks there.
    let terminals = || world.core_there("terminal.list", json!({}))["terminals"].take();
    let argv = ["claude", "--model", "opus", "--resume", "{conversation}"];
    wait("the terminals there say how both start again", || {
        let terminals = terminals();
        let labels = terminals.as_array().unwrap().iter();
        let labels = labels.filter_map(|terminal| terminal["labels"]["apollo.resume"].as_str());
        let labels: Vec<Value> = labels
            .map(|label| serde_json::from_str(label).unwrap())
            .collect();
        let is_there = labels.iter().any(|label| label["argv"] == json!(argv));
        (labels.len() == 2 && is_there).then_some(())
    });
    // The window tells core there right after that.
    std::thread::sleep(Duration::from_secs(2));

    world.crash_there();
    wait("both agents run again", || {
        (starts().len() >= 4).then_some(())
    });
    let mut again = starts()[2..].to_vec();
    again.sort();
    let expected = [
        format!("--model opus --resume {OTHER}"),
        format!("--permission-mode plan --verbose --resume {ID}"),
    ];
    assert_eq!(again, expected, "{}", window.shown());
}

/// The settings there change while the window and the helper run, and the ones here say the
/// opposite.
#[test]
fn whether_agents_there_come_back_is_up_to_the_settings_there() {
    let setting = |returns: bool| format!("[session]\nresume_agents_on_restore = {returns}\n");
    for (name, returns) in [("aoff", false), ("aon", true)] {
        let Some(world) = World::new(name) else {
            return;
        };
        world.program("there/bin/claude", &agent(&world));
        symlink("/bin/bash", world.path("there/bin/node")).unwrap();
        for computer in ["here", "there"] {
            world.configure(computer, &setting(!returns));
        }
        let window = on_the_other_machine(&world);
        let office = |args: &[&str]| world.run(&[&["--machine", "office"], args].concat());
        let bin = world.path("there/bin").display().to_string();
        let line = format!("PATH='{bin}':$PATH claude --verbose");
        assert!(office(&["pane", "run", "w1:p1", &line]).status.success());
        wait("the agent is known there", || {
            let known = office(&["agent", "get", "w1:p1"]).status.success();
            known.then_some(())
        });
        let report = ["pane", "report-agent-session", "w1:p1", "--agent", "claude"];
        let session = ["--source", "apollo:claude", "--agent-session-id", "mine"];
        let output = office(&[&report[..], &session].concat());
        assert!(output.status.success(), "{output:?}");

        world.configure("there", &setting(returns));
        assert!(office(&["server", "reload-config"]).status.success());
        std::thread::sleep(Duration::from_secs(5));
        world.crash_there();
        wait("its terminal runs again", || {
            let list = world.core_there("terminal.list", json!({}));
            let mut all = list["terminals"].as_array()?.iter();
            let own = all.find(|one| one["labels"]["apollo.pane"].is_string())?;
            own["pid"].is_u64().then_some(())
        });
        std::thread::sleep(Duration::from_secs(3));
        let starts = std::fs::read_to_string(world.path("there/h/starts")).unwrap();
        let expected = match returns {
            true => vec!["--verbose", "--verbose --resume mine"],
            false => vec!["--verbose"],
        };
        assert_eq!(
            starts.lines().collect::<Vec<_>>(),
            expected,
            "{}",
            window.shown()
        );
    }
}

#[test]
fn a_person_names_an_agent_on_the_other_machine() {
    let Some(world) = World::new("nam") else {
        return;
    };
    let mut window = on_the_other_machine(&world);
    let agent = "#!/bin/sh\nprintf '\\033]7501;state=idle:app=claude-code\\007here I am\\n'\ncat\n";
    world.program("there/bin/claude", agent);
    window.types_until("claude", "here I am", PATIENCE);
    let agents = || {
        let list = world.json(&["--machine", "office", "agent", "list"]);
        list["result"]["agents"].as_array().unwrap().clone()
    };
    wait("the agent", || (agents().len() == 1).then_some(()));
    window.press("\x11a");
    window.sees("Empty name clears the label");
    window.press("\x03night shift\r");
    wait("its name", || {
        (agents()[0]["name"] == "night shift").then_some(())
    });
}

#[test]
fn a_path_printed_on_the_other_machine_opens_there() {
    let Some(world) = World::new("pth") else {
        return;
    };
    let mut window = on_the_other_machine(&world);
    std::fs::create_dir(world.path("there/h/proj")).unwrap();
    std::fs::write(world.path("there/h/proj/plan.txt"), "a plan").unwrap();
    window.types_until("cd; echo proj/pl'an.txt'", "proj/plan.txt", PATIENCE);
    let folder = || {
        let list = world.json(&["--machine", "office", "pane", "list"]);
        let panes = list["result"]["panes"].as_array().unwrap().clone();
        let mut folders = panes.iter().filter_map(|pane| pane["cwd"].as_str());
        folders
            .any(|cwd| cwd.ends_with("there/h/proj"))
            .then_some(())
    };
    assert!(folder().is_none());
    let screen = window.shown();
    let (row, column) = screen
        .lines()
        .enumerate()
        .find_map(|(row, line)| {
            let at = line.find("proj/plan.txt")?;
            Some((row + 1, line[..at].chars().count() + 3))
        })
        .unwrap();
    let click = |end: char| format!("\x1b[<16;{column};{row}{end}");
    window.press(&(click('M') + &click('m')));
    wait("a tab in that folder", folder);
}

#[test]
fn a_person_stays_on_the_other_machine_while_the_core_here_goes_and_returns() {
    let Some(world) = World::new("loc") else {
        return;
    };
    let mut window = on_the_other_machine(&world);

    // SAFETY: the core that this test started.
    unsafe { libc::kill(world.core_pid("here"), libc::SIGKILL) };
    window.types_until("echo while-$kept", "while-alive", SOON);
    world.workspace(&[], "returned");
    window.sees("returned");
    window.types_until("echo then-$kept", "then-alive", SOON);
}

/// The window here ends its own part of a session that somebody stops, and goes on without it.
#[test]
fn a_person_stays_on_the_other_machine_when_the_session_here_is_stopped() {
    let Some(world) = World::new("stp") else {
        return;
    };
    let mut window = on_the_other_machine(&world);
    let stopped = world.run(&["server", "stop"]);
    assert!(stopped.status.success(), "{stopped:?}");
    window.sees("reconnecting");
    window.types_until("echo stopped-$kept", "stopped-alive", SOON);
    assert!(window.child.try_wait().unwrap().is_none());
}

#[test]
fn a_session_that_was_stopped_here_comes_back_in_a_window_on_another_machine() {
    let Some(world) = World::new("cmb") else {
        return;
    };
    let mut window = on_the_other_machine(&world);
    let stopped = world.run(&["server", "stop"]);
    assert!(stopped.status.success(), "{stopped:?}");
    window.sees("reconnecting");
    world.workspace(&[], "returned");
    window.sees("returned");
    window.types_until("echo then-$kept", "then-alive", SOON);
}

#[test]
fn a_machine_that_hangs_does_not_hold_up_this_one() {
    struct GoOn(Vec<i32>);
    impl Drop for GoOn {
        fn drop(&mut self) {
            for pid in &self.0 {
                // SAFETY: a program of this test.
                unsafe { libc::kill(*pid, libc::SIGCONT) };
            }
        }
    }

    let Some(world) = World::new("hang") else {
        return;
    };
    let mut window = on_the_other_machine(&world);

    // Only the connection hangs: another one works, and the machine was never away.
    let stopped = GoOn(world.signal_bridges(libc::SIGSTOP));
    window.goes_to("nearby", SOON);
    window.types_until("echo he''llo", "hello", SOON);
    window.goes_to("faraway", SOON);
    window.types_until("echo again-$kept", "again-alive", PATIENCE);
    drop(stopped);

    // Nothing gets through any more, and nothing says so.
    let ssh = std::fs::read_to_string(world.path("here/bin/ssh")).unwrap();
    world.program("here/bin/ssh", "#!/bin/sh\nwhile :; do sleep 1; done\n");
    let line = world.path("here/bin/ssh").display().to_string();
    let mut all = pids(&line);
    signal(&all, libc::SIGSTOP);
    all.extend(world.signal_bridges(libc::SIGSTOP));
    let stopped = GoOn(all);
    window.goes_to("nearby", SOON);
    window.sees_within("reconnecting", Duration::from_secs(40));
    window.types_until("echo still-he''llo", "still-hello", SOON);

    // It answers again: the shell there is the same.
    world.program("here/bin/ssh", &ssh);
    drop(stopped);
    let end = Instant::now() + PATIENCE;
    while window.shown().contains("reconnecting") {
        assert!(Instant::now() < end, "{}", window.shown());
        std::thread::sleep(Duration::from_millis(100));
    }
    window.goes_to("faraway", PATIENCE);
    window.types_until("echo back-$kept", "back-alive", PATIENCE);
}

#[test]
fn a_machine_that_never_answers_does_not_hold_up_a_new_window() {
    let Some(world) = World::new("mute") else {
        return;
    };
    world.add_machine();
    world.workspace(&[], "nearby");
    world.select_machine();
    // Says nothing and does not end by itself.
    world.program("here/bin/ssh", "#!/bin/sh\nexec sleep 300\n");
    let line = world.path("here/bin/ssh").display().to_string();
    signal(&pids(&line), libc::SIGKILL);
    let mut window = world.window(&[]);
    window.sees_within("nearby", Duration::from_secs(10));
    window.goes_to("nearby", SOON);
    window.types_until("echo he''llo", "hello", SOON);
}

/// One agent on the other machine, whose conversation and options core there knows.
struct Faraway {
    world: World,
    pane: String,
}

impl Faraway {
    const ID: &str = "98eb3f24-ff28-46d9-b8ef-923a94959ad1";

    fn new(name: &str) -> Option<Self> {
        let world = World::new(name)?;
        symlink("/bin/bash", world.path("there/bin/node")).unwrap();
        world.program("there/bin/claude", &agent(&world));
        world.add_machine();
        world.workspace(&["--machine", "office"], "faraway");
        world.select_machine();
        let far = Self {
            world,
            pane: "w1:p1".to_owned(),
        };
        let bin = far.world.path("there/bin").display().to_string();
        let line = format!("PATH='{bin}':$PATH claude --verbose");
        assert!(far
            .office(&["pane", "run", &far.pane, &line])
            .status
            .success());
        far.hook_tells();
        wait("core there knows how it starts again", || {
            far.labels()["apollo.resume"].is_string().then_some(())
        });
        std::thread::sleep(Duration::from_secs(2));
        Some(far)
    }

    fn office(&self, args: &[&str]) -> Output {
        self.world.run(&[&["--machine", "office"], args].concat())
    }

    fn hook_tells(&self) {
        wait("the agent is known there", || {
            let known = self.office(&["agent", "get", &self.pane]).status.success();
            known.then_some(())
        });
        let session = [
            &["pane", "report-agent-session", &self.pane][..],
            &["--source", "apollo:claude", "--agent", "claude"],
            &["--agent-session-id", Self::ID],
        ];
        let output = self.office(&session.concat());
        assert!(output.status.success(), "{output:?}");
    }

    /// Asks core there as a plain client of it.
    fn there(&self, method: &str, params: Value) -> Value {
        let mut client = self
            .world
            .command("there", "apollo-core")
            .arg("connect")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(client.stdin.as_mut().unwrap(), "{call}").unwrap();
        let mut answer = String::new();
        let mut lines = BufReader::new(client.stdout.take().unwrap());
        lines.read_line(&mut answer).unwrap();
        drop(client.stdin.take());
        client.wait().unwrap();
        serde_json::from_str::<Value>(&answer).unwrap()["result"].take()
    }

    fn labels(&self) -> Value {
        let known = self.there("terminal.list", json!({}))["terminals"].take();
        let mut known = known.as_array().unwrap().iter();
        let pane = known.find(|one| one["labels"]["apollo.pane"].is_string());
        pane.unwrap()["labels"].clone()
    }

    fn starts(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.world.path("there/h/starts")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// The power goes there.
    fn crash(&self) {
        let status = self.there("server.status", json!({}));
        let pid = |of: &Value| of["pid"].as_i64().unwrap() as i32;
        let holders = status["holders"].as_array().unwrap().iter().map(pid);
        let all: Vec<_> = std::iter::once(pid(&status)).chain(holders).collect();
        signal(&all, libc::SIGKILL);
    }
}

impl Faraway {
    /// Loses the agent once for each of `hooks`, which says whether its hook tells the
    /// conversation again after that. It has to go on every time, and once.
    fn goes_on_after_losses(&self, hooks: &[bool]) {
        let windows = [(); 2].map(|()| self.world.window(&[]));
        windows.iter().for_each(|window| window.sees("faraway"));
        let mut expected = vec!["--verbose".to_owned()];
        for hook_tells in hooks {
            self.crash();
            expected.push(format!("--verbose --resume {}", Self::ID));
            let end = Instant::now() + Duration::from_secs(20);
            while self.starts().len() < expected.len() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(100));
            }
            if *hook_tells {
                self.hook_tells();
            }
            // Core forgets a command that is lost again sooner than after ten seconds.
            std::thread::sleep(Duration::from_secs(12));
            assert_eq!(self.starts(), expected, "{:#}", self.labels());
        }
    }
}

/// The line to the other machine drops, and an agent there asks meanwhile.
#[test]
fn an_agent_there_that_asked_while_the_line_was_down_is_told_once_by_one_window() {
    let Some(far) = Faraway::new("tol") else {
        return;
    };
    let world = &far.world;
    world.workspace(&["--machine", "office"], "elsewhere");
    world.configure(
        "here",
        "[ui]\nsidebar_start_collapsed = false\n[ui.toast]\ndelivery = \"system\"\ndelay_seconds = 0\n",
    );
    let told = || {
        let mut asked = own_folders::asked_of_the_desktop();
        asked.retain(|line| {
            line.starts_with("terminal-notifier") || line.starts_with("notify-send")
        });
        asked
    };
    let terminals = far.there("terminal.list", json!({}))["terminals"].take();
    let mut terminals = terminals.as_array().unwrap().iter();
    let agent = terminals.find(|one| one["labels"]["apollo.pane"] == "w1:p1");
    let agent = agent.unwrap()["address"].clone();
    let is = |state: &str| {
        let report = json!({"terminal": agent, "state": state, "source": "test"});
        assert!(!far.there("terminal.report", report).is_null());
    };
    let mut window = world.window(&[]);
    window.sees("elsewhere");
    window.goes_to("elsewhere", PATIENCE);
    is("working");
    std::thread::sleep(Duration::from_secs(3));

    let ssh = std::fs::read_to_string(world.path("here/bin/ssh")).unwrap();
    for another in [true, false] {
        let before = told().len();
        world.program("here/bin/ssh", "#!/bin/sh\nexit 255\n");
        world.signal_bridges(libc::SIGKILL);
        is("blocked");
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(told().len(), before);
        world.program("here/bin/ssh", &ssh);
        wait("the line is back", || {
            (!world.bridges().is_empty()).then_some(())
        });
        let name = "apollo.window.another";
        let version = far.there("doc.get", json!({"name": name}))["version"].take();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.unwrap().as_millis() as u64;
        let value = json!({"focused": true, "used_ms": now, "expires_ms": now + 60_000});
        let value = if another { value } else { Value::Null };
        let write = json!({"name": name, "version": version, "value": value, "ephemeral": true});
        assert!(!far.there("doc.set", write).is_null());
        std::thread::sleep(Duration::from_secs(6));
        let expected = before + usize::from(!another);
        assert_eq!(told().len(), expected, "{:#?}\n{}", told(), window.shown());
        is("working");
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The window connects to the other machine and starts with this one in front.
#[test]
fn an_agent_that_is_done_on_another_machine_stays_so_when_a_window_opens() {
    let Some(far) = Faraway::new("unr") else {
        return;
    };
    let world = &far.world;
    world.workspace(&[], "nearby");
    let agent = || {
        let terminals = far.there("terminal.list", json!({}))["terminals"].take();
        let mut terminals = terminals.as_array().unwrap().iter();
        let agent = terminals.find(|one| one["labels"]["apollo.pane"] == "w1:p1");
        agent.unwrap().clone()
    };
    let mut before = world.window(&[]);
    before.sees("claude --verbose");
    std::thread::sleep(Duration::from_secs(1));
    before.goes_to("nearby", PATIENCE);
    std::thread::sleep(Duration::from_secs(2));
    for state in ["working", "idle"] {
        let terminal = agent()["address"].take();
        let report = json!({"terminal": terminal, "state": state, "source": "test"});
        assert!(!far.there("terminal.report", report).is_null());
        std::thread::sleep(Duration::from_secs(1));
    }
    before.sees("Done");
    drop(before);
    let is_done = || {
        let output = far.office(&["agent", "get", "w1:p1"]);
        let agent: Value = serde_json::from_slice(&output.stdout).unwrap();
        agent["result"]["agent"]["agent_status"] == "done"
    };
    assert!(is_done(), "{}", agent()["labels"]);

    let window = world.window(&[]);
    window.sees("nearby> ");
    window.sees("~ #1");
    std::thread::sleep(Duration::from_secs(3));
    assert!(is_done(), "{}\\n{}", agent()["labels"], window.shown());
    assert!(window.shown().contains("Done"), "{}", window.shown());
}

/// The window has the other machine open too, but shows this one. Nobody looks at the tab there.
#[test]
fn an_agent_on_a_machine_that_is_not_in_front_is_done_and_rings() {
    let Some(far) = Faraway::new("beh") else {
        return;
    };
    let world = &far.world;
    world.workspace(&[], "nearby");
    world.configure(
        "here",
        "[ui]\nsidebar_start_collapsed = false\n[ui.toast]\ndelivery = \"system\"\ndelay_seconds = 0\n",
    );
    let rang = || {
        let mut asked = own_folders::asked_of_the_desktop();
        asked.retain(|line| {
            line.starts_with("terminal-notifier") || line.starts_with("notify-send")
        });
        asked.len()
    };
    let agent = || {
        let terminals = far.there("terminal.list", json!({}))["terminals"].take();
        let mut terminals = terminals.as_array().unwrap().iter();
        let agent = terminals.find(|one| one["labels"]["apollo.pane"] == "w1:p1");
        agent.unwrap().clone()
    };
    let is = |state: &str| {
        let terminal = agent()["address"].take();
        let report = json!({"terminal": terminal, "state": state, "source": "test"});
        assert!(!far.there("terminal.report", report).is_null());
    };
    let mut window = world.window(&[]);
    // It starts with the other machine in front.
    window.sees("claude --verbose");
    std::thread::sleep(Duration::from_secs(1));
    window.goes_to("nearby", PATIENCE);
    std::thread::sleep(Duration::from_secs(2));
    assert!(window.shown().contains("nearby> "), "{}", window.shown());
    is("working");
    window.sees("Working");
    let before = rang();
    is("idle");
    window.sees("Done");
    wait("the notification", || (rang() > before).then_some(()));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(rang(), before + 1);
    assert!(window.shown().contains("Done"), "{}", window.shown());

    // Another window has that machine in front. What rings there rings in it.
    world.select_machine();
    let other = world.window(&[]);
    other.sees("nearby");
    std::thread::sleep(Duration::from_secs(2));
    window.types_until("echo us''ed", "used", SOON);
    std::thread::sleep(Duration::from_secs(2));
    let rings = |window: &Window| {
        let screen = window.screen.lock().unwrap();
        // The end of a title is the same byte.
        let (mut rings, mut in_title) = (0, false);
        for (at, byte) in screen.iter().enumerate() {
            match byte {
                b']' if at > 0 && screen[at - 1] == 0x1b => in_title = true,
                b'\\' if at > 0 && screen[at - 1] == 0x1b => in_title = false,
                7 if !std::mem::take(&mut in_title) => rings += 1,
                _ => {}
            }
        }
        rings
    };
    let before = rings(&other);
    let pane = far.office(&["pane", "split", "w1:p1", "--direction", "right"]);
    assert!(pane.status.success(), "{pane:?}");
    assert!(far
        .office(&["pane", "run", "w1:p2", "printf '\\a'"])
        .status
        .success());
    wait("the bell", || (rings(&other) > before).then_some(()));
}

#[test]
fn an_agent_there_comes_back_once_however_many_look_from_here() {
    let Some(far) = Faraway::new("onc") else {
        return;
    };
    far.goes_on_after_losses(&[true, true, true]);
}

#[test]
fn an_agent_there_goes_on_after_a_second_loss_before_its_hook_told_anything() {
    let Some(far) = Faraway::new("sil") else {
        return;
    };
    far.goes_on_after_losses(&[false, false]);
}

#[test]
fn an_agent_that_ended_there_while_the_line_was_down_stays_away() {
    let Some(far) = Faraway::new("dwn") else {
        return;
    };
    let id = far.world.machine_id();
    far.world.says(&["machine", "disable", &id]);
    wait("nobody here is connected", || {
        far.world.bridges().is_empty().then_some(())
    });
    let labels = far.labels();
    let agent = labels["apollo.conversation-pid"].as_str().unwrap();
    signal(&[agent.parse().unwrap()], libc::SIGKILL);
    // Core there sees it, and forgets how to start it again.
    std::thread::sleep(Duration::from_secs(5));
    far.crash();
    far.world.says(&["machine", "enable", &id]);
    let window = far.world.window(&[]);
    window.sees("faraway");
    wait("the pane runs there", || {
        let known = far.there("terminal.list", json!({}));
        known["terminals"][0]["pid"].is_u64().then_some(())
    });
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(far.starts(), ["--verbose"], "{:#}", far.labels());
}
