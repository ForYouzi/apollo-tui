//! Shared SSH test fixture: a fake `ssh`, a mock remote `apollo` and a mock
//! HTTP server. Std only, so `tests/support` includes this file as well.
#![allow(dead_code)]

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// What the mock remote `apollo` does after it records its argv.
pub enum Mock {
    /// Prints the output of the first entry whose key is a substring of the
    /// space-joined argv; exits 1 when none matches.
    Script(Vec<(&'static str, &'static str)>),
    /// Records its pid and argv, then `exec`s the given binary.
    Wrap(PathBuf),
    /// Copies stdin to stdout, like a bridge.
    EchoStdin,
    /// The one run that claims the marker fails (exit 1, no output); every
    /// other run prints the text.
    FailOnce(&'static str),
}

fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn path_quote(path: &Path) -> String {
    sh_quote(path.to_str().expect("fixture paths are UTF-8"))
}

/// `home` must be a real directory (not a link), strictly inside `root`
/// once both are resolved, so setup can never write into a real HOME.
fn checked_home(root: &Path, home: &Path) {
    let meta = fs::symlink_metadata(home)
        .unwrap_or_else(|err| panic!("remote home {}: {err}", home.display()));
    assert!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "remote home {} must be a real directory, not a link",
        home.display()
    );
    let real_root = fs::canonicalize(root).expect("fixture root resolves");
    let real_home = fs::canonicalize(home).expect("remote home resolves");
    assert!(
        real_home.starts_with(&real_root) && real_home != real_root,
        "remote home {} must be inside fixture root {}",
        home.display(),
        root.display()
    );
}

/// Makes `base/rel` one part at a time; an existing part must be a real
/// directory, never a link, so nothing below it is reached through one.
fn real_dir(base: &Path, rel: &str) -> PathBuf {
    let mut dir = base.to_path_buf();
    for part in Path::new(rel).components() {
        dir.push(part);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&dir).unwrap();
                assert!(
                    meta.is_dir() && !meta.file_type().is_symlink(),
                    "{} must be a real directory, not a link",
                    dir.display()
                );
            }
            Err(err) => panic!("create {}: {err}", dir.display()),
        }
    }
    dir
}

// shortcut: a script written here and run at once can hit ETXTBSY on Linux if
// another test thread forks while the write fd is open. Callers that see it
// may retry the spawn; no fixture test has hit it.
/// Creates `dir/name` with O_EXCL: an existing file or link there panics, so
/// nothing is ever written through a link.
fn new_executable(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(&path)
        .unwrap_or_else(|err| panic!("create {}: {err}", path.display()));
    file.write_all(body.as_bytes()).unwrap();
    path
}

const FAKE_SSH: &str = r#"
transport=''
add() { transport="${transport:+$transport }$*"; }
option() {
    case "$1" in
        ControlMaster=auto) master=1 ;;
        ProxyCommand=false) mux_only=1 ;;
    esac
}
control='' master='' mux_only='' query='' control_op=''
while [ $# -gt 0 ]; do
    case "$1" in
        -o) add "$1" "$2"; option "$2"; shift 2 ;;
        -o?*) add "$1"; option "${1#-o}"; shift ;;
        -S) control=$2; add "$1" "$2"; shift 2 ;;
        -G) query=1; add "$1"; shift ;;
        -O) control_op=$2; add "$1" "$2"; shift 2 ;;
        -[BbcDEeFIiJLlmPpQRWw]) add "$1" "$2"; shift 2 ;;
        -*) add "$1"; shift ;;
        *) add "$1"; shift; break ;;
    esac
done
remote="$*"
printf '%s\n' "$transport" >> "$root/ssh-transport"
if [ -n "$query" ]; then
    [ -n "$control" ] && printf 'controlpath %s\n' "$control"
    exit 0
fi
if [ -n "$control_op" ]; then
    if [ -n "$control" ] && [ -S "$control" ]; then
        [ "$control_op" = check ] && printf '%s\n' 'Master running (fake)' >&2
        exit 0
    fi
    printf 'Control socket connect(%s): No such file or directory\n' "$control" >&2
    exit 255
fi
if [ -n "$mux_only" ] && [ ! -S "$control" ]; then
    printf '%s\n' 'fake ssh: no master and ProxyCommand=false' >&2
    exit 255
