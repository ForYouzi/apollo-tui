//! Explicit, file-credential mailbox access; never terminal input or agent auth.

use std::io::{self, Read};
use std::path::Path;

use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::{json, Value};

use crate::api::schema::{
    AgentIdentity, AgentTarget, Method, RedactedText, Request, ResponseResult, SecretCredential,
    TeamAck, TeamEnroll, TeamPoll, TeamRevoke, TeamSend, TeamSendLookup, TeamTarget,
};
use crate::platform::mailbox_credentials::{read_private, reserve_private};

pub(crate) fn command() -> Command {
    fn team() -> Arg {
        Arg::new("team").value_name("TEAM").required(true)
    }
    fn credential_file() -> Arg {
        option("credential-file", "PATH")
            .required(true)
            .value_hint(clap::ValueHint::FilePath)
    }
    fn option(name: &'static str, value: &'static str) -> Arg {
        Arg::new(name).long(name).value_name(value)
    }

    Command::new("team")
        .about("Opt-in data mailboxes for agents controlled by the same OS user")
        .subcommand_required(true)
        .disable_help_subcommand(true)
        .subcommand(Command::new("create").about("Create a team").arg(team()))
        .subcommand(
            Command::new("members")
                .about("List current members")
                .arg(team()),
        )
        .subcommand(
            Command::new("enroll")
                .about("Enroll an Apollo alias and save its credential to a new private file")
                .arg(team())
                .arg(Arg::new("alias").value_name("ALIAS").required(true))
                .arg(credential_file()),
        )
        .subcommand(
            Command::new("revoke")
                .about("Revoke a member")
                .arg(team())
                .arg(Arg::new("member-id").value_name("MEMBER").required(true)),
        )
        .subcommand(Command::new("delete").about("Delete a team").arg(team()))
        .subcommand(
            Command::new("send")
                .about("Queue a UTF-8 data message, without typing or executing it")
                .arg(credential_file())
                .arg(
                    option("to", "ALIAS")
                        .required_unless_present("retry")
                        .conflicts_with("retry"),
                )
                .arg(Arg::new("retry").long("retry").action(ArgAction::SetTrue))
                .arg(option("id", "KEY").required(true))
                .arg(
                    option("body-file", "PATH")
                        .required(true)
                        .value_hint(clap::ValueHint::FilePath),
                )
                .arg(
                    option("ttl", "SECONDS").value_parser(clap::value_parser!(u64).range(1..=3600)),
                ),
        )
        .subcommand(
            Command::new("poll")
                .about("Read queued messages without acknowledging them")
                .arg(credential_file())
                .arg(option("limit", "N").value_parser(clap::value_parser!(u64).range(1..=32))),
        )
        .subcommand(
            Command::new("ack")
                .about("Acknowledge one received message")
                .arg(
                    Arg::new("message-id")
                        .value_name("MESSAGEID")
                        .required(true),
                )
                .arg(credential_file()),
        )
}

pub(crate) fn run_team_command(args: &[String]) -> io::Result<i32> {
    let matches = match command()
        .bin_name("apollo team")
        .try_get_matches_from(std::iter::once("team").chain(args.iter().map(String::as_str)))
    {
        Ok(matches) => matches,
        Err(error) if error.kind() == clap::error::ErrorKind::DisplayHelp => {
            return super::print_clap_error(&error);
        }
        Err(error) => {
            super::print_response(&parse_failure(&error))?;
            return Ok(2);
        }
    };
    let response = match execute(&matches) {
        Ok(response) | Err(response) => response,
    };
    super::print_response(&response)
}

fn execute(matches: &ArgMatches) -> Result<Value, Value> {
    let (name, args) = matches.subcommand().ok_or_else(invalid_response)?;
    let (method, result_type) = match name {
        "create" => (
            Method::TeamCreate(TeamTarget {
                team: text(args, "team")?,
            }),
            "ok",
        ),
        "members" => (
            Method::TeamMembers(TeamTarget {
                team: text(args, "team")?,
            }),
            "team_members",
        ),
        "delete" => (
            Method::TeamDelete(TeamTarget {
                team: text(args, "team")?,
            }),
            "ok",
        ),
        "revoke" => (
            Method::TeamRevoke(TeamRevoke {
                team: text(args, "team")?,
                member_id: text(args, "member-id")?,
            }),
            "ok",
        ),
        "enroll" => return enroll(args),
        "send" => return send(args),
        "poll" => (
            Method::TeamPoll(TeamPoll {
                credential: credential(args)?,
                limit: args.get_one::<u64>("limit").map(|&limit| limit as usize),
            }),
            "team_messages",
        ),
        "ack" => (
            Method::TeamAck(TeamAck {
                credential: credential(args)?,
                message_id: text(args, "message-id")?,
            }),
            "team_message",
        ),
        _ => return Err(invalid_response()),
    };
    message_output(request(method)?, result_type)
}

