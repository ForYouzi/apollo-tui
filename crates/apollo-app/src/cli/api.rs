const API_SCHEMA_JSON: &str = include_str!("../../../../schema/apollo-api.schema.json");

use std::io::{BufRead, Write};

use crate::api::schema::{EmptyParams, Method, Request};

const CALL_USAGE: &str = "usage: apollo api call <method> [json]";
const SUBSCRIBE_USAGE: &str = "usage: apollo api subscribe [json]";

pub(super) fn run_api_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(String::as_str) else {
        print_api_help();
        return Ok(2);
    };

    match subcommand {
        "schema" => api_schema(&args[1..]),
        "snapshot" => api_snapshot(&args[1..]),
        "call" => api_call(&args[1..]),
        "subscribe" => api_subscribe(&args[1..]),
        "help" | "--help" | "-h" => {
            print_api_help();
            Ok(0)
        }
        _ => {
            print_api_help();
            Ok(2)
        }
    }
}

fn api_schema(args: &[String]) -> std::io::Result<i32> {
    match args {
        [] => {
            print!("{}", schema_summary_text()?);
        }
        [flag] if flag == "--json" => {
            print!("{API_SCHEMA_JSON}");
        }
        [flag, path] if flag == "--output" => {
            write_schema_file(std::path::Path::new(path))?;
            println!("wrote API schema to {path}");
        }
        [flag] if flag == "--output" => {
            eprintln!("missing value for --output");
            return Ok(2);
        }
        [flag] if matches!(flag.as_str(), "help" | "--help" | "-h") => {
            print_api_schema_help();
        }
        [other] if other.starts_with('-') => {
            eprintln!("unknown option: {other}");
            return Ok(2);
        }
        _ => {
            print_api_schema_help();
            return Ok(2);
        }
    }
    Ok(0)
}

fn api_snapshot(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: apollo api snapshot");
        return Ok(2);
    }

    super::print_response(&super::send_request(&Request {
        id: "cli:api:snapshot".into(),
        method: Method::SessionSnapshot(EmptyParams::default()),
    })?)
}

/// Methods that no command runs: a window sends the first to its own state, and the import asks the
/// old server with the other.
const INNER: [&str; 2] = ["client_shell.surface.set", "ping"];

/// Who answers a method.
#[derive(Debug, PartialEq, Eq)]
enum Answers {
    Api,
    /// More than the state of one process.
    Stop,
    Stream,
    Nobody,
}

fn who_answers(method: &str) -> Answers {
    match method {
        "events.subscribe" => Answers::Stream,
        "server.stop" => Answers::Stop,
        method if INNER.contains(&method) => Answers::Nobody,
        method if !Method::OPERATIONS.iter().any(|known| known.name == method) => Answers::Nobody,
        _ => Answers::Api,
    }
}

/// The methods that `api call` takes.
pub(super) fn callable_methods() -> Vec<&'static str> {
    let names = Method::OPERATIONS.iter().map(|known| known.name);
    names.filter(|name| matches!(who_answers(name), Answers::Api | Answers::Stop)).collect()
}

/// The parameters on the command line; none is an empty object.
fn parse_params(text: Option<&String>) -> Result<serde_json::Value, serde_json::Error> {
    text.map_or_else(
        || Ok(serde_json::json!({})),
        |text| serde_json::from_str(text),
    )
}

/// Ctrl+C is how these commands often end. A process that a signal kills would leave the folder
/// of its engine behind.
fn exit_on_a_signal() {
    const INTERRUPTED: i32 = 130;
    if ctrlc::set_handler(|| std::process::exit(INTERRUPTED)).is_err() {
        tracing::debug!("no handler for ctrl+c");
    }
}

/// Ends what Apollo runs in the session, here or on the machine that was named.
fn stop_session() -> Result<(), crate::core::CoreError> {
    if super::target::is_remote() {
        return crate::core::sessions::stop_there();
    }
    let others = crate::core::sessions::Running::open(None)?.stop(false)?;
    super::server::print_others_live_on(&crate::session::display_name(), others);
    Ok(())
}

