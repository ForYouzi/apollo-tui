//! Every short message over the panes: one solid block in the color of its kind,
//! with a mark, a bold title, an optional second line, and ends like the tabs.
use super::tree_render::{ledger_label, leans, mix, readable, signal_color};
use super::*;
use ratatui::style::Color;
use render::put_cells;
use tab_look::cell_width;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MessageKind {
    Copied,
    NeedsAttention,
    Finished,
    Update,
    Info,
    Warning,
    Error,
    Waiting,
    Off,
}

impl MessageKind {
    fn color(self, palette: &Palette) -> Color {
        match self {
            Self::Copied => palette.green,
            Self::NeedsAttention | Self::Error => palette.red,
            Self::Finished => palette.blue,
            Self::Update | Self::Info => palette.accent,
            Self::Warning | Self::Waiting => palette.yellow,
            Self::Off => palette.overlay0,
        }
    }

    /// Without tab caps the font may lack icons, so plain characters stand in.
    fn mark(self, icons: bool) -> &'static str {
        match (self, icons) {
            (Self::Copied, true) => "\u{f00c}",
            (Self::Copied, false) => "✓",
            (Self::NeedsAttention, true) => "\u{f0f3}",
            (Self::Finished, true) => "\u{f058}",
            (Self::Finished, false) => "●",
            (Self::Update, true) => "\u{f062}",
            (Self::Update, false) => "↑",
            (Self::Info, true) => "\u{f05a}",
            (Self::Info, false) => "i",
            (Self::Warning | Self::Error, true) => "\u{f071}",
            (Self::NeedsAttention | Self::Warning | Self::Error, false) => "!",
            (Self::Waiting, _) => "◐",
            (Self::Off, _) => "·",
        }
    }

    pub(super) fn of_event(kind: SemanticNotificationKind) -> Self {
        match kind {
            SemanticNotificationKind::NeedsAttention => Self::NeedsAttention,
            SemanticNotificationKind::Finished => Self::Finished,
            SemanticNotificationKind::UpdateInstalled => Self::Update,
            SemanticNotificationKind::Custom => Self::Info,
        }
    }

    pub(super) fn of_notice(kind: ClientEndpointNoticeKind) -> Self {
        match kind {
            ClientEndpointNoticeKind::Unsupported
            | ClientEndpointNoticeKind::Rejected
            | ClientEndpointNoticeKind::Failed => {
                Self::Error
            }
            ClientEndpointNoticeKind::Timeout | ClientEndpointNoticeKind::Unavailable => {
                Self::Warning
            }
        }
    }

    pub(super) fn of_status(status: ClientEndpointStatus) -> Self {
        match status {
            ClientEndpointStatus::Online => Self::Info,
            ClientEndpointStatus::Connecting | ClientEndpointStatus::Reconnecting => Self::Waiting,
            ClientEndpointStatus::Attention => Self::Error,
            ClientEndpointStatus::Disabled => Self::Off,
        }
    }
}

pub(super) struct Message<'a> {
    pub kind: MessageKind,
    pub title: &'a str,
    pub body: &'a str,
}

#[derive(Clone, Copy)]
pub(super) enum Side {
    Left,
    Center,
    Right,
}

/// Where a message goes: its side, whether it is at the bottom, and the rows
/// that something else already takes there.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub side: Side,
    pub bottom: bool,
    pub offset: u16,
}

impl Place {
    pub(super) fn top_left(offset: u16) -> Self {
        Self { side: Side::Left, bottom: false, offset }
    }

    pub(super) fn notification(position: crate::config::ToastApolloPosition, offset: u16) -> Self {
        use crate::config::ToastApolloPosition::*;
        let (side, bottom) = match position {
            TopLeft => (Side::Left, false),
            TopRight => (Side::Right, false),
            BottomLeft => (Side::Left, true),
            BottomRight => (Side::Right, true),
        };
        Self { side, bottom, offset }
    }

    pub(super) fn clipboard(position: crate::config::ToastClipboardPosition, offset: u16) -> Self {
        use crate::config::ToastClipboardPosition::*;
        let (side, bottom) = match position {
            TopLeft => (Side::Left, false),
            TopCenter => (Side::Center, false),
            TopRight => (Side::Right, false),
            BottomLeft => (Side::Left, true),
            BottomCenter => (Side::Center, true),
            BottomRight => (Side::Right, true),
        };
        Self { side, bottom, offset }
    }
}

