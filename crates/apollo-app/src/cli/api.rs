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

/// Methods that only made sense with a server, and end with it.
const GONE: [&str; 3] = ["client_shell.surface.set", "ping", "server.live_handoff"];

/// Who answers a method.
#[derive(Debug, PartialEq, Eq)]
enum Answers {
    Api,
    /// More than the state of one process.
    Stop,
    Stream,
    Nobody,
}

fn who_answers(method: &str, on_core: bool) -> Answers {
    match method {
        "events.subscribe" => Answers::Stream,
        "server.stop" if on_core => Answers::Stop,
        method if on_core && GONE.contains(&method) => Answers::Nobody,
        // It also says that it doesn't know a method.
        _ => Answers::Api,
    }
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
    match who_answers(method, crate::core::in_use()) {
        Answers::Stream => {
            eprintln!("{SUBSCRIBE_USAGE}");
            Ok(2)
        }
        Answers::Stop if super::target::is_remote() => {
            crate::core::sessions::stop_there()?;
            super::print_response(&serde_json::json!({"id": ID, "result": {"type": "ok"}}))
        }
        Answers::Stop => {
            let others = crate::core::sessions::Running::open(None)?.stop(false)?;
            super::server::print_others_live_on(&crate::session::display_name(), others);
            super::print_response(&serde_json::json!({"id": ID, "result": {"type": "ok"}}))
        }
        Answers::Nobody => super::print_response(&serde_json::json!({
            "id": ID,
            "error": {"code": "unknown_method", "message": format!("unknown method: {method}")},
        })),
        Answers::Api => {
            exit_on_a_signal();
            super::print_response(&super::send_json(
                ID,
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
        ID,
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
            let on_core = match name {
                "events.subscribe" => Answers::Stream,
                "server.stop" => Answers::Stop,
                name if GONE.contains(&name) => Answers::Nobody,
                _ => Answers::Api,
            };
            assert_eq!(who_answers(name, true), on_core, "{name}");
            let today = if name == "events.subscribe" {
                Answers::Stream
            } else {
                Answers::Api
            };
            assert_eq!(who_answers(name, false), today, "{name}");
        }
        let list = include_str!("../../../../schema/apollo-methods.tsv");
        let gone: Vec<_> = list
            .lines()
            .filter(|line| line.contains("\tgone: "))
            .filter_map(|line| line.split('\t').next())
            .collect();
        assert_eq!(gone.len(), GONE.len());
        for gone in gone {
            assert!(GONE.contains(&gone), "{gone}");
        }
        for gone in GONE {
            assert!(
                Method::OPERATIONS.iter().any(|known| known.name == gone),
                "{gone}"
            );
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
