use crate::about::{Report, Runtime};
use crate::api::client::ApiClient;
use crate::api::schema::{EmptyParams, Method, Request, ResponseResult};
use std::io::{self, IsTerminal};
use std::time::Duration;

const PROBE: Duration = Duration::from_millis(350);

fn collect(client: ApiClient) -> Option<Runtime> {
    let status = client.status_with_timeout(PROBE).ok()?;
    let compatible = status.protocol.map(|protocol| {
        protocol == crate::protocol::PROTOCOL_VERSION
            && status
                .capabilities
                .as_ref()
                .and_then(|c| c.endpoint_protocol_generation)
                .is_none_or(|g| g == crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION)
    });
    let mut runtime = Runtime::connected(status.version.as_deref(), compatible);
    if compatible != Some(true) {
        return Some(runtime);
    }
    let read = |method| {
        client
            .probe(
                &Request {
                    id: "about".into(),
                    method,
                },
                PROBE,
            )
            .ok()
            .map(|r| r.result)
    };
    if let Some(ResponseResult::SessionSnapshot { snapshot }) =
        read(Method::SessionSnapshot(EmptyParams::default()))
    {
        runtime.workspaces = Some(snapshot.workspaces.len());
        runtime.tabs = Some(snapshot.tabs.len());
        runtime.panes = Some(snapshot.panes.len());
        runtime.active_agents = Some(snapshot.agents.len());
    }
    if let Some(ResponseResult::AgentList {
        detached_agents, ..
    }) = read(Method::AgentList(EmptyParams::default()))
    {
        runtime.background_agents = Some(detached_agents.len());
    }
    Some(runtime)
}

// A read deadline alone cannot bound a blocked connect or write. This is a
// one-shot CLI process: the caller exits even if the OS has not returned yet.
fn local_runtime() -> Option<Runtime> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(collect(ApiClient::local()));
        })
        .ok()?;
    rx.recv_timeout(Duration::from_millis(1500)).ok().flatten()
}

pub(super) fn run(args: &[String]) -> io::Result<i32> {
    let json = match args {
        [] => false,
        [arg] if arg == "--json" => true,
        _ => {
            eprintln!("usage: apollo about [--json]");
            return Ok(2);
        }
    };
    let config = crate::config::Config::load();
    let runtime = local_runtime();
    let report = Report::new(
        config.config.update.channel.as_str(),
        !config.diagnostics.is_empty(),
        io::stdout()
            .is_terminal()
            .then(crossterm::terminal::size)
            .and_then(Result::ok),
        if runtime.is_some() {
            "Local"
        } else {
            "Offline"
        },
        runtime.unwrap_or_default(),
    );
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("{}", report.lines().join("\n"));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::client::ConnectionTarget;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn about_keeps_version_and_zero_counts_when_another_probe_stalls() {
        #[cfg(unix)]
        use interprocess::local_socket::traits::Listener as _;
        let path = std::env::temp_dir().join(format!("about-{}.sock", std::process::id()));
        let listener = crate::ipc::bind_private_local_listener(&path).unwrap();
        let server = std::thread::spawn(move || {
            let mut stalled = None;
            for method in ["ping", "session.snapshot", "agent.list"] {
                let mut stream = listener.accept().unwrap();
                let mut request = String::new();
                BufReader::new(&mut stream).read_line(&mut request).unwrap();
                let request: serde_json::Value = serde_json::from_str(&request).unwrap();
                assert_eq!(request["method"], method);
                let result = match method {
                    "ping" => {
                        serde_json::json!({"type":"pong", "version":"0.0.1", "protocol":crate::protocol::PROTOCOL_VERSION})
                    }
                    "session.snapshot" => {
                        stream.write_all(b"{\"private-canary\":").unwrap();
                        stalled = Some(stream);
                        continue;
                    }
                    _ => serde_json::json!({"type":"agent_list", "agents":[]}),
                };
                writeln!(
                    stream,
                    "{}",
                    serde_json::json!({"id":request["id"], "result":result})
                )
                .unwrap();
            }
            drop(stalled);
        });
        let runtime = collect(ApiClient::for_target(ConnectionTarget::SocketPath(
            path.clone(),
        )))
        .unwrap();
        let data = serde_json::to_value(runtime).unwrap();
        assert_eq!(data["version_mismatch"], true);
        assert_eq!(data["protocol_compatible"], true);
        assert_eq!(data["background_agents"], 0);
        assert!(data["panes"].is_null());
        assert!(!data.to_string().contains("private-canary"));
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
