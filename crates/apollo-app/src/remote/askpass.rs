//! Answers the questions `ssh` asks while Apollo signs in to a new machine.
//!
//! `ssh` runs `$SSH_ASKPASS <question>` and reads the answer from its output.
//! Apollo starts itself for that under another name, from a private directory
//! that also holds the socket back to the setup process. The name alone selects
//! helper mode, so an `apollo` command in a `ProxyCommand` is not affected.

use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use interprocess::local_socket::traits::{Listener as _, Stream as _};
use interprocess::local_socket::ListenerNonblockingMode;

use super::setup::{shown_text, QuestionKind};
use crate::ipc::{LocalListener, LocalStream};
use crate::secret::{Secret, MAX_SECRET_BYTES};

const PROGRAM: &str = "apollo-askpass";
const SOCKET: &str = "ask.sock";
const MAX_QUESTION_BYTES: usize = 4096;
const ACCEPT_POLL: Duration = Duration::from_millis(20);
/// The helper writes its question at once; anything slower is not the helper.
const READ_TIMEOUT: Duration = Duration::from_secs(2);
const NOTICE: u8 = b'n';
const QUESTION: u8 = b'q';
const ANSWERED: u8 = b'a';

/// Runs the helper when this process was started as one, and returns its exit code.
pub(crate) fn run_if_helper() -> Option<i32> {
    let mut args = std::env::args_os();
    let program = PathBuf::from(args.next()?);
    if program.file_name()? != PROGRAM {
        return None;
    }
    let question = args.next().unwrap_or_default();
    let hint = std::env::var("SSH_ASKPASS_PROMPT").unwrap_or_default();
    let answer = program
        .parent()
        .and_then(|dir| ask(dir, &question.to_string_lossy(), &hint).ok().flatten());
    // `ssh` treats a failed helper as "no answer". An empty answer could mean yes.
    Some(match answer {
        Some(answer) => {
            let mut out = io::stdout().lock();
            let sent = out
                .write_all(answer.bytes())
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush());
            i32::from(sent.is_err())
        }
        None => 1,
    })
}

fn ask(dir: &Path, question: &str, hint: &str) -> io::Result<Option<Secret>> {
    let kind = match hint {
        "" => QUESTION,
        "none" => NOTICE,
        // `confirm` counts an empty answer as yes. Apollo has no use for it.
        _ => return Ok(None),
    };
    let mut end = question.len().min(MAX_QUESTION_BYTES);
    while !question.is_char_boundary(end) {
        end -= 1;
    }
    let question = &question.as_bytes()[..end];
    let mut stream = crate::ipc::connect_local_stream(&dir.join(SOCKET))?;
    stream.write_all(&[kind])?;
    stream.write_all(&(question.len() as u32).to_le_bytes())?;
    stream.write_all(question)?;
    stream.flush()?;
    // For a notice, `ssh` stops this process when the wait is over.
    let mut status = [0];
    stream.read_exact(&mut status)?;
    if status[0] != ANSWERED {
        return Ok(None);
    }
    read_block(&mut stream, MAX_SECRET_BYTES, &AtomicBool::new(false)).map(Some)
}

/// Reads one length-prefixed block within [`READ_TIMEOUT`], however slowly it
/// arrives, and gives up at once when `stop` is set.
fn read_block(stream: &mut LocalStream, limit: usize, stop: &AtomicBool) -> io::Result<Secret> {
    let deadline = Instant::now() + READ_TIMEOUT;
    let mut length = [0; 4];
    read_before(stream, &mut length, deadline, stop)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut block = Secret::default();
    let mut chunk = [0; 256];
    let mut left = length;
    while left > 0 {
        let chunk = &mut chunk[..left.min(256)];
        read_before(stream, chunk, deadline, stop)?;
        block.push_bytes(chunk);
        left -= chunk.len();
    }
    crate::secret::wipe(&mut chunk);
    Ok(block)
}

