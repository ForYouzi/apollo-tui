//! What core and the other processes on it tell this one.

use super::*;
use crate::events::CoreNews;

/// How long the answer to a command waits until the window went where the command points.
const FOLLOW: Duration = Duration::from_secs(2);

impl HeadlessServer {
    pub(super) fn handle_core_news(&mut self, news: CoreNews) -> bool {
        match news {
            CoreNews::Ask(message) => self
                .app
                .asked(*message)
                .is_some_and(|message| self.answer_public_request(message)),
            CoreNews::Told(topic, data) => self.do_as_told(&topic, &data),
            CoreNews::Ended(terminal) => self.app.note_ended(&terminal).is_some_and(|pane_id| {
                self.handle_internal_event_with_forwarding(AppEvent::PaneDied {
                    pane_id,
                    exit_reason: crate::platform::ChildExitReason::Exited,
                })
            }),
            CoreNews::Reply(_) | CoreNews::Event(_) | CoreNews::Gone(_) | CoreNews::Folder(..) => {
                self.app.handle_core_news(news);
                false
            }
            CoreNews::Document(_)
            | CoreNews::Terminal(..)
            | CoreNews::Terminals(_)
            | CoreNews::Processes(..) => {
                let told = matches!(news, CoreNews::Document(_));
                self.sync_foreground_client_state();
                self.app.handle_core_news(news);
                if told {
                    self.keep_control(true);
                }
                self.tell_agent_updates()
            }
            CoreNews::Layout
            | CoreNews::Missed
            | CoreNews::Reconnected
            | CoreNews::Lost(_)
            | CoreNews::Recovered(..)
            | CoreNews::Restarted(_) => {
                let focus_before = self.shell_focus_targets();
                let focused_tabs_before = self.focused_shell_tabs();
                self.app.handle_core_news(news);
                self.reconcile_client_shell_locations();
                self.finish_shell_location_reconciliation(focus_before, &focused_tabs_before);
                self.reapply_controlled_shell_tab_geometry(false);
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
        !updates.is_empty()
    }

    /// Answers a request in the process of a command: here, or by the window that is open. The
    /// answer comes when the window shows what the command put in front.
    pub(super) fn answer_command(&mut self, message: api::ApiRequestMessage) -> bool {
        self.app.prepare_command(&message.request.method);
        let Some(mut message) = self.app.ask_window(message) else {
            return false;
        };
        self.app.recover_for_command(&message.request.method);
        let (proxy, answer) = std::sync::mpsc::channel();
        let respond_to = std::mem::replace(&mut message.respond_to, proxy);
        let changed = self.answer_public_request(message);
        self.app.tell_focus_of_command();
        self.app.sync_core();
        let (there, followed) = std::sync::mpsc::channel();
        let follows = self.app.follow_in_window(there);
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
            warn!(%error, "could not answer a command");
        }
        changed
    }
}