impl Message<'_> {
    /// Three cells before the mark, the mark and a blank, the text, three cells after it.
    fn wanted_width(&self) -> u16 {
        let text = cell_width(self.title).max(cell_width(self.body));
        text.saturating_add(8)
    }

    pub(super) fn rect(&self, area: Rect, place: Place) -> Rect {
        if area.is_empty() {
            return Rect::default();
        }
        let width = self.wanted_width().min(area.width);
        let height = (1 + u16::from(!self.body.is_empty())).min(area.height);
        let x = match place.side {
            Side::Left => area.x,
            Side::Center => area.x + (area.width - width) / 2,
            Side::Right => area.right() - width,
        };
        let last = area.bottom() - height;
        let y = if place.bottom {
            last.saturating_sub(place.offset).max(area.y)
        } else {
            area.y.saturating_add(place.offset).min(last)
        };
        Rect::new(x, y, width, height)
    }

    /// Move away from the messages that are already there.
    pub(super) fn beside(&self, area: Rect, mut place: Place, taken: &[Rect]) -> Place {
        while let Some(other) = taken
            .iter()
            .find(|other| other.intersects(self.rect(area, place)))
        {
            let next = if place.bottom {
                area.bottom().saturating_sub(other.y)
            } else {
                other.bottom().saturating_sub(area.y)
            };
            if next <= place.offset {
                break;
            }
            place.offset = next;
        }
        place
    }

    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        place: Place,
        config: &ClientShellConfig,
    ) -> Rect {
        let rect = self.rect(area, place).intersection(buffer.area);
        if rect.is_empty() {
            return Rect::default();
        }
        let icons = tab_caps(config);
        let (fill, ink, dim) = self.colors(&config.palette);
        let tight = rect.width < self.wanted_width();
        // A fill without a color would draw the ends in the text color.
        let shaped = !tight && fill != Color::Reset;
        // Only the slanted caps can shape two rows as one block.
        let caps = icons.filter(|_| shaped && (rect.height == 1 || leans(icons)));
        let style = Style::default().fg(ink).bg(fill);
        let slope = if leans(caps) { rect.height } else { 1 };
        for y in rect.y..rect.bottom() {
            let shift = if caps.is_some() { rect.bottom() - 1 - y } else { 0 };
            let first = rect.x + shift;
            let last = rect.right() - slope + shift;
            for x in first..=last {
                let cell = &mut buffer[(x, y)];
                let behind = cell.bg;
                cell.reset();
                let end = caps.and_then(|[left, right]| match x {
                    _ if x == first => Some(left),
                    _ if x == last => Some(right),
                    _ => None,
                });
                match end {
                    Some(cap) => cell.set_symbol(cap).set_fg(fill).set_bg(behind),
                    None => cell.set_style(style),
                };
            }
        }
        let (mark_x, text_x, right) = if tight {
            (rect.x + 1, rect.x + 3, rect.right() - 1)
        } else {
            (rect.x + 3, rect.x + 5, rect.right() - 3)
        };
        let bold = style.add_modifier(Modifier::BOLD);
        put_cells(buffer, mark_x, rect.y, right, self.kind.mark(icons.is_some()), bold);
        ledger_label(buffer, text_x, rect.y, right, self.title, cell_width(self.title), bold);
        if rect.height > 1 {
            let detail = Style::default().fg(dim).bg(fill).add_modifier(Modifier::ITALIC);
            let y = rect.y + 1;
            ledger_label(buffer, text_x, y, right, self.body, cell_width(self.body), detail);
        }
        rect
    }

    /// On a narrow screen a message takes one whole row, above `above` other rows.
    pub(super) fn draw_banner(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        above: u16,
        config: &ClientShellConfig,
    ) -> Rect {
        let y = area.bottom().saturating_sub(above.saturating_add(1)).max(area.y);
        let rect = Rect::new(area.x, y, area.width, area.height.min(1));
        let rect = rect.intersection(buffer.area);
        if rect.is_empty() {
            return Rect::default();
        }
        let (fill, ink, dim) = self.colors(&config.palette);
        let style = Style::default().fg(ink).bg(fill);
        for x in rect.x..rect.right() {
            buffer[(x, y)].reset();
            buffer[(x, y)].set_style(style);
        }
        let bold = style.add_modifier(Modifier::BOLD);
        let right = rect.right();
        let mark = self.kind.mark(tab_caps(config).is_some());
        let x = put_cells(buffer, rect.x + 1, y, right, mark, bold);
        let x = put_cells(buffer, x, y, right, " ", style);
        let width = cell_width(self.title);
        ledger_label(buffer, x, y, right, self.title, width, bold);
        let x = x.saturating_add(width);
        if !self.body.is_empty() && x < right {
            let body = format!(" · {}", self.body);
            let detail = Style::default().fg(dim).bg(fill);
            ledger_label(buffer, x, y, right, &body, cell_width(&body), detail);
        }
        rect
    }

    /// The fill, the text on it, and the quieter second line.
    fn colors(&self, palette: &Palette) -> (Color, Color, Color) {
        let fill = self.kind.color(palette);
        let ink = readable(palette.fill_foreground(), fill, 4.5);
        (fill, ink, signal_color(mix(ink, fill, 0.18), fill))
    }
}

/// The tab caps, unless they are hidden or do not fit one cell.
fn tab_caps(config: &ClientShellConfig) -> Option<&[String; 2]> {
    let caps = config.tab_look.caps.as_ref();
    caps.filter(|caps| caps.iter().all(|cap| cell_width(cap) == 1))
}

/// Config warnings, one row each. Returns the rows they take.
pub(super) fn draw_diagnostics(
    buffer: &mut Buffer,
    area: Rect,
    message: &str,
    config: &ClientShellConfig,
) -> Vec<Rect> {
    let lines = message.lines().filter(|line| !line.trim().is_empty());
    (0..area.height)
        .zip(lines)
        .map(|(row, title)| {
            let message = Message { kind: MessageKind::Warning, title, body: "" };
            message.draw(buffer, area, Place::top_left(row), config)
        })
        .collect()
}

#[cfg(test)]
#[path = "tests/message.rs"]
mod tests;