fn read_before(
    stream: &mut LocalStream,
    mut buffer: &mut [u8],
    deadline: Instant,
    stop: &AtomicBool,
) -> io::Result<()> {
    // Short waits, so that `stop` and the deadline are checked between them.
    // macOS refuses this once the peer has closed; then no read waits anyway.
    let _ = stream.set_recv_timeout(Some(ACCEPT_POLL));
    while !buffer.is_empty() {
        if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match stream.read(buffer) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(read) => buffer = &mut buffer[read..],
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// One question from `ssh`. Dropping it refuses to answer.
#[derive(Debug)]
pub(super) struct Asked {
    pub(super) kind: QuestionKind,
    pub(super) text: String,
    stream: LocalStream,
}

impl Asked {
    /// Whether `ssh` ended the helper, as it does when a notice is over.
    pub(super) fn is_over(&mut self) -> bool {
        crate::ipc::set_local_stream_polling(&mut self.stream, true).is_err()
            || crate::ipc::local_stream_peer_closed(&mut self.stream).unwrap_or(true)
    }

    pub(super) fn answer(mut self, answer: &[u8]) -> io::Result<()> {
        if answer.is_empty() || self.kind == QuestionKind::Notice {
            return Ok(());
        }
        self.stream.set_send_timeout(Some(READ_TIMEOUT))?;
        self.stream.write_all(&[ANSWERED])?;
        self.stream
            .write_all(&(answer.len() as u32).to_le_bytes())?;
        self.stream.write_all(answer)?;
        self.stream.flush()
    }
}

/// Takes questions until dropped, and only from processes this one started.
pub(super) struct AskpassServer {
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AskpassServer {
    pub(super) fn start(on_question: impl Fn(Asked) + Send + 'static) -> io::Result<Self> {
        let dir = crate::platform::create_remote_ssh_config_dir(SOCKET)?;
        // Owned from here on, so every later failure removes the directory.
        let mut server = Self {
            dir,
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
        };
        std::os::unix::fs::symlink(std::env::current_exe()?, server.program())?;
        let listener = crate::ipc::bind_private_local_listener(&server.dir.join(SOCKET))?;
        crate::ipc::restrict_socket_permissions(&server.dir.join(SOCKET), 0o600)?;
        listener.set_nonblocking(ListenerNonblockingMode::Accept)?;
        let stop = Arc::clone(&server.stop);
        server.thread = Some(std::thread::spawn(move || {
            serve(&listener, &stop, &on_question);
        }));
        Ok(server)
    }

    pub(super) fn program(&self) -> PathBuf {
        self.dir.join(PROGRAM)
    }
}

impl Drop for AskpassServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn serve(listener: &LocalListener, stop: &AtomicBool, on_question: &dyn Fn(Asked)) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok(stream) => match receive(stream, stop) {
                Ok(asked) => on_question(asked),
                Err(error) => {
                    tracing::debug!(
                        "refused a question of ssh: {}",
                        crate::logging::known(&error)
                    );
                }
            },
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(ACCEPT_POLL);
            }
            Err(error) => {
                tracing::error!("ssh cannot ask any more: {}", crate::logging::known(&error));
                return;
            }
        }
    }
}

fn receive(mut stream: LocalStream, stop: &AtomicBool) -> io::Result<Asked> {
    // An accepted socket can inherit the listener's polling mode.
    crate::ipc::set_local_stream_polling(&mut stream, false)?;
    let peer = crate::platform::live_local_peer(&stream)
        .ok_or_else(|| io::Error::other("the asking process is unknown"))?;
    if !crate::platform::is_descendant(peer.pid, std::process::id()) {
        return Err(io::Error::other("asked by a process Apollo did not start"));
    }
    let mut kind = [0];
    read_before(&mut stream, &mut kind, Instant::now() + READ_TIMEOUT, stop)?;
    let text = read_block(&mut stream, MAX_QUESTION_BYTES, stop)?;
    let text = String::from_utf8_lossy(text.bytes()).into_owned();
    Ok(Asked {
        kind: match kind[0] {
            NOTICE => QuestionKind::Notice,
            QUESTION => question_kind(&text),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        },
        text: shown_text(&text),
        stream,
    })
}

