//! The guided setup of a machine: what the setup process tells the window, one
//! JSON object per line, and what the window may show of it.

use crate::start_program::StartProgram as _;
use std::io::{self, Read as _, Write as _};
use std::process::Output;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use super::ssh_hosts::host_key_name;
use crate::core::machines::{self, Machine};
use crate::core::CoreError;
use crate::secret::Secret;

pub(super) const MAX_SHOWN_LINES: usize = 12;
pub(super) const MAX_SHOWN_CHARS: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum QuestionKind {
    /// OpenSSH asks whether to trust a new machine.
    Trust,
    /// A password, passphrase, PIN or code. Always masked.
    Secret,
    /// Nothing to type, such as "touch your security key".
    Notice,
}

/// One line from the setup process.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub(crate) enum SetupStep {
    SigningIn,
    /// `again` means that the last answer to the same question was wrong.
    Question {
        kind: QuestionKind,
        text: String,
        again: bool,
    },
    Checking,
    /// apollo-core is not there yet, or too old. Waits for [`SetupInput::Install`].
    Missing {
        /// What runs after a yes.
        command: String,
    },
    Installing,
    Starting,
    /// Everything works. Waits for [`SetupInput::Save`].
    Ready,
    /// The end: the machine is saved, or signed in again.
    Saved {
        id: String,
        label: String,
    },
    /// The end: nothing was saved.
    Failed {
        message: String,
        hint: Option<String>,
    },
}

/// One line to the setup process. Closing its input cancels the setup.
#[derive(Debug)]
pub(crate) enum SetupInput {
    Answer(Secret),
    Install,
    Save,
}

const ANSWER: &[u8] = b"answer ";

impl SetupInput {
    pub(crate) fn send(&self, to: &mut impl io::Write) -> io::Result<()> {
        match self {
            Self::Answer(secret) => {
                to.write_all(ANSWER)?;
                to.write_all(secret.bytes())?;
            }
            Self::Install => to.write_all(b"install")?,
            Self::Save => to.write_all(b"save")?,
        }
        to.write_all(b"\n")?;
        to.flush()
    }

    fn parse(mut line: Secret) -> Option<Self> {
        match line.bytes() {
            b"install" => Some(Self::Install),
            b"save" => Some(Self::Save),
            bytes if bytes.starts_with(ANSWER) => {
                line.remove_front(ANSWER.len());
                Some(Self::Answer(line))
            }
            _ => None,
        }
    }
}

enum Message {
    Input(SetupInput),
    #[cfg(unix)]
    Asked(super::askpass::Asked),
    Ended(io::Result<Output>),
    Closed,
}

/// The setup process. It draws nothing and prints only [`SetupStep`] lines.
struct Setup {
    messages: mpsc::Receiver<Message>,
    sender: mpsc::Sender<Message>,
    cancelled: Arc<AtomicBool>,
}

/// Adds a machine to core, which keeps it only when the window asked for that.
pub(crate) fn guided_add(target: &str, label: Option<&str>, session: Option<&str>) -> i32 {
    run(target, |setup| {
        let machine = setup.add_and_ask(target, label, session)?;
        Ok((machine.id, machine.name))
    })
}

/// Moves a machine to another address. Core does it in one step once that answers, so the list
/// always has the machine: with the old address or with the new one.
pub(crate) fn guided_move(machine: &Machine, target: &str, label: Option<&str>) -> i32 {
    run(target, |setup| {
        let session = machine.session.as_deref();
        let moved = setup.add(target, label, session, Some(&machine.name))?;
        Ok((moved.id, moved.name))
    })
}

/// Signs in to a machine again, and brings core there up to date if needed.
pub(crate) fn guided_sign_in(machine: &Machine) -> i32 {
    run(&machine.target, |setup| {
        setup.emit(&SetupStep::SigningIn)?;
        let mut login = vec!["login".to_owned()];
        login.push(machine.name.clone());
        setup.ask_core(&login, SIGN_IN_TIMEOUT)?.map_err(io::Error::from)?;
        let core = machines::home()?;
        let now = machines::find(&core, &machine.id)?;
        if now.state == "needs_update" {
            setup.agree_to(&format!("apollo-core machine update {}", machine.name))?;
            core.call_for(
                "machine.update",
                serde_json::json!({"machine": machine.name}),
                INSTALL_TIMEOUT,
            )?;
        }
        Ok((machine.id.clone(), machine.name.clone()))
    })
}

