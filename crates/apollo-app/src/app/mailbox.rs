//! Opt-in mailboxes for the agents of a team, in documents of core that never reach the disk.
//!
//! `tui.team.<name>` has the members, and `tui.team.<name>.<member>` what waits for one of them
//! and what became of it. So every process works with the same teams, and they end with core.
//!
//! The one who calls makes the credentials, with 256 bits of randomness. They keep honest agents
//! apart; they are no wall against another program of the same user. Nothing here types a message
//! into a terminal.

use std::collections::{BTreeSet, HashMap};
use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::api::schema::AgentIdentity;
use crate::shared::layout::Extra;
use crate::shared::names::part;
use crate::shared::sync::{Clock, SetError, Store};

mod agents;
pub(crate) use agents::Agents;

const PREFIX: &str = "tui.team.";
/// Leaves room for the prefix and a member in the 128 characters of a document's name.
const MAX_NAME_PART: usize = 90;
/// Core takes 1 MiB as one document. A member with a full mailbox still has to write the keys of
/// what it sends.
const MAX_MAIL_BYTES: usize = (1 << 20) - (1 << 16);
const TRIES: usize = 8;
const MAX_TEAMS: usize = 8;
const MAX_MEMBERS: usize = 16;
const MAX_MESSAGES: usize = 64;
const MAX_RECEIPTS: usize = 512;
const MAX_BODY_BYTES: usize = 4096;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// An agent that runs now, and the name a person gave it.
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
    /// Others kept changing the team. Nothing was written.
    Busy,
    /// Core didn't answer, or not in a way that can be used.
    Unavailable,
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
            Self::Busy => "busy",
            Self::Unavailable => "unavailable",
        }
    }
}

