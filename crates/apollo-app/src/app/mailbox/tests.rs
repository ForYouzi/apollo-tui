//! Teams on a store that has real versions, as core does it. Agents are only names, and no real
//! message or credential is used.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde_json::json;

use super::*;
use crate::agent_resume::AgentSessionRefKind;
use crate::shared::sync::Emit;

const TEAM: &str = "fixture-team";
const BODY: &str = "synthetic mailbox test payload";
const DAY: u64 = 24 * 60 * 60;

type Hook = Box<dyn FnMut(&Fake, &str, &str) + Send>;

/// Core as far as the teams need it. Every method takes one lock, as core answers one call at a
/// time.
#[derive(Default)]
struct Fake {
    now: AtomicU64,
    random: AtomicU64,
    docs: Mutex<BTreeMap<String, (Value, u64)>>,
    agents: Mutex<HashMap<String, CurrentIdentity>>,
    /// Core doesn't answer.
    away: Mutex<bool>,
    /// Runs before each call, and stands for what others do meanwhile.
    hook: Mutex<Option<Hook>>,
}

impl Fake {
    fn new() -> Self {
        let fake = Self::default();
        fake.now.store(1_000_000, Ordering::Relaxed);
        fake
    }

    fn teams(&self) -> Teams<'_> {
        Teams {
            store: self,
            clock: self,
            lookup: self,
        }
    }

    fn pass(&self, secs: u64) {
        self.sleep_ms(secs * 1000);
    }

    fn run(&self, index: usize) {
        self.set_agent(index, current_identity(index));
    }

    fn agent(&self, index: usize) -> CurrentIdentity {
        self.agents.lock().unwrap()[&terminal(index)].clone()
    }

    fn set_agent(&self, index: usize, agent: CurrentIdentity) {
        self.agents.lock().unwrap().insert(terminal(index), agent);
    }

    fn end(&self, index: usize) -> CurrentIdentity {
        self.agents
            .lock()
            .unwrap()
            .remove(&terminal(index))
            .unwrap()
    }

    fn rename(&self, index: usize, alias: Option<String>) {
        let mut agent = self.agent(index);
        agent.alias = alias;
        self.set_agent(index, agent);
    }

    /// Another conversation in the same terminal, under the same name.
    fn replace(&self, index: usize) -> AgentIdentity {
        let mut agent = self.agent(index);
        agent.identity.incarnation += 1;
        agent.identity.session_value.push_str("-replacement");
        self.set_agent(index, agent.clone());
        agent.identity
    }

    fn on_call(&self, hook: impl FnMut(&Fake, &str, &str) + Send + 'static) {
        *self.hook.lock().unwrap() = Some(Box::new(hook));
    }

    fn call(&self, call: &str, name: &str) -> Result<(), String> {
        // Out of its place while it runs, so that its own calls are plain.
        let hook = self.hook.lock().unwrap().take();
        if let Some(mut hook) = hook {
            hook(self, call, name);
            self.hook.lock().unwrap().get_or_insert(hook);
        }
        if *self.away.lock().unwrap() {
            return Err("lost".into());
        }
        Ok(())
    }

    /// The names and values of all documents that weren't deleted.
    fn stored(&self) -> Vec<(String, Value)> {
        let docs = self.docs.lock().unwrap();
        docs.iter()
            .filter(|(_, (value, _))| !value.is_null())
            .map(|(name, (value, _))| (name.clone(), value.clone()))
            .collect()
    }
}

impl Store for Fake {
    fn get(&self, name: &str) -> Result<(Value, u64), String> {
        self.call("get", name)?;
        let docs = self.docs.lock().unwrap();
        Ok(docs.get(name).cloned().unwrap_or_default())
    }

    fn set(&self, name: &str, value: Value, version: u64, _: &[Emit]) -> Result<u64, SetError> {
        self.call("set", name).map_err(SetError::Failed)?;
        assert!(name.len() <= 128, "{name}");
        assert!(name.bytes().all(|byte| byte.is_ascii_lowercase()
            || byte.is_ascii_digit()
            || b"-_.".contains(&byte)));
        assert!(crate::shared::names::is_ephemeral(name));
        assert!(value.to_string().len() <= 1 << 20);
        let mut docs = self.docs.lock().unwrap();
        let entry = docs.entry(name.to_owned()).or_default();
        if entry.1 != version {
            return Err(SetError::Conflict);
        }
        *entry = (value, version + 1);
        Ok(version + 1)
    }
}

impl Clock for Fake {
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::Relaxed)
    }

    fn random(&self) -> u64 {
        self.random.fetch_add(1, Ordering::Relaxed)
    }

    fn sleep_ms(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::Relaxed);
        std::thread::yield_now();
    }
}

impl Lookup for Fake {
    fn documents(&self, prefix: &str) -> Result<Vec<String>, String> {
        self.call("list", prefix)?;
        let mut names: Vec<_> = self.stored().into_iter().map(|(name, _)| name).collect();
        names.retain(|name| name.starts_with(prefix));
        Ok(names)
    }

    fn agent(&self, terminal: &str) -> Result<Option<CurrentIdentity>, String> {
        self.call("agent", terminal)?;
        Ok(self.agents.lock().unwrap().get(terminal).cloned())
    }
}

fn terminal(index: usize) -> String {
    format!("t{index}")
}

fn identity(index: usize) -> AgentIdentity {
    AgentIdentity {
        server_id: "fixture-server".into(),
        terminal_id: terminal(index),
        incarnation: 1,
        agent: "fixture-agent".into(),
        session_kind: AgentSessionRefKind::Id,
        session_value: format!("fixture-session-{index}"),
    }
}

fn current_identity(index: usize) -> CurrentIdentity {
    CurrentIdentity {
        identity: identity(index),
        alias: Some(alias(index)),
    }
}

fn alias(index: usize) -> String {
    format!("fixture-agent-{index}")
}

fn credential(index: usize) -> String {
    // Always the same test data, never a real credential.
    format!("{index:064x}")
}

fn enrollment(team: &str, index: usize) -> EnrollRequest {
    EnrollRequest {
        team: team.into(),
        alias: alias(index),
        expected_identity: identity(index),
        credential: credential(index),
    }
}

