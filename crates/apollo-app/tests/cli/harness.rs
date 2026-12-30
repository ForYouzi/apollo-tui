pub(super) use std::fs;
pub(super) use std::path::{Path, PathBuf};
pub(super) use std::process::{Command, Stdio};
pub(super) use std::thread;
pub(super) use std::time::{Duration, Instant};

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Mutex;

use crate::own_folders;

/// A folder for one test, not made yet. It is gone after the last test in any case.
pub(super) fn unique_test_dir() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    own_folders::root().join(number.to_string())
}

/// Makes the folder of the sockets for a test, whose cores end with the tests at the latest.
pub(super) fn register_runtime_dir(runtime_dir: &Path) {
    use std::os::unix::fs::PermissionsExt;

    fs::create_dir_all(runtime_dir).unwrap();
    fs::set_permissions(runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
    own_folders::stop_at_the_end(runtime_dir);
}

pub(super) fn cleanup_test_base(base: &Path) {
    own_folders::stop_cores(base);
    own_folders::stop_cores(&base.join("runtime"));
    let _ = fs::remove_dir_all(base);
}

pub(super) fn managed_github_plugin_dir(config_home: &Path) -> PathBuf {
    config_home
        .join("apollo-dev")
        .join("plugins")
        .join("installations")
}

pub(super) fn path_missing_or_empty(path: &Path) -> bool {
    match fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_none(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => panic!("failed to read {}: {err}", path.display()),
    }
}

pub(super) fn run_git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "git command failed: git -C {} {}",
        repo.display(),
        args.join(" ")
    );
}

pub(super) fn create_committed_repo(path: &Path) {
    fs::create_dir_all(path).unwrap();
    run_git(path, &["init", "--quiet"]);
    run_git(path, &["config", "user.email", "apollo@example.invalid"]);
    run_git(path, &["config", "user.name", "Apollo Test"]);
    fs::write(path.join("README.md"), "test\n").unwrap();
    run_git(path, &["add", "README.md"]);
    run_git(path, &["commit", "--quiet", "-m", "initial"]);
}

/// The folders and the session of core behind a socket path, as the tests name them.
#[derive(Clone)]
struct Place {
    config_home: PathBuf,
    runtime_dir: PathBuf,
    /// `None` is the one that every program of the test uses.
    session: Option<String>,
}

/// What `spawn_apollo` and `spawn_named_server` started, by the path of the socket.
static PLACES: Mutex<BTreeMap<PathBuf, Place>> = Mutex::new(BTreeMap::new());

impl Place {
    /// A socket that nobody started has its folders around it.
    fn of(socket_path: &Path) -> Self {
        let known = PLACES.lock().unwrap().get(socket_path).cloned();
        known.unwrap_or_else(|| {
            let runtime_dir = socket_path.parent().unwrap().to_path_buf();
            let base = if runtime_dir.ends_with("runtime") {
                runtime_dir.parent().unwrap()
            } else {
                &runtime_dir
            };
            Self {
                config_home: base.join("config"),
                runtime_dir,
                session: None,
            }
        })
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command.envs(folders(&self.config_home, &self.runtime_dir));
        if let Some(session) = &self.session {
            command.env("APC_SESSION", session);
        }
        command
    }

    fn core(&self, args: &[&str]) -> Command {
        let core = own_folders::core_folder()
            .expect("set APOLLO_TEST_CORE to the folder of apollo-core, which these tests run on");
        let mut command = self.command(core.join("apollo-core"));
        command.args(["--json", "server"]).args(args);
        command
    }

    /// What core says about the session, if it is known.
    fn session(&self) -> Option<serde_json::Value> {
        let answer = self.core(&["ls"]).output().unwrap();
        let mut answer: serde_json::Value = serde_json::from_slice(&answer.stdout).unwrap();
        let name = self.session.clone().unwrap_or_else(own_folders::session);
        let sessions = answer["sessions"].as_array_mut().unwrap();
        let index = sessions.iter().position(|one| one["session"] == *name)?;
        Some(sessions.swap_remove(index))
    }

    fn core_runs(&self) -> bool {
        self.session().is_some_and(|one| one["state"] == "running")
    }
}

/// The variables that give a program these folders. Its shell reads no file of a person.
fn folders(config_home: &Path, runtime_dir: &Path) -> Vec<(&'static str, PathBuf)> {
    let base = config_home.parent().unwrap();
    vec![
        ("HOME", base.join("home")),
        ("XDG_CONFIG_HOME", config_home.to_path_buf()),
        ("XDG_STATE_HOME", base.join("state")),
        ("XDG_DATA_HOME", base.join("data")),
        ("XDG_CACHE_HOME", base.join("cache")),
        ("XDG_RUNTIME_DIR", runtime_dir.to_path_buf()),
        ("SHELL", PathBuf::from("/bin/sh")),
    ]
}