/// What the teams need to know besides their own documents.
pub(crate) trait Lookup {
    /// Names of the documents that start with `prefix`.
    fn documents(&self, prefix: &str) -> Result<Vec<String>, String>;
    /// The agent that runs in a terminal now.
    fn agent(&self, terminal: &str) -> Result<Option<CurrentIdentity>, String>;
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Team {
    /// The real name: the document's name can't have every character.
    #[serde(default)]
    name: String,
    #[serde(default)]
    members: Vec<Member>,
    #[serde(flatten)]
    extra: Extra,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Member {
    /// Never used twice, so one that is gone doesn't come back.
    id: String,
    identity: AgentIdentity,
    token_sha256: String,
    enrolled_ms: u64,
    expires_ms: u64,
    #[serde(flatten)]
    extra: Extra,
}

/// What waits for one member, and what became of it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Mail {
    member: String,
    identity: AgentIdentity,
    #[serde(default)]
    messages: Vec<Message>,
    #[serde(default)]
    receipts: Vec<Receipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sending: Vec<Sending>,
    #[serde(flatten)]
    extra: Extra,
}

/// A key that this member uses for a message, written before its recipient gets that. So of two
/// sends with one key only one goes on, also to different recipients.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Sending {
    key: String,
    body_sha256: String,
    expires_ms: u64,
    #[serde(flatten)]
    extra: Extra,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Message {
    id: String,
    /// The member that sent it.
    from: String,
    /// The name of the sender when it sent this.
    alias: Option<String>,
    body: String,
    created_ms: u64,
    expires_ms: u64,
    #[serde(flatten)]
    extra: Extra,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Receipt {
    from: String,
    key: String,
    message: String,
    /// Of the recipient, the body and how long it waits.
    body_sha256: String,
    state: MessageStatus,
    expires_ms: u64,
    #[serde(flatten)]
    extra: Extra,
}

impl Team {
    fn has(&self, member: &str) -> bool {
        self.members.iter().any(|one| one.id == member)
    }
}

impl Mail {
    fn new(member: &Member) -> Self {
        Self {
            member: member.id.clone(),
            identity: member.identity.clone(),
            messages: Vec::new(),
            receipts: Vec::new(),
            sending: Vec::new(),
            extra: Extra::new(),
        }
    }

    /// Drops what expired and what members left who are gone. Only a message that waits has a
    /// body.
    fn tidy(&mut self, team: &Team, now: u64) {
        let gone = !team.has(&self.member);
        self.sending.retain(|sending| now < sending.expires_ms);
        let messages = &mut self.messages;
        self.receipts.retain_mut(|receipt| {
            if !team.has(&receipt.from) || now >= receipt.expires_ms {
                return false;
            }
            let waits = messages
                .iter()
                .any(|message| message.id == receipt.message && now < message.expires_ms);
            if receipt.state == MessageStatus::Queued {
                if gone {
                    receipt.state = MessageStatus::Revoked;
                } else if !waits {
                    receipt.state = MessageStatus::Expired;
                }
            }
            true
        });
        let receipts = &self.receipts;
        messages.retain(|message| {
            receipts.iter().any(|receipt| {
                receipt.message == message.id && receipt.state == MessageStatus::Queued
            })
        });
    }

    fn receipt(&self, receipt: &Receipt) -> MessageReceipt {
        MessageReceipt {
            message_id: receipt.message.clone(),
            recipient_member_id: self.member.clone(),
            recipient_identity: self.identity.clone(),
            status: receipt.state,
        }
    }
}

/// The document with the mail of a member. It may not be there yet.
struct Place {
    document: String,
    mail: Option<Mail>,
    version: u64,
}

/// A team as one round of an operation sees it.
struct Open {
    document: String,
    /// Without members when there is no such team.
    team: Team,
    exists: bool,
    version: u64,
    /// The names of the members that were looked for.
    aliases: HashMap<String, Option<String>>,
}

/// Why a round didn't get through.
enum Trouble {
    /// Somebody else wrote meanwhile.
    Conflict,
    Error(MailboxError),
}

impl From<MailboxError> for Trouble {
    fn from(error: MailboxError) -> Self {
        Self::Error(error)
    }
}

impl From<SetError> for Trouble {
    fn from(error: SetError) -> Self {
        match error {
            SetError::Conflict => Self::Conflict,
            SetError::Failed(_) => Self::Error(MailboxError::Unavailable),
        }
    }
}

pub(crate) struct Teams<'a> {
    pub(crate) store: &'a dyn Store,
    pub(crate) clock: &'a dyn Clock,
    pub(crate) lookup: &'a dyn Lookup,
}

impl Teams<'_> {
    pub(crate) fn create(&self, team: &str) -> Result<(), MailboxError> {
        validate_key(team)?;
        self.attempt(|| {
            let open = self.read_team(document(team))?;
            if open.exists {
                return Err(MailboxError::AlreadyExists.into());
            }
            if self.team_documents()?.len() >= MAX_TEAMS {
                return Err(MailboxError::CapacityExceeded.into());
            }
            let new = Team {
                name: team.to_owned(),
                ..Team::default()
            };
            let version = self.write(&open.document, &new, open.version)?;
            // Two processes can make the last team at the same time. Then both try again.
            if self.team_documents()?.len() > MAX_TEAMS {
                self.store.set(&open.document, Value::Null, version, &[])?;
                return Err(Trouble::Conflict);
            }
            Ok(())
        })
    }

    pub(crate) fn members(&self, team: &str) -> Result<Vec<MemberInfo>, MailboxError> {
        validate_key(team)?;
        self.attempt(|| {
            let mut open = self.open(team)?;
            self.drop_all_stale(&mut open)?;
            let members = open.team.members.iter();
            Ok(members.map(|member| open.info(member)).collect())
        })
    }

    pub(crate) fn enroll(&self, request: &EnrollRequest) -> Result<MemberInfo, MailboxError> {
        validate_key(&request.team)?;
        self.attempt(|| {
            let mut open = self.open(&request.team)?;
            let expected = &request.expected_identity;
            let alias = Some(request.alias.as_str());
            self.agent(&expected.terminal_id)?
                .filter(|live| live.identity == *expected && live.alias.as_deref() == alias)
                .ok_or(MailboxError::StaleIdentity)?;
            self.drop_all_stale(&mut open)?;
            let mut members = open.team.members.iter();
            if members.any(|member| member.identity == *expected) {
                return Err(MailboxError::AlreadyExists.into());
            }
            if open.team.members.len() >= MAX_MEMBERS {
                return Err(MailboxError::CapacityExceeded.into());
            }
            let now = self.clock.now_ms();
            let member = Member {
                id: self.new_id("member"),
                identity: expected.clone(),
                token_sha256: sha256(request.credential.as_bytes()),
                enrolled_ms: now,
                expires_ms: now + DAY_MS,
                extra: Extra::new(),
            };
            open.aliases
                .insert(member.id.clone(), Some(request.alias.clone()));
            let info = open.info(&member);
            open.team.members.push(member);
            self.write(&open.document, &open.team, open.version)?;
            Ok(info)
        })
    }

