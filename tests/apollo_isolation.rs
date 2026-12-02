// On unix `support` already loads this module; elsewhere include it directly.
#[cfg(not(unix))]
#[path = "support/apollo_env.rs"]
mod apollo_env;
#[cfg(not(unix))]
use apollo_env::WithoutApolloEnv;
#[cfg(unix)]
use support::WithoutApolloEnv;

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// A fresh directory this test owns: random name, and never reused.
fn exclusive_temp_dir() -> PathBuf {
    let suffix = RandomState::new().build_hasher().finish();
    let dir = std::env::temp_dir().join(format!(
        "apollo-isolation-{}-{suffix:016x}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).expect("temp dir must not already exist");
    dir
}

fn run_apollo(args: &[&str]) -> Output {
    let base = exclusive_temp_dir();
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .without_apollo_env()
        .args(args)
        .env("HERDR_SOCKET_PATH", base.join("missing.sock"))
        .env("XDG_CONFIG_HOME", &base)
        .env("XDG_STATE_HOME", base.join("state"))
        .env("HOME", &base)
        .env("XDG_RUNTIME_DIR", &base)
        .env_remove("HERDR_CLIENT_SOCKET_PATH")
        .env_remove("HERDR_ENV")
        .env_remove("HERDR_PANE_ID")
        .env_remove("HERDR_SESSION")
        .stdin(Stdio::null())
        .output()
        .expect("run apollo");
    let _ = std::fs::remove_dir_all(&base);
    output
}

/// Runs git in the source tree, ignoring any repo the caller's env points at.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

enum ExpectedCommit {
    Exact(String),
    /// Dev build with only a packed ref and no HEAD reflog (the build.rs shortcut): check the SHA shape.
    AnyShortSha,
}

fn expected_commit() -> ExpectedCommit {
    if let Some(value) = option_env!("APOLLO_BUILD_COMMIT_OVERRIDE")
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return ExpectedCommit::Exact(value.chars().take(12).collect());
    }
    let Some(sha) = git(&["rev-parse", "--short", "HEAD"]) else {
        return ExpectedCommit::Exact("unknown".to_string());
    };
    let has_head_reflog = git(&["rev-parse", "--git-path", "logs/HEAD"])
        .is_some_and(|path| Path::new(env!("CARGO_MANIFEST_DIR")).join(path).exists());
    // build.rs watches the loose branch ref, so a loose ref also gives an exact SHA.
    let has_loose_branch_ref = git(&["symbolic-ref", "-q", "HEAD"])
        .and_then(|branch_ref| git(&["rev-parse", "--git-path", &branch_ref]))
        .is_some_and(|path| Path::new(env!("CARGO_MANIFEST_DIR")).join(path).exists());
    if has_head_reflog || has_loose_branch_ref {
        ExpectedCommit::Exact(sha)
    } else {
        ExpectedCommit::AnyShortSha
    }
}

#[test]
fn version_matches_independent_git() {
    let output = run_apollo(&["--version"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let prefix = format!("apollo 0.1.0 (herdr {} ", env!("CARGO_PKG_VERSION"));
    let commit = stdout
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(")\n"))
        .unwrap_or_else(|| panic!("unexpected version line: {stdout:?}"));
    match expected_commit() {
        ExpectedCommit::Exact(expected) => assert_eq!(commit, expected, "{stdout:?}"),
        ExpectedCommit::AnyShortSha => assert!(
            commit.len() >= 4 && commit.chars().all(|c| c.is_ascii_hexdigit()),
            "{stdout:?}"
        ),
    }
}

#[test]
fn nested_help_says_apollo() {
    for (args, usage) in [
        (&["--help"][..], "Usage: apollo"),
        (&["session", "--help"][..], "Usage: apollo session"),
        (&["pane", "--help"][..], "Usage: apollo pane"),
        (&["pane", "help"][..], "Usage: apollo pane"),
        (
            &["pane", "send-text", "--help"][..],
            "Usage: apollo pane send-text",
        ),
    ] {
        let output = run_apollo(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.contains(usage), "{args:?} missing {usage:?}: {help}");
        assert!(
            !help.contains("herdr "),
            "{args:?} still names herdr commands: {help}"
        );
    }
}

#[test]
fn usage_error_says_apollo() {
    let output = run_apollo(&["pane", "run"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Usage: apollo pane run"), "{stderr}");

    let output = run_apollo(&["pane", "unknown-command"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Usage: apollo pane"), "{stderr}");
    assert!(!stderr.contains("Usage: pane"), "{stderr}");
}

// ---------------------------------------------------------------------------
// App dir isolation (unix): every test runs in its own short /tmp sandbox so
// session sockets fit, and stops every server it starts.
// ---------------------------------------------------------------------------

#[cfg(unix)]
pub mod support;
#[cfg(unix)]
#[path = "support/terminal_screen.rs"]
mod terminal_screen;

#[cfg(unix)]
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::{symlink, FileTypeExt, MetadataExt, PermissionsExt},
    os::unix::net::{UnixListener, UnixStream},
    os::unix::process::CommandExt,
    sync::atomic::{AtomicUsize, Ordering},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[cfg(unix)]
const REMOVED_ENV: &[&str] = &[
    "HERDR_SOCKET_PATH",
    "HERDR_CLIENT_SOCKET_PATH",
    "HERDR_CONFIG_PATH",
    "HERDR_ENV",
    "HERDR_PANE_ID",
    "HERDR_TAB_ID",
    "HERDR_WORKSPACE_ID",
    "HERDR_SESSION",
    "HERDR_STARTUP_CWD",
    "APOLLO_ENV",
    "APOLLO_SESSION",
    "APOLLO_PANE_ID",
    "APOLLO_TAB_ID",
    "APOLLO_WORKSPACE_ID",
    "APOLLO_BIN_PATH",
    "APOLLO_CONFIG_PATH",
    "TMUX",
];

#[cfg(unix)]
fn app_dir() -> &'static str {
    if cfg!(debug_assertions) {
        "apollo-dev"
    } else {
        "apollo"
    }
}

/// A short, fresh root under /tmp with its own config, state, runtime and home.
/// Drop stops the servers holding its own sockets, read at teardown time, then
/// deletes the root. Spawned processes are owned through live handles
/// (`OwnedServer`, `PtyApollo`) that stop them on drop; no numeric pid is kept.
#[cfg(unix)]
struct Sandbox {
    root: PathBuf,
}

#[cfg(unix)]
impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = PathBuf::from(format!(
            "/tmp/ai-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).expect("sandbox must not already exist");
        for dir in ["c", "s", "r", "h"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        Self { root }
    }

    fn config_home(&self) -> PathBuf {
        self.root.join("c")
    }

    fn state_home(&self) -> PathBuf {
        self.root.join("s")
    }

    fn own_root(&self) -> PathBuf {
        self.config_home().join(app_dir())
    }

    fn write_config(&self) {
        fs::create_dir_all(self.own_root()).unwrap();
        fs::write(self.own_root().join("config.toml"), "onboarding = false\n").unwrap();
    }

    fn env(&self) -> Vec<(&'static str, std::ffi::OsString)> {
        vec![
            ("XDG_CONFIG_HOME", self.config_home().into()),
            ("XDG_STATE_HOME", self.state_home().into()),
            ("XDG_RUNTIME_DIR", self.root.join("r").into()),
            ("HOME", self.root.join("h").into()),
            ("SHELL", "/bin/sh".into()),
            ("HERDR_DISABLE_SOUND", "1".into()),
            // Spawn daemons directly, never as jobs in the GUI launchd domain.
            ("SSH_CONNECTION", "apollo-test 0 apollo-test 0".into()),
        ]
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_apollo")).without_apollo_env();
        command.args(args).current_dir(&self.root);
        for key in REMOVED_ENV {
            command.env_remove(key);
        }
        command.envs(self.env());
        command
    }

    /// Runs a command that must finish within 30 seconds.
    fn run(&self, args: &[&str]) -> Output {
        self.run_with_env(args, &[])
    }

    fn run_with_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
        let child = self
            .command(args)
            .envs(extra_env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run apollo");
        wait_output(child, Duration::from_secs(30), args)
    }

    fn spawn_server(&self, args: &[&str]) -> OwnedServer {
        OwnedServer(
            self.command(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn apollo server"),
        )
    }

    fn pty(&self, args: &[&str]) -> PtyApollo {
        self.pty_with_env(args, &[])
    }

    fn pty_with_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> PtyApollo {
        use portable_pty::{native_pty_system, CommandBuilder, PtySize};
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_apollo")).without_apollo_env();
        command.args(args);
        command.cwd(&self.root);
        for key in REMOVED_ENV {
            command.env_remove(key);
        }
        for (key, value) in self.env() {
            command.env(key, value);
        }
        for (key, value) in extra_env {
            command.env(key, value);
        }
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let output = Arc::new(Mutex::new(Vec::new()));
        let mut reader = pair.master.try_clone_reader().unwrap();
        let sink = output.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        PtyApollo {
            _master: pair.master,
            child,
            output,
        }
    }
}

#[cfg(unix)]
impl Drop for Sandbox {
    fn drop(&mut self) {
        // Safety net after a failed assertion: servers the test started
        // indirectly (a launch daemon, a handoff replacement) hold this
        // sandbox's own sockets. Never matched by command line.
        // First ask the sandbox's own server to stop (needs no lsof), then
        // kill any socket holder lsof still finds. Never panic in drop.
        if let Ok(mut child) = self
            .command(&["server", "stop"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(25));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut pids = Vec::new();
        for socket in sockets_under(&self.root) {
            if let Ok(output) = Command::new("lsof").arg("-t").arg(&socket).output() {
                pids.extend(
                    String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .filter_map(|line| line.trim().parse::<u32>().ok())
                        .filter(|pid| *pid != std::process::id()),
                );
            }
        }
        pids.sort_unstable();
        pids.dedup();
        for pid in pids {
            terminate(pid);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A server process this test spawned; stopped on drop while still running.
#[cfg(unix)]
struct OwnedServer(std::process::Child);

#[cfg(unix)]
impl std::ops::Deref for OwnedServer {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(unix)]
impl std::ops::DerefMut for OwnedServer {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[cfg(unix)]
impl Drop for OwnedServer {
    fn drop(&mut self) {
        // try_wait reaps: a reaped child is never signalled again.
        if matches!(self.0.try_wait(), Ok(None)) {
            // SAFETY: signals this live child, still unreaped.
            unsafe { libc::kill(self.0.id() as libc::pid_t, libc::SIGTERM) };
            if wait_child(&mut self.0, Duration::from_secs(3)).is_none() {
                let _ = self.0.wait();
            }
        }
    }
}

#[cfg(unix)]
struct PtyApollo {
    _master: Box<dyn portable_pty::MasterPty + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    output: Arc<Mutex<Vec<u8>>>,
}

#[cfg(unix)]
impl PtyApollo {
    fn screen(&self) -> String {
        terminal_screen::text(&self.output.lock().unwrap(), 80, 24)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    fn wait_exit(&mut self, timeout: Duration) -> Option<portable_pty::ExitStatus> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.child.try_wait() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }
}

#[cfg(unix)]
impl Drop for PtyApollo {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.wait_exit(Duration::from_secs(2));
        }
    }
}

#[cfg(unix)]
fn wait_output(mut child: std::process::Child, timeout: Duration, args: &[&str]) -> Output {
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let status = wait_child(&mut child, timeout)
        .unwrap_or_else(|| panic!("apollo {args:?} did not finish within {timeout:?}"));
    Output {
        status,
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
    }
}

/// Waits for `child`; kills it and returns None on timeout.
#[cfg(unix)]
fn wait_child(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[cfg(unix)]
fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Every entry under `root` (links not followed), sorted.
#[cfg(unix)]
fn entries_under(root: &Path) -> Vec<(PathBuf, fs::Metadata)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path.clone());
            }
            out.push((path, meta));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[cfg(unix)]
fn sockets_under(root: &Path) -> Vec<PathBuf> {
    entries_under(root)
        .into_iter()
        .filter(|(_, meta)| meta.file_type().is_socket())
        .map(|(path, _)| path)
        .collect()
}

/// Path, mode and SHA-256 of every entry under `root`.
#[cfg(unix)]
fn fingerprint(root: &Path) -> Vec<(PathBuf, u32, String)> {
    use sha2::{Digest, Sha256};
    entries_under(root)
        .into_iter()
        .map(|(path, meta)| {
            let digest = if meta.is_file() {
                format!("{:x}", Sha256::digest(fs::read(&path).unwrap()))
            } else {
                String::new()
            };
            (path, meta.mode(), digest)
        })
        .collect()
}

#[cfg(unix)]
fn log_files_under(root: &Path) -> Vec<PathBuf> {
    entries_under(root)
        .into_iter()
        .filter(|(path, _)| path.extension().is_some_and(|ext| ext == "log"))
        .map(|(path, _)| path)
        .collect()
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

/// Pids, other than this test's, that hold the Unix socket at `path`.
#[cfg(unix)]
fn socket_holders(path: &Path) -> Vec<u32> {
    // lsof is required: an empty result without it would hide a live daemon
    // (leaked by teardown, or uncounted by the decoy check).
    let output = Command::new("lsof")
        .arg("-t")
        .arg(path)
        .output()
        .expect("lsof is required by apollo_isolation tests");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .filter(|pid| *pid != std::process::id())
        .collect()
}

/// Whether `pid` still runs. Never reaps: only `Child` handles reap their
/// own processes. A zombie (exited, not yet reaped) counts as stopped.
#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the pid exists.
    if unsafe { libc::kill(pid as libc::pid_t, 0) } != 0 {
        return false;
    }
    // kill(pid, 0) succeeded, so the pid exists. Only a confirmed zombie
    // counts as stopped; an unknown state (ps failed or printed nothing while
    // the pid still exists) counts as alive.
    let state = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_default();
    !state.starts_with('Z')
}

/// Stops a process this test started: SIGTERM, then SIGKILL after 3 seconds.
#[cfg(unix)]
fn terminate(pid: u32) {
    if !process_alive(pid) {
        return;
    }
    // SAFETY: signals a server this test started.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    if !support::wait_until(Duration::from_secs(3), Duration::from_millis(25), || {
        !process_alive(pid)
    }) {
        // SAFETY: as above.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    }
}

#[cfg(unix)]
fn listening(path: &Path) -> bool {
    UnixStream::connect(path).is_ok()
}

#[cfg(unix)]
fn api_request(socket: &Path, request: serde_json::Value) -> serde_json::Value {
    let mut stream = UnixStream::connect(socket).expect("connect api socket");
    writeln!(stream, "{request}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).expect("api response json")
}

#[cfg(unix)]
fn seed_stock(stock: &Path) {
    fs::create_dir_all(stock.join("sessions/work")).unwrap();
    fs::write(stock.join("session.json"), b"{\"stock\":true}").unwrap();
    fs::write(
        stock.join("sessions/work/session.json"),
        b"{\"stock\":\"work\"}",
    )
    .unwrap();
    fs::set_permissions(stock, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn stock_root_alias_refused_before_any_write() {
    let sandbox = Sandbox::new();
    let config = sandbox.config_home();
    let stock = config.join("herdr");
    seed_stock(&stock);
    let before = fingerprint(&stock);
    let own = sandbox.own_root();

    for target in [
        stock.clone(),
        stock.join("sessions/work"),
        config.join("missing"),
    ] {
        symlink(&target, &own).unwrap();
        let output = sandbox.run(&["server"]);
        assert!(!output.status.success(), "{target:?}: {output:?}");
        assert!(
            stderr_text(&output).contains("resolves to herdr's own directory"),
            "{target:?}: {output:?}"
        );
        assert_eq!(mode(&stock), 0o755);
        assert_eq!(fingerprint(&stock), before);
        assert!(!config.join("missing").exists());
        assert!(sockets_under(&sandbox.root).is_empty());
        assert!(
            !entries_under(&sandbox.root)
                .iter()
                .any(|(path, _)| path.extension().is_some_and(|ext| ext == "log")),
            "no log file is written"
        );
        fs::remove_file(&own).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn stock_root_alias_descendant_stop_refused() {
    let sandbox = Sandbox::new();
    let stock = sandbox.config_home().join("herdr");
    seed_stock(&stock);
    let mock_path = stock.join("sessions/work/herdr.sock");
    let mock = UnixListener::bind(&mock_path).unwrap();
    mock.set_nonblocking(true).unwrap();
    let before = fingerprint(&stock);
    symlink(stock.join("sessions/work"), sandbox.own_root()).unwrap();

    let output = sandbox.run(&["server", "stop"]);

    assert!(!output.status.success(), "{output:?}");
    assert!(
        stderr_text(&output).contains("resolves to herdr's own directory"),
        "{output:?}"
    );
    assert_eq!(
        mock.accept().map(|_| ()).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "apollo must never connect to herdr's socket"
    );
    assert!(listening(&mock_path), "the mock stays alive");
    assert_eq!(fingerprint(&stock), before);
    assert_eq!(mode(&stock), 0o755);
}

#[cfg(unix)]
#[test]
fn private_roots_before_socket_and_log() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let own = sandbox.own_root();
    fs::set_permissions(&own, fs::Permissions::from_mode(0o755)).unwrap();
    let socket = support::apollo_socket_path(&sandbox.config_home(), None);

    let mut server = sandbox.spawn_server(&["server"]);
    assert!(
        support::wait_until(Duration::from_secs(10), Duration::from_millis(25), || {
            listening(&socket)
        }),
        "server did not listen at {}",
        socket.display()
    );

    assert_eq!(mode(&own), 0o700);
    assert_eq!(mode(&sandbox.state_home().join(app_dir())), 0o700);
    assert_eq!(socket.parent(), Some(own.as_path()));
    assert!(own.join("herdr-server.log").is_file());

    let stop = sandbox.run(&["server", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
    assert!(wait_child(&mut server, Duration::from_secs(10)).is_some());
}

#[cfg(unix)]
#[test]
fn overlong_session_refused_before_spawn() {
    let sandbox = Sandbox::new();
    let sessions = sandbox.own_root().join("sessions");
    // herdr.sock ends at byte 103 and fits; herdr-client.sock ends at 110.
    let prefix = format!("ovl{}x", std::process::id());
    let len = 110 - sessions.as_os_str().len() - "/herdr-client.sock".len() - 1;
    assert!(len <= 64 && len > prefix.len());
    let name = format!("{prefix}{}", "x".repeat(len - prefix.len()));

    for args in [
        vec!["--session", name.as_str()],
        vec!["--session", name.as_str(), "server"],
    ] {
        let output = sandbox.run(&args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        assert!(
            stderr_text(&output).contains("longer than 103 bytes"),
            "{args:?}: {output:?}"
        );
    }

    // An env-selected session: the direct server path refuses before it
    // binds or logs.
    let output = sandbox.run_with_env(&["server"], &[("APOLLO_SESSION", &name)]);
    assert!(!output.status.success(), "{output:?}");
    assert!(
        stderr_text(&output).contains("longer than 103 bytes"),
        "{output:?}"
    );
    assert!(sockets_under(&sandbox.root).is_empty());
    assert!(log_files_under(&sandbox.root).is_empty());

    // The launch path: the daemon spawn returns the error, so no server
    // ever binds or logs.
    let mut client = sandbox.pty_with_env(&[], &[("APOLLO_SESSION", &name)]);
    let status = client
        .wait_exit(Duration::from_secs(15))
        .expect("launch exits");
    assert!(!status.success());
    assert!(
        support::wait_until(Duration::from_secs(2), Duration::from_millis(25), || {
            client.text().contains("longer than 103 bytes")
        }),
        "{}",
        client.text()
    );
    assert!(sockets_under(&sandbox.root).is_empty());
    assert!(
        !log_files_under(&sandbox.root)
            .iter()
            .any(|path| path.ends_with("herdr-server.log")),
        "no server ever started"
    );
}

#[cfg(unix)]
#[test]
fn stock_fixture_is_invisible() {
    let sandbox = Sandbox::new();
    let mut stock_roots = Vec::new();
    for base in [sandbox.config_home(), sandbox.state_home()] {
        for name in ["herdr", "herdr-dev"] {
            let stock = base.join(name);
            seed_stock(&stock);
            fs::create_dir_all(stock.join("plugins/x")).unwrap();
            fs::write(stock.join("plugins/x/herdr-plugin.toml"), b"id = \"x\"\n").unwrap();
            fs::create_dir_all(stock.join("client")).unwrap();
            fs::write(stock.join("client/endpoints.json"), b"{\"profiles\":[]}").unwrap();
            stock_roots.push(stock);
        }
    }
    let before: Vec<_> = stock_roots.iter().map(|root| fingerprint(root)).collect();

    let list = sandbox.run(&["session", "list", "--json"]);
    assert!(list.status.success(), "{list:?}");
    let listed: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    let names: Vec<_> = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, vec!["default"]);

    let delete = sandbox.run(&["session", "delete", "work"]);
    assert!(delete.status.success(), "{delete:?}");
    let stop = sandbox.run(&["session", "stop", "work"]);
    assert!(
        !stop.status.success(),
        "nothing of apollo's is running: {stop:?}"
    );

    let after: Vec<_> = stock_roots.iter().map(|root| fingerprint(root)).collect();
    assert_eq!(after, before);
}

#[cfg(unix)]
#[test]
fn cold_start_socket_paths() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let config_home = sandbox.config_home();
    for (args, session, stop) in [
        (vec![], None, vec!["server", "stop"]),
        (vec!["--session", "default"], None, vec!["server", "stop"]),
        (
            vec!["--session", "apollo"],
            Some("apollo"),
            vec!["session", "stop", "apollo"],
        ),
    ] {
        let socket = support::apollo_socket_path(&config_home, session);
        let client_socket = socket.with_file_name("herdr-client.sock");
        let mut client = sandbox.pty(&args);
        assert!(
            support::wait_until(Duration::from_secs(20), Duration::from_millis(25), || {
                listening(&socket) && listening(&client_socket)
            }),
            "{args:?}: no server at {}; output: {}",
            socket.display(),
            client.text()
        );
        let mut sockets = sockets_under(&sandbox.root);
        sockets.sort();
        assert_eq!(sockets, vec![client_socket, socket.clone()], "{args:?}");

        let stopped = sandbox.run(&stop);
        assert!(stopped.status.success(), "{args:?}: {stopped:?}");
        assert!(!listening(&socket), "{args:?}");
        assert!(
            client.wait_exit(Duration::from_secs(10)).is_some(),
            "{args:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn one_resolver_real_attach_and_handoff() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let socket = support::apollo_socket_path(&sandbox.config_home(), Some("work"));
    let mut old_server = sandbox.spawn_server(&["--session", "work", "server"]);
    assert!(
        support::wait_until(Duration::from_secs(10), Duration::from_millis(25), || {
            listening(&socket)
        }),
        "server did not listen at {}",
        socket.display()
    );

    let list = sandbox.run(&["session", "list", "--json"]);
    assert!(list.status.success(), "{list:?}");
    let listed: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    let work = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["name"] == "work")
        .expect("work is listed")
        .clone();
    assert_eq!(work["running"], true, "{work}");
    let path = PathBuf::from(work["socket_path"].as_str().unwrap());
    assert_eq!(path, socket);

    let handoff = sandbox.run(&["--session", "work", "server", "live-handoff"]);
    assert!(handoff.status.success(), "{handoff:?}");
    assert!(
        wait_child(&mut old_server, Duration::from_secs(10)).is_some(),
        "old server exits after handoff"
    );
    // The replacement server is the one now holding the session's socket.
    let old_pid = old_server.id();
    let mut new_pid = None;
    assert!(
        support::wait_until(Duration::from_secs(10), Duration::from_millis(25), || {
            new_pid = socket_holders(&path)
                .into_iter()
                .find(|pid| *pid != old_pid);
            new_pid.is_some() && listening(&path)
        }),
        "no new server listens at {}",
        path.display()
    );
    let new_pid = new_pid.unwrap();

    let client = sandbox.pty(&["session", "attach", "work"]);
    let mut pane_id = None;
    assert!(
        support::wait_until(Duration::from_secs(15), Duration::from_millis(50), || {
            let panes = api_request(
                &path,
                serde_json::json!({"id":"panes","method":"pane.list","params":{}}),
            );
            pane_id = panes["result"]["panes"][0]["pane_id"]
                .as_str()
                .map(str::to_string);
            pane_id.is_some()
        }),
        "attached client has no pane; output: {}",
        client.text()
    );
    let pane_id = pane_id.unwrap();
    for request in [
        serde_json::json!({"id":"text","method":"pane.send_text","params":{"pane_id":pane_id,"text":"echo apollo-attach-$((40+2))"}}),
        serde_json::json!({"id":"enter","method":"pane.send_keys","params":{"pane_id":pane_id,"keys":["Enter"]}}),
    ] {
        assert_eq!(api_request(&path, request)["result"]["type"], "ok");
    }
    assert!(
        support::wait_until(Duration::from_secs(15), Duration::from_millis(50), || {
            client.screen().contains("apollo-attach-42")
        }),
        "attach did not draw the pane: {}",
        client.screen()
    );

    let session_dir = path.parent().unwrap().to_path_buf();
    // Session saves are debounced by 5 seconds.
    let saved = session_dir.join("session.json");
    assert!(
        support::wait_until(Duration::from_secs(15), Duration::from_millis(50), || {
            saved.is_file()
        }),
        "the running session was never saved"
    );
    let saved_before = fs::read(&saved).unwrap();
    let delete = sandbox.run(&["session", "delete", "work"]);
    assert!(!delete.status.success(), "{delete:?}");
    assert!(stderr_text(&delete).contains("is running"), "{delete:?}");
    assert_eq!(
        fs::read(session_dir.join("session.json")).unwrap(),
        saved_before
    );
    assert!(session_dir.is_dir());

    let stop = sandbox.run(&["session", "stop", "work"]);
    assert!(stop.status.success(), "{stop:?}");
    assert!(!path.exists(), "stop removes {}", path.display());
    assert!(
        support::wait_until(Duration::from_secs(5), Duration::from_millis(25), || {
            !process_alive(new_pid)
        }),
        "replacement server {new_pid} still running"
    );
    drop(client);
}

#[cfg(unix)]
#[test]
fn named_session_target_checked_before_any_change() {
    let sandbox = Sandbox::new();
    let stock = sandbox.config_home().join("herdr");
    seed_stock(&stock);
    let before = fingerprint(&stock);
    let own = sandbox.own_root();
    fs::create_dir_all(own.join("sessions")).unwrap();
    fs::set_permissions(&own, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(stock.join("sessions/work"), own.join("sessions/work")).unwrap();

    for args in [
        &["session", "stop", "work"][..],
        &["session", "delete", "work"][..],
        &["session", "stop", "--json", "work"][..],
        &["session", "attach", "work"][..],
    ] {
        let output = sandbox.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        assert!(
            stderr_text(&output).contains("resolves to herdr's own directory"),
            "{args:?}: {output:?}"
        );
        assert_eq!(mode(&own), 0o755, "{args:?}: config root unchanged");
        assert!(
            !sandbox.state_home().join(app_dir()).exists(),
            "{args:?}: state root not created"
        );
        assert!(own.join("sessions/work").is_symlink());
        assert_eq!(fingerprint(&stock), before, "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn aliased_state_root_refused_before_config_root_changes() {
    let sandbox = Sandbox::new();
    let stock = sandbox.state_home().join("herdr");
    seed_stock(&stock);
    let before = fingerprint(&stock);
    let own = sandbox.own_root();
    fs::create_dir_all(&own).unwrap();
    fs::set_permissions(&own, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&stock, sandbox.state_home().join(app_dir())).unwrap();

    for args in [&["session", "list"][..], &["server"][..]] {
        let output = sandbox.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        assert!(
            stderr_text(&output).contains("resolves to herdr's own directory"),
            "{args:?}: {output:?}"
        );
        assert_eq!(mode(&own), 0o755, "{args:?}: config root unchanged");
        assert_eq!(mode(&stock), 0o755);
        assert_eq!(fingerprint(&stock), before, "{args:?}");
        assert!(sockets_under(&sandbox.root).is_empty());
    }
}

/// Every test that runs the apollo binary gives it temp app roots and a temp
/// HOME, so `just test` never touches the developer's real apollo roots.
#[test]
fn every_test_spawn_isolates_app_roots() {
    let tests_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut files = Vec::new();
    let mut stack = vec![tests_dir.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut offenders = Vec::new();
    for file in files {
        let source = std::fs::read_to_string(&file).unwrap();
        for start in [
            "Command::new(env!(\"CARGO_BIN_EXE_apollo\"))",
            "CommandBuilder::new(env!(\"CARGO_BIN_EXE_apollo\"))",
        ]
        .iter()
        .flat_map(|needle| source.match_indices(needle).map(|(at, _)| at))
        {
            let rest = &source[start..];
            let end = [
                ".output()",
                ".spawn()",
                ".status()",
                "spawn_command(",
                "\n}",
            ]
            .iter()
            .filter_map(|marker| rest.find(marker))
            .min()
            .unwrap_or(rest.len());
            let window = &rest[..end];
            // `x.env()` is a helper (Sandbox, AppRoot) that sets all three.
            let isolated = window.contains("app_roots_env(")
                || window.contains(".env()")
                || ["\"XDG_CONFIG_HOME\"", "\"XDG_STATE_HOME\"", "\"HOME\""]
                    .iter()
                    .all(|key| window.contains(key));
            // Integration commands also honour per-agent config dirs.
            let isolated = isolated
                && (!window.contains("\"integration\"")
                    || window.contains(".without_agent_dirs()"));
            // The developer's shell may export APOLLO_SESSION and friends.
            let isolated = isolated
                && [
                    "without_apollo_env(",
                    "isolate_herdr_test_process(",
                    "REMOVED_ENV",
                ]
                .iter()
                .any(|helper| window.contains(helper));
            if !isolated {
                let line = source[..start].lines().count() + 1;
                let name = file.strip_prefix(&tests_dir).unwrap().display().to_string();
                offenders.push(format!("{name}:{line}"));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "spawns without temp XDG_CONFIG_HOME, XDG_STATE_HOME and HOME, cleared inherited APOLLO_* (and, for integration commands, cleared agent dirs):\n{}",
        offenders.join("\n")
    );
}

/// A test base that teardown deletes recursively must be one the test
/// created exclusively (`support::claim_test_dir` / `AppRoot::create` /
/// `create_dir`), never a path it merely named and then `create_dir_all`'d:
/// that would adopt, then delete, a directory that already existed.
#[test]
fn test_base_dirs_are_claimed_exclusively() {
    let tests_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut offenders = Vec::new();
    let mut stack = vec![tests_dir.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let name = path.strip_prefix(&tests_dir).unwrap().display().to_string();
            let source = std::fs::read_to_string(&path).unwrap();
            let lines: Vec<&str> = source.lines().collect();
            for (index, line) in lines.iter().enumerate() {
                let at = format!("{name}:{}", index + 1);
                // A named base created non-exclusively.
                let bare_base = ["base", "root", "temp_dir", "self.root"]
                    .iter()
                    .any(|base| {
                        line.contains(&format!("create_dir_all(&{base})"))
                            || line.contains(&format!("create_dir_all({base})"))
                    });
                if bare_base {
                    offenders.push(format!("{at}: create_dir_all on a test base"));
                }
                // A formatted temp path must be claimed where it is built.
                let temp_literal = line.contains("format!(\"/tmp/")
                    || line.contains("format!(\"/var/tmp/")
                    || line.trim_start().starts_with("\"/tmp/")
                    || line.trim_start().starts_with("\"/var/tmp/")
                    || line.contains("temp_dir().join(format!(");
                if temp_literal {
                    let window =
                        lines[index.saturating_sub(3)..(index + 20).min(lines.len())].join("\n");
                    let claimed = [
                        "claim_test_dir",
                        "AppRoot::create(",
                        "Self::create(",
                        "create_dir(&",
                        "unclaimed-ok:",
                    ]
                    .iter()
                    .any(|claim| window.contains(claim));
                    if !claimed {
                        offenders.push(format!("{at}: temp base not created exclusively"));
                    }
                }
            }
        }
    }
    offenders.sort();
    offenders.dedup();
    assert!(
        offenders.is_empty(),
        "test bases that teardown may delete without owning:\n{}",
        offenders.join("\n")
    );
}

/// Cleanup helpers delete the directory they are given, so a test may only
/// hand them a directory it created, never a literal path.
#[test]
fn cleanup_helpers_get_only_test_owned_dirs() {
    let tests_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut offenders = Vec::new();
    let mut stack = vec![tests_dir.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            for (index, line) in source.lines().enumerate() {
                let calls_cleanup =
                    line.contains("cleanup_spawned_herdr(") || line.contains("cleanup_test_base(");
                if calls_cleanup && !line.contains("fn ") && line.contains("from(\"/") {
                    let name = path.strip_prefix(&tests_dir).unwrap().display();
                    offenders.push(format!("{name}:{}", index + 1));
                }
            }
        }
    }
    offenders.sort();
    assert!(
        offenders.is_empty(),
        "cleanup given a path the test does not own:\n{}",
        offenders.join("\n")
    );
}

#[cfg(unix)]
#[test]
fn teardown_signals_only_processes_the_test_started() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let socket = support::apollo_socket_path(&sandbox.config_home(), None);
    // Not started by the sandbox: its command line only names the sandbox path.
    // `; :` keeps the shell (and its argv naming the sandbox) alive; its own
    // process group lets the test stop the shell and its sleep together.
    let mut bystander = Command::new("/bin/sh")
        .args(["-c", "sleep 30; :", "bystander"])
        .arg(&sandbox.root)
        .process_group(0)
        .spawn()
        .unwrap();
    let mut server = sandbox.spawn_server(&["server"]);
    assert!(
        support::wait_until(Duration::from_secs(10), Duration::from_millis(25), || {
            listening(&socket)
        }),
        "server did not listen at {}",
        socket.display()
    );

    // The sandbox stops the server holding its socket; the test's own handle
    // observes the exit (no numeric pid is reused after reaping).
    drop(sandbox);
    let server_exited = wait_child(&mut server, Duration::from_secs(5)).is_some();

    let bystander_alive = matches!(bystander.try_wait(), Ok(None));
    // SAFETY: signals the process group this test created.
    unsafe { libc::killpg(bystander.id() as libc::pid_t, libc::SIGKILL) };
    let _ = bystander.wait();
    assert!(
        bystander_alive,
        "teardown signalled a process it did not start"
    );
    assert!(server_exited, "teardown left the started server running");
}

#[cfg(unix)]
#[test]
fn machine_and_remote_dispatch_check_roots_first() {
    let sandbox = Sandbox::new();
    let stock = sandbox.config_home().join("herdr");
    seed_stock(&stock);
    let before = fingerprint(&stock);
    symlink(&stock, sandbox.own_root()).unwrap();

    for args in [
        &["--machine", "vps", "workspace", "list"][..],
        &["--remote", "unreachable.invalid"][..],
    ] {
        let output = sandbox.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        assert!(
            stderr_text(&output).contains("resolves to herdr's own directory"),
            "{args:?}: {output:?}"
        );
        assert_eq!(mode(&stock), 0o755, "{args:?}");
        assert_eq!(fingerprint(&stock), before, "{args:?}");
    }

    // With safe roots, machine dispatch still runs (SSH is not disabled).
    fs::remove_file(sandbox.own_root()).unwrap();
    let output = sandbox.run(&["--machine", "vps", "workspace", "list"]);
    assert!(
        stderr_text(&output).contains("unknown machine 'vps'"),
        "{output:?}"
    );
}

#[cfg(unix)]
#[test]
fn linked_sessions_dir_refused_before_any_root_changes() {
    let sandbox = Sandbox::new();
    let stock = sandbox.config_home().join("herdr");
    seed_stock(&stock);
    let before = fingerprint(&stock);
    let own = sandbox.own_root();
    fs::create_dir_all(&own).unwrap();
    fs::set_permissions(&own, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(stock.join("sessions"), own.join("sessions")).unwrap();

    for args in [&["session", "list"][..], &["server"][..]] {
        let output = sandbox.run(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        assert!(
            stderr_text(&output).contains("resolves to herdr's own directory"),
            "{args:?}: {output:?}"
        );
        assert_eq!(mode(&own), 0o755, "{args:?}: config root unchanged");
        assert!(
            !sandbox.state_home().join(app_dir()).exists(),
            "{args:?}: state root not created"
        );
        assert!(sockets_under(&sandbox.root).is_empty(), "{args:?}");
        assert_eq!(fingerprint(&stock), before, "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn overlong_stock_socket_override_is_ignored() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    // An API socket override that fits (103 bytes) but whose derived
    // `-client.sock` (110 bytes) would not. Apollo never reads it.
    let dir = sandbox.root.join("o");
    let stem_len = 103 - dir.as_os_str().len() - "/.sock".len();
    let api = dir.join(format!("{}.sock", "a".repeat(stem_len)));
    assert_eq!(api.as_os_str().len(), 103);
    let api = api.to_str().unwrap().to_owned();
    let socket = support::apollo_socket_path(&sandbox.config_home(), Some("s"));

    let _server = sandbox.spawn_server_with_env(
        &["server"],
        &[("APOLLO_SESSION", "s"), ("HERDR_SOCKET_PATH", &api)],
    );
    wait_listening(&socket);
    assert!(!dir.exists(), "the override dir was never touched");

    let stop = sandbox.run(&["session", "stop", "s"]);
    assert!(stop.status.success(), "{stop:?}");
}

/// The six socket/session vars a stock herdr or a caller might set (spec B1).
/// Apollo honours none of them.
#[cfg(unix)]
const SOCKET_OVERRIDE_VARS: [&str; 6] = [
    "HERDR_SOCKET_PATH",
    "HERDR_CLIENT_SOCKET_PATH",
    "HERDR_SESSION",
    "HERDR_BIN_PATH",
    "APOLLO_SOCKET_PATH",
    "APOLLO_CLIENT_SOCKET_PATH",
];

#[cfg(unix)]
impl Sandbox {
    fn spawn_server_with_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> OwnedServer {
        OwnedServer(
            self.command(args)
                .envs(extra_env.iter().copied())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn apollo server"),
        )
    }

    /// PATH with the test's apollo binary first, so panes can run `apollo`.
    fn path_with_apollo(&self) -> String {
        let bin = Path::new(env!("CARGO_BIN_EXE_apollo")).parent().unwrap();
        format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        )
    }
}

#[cfg(unix)]
fn wait_listening(socket: &Path) {
    assert!(
        support::wait_until(Duration::from_secs(10), Duration::from_millis(25), || {
            listening(socket)
        }),
        "no server at {}",
        socket.display()
    );
}

/// Creates a focused workspace; returns its root pane id.
#[cfg(unix)]
fn create_workspace(socket: &Path, cwd: &Path) -> String {
    let created = api_request(
        socket,
        serde_json::json!({"id":"ws","method":"workspace.create","params":{"cwd":cwd,"focus":true}}),
    );
    created["result"]["root_pane"]["pane_id"]
        .as_str()
        .unwrap_or_else(|| panic!("workspace.create: {created}"))
        .to_string()
}

#[cfg(unix)]
fn wait_nonempty(path: &Path) -> String {
    let mut text = String::new();
    assert!(
        support::wait_until(Duration::from_secs(15), Duration::from_millis(25), || {
            text = fs::read_to_string(path).unwrap_or_default();
            !text.is_empty()
        }),
        "{} was never written",
        path.display()
    );
    text
}

#[cfg(unix)]
fn env_value<'a>(env: &'a str, key: &str) -> Option<&'a str> {
    env.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
}

#[cfg(unix)]
#[test]
fn live_pane_env_and_current() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let socket = support::apollo_socket_path(&sandbox.config_home(), None);
    let path = sandbox.path_with_apollo();
    let _server = sandbox.spawn_server_with_env(
        &["server"],
        &[
            ("PATH", &path),
            ("HERDR_FOO", "1"),
            ("HERDR_SESSION", "stock"),
        ],
    );
    wait_listening(&socket);
    let pane_id = create_workspace(&socket, &sandbox.root);
    let out = sandbox.root.join("o");
    fs::create_dir(&out).unwrap();
    let script = format!(
        "env > {0}/env.tmp; mv {0}/env.tmp {0}/env.txt; apollo pane split --current --direction right > {0}/split.tmp; mv {0}/split.tmp {0}/split.json",
        out.display()
    );
    let run = sandbox.run(&["pane", "run", &pane_id, &script]);
    assert!(run.status.success(), "{run:?}");

    let env = wait_nonempty(&out.join("env.txt"));
    assert_eq!(env_value(&env, "APOLLO_ENV"), Some("1"), "{env}");
    assert_eq!(
        env_value(&env, "APOLLO_PANE_ID"),
        Some(pane_id.as_str()),
        "{env}"
    );
    assert!(env_value(&env, "APOLLO_TAB_ID").is_some(), "{env}");
    assert!(env_value(&env, "APOLLO_WORKSPACE_ID").is_some(), "{env}");
    assert!(env_value(&env, "APOLLO_BIN_PATH").is_some(), "{env}");
    assert!(!env.contains("HERDR_"), "{env}");

    let split: serde_json::Value =
        serde_json::from_str(&wait_nonempty(&out.join("split.json"))).expect("split json");
    assert!(split.get("result").is_some(), "{split}");
    assert!(split.get("error").is_none(), "{split}");

    let stop = sandbox.run(&["server", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
}

#[cfg(unix)]
#[test]
fn plugin_action_env_is_apollo() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let socket = support::apollo_socket_path(&sandbox.config_home(), None);
    let out = sandbox.root.join("o");
    fs::create_dir(&out).unwrap();
    let plugin_root = sandbox.root.join("p");
    support::write_plugin_manifest(&plugin_root, "example.env");
    let manifest = plugin_root.join("herdr-plugin.toml");
    let mut text = fs::read_to_string(&manifest).unwrap();
    text.push_str(&format!(
        "\n[[actions]]\nid = \"dump\"\ntitle = \"Dump env\"\ncommand = [\"sh\", \"-c\", \"env > {0}/plugin-env.tmp; mv {0}/plugin-env.tmp {0}/plugin-env.txt\"]\n",
        out.display()
    ));
    fs::write(&manifest, text).unwrap();

    let _server = sandbox.spawn_server_with_env(&["server"], &[("HERDR_FOO", "1")]);
    wait_listening(&socket);
    create_workspace(&socket, &sandbox.root);
    let linked = sandbox.run(&["plugin", "link", plugin_root.to_str().unwrap()]);
    assert!(linked.status.success(), "{linked:?}");
    let invoked = sandbox.run(&[
        "plugin",
        "action",
        "invoke",
        "dump",
        "--plugin",
        "example.env",
    ]);
    assert!(invoked.status.success(), "{invoked:?}");

    let env = wait_nonempty(&out.join("plugin-env.txt"));
    assert_eq!(
        env_value(&env, "APOLLO_PLUGIN_ID"),
        Some("example.env"),
        "{env}"
    );
    assert_eq!(
        env_value(&env, "APOLLO_PLUGIN_ACTION_ID"),
        Some("dump"),
        "{env}"
    );
    assert!(env_value(&env, "APOLLO_PANE_ID").is_some(), "{env}");
    assert_eq!(env_value(&env, "APOLLO_ENV"), Some("1"), "{env}");
    assert!(!env.contains("HERDR_"), "{env}");

    let stop = sandbox.run(&["server", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
}

/// Decoys for the six vars: a counting live listener, a stale socket (bound,
/// then its listener dropped) and an absent path. Dropping stops the counter.
#[cfg(unix)]
struct StockDecoys {
    listener: PathBuf,
    stale: PathBuf,
    stale_ino: u64,
    absent: PathBuf,
    bin: PathBuf,
    accepts: Arc<AtomicUsize>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    /// The counting thread; it hands the listener back when stopped.
    counter: Option<std::thread::JoinHandle<UnixListener>>,
    stopped: Option<UnixListener>,
}

#[cfg(unix)]
impl StockDecoys {
    fn new(dir: &Path) -> Self {
        fs::create_dir(dir).unwrap();
        let stale = dir.join("herdr-client.sock");
        drop(UnixListener::bind(&stale).unwrap());
        assert!(!listening(&stale), "the stale socket has no listener");
        let stale_ino = fs::symlink_metadata(&stale).unwrap().ino();
        let listener_path = dir.join("herdr.sock");
        let listener = UnixListener::bind(&listener_path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let counter = {
            let (accepts, stop) = (accepts.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if listener.accept().is_ok() {
                        accepts.fetch_add(1, Ordering::Relaxed);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                listener
            })
        };
        Self {
            listener: listener_path,
            stale,
            stale_ino,
            absent: dir.join("absent.sock"),
            bin: dir.join("herdr"),
            accepts,
            stop,
            counter: Some(counter),
            stopped: None,
        }
    }

    /// Stops the counting thread and takes the listener back.
    fn stop_counter(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(counter) = self.counter.take() {
            self.stopped = Some(counter.join().expect("decoy counter thread"));
        }
    }

    /// Every connection the live decoy received, once the children are done:
    /// those the counter saw, plus any still queued, drained synchronously
    /// from the nonblocking listener until `WouldBlock`.
    fn contacts(&mut self) -> usize {
        self.stop_counter();
        let listener = self.stopped.as_ref().expect("counter stopped");
        loop {
            match listener.accept() {
                Ok(_) => {
                    self.accepts.fetch_add(1, Ordering::Relaxed);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => panic!("draining the decoy listener: {error}"),
            }
        }
        self.accepts.load(Ordering::Relaxed)
    }

    /// The six vars, each pointed at a decoy.
    fn overrides(&self) -> Vec<(&'static str, String)> {
        let path = |path: &Path| path.to_str().unwrap().to_owned();
        SOCKET_OVERRIDE_VARS
            .iter()
            .copied()
            .zip([
                path(&self.listener),
                path(&self.stale),
                "stock".to_owned(),
                path(&self.bin),
                path(&self.absent),
                path(&self.listener),
            ])
            .collect()
    }

    /// `contacts`, taken only after every server pid has exited: a server that
    /// connects during teardown is still counted. Fails after 15 seconds.
    fn contacts_after_exit(&mut self, pids: &[u32]) -> usize {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let running: Vec<u32> = pids
                .iter()
                .copied()
                .filter(|pid| process_alive(*pid))
                .collect();
            if running.is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "server pids {running:?} still running; the decoy check needs them gone"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        self.contacts()
    }

    /// Nothing contacted, created or replaced any decoy, once `pids` exit.
    fn assert_untouched(&mut self, pids: &[u32]) {
        assert_eq!(
            self.contacts_after_exit(pids),
            0,
            "the listener was contacted"
        );
        let stale = fs::symlink_metadata(&self.stale).expect("stale socket remains");
        assert!(stale.file_type().is_socket(), "stale is still a socket");
        assert_eq!(stale.ino(), self.stale_ino, "stale socket was replaced");
        assert!(
            !listening(&self.stale),
            "something listens on the stale socket"
        );
        assert!(!self.absent.exists());
        assert!(!self.bin.exists());
    }
}

#[cfg(unix)]
impl Drop for StockDecoys {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(counter) = self.counter.take() {
            let _ = counter.join();
        }
    }
}

/// A connection made while a server is still tearing down must be counted:
/// the no-contact check waits for the server pids to exit before draining.
#[cfg(unix)]
#[test]
fn decoy_check_counts_connections_made_during_server_teardown() {
    let sandbox = Sandbox::new();
    let mut decoys = StockDecoys::new(&sandbox.root.join("d"));
    // Stands in for a server that connects late in its teardown, then exits.
    let mut server = Command::new("sleep").arg("0.5").spawn().unwrap();
    let late = {
        let path = decoys.listener.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            UnixStream::connect(&path).expect("late connection")
        })
    };
    let count = decoys.contacts_after_exit(&[server.id()]);
    let _connection = late.join().unwrap();
    let _ = server.wait();
    assert_eq!(count, 1, "a teardown-time connection was missed");
}

/// A connection still queued when the counter stops must be counted: the
/// no-contact checks would otherwise pass falsely.
#[cfg(unix)]
#[test]
fn decoy_counts_connections_queued_after_the_counter_stops() {
    let sandbox = Sandbox::new();
    let mut decoys = StockDecoys::new(&sandbox.root.join("d"));
    decoys.stop_counter();
    let _queued = UnixStream::connect(&decoys.listener).expect("queue a connection");
    assert_eq!(decoys.contacts(), 1, "a queued connection was missed");
}

#[cfg(unix)]
fn assert_only_canonical_sockets(sandbox: &Sandbox, socket: &Path, decoys: &StockDecoys) {
    let mut sockets = sockets_under(&sandbox.root);
    sockets.sort();
    let mut expected = vec![
        socket.to_path_buf(),
        socket.with_file_name("herdr-client.sock"),
        decoys.listener.clone(),
        decoys.stale.clone(),
    ];
    expected.sort();
    assert_eq!(sockets, expected, "only the canonical sockets are bound");
    assert!(
        !sandbox.own_root().join("sessions").join("stock").exists(),
        "HERDR_SESSION picked a session"
    );
}

#[cfg(unix)]
#[test]
fn stock_socket_vars_never_touched() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let socket = support::apollo_socket_path(&sandbox.config_home(), None);
    let mut decoys = StockDecoys::new(&sandbox.root.join("d"));
    let owned = decoys.overrides();
    let overrides: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();

    let server = sandbox.spawn_server_with_env(&["server"], &overrides);
    wait_listening(&socket);
    wait_listening(&socket.with_file_name("herdr-client.sock"));
    let status = sandbox.run_with_env(&["status", "server", "--json"], &overrides);
    assert!(status.status.success(), "{status:?}");
    let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["running"], true, "{status}");
    assert_eq!(status["socket"], socket.to_str().unwrap(), "{status}");
    assert_only_canonical_sockets(&sandbox, &socket, &decoys);
    let mut pids = socket_holders(&socket);
    pids.push(server.id());

    let stop = sandbox.run_with_env(&["server", "stop"], &overrides);
    assert!(stop.status.success(), "{stop:?}");
    decoys.assert_untouched(&pids);
}

#[cfg(unix)]
#[test]
fn stock_socket_vars_never_touched_by_daemon_autostart() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let socket = support::apollo_socket_path(&sandbox.config_home(), None);
    let mut decoys = StockDecoys::new(&sandbox.root.join("d"));
    let owned = decoys.overrides();
    let overrides: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();

    // No server runs: the launch itself spawns the daemon.
    let mut client = sandbox.pty_with_env(&[], &overrides);
    assert!(
        support::wait_until(Duration::from_secs(20), Duration::from_millis(25), || {
            listening(&socket) && listening(&socket.with_file_name("herdr-client.sock"))
        }),
        "autostart did not bind {}; output: {}",
        socket.display(),
        client.text()
    );
    assert_only_canonical_sockets(&sandbox, &socket, &decoys);
    // The autostarted daemon is not our child: find it by its socket.
    let pids = socket_holders(&socket);
    let stop = sandbox.run_with_env(&["server", "stop"], &overrides);
    assert!(!pids.is_empty(), "no daemon holds {}", socket.display());
    assert!(stop.status.success(), "{stop:?}");
    assert!(client.wait_exit(Duration::from_secs(10)).is_some());
    decoys.assert_untouched(&pids);
}

#[cfg(unix)]
#[test]
fn apollo_session_env_is_reported() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let socket = support::apollo_socket_path(&sandbox.config_home(), Some("work"));
    let _server = sandbox.spawn_server_with_env(
        &["server"],
        &[("APOLLO_SESSION", "work"), ("HERDR_SESSION", "stock")],
    );
    wait_listening(&socket);

    let list = sandbox.run(&["session", "list", "--json"]);
    assert!(list.status.success(), "{list:?}");
    let listed: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    let sessions = listed["sessions"].as_array().unwrap();
    let work = sessions
        .iter()
        .find(|session| session["name"] == "work")
        .unwrap_or_else(|| panic!("work is listed: {listed}"));
    assert_eq!(work["running"], true, "{work}");
    assert!(
        !sessions.iter().any(|session| session["name"] == "stock"),
        "{listed}"
    );

    let delete = sandbox.run(&["session", "delete", "work"]);
    assert!(!delete.status.success(), "{delete:?}");
    assert!(stderr_text(&delete).contains("is running"), "{delete:?}");

    let stop = sandbox.run(&["session", "stop", "work"]);
    assert!(stop.status.success(), "{stop:?}");
    assert!(!listening(&socket));
}

// ---------------------------------------------------------------------------
// Layered config (T5): herdr's config.toml is a read-only base under apollo's
// own overlay. Every herdr path here is a fake inside the test's own sandbox.
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn sha256(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

#[cfg(unix)]
fn write_file(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[cfg(unix)]
fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[cfg(unix)]
#[test]
fn config_check_names_layers() {
    // SAFETY: geteuid has no preconditions.
    let root_user = unsafe { libc::geteuid() } == 0;
    for broken_base in [true, false] {
        for case in ["missing", "malformed", "unreadable", "wrong type"] {
            if case == "unreadable" && root_user {
                continue;
            }
            let sandbox = Sandbox::new();
            let base = sandbox.root.join("b/config.toml");
            let overlay = sandbox.root.join("o/config.toml");
            let (broken, good) = if broken_base {
                (&base, &overlay)
            } else {
                (&overlay, &base)
            };
            write_file(good, "[ui]\nconfirm_close = false\n");
            match case {
                "missing" => {}
                "malformed" => write_file(broken, "[ui\nconfirm_close = true\n"),
                "unreadable" => {
                    write_file(broken, "[ui]\nconfirm_close = true\n");
                    fs::set_permissions(broken, fs::Permissions::from_mode(0o000)).unwrap();
                }
                _ => write_file(broken, "[ui]\nmouse_capture = \"x\"\n"),
            }
            let (base_s, overlay_s) = (base.to_str().unwrap(), overlay.to_str().unwrap());
            let check = sandbox.run_with_env(
                &["config", "check"],
                &[
                    ("HERDR_CONFIG_PATH", base_s),
                    ("APOLLO_CONFIG_PATH", overlay_s),
                ],
            );
            let stdout = stdout_text(&check);
            let label = format!("{} {case}: {stdout}", broken.display());
            assert!(
                stdout.contains(&format!("{}: ok", good.display())),
                "{label}"
            );
            if case == "missing" {
                assert_eq!(check.status.code(), Some(0), "{label}");
                assert!(
                    stdout.contains(&format!("{}: missing", broken.display())),
                    "{label}"
                );
            } else {
                assert_eq!(check.status.code(), Some(1), "{label}");
                assert!(
                    stdout.contains(&format!("{}: broken", broken.display())),
                    "{label}"
                );
                assert!(
                    stdout.lines().any(|line| line.starts_with("config ")
                        && line.contains(&broken.display().to_string())),
                    "{label}"
                );
            }
            if case == "unreadable" {
                fs::set_permissions(broken, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
    }
}

/// The sandbox's apollo with XDG_CONFIG_HOME unset, so both layers come from
/// the default discovery under its temp HOME.
#[cfg(unix)]
fn home_command(sandbox: &Sandbox, args: &[&str]) -> Command {
    let mut command = sandbox.command(args);
    command
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("HERDR_CONFIG_PATH")
        .env_remove("APOLLO_CONFIG_PATH");
    command
}

#[cfg(unix)]
fn run_home(sandbox: &Sandbox, args: &[&str]) -> Output {
    let child = home_command(sandbox, args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run apollo");
    wait_output(child, Duration::from_secs(30), args)
}

#[cfg(unix)]
#[test]
fn default_discovery_reads_home_config_herdr() {
    let sandbox = Sandbox::new();
    let home = sandbox.root.join("h");
    let base = home.join(".config/herdr/config.toml");
    let overlay = home.join(format!(".config/{}/config.toml", app_dir()));
    write_file(&base, "[terminal]\ndefault_shell = \"/bin/sh\"\n");
    write_file(&overlay, "onboarding = false\n");
    let base_sha = sha256(&base);

    let check = run_home(&sandbox, &["config", "check"]);
    let stdout = stdout_text(&check);
    assert_eq!(check.status.code(), Some(0), "{check:?}");
    assert!(
        stdout.contains(&format!("base {}: ok", base.display())),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("overlay {}: ok", overlay.display())),
        "{stdout}"
    );

    let socket = support::apollo_socket_path(&home.join(".config"), None);
    // SHELL is not sh, so an sh pane proves the base's default_shell applied.
    let _server = OwnedServer(
        home_command(&sandbox, &["server"])
            .env("SHELL", "/bin/bash")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn apollo server"),
    );
    wait_listening(&socket);
    let pane_id = create_workspace(&socket, &sandbox.root);
    let out = sandbox.root.join("sh.txt");
    let script = format!("ps -o comm= -p $$ > {0}.tmp; mv {0}.tmp {0}", out.display());
    let run = run_home(&sandbox, &["pane", "run", &pane_id, &script]);
    assert!(run.status.success(), "{run:?}");
    let comm = wait_nonempty(&out);
    let comm = comm.trim().trim_start_matches('-');
    assert_eq!(
        Path::new(comm).file_name().and_then(|name| name.to_str()),
        Some("sh"),
        "{comm}"
    );

    let stop = run_home(&sandbox, &["server", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
    assert_eq!(sha256(&base), base_sha);
}

#[cfg(unix)]
#[test]
fn writes_touch_only_overlay() {
    use std::os::unix::fs::MetadataExt;
    let sandbox = Sandbox::new();
    let herdr_root = sandbox.config_home().join("herdr");
    let base = herdr_root.join("config.toml");
    let overlay = sandbox.own_root().join("config.toml");
    write_file(&base, "[keys]\nprefix = \"ctrl+a\"\n");
    write_file(&overlay, "[keys]\nprefix = \"ctrl+b\"\n");
    let base_before = (sha256(&base), fs::metadata(&base).unwrap().ino());
    let herdr_before = fingerprint(&herdr_root);

    // An overlay that is a link to the base is refused; nothing changes.
    let link = sandbox.root.join("link.toml");
    symlink(&base, &link).unwrap();
    let refused = sandbox.run_with_env(
        &["config", "reset-keys"],
        &[("APOLLO_CONFIG_PATH", link.to_str().unwrap())],
    );
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    // The stock-root guard or the base identity check refuses it.
    let stderr = stderr_text(&refused);
    assert!(
        stderr.contains("herdr's own directory") || stderr.contains("base config"),
        "{refused:?}"
    );
    assert_eq!(fingerprint(&herdr_root), herdr_before);
    // `channel set` writes nothing at all since T7 (no self-update).
    let channel = sandbox.run_with_env(
        &["channel", "set", "stable"],
        &[("APOLLO_CONFIG_PATH", link.to_str().unwrap())],
    );
    assert_eq!(channel.status.code(), Some(0), "{channel:?}");
    assert!(
        stdout_text(&channel).contains("apollo updates come from GitHub Releases"),
        "{channel:?}"
    );
    assert_eq!(fingerprint(&herdr_root), herdr_before);

    let reset = sandbox.run(&["config", "reset-keys"]);
    assert!(reset.status.success(), "{reset:?}");
    let text = fs::read_to_string(&overlay).unwrap();
    assert!(
        !text.contains("[keys]") && !text.contains("prefix"),
        "{text}"
    );
    assert_eq!(fingerprint(&herdr_root), herdr_before);

    // No onboarding = false anywhere: the client shows onboarding, which
    // names the effective prefix, now the base's.
    let socket = support::apollo_socket_path(&sandbox.config_home(), None);
    let mut client = sandbox.pty(&[]);
    assert!(
        support::wait_until(Duration::from_secs(20), Duration::from_millis(50), || {
            client.screen().contains("enters prefix mode")
        }),
        "no onboarding: {}",
        client.screen()
    );
    let screen = client.screen();
    assert!(screen.contains("ctrl+a enters prefix mode"), "{screen}");
    let mut input = client._master.take_writer().unwrap();
    input.write_all(b"\r").unwrap();
    input.flush().unwrap();
    assert!(
        support::wait_until(Duration::from_secs(10), Duration::from_millis(50), || {
            fs::read_to_string(&overlay).is_ok_and(|text| text.contains("onboarding = false"))
        }),
        "onboarding was not saved to the overlay: {}",
        client.screen()
    );

    // Settings opened on Integrations; move to Toast, pick "inside", save.
    for key in [&b"h"[..], b"j", b"\r"] {
        std::thread::sleep(Duration::from_millis(300));
        input.write_all(key).unwrap();
        input.flush().unwrap();
    }
    assert!(
        support::wait_until(Duration::from_secs(10), Duration::from_millis(50), || {
            fs::read_to_string(&overlay).is_ok_and(|text| text.contains("delivery = \"herdr\""))
        }),
        "toast setting was not saved to the overlay: {}",
        client.screen()
    );

    assert_eq!(
        (sha256(&base), fs::metadata(&base).unwrap().ino()),
        base_before
    );
    assert_eq!(fingerprint(&herdr_root), herdr_before);
    let stop = sandbox.run(&["server", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
    assert!(!listening(&socket));
    assert!(client.wait_exit(Duration::from_secs(10)).is_some());
}

/// QA item 7: relative layer overrides resolve each layer's sound paths onto
/// that layer's real dir, once; `~/` stays under HOME.
#[cfg(unix)]
#[test]
fn relative_layer_paths_resolve_once_per_layer() {
    let sandbox = Sandbox::new();
    write_file(
        &sandbox.root.join("b/config.toml"),
        "[ui.sound]\npath = \"bell.mp3\"\n",
    );
    write_file(
        &sandbox.root.join("o/config.toml"),
        "[ui.sound]\ndone_path = \"~/done.mp3\"\nrequest_path = \"req.mp3\"\n",
    );
    // The sandbox runs apollo with cwd = its root, so these are relative.
    let check = sandbox.run_with_env(
        &["config", "check"],
        &[
            ("HERDR_CONFIG_PATH", "b/config.toml"),
            ("APOLLO_CONFIG_PATH", "o/config.toml"),
        ],
    );
    let stdout = stdout_text(&check);
    let real = fs::canonicalize(&sandbox.root).unwrap();
    for resolved in [
        real.join("b/bell.mp3"),
        real.join("o/req.mp3"),
        sandbox.root.join("h/done.mp3"),
    ] {
        assert!(
            stdout.contains(&format!("resolves to {}", resolved.display())),
            "{}: {stdout}",
            resolved.display()
        );
    }
    assert!(!stdout.contains("o/b/"), "{stdout}");
    assert!(!stdout.contains("/~/"), "{stdout}");
}

/// QA item 1: a link pre-placed at the reset-keys backup name never lets the
/// backup overwrite the base.
#[cfg(unix)]
#[test]
fn reset_keys_backup_never_follows_a_link_to_the_base() {
    use std::os::unix::fs::MetadataExt;
    let sandbox = Sandbox::new();
    let base = sandbox.config_home().join("herdr/config.toml");
    let overlay = sandbox.own_root().join("config.toml");
    write_file(&base, "[keys]\nprefix = \"ctrl+a\"\n");
    write_file(&overlay, "[keys]\nprefix = \"ctrl+b\"\n");
    let before = (sha256(&base), fs::metadata(&base).unwrap().ino());
    // The backup name holds a timestamp in seconds: cover the next minute.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for second in now..now + 60 {
        symlink(
            &base,
            overlay.with_file_name(format!("config.toml.bak-keybind-v2-{second}")),
        )
        .unwrap();
    }

    let reset = sandbox.run(&["config", "reset-keys"]);
    assert_eq!(
        (sha256(&base), fs::metadata(&base).unwrap().ino()),
        before,
        "{reset:?}"
    );
    if reset.status.success() {
        let stdout = stdout_text(&reset);
        let backup = stdout
            .lines()
            .find_map(|line| line.strip_prefix("Created backup: "))
            .unwrap_or_else(|| panic!("{stdout}"));
        let backup = Path::new(backup);
        assert!(!fs::symlink_metadata(backup)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_to_string(backup).unwrap(),
            "[keys]\nprefix = \"ctrl+b\"\n"
        );
    }
}

/// QA item 5: a missing overlay under a stock root is only a warning; the
/// valid base still loads and the check passes.
#[cfg(unix)]
#[test]
fn config_check_warns_for_missing_stock_overlay() {
    let sandbox = Sandbox::new();
    let base = sandbox.config_home().join("herdr/config.toml");
    write_file(&base, "[ui]\nconfirm_close = false\n");
    let overlay = sandbox.config_home().join("herdr/apollo.toml");
    let check = sandbox.run_with_env(
        &["config", "check"],
        &[("APOLLO_CONFIG_PATH", overlay.to_str().unwrap())],
    );
    let stdout = stdout_text(&check);
    assert_eq!(check.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.contains(&format!("base {}: ok", base.display())),
        "{stdout}"
    );
    assert!(
        stdout.contains("warning: settings cannot be saved"),
        "{stdout}"
    );
    assert!(!overlay.exists());
}

/// QA item 9: a base problem the overlay masks is a note under the base's
/// file, printed once, and never fails the check.
#[cfg(unix)]
#[test]
fn config_check_reports_masked_base_problems() {
    let sandbox = Sandbox::new();
    let base = sandbox.config_home().join("herdr/config.toml");
    write_file(&base, "[server]\nheadless_cols = 0\n");
    write_file(
        &sandbox.own_root().join("config.toml"),
        "[server]\nheadless_cols = 80\n",
    );
    let check = sandbox.run(&["config", "check"]);
    let stdout = stdout_text(&check);
    assert_eq!(check.status.code(), Some(0), "{stdout}");
    assert!(stdout.starts_with("config: ok\n"), "{stdout}");
    let header = format!("base {}: ok\n", base.display());
    let after = stdout
        .split_once(&header)
        .unwrap_or_else(|| panic!("{stdout}"))
        .1;
    assert!(
        after
            .lines()
            .next()
            .is_some_and(|line| line.starts_with("  note: ") && line.contains("headless_cols")),
        "{stdout}"
    );
    assert_eq!(stdout.matches("headless_cols").count(), 1, "{stdout}");
}

/// Sidebar bounds split across layers that are valid once merged: exit 0 and
/// no error line, only a note.
#[cfg(unix)]
#[test]
fn cross_layer_sidebar_bounds_are_not_an_error() {
    let sandbox = Sandbox::new();
    write_file(
        &sandbox.config_home().join("herdr/config.toml"),
        "[ui]\nsidebar_max_width = 50\n",
    );
    write_file(
        &sandbox.own_root().join("config.toml"),
        "[ui]\nsidebar_min_width = 40\n",
    );
    let check = sandbox.run(&["config", "check"]);
    let stdout = stdout_text(&check);
    assert_eq!(check.status.code(), Some(0), "{stdout}");
    assert!(stdout.starts_with("config: ok\n"), "{stdout}");
    for line in stdout.lines().filter(|line| line.contains("sidebar")) {
        assert!(
            line.starts_with("  note: "),
            "error line {line:?}: {stdout}"
        );
    }
}

/// A merged-config problem one layer causes prints once, under that layer.
#[cfg(unix)]
#[test]
fn config_check_prints_a_merged_problem_once() {
    let sandbox = Sandbox::new();
    let overlay = sandbox.own_root().join("config.toml");
    write_file(
        &overlay,
        "[ui]\nsidebar_min_width = 50\nsidebar_max_width = 30\n",
    );
    let check = sandbox.run(&["config", "check"]);
    let stdout = stdout_text(&check);
    assert_eq!(check.status.code(), Some(1), "{stdout}");
    assert_eq!(
        stdout.matches("sidebar_min_width (50)").count(),
        1,
        "{stdout}"
    );
    let header = format!("overlay {}: issues found\n", overlay.display());
    let after = stdout
        .split_once(&header)
        .unwrap_or_else(|| panic!("{stdout}"))
        .1;
    assert!(
        after
            .lines()
            .next()
            .is_some_and(|line| line.starts_with("  ") && line.contains("sidebar_min_width (50)")),
        "{stdout}"
    );
}

// ---------------------------------------------------------------------------
// Protocol identity (T6): apollo's private protocol and endpoint generation
// are stock herdr's plus 10000, so neither accepts the other's handshake.
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod apollo_identity {
    use super::*;

    /// Frames from `stream` until it closes or `window` passes.
    fn frames_within(stream: &mut UnixStream, window: Duration) -> Vec<(u32, Vec<u8>)> {
        let deadline = Instant::now() + window;
        let mut frames = Vec::new();
        while Instant::now() < deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            // macOS refuses a timeout on a socket the peer already closed.
            if stream
                .set_read_timeout(Some(left.max(Duration::from_millis(10))))
                .is_err()
            {
                break;
            }
            match support::read_server_message(stream) {
                Ok(frame) => frames.push(frame),
                Err(err) if err.contains("would block") || err.contains("timed out") => continue,
                Err(_) => break, // closed
            }
        }
        frames
    }

    fn assert_no_snapshot(frames: &[(u32, Vec<u8>)], what: &str) {
        let snapshots: Vec<_> = frames
            .iter()
            .filter(|(variant, _)| *variant == support::SERVER_MESSAGE_ENDPOINT_CONTROL)
            .collect();
        assert!(
            snapshots.is_empty(),
            "{what}: an endpoint frame followed the rejection: {} frames",
            snapshots.len()
        );
        assert!(
            !frames
                .iter()
                .any(|(variant, _)| *variant == support::SERVER_MESSAGE_PANE_SURFACE),
            "{what}: a pane surface followed the rejection"
        );
    }

    #[test]
    fn stock_client_hello_rejected_before_snapshot() {
        let sandbox = Sandbox::new();
        sandbox.write_config();
        let socket = support::apollo_socket_path(&sandbox.config_home(), None);
        let client_socket = socket.with_file_name("herdr-client.sock");
        let _server = sandbox.spawn_server(&["server"]);
        wait_listening(&socket);
        wait_listening(&client_socket);

        // A stock endpoint hello (generation 1).
        let mut stream = UnixStream::connect(&client_socket).unwrap();
        let welcome =
            support::client_shell_welcome(&mut stream, support::STOCK_ENDPOINT_GENERATION, 80, 24)
                .expect("endpoint welcome");
        assert_eq!(
            welcome["error"]["code"], "unsupported_generation",
            "{welcome}"
        );
        assert_eq!(
            welcome["generation"],
            support::CURRENT_ENDPOINT_PROTOCOL_GENERATION,
            "{welcome}"
        );
        let message = welcome["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("endpoint generation 1 is unsupported")
                && message.contains("generation 10001"),
            "{welcome}"
        );
        assert_no_snapshot(
            &frames_within(&mut stream, Duration::from_secs(1)),
            "stock endpoint hello",
        );

        // A stock terminal hello (private protocol 22).
        let mut stream = UnixStream::connect(&client_socket).unwrap();
        let (version, error) =
            support::client_handshake(&mut stream, support::STOCK_PROTOCOL, 80, 24)
                .expect("terminal welcome");
        assert_eq!(version, support::CURRENT_PROTOCOL);
        let error = error.expect("stock protocol must be rejected");
        assert!(
            error.contains("client version 22") && error.contains("server version 10022"),
            "{error}"
        );
        assert_no_snapshot(
            &frames_within(&mut stream, Duration::from_secs(1)),
            "stock terminal hello",
        );

        let stop = sandbox.run(&["server", "stop"]);
        assert!(stop.status.success(), "{stop:?}");
    }

    #[test]
    fn apollo_client_rejects_stock_server_before_snapshot() {
        let sandbox = Sandbox::new();
        sandbox.write_config();
        let socket = support::apollo_socket_path(&sandbox.config_home(), None);
        let client_socket = socket.with_file_name("herdr-client.sock");
        fs::create_dir_all(client_socket.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&client_socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        // A stock server: answers with the frozen generation-1 welcome, then
        // queues a snapshot, and records every frame the client sends.
        let mock = std::thread::spawn(move || -> Result<usize, String> {
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(_) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    Err(err) => return Err(format!("no client connected: {err}")),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let (variant, payload) = support::read_server_message(&mut stream)?;
            let (kind, _) = support::decode_endpoint_control(&payload)?;
            if variant != support::SERVER_MESSAGE_ENDPOINT_CONTROL || kind != "endpoint.hello.v1" {
                return Err(format!("first frame was {variant}/{kind}, not a hello"));
            }
            let welcome = include_str!("fixtures/endpoint-welcome-v1.json");
            let snapshot = include_str!("fixtures/endpoint-snapshot-v1.json");
            stream
                .write_all(&support::endpoint_control_frame(
                    "endpoint.welcome.v1",
                    welcome,
                ))
                .map_err(|err| err.to_string())?;
            let _ = stream.write_all(&support::endpoint_control_frame(
                "shell.snapshot.v1",
                snapshot,
            ));
            let _ = stream.flush();
            // Anything the client sends after the welcome.
            let mut later = 0;
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            while support::read_server_message(&mut stream).is_ok() {
                later += 1;
            }
            Ok(1 + later)
        });

        let mut client = sandbox.pty(&["client"]);
        let status = client.wait_exit(Duration::from_secs(20));
        let read = mock.join().unwrap();
        let text = client.text();
        let status = status.unwrap_or_else(|| panic!("client never exited: {text}"));
        assert!(!status.success(), "{text}");
        assert!(
            text.contains("rejected handshake (version 1)")
                && text.contains("no compatible endpoint core"),
            "{text}"
        );
        assert_eq!(read, Ok(1), "the mock read only the hello; {text}");
        let screen = client.screen();
        for label in ["repo", "reviewer", "endpoint warning"] {
            assert!(!screen.contains(label), "panes drawn ({label}): {screen}");
        }
    }
}

/// T5 QA cycle 2, item 8: the reset-keys backup is a raw byte copy of the
/// overlay, BOM included, never re-serialized.
#[cfg(unix)]
#[test]
fn reset_keys_backup_is_a_byte_copy() {
    let sandbox = Sandbox::new();
    let overlay = sandbox.own_root().join("config.toml");
    let original = b"\xEF\xBB\xBF# keep\r\n[keys]\r\nprefix = \"ctrl+b\"\r\n".to_vec();
    fs::create_dir_all(overlay.parent().unwrap()).unwrap();
    fs::write(&overlay, &original).unwrap();
    let reset = sandbox.run(&["config", "reset-keys"]);
    assert!(reset.status.success(), "{reset:?}");
    let stdout = stdout_text(&reset);
    let backup = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Created backup: "))
        .unwrap_or_else(|| panic!("{stdout}"));
    assert_eq!(fs::read(backup).unwrap(), original, "{stdout}");
}

/// T7: `apollo update` and `apollo channel set stable` refuse offline: exit
/// 0 with the message, no request (a recording curl stays silent), the
/// executable and the overlay unchanged. The update notices print that same
/// GitHub Releases text, never a command to run.
#[cfg(unix)]
#[test]
fn update_and_channel_are_offline() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let overlay = sandbox.own_root().join("config.toml");
    let overlay_before = fs::read(&overlay).unwrap();
    let exe = Path::new(env!("CARGO_BIN_EXE_apollo"));
    let exe_before = sha256(exe);

    let fake_bin = sandbox.root.join("fb");
    fs::create_dir(&fake_bin).unwrap();
    let curl_log = sandbox.root.join("curl.log");
    fs::write(
        fake_bin.join("curl"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 22\n",
            curl_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(fake_bin.join("curl"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        fake_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // The exact command the update notices print, from the client snapshot.
    let socket = support::apollo_socket_path(&sandbox.config_home(), None);
    let _server = sandbox.spawn_server_with_env(&["server"], &[("PATH", &path)]);
    wait_listening(&socket);
    let client_socket = socket.with_file_name("herdr-client.sock");
    wait_listening(&client_socket);
    let mut stream = UnixStream::connect(&client_socket).unwrap();
    let welcome = support::client_shell_welcome(
        &mut stream,
        support::CURRENT_ENDPOINT_PROTOCOL_GENERATION,
        80,
        24,
    )
    .unwrap();
    assert!(welcome["error"].is_null(), "{welcome}");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let notice_command = loop {
        let (variant, payload) = support::read_server_message(&mut stream).expect("snapshot");
        if variant != support::SERVER_MESSAGE_ENDPOINT_CONTROL {
            continue;
        }
        let (kind, data) = support::decode_endpoint_control(&payload).unwrap();
        if kind == "shell.snapshot.v1" {
            let snapshot: serde_json::Value = serde_json::from_str(&data).unwrap();
            break snapshot["update_install_command"]
                .as_str()
                .expect("update_install_command")
                .to_string();
        }
    };
    drop(stream);
    let stop = sandbox.run(&["server", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
    assert_eq!(
        notice_command, "apollo updates come from GitHub Releases",
        "the notice names a command to run"
    );

    for args in [&["update"][..], &["channel", "set", "stable"]] {
        let output = sandbox.run_with_env(args, &[("PATH", &path)]);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(
            stdout_text(&output).contains("apollo updates come from GitHub Releases"),
            "{args:?}: {output:?}"
        );
    }
    // The agent-detection catalog fetch stays on (a release build may make
    // it); no binary-update request may appear.
    let requests = fs::read_to_string(&curl_log).unwrap_or_default();
    for url in [
        "latest.json",
        "preview.json",
        "formulae",
        "releases/download",
        "/herdr-",
    ] {
        assert!(
            !requests.contains(url),
            "binary-update request ({url}): {requests}"
        );
    }
    assert_eq!(sha256(exe), exe_before, "the executable changed");
    assert_eq!(
        fs::read(&overlay).unwrap(),
        overlay_before,
        "config changed"
    );
}

// ---------------------------------------------------------------------------
// T5 QA cycle 3 (strict paths), T6 QA cycle 1
// ---------------------------------------------------------------------------

/// T5 item 1: `APOLLO_CONFIG_PATH=missing/../victim.toml` is reported, and
/// no command replaces the victim.
#[cfg(unix)]
#[test]
fn env_dot_path_is_reported_and_victim_kept() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let victim = sandbox.root.join("victim.toml");
    fs::write(&victim, "[keys]\nprefix = \"ctrl+b\"\n").unwrap();
    let before = fs::read(&victim).unwrap();
    let env = [("APOLLO_CONFIG_PATH", "missing/../victim.toml")];
    let message = "APOLLO_CONFIG_PATH must not contain '.' or '..' components";

    let check = sandbox.run_with_env(&["config", "check"], &env);
    assert_eq!(check.status.code(), Some(1), "{check:?}");
    assert!(stdout_text(&check).contains(message), "{check:?}");
    let reset = sandbox.run_with_env(&["config", "reset-keys"], &env);
    assert_eq!(reset.status.code(), Some(1), "{reset:?}");
    assert!(stderr_text(&reset).contains(message), "{reset:?}");
    assert_eq!(
        fs::read(&victim).unwrap(),
        before,
        "the victim was replaced"
    );
    assert!(!sandbox.root.join("missing").exists());
}

/// T5 item 3: a `.` or `..` segment in apollo's own XDG roots is a clear
/// error naming the var, before any write; never a false "herdr root".
#[cfg(unix)]
#[test]
fn xdg_dot_segments_are_refused_before_any_write() {
    let sandbox = Sandbox::new();
    for var in ["XDG_CONFIG_HOME", "XDG_STATE_HOME"] {
        let run = sandbox.run_with_env(&["config", "check"], &[(var, "missing/../x")]);
        let stderr = stderr_text(&run);
        assert_eq!(run.status.code(), Some(1), "{var}: {run:?}");
        assert!(
            stderr.contains(&format!("{var} must not contain '.' or '..' components")),
            "{var}: {stderr}"
        );
        assert!(!stderr.contains("herdr's own directory"), "{var}: {stderr}");
        for name in ["x", "missing"] {
            assert!(!sandbox.root.join(name).exists(), "{var} created {name}");
        }
    }
}

/// T6 item 6: a terminal client checks the server's protocol before it
/// sends any request: a stock Welcome (version 22, no error) to `terminal
/// session observe` gets no ObserveTerminal, and apollo exits non-zero.
#[cfg(unix)]
#[test]
fn terminal_observe_rejects_stock_welcome_before_request() {
    let sandbox = Sandbox::new();
    sandbox.write_config();
    let socket = support::apollo_socket_path(&sandbox.config_home(), None);
    let client_socket = socket.with_file_name("herdr-client.sock");
    let listener = UnixListener::bind(&client_socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mock = std::thread::spawn(move || -> Result<Vec<u32>, String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(err) => return Err(format!("no client connected: {err}")),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let (hello, _) = support::read_server_message(&mut stream)?;
        stream
            .write_all(&support::welcome_frame(support::STOCK_PROTOCOL, 1, None))
            .map_err(|err| err.to_string())?;
        let mut variants = vec![hello];
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        while let Ok((variant, _)) = support::read_server_message(&mut stream) {
            variants.push(variant);
        }
        Ok(variants)
    });

    let run = sandbox.run(&["terminal", "session", "observe", "qa"]);
    let frames = mock.join().unwrap().unwrap();
    let stderr = stderr_text(&run);
    assert!(!run.status.success(), "{run:?}");
    assert!(
        stderr.contains("version 22") && stderr.contains("10022"),
        "{stderr}"
    );
    assert_eq!(frames.len(), 1, "requests after the welcome: {frames:?}");
}

/// T6 item 7: the stock handshake script owns its tmux socket: it lives in
/// the script's own temp root, and no command uses a shared `-L` name.
#[test]
fn stock_handshake_script_owns_its_tmux_socket() {
    let script = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/apollo-stock-handshake.sh"),
    )
    .unwrap();
    assert!(
        script.contains("TMUX_SOCK=\"$WORK/"),
        "tmux socket not in the temp root"
    );
    for (index, line) in script.lines().enumerate() {
        let code = line.split('#').next().unwrap_or_default();
        if code.contains("tmux -") || code.contains("tmux new") || code.contains("tmux kill") {
            assert!(
                code.contains("-S \"$TMUX_SOCK\""),
                "line {}: tmux without the script's own socket: {line}",
                index + 1
            );
        }
        assert!(!code.contains("tmux -L"), "line {}: {line}", index + 1);
    }
}

/// T6 item 8: no test asserts stock herdr's protocol 22 or generation 1 as
/// the current value (the Linux-only files too, which macOS never runs).
#[test]
fn no_test_asserts_stock_protocol_as_current() {
    let tests_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    // Built at runtime so this file never matches itself.
    let protocol = format!("\"], {})", 20 + 2);
    let generation = format!("\"], {})", 2 - 1);
    let protocol_text = format!("protocol: {}\"", 20 + 2);
    let generation_text = format!("generation: {}\"", 2 - 1);
    let mut offenders = Vec::new();
    let mut stack = vec![tests_dir.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            for (index, line) in source.lines().enumerate() {
                let stale = (line.contains("protocol") && line.contains(&protocol))
                    || (line.contains("generation") && line.contains(&generation))
                    || line.contains(&protocol_text)
                    || line.contains(&generation_text);
                if stale {
                    let name = path.strip_prefix(&tests_dir).unwrap().display();
                    offenders.push(format!("{name}:{}: {}", index + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "stock values as current:\n{}",
        offenders.join("\n")
    );
}

// ---------------------------------------------------------------------------
// v0.1.0 scope cut (T8): agent hooks are refused; SSH and machines stay in.
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod apollo_scope {
    use super::*;
    use support::WithoutAgentDirs;

    const HOOKS_CUT: &str = "agent hooks are not part of apollo v0.1.0";

    /// Path and SHA-256 of every file under `root` (none when it is missing).
    fn digests(root: &Path) -> Vec<(PathBuf, String)> {
        if !root.exists() {
            return Vec::new();
        }
        fingerprint(root)
            .into_iter()
            .map(|(path, _, digest)| (path, digest))
            .collect()
    }

    /// A stock Claude setup under the sandbox HOME.
    fn seed_claude(sandbox: &Sandbox) -> PathBuf {
        let claude = sandbox.root.join("h/.claude");
        fs::create_dir_all(claude.join("hooks")).unwrap();
        fs::write(claude.join("settings.json"), "{\"theme\":\"dark\"}\n").unwrap();
        fs::write(claude.join("hooks/herdr-agent-state.sh"), "# stock hook\n").unwrap();
        let letta = sandbox.root.join("h/.letta");
        fs::create_dir_all(letta.join("hooks")).unwrap();
        fs::write(letta.join("settings.json"), "{}\n").unwrap();
        sandbox.root.join("h")
    }

    #[test]
    fn integration_subcommands_refused() {
        let sandbox = Sandbox::new();
        let home = seed_claude(&sandbox);
        let before = digests(&home);
        for args in [
            &["integration", "install", "claude"][..],
            &["integration", "install", "letta"],
            &["integration", "uninstall", "claude"],
            &["integration", "uninstall", "letta"],
            &["integration", "status"],
        ] {
            let mut command = sandbox.command(args);
            command.without_agent_dirs();
            let output = command.stdin(Stdio::null()).output().expect("run apollo");
            assert!(!output.status.success(), "{args:?}: {output:?}");
            assert!(
                stderr_text(&output).contains(HOOKS_CUT),
                "{args:?}: {output:?}"
            );
        }
        assert_eq!(digests(&home), before, "hook files changed");
    }

    #[test]
    fn api_letta_is_invalid_request() {
        let sandbox = Sandbox::new();
        sandbox.write_config();
        let home = seed_claude(&sandbox);
        fs::remove_dir_all(home.join(".letta")).unwrap();
        let before = digests(&home);
        let socket = support::apollo_socket_path(&sandbox.config_home(), None);
        let _server = sandbox.spawn_server(&["server"]);
        wait_listening(&socket);
        let response = api_request(
            &socket,
            serde_json::json!({"id":"l","method":"integration.install","params":{"target":"letta"}}),
        );
        assert_eq!(response["error"]["code"], "invalid_request", "{response}");
        let claude = api_request(
            &socket,
            serde_json::json!({"id":"c","method":"integration.install","params":{"target":"claude"}}),
        );
        assert_eq!(claude["error"]["code"], "integration_refused", "{claude}");
        let stop = sandbox.run(&["server", "stop"]);
        assert!(stop.status.success(), "{stop:?}");
        assert_eq!(digests(&home), before, "files changed under HOME");
    }

    #[test]
    fn stock_machine_catalog_untouched() {
        let sandbox = Sandbox::new();
        let id = "0123456789abcdef0123456789abcdef";
        let stock = sandbox.state_home().join("herdr/client/endpoints.json");
        fs::create_dir_all(stock.parent().unwrap()).unwrap();
        fs::write(
            &stock,
            format!(
                "{{\"version\":1,\"ssh\":[{{\"id\":\"{id}\",\"label\":\"stock\",\"target\":\"user@stock\",\"session\":\"default\",\"enabled\":true}}]}}\n"
            ),
        )
        .unwrap();
        let before = (sha256(&stock), fs::metadata(&stock).unwrap().ino());

        let list = sandbox.run(&["machine", "list", "--json"]);
        assert!(list.status.success(), "{list:?}");
        assert!(!stdout_text(&list).contains("user@stock"), "{list:?}");
        let remove = sandbox.run(&["machine", "remove", id]);
        assert!(!remove.status.success(), "{remove:?}");
        assert!(stderr_text(&remove).contains("was not found"), "{remove:?}");

        assert_eq!(
            (sha256(&stock), fs::metadata(&stock).unwrap().ino()),
            before,
            "the stock catalog changed"
        );
        assert!(
            sandbox.state_home().join(app_dir()).exists(),
            "apollo used its own state root"
        );
    }

    #[test]
    fn hook_free_claude_pane_is_agent() {
        let sandbox = Sandbox::new();
        sandbox.write_config();
        assert!(!sandbox.root.join("h/.claude").exists());
        let bin = sandbox.root.join("bin");
        fs::create_dir(&bin).unwrap();
        fs::copy("/bin/sleep", bin.join("claude")).unwrap();
        let socket = support::apollo_socket_path(&sandbox.config_home(), None);
        let _server = sandbox.spawn_server(&["server"]);
        wait_listening(&socket);
        let pane_id = create_workspace(&socket, &sandbox.root);
        let run = sandbox.run(&[
            "pane",
            "run",
            &pane_id,
            &format!("{} 30", bin.join("claude").display()),
        ]);
        assert!(run.status.success(), "{run:?}");

        let mut last = serde_json::Value::Null;
        let detected =
            support::wait_until(Duration::from_secs(10), Duration::from_millis(100), || {
                last = api_request(
                    &socket,
                    serde_json::json!({"id":"g","method":"pane.get","params":{"pane_id":pane_id}}),
                );
                last["result"]["pane"]["agent"] == "claude"
            });
        let stop = sandbox.run(&["server", "stop"]);
        assert!(stop.status.success(), "{stop:?}");
        assert!(detected, "no claude agent: {last}");
        assert!(
            !sandbox.root.join("h/.claude").exists(),
            "hooks were installed"
        );
    }
}

/// T7 QA item 4: `update` and `channel set` with any args (help, a session)
/// refuse before arg parsing and before the root preflight: the message,
/// exit 0, and no app dir is created.
#[cfg(unix)]
#[test]
fn update_and_channel_refuse_before_preflight() {
    let sandbox = Sandbox::new();
    for args in [
        &["update", "--help"][..],
        &["update", "--session", "x"],
        &["update", "--bogus"],
        &["channel", "set", "--help"],
        &["channel", "set", "--session", "x"],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(
            stdout_text(&output).contains("apollo updates come from GitHub Releases"),
            "{args:?}: {output:?}"
        );
        for root in [sandbox.config_home(), sandbox.state_home()] {
            assert!(
                !root.join(app_dir()).exists(),
                "{args:?} created {}",
                root.join(app_dir()).display()
            );
        }
    }
}
