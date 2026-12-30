#![cfg(feature = "apollo")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[cfg(unix)]
#[path = "support/apollo_temp.rs"]
mod apollo_temp;
#[cfg(unix)]
use apollo_temp::temp_root;

#[cfg(not(unix))]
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

/// `bin` in an isolated temp HOME/XDG root, with no inherited apollo env.
fn command(bin: &str, root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(bin);
    command
        .args(args)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env_remove("APOLLO_CONFIG_PATH")
        .env_remove("APOLLO_ENV")
        .env_remove("APOLLO_SESSION")
        .env_remove("APOLLO_SOCKET_PATH")
        .env_remove("APOLLO_CLIENT_SOCKET_PATH")
        .env_remove("APOLLO_REMOTE_BINARY")
        // Looks like an SSH login, so a daemon autostart spawns directly and
        // never submits a job to (or prunes jobs in) the user's launchd domain.
        .env("SSH_CONNECTION", "127.0.0.1 1 127.0.0.1 2");
    command
}

/// Runs `bin` in an isolated temp HOME/XDG root; `configure` adds more env.
fn run_with(bin: &str, root: &Path, args: &[&str], configure: impl FnOnce(&mut Command)) -> Output {
    let mut command = command(bin, root, args);
    configure(&mut command);
    command.output().expect("run cli")
}

/// `apollo config check` against `config` written under the temp root.
fn config_check(root: &Path, config: &str) -> (Option<i32>, String) {
    config_check_with(env!("CARGO_BIN_EXE_apollo"), root, config)
}

/// `<bin> config check` against `config` written under the temp root.
fn config_check_with(bin: &str, root: &Path, config: &str) -> (Option<i32>, String) {
    let path = root.join("check.toml");
    std::fs::write(&path, config).expect("write config");
    let output = command(bin, root, &["config", "check"])
        .env("APOLLO_CONFIG_PATH", &path)
        .output()
        .expect("run config check");
    (
        output.status.code(),
        String::from_utf8(output.stdout).expect("utf-8 check output"),
    )
}

#[test]
fn default_config_prints_the_40_column_sidebar_and_valid_resize_bound() {
    let root = temp_root("default-sidebar-width");
    let output = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--default-config"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("# sidebar_width = 40"), "{text}");
    assert!(text.contains("# sidebar_max_width = 64"), "{text}");
    std::fs::remove_dir_all(root).unwrap();
}

/// A PATH holding only an empty temp dir: no apollo, no curl.
fn empty_path(root: &Path) -> PathBuf {
    let dir = root.join("empty-bin");
    std::fs::create_dir_all(&dir).expect("create empty bin dir");
    dir
}

#[cfg(not(windows))]
const INSTALL: &str =
    "curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh";
#[cfg(windows)]
const INSTALL: &str = "powershell -ExecutionPolicy Bypass -c \"irm https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.ps1 | iex\"";
const NO_SERVER: &str = "apollo-server was not found next to apollo; reinstall Apollo with: ";

