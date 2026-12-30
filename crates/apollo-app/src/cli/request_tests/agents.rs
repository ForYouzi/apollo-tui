//! `apollo agent`: start, prompt, and the methods that another version may not have.

use super::*;

fn pane(request: &Value, terminal: &str) -> Value {
    json!({"id": request["id"], "result": {
        "type": "pane_info", "pane": {"terminal_id": terminal},
    }})
}

#[test]
fn agent_start_waits_through_unknown_then_rejects_blocked() {
    let api = Api::new();
    let mut looked = 0;
    let args = [
        "agent", "start", "reviewer", "--kind", "opencode", "--pane", "w1:p1",
    ];
    let (output, requests) = api.run(api.command(&args), |request| {
        Some(match request["method"].as_str().unwrap() {
            "pane.get" => {
                assert_eq!(request["params"]["pane_id"], "w1:p1");
                pane(request, "term_1")
            }
            "agent.start" => json!({"id": request["id"], "result": {
                "type": "agent_started",
                "agent": {"pane_id": "w1:p1", "terminal_id": "term_1", "name": "reviewer"},
                "argv": ["opencode"],
            }}),
            _ => {
                assert_eq!(request["params"]["target"], "reviewer");
                looked += 1;
                let (agent, status) = match looked {
                    1 => (Value::Null, "unknown"),
                    _ => (json!("opencode"), "blocked"),
                };
                json!({"id": request["id"], "result": {"type": "agent_info", "agent": {
                    "agent": agent,
                    "agent_status": status,
                    "interactive_ready": true,
                    "launch_pending": false,
                    "name": "reviewer",
                    "pane_id": "w1:p1",
                    "terminal_id": "term_1",
                }}})
            }
        })
    });
    assert_error(&output, "agent_not_ready");
    assert_eq!(
        methods(&requests),
        ["pane.get", "agent.start", "agent.get", "agent.get"]
    );
}

#[test]
fn agent_start_does_not_retry_after_the_target_terminal_changes() {
    let api = Api::new();
    let mut looked = 0;
    let args = [
        "agent", "start", "reviewer", "--kind", "pi", "--pane", "w1:p1",
    ];
    let (output, requests) = api.run(api.command(&args), |request| {
        Some(match request["method"].as_str().unwrap() {
            "pane.get" => {
                looked += 1;
                pane(request, if looked < 3 { "term_1" } else { "term_2" })
            }
            "agent.start" => json!({"id": request["id"], "error": {
                "code": "agent_pane_busy",
                "message": "agent target pane w1:p1 is not an available shell",
            }}),
            _ => json!({"id": request["id"], "result": {
                "type": "pane_process_info",
                "process_info": {
                    "pane_id": "w1:p1",
                    "shell_pid": 10,
                    "foreground_process_group_id": 10,
                    "foreground_processes": [
                        {"pid": 10, "name": "bash"},
                        {"pid": 11, "name": "startup-helper"},
                    ],
                },
            }}),
        })
    });
    assert_error(&output, "agent_pane_busy");
    assert_eq!(
        methods(&requests),
        [
            "pane.get",
            "agent.start",
            "pane.get",
            "pane.process_info",
            "pane.get"
        ]
    );
}

#[test]
fn prompt_wait_is_sent_as_one_agent_request() {
    let api = Api::new();
    let args = [
        "agent",
        "prompt",
        "w1:p1",
        "review this",
        "--wait",
        "--until",
        "idle",
    ];
    let (output, requests) = api.run(api.command(&args), |request| {
        Some(json!({"id": request["id"], "result": {
            "type": "agent_prompted",
            "agent": {
                "pane_id": "w1:p1",
                "terminal_id": "term_1",
                "name": "reviewer",
                "agent": "pi",
                "agent_status": "idle",
                "workspace_id": "w1",
                "tab_id": "w1:t1",
                "focused": true,
                "revision": 0,
            },
        }}))
    });
    assert!(output.status.success(), "{output:?}");
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer["result"]["agent"]["name"], "reviewer");
    assert_eq!(methods(&requests), ["agent.prompt"]);
    assert_eq!(requests[0]["params"]["target"], "w1:p1");
    assert_eq!(requests[0]["params"]["wait"]["until"], json!(["idle"]));
    assert!(requests[0]["params"]["wait"].get("timeout_ms").is_none());
}

#[test]
fn optional_agent_methods_report_unsupported_without_fallback() {
    for (args, method, expected) in [
        (
            vec!["agent", "list", "--workspace", "w1", "--json"],
            "agent.list_scoped",
            vec!["agent.list_scoped"],
        ),
        (
            vec!["agent", "resolve", "Builder"],
            "agent.resolve",
            vec!["agent.resolve"],
        ),
        (
            vec!["agent", "session-name", "Builder", "native", "--seq", "1"],
            "agent.report_session_name",
            vec!["agent.resolve", "agent.report_session_name"],
        ),
    ] {
        for (code, message) in [
            ("unsupported_method", "old server has no method"),
            ("not_implemented", "old server has no implementation"),
            ("invalid_request", "unknown variant `optional_method`"),
        ] {
            let api = Api::new();
            let (output, requests) = api.run(api.command(&args), |request| {
                Some(if request["method"] == method {
                    json!({"id": request["id"], "error": {"code": code, "message": message}})
                } else {
                    assert_eq!(request["method"], "agent.resolve");
                    json!({"id": request["id"], "result": {
                        "type": "agent_resolved", "identity": identity(), "native_name": null,
                    }})
                })
            });
            assert_error(&output, "unsupported_feature");
            assert_eq!(methods(&requests), expected);
            let params = &requests.last().unwrap()["params"];
            match method {
                "agent.list_scoped" => assert_eq!(params["workspace_id"], "w1"),
                "agent.resolve" => assert_eq!(params["target"], "Builder"),
                _ => {
                    assert_eq!(params["identity"], identity());
                    assert_eq!(params["name"], "native");
                    assert_eq!(params["seq"], 1);
                }
            }
        }
    }
}
