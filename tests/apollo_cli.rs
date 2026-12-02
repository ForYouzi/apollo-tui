#![cfg(feature = "apollo")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh temp root so neither bin can see the user's live herdr config or state.
fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("apollo-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create temp root");
    root
}

fn run(bin: &str, root: &Path, args: &[&str]) -> Output {
    let output = run_with(bin, root, args, |_| {});
    assert!(output.status.success(), "{bin} {args:?}: {output:?}");
    output
}

/// Runs `bin` in an isolated temp HOME/XDG root; `configure` adds more env.
fn run_with(bin: &str, root: &Path, args: &[&str], configure: impl FnOnce(&mut Command)) -> Output {
    let mut command = Command::new(bin);
    command
        .args(args)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env_remove("HERDR_CONFIG_PATH")
        .env_remove("HERDR_ENV")
        .env_remove("HERDR_SESSION")
        .env_remove("HERDR_SOCKET_PATH")
        .env_remove("HERDR_CLIENT_SOCKET_PATH")
        .env_remove("HERDR_REMOTE_BINARY");
    configure(&mut command);
    command.output().expect("run cli")
}

/// A PATH holding only an empty temp dir: no herdr, no curl.
fn empty_path(root: &Path) -> PathBuf {
    let dir = root.join("empty-bin");
    std::fs::create_dir_all(&dir).expect("create empty bin dir");
    dir
}

const NO_HERDR: &str =
    "apollo is a herdr client; install herdr (https://herdr.dev) to start a server";

