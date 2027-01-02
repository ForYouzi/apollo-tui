//! What a window shows of a machine that is away when it starts.

use super::by_space::{by_workspace_with, give, id, profiles, shop, words, Machine};
use super::*;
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
    let look = shell.look_at_layouts();
    let fresh: Vec<_> = look.sources().iter().map(|source| source.fresh).collect();
    assert_eq!(fresh, [true, false, false], "no name, close or move takes one of these");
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
    for (field, value) in [("version", serde_json::json!(2)), ("target", "you@other".into()), ("session", "other".into())] {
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
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("Shop") && !text.contains("keybindings_toml\":\""), "{text}");
    }
}
