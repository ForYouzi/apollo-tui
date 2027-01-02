//! What a window shows of a machine that is away when it starts.

use super::by_space::{by_workspace_with, give, id, profiles, shop, words, Machine};
use super::*;
use crate::protocol::endpoint::EndpointSnapshot;
use serde_json::json;
use std::path::{Path, PathBuf};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("apollo-last-seen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        Self(folder)
    }

    fn preferences(&self) -> PathBuf {
        self.0.join("local.json")
    }

    fn files(&self) -> Vec<PathBuf> {
        let Ok(files) = std::fs::read_dir(self.0.join("local.machines")) else {
            return Vec::new();
        };
        let mut files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
        files.retain(|file| !file.ends_with(".lock"));
        files.sort();
        files
    }

    /// A window of the whole world that is closed again.
    fn seen(&self, machines: &[Machine]) {
        let mut shell = self.starts(machines);
        give(&mut shell, machines);
        shell.keep_last_seen(std::time::Instant::now(), true);
    }

    /// A window in which only this computer is there.
    fn starts(&self, machines: &[Machine]) -> ClientShellState {
        let mut shell = by_workspace_with(machines, &self.preferences());
        give(&mut shell, &machines[..1]);
        shell.set_pane_surface(surface());
        shell
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn edit(path: &Path, change: impl Fn(&mut serde_json::Value)) {
    let mut file = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    change(&mut file);
    std::fs::write(path, serde_json::to_vec(&file).unwrap()).unwrap();
}

/// As if the window was closed so long ago.
fn age(folder: &Folder, minutes: u64) {
    for file in folder.files() {
        edit(&file, |file| file["seen_ms"] = (file["seen_ms"].as_u64().unwrap() - minutes * 60_000).into());
    }
}

#[test]
fn a_machine_that_is_away_at_the_start_shows_what_ran_there() {
    let (world, folder) = (shop(), Folder::new("shown"));
    let first = words(&mut folder.starts(&world));
    assert!(!first.iter().any(|line| line.contains("Orders API")), "nobody saw it yet: {first:?}");
    folder.seen(&world);
    age(&folder, 5);

    let mut shell = folder.starts(&world);
    let shown = words(&mut shell);
    for line in ["▎ Needed you · 5m devbox ◐", "▎ Was working · 5m trainer ◐"] {
        assert!(shown.contains(&line.into()), "{line}: {shown:?}");
    }
    assert!(shown.iter().any(|line| line.contains("Orders API")), "{shown:?}");

    give(&mut shell, &world);
    let back = words(&mut shell);
    assert!(back.contains(&"▎ Needs you · 3m devbox".into()), "{back:?}");
    assert!(!back.iter().any(|line| line.contains("Needed you")), "{back:?}");
}

#[test]
fn what_was_seen_last_is_only_shown() {
    let (world, folder) = (shop(), Folder::new("only-shown"));
    folder.seen(&world);
    let mut shell = folder.starts(&world);
    for at in [1, 2] {
        // The line is there, and what runs there now is still on its way.
        for status in [ClientEndpointStatus::Connecting, ClientEndpointStatus::Online] {
            shell.set_endpoint_status(&id(at), status);
            assert!(!shell.endpoint_has_snapshot(&id(at)));
            assert!(!shell.endpoint_projection_available(&id(at)));
        }
    }
    let fresh = |look: super::super::layout_writes::Look| -> Vec<_> {
        look.sources().iter().map(|source| source.fresh).collect()
    };
    assert_eq!(fresh(shell.look_at_layouts()), [true], "no name, close or move takes one of these");
    assert_eq!(fresh(shell.look_to_show()), [true, false, false]);
    shell.keep_last_seen(std::time::Instant::now(), true);
    age(&folder, 9);
    let before: Vec<_> = folder.files().iter().map(|file| std::fs::read(file).unwrap()).collect();
    shell.keep_last_seen(std::time::Instant::now(), true);
    let after: Vec<_> = folder.files().iter().map(|file| std::fs::read(file).unwrap()).collect();
    assert_eq!(before, after, "it is not written again as if it was seen now");
}

#[test]
fn a_damaged_file_or_one_of_another_computer_shows_nothing() {
    let (world, folder) = (shop(), Folder::new("damaged"));
    folder.seen(&world);
    let good: Vec<_> = folder.files().iter().map(|file| std::fs::read(file).unwrap()).collect();
    let is_shown = |shell: &mut ClientShellState| words(shell).iter().any(|line| line.contains("Orders API"));
    assert!(is_shown(&mut folder.starts(&world)));
    let file = folder.files()[0].clone();
    for bad in [&b""[..], b"{", b"null", b"[1]", b"\xff\xfe", &good[0][..good[0].len() / 2]] {
        std::fs::write(&file, bad).unwrap();
        assert!(!is_shown(&mut folder.starts(&world)));
    }
    for (field, value) in [("version", json!(2)), ("version", json!(4)), ("target", "you@other".into()), ("session", "other".into())] {
        std::fs::write(&file, &good[0]).unwrap();
        edit(&file, |file| file[field] = value.clone());
        assert!(!is_shown(&mut folder.starts(&world)), "{field}");
    }
    std::fs::write(&file, vec![b' '; 9 << 20]).unwrap();
    assert!(!is_shown(&mut folder.starts(&world)), "far too long");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let mut shell = folder.starts(&world);
    assert!(!is_shown(&mut shell));
    give(&mut shell, &world);
    shell.keep_last_seen(std::time::Instant::now(), true);
    assert!(is_shown(&mut shell), "a file that cannot be written does no harm");
}

#[test]
fn a_clock_that_was_set_back_shows_no_time_to_come() {
    let (world, folder) = (shop(), Folder::new("clock"));
    folder.seen(&world);
    for file in folder.files() {
        edit(&file, |file| file["seen_ms"] = u64::MAX.into());
    }
    assert!(words(&mut folder.starts(&world)).iter().any(|line| line.contains("Orders API")));
    for file in folder.files() {
        edit(&file, |file| file["seen_ms"] = 0.into());
    }
    assert!(words(&mut folder.starts(&world)).iter().any(|line| line.contains("Needed you")));
}

#[test]
fn it_goes_with_the_machine() {
    let (world, folder) = (shop(), Folder::new("removed"));
    folder.seen(&world);
    assert_eq!(folder.files().len(), 2, "none for this computer");
    let mut shell = folder.starts(&world);
    let mut machines = profiles(&world);
    machines[0].enabled = false;
    shell.set_endpoint_catalog(&machines);
    shell.forget_removed_machines(&machines);
    assert_eq!(folder.files().len(), 2, "a machine that is paused stays");
    machines.remove(0);
    shell.set_endpoint_catalog(&machines);
    shell.forget_removed_machines(&machines);
    let left = folder.files();
    assert_eq!(left.len(), 1);
    assert!(left[0].to_string_lossy().contains(&machines[0].id.to_string()));
    shell.keep_last_seen(std::time::Instant::now(), true);
    assert_eq!(folder.files().len(), 1);
}

#[test]
fn it_is_written_at_most_once_a_minute_and_when_the_line_is_lost() {
    use std::time::{Duration, Instant};
    let (world, folder) = (shop(), Folder::new("rarely"));
    let mut shell = folder.starts(&world);
    let start = Instant::now();
    let clear = || folder.files().iter().for_each(|file| std::fs::remove_file(file).unwrap());
    give(&mut shell, &world);
    shell.keep_last_seen(start, false);
    assert_eq!(folder.files().len(), 2);
    clear();
    let steps = [(1, 0), (59, 0), (61, 2), (62, 0), (119, 0), (122, 2)];
    for (seconds, files) in steps {
        give(&mut shell, &world);
        shell.keep_last_seen(start + Duration::from_secs(seconds), false);
        assert_eq!(folder.files().len(), files, "after {seconds} s");
        clear();
    }
    shell.keep_last_seen(start + Duration::from_secs(900), false);
    assert!(folder.files().is_empty(), "nothing new");
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Reconnecting);
    shell.keep_last_seen(start + Duration::from_secs(901), false);
    assert_eq!(folder.files().len(), 1, "the time of the loss");
    clear();
    shell.keep_last_seen(start + Duration::from_secs(999), false);
    assert!(folder.files().is_empty());
    shell.keep_last_seen(start + Duration::from_secs(1000), true);
    assert_eq!(folder.files().len(), 1, "only the one that is there");
}

