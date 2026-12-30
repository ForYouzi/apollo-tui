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
            CoreNews::Ended(terminal) => match self.app.pane_of_terminal(&terminal) {
                Some(pane_id) => self.handle_internal_event_with_forwarding(AppEvent::PaneDied {
                    pane_id,
                    exit_reason: crate::platform::ChildExitReason::Exited,
                }),
                // The pane has another program by now.
                None => false,
            },
            CoreNews::Told(topic, data) => self.do_as_told(&topic, &data),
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

    /// Answers a request in the process of a command: here, or by the window that is open. The
    /// answer comes when the window shows what the command put in front.
    pub(super) fn answer_command(&mut self, message: api::ApiRequestMessage) -> bool {
        let Some(mut message) = self.app.ask_window(message) else {
            return false;
        };
        let (proxy, answer) = std::sync::mpsc::channel();
        let respond_to = std::mem::replace(&mut message.respond_to, proxy);
        let changed = self.answer_public_request(message);
        self.answer_when_shown(answer, respond_to);
        changed
    }

    /// Ends what a command asked of `git`. The window may look elsewhere by now.
    pub(super) fn finish_worktree_command(&mut self, mut event: AppEvent) -> Result<bool, AppEvent> {
        if crate::engine::role() != Some(crate::engine::Role::Command) {
            return Err(event);
        }
        let respond_to = match &mut event {
            AppEvent::WorktreeAddFinished(result) => {
                result.api_request.as_mut().map(|request| &mut request.respond_to)
            }
            AppEvent::WorktreeRemoveFinished(result) => {
                result.api_request.as_mut().map(|request| &mut request.respond_to)
            }
            AppEvent::WorktreeReadFinished(result) => Some(&mut result.respond_to),
            _ => None,
        };
        let Some(respond_to) = respond_to else {
            return Err(event);
        };
        let (proxy, answer) = std::sync::mpsc::channel();
        let respond_to = std::mem::replace(respond_to, proxy);
        self.app.find_place();
        let changed = self.app.handle_internal_event_with_render_impact(event);
        self.answer_when_shown(answer, respond_to);
        Ok(changed)
    }

    /// Gives the answer to a command when the window shows what the command put in front.
    fn answer_when_shown(
        &mut self,
        answer: std::sync::mpsc::Receiver<String>,
        respond_to: std::sync::mpsc::Sender<String>,
    ) {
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
    }
}
