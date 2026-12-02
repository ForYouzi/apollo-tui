//! Shared SSH test fixture: a fake `ssh`, a mock remote `apollo` and a mock
//! HTTP server. Std only, so `tests/support` includes this file as well.
#![allow(dead_code)]

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// What the mock remote `apollo` does after it records its argv.
pub enum Mock {
    /// Prints the output of the first entry whose key is a substring of the
    /// argv; exits 1 when none matches.
    Script(Vec<(&'static str, &'static str)>),
    /// Records its pid and argv, then `exec`s the given binary.
    Wrap(PathBuf),
    /// Copies stdin to stdout, like a bridge.
    EchoStdin,
    /// Fails (exit 1, no output) on its first run; prints the text after.
    FailOnce(&'static str),
}

fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn path_quote(path: &Path) -> String {
    sh_quote(path.to_str().expect("fixture paths are UTF-8"))
}

// shortcut: a script written here and run at once can hit ETXTBSY on Linux if
// another test thread forks while the write fd is open. Callers that see it
// may retry the spawn; no fixture test has hit it.
fn write_executable(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().expect("script has a parent")).unwrap();
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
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
[ -n "$control_op" ] && exit 0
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
export HOME="$remote_home"
export XDG_CONFIG_HOME="$remote_home/.config"
export XDG_STATE_HOME="$remote_home/.local/state"
export TMPDIR="$remote_home/tmp"
export PATH="$remote_home/bin:$PATH"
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

/// Writes `root/bin/ssh`. It logs the transport args (options and host) to
/// `root/ssh-transport` and the remote command to `root/ssh-calls`, then runs
/// the command with `/bin/sh -c` as if `remote_home` were the remote HOME.
/// `-G` prints the `-S` path as `controlpath`. With `ControlMaster=auto` and
/// no socket at the `-S` path, it logs the path to `root/master-requests` and
/// waits up to 5 s for a socket there; with `ProxyCommand=false` it fails
/// (255) unless that socket exists.
pub fn fake_ssh(root: &Path, remote_home: &Path) -> PathBuf {
    let ssh = root.join("bin/ssh");
    write_executable(
        &ssh,
        &format!(
            "#!/bin/sh\nroot={}\nremote_home={}\n{FAKE_SSH}",
            path_quote(root),
            path_quote(remote_home)
        ),
    );
    write_executable(&remote_home.join("bin/uname"), UNAME_SHIM);
    fs::create_dir_all(remote_home.join("tmp")).unwrap();
    ssh
}

/// Installs a mock `home/.local/bin/apollo`. Each run appends `<pid> <argv>`
/// to `root/apollo-argv`, then acts as `mock` says.
pub fn mock_apollo(home: &Path, root: &Path, mock: Mock) -> PathBuf {
    let apollo = home.join(".local/bin/apollo");
    let mut script = format!(
        "#!/bin/sh\nprintf '%s %s\\n' \"$$\" \"$*\" >> {}\n",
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
        Mock::FailOnce(output) => script.push_str(&format!(
            "state={}\nif [ ! -e \"$state\" ]; then : > \"$state\"; exit 1; fi\nprintf '%s' {}\n",
            path_quote(&root.join("apollo-failed-once")),
            sh_quote(output)
        )),
    }
    write_executable(&apollo, &script);
    apollo
}

/// A Linux platform this host cannot run natively, for cross-install tests.
pub fn foreign_uname() -> (&'static str, &'static str) {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        ("Linux", "aarch64")
    } else {
        ("Linux", "x86_64")
    }
}

/// Serves `files` (path, body) on a loopback port and logs each request path.
/// The `truncate` path claims 100 more bytes than it sends, then closes. The
/// server stops once every clone of the returned log is dropped.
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
                let _ = respond(stream, &files, truncate.as_deref(), &log);
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return,
        }
    }
}

fn respond(
    mut stream: TcpStream,
    files: &[(String, Vec<u8>)],
    truncate: Option<&str>,
    log: &Weak<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut request = Vec::new();
    let mut buf = [0; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut buf)?;
        if read == 0 {
            break;
        }
        request.extend_from_slice(&buf[..read]);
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
        return stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    };
    let length = if truncate == Some(path.as_str()) {
        body.len() + 100
    } else {
        body.len()
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
    )?;
    stream.write_all(body)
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
        let argv = read(&scratch.0.join("apollo-argv"));
        let (pid, args) = argv.trim_end().split_once(' ').unwrap();
        pid.parse::<u32>().expect("recorded pid");
        assert_eq!(args, "--session default status client --json");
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
        assert!(printed.ends_with(" server --json\n"), "{printed}");
        assert_eq!(read(&scratch.0.join("apollo-argv")), printed);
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
        let argv = read(&scratch.0.join("apollo-argv"));
        assert!(argv.ends_with(" remote-client-bridge\n"), "{argv}");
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
        assert_eq!(read(&scratch.0.join("apollo-argv")).lines().count(), 3);
    }

    #[test]
    fn foreign_uname_is_linux_on_another_arch() {
        let (os, arch) = foreign_uname();
        assert_eq!(os, "Linux");
        assert!(["x86_64", "aarch64"].contains(&arch));
        assert!(!(cfg!(target_os = "linux") && arch == std::env::consts::ARCH));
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