    pub(crate) fn revoke(&self, team: &str, member_id: &str) -> Result<(), MailboxError> {
        validate_key(team)?;
        self.attempt(|| {
            let mut open = self.read_team(document(team))?;
            if open.team.has(member_id) {
                self.remove(&mut open, &[member_id.to_owned()])
            } else {
                Ok(self.settle(&open.document, &[])?)
            }
        })
    }

    pub(crate) fn delete(&self, team: &str) -> Result<(), MailboxError> {
        validate_key(team)?;
        let document = document(team);
        let members = self.attempt(|| {
            let open = self.read_team(document.clone())?;
            if open.exists {
                self.store.set(&document, Value::Null, open.version, &[])?;
            }
            Ok(open.team.members)
        })?;
        let members: Vec<_> = members.into_iter().map(|member| member.id).collect();
        self.settle(&document, &members)
    }

    pub(crate) fn send_lookup(
        &self,
        credential: &str,
        key: &str,
    ) -> Result<MessageReceipt, MailboxError> {
        self.attempt(|| {
            let (mut open, sender) = self.authenticate(credential)?;
            validate_key(key)?;
            let places = self.all_mail(&open, &sender)?;
            let (mail, receipt) =
                find_receipt(&places, &sender.id, key).ok_or(MailboxError::NotFound)?;
            self.receipt_now(&mut open, mail, receipt)
        })
    }

    pub(crate) fn send(&self, request: &SendRequest) -> Result<MessageReceipt, MailboxError> {
        self.attempt(|| {
            let (mut open, sender) = self.authenticate(&request.credential)?;
            validate_key(&request.key)?;
            let ttl_secs = request.ttl_secs.unwrap_or(300);
            if !(1..=3600).contains(&ttl_secs) || request.body.len() > MAX_BODY_BYTES {
                return Err(MailboxError::InvalidParams.into());
            }
            // JSON keeps the fields apart. The name, the credential and the key are left out: they
            // don't make it another message.
            let digest =
                serde_json::to_vec(&(&request.expected_recipient, &request.body, ttl_secs))
                    .map_err(|_| MailboxError::InvalidParams)?;
            let digest = sha256(&digest);

            let places = self.all_mail(&open, &sender)?;
            if let Some((mail, receipt)) = find_receipt(&places, &sender.id, &request.key) {
                if receipt.body_sha256 != digest {
                    return Err(MailboxError::IdempotencyConflict.into());
                }
                return self.receipt_now(&mut open, mail, receipt);
            }
            let own = &places[0];
            let mut sending = own.mail.iter().flat_map(|mail| &mail.sending);
            let sending = sending.find(|sending| sending.key == request.key);
            if sending.is_some_and(|sending| sending.body_sha256 != digest) {
                return Err(MailboxError::IdempotencyConflict.into());
            }
            // A retry must not become a new message when its receipt is gone.
            let alias = request.to.as_ref().ok_or(MailboxError::NotFound)?;
            let mut members = open.team.members.iter();
            let recipient = members
                .find(|member| member.identity == request.expected_recipient)
                .cloned()
                .ok_or(MailboxError::RecipientUnavailable)?;
            self.drop_stale(&mut open, std::slice::from_ref(&recipient.id))?;
            if open.aliases.get(&recipient.id) != Some(&Some(alias.clone())) {
                return Err(MailboxError::RecipientUnavailable.into());
            }
            let document = open.mail_document(&recipient.id);
            let mut all = places.iter();
            let place = all
                .find(|place| place.document == document)
                .ok_or(Trouble::Conflict)?;
            let mut mail = place.mail.clone().unwrap_or_else(|| Mail::new(&recipient));
            if mail.messages.len() >= MAX_MESSAGES || mail.receipts.len() >= MAX_RECEIPTS {
                return Err(MailboxError::CapacityExceeded.into());
            }
            let now = self.clock.now_ms();
            let message = Message {
                id: self.new_id("message"),
                from: sender.id.clone(),
                alias: open.aliases.get(&sender.id).cloned().flatten(),
                body: request.body.clone(),
                created_ms: now,
                expires_ms: now + ttl_secs * 1000,
                extra: Extra::new(),
            };
            let receipt = Receipt {
                from: sender.id.clone(),
                key: request.key.clone(),
                message: message.id.clone(),
                body_sha256: digest.clone(),
                state: MessageStatus::Queued,
                expires_ms: now + DAY_MS,
                extra: Extra::new(),
            };
            let answer = mail.receipt(&receipt);
            mail.messages.push(message);
            mail.receipts.push(receipt);
            // JSON writes six bytes for some characters.
            if serde_json::to_vec(&mail).map_or(true, |bytes| bytes.len() > MAX_MAIL_BYTES) {
                return Err(MailboxError::CapacityExceeded.into());
            }
            if sending.is_none() && place.document != own.document {
                let mut mail = own.mail.clone().unwrap_or_else(|| Mail::new(&sender));
                // The receipts say it for what has arrived.
                mail.sending
                    .retain(|one| find_receipt(&places, &sender.id, &one.key).is_none());
                mail.sending.push(Sending {
                    key: request.key.clone(),
                    body_sha256: digest,
                    expires_ms: now + DAY_MS,
                    extra: Extra::new(),
                });
                self.write(&own.document, &mail, own.version)?;
            }
            self.write(&place.document, &mail, place.version)?;
            Ok(answer)
        })
    }