/// Runs `apollo-core machine <arguments>`, which asks in this terminal and says there what is
/// wrong. What it prints goes beside the output of this command.
pub(crate) fn machine_in_this_terminal(arguments: &[&str]) -> io::Result<bool> {
    let status = crate::core::command()?
        .arg("machine")
        .args(arguments)
        .stdout(io::stderr())
        .start_and_wait()?;
    Ok(status.success())
}

fn run(target: &str, steps: impl FnOnce(&Setup) -> io::Result<(String, String)>) -> i32 {
    let (sender, messages) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let (input_sender, input_cancelled) = (sender.clone(), Arc::clone(&cancelled));
    std::thread::spawn(move || {
        let _ = read_input(&input_sender);
        input_cancelled.store(true, Ordering::Release);
        let _ = input_sender.send(Message::Closed);
    });
    let setup = Setup {
        messages,
        sender,
        cancelled,
    };
    let last = match super::validate_remote_target(target)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
        .and_then(|_| steps(&setup))
    {
        Ok((id, label)) => SetupStep::Saved { id, label },
        Err(_) if setup.cancelled.load(Ordering::Acquire) => return 1,
        Err(error) => explain(&error.to_string(), target, cfg!(unix)),
    };
    let saved = matches!(last, SetupStep::Saved { .. });
    i32::from(setup.emit(&last).is_err() || !saved)
}

/// Unbuffered, so no copy of an answer stays in a reader's buffer.
fn read_input(to: &mpsc::Sender<Message>) -> io::Result<()> {
    #[cfg(unix)]
    let handle = std::os::fd::AsFd::as_fd(&io::stdin()).try_clone_to_owned()?;
    #[cfg(windows)]
    let handle = std::os::windows::io::AsHandle::as_handle(&io::stdin()).try_clone_to_owned()?;
    let mut input = std::fs::File::from(handle);
    let mut line = Secret::default();
    let mut byte = [0];
    loop {
        if input.read(&mut byte)? == 0 {
            return Ok(());
        }
        if byte[0] == b'\n' {
            if let Some(input) = SetupInput::parse(std::mem::take(&mut line)) {
                if to.send(Message::Input(input)).is_err() {
                    return Ok(());
                }
            }
        } else if !line.push_bytes(&byte) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        crate::secret::wipe(&mut byte);
    }
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "canceled")
}

/// Ends a setup before it starts, and tells the window why.
pub(crate) fn guided_refusal(reason: &str) {
    let _ = print_step(&SetupStep::Failed {
        message: shown_text(reason),
        hint: None,
    });
}

fn print_step(step: &SetupStep) -> io::Result<()> {
    let mut line = serde_json::to_vec(step)?;
    line.push(b'\n');
    let mut out = io::stdout().lock();
    out.write_all(&line)?;
    out.flush()
}

impl Setup {
    /// Core has the machine after this only when the window said that it is to be saved.
    fn add_and_ask(
        &self,
        target: &str,
        label: Option<&str>,
        session: Option<&str>,
    ) -> io::Result<Machine> {
        let machine = self.add(target, label, session, None)?;
        self.emit(&SetupStep::Ready)
            .and_then(|()| self.wait_for(|input| matches!(input, SetupInput::Save)))
            .inspect_err(|_| match machines::home() {
                Ok(core) => machines::forget(&core, &machine.name),
                Err(error) => tracing::error!(
                    "a machine stays in the list that nobody saved: {}",
                    crate::logging::known(&error)
                ),
            })?;
        Ok(machine)
    }

    fn emit(&self, step: &SetupStep) -> io::Result<()> {
        print_step(step)
    }

    fn wait_for(&self, wanted: impl Fn(&SetupInput) -> bool) -> io::Result<()> {
        loop {
            match self.messages.recv() {
                Ok(Message::Input(input)) if wanted(&input) => return Ok(()),
                Ok(Message::Closed) | Err(_) => return Err(cancelled()),
                Ok(_) => {}
            }
        }
    }

