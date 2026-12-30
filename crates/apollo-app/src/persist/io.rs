//! Reads the session that the server of v0.5.8 saved, for `apollo import`.

use std::io;
use std::path::{Path, PathBuf};

use super::snapshot::{parse_snapshot, snapshot_file_version, SessionSnapshot, SNAPSHOT_VERSION};

const SESSION_FILE: &str = "session.json";

#[derive(Default)]
pub(crate) struct SessionLoad {
    pub(crate) snapshot: Option<SessionSnapshot>,
    /// What is wrong with the file.
    pub(crate) diagnostic: Option<String>,
}

/// Reads the session that is saved in this folder, and changes nothing there.
pub(crate) fn read_saved(folder: &Path) -> SessionLoad {
    let path = folder.join(SESSION_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // An intentional clear leaves recovery copies. Never resurrect them here.
            return SessionLoad::default();
        }
        Err(err) => {
            tracing::error!(
                "cannot read the saved session; it stays as it is: {}",
                crate::logging::known(&err)
            );
            return SessionLoad {
                diagnostic: Some(format!(
                    "Could not read saved session {}: {err}.",
                    path.display()
                )),
                ..SessionLoad::default()
            };
        }
    };
    if let Ok(content) = std::str::from_utf8(&bytes) {
        if snapshot_file_version(content).is_some_and(|version| version > SNAPSHOT_VERSION) {
            tracing::error!("the saved session is of a newer apollo; it stays as it is");
            return SessionLoad {
                diagnostic: Some(format!(
                    "Saved session {} is of a newer Apollo version.",
                    path.display()
                )),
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
        match recovery_files(&directory) {
            Ok(files) => candidates.extend(files),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::debug!(
                    "cannot look for copies of the saved session: {}",
                    crate::logging::known(&err)
                )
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
        tracing::error!("the saved session is damaged; a copy of it is used");
        return SessionLoad {
            snapshot: Some(snapshot),
            diagnostic: Some(format!(
                "Read the saved session from {} because {} is corrupt.",
                candidate.display(),
                path.display()
            )),
        };
    }
    tracing::error!("the saved session is damaged, and there is no copy to use");
    SessionLoad {
        diagnostic: Some(format!(
            "Saved session {} is corrupt; no usable recovery copy was found.",
            path.display()
        )),
        ..SessionLoad::default()
    }
}

fn recovery_files(directory: &Path) -> io::Result<Vec<(u128, PathBuf)>> {
    // Recovery copies belong only to this session directory, never a linked directory.
    if !std::fs::symlink_metadata(directory)?.file_type().is_dir() {
        return Err(io::Error::other(
            "session recovery path is not a regular directory",
        ));
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            if let Some(timestamp) = entry.file_name().to_str().and_then(recovery_timestamp) {
                files.push((timestamp, entry.path()));
            }
        }
    }
    files.sort();
    Ok(files)
}

fn recovery_timestamp(name: &str) -> Option<u128> {
    let fields = name.strip_prefix("session-")?.strip_suffix(".json")?;
    let fields: Vec<_> = fields.split('-').collect();
    if fields.len() == 3
        && fields[0].len() == 39
        && fields
            .iter()
            .all(|field| !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit()))
    {
        fields[0].parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let folder = std::env::temp_dir().join(format!(
                "apollo-saved-{name}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn write(&self, content: &[u8]) {
            std::fs::write(self.0.join(SESSION_FILE), content).unwrap();
        }

        fn copy(&self, directory: &str, timestamp: u128, selected: usize) -> PathBuf {
            let directory = self.0.join(directory);
            std::fs::create_dir_all(&directory).unwrap();
            let path = directory.join(format!("session-{timestamp:039}-1-0.json"));
            std::fs::write(&path, saved(selected)).unwrap();
            path
        }

        fn selected(&self) -> Option<usize> {
            read_saved(&self.0)
                .snapshot
                .and_then(|snapshot| snapshot.active)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn saved(selected: usize) -> String {
        format!(r#"{{"version":3,"workspaces":[],"active":{selected},"selected":0}}"#)
    }

    #[test]
    fn a_damaged_file_gives_the_newest_usable_copy_and_stays_as_it_is() {
        let folder = Folder::new("damaged");
        folder.copy("session-snapshots", 10, 10);
        folder.copy("session-backups", 20, 20);
        let bad = folder.copy("session-snapshots", 30, 30);
        std::fs::write(bad, b"invalid snapshot").unwrap();
        let future = folder.copy("session-backups", 40, 40);
        std::fs::write(
            future,
            br#"{"version":999,"workspaces":[],"active":null,"selected":40}"#,
        )
        .unwrap();
        for original in [b"{broken json".as_slice(), b"invalid utf8 \xff".as_slice()] {
            folder.write(original);
            assert_eq!(folder.selected(), Some(20));
            assert_eq!(
                std::fs::read(folder.0.join(SESSION_FILE)).unwrap(),
                original
            );
        }
    }

    #[test]
    fn copies_are_ordered_by_their_time_then_by_their_path() {
        let folder = Folder::new("order");
        let backup = folder.copy("session-backups", 30, 1);
        let snapshot = folder.copy("session-snapshots", 30, 2);
        folder.write(b"broken");
        assert_eq!(
            folder.selected(),
            Some(if snapshot > backup { 2 } else { 1 })
        );
        folder.copy("session-backups", 31, 3);
        assert_eq!(folder.selected(), Some(3));
    }

    #[test]
    fn a_session_that_was_cleared_does_not_come_back_from_a_copy() {
        let folder = Folder::new("cleared");
        folder.copy("session-snapshots", 10, 10);
        assert_eq!(folder.selected(), None);
        assert!(read_saved(&folder.0).diagnostic.is_none());
    }

    #[test]
    fn a_file_of_a_newer_version_is_not_read() {
        let folder = Folder::new("newer");
        folder.copy("session-snapshots", 10, 10);
        folder.write(br#"{"version":999,"workspaces":[],"active":null,"selected":40}"#);
        let load = read_saved(&folder.0);
        assert!(load.snapshot.is_none() && load.diagnostic.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn links_and_folders_are_no_copies() {
        use std::os::unix::fs::symlink;

        let folder = Folder::new("links");
        let outside = Folder::new("outside");
        let there = outside.copy("copies", 99, 99);
        folder.copy("session-backups", 10, 10);
        let backups = folder.0.join("session-backups");
        symlink(&there, backups.join(format!("session-{:039}-1-0.json", 98))).unwrap();
        std::fs::create_dir(backups.join(format!("session-{:039}-1-0.json", 97))).unwrap();
        symlink(outside.0.join("copies"), folder.0.join("session-snapshots")).unwrap();
        folder.write(b"broken");
        assert_eq!(folder.selected(), Some(10));
    }
}
