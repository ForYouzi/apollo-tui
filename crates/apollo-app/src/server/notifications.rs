use crate::app;
use crate::app::state::AppState;
use crate::config;
use crate::detect::AgentState;
use crate::layout::PaneId;
use crate::protocol;

pub(crate) fn should_forward_toast_to_clients(delivery: config::ToastDelivery) -> bool {
    toast_notify_kind(delivery).is_some()
}

pub(crate) fn toast_notify_kind(delivery: config::ToastDelivery) -> Option<protocol::NotifyKind> {
    match delivery {
        config::ToastDelivery::Terminal => Some(protocol::NotifyKind::Toast),
        config::ToastDelivery::System => Some(protocol::NotifyKind::SystemToast),
        config::ToastDelivery::Off | config::ToastDelivery::Apollo => None,
    }
}

pub(crate) fn toast_message_from_state_change(
    state: &AppState,
    pane_id: PaneId,
    suppress_active_tab_notifications: bool,
    prev_state: AgentState,
    new_state: AgentState,
) -> Option<String> {
    state
        .workspaces
        .iter()
        .enumerate()
        .find_map(|(ws_idx, ws)| {
            ws.tabs.iter().find_map(|tab| {
                let pane = tab.panes.get(&pane_id)?;
                let agent_label = state
                    .terminals
                    .get(&pane.attached_terminal_id)
                    .and_then(|terminal| terminal.effective_agent_label())?;
                let kind = app::actions::notification_toast_for_state_change(
                    suppress_active_tab_notifications,
                    prev_state,
                    new_state,
                )?;
                let agent = app::actions::agent_in_notice(ws, &state.terminals, pane_id);
                Some(format!(
                    "{} {}: {}",
                    agent.as_deref().unwrap_or(agent_label),
                    toast_event_text(kind),
                    app::actions::notification_context(
                        ws,
                        &state.terminals,
                        ws_idx,
                        pane_id,
                        agent.as_deref(),
                    )
                ))
            })
        })
}

fn toast_event_text(kind: app::state::ToastKind) -> &'static str {
    match kind {
        app::state::ToastKind::NeedsAttention => "needs attention",
        app::state::ToastKind::Finished => "finished",
        app::state::ToastKind::UpdateInstalled => "updated",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Agent;

    #[test]
    fn a_message_has_the_names_of_core_and_the_program_without_them() {
        let mut state = AppState::test_new();
        state.workspaces.push(crate::workspace::Workspace::test_new("stale"));
        state.ensure_test_terminals();
        let root = state.workspaces[0].tabs[0].root_pane;
        let id = state.workspaces[0].terminal_id(root).cloned().unwrap();
        state.workspaces[0].custom_name = None;
        state.workspaces[0].identity_cwd = "/work/api".into();
        let terminal = state.terminals.get_mut(&id).unwrap();
        terminal.set_detected_state(Some(Agent::Codex), AgentState::Idle);
        let message = |state: &AppState| {
            let (before, now) = (AgentState::Working, AgentState::Idle);
            toast_message_from_state_change(state, root, false, before, now).unwrap()
        };
        assert_eq!(message(&state), "codex finished: api · 1");
        state.terminals.get_mut(&id).unwrap().names = Some(crate::shared::records::Names {
            agent: "storefront · Fix the login".into(),
            short: "Fix the login".into(),
            workspace: Some("storefront".into()),
            ..Default::default()
        });
        assert_eq!(message(&state), "Fix the login finished: storefront · 1");
    }
}