    /// Adds the machine, and installs core there after a yes. It can take the place of the one
    /// called `replace`.
    fn add(
        &self,
        target: &str,
        name: Option<&str>,
        session: Option<&str>,
        replace: Option<&str>,
    ) -> io::Result<Machine> {
        self.emit(&SetupStep::SigningIn)?;
        let mut arguments = vec!["add".to_owned()];
        let session = Some(session.unwrap_or(crate::session::DEFAULT_SESSION_NAME));
        let options = [("--name", name), ("--session", session), ("--replace", replace)];
        for (option, value) in options {
            if let Some(value) = value {
                arguments.extend([option.to_owned(), value.to_owned()]);
            }
        }
        // Behind `--` nothing is an option.
        let with = |more: &[&str]| {
            let more = more.iter().map(|word| (*word).to_owned());
            let mut all = arguments.clone();
            all.extend(more.chain(["--".to_owned(), target.to_owned()]));
            all
        };
        let core = machines::home()?;
        let new = machines::New {
            target,
            name,
            session,
            temporary: false,
            replace,
        };
        let explain = |error| machines::explain(&core, target, error);
        let mut added = self.ask_core(&with(&[]), SIGN_IN_TIMEOUT)?.map_err(explain);
        if added.as_ref().is_err_and(|error| machines::made_room(&core, new, error)) {
            added = self.ask_core(&with(&[]), SIGN_IN_TIMEOUT)?.map_err(explain);
        }
        let added = match added {
            Err(error) if matches!(error.kind.as_str(), "apc_missing" | "incompatible") => {
                self.agree_to(&format!("apollo-core machine add --install {target}"))?;
                self.ask_core(&with(&["--install"]), INSTALL_TIMEOUT)?
            }
            added => added,
        };
        Machine::read(&added?)
    }

    fn agree_to(&self, command: &str) -> io::Result<()> {
        self.emit(&SetupStep::Missing {
            command: command.to_owned(),
        })?;
        self.wait_for(|input| matches!(input, SetupInput::Install))?;
        self.emit(&SetupStep::Installing)
    }

    /// Runs `apollo-core machine <arguments>`. Its `ssh` asks through this process, as nothing
    /// else has a place to ask.
    #[cfg(unix)]
    fn ask_core(
        &self,
        arguments: &[String],
        limit: Duration,
    ) -> io::Result<Result<serde_json::Value, CoreError>> {
        let questions = self.sender.clone();
        let server = super::askpass::AskpassServer::start(move |asked| {
            let _ = questions.send(Message::Asked(asked));
        })?;
        let mut command = crate::core::command()?;
        let (verb, rest) = arguments.split_first().map_or(("", &[][..]), |(verb, rest)| {
            (verb.as_str(), rest)
        });
        command.args(["--json", "machine", verb, "--askpass"]);
        command.arg(server.program()).args(rest);
        self.run(command, limit)
        // The socket and its folder are gone from here on.
    }

    /// `ssh` can't share a login here, so only keys work and nobody is asked.
    #[cfg(not(unix))]
    fn ask_core(
        &self,
        arguments: &[String],
        limit: Duration,
    ) -> io::Result<Result<serde_json::Value, CoreError>> {
        let mut command = crate::core::command()?;
        command.args(["--json", "machine"]).args(arguments);
        self.run(command, limit)
    }

    fn run(
        &self,
        mut command: std::process::Command,
        limit: Duration,
    ) -> io::Result<Result<serde_json::Value, CoreError>> {
        let child = command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .start()?;
        let (done, cancelled) = (self.sender.clone(), Arc::clone(&self.cancelled));
        std::thread::spawn(move || {
            let output = super::process::wait_with_output(child, limit, cancelled, MOST_SAID);
            let _ = done.send(Message::Ended(output));
        });
        let output = self.answer_questions()?;
        if output.status.success() {
            return Ok(serde_json::from_slice(&output.stdout).map_err(|error| {
                CoreError::new("unavailable", format!("bad answer of apollo-core: {error}"))
            }));
        }
        Ok(Err(CoreError::from_stderr(&output.stderr)))
    }

