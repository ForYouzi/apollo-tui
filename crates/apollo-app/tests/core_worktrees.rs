//! Workspaces, tabs, panes, layouts and worktrees as commands, with the real program on a real
//! core and real git repositories.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[path = "support/world.rs"]
mod world;
use world::{wait_until, Window, World};

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn repository(world: &World) -> PathBuf {
    let repo = world.root.canonicalize().unwrap().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("README.md"), "test\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "initial"]);
    // Core starts here and not from several threads at once, where it could inherit a pipe of
    // another program, whose output would then never end.
    workspaces(world);
    repo
}

/// Git runs this in every new worktree.
fn at_checkout(repo: &Path, script: &str) {
    let hook = repo.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A `PATH` with a git that waits before it removes a worktree.
fn slow_removal(world: &World, repo: &Path, started: &Path, go: &Path) -> String {
    let slow = repo.with_file_name("slow");
    std::fs::create_dir(&slow).unwrap();
    let script = format!(
        "case \" $* \" in *' worktree remove '*) echo $$ > '{}.pid'; {} ;; esac",
        started.display(),
        waits(started, go)
    );
    path_with_git(world, &slow, &script)
}

/// A `PATH` with a git that runs `script` first. It is in `folder`.
fn path_with_git(world: &World, folder: &Path, script: &str) -> String {
    let git = folder.join("git");
    let script = format!("#!/bin/sh\n{script}\nPATH=/usr/bin:/bin exec git \"$@\"\n");
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let environment = world.environment();
    let path = environment.iter().find(|(name, _)| *name == "PATH");
    format!("{}:{}", folder.display(), path.unwrap().1)
}

fn is_running(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Says that it started, and waits for a sign to go on.
fn waits(started: &Path, go: &Path) -> String {
    format!(
        "touch '{}'; while [ ! -e '{}' ]; do sleep 0.1; done",
        started.display(),
        go.display()
    )
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("no text: {value}"))
}

fn call(world: &World, method: &str, params: Value) -> Value {
    world.json(&["api", "call", method, &params.to_string()])["result"].take()
}

fn call_fails(world: &World, method: &str, params: Value) -> String {
    let (_, said) = world.fails(&["api", "call", method, &params.to_string()]);
    let answer: Value = serde_json::from_str(&said).unwrap_or_else(|_| panic!("{said}"));
    text(&answer["error"]["code"]).to_owned()
}

fn workspaces(world: &World) -> Vec<Value> {
    let listed = world.result(&["workspace", "list"]);
    listed["workspaces"].as_array().unwrap().clone()
}

fn create(world: &World, repo: &Path, branch: &str) -> Value {
    let repo = repo.to_str().unwrap();
    world.result(&["worktree", "create", "--cwd", repo, "--branch", branch])
}

fn start(world: &World, args: &[&str]) -> Child {
    let mut command = world.apollo(args);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command.spawn().unwrap()
}

/// The terminals of core that run, without that of the helper.
fn running(world: &World) -> Vec<String> {
    let list = world.call("terminal.list", json!({"all": true}));
    let live = list["terminals"].as_array().unwrap().iter();
    live.filter(|one| one["state"] == "live" && one["labels"]["tui.helper"].is_null())
        .map(|one| text(&one["address"]).to_owned())
        .collect()
}

/// Every pane has a program of its own, and no program is without a pane.
fn assert_layout_fits(world: &World) {
    let panes = world.result(&["pane", "list"]);
    let mut shown: Vec<_> = panes["panes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pane| text(&pane["terminal_id"]).to_owned())
        .collect();
    let mut live = running(world);
    shown.sort();
    live.sort();
    assert_eq!(shown, live);
    let layout = world.call("doc.get", json!({"name": "apollo.layout"}))["value"].take();
    for left in ["pending", "closing"] {
        assert!(
            layout[left].as_object().is_none_or(|left| left.is_empty()),
            "{left}: {layout}"
        );
    }
}

fn error_of(output: &Output) -> String {
    let answer: Value = serde_json::from_slice(&output.stderr).unwrap_or_default();
    answer["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn a_worktree_is_created_opened_and_removed_without_a_window() {
    let Some(world) = World::new("tree") else {
        return;
    };
    let repo = repository(&world);
    let made = create(&world, &repo, "topic");
    assert_eq!(made["type"], "worktree_created");
    let checkout = PathBuf::from(text(&made["worktree"]["path"]));
    assert!(checkout.join("README.md").exists());
    let workspace = text(&made["workspace"]["workspace_id"]).to_owned();
    let program = text(&made["root_pane"]["terminal_id"]).to_owned();
    let all = workspaces(&world);
    assert_eq!(all.len(), 2, "the repository has a workspace too");
    let parent = text(&all[0]["workspace_id"]).to_owned();
    assert_layout_fits(&world);

    // The same again is refused by git and changes nothing.
    let cwd = repo.to_str().unwrap();
    let (_, said) = world.fails(&["worktree", "create", "--cwd", cwd, "--branch", "topic"]);
    assert!(said.contains("worktree_create_failed"), "{said}");
    assert_eq!(workspaces(&world).len(), 2);

    // Changes are kept, and the program too.
    std::fs::write(checkout.join("new"), "work\n").unwrap();
    let (_, said) = world.fails(&["worktree", "remove", "--workspace", &workspace]);
    assert!(said.contains("dirty_worktree_requires_force"), "{said}");
    assert_eq!(world.terminal(&program)["state"], "live");

    // The parent stays while a worktree of it is open.
    let close = json!({"workspace_id": parent});
    assert_eq!(
        call_fails(&world, "workspace.close", close),
        "workspace_group_close_required"
    );

    let removed = world.result(&["worktree", "remove", "--workspace", &workspace, "--force"]);
    assert_eq!(removed["type"], "worktree_removed");
    assert_eq!(removed["workspace_id"], workspace.as_str());
    assert!(!checkout.exists());
    assert!(!running(&world).contains(&program));
    assert_eq!(workspaces(&world).len(), 1);
    assert_layout_fits(&world);

    // One that git made is found and opened, once.
    let other = repo.with_file_name("other");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "side",
            other.to_str().unwrap(),
        ],
    );
    let list = world.result(&["worktree", "list", "--workspace", &parent]);
    assert_eq!(list["worktrees"].as_array().unwrap().len(), 2, "{list}");
    let open =
        |world: &World| world.result(&["worktree", "open", "--cwd", cwd, "--branch", "side"]);
    let first = open(&world);
    assert_eq!(first["already_open"], false);
    let second = open(&world);
    assert_eq!(second["already_open"], true);
    assert_eq!(
        first["root_pane"]["terminal_id"],
        second["root_pane"]["terminal_id"]
    );

    // Together with the group its programs end; the checkout stays.
    call(
        &world,
        "workspace.close",
        json!({"workspace_id": parent, "close_group": true}),
    );
    assert!(workspaces(&world).is_empty());
    assert!(running(&world).is_empty());
    assert!(other.exists());
}

#[test]
fn processes_work_on_a_repository_one_after_the_other() {
    let Some(world) = World::new("turns") else {
        return;
    };
    let repo = repository(&world);
    let log = repo.with_file_name("turns");
    at_checkout(
        &repo,
        &format!(
            "echo in >> '{0}'; sleep 0.5; echo out >> '{0}'",
            log.display()
        ),
    );
    let cwd = repo.to_str().unwrap();
    let run = |branch: &str| world.run(&["worktree", "create", "--cwd", cwd, "--branch", branch]);
    std::thread::scope(|scope| {
        for branch in ["one", "two", "three"] {
            let run = &run;
            scope.spawn(move || {
                let output = run(branch);
                assert!(output.status.success(), "{output:?}");
            });
        }
    });
    let turns = std::fs::read_to_string(&log).unwrap();
    assert_eq!(turns, "in\nout\n".repeat(3), "two at once");
    assert_eq!(workspaces(&world).len(), 4, "one parent for all");
    assert_layout_fits(&world);

    // The same checkout twice at once: one gets it.
    let both = std::thread::scope(|scope| {
        let first = scope.spawn(|| run("same"));
        let second = scope.spawn(|| run("same"));
        [first.join().unwrap(), second.join().unwrap()]
    });
    let failed: Vec<_> = both.iter().filter(|one| !one.status.success()).collect();
    assert_eq!(failed.len(), 1, "{both:?}");
    let why = error_of(failed[0]);
    assert!(
        ["worktree_operation_in_progress", "worktree_create_failed"].contains(&why.as_str()),
        "{both:?}"
    );
    assert_eq!(workspaces(&world).len(), 5);
    assert_layout_fits(&world);

    // And a removal twice at once.
    let same = workspaces(&world).pop().unwrap();
    let id = text(&same["workspace_id"]).to_owned();
    let remove = || world.run(&["worktree", "remove", "--workspace", &id, "--force"]);
    let both = std::thread::scope(|scope| {
        let first = scope.spawn(remove);
        let second = scope.spawn(remove);
        [first.join().unwrap(), second.join().unwrap()]
    });
    let failed: Vec<_> = both.iter().filter(|one| !one.status.success()).collect();
    assert_eq!(failed.len(), 1, "{both:?}");
    let why = error_of(failed[0]);
    assert!(
        ["worktree_operation_in_progress", "workspace_not_found"].contains(&why.as_str()),
        "{both:?}"
    );
    assert_eq!(workspaces(&world).len(), 4);
    assert_layout_fits(&world);
}

#[test]
fn a_killed_process_holds_up_the_next_one_no_longer_than_its_lease() {
    let Some(world) = World::new("killed") else {
        return;
    };
    let repo = repository(&world);
    let (started, go) = (repo.with_file_name("started"), repo.with_file_name("go"));
    at_checkout(&repo, &waits(&started, &go));
    let cwd = repo.to_str().unwrap();
    let mut first = start(
        &world,
        &["worktree", "create", "--cwd", cwd, "--branch", "first"],
    );
    wait_until("git works", || started.exists());
    first.kill().unwrap();
    first.wait().unwrap();
    std::fs::write(&go, "").unwrap();

    let begun = Instant::now();
    create(&world, &repo, "second");
    let waited = begun.elapsed();
    assert!(waited < Duration::from_secs(20), "{waited:?}");
    assert_eq!(workspaces(&world).len(), 2);
    assert_layout_fits(&world);
    // What the killed one made is a worktree that can be opened.
    world.json(&["worktree", "open", "--cwd", cwd, "--branch", "first"]);
}

#[test]
fn a_refused_removal_brings_the_panes_back_in_every_process() {
    let Some(world) = World::new("refused") else {
        return;
    };
    let repo = repository(&world);
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let cwd = repo.to_str().unwrap();
    let made = world.result(&[
        "worktree", "create", "--cwd", cwd, "--branch", "locked", "--label", "locked", "--focus",
    ]);
    let checkout = text(&made["worktree"]["path"]).to_owned();
    let workspace = text(&made["workspace"]["workspace_id"]).to_owned();
    let pane = text(&made["root_pane"]["pane_id"]).to_owned();
    let program = text(&made["root_pane"]["terminal_id"]).to_owned();
    let split = world.result(&["pane", "split", &pane, "--direction", "right", "--no-focus"]);
    git(&repo, &["worktree", "lock", &checkout]);

    for _ in 0..3 {
        let (_, said) = world.fails(&["worktree", "remove", "--workspace", &workspace, "--force"]);
        assert!(said.contains("worktree_remove_failed"), "{said}");
        let panes = world.result(&["pane", "list", "--workspace", &workspace]);
        let panes = panes["panes"].as_array().unwrap();
        assert_eq!(panes.len(), 2, "{panes:?}");
        assert_eq!(panes[0]["pane_id"], pane.as_str());
        assert_eq!(panes[1]["pane_id"], split["pane"]["pane_id"]);
        assert_ne!(panes[0]["terminal_id"], program.as_str());
        assert!(!running(&world).contains(&program));
        assert_layout_fits(&world);
    }
    // The window shows the new shell, in the old place.
    window.types("echo back-$((40+2)) $(pwd)\r");
    window.wait_for("back-42");
    let current = world.result(&["pane", "current"]);
    assert_eq!(current["pane"]["pane_id"], pane.as_str());
    let panes = world.result(&["pane", "list", "--workspace", &workspace]);
    assert_eq!(panes["panes"].as_array().unwrap().len(), 2);

    git(&repo, &["worktree", "unlock", &checkout]);
    world.json(&["worktree", "remove", "--workspace", &workspace, "--force"]);
    assert_layout_fits(&world);
}

#[test]
fn a_new_worktree_is_in_front_of_the_window_before_the_command_answers() {
    let Some(world) = World::new("front") else {
        return;
    };
    let repo = repository(&world);
    let cwd = repo.to_str().unwrap();
    let window = Window::open(&world, &[]);
    window.wait_for("$");
    let current = |world: &World| {
        let current = world.result(&["pane", "current"]);
        text(&current["pane"]["pane_id"]).to_owned()
    };
    let home = current(&world);
    let quiet = create(&world, &repo, "quiet");
    assert_eq!(current(&world), home, "nobody asked to go there");
    let front = world.result(&[
        "worktree", "create", "--cwd", cwd, "--branch", "front", "--focus",
    ]);
    assert_eq!(current(&world), text(&front["root_pane"]["pane_id"]));
    world.json(&[
        "worktree", "open", "--cwd", cwd, "--branch", "quiet", "--focus",
    ]);
    assert_eq!(current(&world), text(&quiet["root_pane"]["pane_id"]));

    // From a removed worktree the window goes to its repository.
    let id = text(&quiet["workspace"]["workspace_id"]);
    world.json(&["worktree", "remove", "--workspace", id, "--force"]);
    let parent = workspaces(&world)
        .into_iter()
        .find(|one| one["worktree"]["is_linked_worktree"] == false)
        .unwrap();
    assert!(current(&world).starts_with(&format!("{}:", text(&parent["workspace_id"]))));
}

#[test]
fn a_program_that_moved_out_of_a_worktree_outlives_it() {
    let Some(world) = World::new("out") else {
        return;
    };
    let repo = repository(&world);
    let cwd = repo.to_str().unwrap();
    for refused in [false, true] {
        let name = if refused { "locked" } else { "gone" };
        let made = create(&world, &repo, name);
        let workspace = text(&made["workspace"]["workspace_id"]).to_owned();
        let pane = text(&made["root_pane"]["pane_id"]).to_owned();
        let editor = text(&made["root_pane"]["terminal_id"]).to_owned();
        let split = world.result(&["pane", "split", &pane, "--direction", "right"]);
        let ended = text(&split["pane"]["terminal_id"]).to_owned();
        if refused {
            git(
                &repo,
                &["worktree", "lock", text(&made["worktree"]["path"])],
            );
        }

        // The removal has read the layout and waits for another process.
        let (started, go) = (repo.with_file_name("started"), repo.with_file_name("go"));
        at_checkout(&repo, &waits(&started, &go));
        let busy = format!("busy-{name}");
        let mut busy = start(
            &world,
            &["worktree", "create", "--cwd", cwd, "--branch", &busy],
        );
        wait_until("git works", || started.exists());
        let mut remove = start(
            &world,
            &["worktree", "remove", "--workspace", &workspace, "--force"],
        );
        std::thread::sleep(Duration::from_secs(1));
        assert!(remove.try_wait().unwrap().is_none(), "it did not wait");
        assert_eq!(
            world.terminal(&ended)["state"],
            "live",
            "nothing ends before"
        );
        let out = json!({"pane_id": pane, "destination": {"type": "new_workspace"}});
        assert_eq!(
            call(&world, "pane.move", out)["move_result"]["changed"],
            true
        );
        std::fs::write(&go, "").unwrap();
        assert!(busy.wait().unwrap().success());
        assert_eq!(remove.wait().unwrap().success(), !refused);
        let live = running(&world);
        assert!(live.contains(&editor) && !live.contains(&ended), "{live:?}");
        let left = workspaces(&world);
        let stays = left
            .iter()
            .any(|one| one["workspace_id"] == workspace.as_str());
        assert_eq!(stays, refused, "{left:?}");
        assert_layout_fits(&world);
        for file in [started, go, repo.join(".git/hooks/post-checkout")] {
            std::fs::remove_file(file).unwrap();
        }
    }
}

#[test]
fn a_program_that_moved_into_a_worktree_while_git_removes_it_lives() {
    let Some(world) = World::new("into") else {
        return;
    };
    let repo = repository(&world);
    let (started, go) = (repo.with_file_name("started"), repo.with_file_name("go"));
    let path = slow_removal(&world, &repo, &started, &go);

    for force in [true, false] {
        let made = create(&world, &repo, if force { "forced" } else { "clean" });
        let workspace = text(&made["workspace"]["workspace_id"]).to_owned();
        let program = text(&made["root_pane"]["terminal_id"]).to_owned();
        let other = world.result(&["workspace", "create", "--cwd", "/", "--label", "other"]);
        let editor = text(&other["root_pane"]["terminal_id"]).to_owned();
        let mut args = vec!["worktree", "remove", "--workspace", &workspace];
        args.extend(force.then_some("--force"));
        let mut remove = world
            .apollo(&args)
            .env("PATH", &path)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        wait_until("git works", || started.exists());
        let into = json!({"pane_id": other["root_pane"]["pane_id"], "destination": {
            "type": "tab", "tab_id": made["tab"]["tab_id"], "split": "down",
        }});
        assert_eq!(
            call(&world, "pane.move", into)["move_result"]["changed"],
            true
        );
        std::fs::write(&go, "").unwrap();
        assert!(remove.wait().unwrap().success());
        assert!(!Path::new(text(&made["worktree"]["path"])).exists());
        let live = running(&world);
        assert!(
            live.contains(&editor) && !live.contains(&program),
            "{live:?}"
        );
        let panes = world.result(&["pane", "list", "--workspace", &workspace])["panes"].take();
        assert_eq!(panes.as_array().unwrap().len(), 1, "{panes}");
        assert_eq!(panes[0]["terminal_id"], editor.as_str());
        let kept = call(&world, "workspace.get", json!({"workspace_id": workspace}));
        assert!(kept["workspace"]["worktree"].is_null(), "{kept}");
        assert_layout_fits(&world);
        std::fs::remove_file(&started).unwrap();
        std::fs::remove_file(&go).unwrap();
    }
}

#[test]
fn opened_worktrees_survive_the_changes_of_others() {
    let Some(world) = World::new("open") else {
        return;
    };
    let repo = repository(&world);
    let cwd = repo.to_str().unwrap();
    let branches = ["oak", "elm", "fir", "ash"];
    for branch in branches {
        let path = repo.with_file_name(branch);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                branch,
                path.to_str().unwrap(),
            ],
        );
    }
    std::thread::scope(|scope| {
        for branch in branches {
            let world = &world;
            scope.spawn(move || {
                world.json(&["worktree", "open", "--cwd", cwd, "--branch", branch]);
                let folder = world.root.to_str().unwrap();
                for _ in 0..3 {
                    world.json(&["workspace", "create", "--cwd", folder, "--label", branch]);
                }
            });
        }
    });
    let all = workspaces(&world);
    let linked = all
        .iter()
        .filter(|one| one["worktree"]["is_linked_worktree"] == true);
    assert_eq!(linked.count(), 4);
    assert_eq!(all.len(), 4 * 4 + 1);
    assert_layout_fits(&world);
}

