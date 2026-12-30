use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

fn path() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "arl-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn tui() -> (LocalStream, LocalStream) {
    #[cfg(unix)]
    use interprocess::local_socket::traits::Listener as _;
    let p = path();
    #[cfg(unix)]
    let l = crate::ipc::bind_private_local_listener(&p).unwrap();
    // Bind only the named pipe, without IPC discovery's filesystem marker.
    #[cfg(windows)]
    let l = crate::platform::PrivateLocalListener::bind(&p).unwrap();
    let server = std::thread::spawn(move || l.accept().unwrap());
    let client = crate::ipc::connect_local_stream(&p).unwrap();
    let server = server.join().unwrap();
    #[cfg(unix)]
    std::fs::remove_file(p).unwrap();
    (client, server)
}

#[cfg(windows)]
#[test]
fn windows_named_pipe_without_verified_peer_cannot_authorize_agent_rename() {
    let (client, mut server) = tui();
    assert!(Session::capture(&client, 1, true, Some(path())).is_none());
    drop(client);
    let mut received = Vec::new();
    let _ = server.read_to_end(&mut received);
    assert!(received.is_empty());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use super::*;
    use std::os::unix::net::UnixListener;
    struct Api(UnixListener, PathBuf);
    impl Api {
        fn new() -> Self {
            let p = path();
            Self(UnixListener::bind(&p).unwrap(), p)
        }
    }
    impl Drop for Api {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.1);
        }
    }
    fn job(session: Arc<Session>) -> Submission {
        session.activate(true);
        assert!(session.arm(1, session.active_epoch().unwrap()));
        Submission {
            session,
            seq: 1,
            target: AgentRenameParams {
                target: "w1:p1".into(),
                name: None,
            },
            stopped: Arc::default(),
            deadline: deadline(),
        }
    }
    #[test]
    fn registry_retirement_releases_the_attached_stream_while_editor_keeps_session() {
        use crate::client::endpoint::{
            ClientEndpointId, EndpointNegotiation, EndpointRegistry, NativeEndpointTransport,
        };
        use interprocess::local_socket::traits::Stream as _;
        for retirement in ["disconnect", "replacement", "unbind", "drop"] {
            let (client, mut peer) = tui();
            peer.set_recv_timeout(Some(Duration::from_secs(1))).unwrap();
            let retained = Session::capture(&client, 1, true, Some(path())).unwrap();
            let native = NativeEndpointTransport::with_lifetime(client, ()).unwrap();
            let mut registry = EndpointRegistry::new(native, 1, EndpointNegotiation::default());
            registry.bind_rename_session(Some(retained.clone()));
            let initial = retained.active_epoch().unwrap();
            registry.freeze_input();
            assert_eq!(retained.active_epoch(), None);
            registry.unfreeze_input();
            assert_ne!(retained.active_epoch().unwrap(), initial);
            match retirement {
                "disconnect" => registry.disconnect(&ClientEndpointId::Local),
                "replacement" => {
                    let (new, _) = tui();
                    registry.insert(
                        ClientEndpointId::Local,
                        NativeEndpointTransport::with_lifetime(new, ()).unwrap(),
                        2,
                        Default::default(),
                        true,
                    );
                }
                "unbind" => {
                    registry.bind_rename_session(None);
                    registry.disconnect(&ClientEndpointId::Local);
                }
                _ => drop(registry),
            }
            // Registry Drop can send one final Detach frame. In every case the peer
            // must read EOF, not time out waiting for an editor-owned descriptor.
            let mut tail = Vec::new();
            assert!(
                peer.read_to_end(&mut tail).is_ok(),
                "{retirement}: retained editor kept the TUI connection alive"
            );
            retained.activate(true);
            assert_eq!(
                retained.active_epoch(),
                None,
                "{retirement} must permanently retire proof"
            );
        }
    }

    #[test]
    fn registry_rejecting_a_stale_bind_releases_the_pin_without_waiting_for_its_editor() {
        use crate::client::endpoint::{EndpointRegistry, NativeEndpointTransport};
        use interprocess::local_socket::traits::Stream as _;
        let (stale, mut peer) = tui();
        peer.set_recv_timeout(Some(Duration::from_secs(1))).unwrap();
        let retained = Session::capture(&stale, 1, true, Some(path())).unwrap();
        drop(stale);
        let (current, _server) = tui();
        let mut registry = EndpointRegistry::empty();
        registry.insert(
            crate::client::endpoint::ClientEndpointId::Local,
            NativeEndpointTransport::with_lifetime(current, ()).unwrap(),
            2,
            Default::default(),
            true,
        );
        registry.bind_rename_session(Some(retained.clone()));
        assert_eq!(
            peer.read(&mut [0u8]).map_err(|e| e.kind()),
            Ok(0),
            "retained rejected session must not hold its peer open"
        );
    }

    #[test]
    fn api_receives_zero_bytes_for_wrong_pid_creation_token_dead_tui_or_retired_queue() {
        for fault in [
            "pid",
            "start",
            "dead tui",
            "cancel",
            "replacement",
            "deactivate",
            "expired",
        ] {
            let api = Api::new();
            let (client, server) = tui();
            let mut session = Session::capture(&client, 1, true, Some(api.1.clone())).unwrap();
            let pinned = Arc::get_mut(&mut session).unwrap();
            if fault == "pid" {
                pinned.peer.pid += 1;
            }
            if fault == "start" {
                pinned.peer.start += 1;
            }
            let mut j = job(session.clone());
            let _keep = if fault == "dead tui" {
                drop(server);
                None
            } else {
                Some(server)
            };
            if fault == "replacement" {
                struct Sink;
                impl crate::client::endpoint::EndpointTransport for Sink {
                    fn send(&mut self, _: &crate::protocol::ClientMessage) -> std::io::Result<()> {
                        Ok(())
                    }
                }
                use crate::client::endpoint::*;
                let mut registry = EndpointRegistry::new(Sink, 1, EndpointNegotiation::default());
                registry.bind_rename_session(Some(session.clone()));
                registry.insert(
                    ClientEndpointId::Local,
                    Sink,
                    2,
                    EndpointNegotiation::default(),
                    true,
                );
            }
            if fault == "cancel" {
                session.cancel(1);
            }
            if fault == "deactivate" {
                session.activate(false);
                session.activate(true);
            }
            if fault == "expired" {
                j.deadline = Instant::now() - Duration::from_secs(1);
            }
            assert!(execute(&j).is_err(), "{fault}");
            api.0.set_nonblocking(true).unwrap();
            match api.0.accept() {
                Ok((mut stream, _)) => {
                    let mut b = Vec::new();
                    stream.read_to_end(&mut b).unwrap();
                    assert!(b.is_empty(), "{fault} received bytes");
                }
                Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock),
            }
            assert!(Session::capture(&client, 1, false, Some(api.1.clone())).is_none());
            assert!(Session::capture(&client, 1, true, None).is_none());
        }
    }

    #[test]
    fn stock_reply_must_acknowledge_request_id_pane_and_submitted_name() {
        for fault in [
            "fresh",
            "id",
            "pane",
            "name",
            "error",
            "wrong error id",
            "timeout",
        ] {
            let api = Api::new();
            let (client, _server) = tui();
            let mut j = job(Session::capture(&client, 1, true, Some(api.1.clone())).unwrap());
            if fault == "timeout" {
                j.deadline = Instant::now() + Duration::from_millis(100);
            }
            // Without its own name an agent shows the one of its starter, so any answer is right.
            let wanted = (fault == "name").then(|| "wanted".to_owned());
            j.target.name.clone_from(&wanted);
            let listener = api.0.try_clone().unwrap();
            let responder = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let r: Request = serde_json::from_str(&line).unwrap();
                assert!(
                    matches!(r.method,Method::AgentRename(AgentRenameParams{ref target,ref name}) if target=="w1:p1" && *name==wanted)
                );
                if fault == "timeout" {
                    let mut tail = Vec::new();
                    stream.read_to_end(&mut tail).unwrap();
                    return;
                }
                let id = if matches!(fault, "id" | "wrong error id") {
                    "old"
                } else {
                    &r.id
                };
                let reply = if matches!(fault, "error" | "wrong error id") {
                    serde_json::json!({"id":id,"error":{"code":"agent_name_taken","message":"server details"}})
                } else {
                    serde_json::json!({"id":id,"result":{"type":"agent_info","agent":{"terminal_id":"term","agent":"pi","name":(fault=="name").then_some("unexpected"),"pane_id":if fault=="pane" {"w1:p2"}else{"w1:p1"},"workspace_id":"w1","tab_id":"w1:t1","agent_status":"working","focused":true,"revision":1}}})
                };
                writeln!(stream, "{reply}").unwrap();
            });
            let result = execute(&j);
            responder.join().unwrap();
            match fault {
                "fresh" => assert_eq!(result, Ok(())),
                "error" => assert!(result.unwrap_err().contains("already in use")),
                "timeout" => assert!(result.unwrap_err().contains("timed out")),
                "id" | "wrong error id" => assert!(result.unwrap_err().contains("response ID")),
                _ => assert!(result.is_err()),
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_different_api_process_at_the_paired_path_receives_no_request() {
    use std::{
        io::BufRead,
        os::unix::net::UnixListener,
        process::{Command, Stdio},
    };
    const CHILD: &str = "APOLLO_RENAME_PEER_FIXTURE";
    if let Some(p) = std::env::var_os(CHILD) {
        let listener = UnixListener::bind(&p).unwrap();
        println!("listening");
        std::io::stdout().flush().unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        // macOS rejects the timeout (EINVAL) once the client has already hung up;
        // the read below then returns at once, which is what this test expects.
        let _ = peer.set_read_timeout(Some(Duration::from_secs(3)));
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).unwrap();
        assert!(bytes.is_empty());
        return;
    }
    let candidate = path();
    let (client, _alive) = tui();
    let session = Session::capture(&client, 1, true, Some(candidate.clone())).unwrap();
    session.activate(true);
    assert!(session.arm(1, session.active_epoch().unwrap()));
    let mut child=Command::new(std::env::current_exe().unwrap()).args(["--exact","client::agent_rename::tests::a_different_api_process_at_the_paired_path_receives_no_request","--nocapture"]).env(CHILD,&candidate).stdout(Stdio::piped()).spawn().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let ready = output
        .by_ref()
        .lines()
        .map_while(Result::ok)
        .any(|l| l.contains("listening"));
    let job = Submission {
        session,
        seq: 1,
        target: AgentRenameParams {
            target: "w1:p1".into(),
            name: None,
        },
        stopped: Arc::default(),
        deadline: deadline(),
    };
    let result = execute(&job);
    let status = child.wait().unwrap();
    let _ = std::fs::remove_file(candidate);
    assert!(ready && status.success());
    assert_eq!(result, Err(UNAVAILABLE.into()));
}

