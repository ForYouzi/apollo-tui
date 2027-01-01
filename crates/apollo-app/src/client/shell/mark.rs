//! The chip that says a machine or a workspace, and the words for what is out of reach. The sidebar
//! and the headers of panes have the same.

use super::render::{display_width, put_cells};
use super::tree_render::shape_ends;
use super::*;
use crate::api::schema::AgentStatus;
use ratatui::style::Color;
use std::time::Instant;

/// The chip at the right end of the second line: a machine, or a workspace.
pub(super) struct Mark {
    pub(super) icon: String,
    pub(super) name: String,
    /// The line to that machine is lost.
    pub(super) sign: &'static str,
    pub(super) colors: (Color, Color),
}

/// A name in a chip has no more cells.
pub(super) const MARK_NAME: u16 = 10;

impl Mark {
    /// What fits into `room`, from the whole chip down to one letter.
    fn text(&self, room: u16) -> Option<String> {
        let sign = if self.sign.is_empty() { String::new() } else { format!(" {}", self.sign) };
        let name = cut_front(&self.name, MARK_NAME);
        let whole = format!("{} {name}{sign}", self.icon);
        if !self.icon.is_empty() && display_width(&whole) + 2 <= room {
            return Some(whole);
        }
        let short = format!("{name}{sign}");
        if display_width(&short) + 2 <= room {
            return Some(short);
        }
        if room >= 5 + display_width(&sign) {
            let cells = room - 2 - display_width(&sign);
            return Some(format!("{}{sign}", cut_front(&self.name, cells)));
        }
        let first = match self.sign.is_empty() {
            true => self.name.chars().next()?.to_string(),
            false => self.sign.to_owned(),
        };
        (room >= 2 + display_width(&first)).then_some(first)
    }

    /// Draws it so that it ends at `right`, and gives its first column.
    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        (right, y): (u16, u16),
        room: u16,
        behind: Color,
        config: &ClientShellConfig,
    ) -> u16 {
        let Some(text) = self.text(room) else {
            return right;
        };
        let x = right - display_width(&text) - 2;
        let rect = Rect::new(x, y, right - x, 1);
        let has_color = self.colors.0 != Color::Reset;
        let (open, close) = if has_color { (" ", " ") } else { ("[", "]") };
        let style = Style::default().fg(self.colors.1).bg(self.colors.0);
        put_cells(buffer, x, y, right, &format!("{open}{text}{close}"), style);
        if has_color {
            let caps = config
                .tab_look
                .caps
                .as_ref()
                .filter(|caps| caps.iter().all(|cap| tab_look::cell_width(cap) == 1));
            shape_ends(buffer, rect, self.colors.0, behind, caps);
        }
        x
    }
}

/// Long names of machines differ at the end, so the beginning goes.
pub(super) fn cut_front(name: &str, cells: u16) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    if display_width(name) <= cells {
        return name.to_owned();
    }
    let mut kept = Vec::new();
    let mut width = 1;
    for part in name.graphemes(true).rev() {
        width += display_width(part);
        if width > cells {
            break;
        }
        kept.push(part);
    }
    kept.push("…");
    kept.into_iter().rev().collect()
}

/// What an agent did when its machine was seen last.
pub(super) fn status_before(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Blocked => "Needed you",
        AgentStatus::Working => "Was working",
        AgentStatus::Done => "Was done",
        AgentStatus::Idle | AgentStatus::Unknown => "Was idle",
    }
}

/// For how long a machine is out of reach, from one minute on, and when that changes next.
pub(super) fn away_age(since: Instant, now: Instant) -> Option<(String, Instant)> {
    let minutes = now.saturating_duration_since(since).as_secs() / 60;
    let next = since + std::time::Duration::from_secs((minutes + 1) * 60);
    (minutes > 0).then(|| (tree_age::short_age(minutes), next))
}


/// The sign of a line that is lost, in place of anything in a color.
pub(super) fn lost_sign(status: ClientEndpointStatus) -> &'static str {
    match status {
        ClientEndpointStatus::Online => "",
        ClientEndpointStatus::Attention => "!",
        ClientEndpointStatus::Disabled => "○",
        _ => "◐",
    }
}
