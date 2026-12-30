use serde::Serialize;

use crate::api;
use crate::api::client::ApiClientError;

pub(super) fn run_status_command(args: &[String]) -> std::io::Result<i32> {
    let Some((scope, json)) = parse_status_args(args) else {
        return Ok(2);
    };

    match scope {
        StatusScope::Full => print_full_status(json),
        StatusScope::Server => print_server_status(json),
        StatusScope::Client => {
            print_client_status(json)?;
            Ok(0)
        }
        StatusScope::Help => {
            print_status_help();
            Ok(0)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusScope {
    Full,
    Server,
    Client,
    Help,
}

fn parse_status_args(args: &[String]) -> Option<(StatusScope, bool)> {
    match args.first().map(|arg| arg.as_str()) {
        None => Some((StatusScope::Full, false)),
        Some("--json") if args.len() == 1 => Some((StatusScope::Full, true)),
        Some("server") => {
            parse_status_scope_args(args, StatusScope::Server, "apollo status server [--json]")
        }
        Some("client") => {
            parse_status_scope_args(args, StatusScope::Client, "apollo status client [--json]")
        }
        Some("help" | "--help" | "-h") => {
            if args.len() > 1 {
                print_status_help();
                return None;
            }
            Some((StatusScope::Help, false))
        }
        Some(_) => {
            print_status_help();
            None
        }
    }
}

fn parse_status_scope_args(
    args: &[String],
    scope: StatusScope,
    usage: &str,
) -> Option<(StatusScope, bool)> {
    match args.get(1).map(|arg| arg.as_str()) {
        None => Some((scope, false)),
        Some("--json") if args.len() == 2 => Some((scope, true)),
        _ => {
            eprintln!("usage: {usage}");
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ServerRuntimeStatus {
    Running {
        version: Option<String>,
        protocol: Option<u32>,
        capabilities: Option<crate::api::schema::ServerCapabilities>,
    },
    NotRunning,
}

fn print_full_status(json: bool) -> std::io::Result<i32> {
    let server = read_server_status()?;

    if json {
        print_json(&FullStatusJson {
            client: client_status_json(),
            update: UpdateStatusJson {
                restart_needed: server.restart_needed,
                server_binary_stale: server.server_binary_stale,
            },
            server,
        })?;
        return Ok(0);
    }

    println!("client:");
    println!("  version: {}", crate::build_info::version());
    println!(
        "  channel: {}",
        crate::config::Config::load().config.update.channel.as_str()
    );
    println!("  protocol: {}", client_protocol());
    println!(
        "  endpoint_protocol_generation: {}",
        crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION
    );
    println!();
    println!("server:");
    print_server_status_body(&server, "  ");
    println!();
    println!("update:");
    println!("  restart_needed: {}", yes_label(server.restart_needed));
    println!(
        "  server_binary_stale: {}",
        yes_label(server.server_binary_stale)
    );

    Ok(0)
}

fn print_server_status(json: bool) -> std::io::Result<i32> {
    let server = read_server_status()?;
    if json {
        print_json(&server)?;
        return Ok(0);
    }
    print_server_status_body(&server, "");
    Ok(0)
}

fn print_client_status(json: bool) -> std::io::Result<()> {
    if json {
        print_json(&client_status_json())?;
        return Ok(());
    }

    println!("version: {}", crate::build_info::version());
    println!(
        "channel: {}",
        crate::config::Config::load().config.update.channel.as_str()
    );
    println!("protocol: {}", client_protocol());
    println!(
        "endpoint_protocol_generation: {}",
        crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION
    );
    println!("binary: {}", current_exe_label());
    Ok(())
}

fn print_server_status_body(server: &ServerStatusJson, indent: &str) {
    if server.running {
        println!("{indent}status: running");
        println!(
            "{indent}version: {}",
            option_label(server.version.as_deref())
        );
        println!(
            "{indent}endpoint_compatible: {}",
            yes_label(server.endpoint_compatible)
        );
        println!(
            "{indent}private_protocol: {}",
            protocol_label(server.protocol)
        );
        println!(
            "{indent}private_protocol_compatible: {}",
            yes_label(server.compatible)
        );
    } else {
        println!("{indent}status: not running");
    }
    println!("{indent}socket: {}", option_label(Some(&server.socket)));
}

fn read_server_status() -> std::io::Result<ServerStatusJson> {
    if super::target::is_remote() {
        let status = crate::core::sessions::status_there()?;
        let mut json = core_status_json(&status);
        json.socket = super::target::socket_label();
        json.session = super::target::remote_identity().map(|(_, session)| session);
        json.server_binary_stale = None;
        return Ok(json);
    }
    if !crate::core::in_use() {
        return Ok(server_status_json(&read_server_runtime_status()?));
    }
    match crate::core::sessions::status() {
        Ok(Ok(status)) => Ok(core_status_json(&status)),
        Ok(Err(socket)) => Ok(stopped_status_json(socket.unwrap_or_default())),
        Err(error) if error.kind == "missing" => {
            eprintln!("{}: {error}", env!("CARGO_BIN_NAME"));
            Ok(stopped_status_json(String::new()))
        }
        Err(error) => Err(error.into()),
    }
}

/// The protocol this program speaks with what keeps the terminals.
fn client_protocol() -> u32 {
    if crate::core::in_use() {
        crate::core::GENERATION
    } else {
        crate::protocol::PROTOCOL_VERSION
    }
}

/// Core in the words that scripts know from the server. The parts that only the server had say
/// what is true now: each window draws by itself, so there is no interest in a surface to tell.
fn core_status_json(status: &crate::core::sessions::Status) -> ServerStatusJson {
    let hello = status.hello.as_ref();
    let has = |list: &str, name: &str| {
        let list = hello.and_then(|hello| hello[list].as_array());
        list.is_some_and(|list| list.iter().any(|known| known == name))
    };
    let compatible = hello.is_some();
    let generation = hello
        .and_then(|hello| hello["generation"].as_u64())
        .and_then(|generation| generation.try_into().ok());
    ServerStatusJson {
        status: "running",
        running: true,
        version: status.version.clone(),
        protocol: generation,
        capabilities: hello.map(|_| ServerCapabilitiesJson {
            live_handoff: has("methods", "server.restart"),
            detached_server_daemon: true,
            endpoint_protocol_generation: generation,
            surface_interest: false,
            health_check: has("features", "events"),
            ssh_agent_registration: has("methods", "ssh_agent.register"),
        }),
        compatible: Some(compatible),
        endpoint_compatible: Some(compatible),
        socket: status.socket.clone().unwrap_or_default(),
        session: crate::session::active_name(),
        restart_needed: Some(!compatible),
        server_binary_stale: Some(status.replaced),
    }
}

fn stopped_status_json(socket: String) -> ServerStatusJson {
    ServerStatusJson {
        status: "not_running",
        running: false,
        version: None,
        protocol: None,
        capabilities: None,
        compatible: None,
        endpoint_compatible: None,
        socket,
        session: crate::session::active_name(),
        restart_needed: Some(false),
        server_binary_stale: Some(false),
    }
}

fn read_server_runtime_status() -> std::io::Result<ServerRuntimeStatus> {
    match super::target::api_client()?.status() {
        Ok(status) => Ok(ServerRuntimeStatus::Running {
            version: status.version,
            protocol: status.protocol,
            capabilities: status.capabilities,
        }),
        Err(err) if super::target::is_remote() => Err(super::target::remote_error(
            super::api_client_error_to_io(err),
        )),
        Err(ApiClientError::Io(err)) if super::server_not_running_error(&err) => {
            Ok(ServerRuntimeStatus::NotRunning)
        }
        Err(err) => Err(super::api_client_error_to_io(err)),
    }
}

fn option_label(value: Option<&str>) -> &str {
    value.filter(|value| !value.is_empty()).unwrap_or("unknown")
}

fn protocol_label(protocol: Option<u32>) -> String {
    protocol
        .map(|value| value.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

fn yes_label(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
}

#[derive(Serialize)]
struct FullStatusJson {
    client: ClientStatusJson,
    server: ServerStatusJson,
    update: UpdateStatusJson,
}

#[derive(Serialize)]
struct ClientStatusJson {
    version: String,
    channel: &'static str,
    protocol: u32,
    endpoint_protocol_generation: u32,
    endpoint_capabilities: Vec<&'static str>,
    remote_host_bridge: bool,
    remote_bridge_idle_timeout: bool,
    /// Whether a window on another computer can use this one.
    core_found: bool,
    binary: String,
    session: Option<String>,
}

#[derive(Serialize)]
struct ServerStatusJson {
    status: &'static str,
    running: bool,
    version: Option<String>,
    protocol: Option<u32>,
    capabilities: Option<ServerCapabilitiesJson>,
    compatible: Option<bool>,
    endpoint_compatible: Option<bool>,
    socket: String,
    session: Option<String>,
    restart_needed: Option<bool>,
    server_binary_stale: Option<bool>,
}

#[derive(Serialize)]
struct ServerCapabilitiesJson {
    live_handoff: bool,
    detached_server_daemon: bool,
    endpoint_protocol_generation: Option<u32>,
    surface_interest: bool,
    health_check: bool,
    /// Whether programs get the SSH agent of whoever is signed in.
    ssh_agent_registration: bool,
}

#[derive(Serialize)]
struct UpdateStatusJson {
    restart_needed: Option<bool>,
    server_binary_stale: Option<bool>,
}

fn client_status_json() -> ClientStatusJson {
    ClientStatusJson {
        version: crate::build_info::version(),
        channel: crate::config::Config::load().config.update.channel.as_str(),
        protocol: client_protocol(),
        endpoint_protocol_generation: crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION,
        endpoint_capabilities: vec![
            crate::protocol::endpoint::SURFACE_INTEREST_CAPABILITY,
            crate::protocol::endpoint::PRESENTATION_EFFECTS_FENCE_CAPABILITY,
            crate::protocol::endpoint::HEALTH_CHECK_CAPABILITY,
        ],
        remote_host_bridge: true,
        remote_bridge_idle_timeout: crate::platform::REMOTE_BRIDGE_IDLE_TIMEOUT_SUPPORTED,
        core_found: crate::core::find().is_some(),
        binary: current_exe_label(),
        session: crate::session::active_name(),
    }
}

fn server_status_json(server: &ServerRuntimeStatus) -> ServerStatusJson {
    let mut status = match server {
        ServerRuntimeStatus::Running {
            version,
            protocol,
            capabilities,
        } => ServerStatusJson {
            status: "running",
            running: true,
            version: version.clone(),
            protocol: *protocol,
            capabilities: capabilities
                .as_ref()
                .map(|capabilities| ServerCapabilitiesJson {
                    live_handoff: capabilities.live_handoff,
                    detached_server_daemon: capabilities.detached_server_daemon,
                    endpoint_protocol_generation: capabilities.endpoint_protocol_generation,
                    surface_interest: capabilities.surface_interest,
                    health_check: capabilities.health_check,
                    ssh_agent_registration: false,
                }),
            compatible: protocol.map(|value| value == crate::protocol::PROTOCOL_VERSION),
            endpoint_compatible: capabilities.as_ref().and_then(|capabilities| {
                capabilities.endpoint_protocol_generation.map(|generation| {
                    generation == crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION
                })
            }),
            socket: api::socket_path().display().to_string(),
            session: crate::session::active_name(),
            restart_needed: restart_needed_bool(server),
            server_binary_stale: server_binary_stale_bool(server),
        },
        ServerRuntimeStatus::NotRunning => {
            stopped_status_json(api::socket_path().display().to_string())
        }
    };
    if let Some((_, session)) = super::target::remote_identity() {
        status.socket = super::target::socket_label();
        status.session = Some(session);
        status.server_binary_stale = None;
    }
    status
}

fn restart_needed_bool(server: &ServerRuntimeStatus) -> Option<bool> {
    match server {
        ServerRuntimeStatus::Running { capabilities, .. } => Some(
            capabilities
                .as_ref()
                .and_then(|value| value.endpoint_protocol_generation)
                != Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
        ),
        ServerRuntimeStatus::NotRunning => Some(false),
    }
}

fn server_binary_stale_bool(server: &ServerRuntimeStatus) -> Option<bool> {
    match server {
        ServerRuntimeStatus::Running { version, .. } => version
            .as_deref()
            .map(|version| version != crate::build_info::version()),
        ServerRuntimeStatus::NotRunning => Some(false),
    }
}

fn print_json(value: &impl Serialize) -> std::io::Result<()> {
    println!("{}", serde_json::to_string(value)?);
    Ok(())
}

fn current_exe_label() -> String {
    std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|err| format!("unknown ({err})"))
}

fn print_status_help() {
    eprintln!("apollo status commands:");
    eprintln!("  apollo status [--json]         show local client and running server status");
    eprintln!("  apollo status server [--json]  show running server status");
    eprintln!("  apollo status client [--json]  show local client binary status");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running_server(
        version: Option<&str>,
        endpoint_generation: Option<u32>,
    ) -> ServerRuntimeStatus {
        ServerRuntimeStatus::Running {
            version: version.map(str::to_owned),
            protocol: Some(crate::protocol::PROTOCOL_VERSION),
            capabilities: Some(crate::api::schema::ServerCapabilities {
                live_handoff: true,
                detached_server_daemon: true,
                endpoint_protocol_generation: endpoint_generation,
                surface_interest: true,
                health_check: true,
            }),
        }
    }

    #[test]
    fn core_answers_in_the_fields_of_the_server() {
        let status = |hello| crate::core::sessions::Status {
            version: Some("0.1.0".into()),
            socket: Some("/run/default.sock".into()),
            hello,
            replaced: false,
        };
        let hello = serde_json::json!({"generation": 1, "features": ["events"],
            "methods": ["server.restart", "ssh_agent.register"]});
        let fields = |value: &serde_json::Value| {
            let object = value.as_object().unwrap();
            object.keys().cloned().collect::<Vec<_>>()
        };
        let today =
            serde_json::to_value(server_status_json(&running_server(Some("1"), Some(1)))).unwrap();
        let core = serde_json::to_value(core_status_json(&status(Some(hello)))).unwrap();
        assert_eq!(fields(&core), fields(&today));
        assert_eq!(
            fields(&core["capabilities"]),
            fields(&today["capabilities"])
        );
        assert_eq!(core["protocol"], 1);
        assert_eq!(core["compatible"], true);
        assert_eq!(core["capabilities"]["ssh_agent_registration"], true);

        let old = serde_json::to_value(core_status_json(&status(None))).unwrap();
        assert_eq!(old["running"], true);
        assert_eq!(old["endpoint_compatible"], false);
        assert_eq!(old["restart_needed"], true);
    }

    #[test]
    fn stale_compatible_server_does_not_require_restart() {
        let server = running_server(
            Some("0.0.0-old"),
            Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
        );

        assert_eq!(restart_needed_bool(&server), Some(false));
        assert_eq!(server_binary_stale_bool(&server), Some(true));
    }

    #[test]
    fn server_without_endpoint_baseline_requires_restart() {
        let server = running_server(Some(crate::build_info::version().as_str()), None);

        assert_eq!(restart_needed_bool(&server), Some(true));
        assert_eq!(server_binary_stale_bool(&server), Some(false));
    }
}
