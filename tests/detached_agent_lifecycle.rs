//! Real-PTY integration test for the detached agent lifecycle:
//! `tab.detach_close`, hooks while detached, cross-workspace `agent.reattach`,
//! multi-cycle alias retention across `agent.detach`, and `agent.stop` process
//! termination.

#![cfg(unix)]

pub mod support;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use support::{
    cleanup_test_base, register_runtime_dir, register_spawned_apollo_pid,
    unregister_spawned_apollo_pid, wait_for_socket, wait_until,
};

fn unique_test_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    PathBuf::from(format!("/tmp/apollo-dal-{}-{nanos}", std::process::id()))
}

fn test_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct SpawnedApollo {
    _master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
}

impl Drop for SpawnedApollo {
    fn drop(&mut self) {
        let pid = self.child.process_id();
        support::stop_spawned_apollo(&mut *self.child);

        if let Some(pid) = pid {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                let mut status = 0;
                let result =
                    unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) };
                if result == pid as libc::pid_t || result == -1 {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }

            unregister_spawned_apollo_pid(Some(pid));
        }
    }
}

/// Owns the spawned `apollo-server`, isolated temp directory, and any tracked
/// PTY child PID so panics never leak background processes or temp files.
struct LifecycleHarness {
    spawned: Option<SpawnedApollo>,
    base: PathBuf,
    socket_path: PathBuf,
    tracked_child_pid: Option<libc::pid_t>,
}

impl LifecycleHarness {
    fn start() -> Self {
        let base = unique_test_dir();
        let config_home = base.join("config");
        let runtime_dir = base.join("runtime");
        let socket_path = runtime_dir.join("apollo.sock");

        fs::create_dir_all(config_home.join("apollo"))
            .expect("should create isolated apollo config directory");
        fs::create_dir_all(&runtime_dir).expect("should create isolated runtime directory");
        register_runtime_dir(&runtime_dir);
        let config_path = config_home.join("apollo/config.toml");
        fs::write(&config_path, "onboarding = false\n")
            .expect("should write isolated apollo config.toml");

        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("should open host PTY for apollo-server");

        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_apollo-server"));
        support::isolate_apollo_test_process(&mut cmd);
        cmd.arg("server");
        cmd.env("XDG_CONFIG_HOME", &config_home);
        cmd.env("XDG_RUNTIME_DIR", &runtime_dir);
        cmd.env("APOLLO_SOCKET_PATH", &socket_path);
        cmd.env("APOLLO_CONFIG_PATH", &config_path);
        cmd.env_remove("APOLLO_CLIENT_SOCKET_PATH");
        cmd.env("SHELL", "/bin/sh");
        cmd.env_remove("APOLLO_ENV");

        let child = pair
            .slave
            .spawn_command(cmd)
            .expect("should spawn apollo-server binary");
        register_spawned_apollo_pid(child.process_id());
        drop(pair.slave);

        let harness = Self {
            spawned: Some(SpawnedApollo {
                _master: pair.master,
                child,
            }),
            base,
            socket_path,
            tracked_child_pid: None,
        };

        wait_for_socket(&harness.socket_path, Duration::from_secs(5));
        harness
    }

    fn track_child_pid(&mut self, pid: libc::pid_t) {
        self.tracked_child_pid = Some(pid);
    }

    fn clear_tracked_child_pid(&mut self) {
        self.tracked_child_pid = None;
    }

    fn send(&self, request: &Value) -> Value {
        send_request(&self.socket_path, &request.to_string())
    }
}

