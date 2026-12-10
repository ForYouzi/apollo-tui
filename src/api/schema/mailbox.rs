//! Opt-in mailbox requests. Credentials and message bodies are never debug output.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::AgentIdentity;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct SecretCredential(String);

impl SecretCredential {
    pub(crate) fn new(value: String) -> Self {
        Self(value)
    }

    pub(crate) fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretCredential([REDACTED])")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct RedactedText(String);

impl RedactedText {
    pub(crate) fn new(value: String) -> Self {
        Self(value)
    }

    pub(crate) fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RedactedText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RedactedText([REDACTED])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamTarget {
    pub team: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamEnroll {
    pub team: String,
    pub alias: String,
    pub expected_identity: AgentIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamRevoke {
    pub team: String,
    pub member_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamSendLookup {
    pub credential: SecretCredential,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamSend {
    pub credential: SecretCredential,
    /// Absent only for a retry of an existing idempotency key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub expected_identity: AgentIdentity,
    pub idempotency_key: String,
    pub body: RedactedText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamPoll {
    pub credential: SecretCredential,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamAck {
    pub credential: SecretCredential,
    pub message_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_is_a_wire_string_but_debug_is_redacted() {
        let secret = "0123456789abcdef".repeat(4);
        let credential: SecretCredential = serde_json::from_value(secret.clone().into()).unwrap();
        assert_eq!(credential.secret(), secret);
        assert_eq!(serde_json::to_value(&credential).unwrap(), secret);
        assert_eq!(format!("{credential:?}"), "SecretCredential([REDACTED])");
        assert_eq!(format!("{credential:#?}"), "SecretCredential([REDACTED])");
        let schema = serde_json::to_value(schemars::schema_for!(SecretCredential)).unwrap();
        assert_eq!(schema["type"], "string");
    }

    #[test]
    fn send_preserves_wire_payload_and_omits_secrets_from_debug() {
        let value = serde_json::json!({
            "credential": "private-credential",
            "expected_identity": {
                "server_id": "server", "terminal_id": "terminal", "incarnation": 1,
                "agent": "claude", "session_kind": "id", "session_value": "session"
            },
            "idempotency_key": "message-1", "body": "private-body\u{1b}[2J"
        });
        let params: TeamSend = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(params.to, None);
        assert_eq!(params.ttl_seconds, None);
        let debug = format!("{params:#?}");
        assert!(!debug.contains("private-credential"));
        assert!(!debug.contains("private-body"));
        assert_eq!(serde_json::to_value(&params).unwrap(), value);
    }
}
