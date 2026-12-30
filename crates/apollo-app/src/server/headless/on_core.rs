//! What core and the other processes on it tell this one.

use super::*;
use crate::events::CoreNews;

/// How long the answer to a command waits until the window went where the command points.
const FOLLOW: Duration = Duration::from_secs(2);

impl HeadlessServer {
    pub(super) fn handle_core_news(&mut self, news: CoreNews) -> bool {
        match news {
            CoreNews::Ask(message) => {
                self.app.asked(*message).is_some_and(|message| self.answer_public_request(message))
            }
            CoreNews::Told(topic, data) => self.do_as_told(&topic, &data),
            CoreNews::Lease => {
                self.keep_control(true);
                false
            }
            CoreNews::Reply(_) | CoreNews::Event(_) | CoreNews::Gone(_) => {
                self.app.handle_core_news(news);
                false
            }
            CoreNews::Layout
            | CoreNews::Missed
            | CoreNews::Reconnected
            | CoreNews::Lost(_) => {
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

    /// Answers a request in the process of a command: here, or by the window that is open. The
    /// answer comes when the window shows what the command put in front.
    pub(super) fn answer_command(&mut self, message: api::ApiRequestMessage) -> bool {
        let Some(mut message) = self.app.ask_window(message) else {
            return false;
        };
        if let Err(error) = self.app.follow_panes_for(&message.request.method) {
            let _ = message.respond_to.send(crate::app::encode_error(
                message.request.id,
                "pane_not_readable",
                error.to_string(),
            ));
            return false;
        }
        let (proxy, answer) = std::sync::mpsc::channel();
        let respond_to = std::mem::replace(&mut message.respond_to, proxy);
        let changed = self.answer_public_request(message);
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
