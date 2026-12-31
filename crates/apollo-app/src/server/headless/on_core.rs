//! What core and the other processes on it tell this one.

use super::*;
use crate::events::CoreNews;

/// How long the answer to a command waits until the window went where the command points.
const FOLLOW: Duration = Duration::from_secs(2);

impl HeadlessServer {
    pub(super) fn handle_core_news(&mut self, news: CoreNews) -> bool {
        let mut changed = false;
        let mut next = self.app.take_core_news(news);
        while let Some(news) = next {
            changed |= self.act_on_core_news(news);
            next = self.app.next_core_news();
        }
        changed
    }

    fn act_on_core_news(&mut self, news: CoreNews) -> bool {
        match news {
            CoreNews::Ask(message) => self
                .app
                .asked(*message)
                .is_some_and(|message| self.answer_public_request(message)),
            CoreNews::Told(topic, data) => self.do_as_told(&topic, &data),
            CoreNews::Ended(terminal) => self.app.note_ended(&terminal).is_some_and(|pane_id| {
                self.handle_internal_event_with_forwarding(AppEvent::PaneDied { pane_id })
            }),
            CoreNews::Away => {
                let machine = crate::core::machines::elsewhere();
                self.away = machine
                    .map(|machine| format!("{} is out of reach; reconnecting", machine.name));
                self.away.is_some()
            }
            // Nobody sees the helper, so nobody would tell it.
            CoreNews::Settings(_) if crate::engine::role() == Some(crate::engine::Role::Helper) => {
                self.reload_server_config(false);
                false
            }
            CoreNews::Settings(returns) => {
                self.app.hear_settings(returns);
                false
            }
            CoreNews::Came
            | CoreNews::HooksNotSet
            | CoreNews::Reply(_)
            | CoreNews::Event(_)
            | CoreNews::Gone(_)
            | CoreNews::Silent(_)
            | CoreNews::Lease(_)
            | CoreNews::Window(..) => {
                self.app.handle_core_news(news);
                false
            }
            CoreNews::Terminal(terminal, kind, effect) if kind == "effect" => {
                self.act_on_effect(&terminal, &effect);
                false
            }
            CoreNews::Document(_)
            | CoreNews::Terminal(..)
            | CoreNews::Terminals(_)
            | CoreNews::Processes(..) => {
                let told = matches!(&news, CoreNews::Document(name)
                    if self.app.is_about_held_terminal(name));
                self.sync_foreground_client_state();
                let view = self.app.state.agent_view_override.clone();
                self.app.handle_core_news(news);
                if told {
                    self.keep_control(true);
                }
                let another_view = self.app.state.agent_view_override != view;
                self.tell_agent_updates() || another_view
            }
            CoreNews::Reconnected if self.away.take().is_some() => {
                self.act_on_core_news(news);
                true
            }
            CoreNews::Layout(_)
            | CoreNews::Missed
            | CoreNews::Reconnected
            | CoreNews::Lost(_)
            | CoreNews::Recovered(..) => {
                let focus_before = self.shell_focus_targets();
                let focused_tabs_before = self.focused_shell_tabs();
                self.app.handle_core_news(news);
                self.reconcile_client_shell_locations();
                self.finish_shell_location_reconciliation(focus_before, &focused_tabs_before);
                self.reapply_controlled_shell_tab_geometry();
                true
            }
        }
    }

    /// Lets the one go who looked at a terminal alone, when another process took its control.
    pub(super) fn keep_control(&mut self, told: bool) {
        if let Some(terminal) = self.app.keep_held_terminal(told) {
            self.shutdown_terminal_stream_clients(
                terminal.as_str(),
                "terminal attach taken over".to_owned(),
            );
        }
    }

    /// Notifies the person at this window about changes of agents.
    pub(super) fn tell_agent_updates(&mut self) -> bool {
        let updates = self.app.take_agent_updates();
        for update in &updates {
            self.forward_semantic_agent_notification(update);
            self.forward_pane_state_update_notifications_to_clients(update);
        }
        self.tell_background_news() || !updates.is_empty()
    }

    /// Answers a request in the process of a command: here, or by the window that is open. The
    /// answer comes when the window shows what the command put in front.
    pub(super) fn answer_command(&mut self, message: api::ApiRequestMessage) -> bool {
        self.app.prepare_command(&message.request.method);
        let Some(mut message) = self.app.ask_window(message) else {
            return false;
        };
        self.app.recover_for_command(&message.request.method);
        let ends = message.request.method.operation().name.ends_with("close");
        let (proxy, answer) = std::sync::mpsc::channel();
        let respond_to = std::mem::replace(&mut message.respond_to, proxy);
        let method = message.request.method.clone();
        let changed = self.answer_public_request(message);
        self.app.tell_focused(&method);
        self.answer_when_shown(answer, respond_to, ends, asks_for_focus(&method));
        changed
    }

    /// Ends what a command asked of `git`: `None` when the event is no such thing. The window may
    /// look elsewhere by now.
    pub(super) fn finish_worktree_command(&mut self, event: &mut Option<AppEvent>) -> Option<bool> {
        if crate::engine::role() != Some(crate::engine::Role::Command) {
            return None;
        }
        let respond_to = match event.as_mut()? {
            AppEvent::WorktreeAddFinished(result) => &mut result.api_request.as_mut()?.respond_to,
            AppEvent::WorktreeRemoveFinished(result) => {
                &mut result.api_request.as_mut()?.respond_to
            }
            AppEvent::WorktreeReadFinished(result) => &mut result.respond_to,
            _ => return None,
        };
        let (proxy, answer) = std::sync::mpsc::channel();
        let respond_to = std::mem::replace(respond_to, proxy);
        let ends = matches!(event, Some(AppEvent::WorktreeRemoveFinished(_)));
        self.app.find_place();
        let changed = self
            .app
            .handle_internal_event_with_render_impact(event.take()?);
        // Also from a removed worktree: only this command knows its repository.
        self.answer_when_shown(answer, respond_to, ends, true);
        Some(changed)
    }

    /// Gives the answer to a command when the window shows what the command put in front.
    fn answer_when_shown(
        &mut self,
        answer: std::sync::mpsc::Receiver<String>,
        respond_to: std::sync::mpsc::Sender<String>,
        ends: bool,
        focus: bool,
    ) {
        // Where the focus falls when something ends is not told.
        if ends {
            self.app.accept_current_focus_without_events();
        } else {
            self.app.tell_focus_of_command();
        }
        self.app.sync_core();
        let (there, followed) = std::sync::mpsc::channel();
        let follows = self.app.follow_in_window(focus, there);
        let waiting = crate::thread_spawn::spawn_named("apollo-command-answer", move || {
            let Ok(answer) = answer.recv() else {
                return;
            };
            if follows {
                let _ = followed.recv_timeout(FOLLOW);
            }
            let _ = respond_to.send(answer);
        });
        if let Err(error) = waiting {
            tracing::error!(
                "cannot start a thread to answer a command: {}",
                crate::logging::known(&error)
            );
        }
    }
}

/// Whether a request says itself that it goes to what it makes or moves.
fn asks_for_focus(method: &api::schema::Method) -> bool {
    serde_json::to_value(method).is_ok_and(|request| request["params"]["focus"] == true)
}