fn request(sender: usize, recipient: usize, key: &str) -> SendRequest {
    SendRequest {
        credential: credential(sender),
        key: key.into(),
        to: Some(alias(recipient)),
        expected_recipient: identity(recipient),
        body: BODY.into(),
        ttl_secs: None,
    }
}

#[track_caller]
fn assert_error<T: Debug>(result: Result<T, MailboxError>, expected: MailboxError) {
    assert_eq!(result.unwrap_err(), expected);
}

struct Fixture {
    fake: Fake,
    members: Vec<MemberInfo>,
}

impl Fixture {
    fn new(count: usize) -> Self {
        let fake = Fake::new();
        fake.teams().create(TEAM).unwrap();
        let members = (0..count)
            .map(|index| {
                fake.run(index);
                fake.teams().enroll(&enrollment(TEAM, index)).unwrap()
            })
            .collect();
        Self { fake, members }
    }

    fn teams(&self) -> Teams<'_> {
        self.fake.teams()
    }

    fn send(&self, sender: usize, recipient: usize, key: &str) -> MessageReceipt {
        let request = request(sender, recipient, key);
        self.teams().send(&request).unwrap()
    }

    fn lookup(&self, sender: usize, key: &str) -> MessageReceipt {
        self.teams().send_lookup(&credential(sender), key).unwrap()
    }

    fn ack(&self, recipient: usize, message_id: &str) -> MessageReceipt {
        self.teams()
            .ack(&credential(recipient), message_id)
            .unwrap()
    }

    fn poll(&self, recipient: usize) -> Vec<PolledMessage> {
        self.teams().poll(&credential(recipient), Some(32)).unwrap()
    }

    fn members(&self) -> Vec<MemberInfo> {
        self.teams().members(TEAM).unwrap()
    }

    /// The document with the mail of a member.
    fn mail(&self, member: usize) -> Value {
        let name = mail_document(&document(TEAM), &self.members[member].member_id);
        self.fake.docs.lock().unwrap()[&name].0.clone()
    }
}

#[test]
fn a_team_has_a_name_of_its_own_and_there_are_eight_at_most() {
    let fake = Fake::new();
    let teams = fake.teams();
    assert_error(teams.members(TEAM), MailboxError::NotFound);
    for invalid in [
        "",
        "contains space",
        "non-ascii-é",
        "dot.name",
        "slash/name",
        "line\n",
        &"a".repeat(65),
    ] {
        assert_error(teams.create(invalid), MailboxError::InvalidParams);
    }
    let longest = "A_0-".repeat(16);
    teams.create(&longest).unwrap();
    assert_error(teams.create(&longest), MailboxError::AlreadyExists);
    assert!(teams.members(&longest).unwrap().is_empty());
    // Each of them has a document of its own.
    for name in ["demo", "Demo", &"A".repeat(30)] {
        teams.create(name).unwrap();
    }
    for index in 4..8 {
        teams.create(&format!("team-{index}")).unwrap();
    }
    assert_error(teams.create("ninth"), MailboxError::CapacityExceeded);
    teams.delete(&longest).unwrap();
    teams.delete(&longest).unwrap();
    teams.create("ninth").unwrap();
}

#[test]
fn two_processes_that_make_the_last_team_at_once_make_one() {
    let fake = Fake::new();
    for index in 0..7 {
        fake.teams().create(&format!("team-{index}")).unwrap();
    }
    let mut done = false;
    fake.on_call(move |fake, call, name| {
        if call == "set" && name == "tui.team.mine" && !std::mem::replace(&mut done, true) {
            fake.teams().create("theirs").unwrap();
        }
    });
    assert_error(fake.teams().create("mine"), MailboxError::CapacityExceeded);
    let names: Vec<_> = fake.stored().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names.len(), 8);
    assert!(names.contains(&"tui.team.theirs".to_owned()));
}

#[test]
fn enrollment_requires_exact_current_identity_and_alias_and_caps_each_team_at_sixteen() {
    let mut f = Fixture::new(1);
    assert_error(
        f.teams().enroll(&enrollment("missing", 0)),
        MailboxError::NotFound,
    );
    assert_error(
        f.teams().enroll(&enrollment(TEAM, 0)),
        MailboxError::AlreadyExists,
    );
    assert_error(
        f.teams().enroll(&enrollment(TEAM, 1)),
        MailboxError::StaleIdentity,
    );
    f.fake.run(1);
    let mut wrong_alias = enrollment(TEAM, 1);
    wrong_alias.alias = alias(0);
    assert_error(f.teams().enroll(&wrong_alias), MailboxError::StaleIdentity);
    // Every identity component is a fence, not just terminal or session ID.
    for field in 0..6 {
        let mut stale = enrollment(TEAM, 1);
        match field {
            0 => stale.expected_identity.server_id.push_str("-other"),
            1 => stale.expected_identity.terminal_id.push_str("-other"),
            2 => stale.expected_identity.incarnation += 1,
            3 => stale.expected_identity.agent.push_str("-other"),
            4 => stale.expected_identity.session_kind = AgentSessionRefKind::Path,
            _ => stale.expected_identity.session_value.push_str("-other"),
        }
        assert_error(f.teams().enroll(&stale), MailboxError::StaleIdentity);
    }
    (1..17).for_each(|index| f.fake.run(index));
    for index in 1..16 {
        let member = f.teams().enroll(&enrollment(TEAM, index)).unwrap();
        assert_eq!(member.identity, identity(index));
        assert_eq!(member.current_alias, Some(alias(index)));
        assert!(!member.member_id.is_empty());
        assert!(f
            .members
            .iter()
            .all(|old| old.member_id != member.member_id));
        f.members.push(member);
    }
    assert_error(
        f.teams().enroll(&enrollment(TEAM, 16)),
        MailboxError::CapacityExceeded,
    );
    assert_eq!(f.teams().members(TEAM).unwrap().len(), 16);
    f.teams().create("independent").unwrap();
    let mut other_request = enrollment("independent", 0);
    other_request.credential = credential(100);
    let independent = f.teams().enroll(&other_request).unwrap();
    assert_ne!(independent.member_id, f.members[0].member_id);
    assert_eq!(independent.identity, f.members[0].identity);
    f.teams().revoke(TEAM, &f.members[0].member_id).unwrap();
    f.teams().revoke(TEAM, &f.members[0].member_id).unwrap();
    let replacement = f.teams().enroll(&enrollment(TEAM, 0)).unwrap();
    assert!(f
        .members
        .iter()
        .all(|old| old.member_id != replacement.member_id));
    assert_ne!(replacement.member_id, independent.member_id);
    assert_eq!(f.teams().members("independent").unwrap(), vec![independent]);
}

