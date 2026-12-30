//! Runs this program's own machine commands beside the window, so setup never
//! draws over it and one dropped handle stops everything the setup started.
use crate::start_program::StartProgram as _;
use super::events::{ClientEndpointEvents, ClientLoopEvent};
use crate::remote::{SetupInput, SetupStep, SshDefaults};
use std::io::{BufRead as _, BufReader, Read as _};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a canceled setup may take to stop its own children.
const STOP_GRACE: Duration = Duration::from_secs(3);
/// One step is a line of JSON with bounded text; more is not from Apollo.
const MAX_STEP_BYTES: u64 = 64 * 1024;

pub(super) enum MachineEvent {
    /// Hosts from the SSH files, for the command palette.
    Hosts(Vec<String>),
    Step(u64, SetupStep),
    /// What OpenSSH fills in for the host in the form.
    Defaults(SshDefaults),
    /// The end of [`change`].
    Changed(u64, Result<(), String>),
    /// An agent could not be started on a machine.
    LaunchFailed(String),
}

/// A running setup. Dropping it cancels the setup.
pub(super) struct Setup {
    /// A thread writes, so a full pipe cannot stop the window.
    input: Option<mpsc::Sender<SetupInput>>,
    child: Option<Arc<Mutex<Running>>>,
}

struct Running {
    child: Child,
    session: crate::platform::SeparateSession,
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Setup")
    }
}

impl Setup {
    /// `id` marks this setup's events, so a late one cannot reach the next box.
    pub(super) fn start(
        id: u64,
        arguments: &[&str],
        events: &ClientEndpointEvents,
    ) -> std::io::Result<Self> {
        #[cfg(test)]
        if recorded::is_on() {
            recorded::add(format!("start {}", arguments.join(" ")));
            return Ok(Self {
                input: None,
                child: None,
            });
        }
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg("machine")
            .args(arguments)
            .args(["--progress", "json"]);
        Self::spawn(id, command, events)
    }

    fn spawn(
        id: u64,
        mut command: Command,
        events: &ClientEndpointEvents,
    ) -> std::io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let (mut child, session) = crate::platform::spawn_separate_session(&mut command)?;
        let pipes = child.stdin.take().zip(child.stdout.take());
        let child = Arc::new(Mutex::new(Running { child, session }));
        let (input, answers) = mpsc::channel::<SetupInput>();
        let setup = Self {
            input: Some(input),
            child: Some(Arc::clone(&child)),
        };
        let (mut stdin, output) =
            pipes.ok_or_else(|| std::io::Error::other("the setup has no pipes"))?;
        crate::thread_spawn::spawn_named("apollo-machine-answers", move || {
            // A failed write means that the setup ended; its last step says why.
            for answer in answers {
                if answer.send(&mut stdin).is_err() {
                    break;
                }
            }
        })?;
        let events = events.clone();
        crate::thread_spawn::spawn_named("apollo-machine-setup", move || {
            let mut ended = false;
            let mut lines = BufReader::new(output);
            let mut line = String::new();
            loop {
                line.clear();
                match lines
                    .by_ref()
                    .take(MAX_STEP_BYTES)
                    .read_line(&mut line)
                {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let Ok(step) = serde_json::from_str::<SetupStep>(&line) else {
                    break;
                };
                ended |= matches!(step, SetupStep::Saved { .. } | SetupStep::Failed { .. });
                if events
                    .blocking_send(ClientLoopEvent::Machine(MachineEvent::Step(id, step)))
                    .is_err()
                {
                    break;
                }
            }
            stop(&child);
            if !ended {
                let step = SetupStep::Failed {
                    message: "The setup stopped unexpectedly.".into(),
                    hint: None,
                };
                let _ = events.blocking_send(ClientLoopEvent::Machine(MachineEvent::Step(id, step)));
            }
        })?;
        Ok(setup)
    }

