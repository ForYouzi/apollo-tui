use super::harness::*;

#[test]
fn agent_start_waits_through_unknown_then_rejects_blocked() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("apollo.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut pane_stream, pane_line) = accept_fake_cli_operation(&listener);
        let pane: serde_json::Value = serde_json::from_str(&pane_line).unwrap();
        assert_eq!(pane["method"], "pane.get");
        assert_eq!(pane["params"]["pane_id"], "w1:p1");
        writeln!(
            pane_stream,
            "{}",
            serde_json::json!({
                "id": pane["id"],
                "result": {
                    "type": "pane_info",
                    "pane": { "terminal_id": "term_1" }
                }
            })
        )
        .unwrap();
        pane_stream.flush().unwrap();

        let (mut start_stream, start_line) = accept_fake_cli_operation(&listener);
        let start: serde_json::Value = serde_json::from_str(&start_line).unwrap();
        assert_eq!(start["method"], "agent.start");
        writeln!(
            start_stream,
            "{}",
            serde_json::json!({
                "id": start["id"],
                "result": {
                    "type": "agent_started",
                    "agent": {
                        "pane_id": "w1:p1",
                        "terminal_id": "term_1",
                        "name": "reviewer"
                    },
                    "argv": ["opencode"]
                }
            })
        )
        .unwrap();
        start_stream.flush().unwrap();

        let (mut get_stream, get_line) = accept_fake_cli_operation(&listener);
        let get: serde_json::Value = serde_json::from_str(&get_line).unwrap();
        assert_eq!(get["method"], "agent.get");
        assert_eq!(get["params"]["target"], "reviewer");
        writeln!(
            get_stream,
            "{}",
            serde_json::json!({
                "id": get["id"],
                "result": {
                    "type": "agent_info",
                    "agent": {
                        "agent": null,
                        "agent_status": "unknown",
                        "interactive_ready": true,
                        "launch_pending": false,
                        "name": "reviewer",
                        "pane_id": "w1:p1",
                        "terminal_id": "term_1"
                    }
                }
            })
        )
        .unwrap();
        get_stream.flush().unwrap();

        let (mut get_stream, get_line) = accept_fake_cli_operation(&listener);
        let get: serde_json::Value = serde_json::from_str(&get_line).unwrap();
        assert_eq!(get["method"], "agent.get");
        assert_eq!(get["params"]["target"], "reviewer");
        writeln!(
            get_stream,
            "{}",
            serde_json::json!({
                "id": get["id"],
                "result": {
                    "type": "agent_info",
                    "agent": {
                        "agent": "opencode",
                        "agent_status": "blocked",
                        "interactive_ready": true,
                        "launch_pending": false,
                        "name": "reviewer",
                        "pane_id": "w1:p1",
                        "terminal_id": "term_1"
                    }
                }
            })
        )
        .unwrap();
        get_stream.flush().unwrap();
    });

    let started = run_cli(
        &socket_path,
        &[
            "agent", "start", "reviewer", "--kind", "opencode", "--pane", "w1:p1",
        ],
    );
    assert_eq!(started.status.code(), Some(1));
    assert!(started.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&started.stderr).unwrap();
    assert_eq!(error["error"]["code"], "agent_not_ready");

    server.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn agent_start_does_not_retry_after_the_target_terminal_changes() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("apollo.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, line) = accept_fake_cli_operation(&listener);
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["method"], "pane.get");
            writeln!(
                stream,
                "{}",
                serde_json::json!({
                    "id": request["id"],
                    "result": {
                        "type": "pane_info",
                        "pane": { "terminal_id": "term_1" }
                    }
                })
            )
            .unwrap();
            stream.flush().unwrap();

            let (mut stream, line) = accept_fake_cli_operation(&listener);
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            if request["method"] == "agent.start" {
                writeln!(
                    stream,
                    "{}",
                    serde_json::json!({
                        "id": request["id"],
                        "error": {
                            "code": "agent_pane_busy",
                            "message": "agent target pane w1:p1 is not an available shell"
                        }
                    })
                )
                .unwrap();
                stream.flush().unwrap();
            } else {
                assert_eq!(request["method"], "pane.process_info");
                writeln!(
                    stream,
                    "{}",
                    serde_json::json!({
                        "id": request["id"],
                        "result": {
                            "type": "pane_process_info",
                            "process_info": {
                                "pane_id": "w1:p1",
                                "shell_pid": 10,
                                "foreground_process_group_id": 10,
                                "foreground_processes": [
                                    { "pid": 10, "name": "bash" },
                                    { "pid": 11, "name": "startup-helper" }
                                ]
                            }
                        }
                    })
                )
                .unwrap();
                stream.flush().unwrap();
            }
        }

        let (mut stream, line) = accept_fake_cli_operation(&listener);
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], "pane.get");
        writeln!(
            stream,
            "{}",
            serde_json::json!({
                "id": request["id"],
                "result": {
                    "type": "pane_info",
                    "pane": { "terminal_id": "term_2" }
                }
            })
        )
        .unwrap();
        stream.flush().unwrap();
    });

    let started = run_cli(
        &socket_path,
        &[
            "agent", "start", "reviewer", "--kind", "pi", "--pane", "w1:p1",
        ],
    );
    assert_eq!(started.status.code(), Some(1));
    let error: serde_json::Value = serde_json::from_slice(&started.stderr).unwrap();
    assert_eq!(error["error"]["code"], "agent_pane_busy");

    server.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn prompt_wait_is_sent_as_one_agent_request() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("apollo.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut prompt_stream, prompt_line) = accept_fake_cli_operation(&listener);
        let prompt: serde_json::Value = serde_json::from_str(&prompt_line).unwrap();
        assert_eq!(prompt["method"], "agent.prompt");
        assert_eq!(prompt["params"]["target"], "w1:p1");
        assert_eq!(
            prompt["params"]["wait"]["until"],
            serde_json::json!(["idle"])
        );
        assert!(prompt["params"]["wait"].get("timeout_ms").is_none());
        writeln!(
            prompt_stream,
            "{}",
            serde_json::json!({
                "id": prompt["id"],
                "result": {
                    "type": "agent_prompted",
                    "agent": {
                        "pane_id": "w1:p1",
                        "terminal_id": "term_1",
                        "name": "reviewer",
                        "agent": "pi",
                        "agent_status": "idle",
                        "workspace_id": "w1",
                        "tab_id": "w1:t1",
                        "focused": true,
                        "revision": 0
                    }
                }
            })
        )
        .unwrap();
        prompt_stream.flush().unwrap();
    });

    let prompted = run_cli(
        &socket_path,
        &[
            "agent",
            "prompt",
            "w1:p1",
            "review this",
            "--wait",
            "--until",
            "idle",
        ],
    );
    assert!(
        prompted.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&prompted.stderr)
    );
    let prompted: serde_json::Value = serde_json::from_slice(&prompted.stdout).unwrap();
    assert_eq!(prompted["result"]["agent"]["name"], "reviewer");

    server.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn current_agent_list_rejects_missing_or_overridden_caller_context_without_rpc() {
    use transport::Fixture;

    let fixture = Fixture::new();
    let catalog_dir = fixture
        .base
        .join("state")
        .join(app_dir_name())
        .join("client");
    fs::create_dir_all(&catalog_dir).unwrap();
    fs::write(
        catalog_dir.join("endpoints.json"),
        serde_json::json!({
            "version": 1,
            "ssh": [{"id": "0123456789abcdef0123456789abcdef", "label": "fixture",
                "target": "fixture.invalid", "session": "main", "enabled": true}]
        })
        .to_string(),
    )
    .unwrap();

    for (prefix, env, pane) in [
        (vec![], None, Some("w1:p1")),
        (vec![], Some("1"), None),
        (vec!["--session", "other"], Some("1"), Some("w1:p1")),
        (vec!["--machine", "fixture"], Some("1"), Some("w1:p1")),
    ] {
        let mut command = fixture.command(&prefix);
        command.args(["agent", "list", "--current", "--json"]);
        if let Some(value) = env {
            command.env("APOLLO_ENV", value);
        }
        if let Some(value) = pane {
            command.env("APOLLO_PANE_ID", value);
        }
        let (output, requests) = fixture.run(command, |_| None);
        transport::assert_error(&output, "caller_context_unavailable");
        assert!(
            requests.is_empty(),
            "rejected caller context must not even probe the server"
        );
        assert!(
            !fixture.base.join("ssh-invoked").exists(),
            "remote caller rejection must not start SSH"
        );
    }
}