/// Core in the folders of a test, which ends with this value.
pub(super) struct SpawnedApollo(Place);

impl SpawnedApollo {
    pub(super) fn runs(&self) -> bool {
        self.0.core_runs()
    }

    /// The version of core and where it listens.
    pub(super) fn core(&self) -> (String, String) {
        let session = self.0.session().unwrap();
        let text = |name: &str| session[name].as_str().unwrap().to_owned();
        (text("version"), text("socket"))
    }
}

impl Drop for SpawnedApollo {
    fn drop(&mut self) {
        // It says so to whoever still listens, who then doesn't start core again.
        let _ = self
            .0
            .command(env!("CARGO_BIN_EXE_apollo"))
            .args(["server", "stop", "--all"])
            .output();
    }
}

pub(super) fn cleanup_spawned_apollo(spawned: SpawnedApollo, base: PathBuf) {
    drop(spawned);
    cleanup_test_base(&base);
}

pub(super) fn wait_for_socket(path: &Path, timeout: Duration) {
    let place = Place::of(path);
    assert!(
        wait_until(timeout, Duration::from_millis(25), || place.core_runs()),
        "no core runs behind {}",
        path.display()
    );
}

pub(super) fn spawn_apollo(
    config_home: &Path,
    runtime_dir: &Path,
    socket_path: &Path,
) -> SpawnedApollo {
    spawn_apollo_with_config(
        config_home,
        runtime_dir,
        socket_path,
        None,
        "onboarding = false\n",
    )
}

/// With the setting of core that shows the old text of a pane above its new shell.
pub(super) fn spawn_apollo_with_pane_history(
    config_home: &Path,
    runtime_dir: &Path,
    socket_path: &Path,
) -> SpawnedApollo {
    let of_core = config_home.join("apollo-core");
    fs::create_dir_all(&of_core).unwrap();
    fs::write(of_core.join("config.toml"), "restore_screen = true\n").unwrap();
    spawn_apollo(config_home, runtime_dir, socket_path)
}

pub(super) fn app_dir_name() -> &'static str {
    if cfg!(debug_assertions) {
        "apollo-dev"
    } else {
        "apollo"
    }
}

/// What the tests call the core of a named session.
pub(super) fn named_session_socket(config_home: &Path, session: &str) -> PathBuf {
    config_home
        .join(app_dir_name())
        .join("sessions")
        .join(session)
        .join("apollo.sock")
}

pub(super) fn spawn_named_server(
    config_home: &Path,
    runtime_dir: &Path,
    session: &str,
) -> SpawnedApollo {
    let place = Place {
        config_home: config_home.to_path_buf(),
        runtime_dir: runtime_dir.to_path_buf(),
        session: Some(session.to_owned()),
    };
    let socket = named_session_socket(config_home, session);
    start_core(place, &socket, None, "onboarding = false\n")
}

fn start_core(
    place: Place,
    socket_path: &Path,
    path_override: Option<&Path>,
    config_toml: &str,
) -> SpawnedApollo {
    fs::create_dir_all(place.config_home.join(app_dir_name())).unwrap();
    fs::create_dir_all(place.config_home.parent().unwrap().join("home")).unwrap();
    register_runtime_dir(&place.runtime_dir);
    fs::write(
        place.config_home.join(app_dir_name()).join("config.toml"),
        config_toml,
    )
    .unwrap();
    let mut start = place.core(&["start"]);
    if let Some(path) = path_override {
        start.env("PATH", path);
    }
    let started = start.output().unwrap();
    assert!(started.status.success(), "{started:?}");
    PLACES
        .lock()
        .unwrap()
        .insert(socket_path.to_path_buf(), place.clone());
    SpawnedApollo(place)
}

pub(super) fn run_named_cli(
    config_home: &Path,
    runtime_dir: &Path,
    args: &[&str],
) -> std::process::Output {
    run_named_cli_with_env(config_home, runtime_dir, args, &[])
}

pub(super) fn run_named_cli_with_env(
    config_home: &Path,
    runtime_dir: &Path,
    args: &[&str],
    envs: &[(&str, &Path)],
) -> std::process::Output {
    apollo_in(config_home, runtime_dir)
        .args(args)
        .envs(envs.iter().copied())
        .output()
        .unwrap()
}

/// `apollo` in these folders.
pub(super) fn apollo_in(config_home: &Path, runtime_dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_apollo"));
    command.envs(folders(config_home, runtime_dir));
    command
}

