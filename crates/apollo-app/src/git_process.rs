//! Runs git for a limited time: a repository on a disk that is gone never answers.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crate::place::{place, Ended, Run};

/// For what holds up a window or a start.
pub(crate) const QUESTION: Duration = Duration::from_secs(5);
/// For a question of somebody who waits for the answer.
pub(crate) const PATIENCE: Duration = Duration::from_secs(30);
/// For what goes through all commits or files.
pub(crate) const COUNT: Duration = Duration::from_secs(60);
/// For adding or removing a worktree, which can be large and can run hooks.
const WORK: Duration = Duration::from_secs(30 * 60);

pub(crate) fn too_late(limit: Duration) -> io::Error {
    let seconds = limit.as_secs();
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!("the repository does not answer: git was ended after {seconds} seconds"),
    )
}

/// Asks git something. It ends with this process. `args` don't depend on the current folder.
pub(crate) fn run(args: &[String], limit: Duration) -> io::Result<Ended> {
    run_as(args, limit, false)
}

/// Lets git change something. What its hooks left in the background goes on.
pub(crate) fn work(args: &[String]) -> io::Result<Ended> {
    run_as(args, WORK, true)
}

fn run_as(args: &[String], limit: Duration, keep_background: bool) -> io::Result<Ended> {
    let argv: Vec<&str> = std::iter::once("git")
        .chain(args.iter().map(String::as_str))
        .collect();
    let ended = place().run(&Run {
        argv: &argv,
        // What git says is compared with its English words.
        env: &[("LC_ALL", "C")],
        limit,
        keep_background,
        ..Run::default()
    })?;
    if ended.timed_out {
        return Err(too_late(limit));
    }
    Ok(ended)
}

/// Folders at which somebody still looks who was given up.
static SILENT: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Looks at files of the repository of a folder. `None` when its disk doesn't answer. That is
/// waited for once: until the disk answers, others are told at once.
pub(crate) fn look<T: Send + 'static>(
    folder: &Path,
    look: impl FnOnce(&Path) -> T + Send + 'static,
) -> Option<T> {
    look_for(folder, QUESTION, look)
}

fn look_for<T: Send + 'static>(
    folder: &Path,
    limit: Duration,
    look: impl FnOnce(&Path) -> T + Send + 'static,
) -> Option<T> {
    let silent = || SILENT.lock().unwrap_or_else(PoisonError::into_inner);
    if silent().contains(folder) {
        return None;
    }
    let (send, received) = std::sync::mpsc::channel();
    let place = folder.to_path_buf();
    std::thread::Builder::new()
        .name("apollo-git-look".into())
        .spawn(move || {
            let _ = send.send(look(&place));
            silent().remove(&place);
        })
        .ok()?;
    if let Ok(found) = received.recv_timeout(limit) {
        return Some(found);
    }
    let mut silent = silent();
    // It can have come just now, and then nobody takes the folder off the list.
    let found = received.try_recv().ok();
    if found.is_none() {
        silent.insert(folder.to_path_buf());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_does_not_answer_is_waited_for_once() {
        let folder = Path::new("/a/folder/of/this/test");
        let (answer, waits) = std::sync::mpsc::channel::<()>();
        let short = Duration::from_millis(50);
        assert_eq!(look_for(folder, short, move |_| waits.recv().is_ok()), None);
        let long = Duration::from_secs(600);
        assert_eq!(look_for(folder, long, |_| 1), None);
        assert_eq!(look_for(Path::new("/another"), long, |_| 2), Some(2));
        answer.send(()).unwrap();
        while look_for(folder, long, |_| 3).is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