fn text(args: &ArgMatches, name: &str) -> Result<String, Value> {
    args.get_one::<String>(name)
        .cloned()
        .ok_or_else(|| failure("invalid_arguments", "invalid team arguments; use --help"))
}

fn credential(args: &ArgMatches) -> Result<SecretCredential, Value> {
    let path = text(args, "credential-file")?;
    let contents = read_private(Path::new(&path)).map_err(|_| {
        failure(
            "credential_file_failed",
            "could not read a valid private credential file",
        )
    })?;
    // The platform reader accepts exactly 64 ASCII hex digits and one newline.
    let secret = contents.strip_suffix('\n').ok_or_else(invalid_response)?;
    Ok(SecretCredential::new(secret.to_owned()))
}

fn enroll(args: &ArgMatches) -> Result<Value, Value> {
    let team = text(args, "team")?;
    let alias = text(args, "alias")?;
    let path = text(args, "credential-file")?;
    // Reserve before any enrollment RPC. Drop removes only this owned file,
    // including failed resolution and rejected or uncertain enrollment replies.
    let reserved = reserve_private(Path::new(&path)).map_err(|_| {
        failure(
            "credential_file_failed",
            "could not reserve a new private credential file",
        )
    })?;
    let expected_identity = resolve(&alias)?;
    let response = request(Method::TeamEnroll(TeamEnroll {
        team: team.clone(),
        alias,
        expected_identity,
    }))
    .map_err(|error| {
        if error["error"]["code"] == "transport_error" {
            enrollment_uncertain()
        } else {
            error
        }
    })?;
    let output = enrollment_output(&response).map_err(|_| enrollment_uncertain())?;
    let ResponseResult::TeamMemberEnrolled {
        member, credential, ..
    } = decode_result(&response).map_err(|_| enrollment_uncertain())?
    else {
        return Err(enrollment_uncertain());
    };
    if reserved
        .write_sync(&format!("{}\n", credential.secret()))
        .is_err()
    {
        // A known member must be revoked when its credential was not persisted.
        // The reservation itself owns cleanup; never remove a caller path here.
        let rollback = request(Method::TeamRevoke(TeamRevoke {
            team,
            member_id: member.member_id,
        }))
        .and_then(|response| message_output(response, "ok"));
        return Err(if rollback.is_ok() {
            failure(
                "credential_write_failed",
                "credential write failed; enrollment was revoked",
            )
        } else {
            enrollment_uncertain()
        });
    }
    Ok(output)
}

fn send(args: &ArgMatches) -> Result<Value, Value> {
    let credential = credential(args)?;
    let idempotency_key = text(args, "id")?;
    let path = text(args, "body-file")?;
    let body = read_body(
        std::fs::File::open(path)
            .map_err(|_| failure("invalid_body", "could not read the message body file"))?,
    )?;
    let (to, expected_identity) = if args.get_flag("retry") {
        // Retry never resolves a mutable alias. A failed lookup returns without
        // sending, and None prevents a missing receipt from creating a message.
        let response = request(Method::TeamSendLookup(TeamSendLookup {
            credential: credential.clone(),
            idempotency_key: idempotency_key.clone(),
        }))?;
        let ResponseResult::TeamMessage { receipt } = decode_result(&response)? else {
            return Err(invalid_response());
        };
        (None, receipt.recipient_identity)
    } else {
        let alias = text(args, "to")?;
        let identity = resolve(&alias)?;
        (Some(alias), identity)
    };
    let response = request(Method::TeamSend(TeamSend {
        credential,
        to,
        expected_identity,
        idempotency_key,
        body,
        ttl_seconds: args.get_one::<u64>("ttl").copied(),
    }))?;
    message_output(response, "team_message")
}

fn resolve(alias: &str) -> Result<AgentIdentity, Value> {
    let response = request(Method::AgentResolve(AgentTarget {
        target: alias.to_owned(),
    }))?;
    match decode_result(&response)? {
        ResponseResult::AgentResolved { identity, .. } => Ok(identity),
        _ => Err(invalid_response()),
    }
}

fn read_body(reader: impl Read) -> Result<RedactedText, Value> {
    let mut bytes = Vec::new();
    reader
        .take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| failure("invalid_body", "could not read the message body file"))?;
    if bytes.len() > 4096 {
        return Err(failure(
            "invalid_body",
            "message body exceeds 4096 UTF-8 bytes",
        ));
    }
    String::from_utf8(bytes)
        .map(RedactedText::new)
        .map_err(|_| failure("invalid_body", "message body must be valid UTF-8"))
}