/// Autostart (here through the remote bridge, which needs no terminal) runs
/// `herdr server` from PATH; with no herdr there, apollo fails and never
/// starts itself as the server.
#[test]
fn apollo_autostart_without_herdr_on_path_fails() {
    let root = temp_root("no-herdr");
    let path = empty_path(&root);
    let output = run_with(
        env!("CARGO_BIN_EXE_apollo"),
        &root,
        &["remote-client-bridge"],
        |command| {
            command.env("PATH", &path);
        },
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr.contains(NO_HERDR), "{stderr}");
    assert!(
        !root.join("config/herdr/herdr-client.sock").exists()
            && !root.join("config/herdr-dev/herdr-client.sock").exists(),
        "apollo must not start a server"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn apollo_version_names_herdr_base_and_commit() {
    let root = temp_root("version");
    let output = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--version"]);
    let stdout = String::from_utf8(output.stdout).expect("utf-8 version");
    let pattern =
        regex::Regex::new(r"^apollo 0\.1\.0 \(herdr 0\.9\.5 [0-9a-f]{7,12}\)\n$").unwrap();
    assert!(pattern.is_match(&stdout), "{stdout:?}");
    let _ = std::fs::remove_dir_all(root);
}

/// Help stays herdr (R14): the text never prints argv[0], so apollo's help is
/// herdr's help byte for byte. Running both bins also proves they build together.
#[test]
fn apollo_help_matches_herdr_help() {
    let root = temp_root("help");
    let herdr = run(env!("CARGO_BIN_EXE_herdr"), &root, &["--help"]);
    let apollo = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--help"]);
    assert!(!herdr.stdout.is_empty());
    assert_eq!(
        String::from_utf8(apollo.stdout).expect("utf-8 help"),
        String::from_utf8(herdr.stdout).expect("utf-8 help")
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Cargo features apply to the whole package, so the herdr bin built next to
/// apollo (`--features apollo --bins`) must still print the stock version.
#[test]
fn herdr_bin_in_the_apollo_build_stays_stock() {
    let root = temp_root("herdr-version");
    let output = run(env!("CARGO_BIN_EXE_herdr"), &root, &["--version"]);
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8 version"),
        format!("herdr {}\n", env!("CARGO_PKG_VERSION"))
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Like [`run_with`], but kills `bin` after 10s so a command that wrongly
/// starts a foreground server fails the test instead of hanging it.
fn run_bounded(
    bin: &str,
    root: &Path,
    args: &[&str],
    configure: impl FnOnce(&mut Command),
) -> Output {
    let mut command = Command::new(bin);
    command
        .args(args)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env_remove("HERDR_CONFIG_PATH")
        .env_remove("HERDR_ENV")
        .env_remove("HERDR_SESSION")
        .env_remove("HERDR_SOCKET_PATH")
        .env_remove("HERDR_CLIENT_SOCKET_PATH")
        .env_remove("HERDR_REMOTE_BINARY")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    configure(&mut command);
    let mut child = command.spawn().expect("spawn cli");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while child.try_wait().expect("poll cli").is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.wait_with_output().expect("collect cli output")
}

#[test]
fn apollo_refuses_to_run_a_server() {
    for (args, shown) in [
        (&["server"][..], "herdr server"),
        (&["server", "live-handoff"][..], "herdr server live-handoff"),
        (
            &["server", "--handoff-import", "sock", "token"][..],
            "herdr server --handoff-import",
        ),
    ] {
        let root = temp_root("refuse-server");
        let path = empty_path(&root);
        let output = run_bounded(env!("CARGO_BIN_EXE_apollo"), &root, args, |command| {
            command.env("PATH", &path);
        });
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!("apollo is a herdr client; run `{shown}` instead\n"),
            "{args:?}"
        );
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        let _ = std::fs::remove_dir_all(root);
    }
}

fn sha256_of(path: &Path) -> String {
    use sha2::Digest;
    format!(
        "{:x}",
        sha2::Sha256::digest(std::fs::read(path).expect("read file"))
    )
}

/// Every file under `dir`, so a test can prove a command wrote nothing.
fn tree(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("read dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                pending.push(path.clone());
            }
            files.push(path);
        }
    }
    files.sort();
    files
}

/// `update` and `channel set` only point at GitHub Releases: exit 0, no
/// config change, no new files and no curl call.
#[test]
fn apollo_update_and_channel_set_only_print_a_notice() {
    for args in [
        &["update"][..],
        &["update", "--handoff"][..],
        &["channel", "set", "preview"][..],
    ] {
        let root = temp_root("update-notice");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let curl_log = root.join("curl.log");
        let curl = bin.join("curl");
        std::fs::write(
            &curl,
            format!(
                "#!/bin/sh\necho \"$@\" >> '{}'\nexit 1\n",
                curl_log.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for dir in ["herdr", "herdr-dev"] {
            let config = root.join("config").join(dir);
            std::fs::create_dir_all(&config).unwrap();
            std::fs::write(
                config.join("config.toml"),
                "onboarding = false\n[update]\nchannel = \"stable\"\n",
            )
            .unwrap();
        }
        let config = root.join("config/herdr-dev/config.toml");
        let before_sha = sha256_of(&config);
        let before_tree = tree(&root);

        let output = run_bounded(env!("CARGO_BIN_EXE_apollo"), &root, args, |command| {
            command.env("PATH", &bin);
        });

        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "apollo updates come from GitHub Releases\n",
            "{args:?}"
        );
        assert_eq!(sha256_of(&config), before_sha, "{args:?} changed config");
        assert_eq!(tree(&root), before_tree, "{args:?} wrote files");
        assert!(!curl_log.exists(), "{args:?} called curl");
        let _ = std::fs::remove_dir_all(root);
    }
}

/// Server client commands and integrations pass through: apollo matches the
/// stock herdr bin from the same target byte for byte.
#[test]
fn apollo_client_commands_match_herdr() {
    for args in [
        &["server", "stop"][..],
        &["integration", "list"][..],
        &["integration", "status"][..],
        &["server", "live-handoff", "--help"][..],
        &["server", "live-handoff", "-h"][..],
        &["server", "live-handoff", "help"][..],
        &["server", "--help"][..],
    ] {
        let root = temp_root("match-herdr");
        let path = empty_path(&root);
        let herdr = run_bounded(env!("CARGO_BIN_EXE_herdr"), &root, args, |command| {
            command.env("PATH", &path);
        });
        let apollo = run_bounded(env!("CARGO_BIN_EXE_apollo"), &root, args, |command| {
            command.env("PATH", &path);
        });
        // The herdr bin is stock even in this build (IS_APOLLO is per bin), so
        // pin stock herdr itself, not only apollo == herdr.
        for apollo_only in ["apollo is a herdr client", "apollo updates come from"] {
            assert!(
                !String::from_utf8_lossy(&herdr.stderr).contains(apollo_only)
                    && !String::from_utf8_lossy(&herdr.stdout).contains(apollo_only),
                "{herdr:?}"
            );
        }
        match args {
            ["server", "stop"] => {
                assert_eq!(herdr.status.code(), Some(1), "{herdr:?}");
                assert!(
                    String::from_utf8_lossy(&herdr.stderr)
                        .starts_with("server is not running or cannot be reached at "),
                    "{herdr:?}"
                );
            }
            ["integration", "list"] => {
                assert_eq!(herdr.status.code(), Some(2), "{herdr:?}");
                assert!(
                    String::from_utf8_lossy(&herdr.stderr)
                        .starts_with("herdr integration commands:\n"),
                    "{herdr:?}"
                );
            }
            _ => {}
        }
        assert_eq!(apollo.status.code(), herdr.status.code(), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&apollo.stderr),
            String::from_utf8_lossy(&herdr.stderr),
            "{args:?}"
        );
        assert_eq!(
            String::from_utf8_lossy(&apollo.stdout),
            String::from_utf8_lossy(&herdr.stdout),
            "{args:?}"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}

#[cfg(unix)]
fn config_dir_name() -> &'static str {
    if cfg!(debug_assertions) {
        "herdr-dev"
    } else {
        "herdr"
    }
}

/// apollo spawns the PATH herdr with the sockets apollo waits on, so a
/// release herdr and a debug apollo agree; a herdr that never listens is
/// stopped when the wait times out.
#[cfg(unix)]
#[test]
fn apollo_autostart_pins_sockets_and_stops_a_herdr_that_never_listens() {
    autostart_pins_sockets("pin-sockets", None);
}

/// A lone HERDR_CLIENT_SOCKET_PATH: the child still gets both sockets, the
/// exact paths apollo resolved, so its API socket cannot fall into another
/// build's config dir.
#[cfg(unix)]
#[test]
fn apollo_autostart_pins_both_sockets_with_only_a_client_override() {
    autostart_pins_sockets("pin-client-only", Some("run/client-override.sock"));
}

#[cfg(unix)]
fn autostart_pins_sockets(name: &str, client_override: Option<&str>) {
    let root = temp_root(name);
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let env_log = root.join("server.env");
    let pid_file = root.join("server.pid");
    // macOS hides the environment of Apple platform binaries; the server
    // ends as a copy of sleep, an ordinary binary like a real herdr.
    let sleeper = root.join("sleeper");
    std::fs::copy("/bin/sleep", &sleeper).unwrap();
    let herdr = bin.join("herdr");
    std::fs::write(
        &herdr,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'herdr 0.9.5'; exit 0; fi\necho $$ > '{pid}'\n/usr/bin/env > '{env}.tmp' && /bin/mv '{env}.tmp' '{env}'\nexec '{sleeper}' 60\n",
            pid = pid_file.display(),
            env = env_log.display(),
            sleeper = sleeper.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&herdr, std::fs::Permissions::from_mode(0o755)).unwrap();

    let client_override = client_override.map(|relative| root.join(relative));
    let output = run_bounded(
        env!("CARGO_BIN_EXE_apollo"),
        &root,
        &["remote-client-bridge"],
        |command| {
            command.env("PATH", &bin);
            if let Some(path) = &client_override {
                command.env("HERDR_CLIENT_SOCKET_PATH", path);
            }
        },
    );

    let server_pid = std::fs::read_to_string(&pid_file)
        .ok()
        .and_then(|pid| pid.trim().parse::<libc::pid_t>().ok());
    let alive = |pid: libc::pid_t| unsafe { libc::kill(pid, 0) } == 0;
    let stopped = server_pid.map(|pid| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while alive(pid) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        !alive(pid)
    });
    if let Some(pid) = server_pid {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    remove_launchd_jobs_under(&root);
    let env = std::fs::read_to_string(&env_log).unwrap_or_default();
    let socket_dir = root.join("config").join(config_dir_name());
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("server did not become ready"),
        "{output:?}"
    );
    assert!(
        env.lines().any(|line| line
            == format!(
                "HERDR_SOCKET_PATH={}",
                socket_dir.join("herdr.sock").display()
            )),
        "{env}"
    );
    let client_socket = client_override.unwrap_or_else(|| socket_dir.join("herdr-client.sock"));
    assert!(
        env.lines()
            .any(|line| line == format!("HERDR_CLIENT_SOCKET_PATH={}", client_socket.display())),
        "{env}"
    );
    assert_eq!(stopped, Some(true), "the spawned herdr must be stopped");
}

/// macOS starts the daemon as a launchd job; drop the jobs whose program
/// lives under this test's root so no finished job outlives the test.
#[cfg(unix)]
fn remove_launchd_jobs_under(root: &Path) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let Ok(list) = Command::new("/bin/launchctl").arg("list").output() else {
        return;
    };
    for label in String::from_utf8_lossy(&list.stdout)
        .lines()
        .filter_map(|line| line.split('\t').nth(2))
        .filter(|label| label.starts_with("dev.herdr.server."))
    {
        let target = format!("{domain}/{label}");
        let Ok(info) = Command::new("/bin/launchctl")
            .args(["print", &target])
            .output()
        else {
            continue;
        };
        let program = format!("program = {}", root.display());
        if String::from_utf8_lossy(&info.stdout)
            .lines()
            .any(|line| line.trim_start().starts_with(&program))
        {
            let _ = Command::new("/bin/launchctl")
                .args(["bootout", &target])
                .output();
        }
    }
}

/// With a saved SSH machine and no herdr on PATH, apollo still says why it
/// cannot start a local server, and exits 1, instead of hiding it.
#[cfg(unix)]
#[test]
fn apollo_with_saved_machines_and_no_herdr_exits_with_no_herdr() {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use std::io::Read;
    use std::sync::{Arc, Mutex};

    let root = temp_root("federation-no-herdr");
    let path = empty_path(&root);
    let catalog = root
        .join("state")
        .join(config_dir_name())
        .join("client/endpoints.json");
    std::fs::create_dir_all(catalog.parent().unwrap()).unwrap();
    std::fs::write(
        &catalog,
        r#"{"version":1,"ssh":[{"id":"0123456789abcdef0123456789abcdef","label":"box","target":"box.invalid","session":"default","enabled":true}]}"#,
    )
    .unwrap();

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_apollo"));
    command.env("HOME", &root);
    command.env("XDG_CONFIG_HOME", root.join("config"));
    command.env("XDG_STATE_HOME", root.join("state"));
    command.env("XDG_DATA_HOME", root.join("data"));
    command.env("XDG_RUNTIME_DIR", root.join("run"));
    command.env("PATH", &path);
    command.env("TERM", "xterm-256color");
    for key in [
        "HERDR_CONFIG_PATH",
        "HERDR_ENV",
        "HERDR_SESSION",
        "HERDR_SOCKET_PATH",
        "HERDR_CLIENT_SOCKET_PATH",
        "HERDR_REMOTE_BINARY",
        "HERDR_STARTUP_CWD",
    ] {
        command.env_remove(key);
    }
    let mut child = pair.slave.spawn_command(command).unwrap();
    drop(pair.slave);
    let output = Arc::new(Mutex::new(Vec::new()));
    let mut reader = pair.master.try_clone_reader().unwrap();
    let sink = Arc::clone(&output);
    std::thread::spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(len) = reader.read(&mut buffer) {
            if len == 0 {
                break;
            }
            sink.lock().unwrap().extend_from_slice(&buffer[..len]);
        }
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    std::thread::sleep(std::time::Duration::from_millis(200));
    let text = String::from_utf8_lossy(&output.lock().unwrap()).to_string();
    drop(pair.master);
    let _ = std::fs::remove_dir_all(&root);

    let status = status.expect("apollo must exit instead of opening the client");
    assert_eq!(status.exit_code(), 1, "{text}");
    assert!(text.contains(NO_HERDR), "{text}");
}

/// A HERDR_REMOTE_BINARY that is a copy of apollo, even one that cannot run
/// (mode 0644), is refused before any SSH command: nothing is uploaded.
#[cfg(unix)]
#[test]
fn apollo_refuses_an_apollo_copy_as_remote_binary_before_ssh() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp_root("override-copy");
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ssh_log = root.join("ssh.log");
    let ssh = bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\n/bin/cat > /dev/null\nexit 255\n",
            ssh_log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let copy = root.join("apollo-copy");
    std::fs::copy(env!("CARGO_BIN_EXE_apollo"), &copy).unwrap();
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o644)).unwrap();

    let output = run_bounded(
        env!("CARGO_BIN_EXE_apollo"),
        &root,
        &["--remote", "fake-host"],
        |command| {
            command.env("PATH", &bin).env("HERDR_REMOTE_BINARY", &copy);
        },
    );
    let ssh_calls = std::fs::read_to_string(&ssh_log).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("HERDR_REMOTE_BINARY points at apollo; set it to a herdr binary"),
        "{output:?}"
    );
    assert!(ssh_calls.is_empty(), "ssh was called: {ssh_calls}");
}
