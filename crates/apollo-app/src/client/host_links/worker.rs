//! The only filesystem user of host links: a named thread that answers
//! whether queued paths exist, off the client frame path.

use std::path::PathBuf;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

/// Most answers sent back in one batch.
const BATCH_CAP: usize = 64;

/// Starts `apollo-link-stat`. Each batch of answers goes to `deliver`; the
/// thread ends when `deliver` returns false or every sender is dropped.
pub(crate) fn spawn(
    deliver: impl FnMut(Vec<(PathBuf, bool)>) -> bool + Send + 'static,
) -> std::io::Result<SyncSender<PathBuf>> {
    let (tx, rx) = sync_channel(super::cache::QUEUE_CAP);
    crate::thread_spawn::spawn_named("apollo-link-stat", move || run(rx, deliver))?;
    Ok(tx)
}

/// Delivers answers as `ClientLoopEvent::HostLinkPaths` on the client loop's
/// event channel; stops once the loop is gone.
pub(crate) fn loop_sender(
    events: tokio::sync::mpsc::Sender<crate::client::ClientLoopEvent>,
) -> impl FnMut(Vec<(PathBuf, bool)>) -> bool + Send + 'static {
    move |batch| {
        events
            .blocking_send(crate::client::ClientLoopEvent::HostLinkPaths(batch))
            .is_ok()
    }
}

fn run(rx: Receiver<PathBuf>, mut deliver: impl FnMut(Vec<(PathBuf, bool)>) -> bool) {
    while let Ok(first) = rx.recv() {
        let mut batch = vec![stat(first)];
        while batch.len() < BATCH_CAP {
            let Ok(path) = rx.try_recv() else { break };
            batch.push(stat(path));
        }
        if !deliver(batch) {
            return;
        }
    }
}

fn stat(path: PathBuf) -> (PathBuf, bool) {
    let exists = std::fs::symlink_metadata(&path).is_ok();
    (path, exists)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_sender_delivers_host_link_paths_on_the_client_channel() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let paths = spawn(loop_sender(tx)).unwrap();
        let missing = std::env::temp_dir().join("apollo-link-stat-surely-missing-0");
        paths.send(missing.clone()).unwrap();
        let event = rx.blocking_recv().expect("loop event");
        let crate::client::ClientLoopEvent::HostLinkPaths(batch) = event else {
            panic!("expected HostLinkPaths");
        };
        assert_eq!(batch, vec![(missing, false)]);
    }

    #[test]
    fn worker_reports_existence_on_a_temp_dir() {
        let dir = std::env::temp_dir().join(format!(
            "apollo-link-stat-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let present = dir.join("notes.txt");
        std::fs::write(&present, "x").unwrap();
        let missing = dir.join("missing.txt");

        let (results_tx, results_rx) = std::sync::mpsc::channel();
        let paths = spawn(move |batch| results_tx.send(batch).is_ok()).unwrap();
        paths.send(present.clone()).unwrap();
        paths.send(missing.clone()).unwrap();
        let mut seen = Vec::new();
        while seen.len() < 2 {
            seen.extend(
                results_rx
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .expect("worker result"),
            );
        }
        seen.sort();
        let mut expected = vec![(present, true), (missing, false)];
        expected.sort();
        assert_eq!(seen, expected);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
