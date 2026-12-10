//! Same-user administrative enrollment; bearer capabilities authorize mailbox consumers.
use std::time::{Duration, Instant};

use crate::api::schema::{Method, ResponseResult, SecretCredential};
use crate::app::mailbox::{CurrentIdentity, EnrollRequest, SendRequest};
use crate::app::App;
use super::responses::{encode_error, encode_success};

impl App {
    fn current_mailbox_identities(&self) -> Vec<CurrentIdentity> {
        self.state.terminals.values().filter_map(|terminal| {
            Some(CurrentIdentity {
                identity: terminal.verified_agent_identity(&self.agent_server_id)?,
                alias: terminal.agent_name.clone(),
            })
        }).collect()
    }

    pub(crate) fn sweep_mailbox(&mut self, now: Instant) {
        if self.mailbox.is_empty() { self.mailbox_deadline = None; return; }
        let current = self.current_mailbox_identities();
        self.mailbox.reconcile_current_identities(now, &current);
        self.mailbox_deadline = Some(now + Duration::from_secs(1));
    }

    pub(super) fn handle_team_request(&mut self, id: String, method: Method) -> String {
        self.reconcile_due_managed_agents(Instant::now());
        let now = Instant::now();
        let current = self.current_mailbox_identities();
        let result = match method {
            Method::TeamCreate(p) => self.mailbox.team_create(now, &current, &p.team).map(|_| ResponseResult::Ok {}),
            Method::TeamMembers(p) => self.mailbox.team_members(now, &current, &p.team).map(|members| ResponseResult::TeamMembers { members }),
            Method::TeamDelete(p) => self.mailbox.team_delete(now, &current, &p.team).map(|_| ResponseResult::Ok {}),
            Method::TeamRevoke(p) => self.mailbox.member_revoke(now, &current, &p.team, &p.member_id).map(|_| ResponseResult::Ok {}),
            Method::TeamEnroll(p) => {
                let bytes = match crate::platform::mailbox_credentials::generate_secret() {
                    Ok(bytes) => bytes,
                    Err(_) => return encode_error(id, "entropy_unavailable", "could not generate a private membership credential"),
                };
                let credential: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                self.mailbox.member_enroll(now, &current, EnrollRequest {
                    team: p.team, alias: p.alias, expected_identity: p.expected_identity, credential: credential.clone(),
                }).map(|member| ResponseResult::TeamMemberEnrolled {
                    member, credential: SecretCredential::new(credential), expires_in_seconds: 86_400,
                })
            }
            Method::TeamSendLookup(p) => self.mailbox.send_lookup(now, &current, p.credential.secret(), &p.idempotency_key)
                .map(|receipt| ResponseResult::TeamMessage { receipt }),
            Method::TeamSend(p) => self.mailbox.send(now, &current, SendRequest {
                credential: p.credential.secret().into(), key: p.idempotency_key, to: p.to,
                expected_recipient: p.expected_identity, body: p.body.secret().into(), ttl_secs: p.ttl_seconds,
            }).map(|receipt| ResponseResult::TeamMessage { receipt }),
            Method::TeamPoll(p) => self.mailbox.poll(now, &current, p.credential.secret(), p.limit)
                .map(|messages| ResponseResult::TeamMessages { messages }),
            Method::TeamAck(p) => self.mailbox.ack(now, &current, p.credential.secret(), &p.message_id)
                .map(|receipt| ResponseResult::TeamMessage { receipt }),
            _ => return encode_error(id, "invalid_params", "not a team operation"),
        };
        self.mailbox_deadline = (!self.mailbox.is_empty()).then_some(now + Duration::from_secs(1));
        match result {
            Ok(result) => encode_success(id, result),
            Err(error) => encode_error(id, error.code(), "team operation rejected"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::*;

    #[tokio::test]
    async fn mailbox_dispatch_requires_live_identity_and_sweeps_on_retirement() {
        if !crate::brand::IS_APOLLO_SERVER { return; }
        let (_, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&crate::config::Config::default(), crate::app::AppPolicy::TEST, None, api_rx, crate::api::EventHub::default());
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("mail")];
        app.state.ensure_test_terminals();
        let pane = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].pane_state(pane).unwrap().attached_terminal_id.clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_detected_state(Some(crate::detect::Agent::Codex), crate::detect::AgentState::Idle);
        terminal.set_agent_session_ref("apollo:codex".into(), "codex".into(), crate::agent_resume::AgentSessionRef::id("mail-session"), Some(1));
        terminal.set_agent_name("Member".into());
        let identity = terminal.verified_agent_identity(&app.agent_server_id).unwrap();
        assert!(app.mailbox_deadline.is_none());
        let request = |method| Request { id: "mail-test".into(), method };
        let created: SuccessResponse = serde_json::from_str(&app.handle_api_request(request(Method::TeamCreate(TeamTarget { team: "demo".into() })))).unwrap();
        assert!(matches!(created.result, ResponseResult::Ok {}));
        assert!(app.mailbox_deadline.is_some());
        let enrolled: SuccessResponse = serde_json::from_str(&app.handle_api_request(request(Method::TeamEnroll(TeamEnroll { team: "demo".into(), alias: "Member".into(), expected_identity: identity })))).unwrap();
        let ResponseResult::TeamMemberEnrolled { credential, member, .. } = enrolled.result else { panic!("enrolled"); };
        let poll: SuccessResponse = serde_json::from_str(&app.handle_api_request(request(Method::TeamPoll(TeamPoll { credential: credential.clone(), limit: None })))).unwrap();
        assert!(matches!(poll.result, ResponseResult::TeamMessages { messages } if messages.is_empty()));
        app.state.terminals.get_mut(&terminal_id).unwrap().clear_agent_runtime_identity_after_respawn();
        app.sweep_mailbox(Instant::now());
        let rejected: ErrorResponse = serde_json::from_str(&app.handle_api_request(request(Method::TeamPoll(TeamPoll { credential, limit: None })))).unwrap();
        assert_eq!(rejected.error.code, "unauthorized");
        let members: SuccessResponse = serde_json::from_str(&app.handle_api_request(request(Method::TeamMembers(TeamTarget { team: "demo".into() })))).unwrap();
        assert!(matches!(members.result, ResponseResult::TeamMembers { members } if members.iter().all(|m| m.member_id != member.member_id)));
        app.handle_api_request(request(Method::TeamDelete(TeamTarget { team: "demo".into() })));
        assert!(app.mailbox_deadline.is_none());
    }
}