fi
if [ -n "$master" ] && [ -n "$control" ] && [ ! -S "$control" ]; then
    printf '%s\n' "$control" >> "$root/master-requests"
    waited=0
    while [ ! -S "$control" ] && [ "$waited" -lt 50 ]; do
        sleep 0.1
        waited=$((waited + 1))
    done
fi
# The remote side sees none of the host's apollo or herdr overrides.
unset APOLLO_CONFIG_PATH HERDR_CONFIG_PATH
for name in $(env | sed -n -E 's/^((APOLLO|HERDR)_[A-Za-z0-9_]*)=.*/\1/p'); do
    unset "$name"
done
export HOME="$remote_home"
export XDG_CONFIG_HOME="$remote_home/.config"
export XDG_STATE_HOME="$remote_home/.local/state"
export TMPDIR="$remote_home/tmp"
export PATH="$remote_home/bin:/usr/bin:/bin"
cd "$remote_home" || exit 255
[ -n "$remote" ] || exec /bin/sh
printf '%s\n' "$remote" >> "$root/ssh-calls"
exec /bin/sh -c "$remote"
"#;

const UNAME_SHIM: &str = r#"#!/bin/sh
case "$1" in
    -s) printf '%s\n' "${FAKE_UNAME_S:-$(PATH=/usr/bin:/bin uname -s)}" ;;
    -m) printf '%s\n' "${FAKE_UNAME_M:-$(PATH=/usr/bin:/bin uname -m)}" ;;
    *) PATH=/usr/bin:/bin exec uname "$@" ;;
esac
"#;

const NESTED_SSH_SHIM: &str = r#"#!/bin/sh
printf '%s\n' 'fake ssh: nested ssh refused' >&2
exit 255
"#;

/// Writes `root/bin/ssh`. It logs the transport args (options and host) to
/// `root/ssh-transport` and the remote command to `root/ssh-calls`, then runs
/// the command with `/bin/sh -c` as if `remote_home` were the remote HOME:
/// HOME, XDG dirs and TMPDIR under it, `PATH=$remote_home/bin:/usr/bin:/bin`
/// (with `uname` and fail-loud `ssh` shims), and every `APOLLO_*`/`HERDR_*`
/// var unset. `-G` prints the `-S` path as `controlpath`; `-O` succeeds only
/// when a socket is at the `-S` path. With `ControlMaster=auto` and no socket
/// there, it logs the path to `root/master-requests` and waits up to 5 s for
/// one; with `ProxyCommand=false` it fails (255) unless that socket exists.
/// `remote_home` must be a real directory inside `root`.
pub fn fake_ssh(root: &Path, remote_home: &Path) -> PathBuf {
    checked_home(root, remote_home);
    let ssh = new_executable(
        &real_dir(root, "bin"),
        "ssh",
        &format!(
            "#!/bin/sh\nroot={}\nremote_home={}\n{FAKE_SSH}",
            path_quote(root),
            path_quote(remote_home)
        ),
    );
    let remote_bin = real_dir(remote_home, "bin");
    new_executable(&remote_bin, "uname", UNAME_SHIM);
    new_executable(&remote_bin, "ssh", NESTED_SSH_SHIM);
    real_dir(remote_home, "tmp");
    ssh
}

/// Installs a mock `home/.local/bin/apollo`. Each run appends one record to
/// `root/apollo-argv` (read it with `apollo_calls`), then acts as `mock`
/// says. `home` must be a real directory inside `root`.
pub fn mock_apollo(home: &Path, root: &Path, mock: Mock) -> PathBuf {
    checked_home(root, home);
    // One NUL-separated record per run: pid, argc, then each arg. Small enough
    // for printf's single write, so concurrent appends do not interleave.
    let mut script = format!(
        "#!/bin/sh\nprintf '%s\\0' \"$$\" \"$#\" \"$@\" >> {}\n",
        path_quote(&root.join("apollo-argv"))
    );
    match mock {
        Mock::Script(entries) => {
            for (needle, output) in entries {
                script.push_str(&format!(
                    "case \"$*\" in *{}*) printf '%s' {}; exit 0 ;; esac\n",
                    sh_quote(needle),
                    sh_quote(output)
                ));
            }
            script.push_str("exit 1\n");
        }
        Mock::Wrap(bin) => script.push_str(&format!("exec {} \"$@\"\n", path_quote(&bin))),
        Mock::EchoStdin => script.push_str("exec cat\n"),
        // mkdir is atomic: exactly one run creates the marker, and that run fails.
        Mock::FailOnce(output) => script.push_str(&format!(
            "if mkdir {} 2>/dev/null; then exit 1; fi\nprintf '%s' {}\n",
            path_quote(&root.join("apollo-failed-once")),
            sh_quote(output)
        )),
    }
    new_executable(&real_dir(home, ".local/bin"), "apollo", &script)
}

