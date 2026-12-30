use std::io::Write;
use std::path::{Path, PathBuf};

use tracing::warn;

use super::snapshot::{
    parse_history_snapshot, parse_snapshot, snapshot_file_version, SessionHistorySnapshot,
    SessionSnapshot, SNAPSHOT_VERSION,
};

const SESSION_FILE: &str = "session.json";

pub(super) fn session_path() -> PathBuf {
    crate::session::data_dir().join(SESSION_FILE)
}

fn session_history_path() -> PathBuf {
    crate::session::data_dir().join("session-history.json")
}

// Follow symlinks manually so a write through a (possibly dangling) symlink
// lands on the target. `fs::canonicalize` requires the target to exist, which
// excludes the dangling-symlink case stow users hit on the very first save.
fn resolve_write_target(path: &Path) -> std::io::Result<PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..16 {
        let meta = match std::fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(_) => return Ok(current),
        };
        if !meta.file_type().is_symlink() {
            return Ok(current);
        }
        let link = std::fs::read_link(&current)?;
        current = if link.is_absolute() {
            link
        } else {
            current
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(link)
        };
    }
    Ok(current)
}

pub(super) fn save_to_path(path: &Path, snapshot: &SessionSnapshot) -> std::io::Result<()> {
    save_json_to_path(path, snapshot)
}

fn save_json_to_path<T: serde::Serialize>(path: &Path, snapshot: &T) -> std::io::Result<()> {
    let target = resolve_write_target(path)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(snapshot)?;
    let tmp_path = target.with_extension("json.tmp");
    let mut temporary = std::fs::File::create(&tmp_path)?;
    // A rename can survive a hard crash before unflushed file contents reach disk.
    let result = temporary
        .write_all(json.as_bytes())
        .and_then(|()| temporary.sync_all());
    drop(temporary);
    if let Err(err) = result.and_then(|()| crate::platform::replace_file(&tmp_path, &target)) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    crate::platform::sync_parent_directory(target.parent().unwrap_or_else(|| Path::new(".")))
}

pub(super) fn save_history_to_path(
    path: &Path,
    history: Option<&SessionHistorySnapshot>,
) -> std::io::Result<()> {
    match history {
        Some(history) => save_json_to_path(path, history),
        None => clear_path(path),
    }
}

pub(super) fn clear_path(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

pub fn clear_history() {
    let path = session_history_path();
    if let Err(err) = clear_path(&path) {
        crate::logging::session_clear_failed(&path, &err.to_string());
    }
}

/// Loading a recovery copy does not mean the primary was accepted for replacement.
#[derive(Default)]
pub(crate) struct SessionLoad {
    pub(crate) snapshot: Option<SessionSnapshot>,
    pub(crate) protect_unloaded: bool,
    pub(crate) writes_blocked: bool,
    pub(crate) diagnostic: Option<String>,
}

#[cfg(test)]
pub fn load() -> Option<SessionSnapshot> {
    load_with_provenance().snapshot
}

pub(crate) fn load_with_provenance() -> SessionLoad {
    read_saved(&crate::session::data_dir())
}

/// Reads the session that is saved in this folder, and changes nothing there.
pub(crate) fn read_saved(folder: &Path) -> SessionLoad {
    let path = folder.join(SESSION_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            tracing::info!(
                event = "persist.restore", subsystem = "persist", outcome = "missing",
                path = %path.display(), "session file is missing"
            );
            // An intentional clear leaves recovery copies. Never resurrect them here.
            return SessionLoad {
                protect_unloaded: true,
                ..SessionLoad::default()
            };
        }
        Err(err) => {
            warn!(
                event = "persist.restore", subsystem = "persist", outcome = "read_error",
                path = %path.display(), err = %err, "failed to read session file; session writes disabled"
            );
            return SessionLoad {
                protect_unloaded: true,
                writes_blocked: true,
                diagnostic: Some(format!("Could not read saved session {}: {err}. Session saves are disabled until restart.", path.display())),
                ..SessionLoad::default()
            };
        }
    };
    if let Ok(content) = std::str::from_utf8(&bytes) {
        if snapshot_file_version(content).is_some_and(|version| version > SNAPSHOT_VERSION) {
            warn!(
                event = "persist.restore", subsystem = "persist", outcome = "unsupported_version",
                path = %path.display(), supported = SNAPSHOT_VERSION,
                "session file is from a newer apollo version; session writes disabled"
            );
            return SessionLoad {
                protect_unloaded: true,
                writes_blocked: true,
                diagnostic: Some(format!("Saved session {} needs a newer Apollo version. Recovery and session saves are disabled to prevent a downgrade.", path.display())),
                ..SessionLoad::default()
            };
        }
        if let Ok(snapshot) = parse_snapshot(content) {
            return SessionLoad {
                snapshot: Some(snapshot),
                ..SessionLoad::default()
            };
        }
    }
    let mut candidates = Vec::new();
    for directory in ["session-snapshots", "session-backups"] {
        let directory = path.with_file_name(directory);
        match super::writer::recovery_files(&directory) {
            Ok(files) => candidates.extend(files),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                warn!(event = "persist.restore", subsystem = "persist", outcome = "recovery_read_error", path = %directory.display(), err = %err, "cannot inspect session recovery directory")
            }
        }
    }
    candidates.sort();
    for (_, candidate) in candidates.into_iter().rev() {
        let Ok(content) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let Ok(snapshot) = parse_snapshot(&content) else {
            continue;
        };
        warn!(event = "persist.restore", subsystem = "persist", outcome = "recovered",
            path = %path.display(), recovery_path = %candidate.display(),
            "restored saved session from recovery copy; corrupt primary remains protected");
        return SessionLoad {
            snapshot: Some(snapshot),
            protect_unloaded: true,
            writes_blocked: false,
            diagnostic: Some(format!("Recovered saved session from {} because {} is corrupt. The corrupt primary will be preserved before replacement.", candidate.display(), path.display())),
        };
    }
    warn!(event = "persist.restore", subsystem = "persist", outcome = "parse_error",
        path = %path.display(), "saved session is corrupt and no usable recovery copy was found");
    SessionLoad {
        protect_unloaded: true,
        diagnostic: Some(format!("Saved session {} is corrupt; no usable recovery copy was found. The original will be preserved before replacement.", path.display())),
        ..SessionLoad::default()
    }
}

