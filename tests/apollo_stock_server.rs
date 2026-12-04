//! apollo against a stock herdr 0.9.5: set `APOLLO_STOCK_HERDR` to the stock
//! binary (e.g. `/opt/homebrew/bin/herdr`); unset, every test skips.
//!
//! Each test owns a fresh temp root made by mkdtemp: HOME, XDG_*,
//! HERDR_CONFIG_PATH and the sockets live under it, and PATH starts with
//! `$T/bin`, where `herdr` links to the stock binary. Nothing reads or writes
//! the user's herdr state. `SSH_CONNECTION` is set for every apollo and herdr
//! run, so an autostart spawns the daemon directly and never submits a job to
//! the user's launchd domain (src/platform/macos/launchd_spawn.rs).
#![cfg(all(unix, feature = "apollo"))]

#[path = "support/terminal_screen.rs"]
mod terminal_screen;

use std::ffi::{CString, OsString};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};

const COLS: u16 = 106;
const ROWS: u16 = 24;
/// The fixture's ` {icon} {name}{zoom} ` for the first tab: icon `X`, then the
/// workspace folder and ` #1` (the folder is the server's choice, so any word).
const STYLED_LABEL: &str = r"X \S+ #1";
const FIXTURE: &str = include_str!("fixtures/apollo_full.toml");
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// Any value makes herdr spawn its daemon directly instead of via launchd.
const FAKE_SSH_CONNECTION: &str = "127.0.0.1 1 127.0.0.1 2";

fn stock_herdr() -> Option<PathBuf> {
    match std::env::var_os("APOLLO_STOCK_HERDR") {
        Some(path) if !path.is_empty() => Some(PathBuf::from(path)),
        _ => {
            eprintln!("skip: APOLLO_STOCK_HERDR unset");
            None
        }
    }
}

/// A fresh private dir (mode 0700) made atomically by mkdtemp; never a
/// predictable path, so nothing already there is reused or removed.
fn make_temp_root(name: &str) -> PathBuf {
    // Short: macOS caps unix socket paths at 104 bytes.
    let template = Path::new("/tmp").join(format!("as-{name}.XXXXXX"));
    let mut bytes = CString::new(template.as_os_str().as_bytes())
        .expect("temp path has no NUL")
        .into_bytes_with_nul();
    let made = unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) };
    assert!(
        !made.is_null(),
        "mkdtemp failed: {}",
        std::io::Error::last_os_error()
    );
    bytes.pop();
    PathBuf::from(OsString::from_vec(bytes))
}

/// A server the test found on its own socket, with the start time it had
/// then; it is signalled only while that start time still matches.
struct FoundServer {
    pid: u32,
    started: String,
}

/// An isolated root; dropping it stops its servers and removes the root.
struct Root {
    path: PathBuf,
    stock: PathBuf,
    server: Option<Child>,
    found_servers: Vec<FoundServer>,
    /// Only HERDR_CLIENT_SOCKET_PATH (a non-derived name) is set, never
    /// HERDR_SOCKET_PATH: the lone client override a user may have.
    client_only: bool,
}

impl Root {
    fn new(name: &str, stock: PathBuf) -> Self {
        let path = make_temp_root(name);
        for dir in [
            "bin", "config", "state", "data", "cache", "run", "cfg", "stockws",
        ] {
            fs::create_dir_all(path.join(dir)).expect("create temp dir");
        }
        // A stock top-level key ahead of the fixture's tables: skip onboarding.
        fs::write(
            path.join("cfg/config.toml"),
            format!("onboarding = false\n{FIXTURE}"),
        )
        .expect("write config");
        std::os::unix::fs::symlink(&stock, path.join("bin/herdr")).expect("link stock herdr");
        // The pane's login shell reads the temp HOME's profile: a fixed prompt
        // keeps host and user names off the screen and out of failures.
        fs::write(path.join(".profile"), "PS1='$ '\n").expect("write profile");
        Self {
            path,
            stock,
            server: None,
            found_servers: Vec::new(),
            client_only: false,
        }
    }