    pub(super) fn send(&mut self, input: SetupInput) {
        #[cfg(test)]
        if self.child.is_none() {
            return recorded::input(&input);
        }
        if let Some(pipe) = &self.input {
            let _ = pipe.send(input);
        }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        #[cfg(test)]
        if self.child.is_none() {
            recorded::add("closed".into());
        }
        // Closing the input asks the setup to stop and to remove its files.
        self.input = None;
        if let Some(child) = self.child.take() {
            let waiter = crate::thread_spawn::spawn_named("apollo-machine-stop", {
                let child = Arc::clone(&child);
                move || stop(&child)
            });
            if waiter.is_err() {
                kill(&child);
            }
        }
    }
}

/// Waits a moment for the setup to end by itself, then ends its whole session.
fn stop(child: &Mutex<Running>) {
    let deadline = Instant::now() + STOP_GRACE;
    while Instant::now() < deadline {
        match child.lock().map(|mut running| running.child.try_wait()) {
            Ok(Ok(None)) => std::thread::sleep(Duration::from_millis(20)),
            _ => return,
        }
    }
    kill(child);
}

fn kill(child: &Mutex<Running>) {
    if let Ok(mut running) = child.lock() {
        let Running { child, session } = &mut *running;
        // Not reaped yet, so its process ID cannot belong to anyone else.
        if matches!(child.try_wait(), Ok(None)) {
            session.kill(child);
            let _ = child.wait();
        }
    }
}

/// Reads the SSH files away from the window's thread.
pub(super) fn load_hosts(events: &ClientEndpointEvents) {
    let events = events.clone();
    let _ = crate::thread_spawn::spawn_named("apollo-ssh-hosts", move || {
        let Ok(home) = crate::integration::home_dir() else {
            return;
        };
        let hosts = crate::remote::ssh_hosts(&home.join(".ssh"), &home);
        let _ = events.blocking_send(ClientLoopEvent::Machine(MachineEvent::Hosts(hosts)));
    });
}

/// Asks `ssh` which user and port it would use for `host`.
pub(super) fn load_defaults(host: &str, events: &ClientEndpointEvents) {
    #[cfg(test)]
    if recorded::is_on() {
        return;
    }
    let (host, events) = (host.to_owned(), events.clone());
    let _ = crate::thread_spawn::spawn_named("apollo-ssh-defaults", move || {
        if let Some(defaults) = crate::remote::ssh_defaults(&host) {
            let event = MachineEvent::Defaults(defaults);
            let _ = events.blocking_send(ClientLoopEvent::Machine(event));
        }
    });
}

/// Changes the saved list with `apollo machine <arguments>`. It needs no connection.
pub(super) fn change(id: u64, arguments: &[&str], events: &ClientEndpointEvents) {
    #[cfg(test)]
    if recorded::is_on() {
        return recorded::add(arguments.join(" "));
    }
    let arguments = arguments.iter().map(|&arg| arg.to_owned()).collect::<Vec<_>>();
    run(events, move || {
        let mut all = vec!["machine"];
        all.extend(arguments.iter().map(String::as_str));
        MachineEvent::Changed(id, output(&all).map(|_| ()))
    });
}

/// Starts `kind` in `pane`, or in a new tab when no pane is free.
pub(super) fn launch(
    profile: &str,
    label: &str,
    kind: &'static str,
    name: String,
    pane: Option<String>,
    events: &ClientEndpointEvents,
) {
    #[cfg(test)]
    if recorded::is_on() {
        return recorded::add(format!("launch {profile} {kind} {name} {pane:?}"));
    }
    let (profile, label) = (profile.to_owned(), label.to_owned());
    let sender = events.clone();
    let _ = crate::thread_spawn::spawn_named("apollo-machine-launch", move || {
        let machine = ["--machine", &profile];
        let pane = pane.map_or_else(
            || {
                let created = output(&[&machine[..], &["tab", "create", "--focus"]].concat())?;
                serde_json::from_str::<serde_json::Value>(&created)
                    .ok()
                    .and_then(|reply| {
                        Some(reply.pointer("/result/root_pane/pane_id")?.as_str()?.into())
                    })
                    .ok_or_else(|| "no new tab was opened".to_owned())
            },
            Ok,
        );
        let started = pane.and_then(|pane: String| {
            let start = ["agent", "start", &name, "--kind", kind, "--pane", &pane];
            output(&[&machine[..], &start[..]].concat())
        });
        if let Err(error) = started {
            let message = format!("Could not start {kind} on {label}: {error}");
            let _ = sender.blocking_send(ClientLoopEvent::Machine(MachineEvent::LaunchFailed(
                crate::remote::shown_text(&message),
            )));
        }
    });
}

