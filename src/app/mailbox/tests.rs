//! Synthetic, in-memory fixtures only: no runtime, PTY, I/O, or real messages.

use std::fmt::Debug;
use std::time::{Duration, Instant};

use crate::agent_resume::AgentSessionRefKind;
use crate::api::schema::AgentIdentity;
use sha2::{Digest, Sha256};

use super::{
    CurrentIdentity, EnrollRequest, MailboxError, MailboxState, MemberInfo, MessageReceipt,
    MessageStatus, SendRequest,
};

const TEAM: &str = "fixture-team";
const BODY: &str = "synthetic mailbox test payload";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn identity(index: usize) -> AgentIdentity {
    AgentIdentity {
        server_id: "fixture-server".into(),
        terminal_id: format!("fixture-terminal-{index}"),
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
    // Deliberately deterministic test data, never an actual agent credential.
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

fn assert_error<T: Debug>(result: Result<T, MailboxError>, expected: MailboxError) {
    assert_eq!(result.unwrap_err(), expected);
}

struct Fixture {
    now: Instant,
    mailbox: MailboxState,
    current: Vec<CurrentIdentity>,
    members: Vec<MemberInfo>,
}

impl Fixture {
    fn new(count: usize) -> Self {
        let now = Instant::now();
        let current = (0..count).map(current_identity).collect::<Vec<_>>();
        let mut mailbox = MailboxState::default();
        mailbox.team_create(now, &current, TEAM).unwrap();
        let members = (0..count)
            .map(|index| {
                mailbox
                    .member_enroll(now, &current, enrollment(TEAM, index))
                    .unwrap()
            })
            .collect();
        Self {
            now,
            mailbox,
            current,
            members,
        }
    }

    fn send(&mut self, sender: usize, recipient: usize, key: &str) -> MessageReceipt {
        self.mailbox
            .send(self.now, &self.current, request(sender, recipient, key))
            .unwrap()
    }

    fn lookup(&mut self, sender: usize, key: &str) -> MessageReceipt {
        self.mailbox
            .send_lookup(self.now, &self.current, &credential(sender), key)
            .unwrap()
    }

    fn ack(&mut self, recipient: usize, message_id: &str) -> MessageReceipt {
        self.mailbox
            .ack(self.now, &self.current, &credential(recipient), message_id)
            .unwrap()
    }
}

#[test]
fn teams_start_empty_validate_names_reject_duplicates_and_enforce_eight_team_limit() {
    let now = Instant::now();
    let mut mailbox = MailboxState::default();
    assert_error(mailbox.team_members(now, &[], TEAM), MailboxError::NotFound);
    for invalid in [
        "",
        "contains space",
        "non-ascii-é",
        "dot.name",
        "slash/name",
        "line\n",
    ] {
        assert_error(
            mailbox.team_create(now, &[], invalid),
            MailboxError::InvalidParams,
        );
    }
    assert_error(
        mailbox.team_create(now, &[], &"a".repeat(65)),
        MailboxError::InvalidParams,
    );
    let longest = "A_0-".repeat(16);
    mailbox.team_create(now, &[], &longest).unwrap();
    assert_error(
        mailbox.team_create(now, &[], &longest),
        MailboxError::AlreadyExists,
    );
    assert!(mailbox.team_members(now, &[], &longest).unwrap().is_empty());
    for index in 1..8 {
        mailbox
            .team_create(now, &[], &format!("team-{index}"))
            .unwrap();
    }
    assert_error(
        mailbox.team_create(now, &[], "ninth"),
        MailboxError::CapacityExceeded,
    );
    mailbox.team_delete(now, &[], &longest).unwrap();
    mailbox.team_delete(now, &[], &longest).unwrap();
    mailbox.team_create(now, &[], "ninth").unwrap();
    assert_error(
        MailboxState::default().team_members(now, &[], "ninth"),
        MailboxError::NotFound,
    );
}

#[test]
fn maintenance_is_disabled_only_when_no_teams_remain() {
    let now = Instant::now();
    let mut mailbox = MailboxState::default();
    assert!(mailbox.is_empty());
    mailbox.team_create(now, &[], TEAM).unwrap();
    assert!(!mailbox.is_empty());
    mailbox.team_create(now, &[], "second").unwrap();
    mailbox.team_delete(now, &[], TEAM).unwrap();
    assert!(!mailbox.is_empty());
    mailbox.team_delete(now, &[], "second").unwrap();
    assert!(mailbox.is_empty());

    let mut f = Fixture::new(2);
    f.send(0, 1, "maintenance");
    assert!(!f.mailbox.is_empty());
    f.mailbox
        .reconcile_current_identities(f.now + DAY, &f.current);
    assert!(f
        .mailbox
        .team_members(f.now + DAY, &f.current, TEAM)
        .unwrap()
        .is_empty());
    assert!(!f.mailbox.is_empty());
    f.mailbox
        .team_delete(f.now + DAY, &f.current, TEAM)
        .unwrap();
    assert!(f.mailbox.is_empty());
}

#[test]
fn enrollment_requires_exact_current_identity_and_alias_and_caps_each_team_at_sixteen() {
    let mut f = Fixture::new(1);
    assert_error(
        f.mailbox
            .member_enroll(f.now, &f.current, enrollment("missing", 0)),
        MailboxError::NotFound,
    );
    assert_error(
        f.mailbox
            .member_enroll(f.now, &f.current, enrollment(TEAM, 0)),
        MailboxError::AlreadyExists,
    );
    assert_error(
        f.mailbox
            .member_enroll(f.now, &f.current, enrollment(TEAM, 1)),
        MailboxError::StaleIdentity,
    );
    f.current.push(current_identity(1));
    let mut wrong_alias = enrollment(TEAM, 1);
    wrong_alias.alias = alias(0);
    assert_error(
        f.mailbox.member_enroll(f.now, &f.current, wrong_alias),
        MailboxError::StaleIdentity,
    );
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
        assert_error(
            f.mailbox.member_enroll(f.now, &f.current, stale),
            MailboxError::StaleIdentity,
        );
    }
    f.current = (0..17).map(current_identity).collect();
    for index in 1..16 {
        let member = f
            .mailbox
            .member_enroll(f.now, &f.current, enrollment(TEAM, index))
            .unwrap();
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
        f.mailbox
            .member_enroll(f.now, &f.current, enrollment(TEAM, 16)),
        MailboxError::CapacityExceeded,
    );
    assert_eq!(
        f.mailbox
            .team_members(f.now, &f.current, TEAM)
            .unwrap()
            .len(),
        16
    );
    f.mailbox
        .team_create(f.now, &f.current, "independent")
        .unwrap();
    let mut other_request = enrollment("independent", 0);
    other_request.credential = credential(100);
    let independent = f
        .mailbox
        .member_enroll(f.now, &f.current, other_request)
        .unwrap();
    assert_ne!(independent.member_id, f.members[0].member_id);
    assert_eq!(independent.identity, f.members[0].identity);
    f.mailbox
        .member_revoke(f.now, &f.current, TEAM, &f.members[0].member_id)
        .unwrap();
    f.mailbox
        .member_revoke(f.now, &f.current, TEAM, &f.members[0].member_id)
        .unwrap();
    let replacement = f
        .mailbox
        .member_enroll(f.now, &f.current, enrollment(TEAM, 0))
        .unwrap();
    assert!(f
        .members
        .iter()
        .all(|old| old.member_id != replacement.member_id));
    assert_ne!(replacement.member_id, independent.member_id);
    assert_eq!(
        f.mailbox
            .team_members(f.now, &f.current, "independent")
            .unwrap(),
        vec![independent]
    );
}

#[test]
fn enrollment_rejects_ambiguous_current_alias_even_with_exact_identity_pin() {
    let now = Instant::now();
    let mut mailbox = MailboxState::default();
    let mut current = vec![current_identity(0), current_identity(1)];
    current[1].alias = current[0].alias.clone();
    mailbox.team_create(now, &current, TEAM).unwrap();
    for index in 0..2 {
        let mut enroll = enrollment(TEAM, index);
        enroll.alias = alias(0);
        assert_error(
            mailbox.member_enroll(now, &current, enroll),
            MailboxError::StaleIdentity,
        );
        assert!(mailbox
            .team_members(now, &current, TEAM)
            .unwrap()
            .is_empty());
        current.reverse();
    }
    current = vec![current_identity(0), current_identity(1)];
    let accepted = mailbox
        .member_enroll(now, &current, enrollment(TEAM, 0))
        .unwrap();
    assert_eq!(accepted.identity, identity(0));
}

#[test]
fn enrollment_rejects_non_64_hex_credentials_without_creating_membership() {
    let mut f = Fixture::new(1);
    f.current.push(current_identity(1));
    for invalid in [
        String::new(),
        "a".repeat(63),
        "a".repeat(65),
        "g".repeat(64),
        "é".repeat(32),
        format!("{} ", "a".repeat(63)),
        format!("{}\n", "a".repeat(63)),
    ] {
        let mut enroll = enrollment(TEAM, 1);
        enroll.credential = invalid.clone();
        assert_error(
            f.mailbox.member_enroll(f.now, &f.current, enroll),
            MailboxError::InvalidParams,
        );
        assert_eq!(
            f.mailbox.team_members(f.now, &f.current, TEAM).unwrap(),
            f.members
        );
        assert_error(
            f.mailbox.poll(f.now, &f.current, &invalid, None),
            MailboxError::Unauthorized,
        );
    }
    let mut valid = enrollment(TEAM, 1);
    valid.credential = "aB09".repeat(16);
    f.mailbox.member_enroll(f.now, &f.current, valid).unwrap();
    assert!(f
        .mailbox
        .poll(f.now, &f.current, &"aB09".repeat(16), None)
        .unwrap()
        .is_empty());
}

#[test]
fn enrollment_rejects_reused_credentials_across_members_and_independent_teams() {
    for (team, index) in [(TEAM, 1), ("other-team", 1), ("other-team", 0)] {
        let mut f = Fixture::new(1);
        f.current.push(current_identity(1));
        f.mailbox
            .team_create(f.now, &f.current, "other-team")
            .unwrap();
        let mut enroll = enrollment(team, index);
        enroll.credential = credential(0);
        assert_error(
            f.mailbox.member_enroll(f.now, &f.current, enroll),
            MailboxError::AlreadyExists,
        );
        assert_eq!(
            f.mailbox.team_members(f.now, &f.current, TEAM).unwrap(),
            f.members
        );
        assert!(f
            .mailbox
            .team_members(f.now, &f.current, "other-team")
            .unwrap()
            .is_empty());
        assert!(f
            .mailbox
            .poll(f.now, &f.current, &credential(0), None)
            .unwrap()
            .is_empty());
        let mut fresh = enrollment(team, index);
        fresh.credential = credential(100);
        f.mailbox.member_enroll(f.now, &f.current, fresh).unwrap();
    }
}

#[test]
fn forged_credentials_cross_team_sends_and_foreign_ack_are_rejected() {
    let mut f = Fixture::new(3);
    let receipt = f.send(0, 1, "owned");
    let forged = credential(999);
    let mut forged_send = request(0, 1, "forged");
    forged_send.credential = forged.clone();
    assert_error(
        f.mailbox.send(f.now, &f.current, forged_send),
        MailboxError::Unauthorized,
    );
    assert_error(
        f.mailbox.send_lookup(f.now, &f.current, &forged, "owned"),
        MailboxError::Unauthorized,
    );
    assert_error(
        f.mailbox.poll(f.now, &f.current, &forged, None),
        MailboxError::Unauthorized,
    );
    assert_error(
        f.mailbox
            .ack(f.now, &f.current, &forged, &receipt.message_id),
        MailboxError::Unauthorized,
    );
    for non_recipient in [0, 2] {
        assert_error(
            f.mailbox.ack(
                f.now,
                &f.current,
                &credential(non_recipient),
                &receipt.message_id,
            ),
            MailboxError::NotFound,
        );
        assert!(f
            .mailbox
            .poll(f.now, &f.current, &credential(non_recipient), None)
            .unwrap()
            .is_empty());
    }
    assert_error(
        f.mailbox
            .send_lookup(f.now, &f.current, &credential(2), "owned"),
        MailboxError::NotFound,
    );
    f.mailbox
        .team_create(f.now, &f.current, "other-team")
        .unwrap();
    let mut other_enrollment = enrollment("other-team", 0);
    other_enrollment.credential = credential(100);
    let other = f
        .mailbox
        .member_enroll(f.now, &f.current, other_enrollment)
        .unwrap();
    let mut cross_team = request(0, 1, "owned");
    cross_team.credential = credential(100);
    assert_error(
        f.mailbox.send(f.now, &f.current, cross_team),
        MailboxError::RecipientUnavailable,
    );
    assert_error(
        f.mailbox
            .send_lookup(f.now, &f.current, &credential(100), "owned"),
        MailboxError::NotFound,
    );
    f.mailbox
        .member_revoke(f.now, &f.current, TEAM, &other.member_id)
        .unwrap();
    assert_eq!(
        f.mailbox
            .team_members(f.now, &f.current, "other-team")
            .unwrap(),
        vec![other]
    );
    assert_eq!(
        f.mailbox
            .poll(f.now, &f.current, &credential(1), None)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn send_validates_key_utf8_byte_length_ttl_and_exact_canonical_recipient() {
    let mut f = Fixture::new(2);
    for invalid in [
        "".to_owned(),
        "bad key".into(),
        "é".into(),
        "bad.key".into(),
        "k".repeat(65),
    ] {
        let mut send = request(0, 1, &invalid);
        assert_error(
            f.mailbox.send(f.now, &f.current, send.clone()),
            MailboxError::InvalidParams,
        );
        assert_error(
            f.mailbox
                .send_lookup(f.now, &f.current, &credential(0), &invalid),
            MailboxError::InvalidParams,
        );
        send.to = None;
        assert_error(
            f.mailbox.send(f.now, &f.current, send),
            MailboxError::InvalidParams,
        );
    }
    for ttl in [0, 3601, u64::MAX] {
        let mut send = request(0, 1, "invalid-ttl");
        send.ttl_secs = Some(ttl);
        assert_error(
            f.mailbox.send(f.now, &f.current, send),
            MailboxError::InvalidParams,
        );
    }
    let mut too_large = request(0, 1, "too-large");
    too_large.body = "é".repeat(2049);
    assert_error(
        f.mailbox.send(f.now, &f.current, too_large),
        MailboxError::InvalidParams,
    );
    for alias in ["missing", "FIXTURE-AGENT-1", "fixture-agent-1 ", ""] {
        let mut send = request(0, 1, "unavailable");
        send.to = Some(alias.into());
        assert_error(
            f.mailbox.send(f.now, &f.current, send),
            MailboxError::RecipientUnavailable,
        );
    }
    let mut wrong_identity = request(0, 1, "wrong-identity");
    wrong_identity.expected_recipient.incarnation += 1;
    assert_error(
        f.mailbox.send(f.now, &f.current, wrong_identity),
        MailboxError::RecipientUnavailable,
    );
    let mut valid = request(0, 1, &"A_9-".repeat(16));
    valid.body = "é".repeat(2048);
    valid.ttl_secs = Some(3600);
    let receipt = f.mailbox.send(f.now, &f.current, valid).unwrap();
    assert_eq!(receipt.recipient_identity, identity(1));
    assert_eq!(receipt.recipient_member_id, f.members[1].member_id);
    assert_eq!(receipt.status, MessageStatus::Queued);
    let polled = f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap();
    assert_eq!(polled[0].body.len(), 4096);
    assert_eq!(polled[0].remaining_ttl_secs, 3600);
    let mut minimum = request(0, 1, "minimum-ttl");
    minimum.ttl_secs = Some(1);
    f.mailbox.send(f.now, &f.current, minimum).unwrap();
}

#[test]
fn polling_is_fifo_nondestructive_bounded_and_contains_only_recipient_messages() {
    let mut f = Fixture::new(3);
    let receipts = (0..33)
        .map(|index| f.send(0, 1, &format!("fifo-{index}")))
        .collect::<Vec<_>>();
    f.send(0, 2, "someone-else");
    let first = f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap();
    assert_eq!(first.len(), 16);
    for (message, receipt) in first.iter().zip(&receipts) {
        assert_eq!(message.message_id, receipt.message_id);
        assert_eq!(message.sender_identity, identity(0));
        assert_eq!(message.sender_alias, Some(alias(0)));
        assert_eq!(message.body, BODY);
        assert_eq!(message.remaining_ttl_secs, 300);
    }
    assert_eq!(
        f.mailbox
            .poll(f.now, &f.current, &credential(1), None)
            .unwrap(),
        first
    );
    assert_eq!(
        f.mailbox
            .poll(f.now, &f.current, &credential(1), Some(1))
            .unwrap(),
        first[..1]
    );
    let maximum = f
        .mailbox
        .poll(f.now, &f.current, &credential(1), Some(32))
        .unwrap();
    assert_eq!(maximum.len(), 32);
    assert_eq!(maximum.last().unwrap().message_id, receipts[31].message_id);
    for invalid in [0, 33, usize::MAX] {
        assert_error(
            f.mailbox
                .poll(f.now, &f.current, &credential(1), Some(invalid)),
            MailboxError::InvalidParams,
        );
    }
    assert_eq!(
        f.mailbox
            .poll(f.now, &f.current, &credential(2), None)
            .unwrap()
            .len(),
        1
    );
    assert!(f
        .mailbox
        .poll(f.now, &f.current, &credential(0), None)
        .unwrap()
        .is_empty());
    f.ack(1, &receipts[0].message_id);
    assert_eq!(
        f.mailbox
            .poll(f.now, &f.current, &credential(1), Some(1))
            .unwrap()[0]
            .message_id,
        receipts[1].message_id
    );
}

#[test]
fn ack_is_recipient_only_idempotent_and_retains_receipt_without_redelivery() {
    let mut f = Fixture::new(3);
    let receipt = f.send(0, 1, "ack-once");
    let acked = f.ack(1, &receipt.message_id);
    assert_eq!(acked.status, MessageStatus::Acked);
    assert_eq!(acked.message_id, receipt.message_id);
    assert_eq!(acked.recipient_identity, identity(1));
    assert_eq!(f.ack(1, &receipt.message_id), acked);
    assert_eq!(f.lookup(0, "ack-once"), acked);
    assert_eq!(f.send(0, 1, "ack-once"), acked);
    assert!(f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap()
        .is_empty());
    assert_error(
        f.mailbox
            .ack(f.now, &f.current, &credential(2), &receipt.message_id),
        MailboxError::NotFound,
    );
    assert_error(
        f.mailbox
            .ack(f.now, &f.current, &credential(1), "unknown-message"),
        MailboxError::NotFound,
    );
    let second = f.send(0, 1, "ack-next");
    assert_ne!(second.message_id, receipt.message_id);
}

#[test]
fn unrelated_ack_is_indistinguishable_from_unknown_message_and_does_not_mutate_queue() {
    let mut f = Fixture::new(3);
    let receipt = f.send(0, 1, "private-receipt");
    let unknown = f
        .mailbox
        .ack(f.now, &f.current, &credential(2), "unknown-message");
    assert_error(unknown.clone(), MailboxError::NotFound);
    assert_eq!(
        f.mailbox
            .ack(f.now, &f.current, &credential(2), &receipt.message_id),
        unknown,
    );
    f.mailbox
        .team_create(f.now, &f.current, "other-team")
        .unwrap();
    let mut other_enrollment = enrollment("other-team", 1);
    other_enrollment.credential = credential(100);
    f.mailbox
        .member_enroll(f.now, &f.current, other_enrollment)
        .unwrap();
    assert_error(
        f.mailbox
            .ack(f.now, &f.current, &credential(100), &receipt.message_id),
        MailboxError::NotFound,
    );
    assert_eq!(f.lookup(0, "private-receipt"), receipt);
    let queued = f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].message_id, receipt.message_id);
    assert_eq!(f.ack(1, &receipt.message_id).status, MessageStatus::Acked);
}

#[test]
fn dedupe_precedes_alias_lookup_normalizes_default_ttl_and_rejects_changed_payload() {
    let mut f = Fixture::new(3);
    let original = f.send(0, 1, "stable-key");
    f.now += Duration::from_secs(10);
    let mut retry = request(0, 1, "stable-key");
    retry.to = Some("no-longer-resolves".into());
    retry.ttl_secs = Some(300);
    assert_eq!(
        f.mailbox.send(f.now, &f.current, retry.clone()).unwrap(),
        original
    );
    retry.to = None;
    assert_eq!(
        f.mailbox.send(f.now, &f.current, retry.clone()).unwrap(),
        original
    );
    assert_eq!(f.lookup(0, "stable-key"), original);
    let queued = f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].remaining_ttl_secs, 290);
    for change in 0..3 {
        let mut conflict = retry.clone();
        match change {
            0 => conflict.body.push('!'),
            1 => conflict.ttl_secs = Some(301),
            _ => conflict.expected_recipient = identity(2),
        }
        assert_error(
            f.mailbox.send(f.now, &f.current, conflict),
            MailboxError::IdempotencyConflict,
        );
    }
    assert_eq!(f.lookup(0, "stable-key"), original);
    let independent = f.send(2, 1, "stable-key");
    assert_ne!(independent.message_id, original.message_id);
}