#[test]
fn forged_credentials_cross_team_sends_and_foreign_ack_are_rejected() {
    let f = Fixture::new(3);
    let receipt = f.send(0, 1, "owned");
    let forged = credential(999);
    let mut forged_send = request(0, 1, "forged");
    forged_send.credential = forged.clone();
    assert_error(f.teams().send(&forged_send), MailboxError::Unauthorized);
    assert_error(
        f.teams().send_lookup(&forged, "owned"),
        MailboxError::Unauthorized,
    );
    assert_error(f.teams().poll(&forged, None), MailboxError::Unauthorized);
    assert_error(
        f.teams().ack(&forged, &receipt.message_id),
        MailboxError::Unauthorized,
    );
    for non_recipient in [0, 2] {
        assert_error(
            f.teams()
                .ack(&credential(non_recipient), &receipt.message_id),
            MailboxError::NotFound,
        );
        assert!(f
            .teams()
            .poll(&credential(non_recipient), None)
            .unwrap()
            .is_empty());
    }
    assert_error(
        f.teams().send_lookup(&credential(2), "owned"),
        MailboxError::NotFound,
    );
    f.teams().create("other-team").unwrap();
    let mut other_enrollment = enrollment("other-team", 0);
    other_enrollment.credential = credential(100);
    let other = f.teams().enroll(&other_enrollment).unwrap();
    let mut cross_team = request(0, 1, "owned");
    cross_team.credential = credential(100);
    assert_error(
        f.teams().send(&cross_team),
        MailboxError::RecipientUnavailable,
    );
    assert_error(
        f.teams().send_lookup(&credential(100), "owned"),
        MailboxError::NotFound,
    );
    f.teams().revoke(TEAM, &other.member_id).unwrap();
    assert_eq!(f.teams().members("other-team").unwrap(), vec![other]);
    assert_eq!(f.teams().poll(&credential(1), None).unwrap().len(), 1);
}

#[test]
fn send_validates_key_utf8_byte_length_ttl_and_exact_canonical_recipient() {
    let f = Fixture::new(2);
    for invalid in [
        "".to_owned(),
        "bad key".into(),
        "é".into(),
        "bad.key".into(),
        "k".repeat(65),
    ] {
        let mut send = request(0, 1, &invalid);
        assert_error(f.teams().send(&send), MailboxError::InvalidParams);
        assert_error(
            f.teams().send_lookup(&credential(0), &invalid),
            MailboxError::InvalidParams,
        );
        send.to = None;
        assert_error(f.teams().send(&send), MailboxError::InvalidParams);
    }
    for ttl in [0, 3601, u64::MAX] {
        let mut send = request(0, 1, "invalid-ttl");
        send.ttl_secs = Some(ttl);
        assert_error(f.teams().send(&send), MailboxError::InvalidParams);
    }
    let mut too_large = request(0, 1, "too-large");
    too_large.body = "é".repeat(2049);
    assert_error(f.teams().send(&too_large), MailboxError::InvalidParams);
    for alias in ["missing", "FIXTURE-AGENT-1", "fixture-agent-1 ", ""] {
        let mut send = request(0, 1, "unavailable");
        send.to = Some(alias.into());
        assert_error(f.teams().send(&send), MailboxError::RecipientUnavailable);
    }
    let mut wrong_identity = request(0, 1, "wrong-identity");
    wrong_identity.expected_recipient.incarnation += 1;
    assert_error(
        f.teams().send(&wrong_identity),
        MailboxError::RecipientUnavailable,
    );
    let mut valid = request(0, 1, &"A_9-".repeat(16));
    valid.body = "é".repeat(2048);
    valid.ttl_secs = Some(3600);
    let receipt = f.teams().send(&valid).unwrap();
    assert_eq!(receipt.recipient_identity, identity(1));
    assert_eq!(receipt.recipient_member_id, f.members[1].member_id);
    assert_eq!(receipt.status, MessageStatus::Queued);
    let polled = f.teams().poll(&credential(1), None).unwrap();
    assert_eq!(polled[0].body.len(), 4096);
    assert_eq!(polled[0].remaining_ttl_secs, 3600);
    let mut minimum = request(0, 1, "minimum-ttl");
    minimum.ttl_secs = Some(1);
    f.teams().send(&minimum).unwrap();
}

#[test]
fn polling_is_fifo_nondestructive_bounded_and_contains_only_recipient_messages() {
    let f = Fixture::new(3);
    let receipts = (0..33)
        .map(|index| f.send(0, 1, &format!("fifo-{index}")))
        .collect::<Vec<_>>();
    f.send(0, 2, "someone-else");
    let first = f.teams().poll(&credential(1), None).unwrap();
    assert_eq!(first.len(), 16);
    for (message, receipt) in first.iter().zip(&receipts) {
        assert_eq!(message.message_id, receipt.message_id);
        assert_eq!(message.sender_identity, identity(0));
        assert_eq!(message.sender_alias, Some(alias(0)));
        assert_eq!(message.body, BODY);
        assert_eq!(message.remaining_ttl_secs, 300);
    }
    assert_eq!(f.teams().poll(&credential(1), None).unwrap(), first);
    assert_eq!(f.teams().poll(&credential(1), Some(1)).unwrap(), first[..1]);
    let maximum = f.teams().poll(&credential(1), Some(32)).unwrap();
    assert_eq!(maximum.len(), 32);
    assert_eq!(maximum.last().unwrap().message_id, receipts[31].message_id);
    for invalid in [0, 33, usize::MAX] {
        assert_error(
            f.teams().poll(&credential(1), Some(invalid)),
            MailboxError::InvalidParams,
        );
    }
    assert_eq!(f.teams().poll(&credential(2), None).unwrap().len(), 1);
    assert!(f.teams().poll(&credential(0), None).unwrap().is_empty());
    f.ack(1, &receipts[0].message_id);
    assert_eq!(
        f.teams().poll(&credential(1), Some(1)).unwrap()[0].message_id,
        receipts[1].message_id
    );
}