fn request(method: Method) -> Result<Value, Value> {
    let response = super::send_request(&Request {
        id: "cli:team".into(),
        method,
    })
    .map_err(transport_failure)?;
    if let Some(error) = server_failure(&response) {
        return Err(error);
    }
    Ok(response)
}

fn decode_result(response: &Value) -> Result<ResponseResult, Value> {
    serde_json::from_value(response["result"].clone()).map_err(|_| invalid_response())
}

fn message_output(response: Value, result_type: &str) -> Result<Value, Value> {
    if response["result"]["type"] != result_type {
        return Err(invalid_response());
    }
    let result = decode_result(&response)?;
    // Never print arbitrary response fields or an enrollment credential.
    match result {
        ResponseResult::Ok {}
        | ResponseResult::TeamMembers { .. }
        | ResponseResult::TeamMessage { .. }
        | ResponseResult::TeamMessages { .. } => Ok(json!({"id": "cli:team", "result": result})),
        _ => Err(invalid_response()),
    }
}

fn enrollment_output(response: &Value) -> Result<Value, Value> {
    match decode_result(response)? {
        ResponseResult::TeamMemberEnrolled {
            member,
            expires_in_seconds,
            ..
        } => Ok(json!({"id": "cli:team", "result": {
            "type": "team_member_enrolled", "member": member,
            "expires_in_seconds": expires_in_seconds,
        }})),
        _ => Err(invalid_response()),
    }
}

fn failure(code: &str, message: &str) -> Value {
    json!({"id": "cli:team", "error": {"code": code, "message": message}})
}

fn invalid_response() -> Value {
    failure(
        "invalid_response",
        "server returned an invalid team response",
    )
}

fn enrollment_uncertain() -> Value {
    failure("enrollment_uncertain", "enrollment outcome is uncertain; inspect team membership and revoke any unusable member before retrying")
}

fn parse_failure(_error: &clap::Error) -> Value {
    failure("invalid_arguments", "invalid team arguments; use --help")
}

fn transport_failure(_error: io::Error) -> Value {
    failure(
        "transport_error",
        "team request failed; its outcome may be uncertain",
    )
}

