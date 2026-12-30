//! Runs git for a limited time: a repository on a disk that is gone never answers.

use std::collections::BTreeSet;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};

/// For what holds up a window or a start.
pub(crate) const QUESTION: Duration = Duration::from_secs(5);
/// For a question of somebody who waits for the answer.
pub(crate) const PATIENCE: Duration = Duration::from_secs(30);
/// For what goes through all commits or files.
pub(crate) const COUNT: Duration = Duration::from_secs(60);
/// For adding or removing a worktree, which can be large and can run hooks.
pub(crate) const WORK: Duration = Duration::from_secs(30 * 60);

/// How much longer core may take to say how it went.
const ANSWER: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub(crate) struct Output {
    /// `None` when a signal ended it.
    pub(crate) code: Option<i32>,
    pub(crate) stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Output {
    pub(crate) fn success(&self) -> bool {
        self.code == Some(0)
    }

    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_owned()
    }

    /// Why git failed, in its own words if it has some. `what` names the call.
    pub(crate) fn failure(&self, what: &str) -> String {
        let said = String::from_utf8_lossy(&self.stderr).trim().to_owned();
        let said = if said.is_empty() { self.text() } else { said };
        match self.code {
            _ if !said.is_empty() => said,
            Some(code) => format!("{what} failed with exit code {code}"),
            None => format!("{what} was ended by a signal"),
        }
    }
}

fn too_late(limit: Duration) -> io::Error {
    let seconds = limit.as_secs();
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!("the repository does not answer: git was ended after {seconds} seconds"),
    )
}

/// Runs git, which ends with this process. `args` don't depend on the current folder.
pub(crate) fn run(args: &[String], limit: Duration) -> io::Result<Output> {
    let Some(core) = crate::core::active() else {
        return run_here(command(args), limit);
    };
    let environment: serde_json::Map<String, Value> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .chain([ENGLISH.map(str::to_owned).into()])
        .map(|(name, value)| (name, json!(value)))
        .collect();
    let argv: Vec<&str> = std::iter::once("git")
        .chain(args.iter().map(String::as_str))
        .collect();
    let params = json!({"argv": argv, "env": environment, "timeout": limit.as_secs()});
    let ended = core.call_for("machine.exec", params, limit + ANSWER)?;
    if ended["timed_out"] == true {
        return Err(too_late(limit));
    }
    let bytes = |name: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(ended[name].as_str().unwrap_or_default())
            .map_err(io::Error::other)
    };
    Ok(Output {
        code: ended["code"].as_i64().and_then(|code| code.try_into().ok()),
        stdout: bytes("stdout")?,
        stderr: bytes("stderr")?,
    })
}

/// What git says is compared with its English words.
const ENGLISH: [&str; 2] = ["LC_ALL", "C"];

fn command(args: &[String]) -> std::process::Command {
    let mut command = crate::noninteractive_process::command("git");
    command.args(args).env(ENGLISH[0], ENGLISH[1]);
    command
}

/// The same without core.
fn run_here(mut command: std::process::Command, limit: Duration) -> io::Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (stdout, stderr) = (read(child.stdout.take()), read(child.stderr.take()));
    let deadline = Instant::now() + limit;
    let mut pause = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            // One that waits for a disk may not end; nobody waits for it.
            let _ = child.try_wait();
            return Err(too_late(limit));
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(20));
    };
    let rest = || {
        deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_secs(1))
    };
    let late = |_| too_late(limit);
    Ok(Output {
        code: status.code(),
        stdout: stdout.recv_timeout(rest()).map_err(late)?,
        stderr: stderr.recv_timeout(rest()).map_err(late)?,
    })
}

fn read(pipe: Option<impl Read + Send + 'static>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (send, received) = std::sync::mpsc::channel();
    if let Some(mut pipe) = pipe {
        let _ = crate::thread_spawn::spawn_named("apollo-git-output", move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            let _ = send.send(bytes);
        });
    }
    received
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell(line: &str) -> std::process::Command {
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", line]);
        command
    }

    #[test]
    fn a_program_that_does_not_end_is_ended() {
        let begun = Instant::now();
        let error = run_here(shell("exec sleep 60"), Duration::from_millis(100)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(begun.elapsed() < Duration::from_secs(20));
    }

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

    #[test]
    fn a_long_output_and_a_failure_come_whole() {
        let line = "i=0; while [ $i -lt 20000 ]; do echo 0123456789; i=$((i+1)); done; \
                    echo wrong >&2; exit 3";
        let output = run_here(shell(line), Duration::from_secs(60)).unwrap();
        assert_eq!((output.code, output.stdout.len()), (Some(3), 220_000));
        assert_eq!(output.failure("git"), "wrong");
        assert!(!output.success());
    }
}