pub(super) fn run_named_cli_json(
    config_home: &Path,
    runtime_dir: &Path,
    args: &[&str],
) -> serde_json::Value {
    parse_cli_json_output(args, run_named_cli(config_home, runtime_dir, args))
}

pub(super) fn spawn_apollo_with_path(
    config_home: &Path,
    runtime_dir: &Path,
    socket_path: &Path,
    path_override: Option<&Path>,
) -> SpawnedApollo {
    spawn_apollo_with_config(
        config_home,
        runtime_dir,
        socket_path,
        path_override,
        "onboarding = false\n",
    )
}

pub(super) fn spawn_apollo_with_config(
    config_home: &Path,
    runtime_dir: &Path,
    socket_path: &Path,
    path_override: Option<&Path>,
    config_toml: &str,
) -> SpawnedApollo {
    let place = Place {
        config_home: config_home.to_path_buf(),
        runtime_dir: runtime_dir.to_path_buf(),
        session: None,
    };
    start_core(place, socket_path, path_override, config_toml)
}

fn apollo_at(socket_path: &Path) -> Command {
    Place::of(socket_path).command(env!("CARGO_BIN_EXE_apollo"))
}

pub(super) fn run_cli(socket_path: &Path, args: &[&str]) -> std::process::Output {
    apollo_at(socket_path).args(args).output().unwrap()
}

pub(super) fn run_cli_in_dir(
    socket_path: &Path,
    args: &[&str],
    current_dir: &Path,
) -> std::process::Output {
    apollo_at(socket_path)
        .args(args)
        .current_dir(current_dir)
        .output()
        .unwrap()
}

pub(super) fn pane_topology_snapshot(list_response: &serde_json::Value) -> Vec<serde_json::Value> {
    list_response["result"]["panes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pane| {
            serde_json::json!({
                "pane_id": pane["pane_id"],
                "terminal_id": pane["terminal_id"],
                "workspace_id": pane["workspace_id"],
                "tab_id": pane["tab_id"],
                "focused": pane["focused"],
            })
        })
        .collect()
}

pub(super) fn run_cli_json(socket_path: &Path, args: &[&str]) -> serde_json::Value {
    let output = run_cli(socket_path, args);
    parse_cli_json_output(args, output)
}

pub(super) fn run_cli_json_in_dir(
    socket_path: &Path,
    args: &[&str],
    current_dir: &Path,
) -> serde_json::Value {
    let output = run_cli_in_dir(socket_path, args, current_dir);
    parse_cli_json_output(args, output)
}

