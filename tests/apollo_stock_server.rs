//! apollo against a stock herdr 0.9.5: set `APOLLO_STOCK_HERDR` to the stock
//! binary (e.g. `/opt/homebrew/bin/herdr`); unset, every test skips.
//!
//! Each test owns a fresh temp root: HOME, XDG_*, HERDR_CONFIG_PATH and the
//! sockets live under it, and PATH starts with `$T/bin`, where `herdr` links
//! to the stock binary. Nothing reads or writes the user's herdr state.
#![cfg(all(unix, feature = "apollo"))]

#[path = "support/terminal_screen.rs"]
mod terminal_screen;

use std::fs;
use std::io::{Read, Write};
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

fn stock_herdr() -> Option<PathBuf> {
    match std::env::var_os("APOLLO_STOCK_HERDR") {
        Some(path) if !path.is_empty() => Some(PathBuf::from(path)),
        _ => {
            eprintln!("skip: APOLLO_STOCK_HERDR unset");
            None
        }
    }
}

/// An isolated root; dropping it stops its server and removes the root.
struct Root {
    path: PathBuf,
    stock: PathBuf,
    server: Option<Child>,
    server_pids: Vec<u32>,
}

impl Root {
    fn new(name: &str, stock: PathBuf) -> Self {
        // Short: macOS caps unix socket paths at 104 bytes.
        let path = std::env::temp_dir().join(format!("as-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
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
            server_pids: Vec::new(),
        }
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
            ("HERDR_SOCKET_PATH", at("run/herdr.sock")),
            ("HERDR_DISABLE_SOUND", "1".into()),
            ("PATH", format!("{}:{SYSTEM_PATH}", at("bin"))),
            ("SHELL", "/bin/sh".into()),
            ("TERM", "xterm-256color".into()),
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
        self.path.join("run/herdr-client.sock")
    }

    fn start_stock_server(&mut self) {
        let child = self
            .command(&self.stock.clone(), &["server"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start stock server");
        self.server_pids.push(child.id());
        self.server = Some(child);
        assert!(
            wait_until(Duration::from_secs(15), || UnixStream::connect(
                self.client_socket()
            )
            .is_ok()),
            "stock server socket never came up"
        );
    }

    /// Pids of `server` processes holding this root's client socket.
    fn listening_server_pids(&self) -> Vec<u32> {
        let Ok(output) = Command::new("/usr/sbin/lsof")
            .arg("-t")
            .arg(self.client_socket())
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.trim().parse::<u32>().ok())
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
            .collect()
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
        if let Some(mut child) = self.server.take() {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        // Only pids this test recorded as servers on its own socket.
        for pid in &self.server_pids {
            if process_alive(*pid) {
                unsafe {
                    libc::kill(*pid as libc::pid_t, libc::SIGTERM);
                }
            }
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn process_alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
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

/// apollo in a 106x24 pty with the root's env; dropping it kills the client.
struct ApolloPty {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    output: Arc<Mutex<Vec<u8>>>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
}

impl ApolloPty {
    fn spawn(root: &Root) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: ROWS,
                cols: COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open pty");
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_apollo"));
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
    let mut apollo = ApolloPty::spawn(&root);

    // The sidebar header means the client attached and drew a frame; the pane
    // shell may not draw its prompt until the first input.
    let (attached, screen) = apollo.wait_for(Duration::from_secs(20), |s| s.contains("spaces"));
    assert!(attached, "apollo never drew a frame:\n{screen}");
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
        apollo.screen()
    );

    let label = regex::Regex::new(STYLED_LABEL).expect("label pattern");
    let (styled, screen) = apollo.wait_for(Duration::from_secs(5), |s| label.is_match(s));
    assert!(
        styled,
        "styled tab label {STYLED_LABEL:?} missing:\n{screen}"
    );
}

#[test]
fn apollo_autostarts_stock_herdr() {
    let Some(stock) = stock_herdr() else {
        return;
    };
    let mut root = Root::new("auto", stock.clone());
    assert!(UnixStream::connect(root.client_socket()).is_err());
    let apollo = ApolloPty::spawn(&root);

    let started = wait_until(Duration::from_secs(20), || {
        !root.listening_server_pids().is_empty()
    });
    let pids = root.listening_server_pids();
    root.server_pids.extend(&pids);
    assert!(started, "apollo started no server:\n{}", apollo.screen());
    assert_eq!(pids.len(), 1, "one server per root: {pids:?}");

    let exe = pid_exe(pids[0]).expect("server exe path");
    let stock_exe = fs::canonicalize(&stock).expect("canonical stock herdr");
    let apollo_exe = fs::canonicalize(env!("CARGO_BIN_EXE_apollo")).expect("canonical apollo bin");
    assert_ne!(exe, apollo_exe, "apollo must never run the server itself");
    assert_eq!(exe, stock_exe, "autostart must run `herdr` from PATH");
    drop(apollo);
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