#[test]
fn retry_only_send_never_creates_a_message_when_receipt_is_missing() {
    let mut f = Fixture::new(2);
    assert_error(
        f.mailbox
            .send_lookup(f.now, &f.current, &credential(0), "absent"),
        MailboxError::NotFound,
    );
    let mut retry = request(0, 1, "absent");
    retry.to = None;
    assert_error(
        f.mailbox.send(f.now, &f.current, retry.clone()),
        MailboxError::NotFound,
    );
    assert!(f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap()
        .is_empty());
    let receipt = f.send(0, 1, "absent");
    assert_eq!(f.lookup(0, "absent"), receipt);
    // A lookup is not permission to insert if its receipt has since vanished.
    // Retire and re-enroll the sender using the same synthetic token, so auth
    // succeeds but the old sender-member's dedupe namespace no longer exists.
    f.mailbox
        .member_revoke(f.now, &f.current, TEAM, &f.members[0].member_id)
        .unwrap();
    let fresh = f
        .mailbox
        .member_enroll(f.now, &f.current, enrollment(TEAM, 0))
        .unwrap();
    assert_ne!(fresh.member_id, f.members[0].member_id);
    assert_error(
        f.mailbox.send(f.now, &f.current, retry),
        MailboxError::NotFound,
    );
    assert!(f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap()
        .is_empty());
}