#[test]
fn ack_is_recipient_only_idempotent_and_retains_receipt_without_redelivery() {
    let f = Fixture::new(3);
    let receipt = f.send(0, 1, "ack-once");
    let acked = f.ack(1, &receipt.message_id);
    assert_eq!(acked.status, MessageStatus::Acked);
    assert_eq!(acked.message_id, receipt.message_id);
    assert_eq!(acked.recipient_identity, identity(1));
    assert_eq!(f.ack(1, &receipt.message_id), acked);
    assert_eq!(f.lookup(0, "ack-once"), acked);
    assert_eq!(f.send(0, 1, "ack-once"), acked);
    assert!(f.teams().poll(&credential(1), None).unwrap().is_empty());
    assert_error(
        f.teams().ack(&credential(2), &receipt.message_id),
        MailboxError::NotFound,
    );
    assert_error(
        f.teams().ack(&credential(1), "unknown-message"),
        MailboxError::NotFound,
    );
    let second = f.send(0, 1, "ack-next");
    assert_ne!(second.message_id, receipt.message_id);
}

#[test]
fn unrelated_ack_is_indistinguishable_from_unknown_message_and_does_not_mutate_queue() {
    let f = Fixture::new(3);
    let receipt = f.send(0, 1, "private-receipt");
    let unknown = f.teams().ack(&credential(2), "unknown-message");
    assert_error(unknown.clone(), MailboxError::NotFound);
    assert_eq!(f.teams().ack(&credential(2), &receipt.message_id), unknown,);
    f.teams().create("other-team").unwrap();
    let mut other_enrollment = enrollment("other-team", 1);
    other_enrollment.credential = credential(100);
    f.teams().enroll(&other_enrollment).unwrap();
    assert_error(
        f.teams().ack(&credential(100), &receipt.message_id),
        MailboxError::NotFound,
    );
    assert_eq!(f.lookup(0, "private-receipt"), receipt);
    let queued = f.teams().poll(&credential(1), None).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].message_id, receipt.message_id);
    assert_eq!(f.ack(1, &receipt.message_id).status, MessageStatus::Acked);
}

#[test]
fn dedupe_precedes_alias_lookup_normalizes_default_ttl_and_rejects_changed_payload() {
    let f = Fixture::new(3);
    let original = f.send(0, 1, "stable-key");
    f.fake.pass(10);
    let mut retry = request(0, 1, "stable-key");
    retry.to = Some("no-longer-resolves".into());
    retry.ttl_secs = Some(300);
    assert_eq!(f.teams().send(&retry).unwrap(), original);
    retry.to = None;
    assert_eq!(f.teams().send(&retry).unwrap(), original);
    assert_eq!(f.lookup(0, "stable-key"), original);
    let queued = f.teams().poll(&credential(1), None).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].remaining_ttl_secs, 290);
    for change in 0..3 {
        let mut conflict = retry.clone();
        match change {
            0 => conflict.body.push('!'),
            1 => conflict.ttl_secs = Some(301),
            _ => conflict.expected_recipient = identity(2),
        }
        assert_error(f.teams().send(&conflict), MailboxError::IdempotencyConflict);
    }
    assert_eq!(f.lookup(0, "stable-key"), original);
    let independent = f.send(2, 1, "stable-key");
    assert_ne!(independent.message_id, original.message_id);
}

#[test]
fn retry_only_send_never_creates_a_message_when_receipt_is_missing() {
    let f = Fixture::new(2);
    assert_error(
        f.teams().send_lookup(&credential(0), "absent"),
        MailboxError::NotFound,
    );
    let mut retry = request(0, 1, "absent");
    retry.to = None;
    assert_error(f.teams().send(&retry), MailboxError::NotFound);
    assert!(f.teams().poll(&credential(1), None).unwrap().is_empty());
    let receipt = f.send(0, 1, "absent");
    assert_eq!(f.lookup(0, "absent"), receipt);
    // A lookup is not permission to insert if its receipt has since vanished.
    // Retire and re-enroll the sender using the same synthetic token, so auth
    // succeeds but the old sender-member's dedupe namespace no longer exists.
    f.teams().revoke(TEAM, &f.members[0].member_id).unwrap();
    let fresh = f.teams().enroll(&enrollment(TEAM, 0)).unwrap();
    assert_ne!(fresh.member_id, f.members[0].member_id);
    assert_error(f.teams().send(&retry), MailboxError::NotFound);
    assert!(f.teams().poll(&credential(1), None).unwrap().is_empty());
}

#[test]
fn renames_and_cleared_aliases_preserve_pinned_queues_and_freeze_sender_alias() {
    let f = Fixture::new(2);
    let old = f.send(0, 1, "before-rename");
    f.fake.rename(0, Some("renamed-sender".into()));
    f.fake.rename(1, Some("renamed-recipient".into()));
    let members = f.teams().members(TEAM).unwrap();
    for (index, original) in f.members.iter().enumerate() {
        let member = members
            .iter()
            .find(|member| member.member_id == original.member_id)
            .unwrap();
        assert_eq!(member.identity, original.identity);
        assert_eq!(member.current_alias, f.fake.agent(index).alias);
    }
    let mut renamed = request(0, 1, "after-rename");
    renamed.to = f.fake.agent(1).alias;
    let new = f.teams().send(&renamed).unwrap();
    assert_eq!(new.recipient_member_id, old.recipient_member_id);
    f.fake.rename(0, None);
    f.fake.rename(1, None);
    // Each operation must use the supplied live aliases without depending on
    // the maintenance reconcile having run first.
    let queued = f.teams().poll(&credential(1), None).unwrap();
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].sender_alias, Some(alias(0)));
    assert_eq!(queued[1].sender_alias.as_deref(), Some("renamed-sender"));
    assert_eq!(queued[0].message_id, old.message_id);
    assert_eq!(queued[1].message_id, new.message_id);
    assert_error(
        f.teams().send(&request(0, 1, "old-alias")),
        MailboxError::RecipientUnavailable,
    );
    assert_eq!(f.send(0, 1, "before-rename"), old);
    assert_eq!(f.lookup(0, "before-rename"), old);
    let members = f.teams().members(TEAM).unwrap();
    assert!(members.iter().all(|member| member.current_alias.is_none()));
    f.fake.rename(1, Some(alias(1)));
    f.send(0, 1, "unnamed-sender");
    let queued = f.teams().poll(&credential(1), None).unwrap();
    assert_eq!(queued[2].sender_alias, None);
}

