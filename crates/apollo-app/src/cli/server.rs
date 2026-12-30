use super::projection::{self, ParseError};
use crate::api::schema::server::ServerLiveHandoffProjection;
use crate::api::schema::{EmptyParams, Method, Request, ServerLiveHandoffParams};

pub(super) fn run_server_command(args: &[String]) -> std::io::Result<Option<i32>> {
    if crate::core::enabled() {
        match args {
            [] => return server_start(false).map(Some),
            [flag] if cfg!(windows) && flag == "--allow-unelevated-clients" => {
                return server_start(true).map(Some);
            }
            _ => {}
        }
    }
    #[cfg(windows)]
    if args == ["--allow-unelevated-clients"] {
        crate::platform::allow_unelevated_clients();
        return Ok(None);
    }
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        return Ok(None);
    };

    match subcommand {
        "stop" => server_stop(&args[1..]).map(Some),
        "live-handoff" => server_live_handoff(&args[1..]).map(Some),
        "--handoff-import" => Ok(None),
        "reload-config" => server_reload_config(&args[1..]).map(Some),
        "agent-manifests" => server_agent_manifests(&args[1..]).map(Some),
        "update-agent-manifests" => server_update_agent_manifests(&args[1..]).map(Some),
        "reload-agent-manifests" => server_reload_agent_manifests(&args[1..]).map(Some),
        "help" | "--help" | "-h" => {
            print_server_help();
            Ok(Some(0))
        }
        _ => {
            print_server_help();
            Ok(Some(2))
        }
    }
}

/// Starts core, for a computer without a window.
fn server_start(all_programs: bool) -> std::io::Result<i32> {
    crate::core::start(all_programs)?;
    let core = crate::core::connect()?;
    // `apollo helper` starts here as soon as there is one.
    println!(
        "apollo-core {} is running (session {})",
        core.hello()["version"].as_str().unwrap_or("?"),
        crate::session::display_name()
    );
    Ok(0)
}

fn server_stop(args: &[String]) -> std::io::Result<i32> {
    let on_core = crate::core::enabled() && !super::target::is_remote();
    let all = match args {
        [] => false,
        [flag] if on_core && flag == "--all" => true,
        _ => {
            eprintln!(
                "usage: apollo server stop{}",
                if on_core { " [--all]" } else { "" }
            );
            return Ok(2);
        }
    };

    if super::target::is_remote() {
        return super::send_ok_request(Method::ServerStop(EmptyParams::default()));
    }
    if on_core {
        return stop_on_core(all);
    }

    match crate::session::stop_active_server() {
        Ok(()) => Ok(0),
        Err(err) => {
            eprintln!("{err}");
            Ok(1)
        }
    }
}

fn stop_on_core(all: bool) -> std::io::Result<i32> {
    let running = crate::core::sessions::Running::open(None)?;
    if all {
        let others = running.others()?;
        if !others.is_empty() {
            eprintln!("Other programs run in this apollo-core. They end too:");
            for terminal in &others {
                eprintln!("  {terminal}");
            }
            if !go_on()? {
                eprintln!("Nothing was stopped.");
                return Ok(1);
            }
        }
    }
    print_others_live_on(&crate::session::display_name(), running.stop(all)?);
    Ok(0)
}

/// Asks a person. Nobody can answer in a script, where `--all` says it already.
fn go_on() -> std::io::Result<bool> {
    use std::io::{IsTerminal, Write};
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return Ok(true);
    }
    eprint!("Stop them? [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

/// Says why core goes on after a stop of the session, if it does.
pub(super) fn print_others_live_on(session: &str, terminals: usize) {
    if terminals > 0 {
        let s = if terminals == 1 { "" } else { "s" };
        let option = if session == crate::session::DEFAULT_SESSION_NAME {
            String::new()
        } else {
            format!("--session {session} ")
        };
        eprintln!(
            "apollo-core goes on for {terminals} terminal{s} of other programs; `apollo {option}server stop --all` ends them too"
        );
    }
}

fn server_reload_config(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: apollo server reload-config");
        return Ok(2);
    }

    super::print_response(&super::send_request(&Request {
        id: "cli:server:reload-config".into(),
        method: Method::ServerReloadConfig(EmptyParams::default()),
    })?)
}

fn server_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            eprintln!("usage: apollo server agent-manifests [--json]");
            return Ok(2);
        }
    };

    let response = super::send_request(&Request {
        id: "cli:server:agent-manifests".into(),
        method: Method::ServerAgentManifests(EmptyParams::default()),
    })?;
    if json || response.get("error").is_some() {
        return super::print_response(&response);
    }

    print_agent_manifest_status(&response);
    Ok(0)
}

fn server_reload_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: apollo server reload-agent-manifests");
        return Ok(2);
    }

    super::print_response(&super::send_request(&Request {
        id: "cli:server:reload-agent-manifests".into(),
        method: Method::ServerReloadAgentManifests(EmptyParams::default()),
    })?)
}