    /// Shows what `ssh` asks, until the program that runs it ends.
    #[cfg(not(unix))]
    fn answer_questions(&self) -> io::Result<Output> {
        loop {
            match self.messages.recv() {
                Ok(Message::Ended(output)) => return output,
                Ok(Message::Closed) | Err(_) => return Err(cancelled()),
                Ok(Message::Input(_)) => {}
            }
        }
    }

    #[cfg(unix)]
    fn answer_questions(&self) -> io::Result<Output> {
        use super::askpass::Asked;
        let mut waiting = std::collections::VecDeque::<Asked>::new();
        // A notice stays until `ssh` ends its helper, which waits for that.
        let mut notices = Vec::<Asked>::new();
        let mut last_answered = String::new();
        let mut shown = SetupStep::SigningIn;
        loop {
            // A question goes before a notice, which cannot be answered.
            notices.retain_mut(|notice| !notice.is_over());
            let current = waiting.front().or(notices.last());
            let step = current.map_or(SetupStep::SigningIn, |asked| SetupStep::Question {
                kind: asked.kind,
                text: asked.text.clone(),
                again: asked.kind == QuestionKind::Secret && asked.text == last_answered,
            });
            if step != shown {
                self.emit(&step)?;
                shown = step;
            }
            match self.messages.recv_timeout(NOTICE_POLL) {
                Ok(Message::Asked(asked)) if asked.kind == QuestionKind::Notice => {
                    notices.push(asked);
                }
                Ok(Message::Asked(asked)) => waiting.push_back(asked),
                Ok(Message::Input(SetupInput::Answer(answer))) => {
                    let Some(asked) = waiting.pop_front() else {
                        continue;
                    };
                    last_answered.clone_from(&asked.text);
                    // The helper may be gone already; `ssh` then reports why.
                    let _ = match asked.kind {
                        QuestionKind::Trust => asked.answer(b"yes"),
                        _ => asked.answer(answer.bytes()),
                    };
                    // The window left the question, so the next one is news even
                    // when it is the same again.
                    self.emit(&SetupStep::SigningIn)?;
                    shown = SetupStep::SigningIn;
                }
                Ok(Message::Input(_)) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Ok(Message::Ended(output)) => return output,
                Ok(Message::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    // Let the other thread stop `ssh` before this process ends.
                    drop(waiting);
                    while let Ok(message) = self.messages.recv_timeout(STOP_TIMEOUT) {
                        if matches!(message, Message::Ended(_)) {
                            break;
                        }
                    }
                    return Err(cancelled());
                }
            }
        }
    }
}

/// How soon a finished notice leaves the screen.
#[cfg(unix)]
const NOTICE_POLL: Duration = Duration::from_millis(200);
#[cfg(unix)]
const STOP_TIMEOUT: Duration = Duration::from_secs(1);
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(600);
/// A copy over a slow line.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(3600);
/// The most that is read of what core and `ssh` print.
const MOST_SAID: usize = 256 * 1024;

/// Says what went wrong in plain words, and what to do about it.
fn explain(error: &str, target: &str, shared: bool) -> SetupStep {
    let key_name = host_key_name(target);
    let host = key_name
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .map_or(key_name.as_str(), |(host, _)| host);
    let has = |text: &str| error.contains(text);
    let step = |message: String, hint: &str| SetupStep::Failed {
        message: shown_text(&message),
        hint: (!hint.is_empty()).then(|| shown_text(hint)),
    };
    let once = format!("Run `ssh {target}` once in a terminal, then try again.");
    if has("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        step(
            format!("The identity of {host} has changed. It was reinstalled, or someone is in between."),
            &format!("If the change is expected, run `ssh-keygen -R '{key_name}'` and try again."),
        )
    } else if has("Host key verification failed") {
        if shared {
            step(format!("{host} is not trusted."), "")
        } else {
            step(format!("{host} is not trusted yet."), &once)
        }
    } else if has("Permission denied") || has("Too many authentication failures") {
        if shared {
            step(
                format!("{host} did not accept the sign-in."),
                "Check the user name and the password or key.",
            )
        } else {
            step(
                format!("{host} did not accept your SSH keys."),
                "Passwords do not work here. Load your key with `ssh-add`, then try again.",
            )
        }
    } else if has("Could not resolve hostname") {
        step(
            format!("There is no machine named {host}."),
            "Check the name, or your network and VPN.",
        )
    } else if ["timed out", "refused", "No route to host", "unreachable"]
        .iter()
        .any(|text| has(text))
    {
        step(
            format!("{host} does not answer."),
            "Check that it is on, reachable and accepts SSH.",
        )
    } else {
        // The reason is usually last; a login banner comes first.
        let lines = shown_lines(error);
        match &lines[lines.len().saturating_sub(4)..] {
            [] => step(format!("{host} closed the connection."), ""),
            last => step(last.join("\n"), ""),
        }
    }
}