#[test]
fn renames_and_cleared_aliases_preserve_pinned_queues_and_freeze_sender_alias() {
    let mut f = Fixture::new(2);
    let old = f.send(0, 1, "before-rename");
    f.current[0].alias = Some("renamed-sender".into());
    f.current[1].alias = Some("renamed-recipient".into());
    f.mailbox.reconcile_current_identities(f.now, &f.current);
    let members = f.mailbox.team_members(f.now, &f.current, TEAM).unwrap();
    for (index, original) in f.members.iter().enumerate() {
        let member = members
            .iter()
            .find(|member| member.member_id == original.member_id)
            .unwrap();
        assert_eq!(member.identity, original.identity);
        assert_eq!(member.current_alias, f.current[index].alias);
    }
    let mut renamed = request(0, 1, "after-rename");
    renamed.to = f.current[1].alias.clone();
    let new = f.mailbox.send(f.now, &f.current, renamed).unwrap();
    assert_eq!(new.recipient_member_id, old.recipient_member_id);
    f.current[0].alias = None;
    f.current[1].alias = None;
    // Each operation must use the supplied live aliases without depending on
    // the maintenance reconcile having run first.
    let queued = f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap();
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].sender_alias, Some(alias(0)));
    assert_eq!(queued[1].sender_alias.as_deref(), Some("renamed-sender"));
    assert_eq!(queued[0].message_id, old.message_id);
    assert_eq!(queued[1].message_id, new.message_id);
    assert_error(
        f.mailbox
            .send(f.now, &f.current, request(0, 1, "old-alias")),
        MailboxError::RecipientUnavailable,
    );
    assert_eq!(f.send(0, 1, "before-rename"), old);
    assert_eq!(f.lookup(0, "before-rename"), old);
    let members = f.mailbox.team_members(f.now, &f.current, TEAM).unwrap();
    assert!(members.iter().all(|member| member.current_alias.is_none()));
    f.current[1].alias = Some(alias(1));
    f.send(0, 1, "unnamed-sender");
    let queued = f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap();
    assert_eq!(queued[2].sender_alias, None);
}