/// OpenSSH puts `(user@host)` in front of every question a server sends, so
/// only its own trust question can start this way.
fn question_kind(text: &str) -> QuestionKind {
    if text.starts_with("The authenticity of host ") && text.contains("(yes/no") {
        QuestionKind::Trust
    } else {
        QuestionKind::Secret
    }
}

#[cfg(test)]
mod tests {
    use super::super::setup::{MAX_SHOWN_CHARS, MAX_SHOWN_LINES};
    use super::*;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;

    const TRUST: &str = "The authenticity of host 'devbox (10.0.0.5)' can't be established.\n\
        ED25519 key fingerprint is SHA256:abc.\n\
        Are you sure you want to continue connecting (yes/no/[fingerprint])? ";

    /// Not a test by itself: the helper process that the tests below start.
    #[test]
    fn helper_fixture() {
        let Some(dir) = std::env::var_os("APOLLO_ASK_FIXTURE_DIR") else {
            return;
        };
        let question = std::env::var("APOLLO_ASK_FIXTURE_QUESTION").unwrap();
        if question == "trickle" {
            // Claims a long question and then sends it one byte at a time.
            let path = Path::new(&dir).join(SOCKET);
            let mut stream = crate::ipc::connect_local_stream(&path).unwrap();
            stream.write_all(&[QUESTION, 0, 16, 0, 0]).unwrap();
            while stream.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(300));
            }
            return;
        }
        let hint = std::env::var("APOLLO_ASK_FIXTURE_HINT").unwrap();
        let answer = ask(Path::new(&dir), &question, &hint).ok().flatten();
        let answer = answer.map(|answer| String::from_utf8(answer.bytes().to_vec()).unwrap());
        std::fs::write(
            std::env::var_os("APOLLO_ASK_FIXTURE_OUT").unwrap(),
            format!("{answer:?}"),
        )
        .unwrap();
    }

    struct Helper {
        out: PathBuf,
        command: Command,
    }

    impl Helper {
        fn new(server: &AskpassServer, question: &str, hint: &str) -> Self {
            // In the server's directory, so it is removed with it.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let out = server
                .dir
                .join(format!("out-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", "remote::askpass::tests::helper_fixture"])
                .env("APOLLO_ASK_FIXTURE_DIR", &server.dir)
                .env("APOLLO_ASK_FIXTURE_QUESTION", question)
                .env("APOLLO_ASK_FIXTURE_HINT", hint)
                .env("APOLLO_ASK_FIXTURE_OUT", &out)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            Self { out, command }
        }

        fn result(&self) -> String {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match std::fs::read_to_string(&self.out) {
                    Ok(text) if !text.is_empty() => return text,
                    _ => {
                        assert!(Instant::now() < deadline, "helper did not finish");
                        std::thread::sleep(ACCEPT_POLL);
                    }
                }
            }
        }
    }

    fn server() -> (AskpassServer, mpsc::Receiver<Asked>) {
        let (tx, rx) = mpsc::channel();
        let server = AskpassServer::start(move |asked| {
            let _ = tx.send(asked);
        })
        .unwrap();
        (server, rx)
    }

    #[test]
    fn a_started_process_gets_its_answer_and_a_refusal_is_not_empty() {
        let (server, asked) = server();
        for (question, kind) in [
            ("you@devbox's password: ", QuestionKind::Secret),
            (TRUST, QuestionKind::Trust),
        ] {
            let mut helper = Helper::new(&server, question, "");
            let mut child = helper.command.spawn().unwrap();
            let asked = asked.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(asked.kind, kind);
            asked.answer("s\u{e9}cret \t".as_bytes()).unwrap();
            assert_eq!(helper.result(), format!("{:?}", Some("s\u{e9}cret \t")));
            child.wait().unwrap();
        }
        for refuse in [true, false] {
            let mut helper = Helper::new(&server, "Password: ", "");
            let mut child = helper.command.spawn().unwrap();
            let asked = asked.recv_timeout(Duration::from_secs(10)).unwrap();
            if refuse {
                drop(asked);
            } else {
                asked.answer(b"").unwrap();
            }
            assert_eq!(helper.result(), "None");
            child.wait().unwrap();
        }
    }

    #[test]
    fn a_trickling_client_blocks_neither_the_next_question_nor_the_end() {
        let (server, asked) = server();
        let mut slow = Helper::new(&server, "trickle", "");
        let mut slow = slow.command.spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let mut helper = Helper::new(&server, "Password: ", "");
        let mut child = helper.command.spawn().unwrap();
        asked
            .recv_timeout(READ_TIMEOUT * 3)
            .expect("the real question is served")
            .answer(b"pw")
            .unwrap();
        child.wait().unwrap();
        slow.wait().unwrap();

        let mut slow = Helper::new(&server, "trickle", "");
        let mut slow = slow.command.spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        drop(server);
        assert!(start.elapsed() < Duration::from_secs(1));
        slow.wait().unwrap();
    }

    #[test]
    fn notices_take_no_answer_and_confirm_questions_are_refused() {
        let (server, asked) = server();
        let mut helper = Helper::new(&server, "Confirm user presence for key", "none");
        let mut child = helper.command.spawn().unwrap();
        let notice = asked.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(notice.kind, QuestionKind::Notice);
        assert!(!helper.out.exists(), "the helper waits until ssh stops it");
        child.kill().unwrap();
        child.wait().unwrap();

        let mut helper = Helper::new(&server, "Add key to agent?", "confirm");
        let mut child = helper.command.spawn().unwrap();
        assert_eq!(helper.result(), "None");
        child.wait().unwrap();
        assert!(asked.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn processes_apollo_did_not_start_get_nothing() {
        let (server, asked) = server();
        // This process itself: same user, right directory, not a descendant.
        assert!(!matches!(ask(&server.dir, "Password: ", ""), Ok(Some(_))));
        // A process whose parent is gone belongs to init, not to this process.
        let mut helper = Helper::new(&server, "Password: ", "");
        let program = helper.command.get_program().to_owned();
        let mut orphan = Command::new("/bin/sh");
        orphan
            .args([
                "-c",
                "(sleep 1; exec \"$0\" --exact remote::askpass::tests::helper_fixture) &",
            ])
            .arg(program)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (name, value) in helper.command.get_envs() {
            orphan.env(name, value.unwrap());
        }
        assert!(orphan.status().unwrap().success());
        assert_eq!(helper.result(), "None");
        assert!(asked.recv_timeout(Duration::from_millis(100)).is_err());
        helper.command.env_clear();
    }

    #[test]
    fn a_server_cannot_fake_the_trust_question_or_send_control_codes() {
        for fake in [
            format!("(you@devbox) {TRUST}"),
            "The authenticity of host 'x' is fine. Password: ".to_owned(),
            format!(" {TRUST}"),
        ] {
            assert_eq!(question_kind(&fake), QuestionKind::Secret, "{fake:?}");
        }
        let shown = shown_text("(you@h) \u{1b}]0;x\u{7}Pass\u{202e}word\u{9b}31m:\r\n\n\n\tcode\u{200b} ");
        assert_eq!(shown, "(you@h) ]0;xPassword31m:\n code");
        assert!(shown_text(&"line\n".repeat(500)).lines().count() <= MAX_SHOWN_LINES);
        assert!(shown_text(&"x".repeat(5000)).chars().count() <= MAX_SHOWN_CHARS);
    }

    #[test]
    fn the_directory_is_private_and_removed() {
        use std::os::unix::fs::PermissionsExt as _;
        let (server, _asked) = server();
        let dir = server.dir.clone();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert_eq!(
            std::fs::read_link(server.program()).unwrap(),
            std::env::current_exe().unwrap()
        );
        drop(server);
        assert!(!dir.exists());
    }
}