    pub(crate) fn poll(
        &self,
        credential: &str,
        limit: Option<usize>,
    ) -> Result<Vec<PolledMessage>, MailboxError> {
        self.attempt(|| {
            let (mut open, member) = self.authenticate(credential)?;
            let limit = limit.unwrap_or(16);
            if !(1..=32).contains(&limit) {
                return Err(MailboxError::InvalidParams.into());
            }
            let (mail, _) = self.read_mail(&open, &open.mail_document(&member.id))?;
            let messages = mail.map(|mail| mail.messages).unwrap_or_default();
            let mut senders: Vec<_> = messages.iter().map(|one| one.from.clone()).collect();
            senders.sort();
            senders.dedup();
            self.drop_stale(&mut open, &senders)?;
            let now = self.clock.now_ms();
            Ok(messages
                .into_iter()
                .filter_map(|message| {
                    let mut members = open.team.members.iter();
                    let sender = members.find(|member| member.id == message.from)?;
                    Some(PolledMessage {
                        message_id: message.id,
                        sender_identity: sender.identity.clone(),
                        sender_alias: message.alias,
                        body: message.body,
                        // Less than a second is still one second.
                        remaining_ttl_secs: message.expires_ms.saturating_sub(now).div_ceil(1000),
                    })
                })
                .take(limit)
                .collect())
        })
    }

    pub(crate) fn ack(
        &self,
        credential: &str,
        message_id: &str,
    ) -> Result<MessageReceipt, MailboxError> {
        self.attempt(|| {
            let (open, member) = self.authenticate(credential)?;
            let place = open.mail_document(&member.id);
            let (mail, version) = self.read_mail(&open, &place)?;
            let mut mail = mail.ok_or(MailboxError::NotFound)?;
            let mut receipts = mail.receipts.iter_mut();
            let receipt = receipts
                .find(|receipt| receipt.message == message_id)
                .ok_or(MailboxError::NotFound)?;
            let waited = receipt.state == MessageStatus::Queued;
            if waited {
                receipt.state = MessageStatus::Acked;
            }
            let receipt = receipt.clone();
            if waited {
                mail.messages.retain(|message| message.id != message_id);
                self.write(&place, &mail, version)?;
            }
            Ok(mail.receipt(&receipt))
        })
    }

    /// Runs `intent` until nobody else wrote in between.
    fn attempt<R>(
        &self,
        mut intent: impl FnMut() -> Result<R, Trouble>,
    ) -> Result<R, MailboxError> {
        for round in 0..TRIES {
            if round > 0 {
                self.clock.sleep_ms(5 + self.clock.random() % 40);
            }
            match intent() {
                Ok(result) => return Ok(result),
                Err(Trouble::Conflict) => {}
                Err(Trouble::Error(error)) => return Err(error),
            }
        }
        Err(MailboxError::Busy)
    }

