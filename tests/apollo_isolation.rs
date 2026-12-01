use std::process::{Command, Output, Stdio};

fn run_apollo(args: &[&str]) -> Output {
    let base = std::env::temp_dir().join(format!("apollo-isolation-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .args(args)
        .env("HERDR_SOCKET_PATH", base.join("missing.sock"))
        .env("XDG_CONFIG_HOME", &base)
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

fn git_short_head() -> String {
    let output = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("run git");
    assert!(output.status.success(), "git rev-parse failed: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[test]
fn version_matches_independent_git() {
    let output = run_apollo(&["--version"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(
            "apollo 0.1.0 (herdr {} {})\n",
            env!("CARGO_PKG_VERSION"),
            git_short_head()
        )
    );
}

#[test]
fn nested_help_says_apollo() {
    for (args, usage) in [
        (&["--help"][..], "Usage: apollo"),
        (&["session", "--help"][..], "Usage: apollo session"),
        (&["pane", "--help"][..], "Usage: apollo pane"),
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
}
