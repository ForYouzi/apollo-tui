//! The requests about teams. Whoever may ask is the same user; a credential says which member.

use super::responses::{encode_error, encode_success};
use crate::api::schema::{Method, ResponseResult, SecretCredential};
use crate::app::mailbox::{Agents, EnrollRequest, MailboxError, SendRequest, Teams};
use crate::app::App;
use crate::shared::sync::SystemClock;

impl App {
    pub(super) fn handle_team_request(&mut self, id: String, method: Method) -> String {
        let (Some(core), Some(store)) = (self.core(), self.documents()) else {
            return encode(id, Err(MailboxError::Unavailable));
        };
        let teams = Teams {
            store: &store,
            clock: &SystemClock,
            lookup: &Agents {
                core: &core,
                store: &store,
            },
        };
        answer(&teams, id, method)
    }
}

fn answer(teams: &Teams<'_>, id: String, method: Method) -> String {
    let ok = |()| ResponseResult::Ok {};
    let message = |receipt| ResponseResult::TeamMessage { receipt };
    let result = match method {
        Method::TeamCreate(p) => teams.create(&p.team).map(ok),
        Method::TeamMembers(p) => teams
            .members(&p.team)
            .map(|members| ResponseResult::TeamMembers { members }),
        Method::TeamDelete(p) => teams.delete(&p.team).map(ok),
        Method::TeamRevoke(p) => teams.revoke(&p.team, &p.member_id).map(ok),
        Method::TeamEnroll(p) => {
            let Ok(bytes) = crate::platform::mailbox_credentials::generate_secret() else {
                return encode_error(
                    id,
                    "entropy_unavailable",
                    "could not generate a private membership credential",
                );
            };
            let request = EnrollRequest {
                team: p.team,
                alias: p.alias,
                expected_identity: p.expected_identity,
                credential: bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
            };
            teams
                .enroll(&request)
                .map(|member| ResponseResult::TeamMemberEnrolled {
                    member,
                    credential: SecretCredential::new(request.credential),
                    expires_in_seconds: 86_400,
                })
        }
        Method::TeamSendLookup(p) => teams
            .send_lookup(p.credential.secret(), &p.idempotency_key)
            .map(message),
        Method::TeamSend(p) => teams
            .send(&SendRequest {
                credential: p.credential.secret().into(),
                key: p.idempotency_key,
                to: p.to,
                expected_recipient: p.expected_identity,
                body: p.body.secret().into(),
                ttl_secs: p.ttl_seconds,
            })
            .map(message),
        Method::TeamPoll(p) => teams
            .poll(p.credential.secret(), p.limit)
            .map(|messages| ResponseResult::TeamMessages { messages }),
        Method::TeamAck(p) => teams.ack(p.credential.secret(), &p.message_id).map(message),
        _ => return encode_error(id, "invalid_params", "not a team operation"),
    };
    encode(id, result)
}

fn encode(id: String, result: Result<ResponseResult, MailboxError>) -> String {
    match result {
        Ok(result) => encode_success(id, result),
        Err(error) => encode_error(id, error.code(), "team operation rejected"),
    }
}