    fn new_id(&self, what: &str) -> String {
        format!("{what}-{:016x}", self.clock.random())
    }

    fn read<T: DeserializeOwned>(&self, document: &str) -> Result<(Option<T>, u64), MailboxError> {
        let read = self.store.get(document);
        let (value, version) = read.map_err(|_| MailboxError::Unavailable)?;
        // The error would show what is in the document.
        let value = serde_json::from_value(value).map_err(|_| MailboxError::Unavailable)?;
        Ok((value, version))
    }

    fn write(&self, document: &str, value: &impl Serialize, version: u64) -> Result<u64, Trouble> {
        let value = serde_json::to_value(value).map_err(|_| MailboxError::Unavailable)?;
        Ok(self.store.set(document, value, version, &[])?)
    }

    fn documents(&self, prefix: &str) -> Result<Vec<String>, MailboxError> {
        let names = self.lookup.documents(prefix);
        names.map_err(|_| MailboxError::Unavailable)
    }

    fn agent(&self, terminal: &str) -> Result<Option<CurrentIdentity>, MailboxError> {
        let agent = self.lookup.agent(terminal);
        agent.map_err(|_| MailboxError::Unavailable)
    }

    /// The documents of the teams, without those of their members.
    fn team_documents(&self) -> Result<Vec<String>, MailboxError> {
        let mut names = self.documents(PREFIX)?;
        names.retain(|name| !name[PREFIX.len()..].contains('.'));
        Ok(names)
    }

    fn read_team(&self, document: String) -> Result<Open, MailboxError> {
        let (team, version) = self.read::<Team>(&document)?;
        Ok(Open {
            document,
            exists: team.is_some(),
            team: team.unwrap_or_default(),
            version,
            aliases: HashMap::new(),
        })
    }

    fn open(&self, team: &str) -> Result<Open, MailboxError> {
        let open = self.read_team(document(team))?;
        open.exists.then_some(open).ok_or(MailboxError::NotFound)
    }

    /// The member that a credential belongs to, and its team.
    fn authenticate(&self, credential: &str) -> Result<(Open, Member), Trouble> {
        let hash = sha256(credential.as_bytes());
        for document in self.team_documents()? {
            let mut open = self.read_team(document)?;
            let mut members = open.team.members.iter();
            let Some(member) = members.find(|member| member.token_sha256 == hash).cloned() else {
                continue;
            };
            self.drop_stale(&mut open, std::slice::from_ref(&member.id))?;
            if open.team.has(&member.id) {
                return Ok((open, member));
            }
        }
        Err(MailboxError::Unauthorized.into())
    }

    /// Removes the members whose time is over, and those of `asked` whose agent is not the same
    /// any more.
    fn drop_stale(&self, open: &mut Open, asked: &[String]) -> Result<(), Trouble> {
        let now = self.clock.now_ms();
        let mut gone = Vec::new();
        for member in &open.team.members {
            if now >= member.expires_ms {
                gone.push(member.id.clone());
            } else if asked.contains(&member.id) {
                let live = self.agent(&member.identity.terminal_id)?;
                match live.filter(|live| live.identity == member.identity) {
                    Some(live) => {
                        open.aliases.insert(member.id.clone(), live.alias);
                    }
                    None => gone.push(member.id.clone()),
                }
            }
        }
        if gone.is_empty() {
            return Ok(());
        }
        self.remove(open, &gone)
    }

    fn drop_all_stale(&self, open: &mut Open) -> Result<(), Trouble> {
        let members = open.team.members.iter();
        let all: Vec<_> = members.map(|member| member.id.clone()).collect();
        self.drop_stale(open, &all)
    }

    fn remove(&self, open: &mut Open, gone: &[String]) -> Result<(), Trouble> {
        open.team
            .members
            .retain(|member| !gone.contains(&member.id));
        open.version = self.write(&open.document, &open.team, open.version)?;
        Ok(self.settle(&open.document, gone)?)
    }