fn api_call(args: &[String]) -> std::io::Result<i32> {
    let (method, params) = match args {
        [flag] if matches!(flag.as_str(), "help" | "--help" | "-h") => {
            eprintln!("{CALL_USAGE}");
            return Ok(0);
        }
        [method, rest @ ..] if !method.starts_with('-') && rest.len() <= 1 => {
            (method.as_str(), rest.first())
        }
        _ => {
            eprintln!("{CALL_USAGE}");
            return Ok(2);
        }
    };
    let params = match parse_params(params) {
        Ok(params) => params,
        Err(error) => {
            eprintln!("the parameters are not JSON: {error}");
            return Ok(2);
        }
    };
    const ID: &str = "cli:api:call";
    const NO_SUCH_PARAMETERS: &str =
        "invalid request: method or parameters do not match the API schema";
    let refuse = |code: &str, message: &str| {
        let error = serde_json::json!({"code": code, "message": message});
        super::print_response(&serde_json::json!({"id": ID, "error": error}))
    };
    match who_answers(method) {
        Answers::Stream => {
            eprintln!("{SUBSCRIBE_USAGE}");
            Ok(2)
        }
        // An empty list would do for the parameters too, and this ends everything.
        Answers::Stop if !params.is_object() => refuse("invalid_request", NO_SUCH_PARAMETERS),
        Answers::Stop => match stop_session() {
            Ok(()) => {
                super::print_response(&serde_json::json!({"id": ID, "result": {"type": "ok"}}))
            }
            Err(error) => refuse("server_stop_failed", &error.to_string()),
        },
        Answers::Nobody => refuse("unknown_method", &format!("unknown method: {method}")),
        Answers::Api => {
            exit_on_a_signal();
            super::print_response(&super::send_json(
                &serde_json::json!({"id": ID, "method": method, "params": params}),
            )?)
        }
    }
}

fn api_subscribe(args: &[String]) -> std::io::Result<i32> {
    let params = match args {
        [flag] if matches!(flag.as_str(), "help" | "--help" | "-h") => {
            eprintln!("{SUBSCRIBE_USAGE}");
            return Ok(0);
        }
        [] => every_event()?,
        [text] if !text.starts_with('-') => match parse_params(Some(text)) {
            Ok(params) => params,
            Err(error) => {
                eprintln!("the parameters are not JSON: {error}");
                return Ok(2);
            }
        },
        _ => {
            eprintln!("{SUBSCRIBE_USAGE}");
            return Ok(2);
        }
    };
    const ID: &str = "cli:api:subscribe";
    exit_on_a_signal();
    let mut lines = super::open_stream(
        &serde_json::json!({"id": ID, "method": "events.subscribe", "params": params}),
    )?;
    crate::platform::exit_when_output_closes()?;
    let mut output = std::io::stdout();
    let mut line = String::new();
    loop {
        line.clear();
        if lines.read_line(&mut line)? == 0 {
            eprintln!("the events ended");
            return Ok(1);
        }
        if is_error(&line) {
            eprint!("{line}");
            return Ok(1);
        }
        if output
            .write_all(line.as_bytes())
            .and_then(|()| output.flush())
            .is_err()
        {
            return Ok(0);
        }
    }
}

fn is_error(line: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Reply {
        error: Option<serde::de::IgnoredAny>,
    }
    serde_json::from_str::<Reply>(line).is_ok_and(|reply| reply.error.is_some())
}

/// Subscribes to every kind of event that needs no more than its name.
fn every_event() -> std::io::Result<serde_json::Value> {
    let schema: serde_json::Value = serde_json::from_str(API_SCHEMA_JSON)?;
    let kinds = &schema["schemas"]["request"]["$defs"]["Subscription"]["oneOf"];
    let subscriptions: Vec<_> = kinds
        .as_array()
        .into_iter()
        .flatten()
        .filter(|kind| kind["required"] == serde_json::json!(["type"]))
        .map(|kind| serde_json::json!({"type": kind["properties"]["type"]["const"]}))
        .collect();
    Ok(serde_json::json!({"subscriptions": subscriptions}))
}

fn write_schema_file(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::write(path, API_SCHEMA_JSON)
}