impl Drop for LifecycleHarness {
    fn drop(&mut self) {
        if let Some(pid) = self.tracked_child_pid.take() {
            if pid_is_alive(pid) {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        // Stop the server before removing its runtime directory.
        drop(self.spawned.take());
        cleanup_test_base(&self.base);
    }
}

struct JsonLineReader {
    stream: UnixStream,
    buf: Vec<u8>,
}

impl JsonLineReader {
    fn connect(socket_path: &Path) -> Self {
        Self {
            stream: UnixStream::connect(socket_path)
                .expect("should connect to apollo-server API socket"),
            buf: Vec::new(),
        }
    }

    fn send_line(&mut self, json: &str) {
        self.stream
            .write_all(json.as_bytes())
            .expect("should write JSON-RPC request");
        self.stream
            .write_all(b"\n")
            .expect("should write request newline");
        self.stream.flush().expect("should flush request stream");
    }

    fn read_json_line(&mut self, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        self.stream
            .set_nonblocking(true)
            .expect("should enable nonblocking reads");

        loop {
            if Instant::now() >= deadline {
                let _ = self.stream.set_nonblocking(false);
                panic!("timed out waiting for JSON-RPC response line");
            }

            if let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let line = String::from_utf8(self.buf.drain(..=pos).collect())
                    .expect("JSON-RPC response line should be valid UTF-8");
                let _ = self.stream.set_nonblocking(false);
                return serde_json::from_str(&line)
                    .unwrap_or_else(|err| panic!("invalid JSON-RPC response `{line}`: {err}"));
            }

            let mut bytes = [0u8; 512];
            match self.stream.read(&mut bytes) {
                Ok(0) => panic!("API socket stream closed while waiting for response"),
                Ok(n) => self.buf.extend_from_slice(&bytes[..n]),
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("failed to read JSON-RPC response: {err}"),
            }
        }
    }
}

fn send_request(socket_path: &Path, json: &str) -> Value {
    let mut reader = JsonLineReader::connect(socket_path);
    reader.send_line(json);
    reader.read_json_line(Duration::from_secs(5))
}

fn pid_is_alive(pid: libc::pid_t) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

fn pid_exited_with_esrch(pid: libc::pid_t) -> bool {
    let rc = unsafe { libc::kill(pid, 0) };
    rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[test]
fn detached_agent_real_pty_lifecycle() {
    let _lock = test_lock();
    let mut harness = LifecycleHarness::start();
    let cwd = harness.base.display().to_string();

    // 1-2. Create two workspaces so reattachment can target a different workspace.
    let ws1_resp = harness.send(&json!({
        "id": "ws1_create",
        "method": "workspace.create",
        "params": { "cwd": cwd, "focus": true }
    }));
    assert_eq!(
        ws1_resp["result"]["type"], "workspace_created",
        "workspace 1 creation failed: {ws1_resp}"
    );
    let w1_id = ws1_resp["result"]["workspace"]["workspace_id"]
        .as_str()
        .expect("w1 workspace_id")
        .to_string();
    let w1_tab_id = ws1_resp["result"]["tab"]["tab_id"]
        .as_str()
        .expect("w1 tab_id")
        .to_string();
    let orig_pane_id = ws1_resp["result"]["root_pane"]["pane_id"]
        .as_str()
        .expect("w1 root pane_id")
        .to_string();
    let orig_terminal_id = ws1_resp["result"]["root_pane"]["terminal_id"]
        .as_str()
        .expect("w1 root terminal_id")
        .to_string();

    let ws2_resp = harness.send(&json!({
        "id": "ws2_create",
        "method": "workspace.create",
        "params": { "cwd": cwd, "focus": false }
    }));
    assert_eq!(
        ws2_resp["result"]["type"], "workspace_created",
        "workspace 2 creation failed: {ws2_resp}"
    );
    let w2_id = ws2_resp["result"]["workspace"]["workspace_id"]
        .as_str()
        .expect("w2 workspace_id")
        .to_string();
    assert_ne!(w1_id, w2_id, "workspaces must have distinct IDs");

    // 3. Start a real child process in w1's root PTY pane and capture its PID.
    let pid_file = harness.base.join("child.pid");
    let pid_tmp = harness.base.join("child.pid.tmp");
    let launch_cmd = format!(
        "sh -c 'echo $$ > \"{}\" && mv \"{}\" \"{}\" && exec sleep 60'",
        pid_tmp.display(),
        pid_tmp.display(),
        pid_file.display()
    );
    let send_text = harness.send(&json!({
        "id": "start_child_text",
        "method": "pane.send_text",
        "params": { "pane_id": orig_pane_id, "text": launch_cmd }
    }));
    assert_eq!(
        send_text["result"]["type"], "ok",
        "pane.send_text failed: {send_text}"
    );
    let send_enter = harness.send(&json!({
        "id": "start_child_enter",
        "method": "pane.send_keys",
        "params": { "pane_id": orig_pane_id, "keys": ["Enter"] }
    }));
    assert_eq!(
        send_enter["result"]["type"], "ok",
        "pane.send_keys failed: {send_enter}"
    );

    assert!(
        wait_until(Duration::from_secs(5), Duration::from_millis(25), || {
            pid_file.exists()
        }),
        "timed out waiting for child PID file at {}",
        pid_file.display()
    );
    let pid: libc::pid_t = fs::read_to_string(&pid_file)
        .expect("should read child PID file")
        .trim()
        .parse()
        .expect("child PID file should contain a valid integer PID");
    assert!(pid > 0, "child PID must be positive, got {pid}");
    harness.track_child_pid(pid);
    assert!(
        pid_is_alive(pid),
        "spawned sleep child (pid {pid}) should be alive before detach"
    );

    // 4. Report the pane as an active working agent and assign it a name.
    let report_working = harness.send(&json!({
        "id": "report_working",
        "method": "pane.report_agent",
        "params": {
            "pane_id": orig_pane_id,
            "source": "hook:claude",
            "agent": "claude",
            "state": "working",
            "seq": 1
        }
    }));
    assert_eq!(
        report_working["result"]["type"], "ok",
        "pane.report_agent (working) failed: {report_working}"
    );

    let rename_resp = harness.send(&json!({
        "id": "rename_agent",
        "method": "agent.rename",
        "params": { "target": orig_pane_id, "name": "bg-worker" }
    }));
    assert_eq!(
        rename_resp["result"]["type"], "agent_info",
        "agent.rename failed: {rename_resp}"
    );
    assert_eq!(rename_resp["result"]["agent"]["name"], "bg-worker");

    // 5. Detach-close w1's tab and verify the agent moves to detached_agents while
    //    its real OS process survives.
    let detach_close = harness.send(&json!({
        "id": "tab_detach_close",
        "method": "tab.detach_close",
        "params": { "tab_id": w1_tab_id, "all_panes": false }
    }));
    assert_eq!(
        detach_close["result"]["type"], "tab_detached",
        "tab.detach_close failed: {detach_close}"
    );
    let detached_from_tab = detach_close["result"]["detached_agents"]
        .as_array()
        .expect("tab.detach_close should return detached_agents array");
    assert_eq!(detached_from_tab.len(), 1);
    let terminal_id = detached_from_tab[0]["terminal_id"]
        .as_str()
        .expect("detached agent terminal_id")
        .to_string();
    assert_eq!(terminal_id, orig_terminal_id);
    assert_eq!(detached_from_tab[0]["name"], "bg-worker");
    assert_eq!(detached_from_tab[0]["agent"], "claude");
    assert_eq!(detached_from_tab[0]["agent_status"], "working");

    let list_after_tab_detach = harness.send(&json!({
        "id": "list_after_tab_detach",
        "method": "agent.list",
        "params": {}
    }));
    assert_eq!(list_after_tab_detach["result"]["type"], "agent_list");
    assert_eq!(
        list_after_tab_detach["result"]["agents"]
            .as_array()
            .expect("agents array")
            .len(),
        0,
        "detached agent must not appear in attached agents: {list_after_tab_detach}"
    );
    let detached_list = list_after_tab_detach["result"]["detached_agents"]
        .as_array()
        .expect("detached_agents array after tab.detach_close");
    assert_eq!(detached_list.len(), 1);
    assert_eq!(detached_list[0]["terminal_id"], terminal_id);
    assert_eq!(detached_list[0]["agent_status"], "working");
    assert!(
        pid_is_alive(pid),
        "child process (pid {pid}) must survive tab.detach_close"
    );

    // 6. Send a hook update via orig_pane_id while detached; working -> idle marks
    //    the detached agent as done.
    let report_idle = harness.send(&json!({
        "id": "report_idle_detached",
        "method": "pane.report_agent",
        "params": {
            "pane_id": orig_pane_id,
            "source": "hook:claude",
            "agent": "claude",
            "state": "idle",
            "seq": 2
        }
    }));
    assert_eq!(
        report_idle["result"]["type"], "ok",
        "pane.report_agent while detached failed: {report_idle}"
    );

    let list_after_hook = harness.send(&json!({
        "id": "list_after_detached_hook",
        "method": "agent.list",
        "params": {}
    }));
    let detached_after_hook = list_after_hook["result"]["detached_agents"]
        .as_array()
        .expect("detached_agents array after hook");
    assert_eq!(detached_after_hook.len(), 1);
    assert_eq!(detached_after_hook[0]["terminal_id"], terminal_id);
    assert_eq!(
        detached_after_hook[0]["agent_status"], "done",
        "working -> idle hook while detached should report status done: {list_after_hook}"
    );

    // 7. Reattach into workspace w2 and verify the exact same child PID survives.
    let reattach_resp = harness.send(&json!({
        "id": "reattach_to_w2",
        "method": "agent.reattach",
        "params": {
            "target": terminal_id,
            "workspace_id": w2_id,
            "focus": true
        }
    }));
    assert_eq!(
        reattach_resp["result"]["type"], "agent_info",
        "agent.reattach failed: {reattach_resp}"
    );
    assert_eq!(reattach_resp["result"]["agent"]["terminal_id"], terminal_id);
    assert_eq!(reattach_resp["result"]["agent"]["workspace_id"], w2_id);
    assert_eq!(reattach_resp["result"]["agent"]["name"], "bg-worker");
    let reattached_pane_id = reattach_resp["result"]["agent"]["pane_id"]
        .as_str()
        .expect("reattached pane_id")
        .to_string();
    assert_ne!(
        reattached_pane_id, orig_pane_id,
        "reattaching into w2 should assign a pane ID in w2"
    );

    let list_after_reattach = harness.send(&json!({
        "id": "list_after_reattach",
        "method": "agent.list",
        "params": {}
    }));
    assert!(
        list_after_reattach["result"]
            .get("detached_agents")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty),
        "detached_agents should be empty after reattach: {list_after_reattach}"
    );
    let attached_agents = list_after_reattach["result"]["agents"]
        .as_array()
        .expect("agents array after reattach");
    assert_eq!(attached_agents.len(), 1);
    assert_eq!(attached_agents[0]["terminal_id"], terminal_id);
    assert_eq!(attached_agents[0]["workspace_id"], w2_id);
    assert_eq!(attached_agents[0]["pane_id"], reattached_pane_id);
    assert!(
        pid_is_alive(pid),
        "exact same child process (pid {pid}) must survive detach + reattach"
    );

    // 8. Detach again and verify the original w1 pane ID alias still routes hooks
    //    across multiple detach/reattach cycles while the child stays alive.
    let detach_again = harness.send(&json!({
        "id": "detach_again",
        "method": "agent.detach",
        "params": { "target": reattached_pane_id }
    }));
    assert_eq!(
        detach_again["result"]["type"], "detached_agent_info",
        "agent.detach failed: {detach_again}"
    );
    assert_eq!(detach_again["result"]["agent"]["terminal_id"], terminal_id);

    let report_blocked_orig_alias = harness.send(&json!({
        "id": "report_blocked_orig_alias",
        "method": "pane.report_agent",
        "params": {
            "pane_id": orig_pane_id,
            "source": "hook:claude",
            "agent": "claude",
            "state": "blocked",
            "seq": 3
        }
    }));
    assert_eq!(
        report_blocked_orig_alias["result"]["type"], "ok",
        "pane.report_agent using original pane alias after second detach failed: {report_blocked_orig_alias}"
    );

    let list_after_second_detach = harness.send(&json!({
        "id": "list_after_second_detach",
        "method": "agent.list",
        "params": {}
    }));
    assert_eq!(
        list_after_second_detach["result"]["agents"]
            .as_array()
            .expect("agents array after second detach")
            .len(),
        0
    );
    let detached_after_second = list_after_second_detach["result"]["detached_agents"]
        .as_array()
        .expect("detached_agents array after second detach");
    assert_eq!(detached_after_second.len(), 1);
    assert_eq!(detached_after_second[0]["terminal_id"], terminal_id);
    assert_eq!(detached_after_second[0]["agent_status"], "blocked");
    assert!(
        pid_is_alive(pid),
        "child process (pid {pid}) must survive second detach"
    );

    // 9. Stop the detached agent and confirm the OS process exits with ESRCH.
    let stop_resp = harness.send(&json!({
        "id": "stop_agent",
        "method": "agent.stop",
        "params": { "target": terminal_id }
    }));
    assert_eq!(
        stop_resp["result"]["type"], "ok",
        "agent.stop failed: {stop_resp}"
    );

    let list_after_stop = harness.send(&json!({
        "id": "list_after_stop",
        "method": "agent.list",
        "params": {}
    }));
    assert_eq!(
        list_after_stop["result"]["agents"]
            .as_array()
            .expect("agents array after stop")
            .len(),
        0
    );
    assert!(
        list_after_stop["result"]
            .get("detached_agents")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty),
        "detached_agents should be empty after agent.stop: {list_after_stop}"
    );

    assert!(
        wait_until(Duration::from_secs(5), Duration::from_millis(25), || {
            pid_exited_with_esrch(pid)
        }),
        "child process (pid {pid}) did not exit with ESRCH within 5s after agent.stop"
    );
    harness.clear_tracked_child_pid();
}