pub fn load_history() -> Option<SessionHistorySnapshot> {
    let path = session_history_path();
    if !path.exists() {
        return None;
    }
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(err) => {
            warn!(err = %err, "failed to read session history file");
            return None;
        }
    };
    match parse_history_snapshot(&content) {
        Ok(snapshot) => Some(snapshot),
        Err(err) => {
            if let Some(version) = snapshot_file_version(&content) {
                if version > SNAPSHOT_VERSION {
                    warn!(
                        file_version = version,
                        supported = SNAPSHOT_VERSION,
                        "session history file is from a newer apollo version, ignoring"
                    );
                    return None;
                }
            }
            warn!(err = %err, "failed to parse session history file, ignoring");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::snapshot::{
        PaneHistorySnapshot, TabHistorySnapshot, WorkspaceHistorySnapshot,
    };

    fn temp_session_path(name: &str) -> PathBuf {
        let unique = format!(
            "apollo-session-tests-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        std::env::temp_dir().join(unique).join("session.json")
    }

    fn temp_session_paths(name: &str) -> (PathBuf, PathBuf) {
        let session = temp_session_path(name);
        let history = session.with_file_name("session-history.json");
        (session, history)
    }

    fn empty_snapshot() -> SessionSnapshot {
        SessionSnapshot {
            version: SNAPSHOT_VERSION,
            workspaces: vec![],
            detached_agents: vec![],
            active: None,
            selected: 0,
            sidebar_width: Some(26),
            sidebar_section_split: Some(0.5),
            collapsed_space_keys: std::collections::HashSet::new(),
        }
    }

    fn history_snapshot(secret: &str) -> SessionHistorySnapshot {
        SessionHistorySnapshot {
            version: SNAPSHOT_VERSION,
            layout_fingerprint: None,
            workspaces: vec![WorkspaceHistorySnapshot {
                tabs: vec![TabHistorySnapshot {
                    panes: std::collections::HashMap::from([(
                        0,
                        PaneHistorySnapshot {
                            ansi: secret.to_string(),
                            lines: 1,
                        },
                    )]),
                }],
            }],
            detached_agents: std::collections::HashMap::new(),
        }
    }

    struct RecoveryFixture {
        root: PathBuf,
        previous_config: Option<std::ffi::OsString>,
        previous_session: Option<std::ffi::OsString>,
    }

    impl RecoveryFixture {
        fn new() -> Self {
            let root = temp_session_path("restart63")
                .parent()
                .unwrap()
                .to_path_buf();
            std::fs::create_dir_all(&root).unwrap();
            let previous_config = std::env::var_os("XDG_CONFIG_HOME");
            let previous_session = std::env::var_os(crate::session::SESSION_ENV_VAR);
            std::env::set_var("XDG_CONFIG_HOME", &root);
            std::env::set_var(crate::session::SESSION_ENV_VAR, "restart63-current");
            std::fs::create_dir_all(session_path().parent().unwrap()).unwrap();
            Self {
                root,
                previous_config,
                previous_session,
            }
        }

        fn candidate(&self, directory: &str, timestamp: u128, selected: usize) -> PathBuf {
            let path = session_path()
                .with_file_name(directory)
                .join(format!("session-{timestamp:039}-1-0.json"));
            let mut snapshot = empty_snapshot();
            snapshot.selected = selected;
            save_to_path(&path, &snapshot).unwrap();
            path
        }
    }

    impl Drop for RecoveryFixture {
        fn drop(&mut self) {
            for (name, value) in [
                ("XDG_CONFIG_HOME", self.previous_config.take()),
                (
                    crate::session::SESSION_ENV_VAR,
                    self.previous_session.take(),
                ),
            ] {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn restart63_corrupt_and_invalid_utf8_primary_recover_newest_valid_candidate() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let fixture = RecoveryFixture::new();
        fixture.candidate("session-snapshots", 10, 10);
        let expected = fixture.candidate("session-backups", 20, 20);
        let bad = fixture.candidate("session-snapshots", 30, 30);
        std::fs::write(bad, b"invalid snapshot").unwrap();
        let future = fixture.candidate("session-backups", 40, 40);
        std::fs::write(
            future,
            br#"{"version":999,"workspaces":[],"active":null,"selected":40}"#,
        )
        .unwrap();
        for original in [b"{broken json".as_slice(), b"invalid utf8 \xff".as_slice()] {
            std::fs::write(session_path(), original).unwrap();
            let recovered = load().expect("recover valid saved layout after primary corruption");
            assert_eq!(recovered.selected, 20);
            assert_eq!(
                std::fs::read(session_path()).unwrap(),
                original,
                "load never replaces corrupt bytes"
            );
            assert!(expected.exists());
        }
    }

    #[test]
    fn restart63_recovery_orders_both_directories_by_timestamp_then_path() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let fixture = RecoveryFixture::new();
        let backup = fixture.candidate("session-backups", 30, 1);
        let snapshot = fixture.candidate("session-snapshots", 30, 2);
        std::fs::write(session_path(), b"broken").unwrap();
        let expected = if snapshot > backup { 2 } else { 1 };
        assert_eq!(
            load().expect("matching recovery candidates").selected,
            expected
        );
        fixture.candidate("session-backups", 31, 3);
        assert_eq!(
            load().unwrap().selected,
            3,
            "timestamp outranks directory name"
        );
    }

    #[test]
    fn restart63_recovery_never_resurrects_clear_or_crosses_named_session() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let fixture = RecoveryFixture::new();
        fixture.candidate("session-snapshots", 10, 10);
        std::fs::write(session_path(), b"broken").unwrap();
        assert_eq!(load().expect("current named session recovers").selected, 10);
        std::fs::remove_file(session_path()).unwrap();
        assert!(
            load().is_none(),
            "intentional clear must not resurrect backups"
        );
        std::env::set_var(crate::session::SESSION_ENV_VAR, "restart63-other");
        std::fs::create_dir_all(session_path().parent().unwrap()).unwrap();
        std::fs::write(session_path(), b"broken other session").unwrap();
        assert!(
            load().is_none(),
            "another named session's backups are not candidates"
        );
        std::env::remove_var(crate::session::SESSION_ENV_VAR);
        std::fs::write(session_path(), b"broken default session").unwrap();
        assert!(
            load().is_none(),
            "default session cannot recover from named-session backups"
        );
    }

    #[cfg(unix)]
    #[test]
    fn restart63_recovery_skips_symlink_files_directories_and_nonregular_candidates() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let fixture = RecoveryFixture::new();
        fixture.candidate("session-backups", 10, 10);
        let external = fixture.root.join("outside-candidate-directory");
        std::fs::create_dir(&external).unwrap();
        let mut other = empty_snapshot();
        other.selected = 99;
        let external_file = external.join(format!("session-{:039}-1-0.json", 99));
        save_to_path(&external_file, &other).unwrap();
        let linked = session_path()
            .with_file_name("session-backups")
            .join(format!("session-{:039}-1-0.json", 98));
        std::os::unix::fs::symlink(&external_file, linked).unwrap();
        std::fs::create_dir(
            session_path()
                .with_file_name("session-backups")
                .join(format!("session-{:039}-1-0.json", 97)),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            &external,
            session_path().with_file_name("session-snapshots"),
        )
        .unwrap();
        std::fs::write(session_path(), b"broken").unwrap();
        assert_eq!(
            load()
                .expect("regular local backup remains usable")
                .selected,
            10
        );
    }

    #[test]
    fn save_to_paths_writes_pane_history_only_to_history_file() {
        let (session_path, history_path) = temp_session_paths("split-history");

        save_to_path(&session_path, &empty_snapshot()).unwrap();
        save_history_to_path(&history_path, Some(&history_snapshot("split-secret"))).unwrap();

        let session = std::fs::read_to_string(&session_path).unwrap();
        let history = std::fs::read_to_string(&history_path).unwrap();
        assert!(!session.contains("split-secret"));
        assert!(!session.contains("history"));
        assert!(history.contains("split-secret"));
    }

    #[cfg(windows)]
    #[test]
    fn failed_replacement_preserves_saved_files_and_retries() {
        use std::os::windows::fs::OpenOptionsExt;

        let (session_path, history_path) = temp_session_paths("failed-replacement");
        save_to_path(&session_path, &empty_snapshot()).unwrap();
        save_history_to_path(&history_path, Some(&history_snapshot("old history"))).unwrap();

        for path in [&session_path, &history_path] {
            let original = std::fs::read(path).unwrap();
            let locked = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
                .open(path)
                .unwrap();
            let mut changed = empty_snapshot();
            changed.selected = 7;
            let save = || {
                if path == &session_path {
                    save_to_path(path, &changed)
                } else {
                    save_history_to_path(path, Some(&history_snapshot("new history")))
                }
            };
            assert!(save().is_err());
            assert_eq!(std::fs::read(path).unwrap(), original);
            assert!(!path.with_extension("json.tmp").exists());

            drop(locked);
            save().unwrap();
            assert!(!path.with_extension("json.tmp").exists());
        }

        assert_eq!(
            parse_snapshot(&std::fs::read_to_string(&session_path).unwrap())
                .unwrap()
                .selected,
            7
        );
        let history = std::fs::read_to_string(&history_path).unwrap();
        assert!(history.contains("new history"));
        assert!(!history.contains("old history"));
        std::fs::remove_dir_all(session_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn save_to_paths_removes_stale_history_when_history_is_disabled() {
        let (session_path, history_path) = temp_session_paths("clear-history");
        save_to_path(&session_path, &empty_snapshot()).unwrap();
        save_history_to_path(&history_path, Some(&history_snapshot("stale-secret"))).unwrap();

        save_history_to_path(&history_path, None).unwrap();

        assert!(session_path.exists());
        assert!(!history_path.exists());
    }

    #[test]
    fn clear_path_removes_existing_session_file() {
        let path = temp_session_path("clear-existing");
        save_to_path(&path, &empty_snapshot()).unwrap();

        clear_path(&path).unwrap();

        assert!(!path.exists());
    }

    #[test]
    fn clear_path_ignores_missing_session_file() {
        let path = temp_session_path("clear-missing");

        clear_path(&path).unwrap();

        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn save_to_path_preserves_existing_symlink() {
        let target = temp_session_path("symlink-target");
        let link = target.with_file_name("link.json");
        save_to_path(&target, &empty_snapshot()).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let mut snap = empty_snapshot();
        snap.selected = 7;
        save_to_path(&link, &snap).unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        let parsed = parse_snapshot(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(parsed.selected, 7);
    }

    #[cfg(unix)]
    #[test]
    fn save_to_path_writes_through_dangling_symlink() {
        let target = temp_session_path("dangling-target");
        let link = target.with_file_name("link.json");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        save_to_path(&link, &empty_snapshot()).unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(target.exists());
    }

    #[cfg(unix)]
    #[test]
    fn save_to_path_resolves_relative_symlink() {
        let session = temp_session_path("relative-symlink");
        let dir = session.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        let target = dir.join("real.json");
        let link = dir.join("link.json");
        std::os::unix::fs::symlink("real.json", &link).unwrap();

        save_to_path(&link, &empty_snapshot()).unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(target.exists());
    }
}
