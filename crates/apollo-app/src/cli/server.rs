use crate::api::schema::{EmptyParams, Method, Request};

pub(super) fn run_server_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        return server_start(false);
    };
    match subcommand {
        "--allow-unelevated-clients" if cfg!(windows) && args.len() == 1 => server_start(true),
        "stop" => server_stop(&args[1..]),
        "reload-config" => server_reload_config(&args[1..]),
        "help" | "--help" | "-h" => {
            print_server_help();
            Ok(0)
        }
        _ => {
            print_server_help();
            Ok(2)
        }
    }
}

/// Starts core, for a computer without a window.
fn server_start(all_programs: bool) -> std::io::Result<i32> {
    crate::core::start(all_programs)?;
    let core = crate::core::connect()?;
    println!(
        "apollo-core {} is running (session {})",
        core.hello()["version"].as_str().unwrap_or("?"),
        crate::session::display_name()
    );
    Ok(0)
}

fn server_stop(args: &[String]) -> std::io::Result<i32> {
    let there = super::target::is_remote();
    let all = match args {
        [] => false,
        [flag] if !there && flag == "--all" => true,
        _ => {
            eprintln!(
                "usage: apollo server stop{}",
                if there { "" } else { " [--all]" }
            );
            return Ok(2);
        }
    };
    if there {
        crate::core::sessions::stop_there()?;
        println!("Ended what Apollo ran there. apollo-core goes on.");
        return Ok(0);
    }
    stop_on_core(all)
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

fn print_server_help() {
    eprintln!("apollo server commands:");
    eprintln!("  apollo server                start apollo-core, for a computer without a window");
    #[cfg(windows)]
    eprintln!("  apollo server --allow-unelevated-clients  start an elevated apollo-core that ordinary programs of this account can use");
    eprintln!("  apollo server stop           end what Apollo runs in apollo-core");
    eprintln!("  apollo server stop --all     stop apollo-core with all that runs in it");
    eprintln!("  apollo server reload-config  read config.toml again in every window");
}