/// Somebody writes the layout all the time and asks nobody, so changes run again and again.
#[test]
fn worktree_work_that_runs_again_answers_once_and_leaves_nothing() {
    let Some(world) = World::new("again") else {
        return;
    };
    let repo = repository(&world);
    let cwd = repo.to_str().unwrap();
    create(&world, &repo, "first");
    let heard = repo.with_file_name("heard");
    let mut listener = world
        .apollo(&["api", "subscribe"])
        .stdout(std::fs::File::create(&heard).unwrap())
        .spawn()
        .unwrap();
    let heard = || std::fs::read_to_string(&heard).unwrap();
    wait_until("somebody listens", || {
        heard().contains("subscription_started")
    });
    let stop = std::sync::atomic::AtomicBool::new(false);
    let written = std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let mut written = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let mut layout = world.call("doc.get", json!({"name": "apollo.layout"}));
                let mut value = layout["value"].take();
                value["test"] = json!(written);
                let change = json!({
                    "name": "apollo.layout", "value": value, "version": layout["version"],
                });
                written += usize::from(world.try_call("doc.set", change).is_ok());
            }
            written
        });
        for branch in ["oak", "elm", "fir"] {
            let made = create(&world, &repo, branch);
            assert_eq!(made["worktree"]["branch"], branch);
            let id = text(&made["workspace"]["workspace_id"]);
            let listed = workspaces(&world);
            assert!(
                listed.iter().any(|one| one["workspace_id"] == id),
                "{listed:?}"
            );
            world.json(&["worktree", "remove", "--workspace", id, "--force"]);
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    &format!("../{branch}"),
                    branch,
                ],
            );
            let opened = world.result(&[
                "worktree", "open", "--cwd", cwd, "--branch", branch, "--focus",
            ]);
            assert_eq!(opened["already_open"], false);
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().unwrap()
    });
    // More than one for each of the nine changes, also on a slow computer.
    assert!(written > 9, "{written}");
    assert_eq!(workspaces(&world).len(), 5);
    assert_layout_fits(&world);
    for event in ["worktree_created", "worktree_removed", "worktree_opened"] {
        let count = || heard().matches(&format!(r#""event":"{event}""#)).count();
        wait_until(event, || count() >= 3);
        assert_eq!(count(), 3, "{}", heard());
    }
    listener.kill().unwrap();
    listener.wait().unwrap();
}

fn pane(command: &[&str]) -> Value {
    json!({"type": "pane", "command": command})
}

fn split(first: Value, second: Value) -> Value {
    json!({"type": "split", "direction": "right", "ratio": 0.3, "first": first, "second": second})
}

#[test]
fn all_programs_of_a_layout_start_or_none_stays() {
    let Some(world) = World::new("layout") else {
        return;
    };
    let home = world.create_workspace();
    let sleep = || pane(&["sleep", "300"]);
    let wrong = split(split(sleep(), sleep()), pane(&["/no/such/program"]));
    let before = world.result(&["pane", "list"]);
    let code = call_fails(
        &world,
        "layout.apply",
        json!({"root": wrong, "focus": true}),
    );
    assert_eq!(code, "layout_apply_failed");
    assert_eq!(running(&world), [home.as_str()]);
    assert_eq!(world.result(&["pane", "list"]), before);
    assert_layout_fits(&world);

    // Two processes at once each get all of theirs.
    std::thread::scope(|scope| {
        for label in ["left", "right"] {
            let (world, root) = (&world, split(sleep(), split(sleep(), sleep())));
            scope.spawn(move || {
                call(
                    world,
                    "layout.apply",
                    json!({"tab_label": label, "root": root}),
                );
            });
        }
    });
    let tabs = world.result(&["tab", "list"])["tabs"].take();
    let tabs = tabs.as_array().unwrap();
    assert_eq!(tabs.len(), 3);
    assert!(
        tabs[1..].iter().all(|tab| tab["pane_count"] == 3),
        "{tabs:?}"
    );
    assert_layout_fits(&world);

    // A template takes the place of a tab, whose programs end.
    let old = text(&tabs[1]["tab_id"]).to_owned();
    let new = call(
        &world,
        "layout.apply",
        json!({"tab_id": old, "root": split(sleep(), sleep())}),
    );
    let exported = call(
        &world,
        "layout.export",
        json!({"tab_id": new["layout"]["tab_id"]}),
    );
    assert_eq!(exported["layout"]["root"], new["layout"]["root"]);
    assert_eq!(running(&world).len(), 1 + 2 + 3);
    assert_layout_fits(&world);
}

#[test]
fn workspaces_tabs_and_panes_change_without_a_window() {
    let Some(world) = World::new("change") else {
        return;
    };
    let folder = world.root.to_str().unwrap().to_owned();
    let made = |label: &str| {
        let params = json!({"cwd": folder, "label": label});
        call(&world, "workspace.create", params)
    };
    let (shop, lab) = (made("shop"), made("lab"));
    let id = |one: &Value, part: &str, field: &str| text(&one[part][field]).to_owned();
    let (shop_id, lab_id) = (
        id(&shop, "workspace", "workspace_id"),
        id(&lab, "workspace", "workspace_id"),
    );
    let order = |world: &World| -> Vec<String> {
        let all = workspaces(world);
        all.iter()
            .map(|one| text(&one["label"]).to_owned())
            .collect()
    };
    call(
        &world,
        "workspace.rename",
        json!({"workspace_id": lab_id, "label": "works"}),
    );
    call(
        &world,
        "workspace.move",
        json!({"workspace_id": lab_id, "insert_index": 0}),
    );
    assert_eq!(order(&world), ["works", "shop"]);
    let block = json!({"workspace_ids": [shop_id], "before_workspace_id": lab_id});
    call(&world, "workspace.move_block", block);
    assert_eq!(order(&world), ["shop", "works"]);
    let got = call(&world, "workspace.get", json!({"workspace_id": lab_id}));
    assert_eq!(got["workspace"]["label"], "works");

    // A tab keeps its id when it moves.
    let tab = call(
        &world,
        "tab.create",
        json!({"workspace_id": shop_id, "label": "logs"}),
    );
    let tab_id = id(&tab, "tab", "tab_id");
    call(
        &world,
        "tab.rename",
        json!({"tab_id": tab_id, "label": "journal"}),
    );
    let tabs = call(
        &world,
        "tab.move",
        json!({"tab_id": tab_id, "insert_index": 0}),
    );
    assert_eq!(tabs["tabs"][0]["tab_id"], tab_id.as_str());
    assert_eq!(
        call(&world, "tab.get", json!({"tab_id": tab_id}))["tab"]["label"],
        "journal"
    );

    // Panes: a program runs on when its pane moves, and its old id finds it.
    let root = id(&shop, "root_pane", "pane_id");
    let program = id(&shop, "root_pane", "terminal_id");
    let second = call(
        &world,
        "pane.split",
        json!({"target_pane_id": root, "direction": "right"}),
    );
    let second_id = id(&second, "pane", "pane_id");
    call(
        &world,
        "pane.rename",
        json!({"pane_id": second_id, "label": "build"}),
    );
    let got = call(&world, "pane.get", json!({"pane_id": second_id}));
    assert_eq!(got["pane"]["label"], "build");
    let target = json!({"pane_id": root, "path": [], "ratio": 0.7});
    call(&world, "layout.set_split_ratio", target);
    call(
        &world,
        "pane.resize",
        json!({"pane_id": root, "direction": "left", "amount": 0.1}),
    );
    call(
        &world,
        "pane.swap",
        json!({"source_pane_id": root, "target_pane_id": second_id}),
    );
    let exported = call(&world, "layout.export", json!({"pane_id": root}));
    assert_eq!(
        exported["layout"]["root"]["first"]["pane_id"],
        second_id.as_str()
    );
    let ratio = exported["layout"]["root"]["ratio"].as_f64().unwrap();
    assert!((ratio - 0.6).abs() < 0.01, "{exported}");
    call(
        &world,
        "pane.input.set",
        json!({"pane_id": root, "right_click": "pane"}),
    );
    let layout = world.call("doc.get", json!({"name": "apollo.layout"}))["value"].take();
    assert!(
        layout.to_string().contains(r#""right_click":"pane""#),
        "{layout}"
    );
    let destination = json!({"type": "tab", "tab_id": id(&lab, "tab", "tab_id"), "split": "down"});
    let moved = json!({"pane_id": root, "focus": false, "destination": destination});
    call(&world, "pane.move", moved);
    let found = call(&world, "pane.get", json!({"pane_id": root}));
    assert_eq!(found["pane"]["terminal_id"], program.as_str());
    assert_eq!(found["pane"]["workspace_id"], lab_id.as_str());
    assert_layout_fits(&world);

    // The last pane takes its tab and its workspace along.
    call(&world, "pane.close", json!({"pane_id": second_id}));
    assert_eq!(
        call_fails(&world, "pane.get", json!({"pane_id": second_id})),
        "pane_not_found"
    );
    call(&world, "tab.close", json!({"tab_id": tab_id}));
    assert_eq!(order(&world), ["works"]);
    call(&world, "workspace.close", json!({"workspace_id": lab_id}));
    assert!(running(&world).is_empty());
}

#[test]
fn ids_are_never_used_twice_and_a_closed_pane_ends_what_runs_in_it() {
    let Some(world) = World::new("ids") else {
        return;
    };
    let made = |label: &str| {
        let made = world.result(&["workspace", "create", "--cwd", "/", "--label", label]);
        text(&made["workspace"]["workspace_id"]).to_owned()
    };
    let split = |target: &str| {
        let made = world.result(&["pane", "split", target, "--direction", "right"]);
        text(&made["pane"]["pane_id"]).to_owned()
    };
    let (first, second) = (made("one"), made("two"));
    // Places are names too, as people type them.
    assert_eq!(split("1-1"), format!("{first}:p2"));
    assert_eq!(split("2-1"), format!("{second}:p2"));
    assert_eq!(split(&format!("{first}:p1")), format!("{first}:p3"));

    let file = world.root.join("pid");
    let middle = format!("{first}:p2");
    let run = format!("echo $$ > '{}'; exec sleep 300", file.display());
    assert!(world.run(&["pane", "run", &middle, &run]).status.success());
    let read = || std::fs::read_to_string(&file).unwrap_or_default();
    wait_until("the program runs", || read().ends_with('\n'));
    let pid: i32 = read().trim().parse().unwrap();
    // SAFETY: signal 0 only asks whether the process is there.
    let lives = || unsafe { libc::kill(pid, 0) } == 0;
    assert!(lives());
    world.json(&["pane", "close", &format!("{first}-2")]);
    wait_until("the program ends with its pane", || !lives());

    world.json(&["workspace", "close", "2"]);
    let third = made("three");
    assert!(third != first && third != second);
    let panes = world.result(&["pane", "list", "--workspace", &first])["panes"].take();
    let ids: Vec<_> = panes
        .as_array()
        .unwrap()
        .iter()
        .map(|one| text(&one["pane_id"]))
        .collect();
    assert_eq!(ids, [format!("{first}:p1"), format!("{first}:p3")]);
    world.fails(&["pane", "get", &middle]);
    assert_eq!(split(&format!("{first}:p1")), format!("{first}:p4"));
    assert_layout_fits(&world);
}

#[test]
fn a_request_that_waited_is_about_what_it_named_at_first() {
    let Some(world) = World::new("named") else {
        return;
    };
    let repo = repository(&world);
    let cwd = repo.to_str().unwrap();
    let other = repo.with_file_name("other");
    std::fs::create_dir(&other).unwrap();
    git(&other, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(other.join("README.md"), "other\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "--quiet", "-m", "initial"]);
    let id = |made: &Value| text(&made["workspace"]["workspace_id"]).to_owned();
    let folder = |made: &Value| PathBuf::from(text(&made["worktree"]["path"]));
    // They are 1 to 4 in the list: the repository, two worktrees of it, and another repository.
    let (named, spared) = (
        create(&world, &repo, "named"),
        create(&world, &repo, "spared"),
    );
    let foreign = world.result(&["workspace", "create", "--cwd", other.to_str().unwrap()]);
    let program = text(&spared["root_pane"]["terminal_id"]).to_owned();
    std::fs::write(folder(&spared).join("work"), "not saved\n").unwrap();
    let (started, go) = (repo.with_file_name("started"), repo.with_file_name("go"));

    // Another process works on the repository, and others change the order meanwhile.
    let queued = |branch: &str, args: &[&str], meanwhile: &dyn Fn()| -> Output {
        at_checkout(&repo, &waits(&started, &go));
        let mut busy = start(
            &world,
            &["worktree", "create", "--cwd", cwd, "--branch", branch],
        );
        wait_until("git works", || started.exists());
        let mut waiting = start(&world, args);
        std::thread::sleep(Duration::from_secs(1));
        assert!(waiting.try_wait().unwrap().is_none(), "it did not wait");
        meanwhile();
        std::fs::write(&go, "").unwrap();
        assert!(busy.wait().unwrap().success());
        let output = waiting.wait_with_output().unwrap();
        for file in [&started, &go, &repo.join(".git/hooks/post-checkout")] {
            std::fs::remove_file(file).unwrap();
        }
        output
    };
    let spared_lives = || {
        assert!(
            folder(&spared).join("work").exists(),
            "another checkout is gone"
        );
        assert_eq!(world.terminal(&program)["state"], "live");
    };

    let remove = ["worktree", "remove", "--workspace", "2", "--force"];
    let output = queued("busy-1", &remove, &|| {
        let to = json!({"workspace_id": id(&spared), "insert_index": 1});
        call(&world, "workspace.move", to);
    });
    spared_lives();
    assert!(output.status.success(), "{output:?}");
    assert!(!folder(&named).exists());

    // What it named is closed meanwhile, and the next one takes its place.
    let named = create(&world, &repo, "closed");
    let to = json!({"workspace_id": id(&named), "insert_index": 1});
    call(&world, "workspace.move", to);
    let output = queued("busy-2", &remove, &|| {
        let close = json!({"workspace_id": id(&named)});
        call(&world, "workspace.close", close);
    });
    spared_lives();
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(error_of(&output), "workspace_not_found");
    assert!(folder(&named).exists());

    // A new worktree is made in the repository that was named.
    let new = ["worktree", "create", "--workspace", "1", "--branch", "new"];
    let output = queued("busy-3", &new, &|| {
        let to = json!({"workspace_id": id(&foreign), "insert_index": 0});
        call(&world, "workspace.move", to);
    });
    assert!(output.status.success(), "{output:?}");
    assert!(git(&repo, &["branch", "--list", "new"]).contains("new"));
    assert_eq!(git(&other, &["branch", "--list", "new"]), "");
    assert_layout_fits(&world);
}

#[test]
fn force_deletes_no_folder_that_git_refused_to_remove() {
    let Some(world) = World::new("copy") else {
        return;
    };
    let repo = repository(&world);
    let made = create(&world, &repo, "moved");
    let checkout = PathBuf::from(text(&made["worktree"]["path"]));
    let workspace = text(&made["workspace"]["workspace_id"]).to_owned();
    let moved = repo.with_file_name("moved");
    let place = |path: &Path| path.to_str().unwrap().to_owned();
    git(
        &repo,
        &["worktree", "move", &place(&checkout), &place(&moved)],
    );
    // A copy at the old place, with work that is nowhere else.
    let copied = Command::new("cp")
        .arg("-R")
        .arg(&moved)
        .arg(&checkout)
        .status();
    assert!(copied.unwrap().success());
    std::fs::write(checkout.join("work"), "not saved\n").unwrap();

    let (_, said) = world.fails(&["worktree", "remove", "--workspace", &workspace, "--force"]);
    assert!(checkout.join("work").exists(), "{said}");
    assert!(moved.join("README.md").exists());
    assert!(said.contains("worktree_remove_failed"), "{said}");
    assert!(said.contains("is not a working tree"), "{said}");
    let panes = world.result(&["pane", "list", "--workspace", &workspace]);
    assert_eq!(panes["panes"].as_array().unwrap().len(), 1);
    assert_layout_fits(&world);
}

/// As if what is pending began `ms` earlier.
fn age_pending(world: &World, ms: u64) {
    wait_until("the layout is written", || {
        let mut document = world.call("doc.get", json!({"name": "apollo.layout"}));
        let mut layout = document["value"].take();
        let pending = layout["pending"].as_object_mut().unwrap();
        assert!(!pending.is_empty(), "nothing is pending");
        for entry in pending.values_mut() {
            entry["since_ms"] = json!(entry["since_ms"].as_u64().unwrap() - ms);
        }
        let version = document["version"].take();
        let change = json!({"name": "apollo.layout", "value": layout, "version": version});
        world.try_call("doc.set", change).is_ok()
    });
}

#[test]
fn panes_wait_as_long_as_git_works_and_no_longer_than_its_process_lives() {
    let Some(world) = World::new("long") else {
        return;
    };
    let repo = repository(&world);
    let made = create(&world, &repo, "long");
    let checkout = text(&made["worktree"]["path"]).to_owned();
    let workspace = text(&made["workspace"]["workspace_id"]).to_owned();
    let pane = text(&made["root_pane"]["pane_id"]).to_owned();
    git(&repo, &["worktree", "lock", &checkout]);
    let (started, go) = (repo.with_file_name("started"), repo.with_file_name("go"));
    let path = slow_removal(&world, &repo, &started, &go);
    let remove = || {
        let mut command =
            world.apollo(&["worktree", "remove", "--workspace", &workspace, "--force"]);
        command.env("PATH", &path);
        command.stdout(Stdio::null()).stderr(Stdio::piped());
        command.spawn().unwrap()
    };
    // Each command that starts looks for what others left half done.
    let panes = || {
        let listed = world.result(&["pane", "list"])["panes"].take();
        let listed = listed.as_array().unwrap().iter();
        listed
            .map(|one| text(&one["pane_id"]).to_owned())
            .collect::<Vec<_>>()
    };

    let removal = remove();
    wait_until("git works", || started.exists());
    for _ in 0..2 {
        age_pending(&world, 90_000);
        assert!(panes().contains(&pane), "git still works");
    }
    std::fs::write(&go, "").unwrap();
    let output = removal.wait_with_output().unwrap();
    assert_eq!(error_of(&output), "worktree_remove_failed", "{output:?}");
    assert!(panes().contains(&pane));
    assert_layout_fits(&world);
    std::fs::remove_file(&started).unwrap();
    std::fs::remove_file(&go).unwrap();

    let mut removal = remove();
    wait_until("git works", || started.exists());
    removal.kill().unwrap();
    removal.wait().unwrap();
    let pid = std::fs::read_to_string(started.with_extension("pid")).unwrap();
    let pid = pid.trim().parse().unwrap();
    wait_until("git ends with its command", || !is_running(pid));
    // Its lease of 15 seconds counts as work.
    std::thread::sleep(Duration::from_secs(16));
    age_pending(&world, 90_000);
    wait_until("nobody waits for a process that died", || {
        !panes().contains(&pane)
    });
    std::fs::write(&go, "").unwrap();
    assert_layout_fits(&world);
}

#[test]
fn what_a_hook_leaves_in_the_background_goes_on() {
    let Some(world) = World::new("hook") else {
        return;
    };
    let repo = repository(&world);
    let file = repo.with_file_name("pid");
    let left = format!(
        "nohup sleep 300 > /dev/null 2>&1 &\necho $! > '{}'",
        file.display()
    );
    at_checkout(&repo, &left);
    create(&world, &repo, "one");
    let pid = std::fs::read_to_string(&file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Core ends what it ends within this time.
    std::thread::sleep(Duration::from_secs(3));
    let goes_on = is_running(pid);
    // SAFETY: the program that this test started.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    assert!(goes_on, "it ended with git");
}

/// The disk of the repository is gone: whoever reads its config waits for ever.
#[test]
fn a_silent_repository_ends_no_program_and_leaves_no_git() {
    use std::os::unix::fs::OpenOptionsExt;
    let Some(world) = World::new("silent") else {
        return;
    };
    let repo = repository(&world);
    let made = create(&world, &repo, "one");
    let workspace = text(&made["workspace"]["workspace_id"]);
    let config = repo.join(".git/config");
    let content = std::fs::read(&config).unwrap();
    std::fs::remove_file(&config).unwrap();
    let mut fifo = world.command("mkfifo", &[config.to_str().unwrap()]);
    assert!(fifo.status().unwrap().success());
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&config)
        .unwrap();

    let started = repo.with_file_name("started");
    let folder = repo.with_file_name("noted");
    std::fs::create_dir(&folder).unwrap();
    let path = path_with_git(
        &world,
        &folder,
        &format!("echo $$ >> '{}'", started.display()),
    );
    let gits = || -> Vec<i32> {
        let started = std::fs::read_to_string(&started).unwrap_or_default();
        started.lines().map(|pid| pid.parse().unwrap()).collect()
    };
    let before = running(&world);
    let remove = ["worktree", "remove", "--workspace", workspace, "--force"];
    let command = || {
        let mut command = world.apollo(&remove);
        command.env("PATH", &path);
        command
    };
    let begun = Instant::now();
    let output = command().output().unwrap();
    assert_eq!(error_of(&output), "worktree_remove_failed", "{output:?}");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("the repository does not answer"), "{said}");
    assert!(begun.elapsed() < Duration::from_secs(60));
    assert_eq!(running(&world), before);
    wait_until("no git is left", || !gits().into_iter().any(is_running));

    let count = gits().len();
    assert!(count > 0);
    let mut killed = command().stderr(Stdio::null()).spawn().unwrap();
    wait_until("git waits", || gits().len() > count);
    killed.kill().unwrap();
    killed.wait().unwrap();
    wait_until("no git is left", || !gits().into_iter().any(is_running));

    std::fs::remove_file(&config).unwrap();
    drop(held);
    std::fs::write(&config, content).unwrap();
    assert!(command().output().unwrap().status.success());
    assert_layout_fits(&world);
}
