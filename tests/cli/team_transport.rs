use super::agent_transport::transport::{assert_error, identity, operations, Fixture};
use super::harness::*;
use std::os::unix::fs::PermissionsExt;
use std::process::Output;

use serde_json::{json, Value};

// Synthetic public fixture data, never a provider or operator credential.
const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const BODY: &str = "synthetic-private-mailbox-body\n\u{1b}[2J";

fn assert_private_output(output: &Output) {
    for bytes in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(bytes);
        assert!(!text.contains(SECRET), "credential escaped into CLI output");
        assert!(
            !text.contains("synthetic-private-mailbox-body"),
            "body escaped into CLI diagnostics"
        );
        assert!(!bytes.contains(&0x1b), "raw terminal escape in CLI output");
    }
}

fn resolved(request: &Value) -> Value {
    json!({"id": request["id"], "result": {
        "type": "agent_resolved", "identity": identity(), "native_name": null,
    }})
}

fn enrolled(request: &Value) -> Value {
    json!({"id": request["id"], "result": {
        "type": "team_member_enrolled", "credential": SECRET, "expires_in_seconds": 86400,
        "member": {"member_id": "member-1", "identity": identity(), "current_alias": "Builder"},
    }})
}

fn private_files(fixture: &Fixture) -> (PathBuf, PathBuf) {
    let credential = fixture.base.join("credential");
    fs::write(&credential, format!("{SECRET}\n")).unwrap();
    fs::set_permissions(&credential, fs::Permissions::from_mode(0o600)).unwrap();
    let body = fixture.base.join("body");
    fs::write(&body, BODY).unwrap();
    (credential, body)
}