#[test]
fn message_expiry_removes_payload_without_extending_or_requeueing_receipts() {
    let f = Fixture::new(2);
    let mut send = request(0, 1, "short-lived");
    send.ttl_secs = Some(1);
    let first = f.teams().send(&send).unwrap();
    f.fake.pass(1);
    let expired = f.lookup(0, "short-lived");
    assert_eq!(expired.status, MessageStatus::Expired);
    assert_eq!(expired.message_id, first.message_id);
    assert_eq!(f.teams().send(&send).unwrap(), expired);
    assert_eq!(f.ack(1, &first.message_id), expired);
    assert!(f.teams().poll(&credential(1), None).unwrap().is_empty());
    let acked_id = f.send(0, 1, "acked-before-expiry").message_id;
    f.ack(1, &acked_id);
    f.fake.pass(300);
    assert_eq!(
        f.lookup(0, "acked-before-expiry").status,
        MessageStatus::Acked
    );
    // TTL expiry frees all recipient queue slots but keeps dedupe receipts.
    for index in 0..64 {
        let mut send = request(0, 1, &format!("expire-{index}"));
        send.ttl_secs = Some(1);
        f.teams().send(&send).unwrap();
    }
    f.fake.pass(1);
    f.send(0, 1, "after-expiry");
    assert_eq!(f.teams().poll(&credential(1), None).unwrap().len(), 1);
    assert_eq!(f.lookup(0, "expire-0").status, MessageStatus::Expired);
}

#[test]
fn recipient_capacity_rejects_atomically_and_ack_releases_exactly_one_slot() {
    let f = Fixture::new(3);
    let receipts = (0..64)
        .map(|index| f.send(0, 1, &format!("slot-{index}")))
        .collect::<Vec<_>>();
    assert_error(
        f.teams().send(&request(0, 1, "overflow")),
        MailboxError::CapacityExceeded,
    );
    assert_error(
        f.teams().send_lookup(&credential(0), "overflow"),
        MailboxError::NotFound,
    );
    assert_eq!(f.send(0, 1, "slot-0"), receipts[0]);
    assert_eq!(f.lookup(0, "slot-63"), receipts[63]);
    f.send(0, 2, "other-queue");
    f.ack(1, &receipts[0].message_id);
    f.send(0, 1, "overflow");
    assert_error(
        f.teams().send(&request(0, 1, "overflow-again")),
        MailboxError::CapacityExceeded,
    );
    assert_eq!(f.lookup(0, "slot-0").status, MessageStatus::Acked);
    assert_eq!(
        f.teams().poll(&credential(1), Some(1)).unwrap()[0].message_id,
        receipts[1].message_id
    );
}

#[test]
fn public_results_serialize_without_credentials_and_debug_redacts_credentials_hashes_and_bodies() {
    let f = Fixture::new(2);
    let receipt = f.send(0, 1, "redaction");
    let queued = f.teams().poll(&credential(1), None).unwrap();
    let members = f.teams().members(TEAM).unwrap();
    let diagnostics = format!(
        "{:?} {:?} {:?}",
        enrollment(TEAM, 0),
        request(0, 1, "redaction"),
        queued,
    );
    for secret in [
        credential(0),
        credential(1),
        BODY.into(),
        sha256(credential(0).as_bytes()),
    ] {
        assert!(
            !diagnostics.contains(&secret),
            "Debug exposed a synthetic secret"
        );
    }
    fn assert_response_traits<
        T: serde::Serialize + serde::de::DeserializeOwned + schemars::JsonSchema,
    >() {
    }
    assert_response_traits::<MemberInfo>();
    assert_response_traits::<MessageReceipt>();
    assert_response_traits::<super::PolledMessage>();
    assert_response_traits::<MessageStatus>();
    assert_eq!(
        serde_json::from_value::<MessageReceipt>(serde_json::to_value(&receipt).unwrap()).unwrap(),
        receipt,
    );
    assert_eq!(
        serde_json::from_value::<Vec<MemberInfo>>(serde_json::to_value(&members).unwrap()).unwrap(),
        members,
    );
    assert_eq!(
        serde_json::from_value::<Vec<super::PolledMessage>>(serde_json::to_value(&queued).unwrap())
            .unwrap(),
        queued,
    );
    let result_json =
        serde_json::json!({"receipt": receipt, "members": members, "messages": queued});
    let encoded = result_json.to_string();
    assert!(!encoded.contains(&credential(0)));
    assert!(!encoded.contains(&credential(1)));
    assert!(!encoded.contains("credential"));
    assert_eq!(result_json["receipt"]["status"], "queued");
    assert_eq!(
        result_json["receipt"]["recipient_identity"],
        serde_json::to_value(identity(1)).unwrap()
    );
    assert_eq!(
        result_json["messages"][0]["sender_identity"],
        serde_json::to_value(identity(0)).unwrap()
    );
    assert_eq!(result_json["messages"][0]["body"], BODY);
    for (status, wire) in [
        (MessageStatus::Queued, "queued"),
        (MessageStatus::Acked, "acked"),
        (MessageStatus::Expired, "expired"),
        (MessageStatus::Revoked, "revoked"),
    ] {
        assert_eq!(serde_json::to_value(status).unwrap(), wire);
    }
    for (error, code) in [
        (MailboxError::InvalidParams, "invalid_params"),
        (MailboxError::NotFound, "not_found"),
        (MailboxError::AlreadyExists, "already_exists"),
        (MailboxError::StaleIdentity, "stale_identity"),
        (MailboxError::Unauthorized, "unauthorized"),
        (MailboxError::RecipientUnavailable, "recipient_unavailable"),
        (MailboxError::CapacityExceeded, "capacity_exceeded"),
        (MailboxError::IdempotencyConflict, "idempotency_conflict"),
        (MailboxError::Busy, "busy"),
        (MailboxError::Unavailable, "unavailable"),
    ] {
        let static_code: &'static str = error.code();
        assert_eq!(static_code, code);
    }
}

