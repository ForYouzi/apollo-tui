//! Opt-in, in-memory mailboxes with no runtime, PTY, clock, or I/O access.
//!
//! The caller supplies verified current identities on every operation and
//! generates enrollment credentials with 256 bits of randomness. Administrative
//! operations belong to the same-UID operator boundary: credentials constrain
//! cooperative mailbox clients, not other processes controlled by that UID.
//! Nothing here delivers messages to a terminal or persists across a restart.

use std::collections::HashSet;
use std::fmt;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::api::schema::AgentIdentity;

const MAX_TEAMS: usize = 8;
const MAX_MEMBERS: usize = 16;
const MAX_RECIPIENT_QUEUE: usize = 64;
const MAX_QUEUED: usize = 1024;
const MAX_RECEIPTS: usize = 4096;
const MAX_BODY_BYTES: usize = 4096;
const RETENTION: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CurrentIdentity {
    pub(crate) identity: AgentIdentity,
    pub(crate) alias: Option<String>,
}

pub(crate) struct EnrollRequest {
    pub(crate) team: String,
    pub(crate) alias: String,
    pub(crate) expected_identity: AgentIdentity,
    pub(crate) credential: String,
}

impl fmt::Debug for EnrollRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnrollRequest")
            .field("credential", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub(crate) struct SendRequest {
    pub(crate) credential: String,
    pub(crate) key: String,
    /// None means retry only: never create a receipt if it is absent.
    pub(crate) to: Option<String>,
    pub(crate) expected_recipient: AgentIdentity,
    pub(crate) body: String,
    pub(crate) ttl_secs: Option<u64>,
}

impl fmt::Debug for SendRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SendRequest")
            .field("credential", &"[REDACTED]")
            .field("body", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MemberInfo {
    pub(crate) member_id: String,
    pub(crate) identity: AgentIdentity,
    pub(crate) current_alias: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    Queued,
    Acked,
    Expired,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MessageReceipt {
    pub(crate) message_id: String,
    pub(crate) recipient_member_id: String,
    pub(crate) recipient_identity: AgentIdentity,
    pub(crate) status: MessageStatus,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PolledMessage {
    pub(crate) message_id: String,
    pub(crate) sender_identity: AgentIdentity,
    pub(crate) sender_alias: Option<String>,
    pub(crate) body: String,
    pub(crate) remaining_ttl_secs: u64,
}

impl fmt::Debug for PolledMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PolledMessage")
            .field("message_id", &self.message_id)
            .field("body", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MailboxError {
    InvalidParams,
    NotFound,
    AlreadyExists,
    StaleIdentity,
    Unauthorized,
    RecipientUnavailable,
    CapacityExceeded,
    IdempotencyConflict,
}

impl MailboxError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::InvalidParams => "invalid_params",
            Self::NotFound => "not_found",
            Self::AlreadyExists => "already_exists",
            Self::StaleIdentity => "stale_identity",
            Self::Unauthorized => "unauthorized",
            Self::RecipientUnavailable => "recipient_unavailable",
            Self::CapacityExceeded => "capacity_exceeded",
            Self::IdempotencyConflict => "idempotency_conflict",
        }
    }
}

struct Team {
    name: String,
    members: Vec<Member>,
}

struct Member {
    info: MemberInfo,
    credential_hash: [u8; 32],
    enrolled_at: Instant,
}

struct Payload {
    sender_identity: AgentIdentity,
    sender_alias: Option<String>,
    body: String,
}

struct Record {
    receipt: MessageReceipt,
    sender_member_id: String,
    key: String,
    digest: [u8; 32],
    created_at: Instant,
    ttl: Duration,
    // Only queued records own bodies; terminal receipts retain no payload.
    payload: Option<Payload>,
}

#[derive(Default)]
pub(crate) struct MailboxState {
    teams: Vec<Team>,
    // In insertion order, so filtering queued records preserves recipient FIFO.
    records: Vec<Record>,
    next_member_id: u64,
    next_message_id: u64,
}

impl fmt::Debug for MailboxState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailboxState")
            .field("teams", &self.teams.len())
            .field("receipts", &self.records.len())
            .finish_non_exhaustive()
    }
}

impl MailboxState {
    /// No teams means the caller can skip periodic mailbox maintenance.
    pub(crate) fn is_empty(&self) -> bool {
        self.teams.is_empty()
    }

    pub(crate) fn team_create(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
        team: &str,
    ) -> Result<(), MailboxError> {
        self.reconcile_current_identities(now, current);
        validate_key(team)?;
        if self.teams.iter().any(|entry| entry.name == team) {
            return Err(MailboxError::AlreadyExists);
        }
        if self.teams.len() >= MAX_TEAMS {
            return Err(MailboxError::CapacityExceeded);
        }
        self.teams.push(Team {
            name: team.to_owned(),
            members: Vec::new(),
        });
        Ok(())
    }

    pub(crate) fn team_members(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
        team: &str,
    ) -> Result<Vec<MemberInfo>, MailboxError> {
        self.reconcile_current_identities(now, current);
        validate_key(team)?;
        let team = self.team(team)?;
        Ok(team
            .members
            .iter()
            .map(|member| member.info.clone())
            .collect())
    }

