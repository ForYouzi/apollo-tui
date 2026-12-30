use super::harness::*;

#[test]
fn agent_wait_accepts_repeated_until_and_exits_when_one_status_matches() {
    let base = unique_test_dir();
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let socket_path = runtime_dir.join("apollo.sock");
    let bin_dir = base.join("bin");

    fs::create_dir_all(&bin_dir).unwrap();
    let fake_pi = bin_dir.join("pi");
    fs::write(
        &fake_pi,
        "#!/bin/sh\nprintf 'starting\\n'\nsleep 4\nprintf 'Working...\\n'\nsleep 1\nprintf '\\033[2J\\033[Hdone\\n'\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&fake_pi).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_pi, perms).unwrap();
    }

    let inherited_path = std::env::var("PATH").unwrap_or_default();
    let path_override = format!("{}:{}", bin_dir.display(), inherited_path);
    let apollo = spawn_apollo_with_path(
        &config_home,
        &runtime_dir,
        &socket_path,
        Some(Path::new(&path_override)),
    );

    wait_for_socket(&socket_path, Duration::from_secs(5));

    let created = send_request(
        &socket_path,
        &format!(
            r#"{{"id":"req_cli_2","method":"workspace.create","params":{{"cwd":"{}","focus":true}}}}"#,
            base.display()
        ),
    );
    let pane_id = created["result"]["root_pane"]["pane_id"]
        .as_str()
        .unwrap()
        .to_string();

    let start_pi = run_cli(&socket_path, &["pane", "run", &pane_id, "pi"]);
    assert!(start_pi.status.success());
    assert!(wait_until(
        Duration::from_secs(3),
        Duration::from_millis(25),
        || run_cli(&socket_path, &["agent", "get", &pane_id])
            .status
            .success()
    ));

    let waited = run_cli(
        &socket_path,
        &[
            "agent",
            "wait",
            &pane_id,
            "--until",
            "blocked",
            "--until",
            "idle",
            "--timeout",
            "10000",
        ],
    );
    assert!(
        waited.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&waited.stderr)
    );
    let waited_json: serde_json::Value = serde_json::from_slice(&waited.stdout).unwrap();
    assert_eq!(waited_json["result"]["agent"]["agent_status"], "idle");
    assert_eq!(waited_json["result"]["agent"]["agent"], "pi");

    cleanup_spawned_apollo(apollo, base);
}

#[test]
fn current_agent_list_rejects_missing_or_overridden_caller_context_without_rpc() {
    use std::os::unix::fs::PermissionsExt;

    let base = unique_test_dir();
    let (config_home, runtime_dir) = (base.join("config"), base.join("runtime"));
    let catalog_dir = base.join("state").join(app_dir_name()).join("client");
    fs::create_dir_all(&catalog_dir).unwrap();
    fs::create_dir_all(&runtime_dir).unwrap();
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
    // A regression must not reach a real machine.
    let bin = base.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        bin.join("ssh"),
        format!(
            "#!/bin/sh\n: >'{}'\nexit 99\n",
            base.join("ssh-invoked").display()
        ),
    )
    .unwrap();
    fs::set_permissions(bin.join("ssh"), fs::Permissions::from_mode(0o700)).unwrap();

    for (prefix, env, pane) in [
        (vec![], None, Some("w1:p1")),
        (vec![], Some("1"), None),
        (vec!["--session", "other"], Some("1"), Some("w1:p1")),
        (vec!["--machine", "fixture"], Some("1"), Some("w1:p1")),
    ] {
        let mut command = apollo_in(&config_home, &runtime_dir);
        command
            .args(&prefix)
            .args(["agent", "list", "--current", "--json"])
            .env("PATH", &bin);
        if let Some(value) = env {
            command.env("APOLLO_ENV", value);
        }
        if let Some(value) = pane {
            command.env("APOLLO_PANE_ID", value);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["code"], "caller_context_unavailable");
        assert!(
            !runtime_dir.join("apollo-core").exists(),
            "rejected caller context must not even start core"
        );
        assert!(
            !base.join("ssh-invoked").exists(),
            "remote caller rejection must not start SSH"
        );
    }
    cleanup_test_base(&base);
}