    fn client_only(name: &str, stock: PathBuf) -> Self {
        let mut root = Self::new(name, stock);
        root.client_only = true;
        // The shipped pairing is release apollo + release herdr, which share
        // the `herdr` app dir; this debug test apollo uses `herdr-dev`. Point
        // one at the other so the API socket stock creates is the one apollo
        // checks on reattach, as it is between release builds.
        fs::create_dir_all(root.path.join("config/herdr")).expect("create app dir");
        std::os::unix::fs::symlink("herdr", root.path.join("config/herdr-dev"))
            .expect("link debug app dir");
        root
    }

    /// `text` with this root, the caller's HOME and user name hidden.
    fn redact(&self, text: &str) -> String {
        redact(text, &self.path)
    }

    fn install_client(&self) -> PathBuf {
        let install = self.path.join("install");
        fs::create_dir(&install).unwrap();
        let client = install.join("apollo");
        fs::copy(env!("CARGO_BIN_EXE_apollo"), &client).expect("install isolated client");
        let decoy = self.path.join("bin/apollo-server");
        fs::write(
            &decoy,
            "#!/bin/sh\ntouch \"$HOME/path-companion-ran\"\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(decoy, fs::Permissions::from_mode(0o755)).unwrap();
        client
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        let at = |rel: &str| self.path.join(rel).display().to_string();
        vec![
            ("HOME", self.path.display().to_string()),
            ("XDG_CONFIG_HOME", at("config")),
            ("XDG_STATE_HOME", at("state")),
            ("XDG_DATA_HOME", at("data")),
            ("XDG_CACHE_HOME", at("cache")),
            ("XDG_RUNTIME_DIR", at("run")),
            ("HERDR_CONFIG_PATH", at("cfg/config.toml")),
            // Debug apollo and release stock use different app dirs; one
            // explicit socket makes them meet.
            if self.client_only {
                ("HERDR_CLIENT_SOCKET_PATH", at("run/only-client.sock"))
            } else {
                ("HERDR_SOCKET_PATH", at("run/herdr.sock"))
            },
            ("HERDR_DISABLE_SOUND", "1".into()),
            ("PATH", format!("{}:{SYSTEM_PATH}", at("bin"))),
            ("SHELL", "/bin/sh".into()),
            ("TERM", "xterm-256color".into()),
            ("SSH_CONNECTION", FAKE_SSH_CONNECTION.into()),
        ]
    }

    fn command(&self, bin: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(bin);
        command
            .args(args)
            .env_clear()
            .envs(self.env())
            .current_dir(self.path.join("stockws"));
        command
    }

    fn client_socket(&self) -> PathBuf {
        if self.client_only {
            self.path.join("run/only-client.sock")
        } else {
            self.path.join("run/herdr-client.sock")
        }
    }

    fn start_stock_server(&mut self) {
        self.start_server(&self.stock.clone());
    }

    fn start_server(&mut self, exe: &Path) {
        let child = self
            .command(exe, &["server"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start private server");
        self.server = Some(child);
        assert!(
            wait_until(Duration::from_secs(15), || UnixStream::connect(
                self.client_socket()
            )
            .is_ok()),
            "private server socket never came up"
        );
    }

    /// Pids of `server` processes holding this root's client socket, or
    /// `None` when there is no way to inspect sockets here.
    fn listening_server_pids(&self) -> Option<Vec<u32>> {
        let holders = socket_holders(&self.client_socket())?;
        Some(
            holders
                .into_iter()
                .filter(|pid| {
                    Command::new("/bin/ps")
                        .args(["-o", "args=", "-p", &pid.to_string()])
                        .output()
                        .is_ok_and(|out| {
                            String::from_utf8_lossy(&out.stdout)
                                .split_whitespace()
                                .any(|arg| arg == "server")
                        })
                })
                .collect(),
        )
    }

    /// Records a server found on this root's socket, with its start time.
    fn adopt_server(&mut self, pid: u32) {
        if let Some(started) = process_start(pid) {
            self.found_servers.push(FoundServer { pid, started });
        }
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = self
            .command(&self.stock.clone(), &["server", "stop"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        // Our own child: wait for `server stop`, then kill and reap it.
        if let Some(mut child) = self.server.take() {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        // A server apollo spawned is not our child: signal it only while it
        // is still the process found on our socket (same start time).
        for found in &self.found_servers {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline
                && process_start(found.pid).as_deref() == Some(found.started.as_str())
            {
                thread::sleep(Duration::from_millis(50));
            }
            if process_start(found.pid).as_deref() == Some(found.started.as_str()) {
                unsafe {
                    libc::kill(found.pid as libc::pid_t, libc::SIGTERM);
                }
            }
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// `ps -o lstart=` for a live pid.
fn process_start(pid: u32) -> Option<String> {
    let out = Command::new("/bin/ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let start = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !start.is_empty()).then_some(start)
}

/// `text` with `root` as `$T`, the caller's HOME as `~` and the user name
/// as `<user>`.
fn redact(text: &str, root: &Path) -> String {
    let mut text = text.to_owned();
    let mut roots = vec![root.display().to_string()];
    if let Ok(real) = fs::canonicalize(root) {
        roots.insert(0, real.display().to_string());
    }
    for path in roots {
        text = text.replace(&path, "$T");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|home| home.len() > 1) {
        text = text.replace(&*home.to_string_lossy(), "~");
    }
    for var in ["USER", "LOGNAME"] {
        if let Some(user) = std::env::var_os(var).filter(|user| !user.is_empty()) {
            text = text.replace(&*user.to_string_lossy(), "<user>");
        }
    }
    text
}

/// Executable lookup on PATH, like `command -v`.
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([PathBuf::from("/usr/sbin")])
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Pids holding the unix socket at `path`: lsof from PATH, else Linux
/// `/proc/net/unix`; `None` when neither can tell.
fn socket_holders(path: &Path) -> Option<Vec<u32>> {
    if let Some(lsof) = find_on_path("lsof") {
        let out = Command::new(lsof).arg("-t").arg(path).output().ok()?;
        return Some(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|line| line.trim().parse().ok())
                .collect(),
        );
    }
    let table = fs::read_to_string("/proc/net/unix").ok()?;
    let wanted = path.to_string_lossy();
    let inodes: Vec<String> = table
        .lines()
        .filter(|line| line.split_whitespace().last() == Some(&*wanted))
        .filter_map(|line| line.split_whitespace().nth(6).map(str::to_owned))
        .collect();
    let mut pids = Vec::new();
    for entry in fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(fds) = fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        let holds = fds.flatten().any(|fd| {
            fs::read_link(fd.path()).is_ok_and(|target| {
                inodes
                    .iter()
                    .any(|inode| target.to_string_lossy() == format!("socket:[{inode}]"))
            })
        });
        if holds {
            pids.push(pid);
        }
    }
    Some(pids)
}

/// Labels of herdr jobs in the user's launchd domain (read only), or `None`
/// where there is no launchd.
fn launchd_herdr_jobs() -> Option<Vec<String>> {
    let out = Command::new("/bin/launchctl").arg("list").output().ok()?;
    let mut jobs: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.split('\t').nth(2))
        .filter(|label| label.starts_with("dev.herdr.server"))
        .map(str::to_owned)
        .collect();
    jobs.sort();
    Some(jobs)
}

/// Asserts that no herdr launchd job new since `before` belongs to `root`:
/// a job from this test carries the root in its program, arguments or env
/// (`launchctl print`, read only). New jobs of other processes are ignored.
fn assert_no_launchd_job_for(root: &Path, before: &Option<Vec<String>>) {
    let (Some(before), Some(after)) = (before, launchd_herdr_jobs()) else {
        eprintln!("skip: launchd inspection unavailable");
        return;
    };
    let uid = unsafe { libc::getuid() };
    let mut roots = vec![root.display().to_string()];
    if let Ok(real) = fs::canonicalize(root) {
        roots.push(real.display().to_string());
    }
    let ours: Vec<&String> = after
        .iter()
        .filter(|label| !before.contains(label))
        .filter(|label| {
            Command::new("/bin/launchctl")
                .arg("print")
                .arg(format!("gui/{uid}/{label}"))
                .output()
                .is_ok_and(|out| {
                    let text = String::from_utf8_lossy(&out.stdout);
                    roots.iter().any(|root| text.contains(root.as_str()))
                })
        })
        .collect();
    assert!(
        ours.is_empty(),
        "this test submitted launchd jobs: {ours:?}"
    );
}

fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    predicate()
}

/// The canonical executable of a running pid.
#[cfg(target_os = "macos")]
fn pid_exe(pid: u32) -> Option<PathBuf> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len = unsafe {
        libc::proc_pidpath(
            pid as libc::c_int,
            buf.as_mut_ptr().cast(),
            buf.len() as u32,
        )
    };
    if len <= 0 {
        return None;
    }
    buf.truncate(len as usize);
    let path = PathBuf::from(String::from_utf8(buf).ok()?);
    fs::canonicalize(&path).ok().or(Some(path))
}

#[cfg(target_os = "linux")]
fn pid_exe(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// apollo in a 106x24 pty with the root's env; dropping it kills and reaps
/// the client through its own handle.
struct ApolloPty {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    output: Arc<Mutex<Vec<u8>>>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
}

impl ApolloPty {
    fn spawn(root: &Root) -> Self {
        Self::spawn_at(root, Path::new(env!("CARGO_BIN_EXE_apollo")))
    }

    fn spawn_at(root: &Root, exe: &Path) -> Self {
        Self::spawn_command(root, exe, &[])
    }

    fn spawn_command(root: &Root, exe: &Path, args: &[&str]) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: ROWS,
                cols: COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open pty");
        let mut cmd = CommandBuilder::new(exe);
        cmd.args(args);
        cmd.env_clear();
        for (key, value) in root.env() {
            cmd.env(key, value);
        }
        cmd.cwd(root.path.join("stockws"));
        let child = pair.slave.spawn_command(cmd).expect("spawn apollo");
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let writer = pair.master.take_writer().expect("pty writer");
        let output = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&output);
        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .extend_from_slice(&buf[..n]);
            }
        });
        Self {
            child,
            writer,
            output,
            _master: pair.master,
        }
    }

    fn screen(&self) -> String {
        let bytes = self
            .output
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        terminal_screen::text(&bytes, COLS, ROWS)
    }

    fn wait_for(&self, timeout: Duration, predicate: impl Fn(&str) -> bool) -> (bool, String) {
        let found = wait_until(timeout, || predicate(&self.screen()));
        (found, self.screen())
    }

    fn type_line(&mut self, line: &str) {
        self.writer
            .write_all(format!("{line}\r").as_bytes())
            .expect("write to apollo");
        self.writer.flush().expect("flush apollo input");
    }
}

impl Drop for ApolloPty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// True when some screen line shows `word` as command output, not as the
/// typed `echo` line.
fn shows_output_line(screen: &str, word: &str) -> bool {
    screen
        .lines()
        .any(|line| line.contains(word) && !line.contains("echo"))
}

#[test]
fn stock_server_accepts_apollo_client() {
    let Some(stock) = stock_herdr() else {
        return;
    };
    let mut root = Root::new("accept", stock);
    root.start_stock_server();
    let launchd_before = launchd_herdr_jobs();
    let mut apollo = ApolloPty::spawn(&root);

    // The sidebar header means the client attached and drew a frame; the pane
    // shell may not draw its prompt until the first input.
    let (attached, screen) = apollo.wait_for(Duration::from_secs(20), |s| s.contains("spaces"));
    assert!(
        attached,
        "apollo never drew a frame:\n{}",
        root.redact(&screen)
    );
    let mut round_trip = false;
    for _ in 0..3 {
        apollo.type_line("echo apollo-rt");
        round_trip = apollo
            .wait_for(Duration::from_secs(5), |s| {
                shows_output_line(s, "apollo-rt")
            })
            .0;
        if round_trip {
            break;
        }
    }
    assert!(
        round_trip,
        "`echo apollo-rt` did not round-trip:\n{}",
        root.redact(&apollo.screen())
    );
    assert_no_launchd_job_for(&root.path, &launchd_before);

    let label = regex::Regex::new(STYLED_LABEL).expect("label pattern");
    let (styled, screen) = apollo.wait_for(Duration::from_secs(5), |s| label.is_match(s));
    assert!(
        styled,
        "styled tab label {STYLED_LABEL:?} missing:\n{}",
        root.redact(&screen)
    );
}

#[test]
fn stock_server_shares_agent_rename_and_clear_with_attached_apollo() {
    let Some(stock) = stock_herdr() else {
        return;
    };
    let mut root = Root::new("name", stock.clone());
    root.start_stock_server();
    let apollo = Path::new(env!("CARGO_BIN_EXE_apollo"));
    let run = |bin: &Path, args: &[&str]| {
        let output = root.command(bin, args).output().expect("run isolated CLI");
        assert!(
            output.status.success(),
            "{args:?}: {}",
            root.redact(&String::from_utf8_lossy(&output.stderr))
        );
        output.stdout
    };
    let json = |bin: &Path, args: &[&str]| -> serde_json::Value {
        serde_json::from_slice(&run(bin, args)).expect("CLI JSON response")
    };
    let workspace = json(&stock, &["workspace", "create", "--focus"]);
    let pane = workspace["result"]["root_pane"]["pane_id"]
        .as_str()
        .unwrap();
    run(
        &stock,
        &[
            "pane",
            "report-agent",
            pane,
            "--source",
            "test",
            "--agent",
            "pi",
            "--state",
            "working",
        ],
    );
    let client = ApolloPty::spawn(&root);
    let wait_label = |label: &str, timeout: Duration| {
        let (found, screen) = client.wait_for(timeout, |s| {
            s.lines().any(|line| {
                line.rsplit_once('│').is_some_and(|(_, sidebar)| {
                    let mut fields = sidebar.split_whitespace().rev();
                    fields.next() == Some(label) && fields.next() == Some("●")
                })
            })
        });
        assert!(
            found,
            "sidebar did not show {label:?}:\n{}",
            root.redact(&screen)
        );
    };
    wait_label("pi", Duration::from_secs(20));
    run(apollo, &["agent", "rename", pane, "reviewer"]);
    let named = json(&stock, &["agent", "get", pane]);
    assert_eq!(named["result"]["agent"]["name"], "reviewer");
    wait_label("reviewer", Duration::from_secs(10));
    run(apollo, &["agent", "rename", pane, "--clear"]);
    let cleared = json(&stock, &["agent", "get", pane]);
    assert_eq!(cleared["result"]["agent"]["pane_id"], pane);
    assert!(cleared["result"]["agent"]["name"].is_null());
    wait_label("pi", Duration::from_secs(10));

    let mut editor = ApolloPty::spawn(&root);
    assert!(
        editor
            .wait_for(Duration::from_secs(20), |s| s.contains("spaces"))
            .0
    );
    for (input, label, name) in [
        ("keyboard-agent", "keyboard-agent", Some("keyboard-agent")),
        ("", "pi", None),
    ] {
        editor.writer.write_all(b"\x02a").unwrap();
        let (opened, screen) = editor.wait_for(Duration::from_secs(5), |s| {
            s.contains("rename agent") && s.contains("esc cancel")
        });
        assert!(
            opened,
            "no keyboard rename prompt:\n{}",
            root.redact(&screen)
        );
        editor.writer.write_all(b"\x03").unwrap();
        editor.type_line(input);
        wait_label(label, Duration::from_secs(10));
        let result = json(&stock, &["agent", "get", pane]);
        assert_eq!(result["result"]["agent"]["pane_id"], pane);
        assert_eq!(result["result"]["agent"]["name"].as_str(), name);
        assert!(
            editor
                .wait_for(Duration::from_secs(5), |s| !s.contains("esc cancel"))
                .0
        );
    }
}

#[test]
fn apollo_autostarts_stock_herdr() {
    let Some(stock) = stock_herdr() else {
        return;
    };
    let mut root = Root::new("auto", stock.clone());
    assert!(UnixStream::connect(root.client_socket()).is_err());
    if root.listening_server_pids().is_none() {
        eprintln!("skip: socket inspection unavailable (no lsof or /proc/net/unix)");
        return;
    }
    let launchd_before = launchd_herdr_jobs();
    let apollo = ApolloPty::spawn_at(&root, &root.install_client());

    let started = wait_until(Duration::from_secs(20), || {
        root.listening_server_pids()
            .is_some_and(|pids| !pids.is_empty())
    });
    let pids = root.listening_server_pids().unwrap_or_default();
    for pid in &pids {
        root.adopt_server(*pid);
    }
    assert!(
        started,
        "apollo started no server:\n{}",
        root.redact(&apollo.screen())
    );
    assert_eq!(pids.len(), 1, "one server per root: {pids:?}");
    assert_no_launchd_job_for(&root.path, &launchd_before);

    let exe = pid_exe(pids[0]).expect("server exe path");
    let stock_exe = fs::canonicalize(&stock).expect("canonical stock herdr");
    let apollo_exe = fs::canonicalize(env!("CARGO_BIN_EXE_apollo")).expect("canonical apollo bin");
    let shown = |path: &Path| root.redact(&path.display().to_string());
    assert!(
        exe != apollo_exe,
        "apollo must never run the server itself: server exe {}",
        shown(&exe)
    );
    assert!(
        exe == stock_exe,
        "autostart must run `herdr` from PATH: server exe {}, want {}",
        shown(&exe),
        shown(&stock_exe)
    );
    assert!(!root.path.join("path-companion-ran").exists());
    drop(apollo);
}

/// Waits for apollo's first frame, then types `echo WORD` (up to 3 times,
/// as the pane shell may not read input until its prompt is up) until the
/// output line shows.
fn round_trips(apollo: &mut ApolloPty, word: &str) -> (bool, String) {
    let (attached, screen) = apollo.wait_for(Duration::from_secs(20), |s| s.contains("spaces"));
    if !attached {
        return (false, screen);
    }
    for _ in 0..3 {
        apollo.type_line(&format!("echo {word}"));
        if apollo
            .wait_for(Duration::from_secs(5), |s| shows_output_line(s, word))
            .0
        {
            return (true, apollo.screen());
        }
    }
    (false, apollo.screen())
}

/// A lone HERDR_CLIENT_SOCKET_PATH that is not `<api>-client.sock`: apollo
/// autostarts stock herdr, which listens on that exact socket, and attaches.
#[test]
fn apollo_cold_start_with_only_a_client_socket_override() {
    let Some(stock) = stock_herdr() else {
        return;
    };
    let mut root = Root::client_only("client-only", stock);
    let client = root.install_client();
    let mut apollo = ApolloPty::spawn_at(&root, &client);
    let up = wait_until(Duration::from_secs(20), || {
        UnixStream::connect(root.client_socket()).is_ok()
    });
    if let Some(pids) = root.listening_server_pids() {
        for pid in pids {
            root.adopt_server(pid);
        }
    }
    assert!(
        up,
        "stock herdr never listened on the override:\n{}",
        root.redact(&apollo.screen())
    );
    let (seen, screen) = round_trips(&mut apollo, "apollo-client-only");
    assert!(seen, "no round trip:\n{}", root.redact(&screen));
    drop(apollo);

    // Reattach to the same server: the same override, a second client.
    let mut again = ApolloPty::spawn_at(&root, &client);
    let (seen, screen) = round_trips(&mut again, "apollo-reattached");
    assert!(
        seen,
        "no round trip after reattach:\n{}",
        root.redact(&screen)
    );
    let servers = root.listening_server_pids().unwrap_or_default();
    assert_eq!(
        servers.len(),
        1,
        "reattach must not start a second server: {servers:?}"
    );
    drop(again);
}

#[test]
fn stock_config_check_only_flags_apollo() {
    let Some(stock) = stock_herdr() else {
        return;
    };
    let root = Root::new("check", stock.clone());
    let output = root
        .command(&stock, &["config", "check"])
        .stdin(Stdio::null())
        .output()
        .expect("run stock config check");
    assert_eq!(
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned()
        ),
        (
            Some(1),
            "config: issues found\nunknown config section [apollo]; ignoring section\n".to_string()
        )
    );
}