/// One recorded run of the mock apollo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApolloCall {
    pub pid: u32,
    pub args: Vec<String>,
}

/// Every run logged in `root/apollo-argv`, in order.
pub fn apollo_calls(root: &Path) -> Vec<ApolloCall> {
    let log = fs::read(root.join("apollo-argv")).unwrap_or_default();
    let mut fields = log
        .split(|byte| *byte == 0)
        .map(|field| String::from_utf8_lossy(field).into_owned());
    let mut calls = Vec::new();
    while let Some(pid) = fields.next().filter(|pid| !pid.is_empty()) {
        let pid = pid.parse().expect("argv record pid");
        let argc: usize = fields
            .next()
            .and_then(|argc| argc.parse().ok())
            .expect("argv record argc");
        let args: Vec<String> = fields.by_ref().take(argc).collect();
        assert_eq!(args.len(), argc, "truncated argv record");
        calls.push(ApolloCall { pid, args });
    }
    calls
}

/// A Linux platform this host cannot run natively, for cross-install tests.
pub fn foreign_uname() -> (&'static str, &'static str) {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        ("Linux", "aarch64")
    } else {
        ("Linux", "x86_64")
    }
}

/// How long one blocked read or write may wait before the worker checks
/// whether the server was dropped.
const HTTP_POLL: Duration = Duration::from_millis(100);

/// Serves `files` (path, body) on a loopback port and logs each request path.
/// The `truncate` path claims 100 more bytes than it sends, then closes. Once
/// every clone of the returned log is dropped, the server stops within about
/// `HTTP_POLL`: an open connection is shut down (both ways), even when the
/// client stopped reading, and the listener closes.
pub fn mock_http(
    files: Vec<(String, Vec<u8>)>,
    truncate: Option<String>,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let weak = Arc::downgrade(&log);
    std::thread::spawn(move || serve(listener, files, truncate, weak));
    (url, log)
}

fn serve(
    listener: TcpListener,
    files: Vec<(String, Vec<u8>)>,
    truncate: Option<String>,
    log: Weak<Mutex<Vec<String>>>,
) {
    while log.strong_count() > 0 {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = respond(&stream, &files, truncate.as_deref(), &log);
                let _ = stream.shutdown(Shutdown::Both);
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return,
        }
    }
}

