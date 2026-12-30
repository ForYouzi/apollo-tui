//! What each command asks the API for, and what it makes of the answer.
//!
//! In a real `apollo` the API is inside the process, where a test sees nothing of it. So these
//! commands run in this test program, started once more, and find a listener of the test instead.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

mod agents;
mod contracts;
mod teams;

/// The arguments of the command that this program is, and the socket of its API.
const ARGS: &str = "APOLLO_TEST_ARGS";
const API: &str = "APOLLO_TEST_API";
/// Before it, the test runner prints.
const START: &str = "\u{1}";

/// The API of a command that a test runs.
pub(super) fn api() -> Option<crate::api::client::ApiClient> {
    use crate::api::client::{ApiClient, ConnectionTarget};
    let socket = std::env::var_os(API)?;
    Some(ApiClient::for_target(ConnectionTarget::SocketPath(
        socket.into(),
    )))
}

/// Not a test, but the program that `Api::command` starts.
#[test]
fn run_the_command_of_a_test() {
    let Ok(args) = std::env::var(ARGS) else {
        return;
    };
    std::println!("{START}");
    let args: Vec<String> = serde_json::from_str(&args).unwrap();
    crate::finish_cli(super::maybe_run(&args)).unwrap();
}

/// An API that a test answers for, in a folder of its own.
struct Api {
    base: PathBuf,
    listener: UnixListener,
}

struct EndsWithTheTest(Option<Child>);

impl Drop for EndsWithTheTest {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Api {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let base = PathBuf::from(format!("/tmp/apr-{}-{number}", std::process::id()));
        std::fs::create_dir(&base).unwrap();
        // Where it really is on macOS: a file for a credential must not be behind a link.
        let base = base.canonicalize().unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
        let listener = UnixListener::bind(base.join("api.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self { base, listener }
    }

    fn command(&self, args: &[&str]) -> Command {
        let args: Vec<_> = std::iter::once("apollo").chain(args.iter().copied()).collect();
        let (_, tests) = module_path!().split_once("::").unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "--nocapture"])
            .arg(format!("{tests}::run_the_command_of_a_test"))
            .env_clear()
            .env(ARGS, json!(args).to_string())
            .env(API, self.base.join("api.sock"))
            .env("HOME", &self.base)
            .env("XDG_CONFIG_HOME", self.base.join("config"))
            .env("XDG_STATE_HOME", self.base.join("state"))
            .env("XDG_RUNTIME_DIR", self.base.join("runtime"))
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&self.base)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Runs the command and answers what it asks. Without a reply the connection just closes.
    fn run(
        &self,
        mut command: Command,
        mut reply: impl FnMut(&Value) -> Option<Value>,
    ) -> (Output, Vec<Value>) {
        let mut child = EndsWithTheTest(Some(command.spawn().unwrap()));
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut requests = Vec::new();
        while child.0.as_mut().unwrap().try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "it still runs: {requests:?}");
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    // Systems from BSD give the connection the mode of the listener.
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut line = String::new();
                    BufReader::new(stream.try_clone().unwrap())
                        .read_line(&mut line)
                        .unwrap();
                    let request: Value = serde_json::from_str(&line).unwrap();
                    if let Some(answer) = reply(&request) {
                        writeln!(stream, "{answer}").unwrap();
                    }
                    requests.push(request);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("no connection: {error}"),
            }
        }
        let mut output = child.0.take().unwrap().wait_with_output().unwrap();
        let start = format!("{START}\n");
        let before = output
            .stdout
            .windows(start.len())
            .position(|bytes| bytes == start.as_bytes())
            .unwrap_or_else(|| panic!("the command did not start: {output:?}"));
        output.stdout.drain(..before + start.len());
        (output, requests)
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn methods(requests: &[Value]) -> Vec<&str> {
    requests
        .iter()
        .map(|request| request["method"].as_str().unwrap())
        .collect()
}

fn assert_error(output: &Output, code: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code);
}

fn identity() -> Value {
    json!({"server_id": "fixture-server", "terminal_id": "fixture-terminal", "incarnation": 1,
        "agent": "claude", "session_kind": "id", "session_value": "fixture-session"})
}