#[test]
fn old_server_optional_agent_methods_report_unsupported_without_fallback() {
    use transport::{assert_error, identity, operations, Fixture};

    for (args, method, expected_methods) in [
        (
            vec!["agent", "list", "--workspace", "w1", "--json"],
            "agent.list_scoped",
            vec!["agent.list_scoped"],
        ),
        (
            vec!["agent", "resolve", "Builder"],
            "agent.resolve",
            vec!["agent.resolve"],
        ),
        (
            vec!["agent", "session-name", "Builder", "native", "--seq", "1"],
            "agent.report_session_name",
            vec!["agent.resolve", "agent.report_session_name"],
        ),
    ] {
        for (code, message) in [
            ("unsupported_method", "old server has no method"),
            ("not_implemented", "old server has no implementation"),
            ("invalid_request", "unknown variant `optional_method`"),
        ] {
            let fixture = Fixture::new();
            let (output, requests) = fixture.run(fixture.command(&args), |request| {
                Some(if request["method"] == method {
                    serde_json::json!({"id": request["id"], "error": {"code": code, "message": message}})
                } else if method == "agent.report_session_name" && request["method"] == "agent.resolve" {
                    serde_json::json!({"id": request["id"], "result": {"type": "agent_resolved", "identity": identity(), "native_name": null}})
                } else {
                    panic!("optional agent operation attempted a fallback")
                })
            });
            assert_error(&output, "unsupported_feature");
            assert_eq!(operations(&requests), expected_methods);
            let last = requests.last().unwrap();
            match method {
                "agent.list_scoped" => assert_eq!(last["params"]["workspace_id"], "w1"),
                "agent.resolve" => assert_eq!(last["params"]["target"], "Builder"),
                _ => {
                    assert_eq!(last["params"]["identity"], identity());
                    assert_eq!(last["params"]["name"], "native");
                    assert_eq!(last["params"]["seq"], 1);
                }
            }
        }
    }
}