#[test]
fn same_alias_session_replacement_never_redirects_old_messages_or_credentials() {
    let mut f = Fixture::new(2);
    let old = f.send(0, 1, "pinned");
    f.current[1].identity.incarnation += 1;
    f.current[1].identity.session_value.push_str("-replacement");
    let replacement_identity = f.current[1].identity.clone();
    let mut replacement_request = enrollment(TEAM, 1);
    replacement_request.expected_identity = replacement_identity.clone();
    replacement_request.credential = credential(101);
    let replacement = f
        .mailbox
        .member_enroll(f.now, &f.current, replacement_request)
        .unwrap();
    assert_ne!(replacement.member_id, old.recipient_member_id);
    assert_error(
        f.mailbox.poll(f.now, &f.current, &credential(1), None),
        MailboxError::Unauthorized,
    );
    assert_error(
        f.mailbox
            .ack(f.now, &f.current, &credential(101), &old.message_id),
        MailboxError::NotFound,
    );
    assert!(f
        .mailbox
        .poll(f.now, &f.current, &credential(101), None)
        .unwrap()
        .is_empty());
    let retired = f.lookup(0, "pinned");
    assert_eq!(retired.status, MessageStatus::Revoked);
    assert_eq!(retired.recipient_identity, identity(1));
    assert_eq!(retired.recipient_member_id, old.recipient_member_id);
    assert_eq!(f.send(0, 1, "pinned"), retired);
    assert_error(
        f.mailbox
            .send(f.now, &f.current, request(0, 1, "new-key-stale-id")),
        MailboxError::RecipientUnavailable,
    );
    let mut changed_retry = request(0, 1, "pinned");
    changed_retry.expected_recipient = replacement_identity.clone();
    assert_error(
        f.mailbox.send(f.now, &f.current, changed_retry),
        MailboxError::IdempotencyConflict,
    );
    let mut new_send = request(0, 1, "replacement");
    new_send.expected_recipient = replacement_identity.clone();
    let new = f.mailbox.send(f.now, &f.current, new_send).unwrap();
    assert_eq!(new.recipient_identity, replacement_identity);
    assert_eq!(new.recipient_member_id, replacement.member_id);
    let queued = f
        .mailbox
        .poll(f.now, &f.current, &credential(101), None)
        .unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].message_id, new.message_id);
    assert_ne!(new.message_id, old.message_id);
}

