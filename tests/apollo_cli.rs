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
