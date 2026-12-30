use super::harness::*;

#[test]
fn pane_report_metadata_rejects_blank_source_before_socket_request() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("missing.sock");

    let run = run_cli(
        &socket_path,
        &[
            "pane",
            "report-metadata",
            "1-1",
            "--source",
            "   ",
            "--token",
            "summary=middleware",
        ],
    );

    assert_eq!(run.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("missing required --source"),
        "stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );

    cleanup_test_base(&base);
}

#[test]
fn pane_report_metadata_rejects_blank_applies_to_source_before_socket_request() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("missing.sock");

    let run = run_cli(
        &socket_path,
        &[
            "pane",
            "report-metadata",
            "1-1",
            "--source",
            "user:claude-title",
            "--applies-to-source",
            "   ",
            "--token",
            "summary=middleware",
        ],
    );

    assert_eq!(run.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("missing value for --applies-to-source"),
        "stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );

    cleanup_test_base(&base);
}

#[test]
fn help_commands_exit_successfully() {
    let help_cases: &[&[&str]] = &[
        &["--help"],
        &["agent", "wait", "--help"],
        &["terminal", "session", "control", "-h"],
    ];

    for args in help_cases {
        let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
            .args(*args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "apollo {} failed: status={:?} stdout={} stderr={}",
            args.join(" "),
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn root_and_command_group_help_point_agents_to_plain_text_docs() {
    for args in [&["--help"][..], &["agent", "--help"][..]] {
        let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "apollo {} failed", args.join(" "));
        let stdout = String::from_utf8_lossy(&output.stdout);
        for expected in [
            "Are you an AI? Use these resources ONLY IF your task specifically asks you to:",
            "apollo --skill",
            "https://github.com/ForYouzi/apollo-tui",
        ] {
            assert!(
                stdout.contains(expected),
                "apollo {} help did not contain {expected:?}: {stdout}",
                args.join(" ")
            );
        }
    }
}

#[test]
fn subcommand_help_explains_automation_semantics_without_a_server() {
    let cases: &[(&[&str], &str)] = &[
        (&["agent", "wait", "--help"], "Without --until"),
        (
            &["agent", "prompt", "--help"],
            "first matching state observed after submission",
        ),
        (&["agent", "start", "--help"], "ready for input"),
        (
            &["agent", "send-keys", "--help"],
            "canonical Escape key name",
        ),
        (
            &["pane", "wait-output", "--help"],
            "including existing output",
        ),
        (
            &["pane", "send-keys", "--help"],
            "canonical Escape key name",
        ),
    ];

    for (args, expected) in cases {
        let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
            .args(*args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "apollo {} failed: status={:?} stdout={} stderr={}",
            args.join(" "),
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(expected),
            "apollo {} help did not contain {expected:?}: {stdout}",
            args.join(" ")
        );
    }
}

#[test]
fn removed_wait_and_agent_send_commands_are_rejected() {
    let wait = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .args(["wait", "output", "w1:p1", "--match", "ready"])
        .output()
        .unwrap();
    assert_eq!(wait.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&wait.stderr).contains("unknown command: wait"));
    let help = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&help.stdout).contains("apollo wait <subcommand>"));

    let send = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .args(["agent", "send", "reviewer", "hello"])
        .output()
        .unwrap();
    assert_eq!(send.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&send.stderr);
    assert!(stderr.contains("unrecognized subcommand 'send'"));
    assert!(!stderr.contains("apollo agent send <"));
}

#[test]
fn agent_cli_rejects_invalid_wait_and_rename_grammar_locally() {
    for args in [
        &["agent", "wait", "reviewer", "--until", "finished"][..],
        &["agent", "wait", "reviewer", "--timeout", "later"][..],
        &[
            "agent", "prompt", "reviewer", "work", "--wait", "--until", "finished",
        ][..],
        &[
            "agent",
            "prompt",
            "reviewer",
            "work",
            "--wait",
            "--timeout",
            "later",
        ][..],
        &[
            "agent",
            "start",
            "reviewer",
            "--kind",
            "pi",
            "--pane",
            "w1:p1",
            "--timeout",
            "later",
        ][..],
        &["agent", "rename", "reviewer"][..],
        &["agent", "rename", "reviewer", "worker", "--clear"][..],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(2),
            "apollo {}: stdout={} stderr={}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn completion_command_prints_zsh_script_without_session_startup() {
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .args(["completion", "zsh"])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "status={:?} stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("#compdef apollo"), "stdout: {stdout}");
    assert!(
        !stdout.contains("--cwd=[]"),
        "zsh completions should not suggest equals-style values unsupported by most manual parsers: {stdout}"
    );
    assert!(
        !stdout.contains("--direction=[]"),
        "zsh completions should not suggest equals-style direction values: {stdout}"
    );
    assert!(
        !stdout.contains("live-handoff"),
        "internal server handoff command should not be completed: {stdout}"
    );
}

#[test]
fn root_help_hides_explicit_client_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .arg("--help")
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("apollo client"),
        "root help should not advertise the internal client command: {stdout}"
    );
}