// The existing ping helper supplies the real protocol handshake. This small
// bounded driver also records unwanted fallbacks and cleans up on assertion panic.
pub(crate) mod transport {
    use super::*;
    use serde_json::{json, Value};
    use std::os::unix::fs::PermissionsExt;
    use std::process::Output;

    pub(crate) struct Fixture {
        pub(crate) base: PathBuf,
        listener: UnixListener,
    }

    impl Fixture {
        pub(crate) fn new() -> Self {
            let base = unique_test_dir();
            fs::create_dir(&base).unwrap();
            let base = base.canonicalize().unwrap();
            fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
            for name in [
                "home", "config", "state", "cache", "data", "runtime", "bin", "tmp",
            ] {
                fs::create_dir(base.join(name)).unwrap();
            }
            // A regression must not launch the operator's SSH binary.
            let ssh = base.join("bin/ssh");
            fs::write(&ssh, "#!/bin/sh\n: >\"$HOME/../ssh-invoked\"\nexit 99\n").unwrap();
            fs::set_permissions(ssh, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(base.join("config.toml"), "onboarding=false\n").unwrap();
            let listener = UnixListener::bind(base.join("apollo.sock")).unwrap();
            listener.set_nonblocking(true).unwrap();
            Self { base, listener }
        }

        pub(crate) fn command(&self, args: &[&str]) -> Command {
            let mut command = Command::new(env!("CARGO_BIN_EXE_apollo"));
            command
                .env_clear()
                .args(args)
                .env("HOME", self.base.join("home"))
                .env("XDG_CONFIG_HOME", self.base.join("config"))
                .env("XDG_STATE_HOME", self.base.join("state"))
                .env("XDG_CACHE_HOME", self.base.join("cache"))
                .env("XDG_DATA_HOME", self.base.join("data"))
                .env("XDG_RUNTIME_DIR", self.base.join("runtime"))
                .env("TMPDIR", self.base.join("tmp"))
                .env("PATH", self.base.join("bin"))
                .env("SSH_CONNECTION", "127.0.0.1 1 127.0.0.1 2")
                .env("APOLLO_CONFIG_PATH", self.base.join("config.toml"))
                .env("APOLLO_SOCKET_PATH", self.base.join("apollo.sock"))
                .current_dir(&self.base)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            command
        }

        pub(crate) fn run(
            &self,
            mut command: Command,
            mut reply: impl FnMut(&Value) -> Option<Value>,
        ) -> (Output, Vec<Value>) {
            struct ChildGuard(Option<std::process::Child>);
            impl Drop for ChildGuard {
                fn drop(&mut self) {
                    if let Some(child) = &mut self.0 {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
            }
            let mut child = ChildGuard(Some(command.spawn().unwrap()));
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut requests = Vec::new();
            loop {
                if child.0.as_mut().unwrap().try_wait().unwrap().is_some() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "CLI transport fixture exceeded its deadline"
                );
                match self.listener.accept() {
                    Ok((mut stream, _)) => {
                        // BSD accepts inherit O_NONBLOCK; the bounded read below must wait for bytes.
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_secs(1)))
                            .unwrap();
                        let mut line = String::new();
                        BufReader::new(stream.try_clone().unwrap())
                            .read_line(&mut line)
                            .unwrap();
                        let request: Value =
                            serde_json::from_str(&line).expect("CLI sent valid request JSON");
                        if request["method"] == "ping" {
                            write_fake_pong(&mut stream, &request, "fixture", CURRENT_PROTOCOL);
                        } else if let Some(response) = reply(&request) {
                            writeln!(stream, "{response}").unwrap();
                            stream.flush().unwrap();
                        }
                        requests.push(request);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                }
            }
            (
                child.0.take().unwrap().wait_with_output().unwrap(),
                requests,
            )
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            cleanup_test_base(&self.base);
        }
    }

    pub(crate) fn identity() -> Value {
        json!({"server_id": "fixture-server", "terminal_id": "fixture-terminal", "incarnation": 1,
            "agent": "claude", "session_kind": "id", "session_value": "fixture-session"})
    }

    pub(crate) fn operations(requests: &[Value]) -> Vec<&str> {
        requests
            .iter()
            .filter_map(|request| request["method"].as_str())
            .filter(|method| *method != "ping")
            .collect()
    }

    pub(crate) fn assert_error(output: &Output, code: &str) {
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let error: Value =
            serde_json::from_slice(&output.stderr).expect("CLI returned one JSON error");
        assert_eq!(error["error"]["code"], code);
    }
}
