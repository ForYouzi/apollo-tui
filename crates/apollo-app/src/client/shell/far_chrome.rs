//! What this window draws itself on panes of a tab with several machines.

use super::far_panes::Content;
use super::render::{display_width, put_text};
use super::*;

impl ClientShellState {
    /// Draws on the picture of the tab, whose panes are in `hits`.
    pub(super) fn draw_far_chrome(&self, buffer: &mut Buffer) {
        for hit in &self.hits.panes {
            let words = match self.far_content(&hit.pane_id) {
                Some(Content::Moved) => "Moved away",
                Some(Content::Unknown) => "Its machine is not in this window",
                Some(Content::Program { .. }) | None => continue,
            };
            let room = hit.inner_rect;
            let width = display_width(words).min(room.width);
            let style = Style::default().fg(self.config.palette.overlay0);
            put_text(buffer, room.x + (room.width - width) / 2, room.y + room.height / 2, width, words, style);
        }
    }
}