#[cfg(unix)]
#[test]
fn only_this_person_can_read_it_and_nothing_is_left_beside_it() {
    use std::os::unix::fs::PermissionsExt;
    let (world, folder) = (shop(), Folder::new("private"));
    folder.seen(&world);
    folder.seen(&world);
    let files = folder.files();
    assert_eq!(files.len(), 2, "{files:?}");
    for file in files {
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

/// Devbox, with another layout.
fn devbox(change: impl Fn(&mut serde_json::Value)) -> EndpointSnapshot {
    let mut facts = shop()[1].facts();
    let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
    let mut layout = serde_json::to_value(&*shared.layout).unwrap();
    change(&mut layout);
    shared.layout = std::sync::Arc::new(apollo_layout::Layout::read(layout).unwrap());
    facts
}

#[test]
fn a_name_from_before_is_neither_written_nor_shown_for_what_is_here() {
    let (world, folder) = (shop(), Folder::new("name"));
    let renamed = devbox(|layout| {
        layout["workspaces"][0]["name"] = "Old shop".into();
        layout["workspaces"][0]["group"]["name"] = "Old shop".into();
        layout["workspaces"][0]["group"]["named_ms"] = 99.into();
    });
    let mut shell = folder.starts(&world);
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Online);
    shell.install_endpoint_snapshot(&id(1), 1, renamed.clone(), false);
    shell.keep_last_seen(std::time::Instant::now(), true);

    let mut shell = folder.starts(&world);
    let shown = words(&mut shell);
    assert!(shown.iter().any(|line| line.contains("Orders API")), "{shown:?}");
    assert!(!shown.iter().any(|line| line.contains("Old shop")), "{shown:?}");
    shell.keep_names_equal();
    assert_eq!(shell.layout_writes.take_waiting(), []);

    // Once it is back it says so itself, and then it counts.
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Online);
    shell.keep_names_equal();
    assert_eq!(shell.layout_writes.take_waiting(), []);
    shell.install_endpoint_snapshot(&id(1), 1, renamed, false);
    shell.keep_names_equal();
    let parts: Vec<_> = shell.layout_writes.take_waiting().into_iter().map(|(machine, _)| machine).collect();
    assert_eq!(parts, [id(0)]);
}

