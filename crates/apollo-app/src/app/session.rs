use super::App;

impl App {
    /// The layout or an agent changed: the others hear it at the end of this turn.
    pub(super) fn schedule_session_save(&mut self) {
        self.note_state_change();
    }

    pub(crate) fn sync_session_save_schedule(&mut self) {
        if std::mem::take(&mut self.state.session_dirty) {
            self.schedule_session_save();
        }
    }
}