#[test]
fn root_help_advertises_api_schema_command_group() {
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .arg("--help")
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("apollo api <subcommand>"),
        "root help should advertise the api command group: {stdout}"
    );
}

#[test]
fn api_schema_default_output_is_a_short_summary() {
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .args(["api", "schema"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Apollo API schema"), "stdout: {stdout}");
    assert!(
        stdout.contains("Use `apollo api schema --json`"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.len() < 400,
        "summary should stay small enough for terminal output: {stdout}"
    );
}

#[test]
fn api_schema_json_prints_bundled_schema() {
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .args(["api", "schema", "--json"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let schema: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(schema
        .get("protocol")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|protocol| protocol > 0));
    assert_eq!(
        schema
            .get("schemas")
            .and_then(serde_json::Value::as_object)
            .map(serde_json::Map::len),
        Some(5)
    );
}

#[test]
fn api_snapshot_prints_live_session_snapshot() {
    let base = unique_test_dir();
    let socket_path = base.join("runtime/apollo.sock");
    let apollo = spawn_apollo(&base.join("config"), &base.join("runtime"), &socket_path);
    let created = run_cli_json(
        &socket_path,
        &["workspace", "create", "--cwd", base.to_str().unwrap()],
    );

    let value = run_cli_json(&socket_path, &["api", "snapshot"]);

    assert_eq!(value["id"], "cli:api:snapshot");
    let snapshot = &value["result"]["snapshot"];
    assert_eq!(
        snapshot["workspaces"][0]["workspace_id"],
        created["result"]["workspace"]["workspace_id"]
    );
    cleanup_spawned_apollo(apollo, base);
}

#[test]
fn api_schema_output_writes_bundled_schema_to_file() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let schema_path = base.join("apollo-api.schema.json");

    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .args(["api", "schema", "--output"])
        .arg(&schema_path)
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("wrote API schema"),
        "stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let schema: serde_json::Value =
        serde_json::from_slice(&fs::read(&schema_path).unwrap()).unwrap();
    assert!(schema
        .get("protocol")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|protocol| protocol > 0));

    cleanup_test_base(&base);
}

#[test]
fn explicit_client_command_respects_nested_guard() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .arg("client")
        .env("APOLLO_ENV", "1")
        .env("XDG_CONFIG_HOME", &base)
        .env_remove("APOLLO_CONFIG_PATH")
        .output()
        .unwrap();

    cleanup_test_base(&base);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("nested apollo is disabled by default"),
        "client should fail at the nested guard before connecting: {stderr}"
    );
}

#[test]
fn removed_show_changelog_flag_fails_before_nested_guard() {
    let output = Command::new(env!("CARGO_BIN_EXE_apollo"))
        .arg("--show-changelog")
        .env("APOLLO_ENV", "1")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unknown option: --show-changelog"),
        "stderr: {stderr}"
    );
    assert!(
        !stderr.contains("nested apollo"),
        "unknown flag should be rejected before nested guard: {stderr}"
    );
}

#[test]
fn server_live_handoff_is_refused_and_starts_nothing() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let handoff = run_cli(&base.join("apollo.sock"), &["server", "live-handoff"]);
    assert_eq!(handoff.status.code(), Some(1), "{handoff:?}");
    let stderr = String::from_utf8_lossy(&handoff.stderr);
    assert!(
        stderr.contains("apollo has no server to hand off"),
        "unexpected stderr: {stderr}"
    );
    assert!(!base.join("apollo-core").exists(), "it started core");
    cleanup_test_base(&base);
}