#[test]
fn what_was_seen_before_closes_and_joins_nothing_there() {
    let (world, folder) = (shop(), Folder::new("close"));
    folder.seen(&world);
    age(&folder, 5);
    let mut shell = folder.starts(&world);
    give(&mut shell, &world[..1]);
    lines_of(&mut shell);
    let home = (id(0), "w1".to_owned());
    let scope = super::super::close_plan::CloseScope::Space(home.clone());
    shell.request_space_close(scope, &mut ClientShellInput::default());
    let text = frame_rows(&shell.compose(120, 50).unwrap()).join("\n");
    for line in ["Runs on", "Needed you", "close on this computer "] {
        assert!(text.contains(line), "{line}: {text}");
    }
    shell.handle_input_bytes(b"\r");
    let machines: Vec<_> = shell.layout_writes.take_waiting().into_iter().map(|(machine, _)| machine).collect();
    assert_eq!(machines, [id(0)], "only what is here");
    shell.join_spaces(&home, &(id(1), "w1".into()), &mut ClientShellInput::default());
    assert_eq!(shell.layout_writes.take_waiting(), []);
}

fn lines_of(shell: &mut ClientShellState) {
    let frame = shell.compose(120, 50).unwrap();
    present_shell_test_frame(shell, frame);
}

#[test]
fn nothing_that_a_program_was_started_with_is_in_the_file() {
    let (world, folder) = (shop(), Folder::new("secrets"));
    let secret = |of: &str| format!("SENTINEL-{of}");
    let pane = |of: &str| {
        json!({
            "number": 1, "argv": ["run", secret(of)], "resume": {"argv": [secret(of)], "more": secret(of)},
            "app": {"mine": secret(of), "shows": {"core": "c", "view": "v", "more": secret(of)}},
            "plugin": {"plugin_id": secret(of), "entrypoint": secret(of)}, "more": secret(of),
        })
    };
    let mut seen = devbox(|layout| {
        let space = &mut layout["workspaces"][0];
        for of in ["more", "asked_for"] {
            space[of] = secret("space").into();
            space["tabs"][0][of] = secret("tab").into();
        }
        space["worktree"] = json!({
            "key": "k", "label": "l", "repo_root": "/r", "checkout_path": "/c", "is_linked_worktree": true,
            "more": secret("worktree"),
        });
        space["group"]["more"] = secret("mark").into();
        space["tabs"][0]["layout"]["more"] = secret("tree").into();
        (space["tabs"][0]["name"], space["tabs"][0]["automatic"]) = (secret("tab").into(), true.into());
        let (id, old) = space["tabs"][0]["panes"].as_object().unwrap().iter().next().unwrap();
        let (id, old) = (id.clone(), old.clone());
        let mut real = pane("pane");
        real["terminal"] = old["terminal"].clone();
        real["shown"] = json!({"core": "c", "view": "v", "more": secret("shown")});
        space["tabs"][0]["panes"][&id] = real;
        let place = space.clone();
        let mut detached = pane("detached");
        detached["terminal"] = "t90".into();
        layout["detached"] = json!([detached]);
        layout["pending"] = json!({"op": {"pane": "w1:p8", "since_ms": 1, "content": pane("start"), "more": secret("start")}});
        layout["closing"] = json!({"t91": {"since_ms": 1, "more": secret("closing")}});
        layout["ended"] = json!([{"terminal": "t92", "since_ms": 1, "more": secret("ended"), "place": {
            "pane": id, "workspace": place, "workspace_at": 0, "tab_at": 0,
        }}]);
        layout["moved"] = json!({"w1:p7": secret("moved")});
        layout["more"] = secret("layout").into();
    });
    let whole = serde_json::to_string(&seen).unwrap();
    for of in ["pane", "detached", "start", "closing", "ended", "shown", "mark", "tree", "worktree", "layout"] {
        assert!(whole.contains(&secret(of)), "the window has {of}");
    }
    let of_program = |agent: &mut ClientShellAgent| {
        agent.title = Some(secret("title"));
        agent.terminal_title = Some(secret("title"));
        agent.terminal_title_stripped = Some(secret("title"));
        agent.tokens = vec![("t".into(), secret("token"))];
        agent.state_labels = vec![("working".into(), secret("label"))];
    };
    seen.core.agents.iter_mut().for_each(of_program);
    seen.core.workspaces[0].tokens = vec![("t".into(), secret("token"))];
    seen.core.server_keybindings_toml = Some(secret("keys"));
    seen.core.config_diagnostic = Some(secret("config"));
    seen.core.worktree_directory = secret("folder");
    seen.core.tab_bar_right_separator = secret("bar");
    seen.core.panes[0].foreground_cwd = Some(secret("folder"));
    let facts = seen.session_facts.as_mut().unwrap();
    facts.from_far.iter_mut().for_each(|far| of_program(&mut far.agent));
    // A title becomes a name when nobody gave one, and then that of the tab.
    let titled = crate::api::schema::ShownNames { agent: secret("name"), short: secret("name"), given: false };
    facts.names.insert("w1:p1".into(), titled.clone());
    facts.names.insert("w1:p2".into(), titled);
    let given = crate::api::schema::ShownNames { agent: "Shop · Load test".into(), short: "Load test".into(), given: true };
    facts.names.insert(facts.from_far[0].agent.pane_id.clone(), given);
    let starter = crate::protocol::endpoint::Starter { id: "w1:p1".into(), name: secret("name") };
    facts.children.insert("t95".into(), starter);
    (seen.core.agents[0].name, seen.core.agents[0].display_agent) = (Some(secret("name")), Some(secret("kind")));
    (seen.core.tabs[0].label, seen.core.tabs[0].custom_label) = (secret("tab"), false);
    (seen.core.tabs[1].label, seen.core.tabs[1].custom_label) = ("My logs".into(), true);
    (seen.core.panes[0].label, seen.core.panes[1].label) = (Some(secret("name")), Some(secret("name")));
    facts.agent_details.insert("w1:p1".into(), crate::api::schema::AgentDetails { native_name: Some(secret("native")) });
    let detached = json!({
        "terminal_id": "t90", "agent_status": "idle", "cwd": secret("cwd"), "title": secret("title"),
        "native_session_name": secret("native"), "detached_at_unix_ms": 1,
    });
    facts.detached_agents = vec![serde_json::from_value(detached).unwrap()];
    facts.notice = Some(crate::protocol::endpoint::OwnNotice { number: 1, title: secret("notice"), why: secret("notice") });

    let mut shell = folder.starts(&world);
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Online);
    shell.install_endpoint_snapshot(&id(1), 1, seen, false);
    shell.keep_last_seen(std::time::Instant::now(), true);
    let files = folder.files();
    assert_eq!(files.len(), 1);
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(!text.contains("SENTINEL") && !text.contains("argv"), "{text}");
    let shown = words(&mut folder.starts(&world));
    for name in ["claude · repo", "Load test"] {
        assert!(shown.iter().any(|line| line.contains(name)), "{name}: {shown:?}");
    }
}