    pub(crate) fn member_enroll(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
        request: EnrollRequest,
    ) -> Result<MemberInfo, MailboxError> {
        self.reconcile_current_identities(now, current);
        validate_key(&request.team)?;
        if request.credential.len() != 64
            || !request
                .credential
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(MailboxError::InvalidParams);
        }
        let team = self.team(&request.team)?;
        let mut aliases = current
            .iter()
            .filter(|live| live.alias.as_deref() == Some(request.alias.as_str()));
        let live = aliases.next().ok_or(MailboxError::StaleIdentity)?;
        if aliases.next().is_some() || live.identity != request.expected_identity {
            return Err(MailboxError::StaleIdentity);
        }
        if team
            .members
            .iter()
            .any(|member| member.info.identity == live.identity)
        {
            return Err(MailboxError::AlreadyExists);
        }
        let credential_hash: [u8; 32] = Sha256::digest(request.credential.as_bytes()).into();
        if self.teams.iter().any(|team| {
            team.members
                .iter()
                .any(|member| credential_hash_matches(&member.credential_hash, &credential_hash))
        }) {
            return Err(MailboxError::AlreadyExists);
        }
        if team.members.len() >= MAX_MEMBERS {
            return Err(MailboxError::CapacityExceeded);
        }
        let next = self
            .next_member_id
            .checked_add(1)
            .ok_or(MailboxError::CapacityExceeded)?;
        let info = MemberInfo {
            member_id: format!("member-{next}"),
            identity: live.identity.clone(),
            current_alias: live.alias.clone(),
        };
        let member = Member {
            info: info.clone(),
            credential_hash,
            enrolled_at: now,
        };
        let team = self
            .teams
            .iter_mut()
            .find(|team| team.name == request.team)
            .ok_or(MailboxError::NotFound)?;
        team.members.push(member);
        self.next_member_id = next;
        Ok(info)
    }

    pub(crate) fn member_revoke(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
        team: &str,
        member_id: &str,
    ) -> Result<(), MailboxError> {
        self.reconcile_current_identities(now, current);
        validate_key(team)?;
        if let Some(team) = self.teams.iter_mut().find(|entry| entry.name == team) {
            team.members
                .retain(|member| member.info.member_id != member_id);
        }
        self.reconcile_current_identities(now, current);
        Ok(())
    }

    pub(crate) fn team_delete(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
        team: &str,
    ) -> Result<(), MailboxError> {
        self.reconcile_current_identities(now, current);
        validate_key(team)?;
        self.teams.retain(|entry| entry.name != team);
        self.reconcile_current_identities(now, current);
        Ok(())
    }

    pub(crate) fn send_lookup(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
        credential: &str,
        key: &str,
    ) -> Result<MessageReceipt, MailboxError> {
        self.reconcile_current_identities(now, current);
        let (_, sender) = self.authenticate(credential)?;
        validate_key(key)?;
        self.records
            .iter()
            .find(|record| record.sender_member_id == sender.info.member_id && record.key == key)
            .map(|record| record.receipt.clone())
            .ok_or(MailboxError::NotFound)
    }

    pub(crate) fn send(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
        request: SendRequest,
    ) -> Result<MessageReceipt, MailboxError> {
        self.reconcile_current_identities(now, current);
        let (team, sender) = self.authenticate(&request.credential)?;
        validate_key(&request.key)?;
        let ttl_secs = request.ttl_secs.unwrap_or(300);
        if !(1..=3600).contains(&ttl_secs) || request.body.len() > MAX_BODY_BYTES {
            return Err(MailboxError::InvalidParams);
        }
        // JSON framing distinguishes every identity field and body boundary.
        // Mutable alias, credential and idempotency key are deliberately absent.
        let digest: [u8; 32] = Sha256::digest(
            serde_json::to_vec(&(&request.expected_recipient, &request.body, ttl_secs))
                .map_err(|_| MailboxError::InvalidParams)?,
        )
        .into();
        if let Some(record) = self.records.iter().find(|record| {
            record.sender_member_id == sender.info.member_id && record.key == request.key
        }) {
            return if record.digest == digest {
                Ok(record.receipt.clone())
            } else {
                Err(MailboxError::IdempotencyConflict)
            };
        }
        // Retry-only requests cannot accidentally become fresh sends after a
        // caller's earlier lookup loses its receipt or sender membership.
        let alias = request.to.as_deref().ok_or(MailboxError::NotFound)?;
        let recipient = team
            .members
            .iter()
            .find(|member| {
                member.info.current_alias.as_deref() == Some(alias)
                    && member.info.identity == request.expected_recipient
            })
            .ok_or(MailboxError::RecipientUnavailable)?;
        let queued = self
            .records
            .iter()
            .filter(|record| record.payload.is_some());
        if self.records.len() >= MAX_RECEIPTS
            || queued.clone().count() >= MAX_QUEUED
            || queued
                .filter(|record| record.receipt.recipient_member_id == recipient.info.member_id)
                .count()
                >= MAX_RECIPIENT_QUEUE
        {
            return Err(MailboxError::CapacityExceeded);
        }
        let next = self
            .next_message_id
            .checked_add(1)
            .ok_or(MailboxError::CapacityExceeded)?;
        let receipt = MessageReceipt {
            message_id: format!("message-{next}"),
            recipient_member_id: recipient.info.member_id.clone(),
            recipient_identity: recipient.info.identity.clone(),
            status: MessageStatus::Queued,
        };
        let record = Record {
            receipt: receipt.clone(),
            sender_member_id: sender.info.member_id.clone(),
            key: request.key,
            digest,
            created_at: now,
            ttl: Duration::from_secs(ttl_secs),
            payload: Some(Payload {
                sender_identity: sender.info.identity.clone(),
                sender_alias: sender.info.current_alias.clone(),
                body: request.body,
            }),
        };
        self.records.push(record);
        self.next_message_id = next;
        Ok(receipt)
    }

    pub(crate) fn poll(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
        credential: &str,
        limit: Option<usize>,
    ) -> Result<Vec<PolledMessage>, MailboxError> {
        self.reconcile_current_identities(now, current);
        let (_, member) = self.authenticate(credential)?;
        let limit = limit.unwrap_or(16);
        if !(1..=32).contains(&limit) {
            return Err(MailboxError::InvalidParams);
        }
        Ok(self
            .records
            .iter()
            .filter(|record| record.receipt.recipient_member_id == member.info.member_id)
            .filter_map(|record| {
                let payload = record.payload.as_ref()?;
                let remaining = record
                    .ttl
                    .saturating_sub(now.saturating_duration_since(record.created_at));
                Some(PolledMessage {
                    message_id: record.receipt.message_id.clone(),
                    sender_identity: payload.sender_identity.clone(),
                    sender_alias: payload.sender_alias.clone(),
                    body: payload.body.clone(),
                    // A live sub-second remainder is still one second of TTL.
                    remaining_ttl_secs: remaining.as_secs()
                        + u64::from(remaining.subsec_nanos() != 0),
                })
            })
            .take(limit)
            .collect())
    }

    pub(crate) fn ack(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
        credential: &str,
        message_id: &str,
    ) -> Result<MessageReceipt, MailboxError> {
        self.reconcile_current_identities(now, current);
        let (_, member) = self.authenticate(credential)?;
        let member_id = member.info.member_id.clone();
        let record = self
            .records
            .iter_mut()
            .find(|record| record.receipt.message_id == message_id)
            .ok_or(MailboxError::NotFound)?;
        if record.receipt.recipient_member_id != member_id {
            return Err(MailboxError::NotFound);
        }
        if record.receipt.status == MessageStatus::Queued {
            record.receipt.status = MessageStatus::Acked;
            record.payload = None;
        }
        Ok(record.receipt.clone())
    }

    /// Run on every request and from the caller's periodic maintenance tick.
    pub(crate) fn reconcile_current_identities(
        &mut self,
        now: Instant,
        current: &[CurrentIdentity],
    ) {
        for team in &mut self.teams {
            team.members.retain_mut(|member| {
                if now.saturating_duration_since(member.enrolled_at) >= RETENTION {
                    return false;
                }
                let Some(live) = current
                    .iter()
                    .find(|live| live.identity == member.info.identity)
                else {
                    return false;
                };
                member.info.current_alias.clone_from(&live.alias);
                true
            });
        }
        let active: HashSet<&str> = self
            .teams
            .iter()
            .flat_map(|team| {
                team.members
                    .iter()
                    .map(|member| member.info.member_id.as_str())
            })
            .collect();
        self.records.retain_mut(|record| {
            let age = now.saturating_duration_since(record.created_at);
            // No credential can query a retired sender's namespace again.
            if !active.contains(record.sender_member_id.as_str()) || age >= RETENTION {
                return false;
            }
            if record.receipt.status == MessageStatus::Queued {
                if !active.contains(record.receipt.recipient_member_id.as_str()) {
                    record.receipt.status = MessageStatus::Revoked;
                    record.payload = None;
                } else if age >= record.ttl {
                    record.receipt.status = MessageStatus::Expired;
                    record.payload = None;
                }
            }
            true
        });
    }

    fn team(&self, name: &str) -> Result<&Team, MailboxError> {
        self.teams
            .iter()
            .find(|team| team.name == name)
            .ok_or(MailboxError::NotFound)
    }

    fn authenticate(&self, credential: &str) -> Result<(&Team, &Member), MailboxError> {
        let hash: [u8; 32] = Sha256::digest(credential.as_bytes()).into();
        self.teams
            .iter()
            .find_map(|team| {
                team.members
                    .iter()
                    .find(|member| credential_hash_matches(&member.credential_hash, &hash))
                    .map(|member| (team, member))
            })
            .ok_or(MailboxError::Unauthorized)
    }
}

// Compare all digest bytes without a source-level early exit. This is not a
// compiler-level timing guarantee or a boundary against the same-UID operator.
fn credential_hash_matches(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right)
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

fn validate_key(key: &str) -> Result<(), MailboxError> {
    if !(1..=64).contains(&key.len())
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(MailboxError::InvalidParams);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