fn server_update_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            eprintln!("usage: apollo server update-agent-manifests [--json]");
            return Ok(2);
        }
    };

    let response = match update_agent_manifest_status(super::send_request, || {
        crate::detect::manifest_update::check_and_update().map(|_| ())
    })? {
        Ok(response) => response,
        Err(err) => {
            if json {
                return super::print_response(&agent_manifest_update_error_response(&err));
            }
            eprintln!("failed to update agent detection manifests: {err}");
            return Ok(1);
        }
    };
    if json || response.get("error").is_some() {
        return super::print_response(&response);
    }

    print_agent_manifest_status(&response);
    Ok(0)
}

fn update_agent_manifest_status(
    mut send_request: impl FnMut(&Request) -> std::io::Result<serde_json::Value>,
    update_manifests: impl FnOnce() -> Result<(), String>,
) -> std::io::Result<Result<serde_json::Value, String>> {
    if let Err(err) = update_manifests() {
        return Ok(Err(err));
    }

    let reload_response = send_request(&Request {
        id: "cli:server:reload-agent-manifests".into(),
        method: Method::ServerReloadAgentManifests(EmptyParams::default()),
    })?;
    if reload_response.get("error").is_some() {
        return Ok(Ok(reload_response));
    }

    send_request(&Request {
        id: "cli:server:agent-manifests".into(),
        method: Method::ServerAgentManifests(EmptyParams::default()),
    })
    .map(Ok)
}

fn agent_manifest_update_error_response(err: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "cli:server:update-agent-manifests",
        "error": {
            "code": "agent_manifest_update_failed",
            "message": err,
        }
    })
}

fn print_agent_manifest_status(response: &serde_json::Value) {
    let result = &response["result"];
    let last_check = result["last_check_unix"]
        .as_u64()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "never".to_string());
    let last_result = result["last_result"].as_str().unwrap_or("not checked");
    println!("last check: {last_check}");
    println!("result: {last_result}");
    println!();

    let Some(manifests) = result["manifests"].as_array() else {
        return;
    };
    for manifest in manifests {
        let agent = manifest["agent"].as_str().unwrap_or("-");
        let source = manifest["source_kind"].as_str().unwrap_or("-");
        let active_version = manifest["active_version"].as_str().unwrap_or("-");
        let remote_version = manifest["cached_remote_version"].as_str().unwrap_or("-");
        let remote_result = manifest["remote_update_result"]
            .as_str()
            .unwrap_or("not checked");
        let local_override_shadowing_remote = manifest["local_override_shadowing_remote"]
            .as_bool()
            .unwrap_or(false);
        let marker = if local_override_shadowing_remote {
            "!"
        } else if manifest["remote_update_error"].as_str().is_some() {
            "x"
        } else {
            " "
        };
        println!(
            "{marker} {agent:<9} {source:<14} active {active_version:<14} remote {remote_version:<14} {remote_result}"
        );
        if let Some(error) = manifest["remote_update_error"].as_str() {
            println!("  {error}");
        } else if local_override_shadowing_remote {
            println!("  local override shadows cached remote rules");
        } else if let Some(warning) = manifest["warning"].as_str() {
            println!("  {warning}");
        }
    }
}

pub(super) fn live_handoff_command() -> clap::Command {
    projection::command("live-handoff", ServerLiveHandoffProjection::arguments())
        .about("Hand off live panes to a new local server")
        .hide(true)
}

fn server_live_handoff(args: &[String]) -> std::io::Result<i32> {
    let params = match parse_live_handoff_params(args) {
        Ok(params) => params,
        Err(ParseError::Clap(error)) => return super::print_clap_error(&error),
        Err(ParseError::Usage(message)) => {
            eprintln!("{message}");
            return Ok(2);
        }
        Err(ParseError::Io(error)) => return Err(error),
    };

    // Live handoff is itself a protocol-mismatch recovery path, so it must
    // reach the running server without the normal CLI compatibility guard.
    let response = super::send_request_unchecked(&Request {
        id: "cli:server:live-handoff".into(),
        method: Method::ServerLiveHandoff(params),
    })?;
    if response.get("error").is_some() {
        let rendered = serde_json::to_string(&response).unwrap_or_else(|err| {
            format!(
                "{{\"error\":{{\"code\":\"render_failed\",\"message\":\"failed to render error response: {err}\"}}}}"
            )
        });
        eprintln!("{rendered}");
        return Ok(1);
    }

    eprintln!(
        "live handoff complete; server log: {}",
        crate::session::data_dir()
            .join("apollo-server.log")
            .display()
    );
    Ok(0)
}

/// True when `server live-handoff <args>` would send a handoff request;
/// help and usage errors only print and exit.
pub(super) fn live_handoff_would_run(args: &[String]) -> bool {
    parse_live_handoff_params(args).is_ok()
}

fn parse_live_handoff_params(args: &[String]) -> Result<ServerLiveHandoffParams, ParseError> {
    projection::parse(
        live_handoff_command().bin_name("apollo server live-handoff"),
        args,
        ServerLiveHandoffProjection::from_matches,
    )
}