#[test]
fn the_documents_are_as_the_specification_says_and_keep_what_others_put_there() {
    let f = Fixture::new(2);
    let now = f.fake.now_ms();
    f.send(0, 1, "first");
    let team = f.fake.docs.lock().unwrap()["tui.team.fixture-team"]
        .0
        .clone();
    assert_eq!(team["name"], TEAM);
    assert_eq!(
        team["members"][0],
        json!({
            "id": f.members[0].member_id, "identity": identity(0),
            "token_sha256": sha256(credential(0).as_bytes()),
            "enrolled_ms": now, "expires_ms": now + DAY * 1000,
        })
    );
    let mail = f.mail(1);
    let digest = &mail["receipts"][0]["body_sha256"];
    assert_eq!(digest.as_str().unwrap().len(), 64);
    let id = &mail["messages"][0]["id"];
    assert_eq!(
        mail,
        json!({
            "member": f.members[1].member_id, "identity": identity(1),
            "messages": [{"id": id, "from": f.members[0].member_id, "alias": alias(0),
                          "body": BODY, "created_ms": now, "expires_ms": now + 300_000}],
            "receipts": [{"from": f.members[0].member_id, "key": "first", "message": id,
                          "body_sha256": digest, "state": "queued",
                          "expires_ms": now + DAY * 1000}],
        })
    );
    // Only the hash of a credential is stored.
    let everything = json!(f.fake.stored()).to_string();
    assert!(!everything.contains(&credential(0)) && !everything.contains(&credential(1)));

    for (value, _) in f.fake.docs.lock().unwrap().values_mut() {
        value["later"] = json!(1);
        for list in ["members", "messages", "receipts"] {
            for one in value[list].as_array_mut().into_iter().flatten() {
                one["later"] = json!(2);
            }
        }
    }
    f.send(0, 1, "second");
    f.fake.run(2);
    f.teams().enroll(&enrollment(TEAM, 2)).unwrap();
    for (name, value) in f.fake.stored() {
        assert_eq!(value["later"], 1, "{name}");
        for list in ["members", "messages", "receipts"] {
            if let Some(first) = value[list].get(0) {
                assert_eq!(first["later"], 2, "{name} {list}");
            }
        }
    }
}

#[test]
fn another_conversation_under_the_same_name_gets_neither_the_mail_nor_the_credential() {
    let f = Fixture::new(2);
    let old = f.send(0, 1, "pinned");
    let new_identity = f.fake.replace(1);
    let mut enroll = enrollment(TEAM, 1);
    enroll.expected_identity = new_identity.clone();
    enroll.credential = credential(101);
    let replacement = f.teams().enroll(&enroll).unwrap();
    assert_ne!(replacement.member_id, old.recipient_member_id);
    assert_error(
        f.teams().poll(&credential(1), None),
        MailboxError::Unauthorized,
    );
    assert_error(
        f.teams().ack(&credential(101), &old.message_id),
        MailboxError::NotFound,
    );
    assert!(f.poll(101).is_empty());
    let retired = f.lookup(0, "pinned");
    assert_eq!(retired.status, MessageStatus::Revoked);
    assert_eq!(retired.recipient_identity, identity(1));
    assert_eq!(retired.recipient_member_id, old.recipient_member_id);
    assert_eq!(f.send(0, 1, "pinned"), retired);
    assert_error(
        f.teams().send(&request(0, 1, "new-key-stale-id")),
        MailboxError::RecipientUnavailable,
    );
    let mut changed_retry = request(0, 1, "pinned");
    changed_retry.expected_recipient = new_identity.clone();
    assert_error(
        f.teams().send(&changed_retry),
        MailboxError::IdempotencyConflict,
    );
    let mut new_send = request(0, 1, "replacement");
    new_send.expected_recipient = new_identity.clone();
    let new = f.teams().send(&new_send).unwrap();
    assert_eq!(new.recipient_identity, new_identity);
    assert_eq!(new.recipient_member_id, replacement.member_id);
    let queued = f.poll(101);
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].message_id, new.message_id);
    assert_ne!(new.message_id, old.message_id);
}

#[test]
fn an_agent_that_is_not_the_same_any_more_is_out_whoever_notices() {
    for notices in 0..6 {
        let f = Fixture::new(3);
        let incoming = f.send(0, 1, "incoming");
        f.send(1, 0, "outgoing");
        let unaffected = f.send(0, 2, "unaffected");
        let before = f.fake.end(1);
        match notices {
            0 => assert_eq!(f.members().len(), 2),
            1 => assert_error(
                f.teams().poll(&credential(1), None),
                MailboxError::Unauthorized,
            ),
            2 => assert_eq!(f.lookup(0, "incoming").status, MessageStatus::Revoked),
            3 => assert!(f.poll(0).is_empty()),
            4 => assert_error(
                f.teams().send(&request(0, 1, "too-late")),
                MailboxError::RecipientUnavailable,
            ),
            _ => assert_error(
                f.teams().enroll(&enrollment(TEAM, 2)),
                MailboxError::AlreadyExists,
            ),
        }
        // Also when something looks like it again.
        f.fake.set_agent(1, before);
        for result in [
            f.teams().send(&request(1, 0, "outgoing")),
            f.teams().send_lookup(&credential(1), "outgoing"),
            f.teams().ack(&credential(1), &incoming.message_id),
        ] {
            assert_error(result, MailboxError::Unauthorized);
        }
        assert!(f.poll(0).is_empty());
        let revoked = f.lookup(0, "incoming");
        assert_eq!(revoked.status, MessageStatus::Revoked);
        assert_eq!(revoked.message_id, incoming.message_id);
        assert_eq!(f.lookup(0, "unaffected"), unaffected);
        assert_eq!(f.members().len(), 2);
        // No body of a message that nobody gets is kept.
        for member in [0, 1] {
            assert_eq!(f.mail(member)["messages"], json!([]), "{notices}");
        }
    }
}