#[test]
fn message_expiry_removes_payload_without_extending_or_requeueing_receipts() {
    let mut f = Fixture::new(2);
    let mut send = request(0, 1, "short-lived");
    send.ttl_secs = Some(1);
    let first = f.mailbox.send(f.now, &f.current, send.clone()).unwrap();
    f.now += Duration::from_secs(1);
    let expired = f.lookup(0, "short-lived");
    assert_eq!(expired.status, MessageStatus::Expired);
    assert_eq!(expired.message_id, first.message_id);
    assert_eq!(f.mailbox.send(f.now, &f.current, send).unwrap(), expired);
    assert_eq!(f.ack(1, &first.message_id), expired);
    assert!(f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap()
        .is_empty());
    let acked_id = f.send(0, 1, "acked-before-expiry").message_id;
    f.ack(1, &acked_id);
    f.now += Duration::from_secs(300);
    assert_eq!(
        f.lookup(0, "acked-before-expiry").status,
        MessageStatus::Acked
    );
    // TTL expiry frees all recipient queue slots but keeps dedupe receipts.
    for index in 0..64 {
        let mut send = request(0, 1, &format!("expire-{index}"));
        send.ttl_secs = Some(1);
        f.mailbox.send(f.now, &f.current, send).unwrap();
    }
    f.now += Duration::from_secs(1);
    f.send(0, 1, "after-expiry");
    assert_eq!(
        f.mailbox
            .poll(f.now, &f.current, &credential(1), None)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(f.lookup(0, "expire-0").status, MessageStatus::Expired);
}

#[test]
fn recipient_capacity_rejects_atomically_and_ack_releases_exactly_one_slot() {
    let mut f = Fixture::new(3);
    let receipts = (0..64)
        .map(|index| f.send(0, 1, &format!("slot-{index}")))
        .collect::<Vec<_>>();
    assert_error(
        f.mailbox.send(f.now, &f.current, request(0, 1, "overflow")),
        MailboxError::CapacityExceeded,
    );
    assert_error(
        f.mailbox
            .send_lookup(f.now, &f.current, &credential(0), "overflow"),
        MailboxError::NotFound,
    );
    assert_eq!(f.send(0, 1, "slot-0"), receipts[0]);
    assert_eq!(f.lookup(0, "slot-63"), receipts[63]);
    f.send(0, 2, "other-queue");
    f.ack(1, &receipts[0].message_id);
    f.send(0, 1, "overflow");
    assert_error(
        f.mailbox
            .send(f.now, &f.current, request(0, 1, "overflow-again")),
        MailboxError::CapacityExceeded,
    );
    assert_eq!(f.lookup(0, "slot-0").status, MessageStatus::Acked);
    assert_eq!(
        f.mailbox
            .poll(f.now, &f.current, &credential(1), Some(1))
            .unwrap()[0]
            .message_id,
        receipts[1].message_id
    );
}

#[test]
fn global_capacity_spans_teams_and_failed_send_consumes_neither_slot_nor_key() {
    let now = Instant::now();
    let current = (0..18).map(current_identity).collect::<Vec<_>>();
    let mut mailbox = MailboxState::default();
    mailbox.team_create(now, &current, "first").unwrap();
    mailbox.team_create(now, &current, "second").unwrap();
    for index in 0..16 {
        mailbox
            .member_enroll(now, &current, enrollment("first", index))
            .unwrap();
    }
    let mut second_sender = enrollment("second", 0);
    second_sender.credential = credential(100);
    mailbox.member_enroll(now, &current, second_sender).unwrap();
    for index in 16..18 {
        mailbox
            .member_enroll(now, &current, enrollment("second", index))
            .unwrap();
    }
    let mut first_receipt = None;
    for recipient in 1..=16 {
        for index in 0..64 {
            let mut send = request(0, recipient, &format!("global-{recipient}-{index}"));
            if recipient == 16 {
                send.credential = credential(100);
            }
            let receipt = mailbox.send(now, &current, send).unwrap();
            if first_receipt.is_none() {
                first_receipt = Some(receipt);
            }
        }
    }
    let mut overflow = request(0, 17, "global-overflow");
    overflow.credential = credential(100);
    assert_error(
        mailbox.send(now, &current, overflow.clone()),
        MailboxError::CapacityExceeded,
    );
    assert_error(
        mailbox.send_lookup(now, &current, &credential(100), "global-overflow"),
        MailboxError::NotFound,
    );
    assert!(mailbox
        .poll(now, &current, &credential(17), None)
        .unwrap()
        .is_empty());
    let first = first_receipt.unwrap();
    assert_eq!(
        mailbox
            .send_lookup(now, &current, &credential(0), "global-1-0")
            .unwrap(),
        first
    );
    mailbox
        .ack(now, &current, &credential(1), &first.message_id)
        .unwrap();
    let accepted = mailbox.send(now, &current, overflow).unwrap();
    assert_eq!(accepted.recipient_identity, identity(17));
    let mut another = request(0, 17, "still-full");
    another.credential = credential(100);
    assert_error(
        mailbox.send(now, &current, another),
        MailboxError::CapacityExceeded,
    );
}

#[test]
fn dedupe_capacity_is_global_retains_live_receipts_and_reclaims_retired_sender_records() {
    let mut f = Fixture::new(3);
    let live = f.send(0, 1, "retained-live");
    for index in 1..4096 {
        let receipt = f.send(0, 1, &format!("receipt-{index}"));
        f.ack(1, &receipt.message_id);
    }
    for sender in [0, 2] {
        assert_error(
            f.mailbox
                .send(f.now, &f.current, request(sender, 1, "dedupe-full")),
            MailboxError::CapacityExceeded,
        );
        assert_error(
            f.mailbox
                .send_lookup(f.now, &f.current, &credential(sender), "dedupe-full"),
            MailboxError::NotFound,
        );
    }
    assert_eq!(f.send(0, 1, "retained-live"), live);
    assert_eq!(f.lookup(0, "receipt-1").status, MessageStatus::Acked);
    assert_eq!(f.lookup(0, "receipt-4095").status, MessageStatus::Acked);
    assert_eq!(
        f.mailbox
            .poll(f.now, &f.current, &credential(1), None)
            .unwrap()
            .len(),
        1
    );
    // Message expiry must not evict an active sender's 24-hour dedupe receipt.
    f.now += DAY - Duration::from_secs(1);
    assert_eq!(f.lookup(0, "retained-live").status, MessageStatus::Expired);
    assert_eq!(f.lookup(0, "receipt-1").status, MessageStatus::Acked);
    assert_error(
        f.mailbox
            .send(f.now, &f.current, request(2, 1, "still-retained")),
        MailboxError::CapacityExceeded,
    );
    f.mailbox
        .member_revoke(f.now, &f.current, TEAM, &f.members[0].member_id)
        .unwrap();
    f.send(2, 1, "after-retirement");
    f.now += Duration::from_secs(1);
    assert!(f
        .mailbox
        .team_members(f.now, &f.current, TEAM)
        .unwrap()
        .is_empty());
    for index in 0..3 {
        f.mailbox
            .member_enroll(f.now, &f.current, enrollment(TEAM, index))
            .unwrap();
    }
    assert_error(
        f.mailbox
            .send_lookup(f.now, &f.current, &credential(0), "receipt-1"),
        MailboxError::NotFound,
    );
    f.send(0, 1, "receipt-1");
}

#[test]
fn retirement_membership_expiry_delete_and_restart_revoke_credentials_and_involved_payloads() {
    for cause in 0..3 {
        let mut f = Fixture::new(3);
        let incoming = f.send(0, 1, "incoming");
        f.send(1, 0, "outgoing");
        let unaffected = f.send(0, 2, "unaffected");
        match cause {
            0 => {
                f.current.remove(1);
                f.mailbox.reconcile_current_identities(f.now, &f.current);
            }
            1 => {
                f.mailbox
                    .member_revoke(f.now, &f.current, TEAM, &f.members[1].member_id)
                    .unwrap();
                f.mailbox
                    .member_revoke(f.now, &f.current, TEAM, &f.members[1].member_id)
                    .unwrap();
            }
            _ => {
                // Supply changed current identities directly to an ordinary
                // request, without first invoking maintenance reconciliation.
                f.current[1].identity.incarnation += 1;
            }
        }
        let mut stale_send = request(1, 0, "outgoing");
        stale_send.to = None;
        assert_error(
            f.mailbox.send(f.now, &f.current, stale_send),
            MailboxError::Unauthorized,
        );
        assert_error(
            f.mailbox
                .send_lookup(f.now, &f.current, &credential(1), "outgoing"),
            MailboxError::Unauthorized,
        );
        assert_error(
            f.mailbox.poll(f.now, &f.current, &credential(1), None),
            MailboxError::Unauthorized,
        );
        assert_error(
            f.mailbox
                .ack(f.now, &f.current, &credential(1), &incoming.message_id),
            MailboxError::Unauthorized,
        );
        assert!(f
            .mailbox
            .poll(f.now, &f.current, &credential(0), None)
            .unwrap()
            .is_empty());
        let revoked = f.lookup(0, "incoming");
        assert_eq!(revoked.status, MessageStatus::Revoked);
        assert_eq!(revoked.message_id, incoming.message_id);
        assert_eq!(revoked.recipient_identity, identity(1));
        assert_eq!(f.lookup(0, "unaffected"), unaffected);
        assert_eq!(
            f.mailbox
                .team_members(f.now, &f.current, TEAM)
                .unwrap()
                .len(),
            2
        );
    }
    let mut f = Fixture::new(2);
    f.send(0, 1, "membership-expiry");
    f.now += DAY - Duration::from_secs(1);
    assert_eq!(
        f.mailbox
            .team_members(f.now, &f.current, TEAM)
            .unwrap()
            .len(),
        2
    );
    f.now += Duration::from_secs(1);
    assert_error(
        f.mailbox.poll(f.now, &f.current, &credential(0), None),
        MailboxError::Unauthorized,
    );
    assert!(f
        .mailbox
        .team_members(f.now, &f.current, TEAM)
        .unwrap()
        .is_empty());
    let fresh = f
        .mailbox
        .member_enroll(f.now, &f.current, enrollment(TEAM, 0))
        .unwrap();
    assert!(f.members.iter().all(|old| old.member_id != fresh.member_id));
    f.mailbox.team_delete(f.now, &f.current, TEAM).unwrap();
    f.mailbox.team_delete(f.now, &f.current, TEAM).unwrap();
    assert_error(
        f.mailbox.poll(f.now, &f.current, &credential(0), None),
        MailboxError::Unauthorized,
    );
    f.mailbox.team_create(f.now, &f.current, TEAM).unwrap();
    let recreated = f
        .mailbox
        .member_enroll(f.now, &f.current, enrollment(TEAM, 0))
        .unwrap();
    assert_ne!(recreated.member_id, fresh.member_id);
    let mut restarted = MailboxState::default();
    assert_error(
        restarted.poll(f.now, &f.current, &credential(0), None),
        MailboxError::Unauthorized,
    );
    assert_error(
        restarted.team_members(f.now, &f.current, TEAM),
        MailboxError::NotFound,
    );
}

#[test]
fn every_operation_sweeps_retired_identities_even_if_later_current_input_restores_them() {
    for operation in 0..10 {
        let mut f = Fixture::new(3);
        f.send(0, 1, "retired-recipient");
        f.send(1, 0, "retired-sender");
        let unaffected = f.send(0, 2, "unaffected");
        let retired = f.current.remove(1);
        match operation {
            0 => f.mailbox.team_create(f.now, &f.current, "sweep").unwrap(),
            1 => {
                f.mailbox.team_members(f.now, &f.current, TEAM).unwrap();
            }
            2 => assert_error(
                f.mailbox
                    .member_enroll(f.now, &f.current, enrollment(TEAM, 2)),
                MailboxError::AlreadyExists,
            ),
            3 => f
                .mailbox
                .member_revoke(f.now, &f.current, TEAM, "missing-member")
                .unwrap(),
            4 => f
                .mailbox
                .team_delete(f.now, &f.current, "missing-team")
                .unwrap(),
            5 => {
                f.mailbox
                    .send_lookup(f.now, &f.current, &credential(0), "retired-recipient")
                    .unwrap();
            }
            6 => {
                f.mailbox
                    .send(f.now, &f.current, request(0, 2, "sweep-send"))
                    .unwrap();
            }
            7 => {
                f.mailbox
                    .poll(f.now, &f.current, &credential(0), None)
                    .unwrap();
            }
            8 => {
                f.mailbox
                    .ack(f.now, &f.current, &credential(2), &unaffected.message_id)
                    .unwrap();
            }
            _ => f.mailbox.reconcile_current_identities(f.now, &f.current),
        }
        f.current.insert(1, retired);
        assert_error(
            f.mailbox.poll(f.now, &f.current, &credential(1), None),
            MailboxError::Unauthorized,
        );
        assert_eq!(
            f.lookup(0, "retired-recipient").status,
            MessageStatus::Revoked
        );
        assert!(f
            .mailbox
            .poll(f.now, &f.current, &credential(0), None)
            .unwrap()
            .is_empty());
        assert_eq!(
            f.mailbox
                .team_members(f.now, &f.current, TEAM)
                .unwrap()
                .len(),
            2
        );
    }
}

#[test]
fn public_results_serialize_without_credentials_and_debug_redacts_credentials_hashes_and_bodies() {
    let mut f = Fixture::new(2);
    let receipt = f.send(0, 1, "redaction");
    let queued = f
        .mailbox
        .poll(f.now, &f.current, &credential(1), None)
        .unwrap();
    let members = f.mailbox.team_members(f.now, &f.current, TEAM).unwrap();
    let credential_hash: [u8; 32] = Sha256::digest(credential(0).as_bytes()).into();
    let diagnostics = format!(
        "{:?} {:?} {:?} {:?}",
        f.mailbox,
        enrollment(TEAM, 0),
        request(0, 1, "redaction"),
        queued,
    );
    for secret in [
        credential(0),
        credential(1),
        BODY.into(),
        format!("{credential_hash:?}"),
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
    ] {
        let static_code: &'static str = error.code();
        assert_eq!(static_code, code);
    }
}