fn server_failure(response: &Value) -> Option<Value> {
    let error = response.get("error")?;
    let code = error["code"].as_str().unwrap_or_default();
    if matches!(
        code,
        "unsupported_method" | "not_implemented" | "unsupported_feature"
    ) || (code == "invalid_request"
        && error["message"]
            .as_str()
            .is_some_and(|text| text.contains("unknown variant")))
    {
        return Some(failure(
            "unsupported_feature",
            "this server does not support the requested team feature; no fallback was used",
        ));
    }
    // Only known codes survive; server text and echoed request fields do not.
    let code = match code {
        "invalid_params" => "invalid_params",
        "not_found" => "not_found",
        "already_exists" => "already_exists",
        "stale_identity" => "stale_identity",
        "unauthorized" => "unauthorized",
        "recipient_unavailable" => "recipient_unavailable",
        "capacity_exceeded" => "capacity_exceeded",
        "idempotency_conflict" => "idempotency_conflict",
        "ambiguous_target" => "ambiguous_target",
        "session_unavailable" => "session_unavailable",
        _ => "request_failed",
    };
    Some(failure(code, "team request was rejected"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Result<clap::ArgMatches, clap::Error> {
        command().try_get_matches_from(std::iter::once("team").chain(words.iter().copied()))
    }

    #[test]
    fn parser_accepts_all_team_commands_and_file_only_payloads() {
        for words in [
            vec!["create", "team-a"],
            vec!["members", "team-a"],
            vec![
                "enroll",
                "team-a",
                "alice",
                "--credential-file",
                "credential",
            ],
            vec!["revoke", "team-a", "member-1"],
            vec!["delete", "team-a"],
            vec![
                "send",
                "--credential-file",
                "credential",
                "--to",
                "bob",
                "--id",
                "message-1",
                "--body-file",
                "body",
                "--ttl",
                "30",
            ],
            vec![
                "send",
                "--retry",
                "--credential-file",
                "credential",
                "--id",
                "message-1",
                "--body-file",
                "body",
            ],
            vec!["poll", "--credential-file", "credential", "--limit", "32"],
            vec!["ack", "message-1", "--credential-file", "credential"],
        ] {
            assert!(parse(&words).is_ok(), "rejected {words:?}");
        }
        let matches = parse(&[
            "send",
            "--retry",
            "--credential-file",
            "credential",
            "--id",
            "message-1",
            "--body-file",
            "body",
        ])
        .unwrap();
        let send = matches.subcommand_matches("send").unwrap();
        assert!(send.get_flag("retry"));
        assert!(send.get_one::<String>("to").is_none());
    }

    #[test]
    fn parser_rejects_missing_files_inline_secrets_and_ambiguous_retry() {
        for words in [
            vec!["enroll", "team-a", "alice"],
            vec![
                "send",
                "--credential-file",
                "credential",
                "--id",
                "message-1",
                "--body-file",
                "body",
            ],
            vec![
                "send",
                "--retry",
                "--to",
                "bob",
                "--credential-file",
                "credential",
                "--id",
                "message-1",
                "--body-file",
                "body",
            ],
            vec![
                "send",
                "--to",
                "bob",
                "--credential",
                "secret",
                "--id",
                "message-1",
                "--body-file",
                "body",
            ],
            vec![
                "send",
                "--to",
                "bob",
                "--credential-file",
                "credential",
                "--id",
                "message-1",
                "--body",
                "secret",
            ],
            vec![
                "send",
                "--to",
                "bob",
                "--credential-file",
                "credential",
                "--id",
                "message-1",
                "--body-file",
                "body",
                "--ttl",
                "0",
            ],
            vec![
                "send",
                "--retry",
                "--credential-file",
                "credential",
                "--id",
                "message-1",
                "--body-file",
                "body",
                "--ttl",
                "3601",
            ],
            vec!["poll", "--credential-file", "credential", "--limit", "0"],
            vec!["poll", "--credential-file", "credential", "--limit", "33"],
            vec!["poll"],
            vec!["ack", "message-1"],
        ] {
            assert!(parse(&words).is_err(), "accepted {words:?}");
        }
    }

    #[test]
    fn diagnostics_never_echo_parser_transport_or_server_payloads() {
        let secret = "private-credential-and-body";
        let parse_error =
            parse(&["poll", "--credential-file", "file", "--limit", secret]).unwrap_err();
        let diagnostic = parse_failure(&parse_error);
        assert!(!diagnostic.to_string().contains(secret));
        let transport = transport_failure(std::io::Error::other(secret));
        assert!(!transport.to_string().contains(secret));
        for code in ["unauthorized", secret] {
            let response = serde_json::json!({"id": secret, "error": {"code": code, "message": secret}, "extra": secret});
            let error = server_failure(&response).unwrap();
            assert!(!error.to_string().contains(secret));
        }
    }

    #[test]
    fn unsupported_optional_methods_are_normalized_without_raw_server_text() {
        for (code, message) in [
            ("unsupported_method", "private"),
            ("not_implemented", "private"),
            ("invalid_request", "unknown variant `team.send` private"),
        ] {
            let response = serde_json::json!({"error": {"code": code, "message": message}});
            let error = server_failure(&response).unwrap();
            assert_eq!(error["error"]["code"], "unsupported_feature");
            assert!(!error.to_string().contains("private"));
        }
    }

    #[test]
    fn bounded_body_reader_accepts_utf8_and_rejects_oversize_or_invalid_bytes() {
        use std::io::{Cursor, Read};
        let body = "é".repeat(2048);
        assert_eq!(
            read_body(Cursor::new(body.as_bytes())).unwrap().secret(),
            body
        );
        let mut oversized = Cursor::new(vec![b'x'; 8000]);
        assert!(read_body(&mut oversized).is_err());
        assert_eq!(oversized.position(), 4097);
        assert!(read_body(Cursor::new([0xff])).is_err());
        assert_eq!(read_body(std::io::empty()).unwrap().secret(), "");
        let error = read_body(std::io::repeat(b'x').take(4097)).unwrap_err();
        assert_eq!(error["error"]["code"], "invalid_body");
    }

    #[test]
    fn enrollment_output_excludes_credential_and_escapes_member_text() {
        let response = serde_json::json!({"id": "server-id", "result": {
            "type": "team_member_enrolled", "credential": "private-credential",
            "member": {"member_id": "member-1", "identity": {
                "server_id": "server", "terminal_id": "terminal", "incarnation": 1,
                "agent": "claude", "session_kind": "id", "session_value": "session"
            }, "current_alias": "alice\u{1b}[2J\n"}, "expires_in_seconds": 86400
        }});
        let output = enrollment_output(&response).unwrap();
        let json = output.to_string();
        assert!(!json.contains("credential"));
        assert!(!json.contains('\u{1b}'));
        assert!(!json.contains('\n'));
        assert_eq!(output["result"]["expires_in_seconds"], 86400);
        assert_eq!(output["result"]["member"]["member_id"], "member-1");
    }
}
