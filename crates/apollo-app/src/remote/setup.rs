//! The guided setup of a machine: what the setup process tells the window, one
//! JSON object per line, and what the window may show of it.

use std::io::{self, Read as _, Write as _};
#[cfg(unix)]
use std::process::Output;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
#[cfg(unix)]
use std::time::Duration;

use super::attach::{logins_are_shared, SavedSshSetup};
use super::ssh_hosts::host_key_name;
use crate::client::endpoint::SshMachineMetadata;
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
    /// Apollo or apollo-core is not there yet. Waits for [`SetupInput::Install`].
    Missing {
        /// What runs there after a yes, one command per line.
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
    #[cfg(unix)]
    SignedIn(io::Result<Output>),
    Closed,
}

/// The setup process. It draws nothing and prints only [`SetupStep`] lines.
struct Setup<'a> {
    target: &'a str,
    messages: mpsc::Receiver<Message>,
    #[cfg_attr(not(unix), allow(dead_code))]
    sender: mpsc::Sender<Message>,
    cancelled: Arc<AtomicBool>,
}

/// Adds a machine. `save` runs only after the window asked for it.
pub(crate) fn guided_add(
    target: &str,
    session: &str,
    save: impl FnOnce(Option<SshMachineMetadata>) -> io::Result<(String, String)>,
) -> i32 {
    run(target, |setup| {
        setup.sign_in(true)?;
        let metadata = setup.prepare(session)?;
        setup.emit(&SetupStep::Ready)?;
        setup.wait_for(|input| matches!(input, SetupInput::Save))?;
        save(metadata)
    })
}

/// Signs in to a saved machine again, and brings its Apollo up to date if needed.
pub(crate) fn guided_sign_in(id: &str, label: &str, target: &str, session: &str) -> i32 {
    run(target, |setup| {
        setup.sign_in(false)?;
        setup.prepare(session)?;
        Ok((id.to_owned(), label.to_owned()))
    })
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
        target,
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
        Err(error) => explain(&error.to_string(), target, logins_are_shared()),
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

impl Setup<'_> {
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

    #[cfg(not(unix))]
    fn sign_in(&self, _new_machine: bool) -> io::Result<()> {
        self.emit(&SetupStep::SigningIn)
    }

    /// The only step in which `ssh` may ask something.
    #[cfg(unix)]
    fn sign_in(&self, new_machine: bool) -> io::Result<()> {
        self.emit(&SetupStep::SigningIn)?;
        if !logins_are_shared() {
            return Ok(());
        }
        super::attach::retire_unresponsive_login(self.target, Arc::clone(&self.cancelled));
        let questions = self.sender.clone();
        let server = super::askpass::AskpassServer::start(move |asked| {
            let _ = questions.send(Message::Asked(asked));
        })?;
        let mut ssh =
            super::attach::guided_sign_in_command(self.target, new_machine, &server.program())?;
        let child = ssh.command.spawn()?;
        let (done, cancelled) = (self.sender.clone(), Arc::clone(&self.cancelled));
        std::thread::spawn(move || {
            let output = super::process::wait_with_output_limit(
                child,
                SIGN_IN_TIMEOUT,
                cancelled,
                super::attach::SSH_DIAGNOSTIC_OUTPUT_LIMIT,
            );
            let _ = done.send(Message::SignedIn(output));
        });
        self.answer_questions()
        // The socket and its directory are gone from here on.
    }

    #[cfg(unix)]
    fn answer_questions(&self) -> io::Result<()> {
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
                Ok(Message::SignedIn(output)) => {
                    let output = output?;
                    return if output.status.success() {
                        Ok(())
                    } else {
                        Err(io::Error::other(
                            String::from_utf8_lossy(&output.stderr).into_owned(),
                        ))
                    };
                }
                Ok(Message::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    // Let the other thread stop `ssh` before this process ends.
                    drop(waiting);
                    while let Ok(message) = self.messages.recv_timeout(STOP_TIMEOUT) {
                        if matches!(message, Message::SignedIn(_)) {
                            break;
                        }
                    }
                    return Err(cancelled());
                }
            }
        }
    }

    fn prepare(&self, session: &str) -> io::Result<Option<SshMachineMetadata>> {
        let connect = || {
            self.emit(&SetupStep::Checking)?;
            SavedSshSetup::connect_quietly(self.target, Arc::clone(&self.cancelled))
        };
        let mut found = connect()?;
        if let Some(missing) = found.missing()? {
            let commands = missing.install_commands();
            self.emit(&SetupStep::Missing {
                command: commands.join("\n"),
            })?;
            self.wait_for(|input| matches!(input, SetupInput::Install))?;
            self.emit(&SetupStep::Installing)?;
            let mut complaints = String::new();
            for command in commands {
                complaints += &found.install(&command)?;
                complaints.push('\n');
            }
            found = connect()?;
            if let Some(missing) = found.missing()? {
                // `curl ... | sh` succeeds even when the download failed.
                return Err(io::Error::other(complaints + missing.after_install()));
            }
        }
        self.emit(&SetupStep::Starting)?;
        found.prepare(session)
    }
}

/// How soon a finished notice leaves the screen.
#[cfg(unix)]
const NOTICE_POLL: Duration = Duration::from_millis(200);
#[cfg(unix)]
const STOP_TIMEOUT: Duration = Duration::from_secs(1);
#[cfg(unix)]
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(600);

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