#[test]
fn a_member_is_out_when_it_is_revoked_when_its_day_is_over_and_when_its_team_ends() {
    let f = Fixture::new(3);
    let incoming = f.send(0, 1, "incoming");
    f.send(1, 0, "outgoing");
    for _ in 0..2 {
        f.teams().revoke(TEAM, &f.members[1].member_id).unwrap();
    }
    f.teams().revoke("no-such-team", "member-1").unwrap();
    assert_error(
        f.teams().poll(&credential(1), None),
        MailboxError::Unauthorized,
    );
    assert!(f.poll(0).is_empty());
    let revoked = f.lookup(0, "incoming");
    assert_eq!(revoked.status, MessageStatus::Revoked);
    assert_eq!(revoked.message_id, incoming.message_id);
    assert_eq!(f.members().len(), 2);

    f.fake.pass(DAY - 1);
    assert_eq!(f.members().len(), 2);
    f.fake.pass(1);
    assert_error(
        f.teams().poll(&credential(0), None),
        MailboxError::Unauthorized,
    );
    assert!(f.members().is_empty());
    let fresh = f.teams().enroll(&enrollment(TEAM, 0)).unwrap();
    assert!(f.members.iter().all(|old| old.member_id != fresh.member_id));

    f.teams().enroll(&enrollment(TEAM, 1)).unwrap();
    f.send(0, 1, "last");
    for _ in 0..2 {
        f.teams().delete(TEAM).unwrap();
    }
    assert_error(
        f.teams().poll(&credential(0), None),
        MailboxError::Unauthorized,
    );
    assert!(f.fake.stored().is_empty(), "nothing is left of a team");
    f.teams().create(TEAM).unwrap();
    let again = f.teams().enroll(&enrollment(TEAM, 0)).unwrap();
    assert_ne!(again.member_id, fresh.member_id);
}

#[test]
fn a_member_has_512_receipts_at_most_until_their_sender_or_their_day_is_over() {
    let f = Fixture::new(3);
    let live = f.send(0, 1, "waits");
    let acked = f.send(0, 1, "receipt-1");
    f.ack(1, &acked.message_id);
    let name = mail_document(&document(TEAM), &f.members[1].member_id);
    if let Some((mail, _)) = f.fake.docs.lock().unwrap().get_mut(&name) {
        let receipts = mail["receipts"].as_array_mut().unwrap();
        for index in 2..512 {
            let mut receipt = receipts[1].clone();
            receipt["key"] = json!(format!("receipt-{index}"));
            receipts.push(receipt);
        }
    }
    for sender in [0, 2] {
        assert_error(
            f.teams().send(&request(sender, 1, "full")),
            MailboxError::CapacityExceeded,
        );
        assert_error(
            f.teams().send_lookup(&credential(sender), "full"),
            MailboxError::NotFound,
        );
    }
    // Another member has room, and the same key still finds its first answer.
    f.send(0, 2, "elsewhere");
    assert_eq!(f.send(0, 1, "waits"), live);
    f.fake.pass(DAY - 1);
    assert_eq!(f.lookup(0, "waits").status, MessageStatus::Expired);
    assert_eq!(f.lookup(0, "receipt-1").status, MessageStatus::Acked);
    f.teams().revoke(TEAM, &f.members[0].member_id).unwrap();
    f.send(2, 1, "after-the-sender-left");
}

#[test]
fn a_full_mailbox_fits_into_one_document_of_core() {
    let f = Fixture::new(2);
    for index in 0..64 {
        let mut send = request(0, 1, &format!("large-{index}"));
        send.body = "\n".repeat(4096);
        f.teams().send(&send).unwrap();
    }
    assert_eq!(f.poll(1).len(), 32);

    // JSON needs six bytes for each of these.
    let f = Fixture::new(2);
    let send = |index: usize| {
        let mut send = request(0, 1, &format!("control-{index}"));
        send.body = "\u{1}".repeat(4096);
        f.teams().send(&send)
    };
    let sent = (0..64).take_while(|index| send(*index).is_ok()).count();
    assert_eq!(sent, 39);
    assert_error(send(sent), MailboxError::CapacityExceeded);
    let first = f.poll(1).swap_remove(0);
    f.ack(1, &first.message_id);
    send(sent).unwrap();
}

#[test]
fn messages_that_many_send_at_once_all_arrive_and_one_key_gives_one() {
    let f = Fixture::new(5);
    std::thread::scope(|scope| {
        for sender in 1..5 {
            let f = &f;
            scope.spawn(move || {
                for index in 0..12 {
                    // Every second one has a key that this sender used before.
                    let key = format!("key-{}", index / 2);
                    while let Err(error) = f.teams().send(&request(sender, 0, &key)) {
                        assert_eq!(error, MailboxError::Busy);
                    }
                }
            });
        }
    });
    let mail = f.mail(0);
    assert_eq!(mail["messages"].as_array().unwrap().len(), 24);
    assert_eq!(mail["receipts"].as_array().unwrap().len(), 24);
}

#[test]
fn a_send_that_somebody_overtakes_runs_again_on_what_they_wrote() {
    let f = Fixture::new(2);
    let mut done = false;
    f.fake.on_call(move |fake, call, name| {
        if call == "set" && name.contains(".member-") && !std::mem::replace(&mut done, true) {
            fake.teams().send(&request(0, 1, "same")).unwrap();
            fake.teams().send(&request(1, 1, "other")).unwrap();
        }
    });
    let receipt = f.send(0, 1, "same");
    let queued = f.poll(1);
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].message_id, receipt.message_id);

    let mut busy = 0;
    f.fake.on_call(move |fake, call, name| {
        if call == "set" && name.contains(".member-") {
            busy += 1;
            fake.teams()
                .send(&request(1, 1, &format!("busy-{busy}")))
                .unwrap();
        }
    });
    assert_error(f.teams().send(&request(0, 1, "late")), MailboxError::Busy);
    f.fake.on_call(|_, _, _| {});
    // One before each write: the key once, and the message eight times.
    assert_eq!(f.poll(1).len(), 11);
    assert_error(
        f.teams().send_lookup(&credential(0), "late"),
        MailboxError::NotFound,
    );
}

/// Sends `first`, and `second` as another process before the call `at` of it. None when `first`
/// makes fewer calls.
fn sends_at_once(
    f: &Fixture,
    at: usize,
    first: &SendRequest,
    second: &SendRequest,
) -> Option<[Result<MessageReceipt, MailboxError>; 2]> {
    let (tell, told) = std::sync::mpsc::channel();
    let (second, mut calls) = (second.clone(), 0);
    f.fake.on_call(move |fake, _, _| {
        if calls == at {
            tell.send(fake.teams().send(&second)).unwrap();
        }
        calls += 1;
    });
    let first = f.teams().send(first);
    f.fake.on_call(|_, _, _| {});
    Some([first, told.try_recv().ok()?])
}

