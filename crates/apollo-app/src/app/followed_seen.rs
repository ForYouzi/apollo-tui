//! Whether a person saw what an agent did last. The label `apollo.seen` has the turn that was
//! seen: a later one is `done`.

use std::collections::HashMap;

use serde_json::json;

use super::App;
use crate::api::schema::Method;
use crate::detect::AgentState;
use crate::terminal::TerminalId;

pub(crate) const LABEL: &str = "apollo.seen";

#[derive(Default)]
pub(super) struct Seen {
    /// The label of each terminal as this process last took it over.
    labels: HashMap<TerminalId, Option<i64>>,
    /// The turn that a person at this window saw of each terminal on its screen. It is told once:
    /// then somebody can mark it as unread elsewhere, and a screen left alone doesn't undo that.
    looked: HashMap<TerminalId, i64>,
}

impl App {
    pub(super) fn seen_flag(&mut self, id: &TerminalId) -> Option<&mut bool> {
        let panes = self.state.workspaces.iter_mut().flat_map(|workspace| &mut workspace.tabs);
        let mut panes = panes.flat_map(|tab| tab.panes.values_mut());
        if let Some(pane) = panes.find(|pane| pane.attached_terminal_id == *id) {
            return Some(&mut pane.seen);
        }
        let mut detached = self.state.detached_terminals.iter_mut();
        detached
            .find(|detached| detached.terminal_id == *id)
            .map(|detached| &mut detached.seen)
    }

    fn turn_and_label(&self, id: &TerminalId) -> Option<(i64, Option<i64>)> {
        let record = self.on_core.as_ref()?.agents.record(id.as_str())?;
        let label = record.label(LABEL).and_then(|label| label.parse().ok());
        Some((record.turn as i64, label))
    }

    /// Takes over what another process says about it. `anew` when nothing was known here.
    pub(super) fn follow_seen(&mut self, id: &TerminalId, anew: bool) {
        let Some((turn, label)) = self.turn_and_label(id) else { return };
        let Some(on) = &mut self.on_core else { return };
        let known = on.seen.labels.insert(id.clone(), label);
        let is_told = on.seen.looked.get(id) == Some(&turn);
        if (!anew && known == Some(label)) || (self.looks_at(id) && !is_told) {
            return;
        }
        let idle = self
            .state
            .terminals
            .get(id)
            .is_some_and(|terminal| terminal.state == AgentState::Idle);
        let seen = !idle || label.is_none_or(|label| turn <= label);
        if let Some(flag) = self.seen_flag(id) {
            if std::mem::replace(flag, seen) != seen {
                self.render_dirty.request_generic();
                self.render_notify.notify_one();
            }
        }
    }

    /// Tells the others when the state came to another answer than the label, as after a new
    /// conversation, or work that ended while the agent waited for a person.
    pub(super) fn tell_seen(&mut self, id: &TerminalId) {
        if !self.leads() {
            return;
        }
        let Some((turn, label)) = self.turn_and_label(id) else { return };
        let Some(seen) = self.seen_flag(id).copied() else { return };
        if seen != label.is_none_or(|label| turn <= label) {
            self.write_seen(id, if seen { turn } else { turn - 1 });
        }
    }

    /// A person looks at the panes on the screen of this window.
    pub(super) fn tell_looked_at(&mut self) {
        let mut seen = self.drawn_terminals();
        seen.retain(|id| self.looks_at(id));
        let Some(on) = &mut self.on_core else { return };
        on.seen.looked.retain(|id, _| seen.contains(id));
        for id in seen {
            let Some((turn, _)) = self.turn_and_label(&id) else { continue };
            let told = self
                .on_core
                .as_mut()
                .and_then(|on| on.seen.looked.insert(id.clone(), turn));
            if told == Some(turn) {
                continue;
            }
            if self.seen_flag(&id).is_some_and(|seen| !std::mem::replace(seen, true)) {
                self.render_dirty.request_generic();
                self.render_notify.notify_one();
            }
            self.tell_seen_here(&id);
        }
    }

    /// A command without a window went to a tab: that is as good as a look.
    pub(crate) fn tell_focused(&mut self, method: &Method) {
        let goes_there = matches!(
            method,
            Method::AgentFocus(_)
                | Method::PaneFocus(_)
                | Method::PaneFocusDirection(_)
                | Method::TabFocus(_)
                | Method::WorkspaceFocus(_)
        );
        if goes_there {
            let front = self.drawn_terminals();
            front.iter().for_each(|id| self.tell_seen_here(id));
        }
    }

    fn tell_seen_here(&mut self, id: &TerminalId) {
        let Some((turn, label)) = self.turn_and_label(id) else {
            return;
        };
        if label.is_none_or(|label| turn > label)
            && turn > 0
            && self.seen_flag(id).is_some_and(|seen| *seen)
        {
            self.write_seen(id, turn);
        }
    }

    fn write_seen(&mut self, id: &TerminalId, turn: i64) {
        let Some(core) = self.core() else { return };
        let label = json!({"terminal": id.as_str(), "labels": {LABEL: turn.to_string()}});
        if crate::engine::has_window() && !core.is_away() {
            // The label comes back as news of the terminal.
            return core.post("terminal.label", label);
        }
        match core.call("terminal.label", label) {
            Ok(record) => {
                self.take_record(&record);
                if let Some(on) = &mut self.on_core {
                    on.seen.labels.insert(id.clone(), Some(turn));
                }
            }
            Err(error) => {
                crate::logging::core_failed!(
                    error,
                    "{} was not noted as seen",
                    crate::logging::terminal(id.as_str())
                );
                if let Some(on) = &mut self.on_core {
                    on.seen.looked.remove(id);
                }
            }
        }
    }
}