/// Autostart (here through the remote bridge, which needs no terminal) runs
/// the sibling `apollo-server`; with no sibling there, apollo fails and never
/// starts itself as the server.
#[test]
fn apollo_autostart_without_apollo_on_path_fails() {
    let root = temp_root("no-apollo");
    let path = empty_path(&root);
    let client = root.join(format!("apollo{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_apollo"), &client).expect("copy apollo client");
    let output = run_with(
        client.to_str().unwrap(),
        &root,
        &["remote-client-bridge"],
        |command| {
            command.env("PATH", &path);
        },
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stderr.contains(&format!("{NO_SERVER}{INSTALL}")),
        "{stderr}"
    );
    assert!(
        !root.join("config/apollo/apollo-client.sock").exists()
            && !root.join("config/apollo-dev/apollo-client.sock").exists(),
        "apollo must not start a server"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn about_does_not_take_an_apollo_pane_for_kitty() {
    let root = temp_root("about-pane");
    for (pane, term, terminal) in [
        (None, "xterm-256color", serde_json::json!("kitty")),
        (Some("1"), "xterm-256color", serde_json::Value::Null),
        // A real kitty that was started in a pane.
        (Some("1"), "xterm-kitty", serde_json::json!("kitty")),
    ] {
        let mut about = command(env!("CARGO_BIN_EXE_apollo"), &root, &["about", "--json"]);
        about
            .env("APOLLO_SOCKET_PATH", root.join("absent.sock"))
            .env_remove("TMUX")
            .env_remove("WT_SESSION")
            .env_remove("APOLLO_ENV")
            .env("TERM_PROGRAM", "kitty")
            .env("TERM", term);
        if let Some(pane) = pane {
            about.env("APOLLO_ENV", pane);
        }
        let out = about.output().unwrap();
        let data: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(data["terminal"], terminal, "{pane:?} {term}");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn about_is_useful_offline_without_exposing_local_data() {
    let root = temp_root("about");
    let bin = env!("CARGO_BIN_EXE_apollo");
    let path = root.join("private-canary.toml");
    let socket = root.join("absent.sock");
    std::fs::write(&path, "private-canary = [").unwrap();
    for args in [&["about"][..], &["about", "--json"]] {
        let out = command(bin, &root, args)
            .env("APOLLO_CONFIG_PATH", &path)
            .env("APOLLO_SOCKET_PATH", &socket)
            .env_remove("TMUX")
            .env_remove("WT_SESSION")
            .env("TERM", "dumb")
            .env("TERM_PROGRAM", "private-canary")
            .env("SHELL", "/private-canary/secret")
            .env("COLORTERM", "private-canary")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains("private-canary") && !text.contains(&*root.to_string_lossy()));
        assert!(out.stderr.is_empty());
        if args.len() == 1 {
            for field in [
                "About Apollo",
                "System",
                "Runtime",
                "Offline",
                "Warning",
                "Unavailable",
            ] {
                assert!(text.contains(field), "{text}");
            }
        } else {
            let data: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(data["version"], env!("CARGO_PKG_VERSION"));
            assert_eq!(data["os"], std::env::consts::OS);
            assert_eq!(data["architecture"], std::env::consts::ARCH);
            assert_eq!(data["config"], "Warning");
            assert_eq!(data["connection"], "Offline");
            for field in [
                "server_version",
                "protocol_compatible",
                "version_mismatch",
                "workspaces",
                "tabs",
                "panes",
                "active_agents",
                "background_agents",
                "shell",
                "terminal",
                "columns",
                "rows",
            ] {
                assert_eq!(
                    data.get(field),
                    Some(&serde_json::Value::Null),
                    "{field}: {text}"
                );
            }
        }
        assert!(!socket.exists());
    }
    assert!(
        String::from_utf8(run(bin, &root, &["about", "--help"]).stdout)
            .unwrap()
            .contains("--json")
    );
    assert_eq!(
        command(bin, &root, &["about", "--bad"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn apollo_version_names_apollo_base_and_commit() {
    let root = temp_root("version");
    let output = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--version"]);
    let stdout = String::from_utf8(output.stdout).expect("utf-8 version");
    let pattern = regex::Regex::new(&format!(
        r"^apollo {} \(([0-9a-f]{{7,12}}|unknown)\)\n$",
        regex::escape(env!("CARGO_PKG_VERSION"))
    ))
    .unwrap();
    assert!(pattern.is_match(&stdout), "{stdout:?}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn companion_reports_the_server_role_and_matching_build() {
    let root = temp_root("companion-version");
    let client = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--version"]);
    let server = run(env!("CARGO_BIN_EXE_apollo-server"), &root, &["--version"]);
    assert_eq!(
        String::from_utf8(server.stdout).unwrap(),
        String::from_utf8(client.stdout)
            .unwrap()
            .replacen("apollo ", "apollo-server ", 1)
    );
    let prefix = regex::bytes::Regex::new(r"\x00APOLLO_IDENTITY=").unwrap();
    for (binary, branded) in [
        (env!("CARGO_BIN_EXE_apollo"), true),
        (env!("CARGO_BIN_EXE_apollo-server"), true),
    ] {
        let bytes = std::fs::read(binary).unwrap();
        let mut records = prefix.find_iter(&bytes);
        if branded {
            let start = records.next().expect("missing branded identity").end();
            let end = bytes[start..]
                .iter()
                .position(|byte| *byte == 0)
                .expect("unterminated identity");
            let version = run(binary, &root, &["--version"]).stdout;
            assert_eq!(
                &bytes[start..start + end],
                version.strip_suffix(b"\n").unwrap()
            );
        }
        assert!(
            records.next().is_none(),
            "unexpected extra identity in {binary}"
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn companion_cli_is_server_only() {
    let root = temp_root("server-only");
    let path = empty_path(&root);
    let server = root.join(format!("apollo-server{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_apollo-server"), &server).unwrap();
    let original_binary = sha256_of(&server);
    let config = root.join("config.toml");
    let original = "[update]\nchannel = \"stable\"\n";
    std::fs::write(&config, original).unwrap();
    let before = tree(&root);
    for args in [
        &[][..],
        &["client"],
        &["--remote", "invalid"],
        &["machine", "list"],
        &["update", "--handoff"],
        &["channel", "set", "preview"],
        &["server", "live-handoff"],
        &[
            "--session",
            "local",
            "server",
            "--handoff-import",
            "sock",
            "token",
        ],
    ] {
        let output = run_bounded(server.to_str().unwrap(), &root, args, |cmd| {
            cmd.env("APOLLO_CONFIG_PATH", &config).env("PATH", &path);
        });
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("apollo-server [--session NAME] server"),
            "{output:?}"
        );
        assert_eq!(tree(&root), before);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), original);
    }
    assert_eq!(sha256_of(&server), original_binary);
    let missing = run_with(server.to_str().unwrap(), &root, &["--session"], |_| {});
    assert_eq!(missing.status.code(), Some(2));
    let error = String::from_utf8_lossy(&missing.stderr);
    assert!(
        error.contains("missing value for --session")
            && error.contains("usage: apollo-server [--session NAME] server")
            && !error.contains("apollo --help"),
        "{error}"
    );
    let help = run(server.to_str().unwrap(), &root, &["--help"]);
    assert!(String::from_utf8_lossy(&help.stdout).contains("apollo-server [--session NAME] server"));
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn companion_session_value_cannot_be_reparsed_as_an_import_flag() {
    let root = temp_root("flag");
    let session = "--handoff-import";
    let dir = root
        .join("config")
        .join(config_dir_name())
        .join("sessions")
        .join(session);
    std::fs::create_dir_all(&dir).unwrap();
    // Occupy only this fixture's API socket. Starting even a session named
    // like a flag must take the normal (busy socket) startup path, not import.
    let _listener = std::os::unix::net::UnixListener::bind(dir.join("apollo.sock")).unwrap();
    let output = run_bounded(
        env!("CARGO_BIN_EXE_apollo-server"),
        &root,
        &["--session", session, "server"],
        |_| {},
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("already running"),
        "{output:?}"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn apollo_help_matches_apollo_help() {
    let root = temp_root("help");
    let apollo = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--help"]);
    let stdout = String::from_utf8(apollo.stdout).expect("utf-8 help");
    assert!(!stdout.is_empty());
    assert!(stdout.contains("apollo"), "{stdout}");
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
    let mut command = command(bin, root, args);
    command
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
    for (args, expected) in [
        (
            &["server"][..],
            "apollo starts apollo-server for you; run `apollo-server server` to start one by hand\n",
        ),
        (
            &["server", "live-handoff"][..],
            "apollo does not hand off a server; run `apollo-server server` after stopping the old one\n",
        ),
        (
            &["server", "--handoff-import", "sock", "token"][..],
            "apollo does not import a server; only apollo-server does\n",
        ),
    ] {
        let root = temp_root("refuse-server");
        let path = empty_path(&root);
        let output = run_bounded(env!("CARGO_BIN_EXE_apollo"), &root, args, |command| {
            command.env("PATH", &path);
        });
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), expected, "{args:?}");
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
        for dir in ["apollo", "apollo-dev"] {
            let config = root.join("config").join(dir);
            std::fs::create_dir_all(&config).unwrap();
            std::fs::write(
                config.join("config.toml"),
                "onboarding = false\n[update]\nchannel = \"stable\"\n",
            )
            .unwrap();
        }
        let config = root.join("config/apollo-dev/config.toml");
        let before_sha = sha256_of(&config);
        let before_tree = tree(&root);

        let output = run_bounded(env!("CARGO_BIN_EXE_apollo"), &root, args, |command| {
            command.env("PATH", &bin);
        });

        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("{INSTALL}\n"),
            "{args:?}"
        );
        assert_eq!(sha256_of(&config), before_sha, "{args:?} changed config");
        assert_eq!(tree(&root), before_tree, "{args:?} wrote files");
        assert!(!curl_log.exists(), "{args:?} called curl");
        let _ = std::fs::remove_dir_all(root);
    }
}

/// Server client commands and integrations pass through without triggering
/// server-refusal or update-notice traps.
#[test]
fn apollo_client_commands_match_apollo() {
    for args in [
        &["server", "stop"][..],
        &["integration", "list"][..],
        &["integration", "status"][..],
        &["server", "live-handoff", "--help"][..],
        &["server", "live-handoff", "-h"][..],
        &["server", "live-handoff", "help"][..],
        &["server", "--help"][..],
    ] {
        let root = temp_root("match-apollo");
        let path = empty_path(&root);
        let apollo = run_bounded(env!("CARGO_BIN_EXE_apollo"), &root, args, |command| {
            command.env("PATH", &path);
        });
        for apollo_only in [
            "apollo starts apollo-server",
            "apollo does not hand off",
            "curl -fsSL",
        ] {
            assert!(
                !String::from_utf8_lossy(&apollo.stderr).contains(apollo_only)
                    && !String::from_utf8_lossy(&apollo.stdout).contains(apollo_only),
                "{apollo:?}"
            );
        }
        match args {
            ["server", "stop"] => {
                assert_eq!(apollo.status.code(), Some(1), "{apollo:?}");
                assert!(
                    String::from_utf8_lossy(&apollo.stderr)
                        .starts_with("server is not running or cannot be reached at "),
                    "{apollo:?}"
                );
            }
            ["integration", "list"] => {
                assert_eq!(apollo.status.code(), Some(2), "{apollo:?}");
                assert!(
                    String::from_utf8_lossy(&apollo.stderr)
                        .starts_with("apollo integration commands:\n"),
                    "{apollo:?}"
                );
            }
            _ => {}
        }
        let _ = std::fs::remove_dir_all(root);
    }
}

#[cfg(unix)]
fn config_dir_name() -> &'static str {
    if cfg!(debug_assertions) {
        "apollo-dev"
    } else {
        "apollo"
    }
}

/// With a saved SSH machine and no companion beside apollo, apollo still says
/// why it cannot start a local server, and exits 1, instead of hiding it.
#[cfg(unix)]
#[test]
fn apollo_with_saved_machines_and_no_apollo_exits_with_no_apollo() {
    saved_machine_resolver_refusal(false);
}

#[cfg(unix)]
#[test]
fn invalid_companion_is_not_hidden_by_saved_machines_or_path() {
    saved_machine_resolver_refusal(true);
}

#[cfg(unix)]
fn saved_machine_resolver_refusal(invalid_sibling: bool) {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    let root = temp_root(if invalid_sibling {
        "bad-companion"
    } else {
        "federation-no-apollo"
    });
    let client = root.join("apollo");
    std::fs::copy(env!("CARGO_BIN_EXE_apollo"), &client).unwrap();
    let path = empty_path(&root);
    let touched = root.join("ran");
    if invalid_sibling {
        for file in [root.join("apollo-server"), path.join("apollo")] {
            std::fs::write(
                &file,
                format!("#!/bin/sh\necho ran >> '{}'\n", touched.display()),
            )
            .unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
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
    let mut command = CommandBuilder::new(&client);
    command.env("HOME", &root);
    command.env("XDG_CONFIG_HOME", root.join("config"));
    command.env("XDG_STATE_HOME", root.join("state"));
    command.env("XDG_DATA_HOME", root.join("data"));
    command.env("XDG_RUNTIME_DIR", root.join("run"));
    command.env("PATH", &path);
    command.env("TERM", "xterm-256color");
    for key in [
        "APOLLO_CONFIG_PATH",
        "APOLLO_ENV",
        "APOLLO_SESSION",
        "APOLLO_SOCKET_PATH",
        "APOLLO_CLIENT_SOCKET_PATH",
        "APOLLO_REMOTE_BINARY",
        "APOLLO_STARTUP_CWD",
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
    let ran = touched.exists();
    let _ = std::fs::remove_dir_all(&root);

    let status = status.expect("apollo must exit instead of opening the client");
    assert_eq!(status.exit_code(), 1, "{text}");
    if invalid_sibling {
        assert!(
            text.contains("apollo: invalid apollo-server companion at ")
                && text.contains("/apollo-server:"),
            "{text}"
        );
        assert!(
            text.contains("native executable")
                && text.contains("same release")
                && text.contains("one-line installer"),
            "{text}"
        );
    } else {
        assert!(text.contains(&format!("{NO_SERVER}{INSTALL}")), "{text}");
    }
    assert!(!ran, "neither sibling nor PATH apollo may run");
}

/// A APOLLO_REMOTE_BINARY that is a copy of apollo, even one that cannot run
/// (mode 0644), is refused before any SSH command: nothing is uploaded.
#[cfg(unix)]
#[test]
fn apollo_refuses_either_branded_copy_as_remote_binary_before_ssh() {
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
    for branded in [
        env!("CARGO_BIN_EXE_apollo"),
        env!("CARGO_BIN_EXE_apollo-server"),
    ] {
        std::fs::copy(branded, &copy).unwrap();
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o644)).unwrap();

        for args in [
            &["--remote", "fake-host"][..],
            &["machine", "add", "fake-host", "--remote-session", "default"][..],
        ] {
            let output = run_bounded(env!("CARGO_BIN_EXE_apollo"), &root, args, |command| {
                command.env("PATH", &bin).env("APOLLO_REMOTE_BINARY", &copy);
            });
            let ssh_calls = std::fs::read_to_string(&ssh_log).unwrap_or_default();
            assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(
                    "APOLLO_REMOTE_BINARY is not supported: Apollo does not upload itself"
                ),
                "{args:?}: {output:?}"
            );
            assert!(
                ssh_calls.is_empty(),
                "{args:?}: ssh was called: {ssh_calls}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn config_check_names_apollo_key_paths() {
    let root = temp_root("check-issues");
    let (code, stdout) = config_check(
        &root,
        "[apollo.ui]\nlink_detectt = \"urls\"\ntab_bar_left = [{ type = \"session\", pad = 20 }]\n",
    );
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.contains("unknown config key apollo.ui.link_detectt; ignoring key"),
        "{stdout}"
    );
    assert!(
        stdout.contains("apollo.ui.tab_bar_left[0].pad 20 is above 16; clamped to 16"),
        "{stdout}"
    );
    assert!(!stdout.contains("[apollo]"), "{stdout}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn config_check_accepts_every_apollo_key() {
    let root = temp_root("check-full");
    let (code, stdout) = config_check(&root, include_str!("fixtures/apollo_full.toml"));
    assert_eq!((code, stdout.as_str()), (Some(0), "config: ok\n"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn config_check_reports_a_non_ascii_colour_without_panicking() {
    let root = temp_root("check-non-ascii");
    let (code, stdout) = config_check(&root, "[apollo.ui.tab_style.active]\nfg = \"#一二\"\n");
    assert_eq!(code, Some(1), "{stdout}");
    assert_eq!(
        stdout,
        "config: issues found\napollo.ui.tab_style.active.fg \"#一二\" is not a colour; using stock\n"
    );
    let _ = std::fs::remove_dir_all(root);
}

const MALFORMED_APOLLO: &str =
    "[ui]\nconfirm_close = false\n\n[apollo.ui]\ntab_label = \" {icon} {name}\n";

/// A TOML syntax error anywhere, `[apollo]` included, fails the whole file the
/// way it does in stock apollo; apollo adds that stock cannot read it either.
#[test]
fn config_check_reports_malformed_apollo_like_stock_plus_one_line() {
    let root = temp_root("check-malformed");
    let (code, stdout) = config_check(&root, MALFORMED_APOLLO);
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.starts_with(
            "config: issues found\nconfig parse error: TOML parse error at line 5, column 28\n"
        ),
        "{stdout}"
    );
    assert!(
        stdout.ends_with(
            "; using defaults\nthe TOML syntax error also stops stock apollo from reading this file\n"
        ),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A bad `[apollo]` value in valid TOML keeps a stock-style positioned error.
#[test]
fn config_check_positions_an_invalid_apollo_value() {
    let root = temp_root("check-positioned");
    let (code, stdout) = config_check(
        &root,
        "[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detect = \"everything\"\n",
    );
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.starts_with(
            "config: issues found\ninvalid apollo config: TOML parse error at line 4, column 15\n"
        ),
        "{stdout}"
    );
    assert!(
        stdout.ends_with("; using default apollo settings\n"),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn config_check_rejects_an_array_as_the_apollo_ui_table() {
    let root = temp_root("check-ui-array");
    let (code, stdout) = config_check(
        &root,
        "[ui]\nconfirm_close = false\n[apollo]\nui = [\"always\", \"urls\"]\n",
    );
    assert_eq!(
        (code, stdout.as_str()),
        (
            Some(1),
            "config: issues found\ninvalid apollo config: apollo.ui must be a table; using default apollo settings\n"
        )
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Valid TOML that stock fails on a type error gets no syntax note.
#[test]
fn config_check_adds_no_syntax_note_to_a_stock_type_error() {
    let root = temp_root("check-magic-key");
    let (code, stdout) = config_check(
        &root,
        "[ui]\nconfirm_close = 1\n[x]\n\"$__toml_private_datetime\" = 1\n",
    );
    assert_eq!(code, Some(1), "{stdout}");
    assert!(stdout.ends_with("; using defaults\n"), "{stdout}");
    assert!(!stdout.contains("syntax error"), "{stdout}");
    let _ = std::fs::remove_dir_all(root);
}
