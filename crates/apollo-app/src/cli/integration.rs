use apollo_agents::hooks::{self, Hook};
use apollo_agents::Agent;

use crate::integration::IntegrationStatusKind;

pub(super) fn run_integration_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_integration_help();
        return Ok(2);
    };

    match subcommand {
        "install" => integration_install(&args[1..]),
        "uninstall" => integration_uninstall(&args[1..]),
        "status" => integration_status(&args[1..]),
        "help" | "--help" | "-h" => {
            print_integration_help();
            Ok(0)
        }
        _ => {
            print_integration_help();
            Ok(2)
        }
    }
}

fn integration_status(args: &[String]) -> std::io::Result<i32> {
    let outdated_only = match args {
        [] => false,
        [flag] if flag == "--outdated-only" => true,
        _ => {
            eprintln!("usage: apollo integration status [--outdated-only]");
            return Ok(2);
        }
    };

    if outdated_only {
        crate::integration::print_outdated_update_notice();
        return Ok(0);
    }

    for (agent, hook) in crate::integration::hook_states()? {
        let note = if agent == Agent::Letta {
            " (experimental)"
        } else {
            ""
        };
        let state = describe_integration_state(&hook);
        println!("{}{note}: {state} ({})", hooks::name(agent), hook.path);
    }

    Ok(0)
}

fn describe_integration_state(hook: &Hook) -> String {
    let version = match hook.installed {
        Some(version) => format!("v{version}"),
        None => "legacy".to_string(),
    };
    match hook.state {
        IntegrationStatusKind::NotInstalled => "not installed".to_string(),
        IntegrationStatusKind::Current => format!("current ({version})"),
        IntegrationStatusKind::Outdated if hook.installed >= Some(hook.expected) => {
            format!("needs repair ({version})")
        }
        IntegrationStatusKind::Outdated => {
            format!("outdated ({version} < v{})", hook.expected)
        }
    }
}

fn integration_install(args: &[String]) -> std::io::Result<i32> {
    let Some(target) = parse_integration_target(args, "install")? else {
        return Ok(2);
    };

    match crate::integration::install(target) {
        Ok(messages) => {
            print_integration_messages(messages);
            Ok(0)
        }
        Err(err) => {
            eprintln!("{err}");
            Ok(1)
        }
    }
}

fn integration_uninstall(args: &[String]) -> std::io::Result<i32> {
    let Some(target) = parse_integration_target(args, "uninstall")? else {
        return Ok(2);
    };

    match crate::integration::uninstall(target) {
        Ok(messages) => {
            print_integration_messages(messages);
            Ok(0)
        }
        Err(err) => {
            eprintln!("{err}");
            Ok(1)
        }
    }
}

fn print_integration_messages(messages: Vec<String>) {
    for message in messages {
        println!("{message}");
    }
}

fn parse_integration_target(args: &[String], action: &str) -> std::io::Result<Option<Agent>> {
    let Some(target) = args.first().map(|arg| arg.as_str()) else {
        eprintln!(
            "usage: apollo integration {action} <{}>",
            targets().join("|")
        );
        return Ok(None);
    };
    if args.len() != 1 {
        eprintln!(
            "usage: apollo integration {action} <{}>",
            targets().join("|")
        );
        return Ok(None);
    }

    let parsed = crate::integration::agent_with_hook(target);
    if parsed.is_none() {
        eprintln!("unknown integration target: {target}");
        eprintln!("currently supported: {}", targets().join(", "));
    }
    Ok(parsed)
}

fn targets() -> Vec<&'static str> {
    hooks::AGENTS.map(hooks::name).to_vec()
}

fn print_integration_help() {
    eprintln!("apollo integration commands:");
    for action in ["install", "uninstall"] {
        for target in targets() {
            eprintln!("  apollo integration {action} {target}");
        }
    }
    eprintln!("  apollo integration status [--outdated-only]");
}