#[test]
fn paired_cold_launch_starts_only_the_installed_companion() {
    let Some(stock) = stock_herdr() else { return };
    let mut root = Root::new("pair", stock);
    let client = root.install_client();
    let sibling = client.with_file_name("apollo-server");
    fs::copy(env!("CARGO_BIN_EXE_apollo-server"), &sibling).unwrap();
    let before = launchd_herdr_jobs();
    let mut tui = ApolloPty::spawn_at(&root, &client);
    let (typed, screen) = round_trips(&mut tui, "paired-start");
    let pids = root
        .listening_server_pids()
        .expect("socket ownership inspection");
    for &pid in &pids {
        root.adopt_server(pid);
    }
    assert!(typed, "{}", root.redact(&screen));
    assert_eq!(pids.len(), 1, "expected one daemon");
    assert_eq!(pid_exe(pids[0]), Some(fs::canonicalize(sibling).unwrap()));
    assert!(!root.path.join("path-companion-ran").exists());
    assert_no_launchd_job_for(&root.path, &before);
}

#[test]
fn running_stock_and_prior_build_keep_their_pid_beside_an_invalid_sibling() {
    let Some(stock) = stock_herdr() else { return };
    let Some(prior) = std::env::var_os("APOLLO_COMPAT_PRIOR_SERVER") else {
        assert!(
            std::env::var_os("CI").is_none(),
            "CI needs an independently stamped companion fixture"
        );
        eprintln!("skip: APOLLO_COMPAT_PRIOR_SERVER unset");
        return;
    };
    let prior = PathBuf::from(prior);
    let stamped =
        regex::Regex::new(r"^apollo-server \d+\.\d+\.\d+ \(herdr 0\.9\.5 [0-9a-f]{7,12}\)\n$")
            .unwrap();
    for (name, server) in [("old", &prior), ("stock", &stock)] {
        let mut root = Root::new(name, stock.clone());
        let client = root.install_client();
        let sibling = client.with_file_name("apollo-server");
        fs::write(
            &sibling,
            "#!/bin/sh\ntouch \"$HOME/invalid-sibling-ran\"\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&sibling, fs::Permissions::from_mode(0o755)).unwrap();
        if server == &prior {
            let version = |exe: &Path| {
                let output = root.command(exe, &["--version"]).output().unwrap();
                assert!(output.status.success());
                String::from_utf8(output.stdout).unwrap()
            };
            let old = version(server);
            let new = version(Path::new(env!("CARGO_BIN_EXE_apollo-server")));
            assert!(stamped.is_match(&old) && stamped.is_match(&new));
            assert_ne!(
                old, new,
                "prior fixture must have an independent build identity"
            );
        }
        root.start_server(server);
        let pid = root.server.as_ref().unwrap().id();
        let socket = fs::metadata(root.client_socket()).unwrap().ino();
        let mut tui = ApolloPty::spawn_at(&root, &client);
        let (typed, screen) = round_trips(&mut tui, "same-runtime");
        assert!(typed, "{}", root.redact(&screen));
        assert_eq!(root.listening_server_pids().unwrap(), vec![pid]);
        assert_eq!(pid_exe(pid), Some(fs::canonicalize(server).unwrap()));
        assert_eq!(fs::metadata(root.client_socket()).unwrap().ino(), socket);
        assert!(!root.path.join("invalid-sibling-ran").exists());
        assert!(!root.path.join("path-companion-ran").exists());
    }
}

#[test]
fn companion_rejects_stock_handoff_without_detaching_the_tui() {
    let Some(stock) = stock_herdr() else { return };
    let mut root = Root::new("handoff", stock.clone());
    root.start_server(Path::new(env!("CARGO_BIN_EXE_apollo-server")));
    let pid = root.server.as_ref().unwrap().id();
    let sockets = [root.client_socket(), root.path.join("run/herdr.sock")];
    let inodes = || sockets.each_ref().map(|p| fs::metadata(p).unwrap().ino());
    let original = inodes();
    let mut tui = ApolloPty::spawn(&root);
    assert!(round_trips(&mut tui, "before-handoff").0);
    let importer = root.path.join("bin/importer");
    fs::write(&importer, "#!/bin/sh\ntouch \"$HOME/imported\"\nexit 1\n").unwrap();
    fs::set_permissions(&importer, fs::Permissions::from_mode(0o755)).unwrap();
    for args in [
        vec!["server", "live-handoff"],
        vec![
            "server",
            "live-handoff",
            "--import-exe",
            importer.to_str().unwrap(),
        ],
    ] {
        let response = root.command(&stock, &args).output().unwrap();
        assert_eq!(response.status.code(), Some(1));
        let body: serde_json::Value = serde_json::from_slice(&response.stderr).unwrap();
        assert_eq!(body["id"], "cli:server:live-handoff");
        assert_eq!(body["error"]["code"], "handoff_disabled");
        assert!(
            body["error"]["message"]
                .as_str()
                .is_some_and(|s| s.contains("apollo-server")),
            "{body}"
        );
        assert!(!root.path.join("imported").exists());
        assert_eq!(inodes(), original);
        assert_eq!(root.listening_server_pids().unwrap(), vec![pid]);
    }
    assert!(round_trips(&mut tui, "after-handoff").0);
}

#[test]
fn stock_updater_requires_a_deliberate_stop_for_the_companion() {
    let Some(stock) = stock_herdr() else { return };
    let mut root = Root::new("update", stock.clone());
    let client = root.path.join("bin/direct-herdr");
    fs::copy(&stock, &client).unwrap();
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let manifest = serde_json::json!({"version":"0.9.6", "protocol":23, "endpoint_generation":2,
        "notes":"fixture", "assets":{(platform):{"url":"fixture-asset", "sha256":"00".repeat(32)}}});
    fs::write(root.path.join("manifest.json"), manifest.to_string()).unwrap();
    let transport = root.path.join("bin/curl");
    fs::write(&transport, "#!/bin/sh\nfor last do :; done\ncase \"$last\" in */latest.json) exec /bin/cat \"$HOME/manifest.json\";; fixture-asset) touch \"$HOME/download-requested\";; esac\nexit 1\n").unwrap();
    fs::set_permissions(&transport, fs::Permissions::from_mode(0o755)).unwrap();
    root.start_server(Path::new(env!("CARGO_BIN_EXE_apollo-server")));
    let pid = root.server.as_ref().unwrap().id();
    let inode = fs::metadata(root.client_socket()).unwrap().ino();
    let mut tui = ApolloPty::spawn(&root);
    assert!(round_trips(&mut tui, "before-update").0);
    let mut updater = ApolloPty::spawn_command(&root, &client, &["update", "--handoff"]);
    let (asked, screen) = updater.wait_for(Duration::from_secs(8), |s| {
        s.contains("stop after installing? [y/N]")
    });
    assert!(asked, "{}", root.redact(&screen));
    assert!(screen.contains("Stopping exits pane processes."));
    assert!(!root.path.join("download-requested").exists());
    updater.type_line("n");
    assert!(wait_until(Duration::from_secs(8), || updater
        .child
        .try_wait()
        .unwrap()
        .is_some_and(|s| !s.success())));
    assert!(root.path.join("download-requested").is_file());
    assert_eq!(root.listening_server_pids().unwrap(), vec![pid]);
    assert_eq!(fs::metadata(root.client_socket()).unwrap().ino(), inode);
    assert!(round_trips(&mut tui, "after-update").0);
}

#[test]
fn explicitly_named_companion_accepts_stock_commands_in_that_session_only() {
    let Some(stock) = stock_herdr() else { return };
    let mut root = Root::client_only("named", stock.clone());
    let name = "review";
    let socket = root
        .path
        .join("config/herdr/sessions/review/herdr-client.sock");
    root.server = Some(
        root.command(
            Path::new(env!("CARGO_BIN_EXE_apollo-server")),
            &["--session", name, "server"],
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap(),
    );
    assert!(
        wait_until(Duration::from_secs(15), || UnixStream::connect(&socket)
            .is_ok()),
        "named private session did not bind its client socket"
    );
    let status = root
        .command(&stock, &["--session", name, "status", "server", "--json"])
        .output()
        .unwrap();
    assert!(status.status.success());
    let body: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(body["session"], name);
    assert_eq!(body["running"], true);
    assert_eq!(body["capabilities"]["live_handoff"], false);
    assert!(!root.client_socket().exists());
    assert!(!root.path.join("config/herdr/herdr.sock").exists());
    assert!(root
        .command(&stock, &["--session", name, "server", "stop"])
        .status()
        .unwrap()
        .success());
    assert!(wait_until(Duration::from_secs(10), || root
        .server
        .as_mut()
        .unwrap()
        .try_wait()
        .unwrap()
        .is_some_and(|s| s.success())));
}