#[test]
fn the_first_message_to_a_member_is_there_once_however_two_sends_of_it_meet() {
    for at in 0.. {
        let f = Fixture::new(2);
        let send = request(0, 1, "same");
        let Some([first, second]) = sends_at_once(&f, at, &send, &send) else {
            assert!(at > 6, "only {at} calls");
            break;
        };
        assert_eq!(first.unwrap(), second.unwrap(), "at {at}");
        assert_eq!(f.poll(1).len(), 1, "at {at}");
    }
}

#[test]
fn a_key_belongs_to_one_recipient_however_two_sends_of_it_meet() {
    // The members have messages already, or none yet.
    for used in [false, true] {
        for at in 0.. {
            let f = Fixture::new(3);
            if used {
                (0..3).for_each(|to| drop(f.send(1, to, &format!("before-{to}"))));
            }
            let before = f.poll(1).len() + f.poll(2).len();
            let both = [request(0, 1, "same"), request(0, 2, "same")];
            let Some(sent) = sends_at_once(&f, at, &both[0], &both[1]) else {
                assert!(at > 6, "only {at} calls");
                break;
            };
            let refused = sent.iter().filter_map(|sent| sent.as_ref().err());
            let refused: Vec<_> = refused.collect();
            assert_eq!(refused, [&MailboxError::IdempotencyConflict], "at {at}");
            assert_eq!(f.poll(1).len() + f.poll(2).len(), before + 1, "at {at}");
        }
    }
}

#[test]
fn one_key_gives_one_message_when_many_processes_use_it() {
    let f = Fixture::new(4);
    std::thread::scope(|scope| {
        for to in 1..4 {
            let f = &f;
            scope.spawn(move || {
                for key in 0..40 {
                    let send = request(0, to, &format!("key-{key}"));
                    while f.teams().send(&send) == Err(MailboxError::Busy) {}
                }
            });
        }
    });
    let mut keys = Vec::new();
    for member in 1..4 {
        if let Some(mail) = f.fake.docs.lock().unwrap().get(&mail_document(
            &document(TEAM),
            &f.members[member].member_id,
        )) {
            let receipts = mail.0["receipts"].as_array().unwrap();
            keys.extend(receipts.iter().map(|one| one["key"].to_string()));
        }
    }
    let all = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!((keys.len(), all), (40, 40));
}

#[test]
fn a_send_that_died_half_way_is_finished_by_its_retry() {
    let f = Fixture::new(3);
    let mut writes = 0;
    f.fake.on_call(move |fake, call, _| {
        writes += usize::from(call == "set");
        *fake.away.lock().unwrap() = writes > 1;
    });
    let send = request(0, 1, "half");
    assert_error(f.teams().send(&send), MailboxError::Unavailable);
    f.fake.on_call(|_, _, _| {});
    *f.fake.away.lock().unwrap() = false;
    assert!(f.poll(1).is_empty());
    assert_error(
        f.teams().send(&request(0, 2, "half")),
        MailboxError::IdempotencyConflict,
    );
    let receipt = f.teams().send(&send).unwrap();
    assert_eq!(f.poll(1)[0].message_id, receipt.message_id);
    // What was promised is forgotten once it is sent.
    f.send(0, 2, "next");
    assert_eq!(f.mail(0)["sending"].as_array().unwrap().len(), 1);
}

#[test]
fn a_message_never_reaches_a_member_that_left_while_it_was_sent() {
    // Whatever call of the send it is that the other process comes before.
    for at in 0..30 {
        for delete in [false, true] {
            let f = Fixture::new(2);
            let member = f.members[1].member_id.clone();
            let mut calls = 0;
            f.fake.on_call(move |fake, _, _| {
                if calls == at {
                    if delete {
                        fake.teams().delete(TEAM).unwrap();
                    } else {
                        fake.teams().revoke(TEAM, &member).unwrap();
                    }
                }
                calls += 1;
            });
            let sent = f.teams().send(&request(0, 1, "late"));
            f.fake.on_call(|_, _, _| {});
            if delete && sent.is_err() {
                assert!(f.fake.stored().is_empty(), "left over at {at}");
            } else if !delete && sent.is_err() {
                assert_error(sent, MailboxError::RecipientUnavailable);
                let stored = json!(f.fake.stored()).to_string();
                assert!(!stored.contains(BODY), "left over at {at}");
            }
        }
    }
}

#[test]
fn a_member_that_is_new_to_a_slower_process_keeps_its_mail() {
    for at in 0.. {
        let f = Fixture::new(1);
        f.fake.run(1);
        let mut calls = 0;
        f.fake.on_call(move |fake, _, _| {
            if calls == at {
                fake.teams().enroll(&enrollment(TEAM, 1)).unwrap();
                fake.teams()
                    .send(&request(0, 1, "for-the-new-one"))
                    .unwrap();
                fake.teams()
                    .send(&request(1, 0, "from-the-new-one"))
                    .unwrap();
            }
            calls += 1;
        });
        // It reads all mail of the team, with the members that it saw first.
        let _ = f.teams().revoke(TEAM, "member-of-nobody");
        let _ = f.teams().send_lookup(&credential(0), "unknown");
        f.fake.on_call(|_, _, _| {});
        if f.members().len() == 1 {
            assert!(at > 4, "only {at} calls");
            break;
        }
        assert_eq!((f.poll(0).len(), f.poll(1).len()), (1, 1), "at {at}");
    }
}

#[test]
fn nothing_is_dropped_while_core_does_not_answer() {
    let f = Fixture::new(2);
    f.send(0, 1, "waits");
    *f.fake.away.lock().unwrap() = true;
    assert_error(f.teams().members(TEAM), MailboxError::Unavailable);
    assert_error(f.teams().create("other"), MailboxError::Unavailable);
    assert_error(f.teams().delete(TEAM), MailboxError::Unavailable);
    assert_error(
        f.teams().poll(&credential(1), None),
        MailboxError::Unavailable,
    );
    *f.fake.away.lock().unwrap() = false;
    assert_eq!(f.poll(1).len(), 1);
    // A document that isn't readable is left as it is.
    let broken = (json!({"members": 5}), 9);
    f.fake
        .docs
        .lock()
        .unwrap()
        .insert(document(TEAM), broken.clone());
    assert_error(f.teams().members(TEAM), MailboxError::Unavailable);
    assert_error(f.teams().create(TEAM), MailboxError::Unavailable);
    assert_eq!(f.fake.docs.lock().unwrap()[&document(TEAM)], broken);
}