#[test]
fn team_enroll_reserves_before_rpc_and_revokes_after_real_credential_write_failure() {
    use std::os::unix::process::CommandExt;

    let fixture = Fixture::new();
    let credential = fixture.base.join("credential");
    let unrelated = fixture.base.join("keep");
    fs::write(&unrelated, b"unrelated").unwrap();
    let mut command = fixture.command(&[
        "team",
        "enroll",
        "fixture-team",
        "Builder",
        "--credential-file",
        credential.to_str().unwrap(),
    ]);
    // Only the spawned CLI receives this file limit and signal disposition.
    // Socket/pipe writes are unaffected, so rollback and diagnostics remain real.
    unsafe {
        command.pre_exec(|| {
            if libc::signal(libc::SIGXFSZ, libc::SIG_IGN) == libc::SIG_ERR {
                return Err(std::io::Error::last_os_error());
            }
            let limit = libc::rlimit {
                rlim_cur: 1,
                rlim_max: 1,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let (output, requests) = fixture.run(command, |request| {
        Some(match request["method"].as_str().unwrap() {
            "agent.resolve" => {
                assert_eq!(request["params"]["target"], "Builder");
                assert!(
                    credential.is_file(),
                    "reservation must precede enrollment RPC"
                );
                assert!(fs::read(&credential).unwrap().is_empty());
                assert_eq!(
                    fs::metadata(&credential).unwrap().permissions().mode() & 0o777,
                    0o600
                );
                resolved(request)
            }
            "team.enroll" => {
                assert_eq!(request["params"]["team"], "fixture-team");
                assert_eq!(request["params"]["alias"], "Builder");
                assert_eq!(request["params"]["expected_identity"], identity());
                enrolled(request)
            }
            "team.revoke" => {
                assert_eq!(
                    request["params"],
                    json!({"team": "fixture-team", "member_id": "member-1"})
                );
                assert!(
                    !credential.exists(),
                    "failed write must clean the owned reservation"
                );
                json!({"id": request["id"], "result": {"type": "ok"}})
            }
            _ => panic!("unexpected enrollment operation"),
        })
    });
    assert_error(&output, "credential_write_failed");
    assert_private_output(&output);
    assert_eq!(
        operations(&requests),
        ["agent.resolve", "team.enroll", "team.revoke"]
    );
    assert!(!credential.exists());
    assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
}

#[test]
fn team_enroll_uncertain_reply_requires_membership_inspection_without_secret_or_retry() {
    // Both losing the reply and receiving an unparseable enrollment result leave
    // the CLI without a reliable member ID. Neither may guess a revoke or retry.
    for malformed in [false, true] {
        let fixture = Fixture::new();
        let credential = fixture.base.join("credential");
        let (output, requests) = fixture.run(
            fixture.command(&[
                "team",
                "enroll",
                "fixture-team",
                "Builder",
                "--credential-file",
                credential.to_str().unwrap(),
            ]),
            |request| {
                match request["method"].as_str().unwrap() {
                    "agent.resolve" => Some(resolved(request)),
                    "team.enroll" if malformed => Some(json!({"id": request["id"], "result": {
                        "type": "team_member_enrolled", "credential": SECRET,
                        "member": BODY, "expires_in_seconds": 86400,
                    }})),
                    "team.enroll" => None, // close the socket without a reply
                    _ => panic!("uncertain enrollment must not retry or guess a revoke"),
                }
            },
        );
        assert_error(&output, "enrollment_uncertain");
        assert_private_output(&output);
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert!(error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("inspect team membership"));
        assert_eq!(operations(&requests), ["agent.resolve", "team.enroll"]);
        assert!(!credential.exists());
    }
}

#[test]
fn team_retry_missing_lookup_does_not_resolve_alias_or_send() {
    let fixture = Fixture::new();
    let (credential, body) = private_files(&fixture);
    let (output, requests) = fixture.run(
        fixture.command(&[
            "team",
            "send",
            "--retry",
            "--credential-file",
            credential.to_str().unwrap(),
            "--id",
            "missing",
            "--body-file",
            body.to_str().unwrap(),
        ]),
        |request| {
            assert_eq!(request["method"], "team.send.lookup");
            assert!(request["params"]["credential"] == SECRET);
            assert_eq!(request["params"]["idempotency_key"], "missing");
            Some(json!({"id": request["id"], "error": {
                "code": "not_found", "message": format!("{SECRET} {BODY}"),
            }}))
        },
    );
    assert_error(&output, "not_found");
    assert_private_output(&output);
    assert_eq!(operations(&requests), ["team.send.lookup"]);
}

#[test]
fn team_retry_lost_receipt_uses_original_identity_and_never_falls_back_to_fresh_send() {
    let fixture = Fixture::new();
    let (credential, body) = private_files(&fixture);
    let (output, requests) = fixture.run(
        fixture.command(&[
            "team",
            "send",
            "--retry",
            "--credential-file",
            credential.to_str().unwrap(),
            "--id",
            "expired-record",
            "--body-file",
            body.to_str().unwrap(),
            "--ttl",
            "60",
        ]),
        |request| {
            Some(match request["method"].as_str().unwrap() {
                "team.send.lookup" => {
                    assert!(request["params"]["credential"] == SECRET);
                    assert_eq!(request["params"]["idempotency_key"], "expired-record");
                    json!({"id": request["id"], "result": {"type": "team_message", "receipt": {
                        "message_id": "message-original", "recipient_member_id": "member-original",
                        "recipient_identity": identity(), "status": "queued",
                    }}})
                }
                "team.send" => {
                    let params = &request["params"];
                    assert!(params["credential"] == SECRET);
                    assert!(params["body"] == BODY);
                    assert_eq!(params["idempotency_key"], "expired-record");
                    assert_eq!(params["expected_identity"], identity());
                    assert!(
                        params.get("to").is_none_or(Value::is_null),
                        "retry must remain incapable of fresh delivery"
                    );
                    assert_eq!(params["ttl_seconds"], 60);
                    // The record disappeared between lookup and send. The CLI must
                    // surface this rejection rather than re-resolve or create anew.
                    json!({"id": request["id"], "error": {
                        "code": "not_found", "message": format!("{SECRET} {BODY}"),
                    }})
                }
                _ => panic!("retry must not resolve an alias or use terminal control"),
            })
        },
    );
    assert_error(&output, "not_found");
    assert_private_output(&output);
    assert_eq!(operations(&requests), ["team.send.lookup", "team.send"]);
}