fn shown_lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("Warning: Permanently added"))
        .collect()
}

/// Text from another machine, safe to draw: no control codes, no invisible or
/// direction-changing characters, no blank lines and a bounded size.
pub(crate) fn shown_text(text: &str) -> String {
    let mut shown = String::new();
    let mut count = 0;
    for line in text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .take(MAX_SHOWN_LINES)
    {
        if !shown.is_empty() {
            shown.push('\n');
            count += 1;
        }
        for ch in line.chars() {
            if count >= MAX_SHOWN_CHARS {
                return shown;
            }
            let ch = if ch == '\t' { ' ' } else { ch };
            if !ch.is_control() && !is_invisible(ch) {
                shown.push(ch);
                count += 1;
            }
        }
    }
    shown
}

fn is_invisible(ch: char) -> bool {
    matches!(ch,
        '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(error: &str, shared: bool) -> (String, String) {
        match explain(error, "ssh://you@devbox:2222", shared) {
            SetupStep::Failed { message, hint } => (message, hint.unwrap_or_default()),
            step => panic!("{step:?}"),
        }
    }

    #[test]
    fn failures_say_what_happened_and_what_to_do() {
        for (error, message, hint) in [
            ("@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key verification failed.", "changed", "ssh-keygen -R '[devbox]:2222'"),
            ("Host key verification failed.", "not trusted", ""),
            ("you@devbox: Permission denied (publickey,password).", "did not accept", "password"),
            ("ssh: Could not resolve hostname devbox: nodename", "no machine named", "VPN"),
            ("ssh: connect to host devbox port 22: Connection refused", "does not answer", "reachable"),
            ("ssh: connect to host devbox port 22: Operation timed out", "does not answer", "reachable"),
            ("banner\n\u{1b}[31mstrange failure", "strange failure", ""),
        ] {
            let (shown, advice) = failed(error, true);
            assert!(shown.contains(message), "{error}: {shown}");
            assert!(advice.contains(hint), "{error}: {advice}");
            assert!(!shown.contains('\u{1b}'));
        }
        let warning = "Warning: Permanently added 'devbox' (ED25519) to the list of known hosts.";
        assert_eq!(failed(warning, true).0, "devbox closed the connection.");
        assert!(failed("Host key verification failed.", false).1.contains("in a terminal"));
        assert!(failed("Permission denied (publickey).", false).1.contains("ssh-add"));
    }

    #[test]
    fn steps_and_inputs_survive_the_pipe() {
        for step in [
            SetupStep::SigningIn,
            SetupStep::Question { kind: QuestionKind::Trust, text: "a\nb".into(), again: false },
            SetupStep::Missing { command: "curl | sh".into() },
            SetupStep::Failed { message: "no".into(), hint: None },
        ] {
            let line = serde_json::to_string(&step).unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(serde_json::from_str::<SetupStep>(&line).unwrap(), step);
        }
        let mut secret = Secret::default();
        secret.push_bytes("p\u{e9} w ".as_bytes());
        let mut sent = Vec::new();
        SetupInput::Answer(secret).send(&mut sent).unwrap();
        assert_eq!(sent, "answer p\u{e9} w \n".as_bytes());
        let mut line = Secret::default();
        line.push_bytes(&sent[..sent.len() - 1]);
        match SetupInput::parse(line) {
            Some(SetupInput::Answer(answer)) => assert_eq!(answer.bytes(), "p\u{e9} w ".as_bytes()),
            other => panic!("{other:?}"),
        }
        let mut unknown = Secret::default();
        unknown.push_bytes(b"rm");
        assert!(SetupInput::parse(unknown).is_none());
    }
}