    /// Brings all mail of a team in line with its members, after `gone` left it.
    fn settle(&self, team: &str, gone: &[String]) -> Result<(), MailboxError> {
        let gone: Vec<_> = gone
            .iter()
            .map(|member| mail_document(team, member))
            .collect();
        let mut documents: BTreeSet<_> = self.documents(&format!("{team}."))?.into_iter().collect();
        documents.extend(gone.iter().cloned());
        for document in documents {
            self.attempt(|| {
                let open = self.read_team(team.to_owned())?;
                let (mail, version) = self.read_mail(&open, &document)?;
                if mail.is_none() && gone.contains(&document) {
                    // So a send that saw this member before can't write any more.
                    self.store.set(&document, Value::Null, version, &[])?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Everything that waits in a team, tidy, with the mail of `first` first: a send that is
    /// finished later than that is read has changed it. Every member is there, also without mail.
    fn all_mail(&self, open: &Open, first: &Member) -> Result<Vec<Place>, Trouble> {
        let mut documents = vec![open.mail_document(&first.id)];
        let members = open.team.members.iter();
        documents.extend(members.map(|member| open.mail_document(&member.id)));
        // Those who left have receipts.
        documents.extend(self.documents(&format!("{}.", open.document))?);
        let mut places: Vec<Place> = Vec::new();
        for document in documents {
            if places.iter().any(|place| place.document == document) {
                continue;
            }
            let (mail, version) = self.read_mail(open, &document)?;
            places.push(Place {
                document,
                mail,
                version,
            });
        }
        self.confirm(open)?;
        Ok(places)
    }

    /// The mail of one member, tidy. What was dropped goes from the document too.
    fn read_mail(&self, open: &Open, document: &str) -> Result<(Option<Mail>, u64), Trouble> {
        let (mail, version) = self.read::<Mail>(document)?;
        let Some(before) = mail else {
            return Ok((None, version));
        };
        let mut mail = before.clone();
        mail.tidy(&open.team, self.clock.now_ms());
        let nobodys = !open.team.has(&mail.member) && mail.receipts.is_empty();
        if mail == before && !nobodys {
            return Ok((Some(mail), version));
        }
        // A member that this team doesn't have may just be newer than it.
        self.confirm(open)?;
        if nobodys {
            let version = self.store.set(document, Value::Null, version, &[])?;
            return Ok((None, version));
        }
        let version = self.write(document, &mail, version)?;
        Ok((Some(mail), version))
    }

    /// Whether the team is still the one that was read.
    fn confirm(&self, open: &Open) -> Result<(), Trouble> {
        let read = self.store.get(&open.document);
        let (_, version) = read.map_err(|_| MailboxError::Unavailable)?;
        if version == open.version {
            Ok(())
        } else {
            Err(Trouble::Conflict)
        }
    }

    /// A receipt after a look at whether its recipient still runs.
    fn receipt_now(
        &self,
        open: &mut Open,
        mail: &Mail,
        receipt: &Receipt,
    ) -> Result<MessageReceipt, Trouble> {
        let mut answer = mail.receipt(receipt);
        if receipt.state == MessageStatus::Queued {
            self.drop_stale(open, std::slice::from_ref(&mail.member))?;
            if !open.team.has(&mail.member) {
                answer.status = MessageStatus::Revoked;
            }
        }
        Ok(answer)
    }
}

impl Open {
    fn info(&self, member: &Member) -> MemberInfo {
        MemberInfo {
            member_id: member.id.clone(),
            identity: member.identity.clone(),
            current_alias: self.aliases.get(&member.id).cloned().flatten(),
        }
    }

    fn mail_document(&self, member: &str) -> String {
        mail_document(&self.document, member)
    }
}

fn find_receipt<'a>(
    places: &'a [Place],
    sender: &str,
    key: &str,
) -> Option<(&'a Mail, &'a Receipt)> {
    let mut mails = places.iter().filter_map(|place| place.mail.as_ref());
    mails.find_map(|mail| {
        let mut receipts = mail.receipts.iter();
        let receipt = receipts.find(|receipt| receipt.from == sender && receipt.key == key)?;
        Some((mail, receipt))
    })
}

/// The document of a team. A name that gets too long there is written as its hash.
fn document(team: &str) -> String {
    let name = part(team);
    if name.len() <= MAX_NAME_PART {
        format!("{PREFIX}{name}")
    } else {
        // `part` never writes an x after the underscore.
        format!("{PREFIX}_x{}", &sha256(team.as_bytes())[..40])
    }
}

fn mail_document(team: &str, member: &str) -> String {
    format!("{team}.{}", part(member))
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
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