fn print_server_help() {
    eprintln!("apollo server commands:");
    if crate::core::enabled() {
        eprintln!(
            "  apollo server                start apollo-core, for a computer without a window"
        );
        #[cfg(windows)]
        eprintln!("  apollo server --allow-unelevated-clients  start an elevated apollo-core that ordinary programs of this account can use");
        eprintln!("  apollo server stop           end what Apollo runs in apollo-core");
        eprintln!("  apollo server stop --all     stop apollo-core with all that runs in it");
        eprintln!("  apollo server reload-config  read config.toml again in every window");
        eprintln!("  apollo server agent-manifests [--json]  show agent detection manifest status");
        eprintln!("  apollo server update-agent-manifests [--json]  fetch and reload agent detection manifests");
        eprintln!("  apollo server reload-agent-manifests  reload agent detection manifests in every window");
        return;
    }
    eprintln!("  apollo server                run as headless server");
    #[cfg(windows)]
    eprintln!("  apollo server --allow-unelevated-clients  allow ordinary same-account clients to control an elevated server");
    eprintln!("  apollo server stop           stop the running server via the API socket");
    eprintln!("  apollo server live-handoff   hand off live panes to a new local server");
    eprintln!("  apollo server reload-config  reload config.toml in the running server");
    eprintln!("  apollo server agent-manifests [--json]  show agent detection manifest status");
    eprintln!("  apollo server update-agent-manifests [--json]  fetch and reload agent detection manifests");
    eprintln!("  apollo server reload-agent-manifests  reload agent detection manifests in the running server");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_agent_manifest_status_fetches_reloads_then_reads_status() {
        let mut methods = Vec::new();
        let response = update_agent_manifest_status(
            |request| {
                methods.push(request.method.clone());
                match &request.method {
                    Method::ServerReloadAgentManifests(_) => Ok(serde_json::json!({
                        "id": request.id,
                        "result": { "type": "agent_manifest_reload", "manifests": [] }
                    })),
                    Method::ServerAgentManifests(_) => Ok(serde_json::json!({
                        "id": request.id,
                        "result": {
                            "type": "agent_manifest_status",
                            "last_result": "checked",
                            "manifests": []
                        }
                    })),
                    _ => panic!("unexpected request"),
                }
            },
            || Ok(()),
        )
        .unwrap()
        .unwrap();

        assert_eq!(response["result"]["type"], "agent_manifest_status");
        assert_eq!(
            methods,
            vec![
                Method::ServerReloadAgentManifests(EmptyParams::default()),
                Method::ServerAgentManifests(EmptyParams::default())
            ]
        );
    }

    #[test]
    fn update_agent_manifest_status_skips_server_when_fetch_fails() {
        let response = update_agent_manifest_status(
            |_request| panic!("server should not be called after fetch failure"),
            || Err("network unavailable".to_string()),
        )
        .unwrap();

        assert_eq!(response, Err("network unavailable".to_string()));
        assert_eq!(
            agent_manifest_update_error_response("network unavailable")["error"]["code"],
            "agent_manifest_update_failed"
        );
    }

    #[test]
    fn update_agent_manifest_status_stops_after_reload_error() {
        let mut methods = Vec::new();
        let response = update_agent_manifest_status(
            |request| {
                methods.push(request.method.clone());
                Ok(serde_json::json!({
                    "id": request.id,
                    "error": {
                        "code": "reload_failed",
                        "message": "reload failed"
                    }
                }))
            },
            || Ok(()),
        )
        .unwrap()
        .unwrap();

        assert_eq!(response["error"]["code"], "reload_failed");
        assert_eq!(
            methods,
            vec![Method::ServerReloadAgentManifests(EmptyParams::default())]
        );
    }

    #[test]
    fn live_handoff_projection_preserves_defaults_and_stays_hidden() {
        assert_eq!(
            serde_json::to_value(parse_live_handoff_params(&[]).unwrap()).unwrap(),
            serde_json::json!({})
        );
        assert!(live_handoff_command().is_hide_set());
        let args = vec!["--help".into()];
        assert!(
            matches!(parse_live_handoff_params(&args), Err(ParseError::Clap(error)) if error.exit_code() == 0)
        );
        for values in [
            vec!["--expected-protocol", "bad"],
            vec!["--expected-protocol", "4294967296"],
            vec!["--import-exe"],
            vec!["--other", "value"],
        ] {
            let args = values.into_iter().map(String::from).collect::<Vec<_>>();
            assert!(parse_live_handoff_params(&args).is_err());
        }
    }

    #[test]
    fn live_handoff_params_parse_remote_update_fields() {
        let args = vec![
            "--import-exe".to_string(),
            "/home/me/.local/bin/apollo".to_string(),
            "--expected-protocol=9".to_string(),
            "--expected-version".to_string(),
            "0.6.2".to_string(),
        ];

        let params = parse_live_handoff_params(&args).expect("params");

        assert_eq!(
            params.import_exe.as_deref(),
            Some("/home/me/.local/bin/apollo")
        );
        assert_eq!(params.expected_protocol, Some(9));
        assert_eq!(params.expected_version.as_deref(), Some("0.6.2"));
    }
}