fn run(events: &ClientEndpointEvents, work: impl FnOnce() -> MachineEvent + Send + 'static) {
    let events = events.clone();
    let _ = crate::thread_spawn::spawn_named("apollo-machine", move || {
        let _ = events.blocking_send(ClientLoopEvent::Machine(work()));
    });
}

/// Runs this program and returns what it printed, or the reason it failed.
fn output(arguments: &[&str]) -> Result<String, String> {
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    command.args(arguments).stdin(Stdio::null());
    crate::platform::configure_background_command(&mut command);
    let output = command.stderr(Stdio::piped()).start_and_read().map_err(|error| error.to_string())?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if output.status.success() {
        return Ok(text(&output.stdout));
    }
    let error = text(&output.stderr);
    Err(if error.is_empty() {
        output.status.to_string()
    } else {
        error
    })
}

/// Window tests check what would run instead of running it.
#[cfg(test)]
pub(super) mod recorded {
    use std::cell::RefCell;

    thread_local! {
        static LOG: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    }

    pub(super) fn is_on() -> bool {
        LOG.with(|log| log.borrow().is_some())
    }

    pub(super) fn add(entry: String) {
        LOG.with(|log| log.borrow_mut().get_or_insert_default().push(entry));
    }

    /// Starts recording and returns what was recorded so far.
    pub(in crate::client) fn take() -> Vec<String> {
        LOG.with(|log| log.borrow_mut().replace(Vec::new()).unwrap_or_default())
    }

    pub(super) fn input(input: &crate::remote::SetupInput) {
        let mut line = Vec::new();
        input.send(&mut line).unwrap();
        add(String::from_utf8(line).unwrap().trim_end_matches('\n').into());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn next(events: &mut tokio::sync::mpsc::Receiver<ClientLoopEvent>) -> Option<SetupStep> {
        match events.blocking_recv()? {
            ClientLoopEvent::Machine(MachineEvent::Step(7, step)) => Some(step),
            _ => panic!("unexpected event"),
        }
    }

    #[test]
    fn steps_and_answers_pass_through_the_pipes() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let script = r#"echo '{"step":"signing_in"}'; read -r line
            [ "$line" = "answer a b" ] && echo '{"step":"saved","id":"1","label":"box"}'"#;
        let mut setup = Setup::spawn(7, shell(script), &tx).unwrap();
        assert_eq!(next(&mut rx), Some(SetupStep::SigningIn));
        let mut secret = crate::secret::Secret::default();
        secret.push_bytes(b"a b");
        setup.send(SetupInput::Answer(secret));
        assert!(matches!(next(&mut rx), Some(SetupStep::Saved { .. })));
    }

    #[test]
    fn a_setup_that_ends_without_a_result_is_a_failure() {
        for script in ["exit 0", "echo not json; sleep 60"] {
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            let _setup = Setup::spawn(7, shell(script), &tx).unwrap();
            assert!(matches!(next(&mut rx), Some(SetupStep::Failed { .. })), "{script}");
        }
    }

    #[test]
    fn dropping_the_setup_ends_even_a_stubborn_child_and_its_children() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let script = r#"trap '' TERM HUP; sleep 300 & echo "{\"step\":\"missing\",\"command\":\"$!\"}"; wait"#;
        let setup = Setup::spawn(7, shell(script), &tx).unwrap();
        let Some(SetupStep::Missing { command }) = next(&mut rx) else {
            panic!("no child");
        };
        let grandchild: u32 = command.parse().unwrap();
        assert!(crate::platform::process_exists(grandchild));
        drop(setup);
        let deadline = Instant::now() + STOP_GRACE + Duration::from_secs(5);
        while crate::platform::process_exists(grandchild) {
            assert!(Instant::now() < deadline, "a child outlived the setup");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