fn schema_summary_text() -> std::io::Result<String> {
    let value: serde_json::Value = serde_json::from_str(API_SCHEMA_JSON)?;
    let protocol = value
        .get("protocol")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| std::io::Error::other("API schema is missing protocol"))?;
    let schema_version = value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| std::io::Error::other("API schema is missing schema_version"))?;
    let mut schemas: Vec<&str> = value
        .get("schemas")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| std::io::Error::other("API schema is missing schemas"))?
        .keys()
        .map(String::as_str)
        .collect();
    schemas.sort();

    Ok(format!(
        "Apollo API schema\nprotocol: {}\nschema_version: {}\nschemas: {}\n\nUse `apollo api schema --json` to print the full schema.\nUse `apollo api schema --output PATH` to write it to a file.\n",
        protocol,
        schema_version,
        schemas.join(", ")
    ))
}

fn print_api_help() {
    eprintln!("apollo api commands:");
    eprintln!("  apollo api snapshot");
    eprintln!("  apollo api call <method> [json]");
    eprintln!("  apollo api subscribe [json]");
    eprintln!("  apollo api schema [--json | --output PATH]");
}

fn print_api_schema_help() {
    eprintln!("usage: apollo api schema [--json | --output PATH]");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_method_of_the_schema_has_somebody_to_answer_it() {
        for operation in Method::OPERATIONS {
            let name = operation.name;
            let who = match name {
                "events.subscribe" => Answers::Stream,
                "server.stop" => Answers::Stop,
                name if INNER.contains(&name) => Answers::Nobody,
                _ => Answers::Api,
            };
            assert_eq!(who_answers(name), who, "{name}");
        }
        let list = include_str!("../../../../schema/apollo-methods.tsv");
        let mut inner: Vec<_> = list
            .lines()
            .filter(|line| line.contains("\tinner: "))
            .filter_map(|line| line.split('\t').next())
            .collect();
        inner.sort_unstable();
        assert_eq!(inner, INNER);
        for name in INNER {
            assert!(
                Method::OPERATIONS.iter().any(|known| known.name == name),
                "{name}"
            );
        }
    }

    #[test]
    fn help_and_completions_offer_what_can_be_called() {
        let command = super::super::spec::command();
        let call = command.find_subcommand("api").and_then(|api| api.find_subcommand("call"));
        let method = call.unwrap().get_arguments().find(|argument| argument.get_id() == "method");
        let offered = method.unwrap().get_possible_values();
        assert!(offered.len() > 50, "{}", offered.len());
        for name in offered.iter().map(clap::builder::PossibleValue::get_name) {
            let who = who_answers(name);
            assert!(matches!(who, Answers::Api | Answers::Stop), "{name}: {who:?}");
        }
    }

    #[test]
    fn a_subscription_without_parameters_is_valid_and_has_every_plain_event() {
        let params: crate::api::schema::EventsSubscribeParams =
            serde_json::from_value(every_event().unwrap()).unwrap();
        let params = serde_json::to_value(params).unwrap();
        let kinds: Vec<_> = params["subscriptions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["type"].as_str().unwrap())
            .collect();
        for kind in [
            "workspace.created",
            "tab.closed",
            "pane.created",
            "layout.updated",
        ] {
            assert!(kinds.contains(&kind), "{kind} is not in {kinds:?}");
        }
        assert!(!kinds.contains(&"pane.output_matched"));
    }

    #[test]
    fn only_a_reply_with_an_error_ends_a_subscription() {
        assert!(is_error(r#"{"id":"a","error":{"code":"x","message":"y"}}"#));
        assert!(!is_error(
            r#"{"id":"a","result":{"type":"subscription_started"}}"#
        ));
        assert!(!is_error(
            r#"{"event":"pane.closed","data":{"error":"no"}}"#
        ));
    }

    #[test]
    fn schema_summary_text_stays_human_sized() {
        let text = super::schema_summary_text().unwrap();
        assert!(text.contains("Apollo API schema"));
        assert!(text.contains("Use `apollo api schema --json`"));
        assert!(text.len() < 400);
    }
}