fn timed_out(err: &std::io::Error) -> bool {
    matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

/// Writes all of `bytes`, giving up once the server is dropped.
fn send(
    mut stream: &TcpStream,
    mut bytes: &[u8],
    log: &Weak<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    while !bytes.is_empty() {
        if log.strong_count() == 0 {
            return Err(ErrorKind::BrokenPipe.into());
        }
        match stream.write(bytes) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(sent) => bytes = &bytes[sent..],
            Err(err) if timed_out(&err) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn respond(
    mut stream: &TcpStream,
    files: &[(String, Vec<u8>)],
    truncate: Option<&str>,
    log: &Weak<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(HTTP_POLL))?;
    stream.set_write_timeout(Some(HTTP_POLL))?;
    let mut request = Vec::new();
    let mut buf = [0; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        if log.strong_count() == 0 {
            return Ok(());
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(read) => request.extend_from_slice(&buf[..read]),
            Err(err) if timed_out(&err) => {}
            Err(err) => return Err(err),
        }
    }
    let request = String::from_utf8_lossy(&request);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .unwrap_or_default()
        .to_string();
    if let Some(log) = log.upgrade() {
        log.lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(path.clone());
    }
    let Some((_, body)) = files.iter().find(|(name, _)| *name == path) else {
        return send(
            stream,
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            log,
        );
    };
    let length = if truncate == Some(path.as_str()) {
        body.len() + 100
    } else {
        body.len()
    };
    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
    send(stream, head.as_bytes(), log)?;
    send(stream, body, log)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::process::{Command, Output, Stdio};
    use std::time::{Duration, Instant};

    /// A fixture root this test created exclusively; removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            use std::hash::{BuildHasher, Hasher};
            let suffix = std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish();
            let dir = Path::new("/tmp").join(format!("fssh-{}-{suffix:016x}", std::process::id()));
            fs::create_dir(&dir).expect("fresh fixture root");
            let scratch = Self(dir);
            fs::create_dir(scratch.home()).expect("fresh remote home");
            scratch
        }

        fn home(&self) -> PathBuf {
            self.0.join("home")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    fn stdout(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn ssh(ssh: &Path, args: &[&str]) -> Output {
        Command::new(ssh).args(args).output().expect("run fake ssh")
    }

    fn executable(path: &Path, body: &str) {
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn fake_ssh_splits_transport_and_remote() {
        let scratch = Scratch::new();
        let ssh_path = fake_ssh(&scratch.0, &scratch.home());
        assert_eq!(ssh_path, scratch.0.join("bin/ssh"));

        let output = Command::new(&ssh_path)
            .args(["-S", "/x", "-o", "A=b", "host", "uname -s"])
            .env("FAKE_UNAME_S", "FakeOS")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(stdout(&output), "FakeOS\n");

        let output = ssh(&ssh_path, &["-S", "/x", "-G", "host"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(stdout(&output), "controlpath /x\n");

        assert_eq!(
            read(&scratch.0.join("ssh-transport")),
            "-S /x -o A=b host\n-S /x -G host\n"
        );
        assert_eq!(read(&scratch.0.join("ssh-calls")), "uname -s\n");
    }

    #[test]
    fn fake_ssh_runs_remote_side_in_remote_home() {
        let scratch = Scratch::new();
        let home = scratch.home();
        let ssh_path = fake_ssh(&scratch.0, &home);

        let output = ssh(
            &ssh_path,
            &[
                "host",
                r#"printf '%s\n' "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$TMPDIR" "$(pwd)"; command -v uname"#,
            ],
        );

        assert!(output.status.success(), "{output:?}");
        let home = home.display();
        assert_eq!(
            stdout(&output),
            format!("{home}\n{home}/.config\n{home}/.local/state\n{home}/tmp\n{home}\n{home}/bin/uname\n")
        );
    }

    #[test]
    fn fake_ssh_models_the_control_master() {
        let scratch = Scratch::new();
        let ssh_path = fake_ssh(&scratch.0, &scratch.home());
        let socket = scratch.0.join("m.sock");
        let socket_arg = socket.to_str().unwrap();
        let requests = scratch.0.join("master-requests");

        let child = Command::new(&ssh_path)
            .args([
                "-S",
                socket_arg,
                "-o",
                "ControlMaster=auto",
                "host",
                "echo hi",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while read(&requests) != format!("{socket_arg}\n") {
            assert!(Instant::now() < deadline, "no master request");
            std::thread::sleep(Duration::from_millis(20));
        }
        let _master = UnixListener::bind(&socket).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(stdout(&output), "hi\n");

        // A live master: the mux-only probe passes and no new master is asked for.
        let output = ssh(
            &ssh_path,
            &["-S", socket_arg, "-o", "ProxyCommand=false", "host", "exit"],
        );
        assert!(output.status.success(), "{output:?}");
        let output = ssh(
            &ssh_path,
            &["-S", socket_arg, "-o", "ControlMaster=auto", "host", "true"],
        );
        assert!(output.status.success(), "{output:?}");

        // No master: the mux-only probe fails.
        let missing = scratch.0.join("none.sock");
        let output = ssh(
            &ssh_path,
            &[
                "-S",
                missing.to_str().unwrap(),
                "-o",
                "ProxyCommand=false",
                "host",
                "exit",
            ],
        );
        assert_eq!(output.status.code(), Some(255), "{output:?}");
        assert_eq!(read(&requests), format!("{socket_arg}\n"));
    }

    #[test]
    fn mock_apollo_records_executed_argv() {
        let scratch = Scratch::new();
        let home = scratch.home();
        let ssh_path = fake_ssh(&scratch.0, &home);
        let apollo = mock_apollo(
            &home,
            &scratch.0,
            Mock::Script(vec![("status client", "{\"clients\":[]}")]),
        );
        assert_eq!(apollo, home.join(".local/bin/apollo"));

        // The shape `posix_base64_command` (src/remote/attach.rs) builds, for
        // the script `exec "$HOME/.local/bin/apollo" --session default status client --json`.
        const ENCODED: &str = "/bin/sh -c 'exec 3<&0; echo ZXhlYyAiJEhPTUUvLmxvY2FsL2Jpbi9hcG9sbG8iIC0tc2Vzc2lvbiBkZWZhdWx0IHN0YXR1cyBjbGllbnQgLS1qc29u | (base64 --decode 2>/dev/null || base64 -d 2>/dev/null || base64 -D 2>/dev/null) | /bin/sh -s'";
        let output = ssh(&ssh_path, &["-T", "host", ENCODED]);

        assert!(output.status.success(), "{output:?}");
        assert_eq!(stdout(&output), "{\"clients\":[]}");
        let calls = apollo_calls(&scratch.0);
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(calls[0].pid > 1, "{calls:?}");
        assert_eq!(
            calls[0].args,
            ["--session", "default", "status", "client", "--json"]
        );
        // ssh-calls keeps the command as sent; only apollo-argv is decoded.
        assert_eq!(read(&scratch.0.join("ssh-calls")), format!("{ENCODED}\n"));

        let output = ssh(&ssh_path, &["host", r#""$HOME/.local/bin/apollo" other"#]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
    }

    #[test]
    fn mock_apollo_wraps_real() {
        let scratch = Scratch::new();
        let home = scratch.home();
        let ssh_path = fake_ssh(&scratch.0, &home);
        let real = scratch.0.join("real-apollo");
        executable(&real, "#!/bin/sh\nprintf '%s %s\\n' \"$$\" \"$*\"\n");
        mock_apollo(&home, &scratch.0, Mock::Wrap(real));

        let output = ssh(
            &ssh_path,
            &["host", r#""$HOME/.local/bin/apollo" server --json"#],
        );

        assert!(output.status.success(), "{output:?}");
        // The real binary prints its own pid; the mock recorded the same one.
        let printed = stdout(&output);
        let calls = apollo_calls(&scratch.0);
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].args, ["server", "--json"]);
        assert_eq!(printed, format!("{} server --json\n", calls[0].pid));
    }

    #[test]
    fn mock_apollo_echoes_stdin() {
        let scratch = Scratch::new();
        let home = scratch.home();
        let ssh_path = fake_ssh(&scratch.0, &home);
        mock_apollo(&home, &scratch.0, Mock::EchoStdin);

        let mut child = Command::new(&ssh_path)
            .args([
                "host",
                r#"exec "$HOME/.local/bin/apollo" remote-client-bridge"#,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"ping\npong\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();

        assert!(output.status.success(), "{output:?}");
        assert_eq!(stdout(&output), "ping\npong\n");
        let calls = apollo_calls(&scratch.0);
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].args, ["remote-client-bridge"]);
    }

    #[test]
    fn mock_apollo_fails_once_then_succeeds() {
        let scratch = Scratch::new();
        let home = scratch.home();
        let ssh_path = fake_ssh(&scratch.0, &home);
        mock_apollo(&home, &scratch.0, Mock::FailOnce("ok"));
        let call = r#""$HOME/.local/bin/apollo" status"#;

        let first = ssh(&ssh_path, &["host", call]);
        let second = ssh(&ssh_path, &["host", call]);
        let third = ssh(&ssh_path, &["host", call]);

        assert_eq!(first.status.code(), Some(1), "{first:?}");
        assert_eq!(stdout(&first), "");
        for output in [&second, &third] {
            assert!(output.status.success(), "{output:?}");
            assert_eq!(stdout(output), "ok");
        }
        assert_eq!(apollo_calls(&scratch.0).len(), 3);
    }

    #[test]
    fn foreign_uname_is_linux_on_another_arch() {
        let (os, arch) = foreign_uname();
        assert_eq!(os, "Linux");
        assert!(["x86_64", "aarch64"].contains(&arch));
        assert!(!(cfg!(target_os = "linux") && arch == std::env::consts::ARCH));
    }

    fn panics(f: impl FnOnce() -> PathBuf) -> bool {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err()
    }

    fn entries(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn setup_refuses_a_linked_or_outside_remote_home() {
        let scratch = Scratch::new();
        let sentinel = scratch.0.join("sentinel");
        fs::create_dir(&sentinel).unwrap();
        let linked = scratch.0.join("linked-home");
        std::os::unix::fs::symlink(&sentinel, &linked).unwrap();
        let other = Scratch::new();

        for home in [linked, other.home(), scratch.0.clone()] {
            assert!(panics(|| fake_ssh(&scratch.0, &home)), "{}", home.display());
            assert!(
                panics(|| mock_apollo(&home, &scratch.0, Mock::EchoStdin)),
                "{}",
                home.display()
            );
        }
        assert_eq!(entries(&sentinel), 0);
        assert_eq!(entries(&other.home()), 0);
        assert!(!scratch.0.join("bin").exists());
    }

    #[test]
    fn setup_never_writes_through_links_inside_home() {
        let scratch = Scratch::new();
        let home = scratch.home();
        let sentinel = scratch.0.join("sentinel");
        fs::create_dir(&sentinel).unwrap();
        std::os::unix::fs::symlink(&sentinel, home.join("bin")).unwrap();
        assert!(panics(|| fake_ssh(&scratch.0, &home)));

        fs::create_dir_all(home.join(".local/bin")).unwrap();
        let target = sentinel.join("real-apollo");
        fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, home.join(".local/bin/apollo")).unwrap();
        assert!(panics(|| mock_apollo(&home, &scratch.0, Mock::EchoStdin)));

        assert_eq!(entries(&sentinel), 1);
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
    }

    #[test]
    fn fake_ssh_scrubs_host_overrides() {
        let scratch = Scratch::new();
        let home = scratch.home();
        let ssh_path = fake_ssh(&scratch.0, &home);

        let output = Command::new(&ssh_path)
            .args([
                "host",
                "env | grep -E '^(APOLLO|HERDR)_'; printf '%s\\n' \"$PATH\"; command -v ssh; ssh other true; echo \"nested=$?\"",
            ])
            .env("APOLLO_CONFIG_PATH", "/host/apollo.toml")
            .env("HERDR_CONFIG_PATH", "/host/herdr.toml")
            .env("APOLLO_SESSION", "host")
            .env("HERDR_SESSION", "host")
            .env("PATH", format!("{}:/usr/bin:/bin", scratch.0.join("hostbin").display()))
            .output()
            .unwrap();

        let home = home.display();
        assert_eq!(
            stdout(&output),
            format!("{home}/bin:/usr/bin:/bin\n{home}/bin/ssh\nnested=255\n")
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("nested ssh refused"),
            "{output:?}"
        );
    }

    #[test]
    fn wrapped_config_check_sees_only_fixture_paths() {
        // Set only in the integration crates, which include this file through
        // tests/support; the bin crate has no built apollo to wrap.
        let Some(apollo) = option_env!("CARGO_BIN_EXE_apollo") else {
            return;
        };
        let scratch = Scratch::new();
        let home = scratch.home();
        let ssh_path = fake_ssh(&scratch.0, &home);
        mock_apollo(&home, &scratch.0, Mock::Wrap(PathBuf::from(apollo)));
        let host_overlay = scratch.0.join("host-overlay.toml");
        let host_base = scratch.0.join("host-base.toml");
        fs::write(&host_overlay, "").unwrap();
        fs::write(&host_base, "").unwrap();

        let output = Command::new(&ssh_path)
            .args(["host", r#""$HOME/.local/bin/apollo" config check"#])
            .env("APOLLO_CONFIG_PATH", &host_overlay)
            .env("HERDR_CONFIG_PATH", &host_base)
            .output()
            .unwrap();

        let text = stdout(&output);
        assert!(!text.contains("host-"), "{text}");
        let layers: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("base ") || line.starts_with("overlay "))
            .collect();
        assert_eq!(layers.len(), 2, "{output:?}");
        for line in layers {
            let path = line.split_once(' ').unwrap().1;
            assert!(path.starts_with(home.to_str().unwrap()), "{line}");
        }
    }

    #[test]
    fn mock_http_stops_while_a_client_stalls() {
        let (url, log) = mock_http(vec![("/big".to_string(), vec![0; 32 << 20])], None);
        let address = url.strip_prefix("http://").unwrap().to_string();
        let mut stalled = std::net::TcpStream::connect(&address).unwrap();
        write!(stalled, "GET /big HTTP/1.1\r\nHost: {address}\r\n\r\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while log.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "request not seen");
            std::thread::sleep(Duration::from_millis(10));
        }

        drop(log);
        // The listener closes only once the worker leaves the stalled write.
        let deadline = Instant::now() + Duration::from_secs(3);
        while std::net::TcpStream::connect(&address).is_ok() {
            assert!(Instant::now() < deadline, "worker stuck writing");
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(stalled);
    }

    #[test]
    fn mock_apollo_fail_once_is_atomic() {
        for round in 0..5 {
            let scratch = Scratch::new();
            let home = scratch.home();
            let ssh_path = fake_ssh(&scratch.0, &home);
            mock_apollo(&home, &scratch.0, Mock::FailOnce("ok"));
            let go = scratch.0.join("go");
            let call = format!(
                "while [ ! -e {} ]; do :; done; exec \"$HOME/.local/bin/apollo\" status",
                go.display()
            );
            let children: Vec<_> = (0..8)
                .map(|_| {
                    Command::new(&ssh_path)
                        .args(["host", &call])
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap()
                })
                .collect();
            std::thread::sleep(Duration::from_millis(200));
            fs::write(&go, "").unwrap();
            let outputs: Vec<Output> = children
                .into_iter()
                .map(|child| child.wait_with_output().unwrap())
                .collect();

            let failed = outputs
                .iter()
                .filter(|output| output.status.code() == Some(1))
                .count();
            assert_eq!(failed, 1, "round {round}: {outputs:?}");
            let ok = outputs
                .iter()
                .filter(|output| output.status.success() && stdout(output) == "ok")
                .count();
            assert_eq!(ok, 7, "round {round}: {outputs:?}");
        }
    }

    #[test]
    fn fake_ssh_control_ops_report_the_master() {
        let scratch = Scratch::new();
        let ssh_path = fake_ssh(&scratch.0, &scratch.home());
        let socket = scratch.0.join("c.sock");
        let socket_arg = socket.to_str().unwrap();

        for op in ["check", "exit", "stop"] {
            let output = ssh(&ssh_path, &["-S", socket_arg, "-O", op, "host"]);
            assert_eq!(output.status.code(), Some(255), "{op}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains(&format!("Control socket connect({socket_arg})")),
                "{op}: {output:?}"
            );
        }
        let _master = UnixListener::bind(&socket).unwrap();
        for op in ["check", "exit", "stop"] {
            let output = ssh(&ssh_path, &["-S", socket_arg, "-O", op, "host"]);
            assert!(output.status.success(), "{op}: {output:?}");
        }
    }

    #[test]
    fn argv_log_keeps_arg_boundaries() {
        let scratch = Scratch::new();
        let home = scratch.home();
        let ssh_path = fake_ssh(&scratch.0, &home);
        mock_apollo(&home, &scratch.0, Mock::Script(vec![("status", "")]));

        for call in [
            r#""$HOME/.local/bin/apollo" status client"#,
            r#""$HOME/.local/bin/apollo" "status client""#,
            r#""$HOME/.local/bin/apollo" "a
b" '' c"#,
            r#""$HOME/.local/bin/apollo""#,
        ] {
            ssh(&ssh_path, &["host", call]);
        }

        let calls = apollo_calls(&scratch.0);
        let args: Vec<Vec<&str>> = calls
            .iter()
            .map(|call| call.args.iter().map(String::as_str).collect())
            .collect();
        assert_eq!(
            args,
            vec![
                vec!["status", "client"],
                vec!["status client"],
                vec!["a\nb", "", "c"],
                vec![],
            ]
        );
        assert!(calls.iter().all(|call| call.pid > 1), "{calls:?}");
    }

    fn get(url: &str, path: &str) -> String {
        let address = url.strip_prefix("http://").unwrap();
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\n\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn mock_http_serves_logs_truncates_and_stops() {
        let (url, log) = mock_http(
            vec![
                ("/apollo".to_string(), b"binary".to_vec()),
                ("/short".to_string(), b"cut".to_vec()),
            ],
            Some("/short".to_string()),
        );

        let full = get(&url, "/apollo");
        assert!(full.starts_with("HTTP/1.1 200"), "{full}");
        assert!(full.contains("Content-Length: 6\r\n"), "{full}");
        assert!(full.ends_with("\r\n\r\nbinary"), "{full}");
        let cut = get(&url, "/short");
        assert!(cut.contains("Content-Length: 103\r\n"), "{cut}");
        assert!(cut.ends_with("\r\n\r\ncut"), "{cut}");
        let missing = get(&url, "/missing");
        assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
        assert_eq!(
            *log.lock().unwrap(),
            ["/apollo", "/short", "/missing"].map(String::from)
        );

        drop(log);
        let address = url.strip_prefix("http://").unwrap().to_string();
        let deadline = Instant::now() + Duration::from_secs(2);
        while std::net::TcpStream::connect(&address).is_ok() {
            assert!(Instant::now() < deadline, "server still up after drop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