#[test]
fn ambiguous_socket_overrides_never_nominate_a_rename_api() {
    const CHILD: &str = "APOLLO_RENAME_OVERRIDE_FIXTURE";
    if let Ok(mode) = std::env::var(CHILD) {
        // Stock's auto-detect prefers APOLLO_SOCKET_PATH, so a conflicting client override
        // can still look paired. The mutation lane must notice that explicit conflict.
        assert!(super::super::host_cwd::paired_api_socket().is_some());
        assert_eq!(candidate().is_some(), mode == "paired", "{mode}");
        return;
    }
    let scratch = path();
    std::fs::create_dir(&scratch).unwrap();
    let config = scratch.join("config");
    let app = config.join(crate::config::app_dir_name());
    let check = |mode: &str| {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "client::agent_rename::tests::ambiguous_socket_overrides_never_nominate_a_rename_api"])
            .env("HOME",&scratch).env("XDG_CONFIG_HOME",&config).env(CHILD,mode)
            .env_remove(crate::api::SOCKET_PATH_ENV_VAR).env_remove(crate::session::SESSION_ENV_VAR)
            .env(crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR, app.join(if mode=="conflict" {"other-client.sock"} else {"apollo-client.sock"}));
        if mode != "client-only" {
            command.env(crate::api::SOCKET_PATH_ENV_VAR, app.join("apollo.sock"));
        }
        command.output().unwrap()
    };
    let cases = ["client-only", "conflict", "paired"].map(check);
    std::fs::remove_dir_all(scratch).unwrap();
    for result in cases {
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
    }
}