#[test]
fn a_file_of_the_form_before_goes_at_the_next_start() {
    let (world, folder) = (shop(), Folder::new("form"));
    folder.seen(&world);
    let machines = profiles(&world);
    let old = folder.0.join("local.machines").join(format!("{}.seen.json", machines[0].id));
    std::fs::write(&old, r#"{"version":2,"snapshot":{"argv":["SENTINEL"]}}"#).unwrap();
    folder.starts(&world).forget_removed_machines(&machines);
    assert!(!old.exists());
    assert_eq!(folder.files().len(), 2);
    assert!(folder.0.join("local.machines/.lock").exists(), "other windows wait at it");
}

#[test]
fn a_window_never_replaces_what_another_one_saw_later() {
    let (world, folder) = (shop(), Folder::new("later"));
    let (mut old, mut new) = (folder.starts(&world), folder.starts(&world));
    give(&mut old, &world);
    old.set_endpoint_status(&id(1), ClientEndpointStatus::Reconnecting);
    old.endpoints[1].away_since = Some(std::time::Instant::now() - std::time::Duration::from_secs(600));
    give(&mut new, &world);
    new.keep_last_seen(std::time::Instant::now(), true);
    let file = folder.files()[0].clone();
    let later = std::fs::read(&file).unwrap();
    old.keep_last_seen(std::time::Instant::now(), true);
    assert!(std::fs::read(&file).unwrap() == later, "it is ten minutes older");
    edit(&file, |file| file["seen_ms"] = (crate::app::local_unix_ms() + 3_600_000).into());
    let wrong = std::fs::read(&file).unwrap();
    new.keep_last_seen(std::time::Instant::now(), true);
    assert!(std::fs::read(&file).unwrap() != wrong, "a clock that was wrong holds nobody up");
}

#[test]
fn a_window_that_did_not_get_the_last_change_does_not_save_its_old_rows_over_it() {
    let (world, folder) = (shop(), Folder::new("stale"));
    let ago = |shell: &mut ClientShellState, seconds: u64| {
        let at = std::time::Instant::now() - std::time::Duration::from_secs(seconds);
        shell.endpoints[1].facts_received_at = Some(at);
    };
    let saved = || {
        let file = std::fs::read(&folder.files()[0]).unwrap();
        serde_json::from_slice::<serde_json::Value>(&file).unwrap()["came_ms"].as_u64().unwrap()
    };
    let (mut old, mut new) = (folder.starts(&world), folder.starts(&world));
    give(&mut old, &world);
    ago(&mut old, 30);
    give(&mut new, &world);
    new.keep_last_seen(std::time::Instant::now(), true);
    let newest = saved();
    old.keep_last_seen(std::time::Instant::now(), true);
    assert_eq!(saved(), newest, "both are there, and one has what came later");
    // Also long after that: it can have been stopped. But it says that the machine was there.
    let ago = |file: &mut serde_json::Value| {
        file["seen_ms"] = (file["seen_ms"].as_u64().unwrap() - 20_000).into();
        file["came_ms"] = (file["came_ms"].as_u64().unwrap() - 20_000).into();
    };
    edit(&folder.files()[0], ago);
    let seen = || {
        let file = std::fs::read(&folder.files()[0]).unwrap();
        serde_json::from_slice::<serde_json::Value>(&file).unwrap()["seen_ms"].as_u64().unwrap()
    };
    let before = seen();
    old.keep_last_seen(std::time::Instant::now(), true);
    assert!(saved() == newest - 20_000 && seen() >= before + 20_000);
}

#[test]
fn windows_that_write_at_once_leave_the_latest_and_whole() {
    let (world, folder) = (shop(), Folder::new("at-once"));
    folder.seen(&world);
    std::thread::scope(|scope| {
        for minutes in 0..6u64 {
            let folder = &folder;
            scope.spawn(move || {
                let world = shop();
                let mut shell = folder.starts(&world);
                give(&mut shell, &world);
                shell.set_endpoint_status(&id(1), ClientEndpointStatus::Reconnecting);
                let ago = std::time::Duration::from_secs(minutes * 60);
                shell.endpoints[1].away_since = Some(std::time::Instant::now() - ago);
                shell.endpoints[1].facts_received_at = shell.endpoints[1].away_since;
                shell.keep_last_seen(std::time::Instant::now(), true);
            });
        }
    });
    assert_eq!(folder.files().len(), 2);
    for file in folder.files() {
        let file: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let ago = crate::app::local_unix_ms() - file["seen_ms"].as_u64().unwrap();
        assert!(ago < 30_000, "{ago}");
    }
}

#[test]
fn a_write_that_did_not_work_is_tried_again_and_not_all_the_time() {
    use std::time::{Duration, Instant};
    let (world, folder) = (shop(), Folder::new("again"));
    let mut shell = folder.starts(&world);
    give(&mut shell, &world);
    let start = Instant::now();
    // A file is where the folder has to be.
    let blocked = folder.0.join("local.machines");
    std::fs::create_dir_all(&folder.0).unwrap();
    std::fs::write(&blocked, "").unwrap();
    shell.keep_last_seen(start, false);
    std::fs::remove_file(&blocked).unwrap();
    shell.keep_last_seen(start + Duration::from_secs(9), false);
    assert!(folder.files().is_empty(), "not at once");
    shell.keep_last_seen(start + Duration::from_secs(10), false);
    assert_eq!(folder.files().len(), 2, "nothing new came meanwhile");

    for file in folder.files() {
        std::fs::remove_file(file).unwrap();
    }
    shell.keep_last_seen(start + Duration::from_secs(500), false);
    assert!(folder.files().is_empty(), "it is saved");

    // Another window writes right now.
    let mut shell = folder.starts(&world);
    give(&mut shell, &world);
    let lock = std::fs::File::open(blocked.join(".lock")).unwrap();
    lock.lock().unwrap();
    shell.keep_last_seen(start, false);
    shell.keep_last_seen(start + Duration::from_secs(10), false);
    shell.keep_last_seen(start + Duration::from_secs(10), true);
    assert!(folder.files().is_empty());
    lock.unlock().unwrap();
    shell.keep_last_seen(start + Duration::from_secs(29), false);
    assert!(folder.files().is_empty(), "longer each time");
    shell.keep_last_seen(start + Duration::from_secs(60), false);
    assert_eq!(folder.files().len(), 2);
}