pub(super) fn parse_cli_json_output(
    args: &[&str],
    output: std::process::Output,
) -> serde_json::Value {
    assert!(
        output.status.success(),
        "command failed: apollo {}\nstatus: {:?}\nstderr: {}\nstdout: {}",
        args.join(" "),
        output.status.code(),
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );

    serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!(
            "failed to parse JSON response for `apollo {}`: {}\nstdout: {}\nstderr: {}",
            args.join(" "),
            err,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

pub(super) fn wait_until(
    timeout: Duration,
    interval: Duration,
    mut condition: impl FnMut() -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        thread::sleep(interval);
    }
    false
}

pub(super) fn pane_read_recent_contains(socket_path: &Path, pane_id: &str, expected: &str) -> bool {
    let output = run_cli(
        socket_path,
        &["pane", "read", pane_id, "--source", "recent"],
    );
    if !output.status.success() {
        return false;
    }
    String::from_utf8_lossy(&output.stdout).contains(expected)
}

pub(super) fn process_exists(pid: u32) -> bool {
    let result = unsafe { libc::kill(pid as i32, 0) };
    if result == 0 {
        true
    } else {
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

pub(super) fn wait_for_pid_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !process_exists(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    !process_exists(pid)
}

pub(super) fn wait_for_pid_file(pid_file: &Path, timeout: Duration) -> Result<u32, String> {
    const STABLE_PID_CONTENT_WINDOW: Duration = Duration::from_millis(250);

    let deadline = Instant::now() + timeout;
    let mut last_contents = String::new();
    let mut stable_candidate: Option<(String, u32, Instant)> = None;

    while Instant::now() < deadline {
        if let Ok(contents) = fs::read_to_string(pid_file) {
            let trimmed = contents.trim().to_string();
            last_contents = contents;

            if let Ok(pid) = trimmed.parse::<u32>() {
                match &stable_candidate {
                    Some((candidate_text, candidate_pid, stable_since))
                        if candidate_text == &trimmed && *candidate_pid == pid =>
                    {
                        if stable_since.elapsed() >= STABLE_PID_CONTENT_WINDOW {
                            return Ok(pid);
                        }
                    }
                    _ => {
                        stable_candidate = Some((trimmed, pid, Instant::now()));
                    }
                }
            } else {
                stable_candidate = None;
            }
        }

        thread::sleep(Duration::from_millis(25));
    }

    Err(format!(
        "pid file {} did not contain stable parseable pid before timeout; last contents={:?}",
        pid_file.display(),
        last_contents
    ))
}

#[test]
fn wait_for_pid_file_retries_until_pid_is_written() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let pid_file = base.join("delayed.pid");
    fs::write(&pid_file, "").unwrap();

    let writer = thread::spawn({
        let pid_file = pid_file.clone();
        move || {
            thread::sleep(Duration::from_millis(100));
            fs::write(pid_file, "424242\n").unwrap();
        }
    });

    let pid = wait_for_pid_file(&pid_file, Duration::from_secs(2)).unwrap();
    assert_eq!(pid, 424242);

    writer.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn wait_for_pid_file_errors_when_file_never_contains_pid() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let pid_file = base.join("empty.pid");
    fs::write(&pid_file, "").unwrap();

    let err = wait_for_pid_file(&pid_file, Duration::from_millis(150)).unwrap_err();
    assert!(
        err.contains("did not contain stable parseable pid"),
        "unexpected error: {err}"
    );

    cleanup_test_base(&base);
}

#[test]
fn wait_for_pid_file_rejects_unparseable_partial_write_until_stable_contents() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let pid_file = base.join("partial-race.pid");
    fs::write(&pid_file, "").unwrap();

    let writer = thread::spawn({
        let pid_file = pid_file.clone();
        move || {
            thread::sleep(Duration::from_millis(40));
            fs::write(&pid_file, "pid=").unwrap();
            thread::sleep(Duration::from_millis(40));
            fs::write(&pid_file, "pid=424242").unwrap();
            thread::sleep(Duration::from_millis(40));
            fs::write(&pid_file, "424242\n").unwrap();
        }
    });

    let start = Instant::now();
    let pid = wait_for_pid_file(&pid_file, Duration::from_secs(2)).unwrap();
    assert_eq!(pid, 424242);
    assert!(
        start.elapsed() >= Duration::from_millis(300),
        "helper should wait for stable complete contents, elapsed={:?}",
        start.elapsed()
    );

    writer.join().unwrap();
    cleanup_test_base(&base);
}

/// What `apollo api subscribe` prints, line by line.
pub(super) struct JsonLineReader {
    child: std::process::Child,
    lines: Receiver<serde_json::Value>,
}

impl JsonLineReader {
    /// The line has to come. A busy computer may need longer than `timeout` for it.
    pub(super) fn read_json_line(&mut self, timeout: Duration) -> serde_json::Value {
        self.try_read_json_line(timeout.max(Duration::from_secs(20)))
            .unwrap_or_else(|| panic!("timed out waiting for json line"))
    }

    pub(super) fn try_read_json_line(&mut self, timeout: Duration) -> Option<serde_json::Value> {
        match self.lines.recv_timeout(timeout) {
            Ok(line) => Some(line),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => panic!("the events ended"),
        }
    }
}

impl Drop for JsonLineReader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Runs a request for events in the way of a script. Its first line has the id of the request.
pub(super) fn open_subscription(socket_path: &Path, json: &str) -> JsonLineReader {
    let request: serde_json::Value = serde_json::from_str(json).unwrap();
    let mut child = apollo_at(socket_path)
        .args(["api", "subscribe", &request["params"].to_string()])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let (heard, lines) = channel();
    thread::spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            let mut line: serde_json::Value = serde_json::from_str(&line).unwrap();
            if line["id"] == "cli:api:subscribe" {
                line["id"] = request["id"].clone();
            }
            if heard.send(line).is_err() {
                return;
            }
        }
    });
    JsonLineReader { child, lines }
}

/// Runs a request in the way of a script: `apollo api call`.
pub(super) fn send_request(socket_path: &Path, json: &str) -> serde_json::Value {
    let request: serde_json::Value = serde_json::from_str(json).unwrap();
    let output = run_cli(
        socket_path,
        &[
            "api",
            "call",
            request["method"].as_str().unwrap(),
            &request["params"].to_string(),
        ],
    );
    let said = if output.status.success() {
        &output.stdout
    } else {
        &output.stderr
    };
    let mut answer: serde_json::Value =
        serde_json::from_slice(said).unwrap_or_else(|_| panic!("{json}: {output:?}"));
    assert_eq!(answer["id"], "cli:api:call");
    answer["id"] = request["id"].clone();
    answer
}
