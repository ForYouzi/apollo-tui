use super::*;
use crate::client::shell::machine_box::{MachineBox, Stage, LAUNCHES};
use crate::remote::QuestionKind;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget, Wrap};

/// Everything is wrapped or cut to the box, whatever SSH or the server says.
pub(super) fn render_machine_box(
    b: &mut Buffer,
    view: &MachineBox,
    p: &Palette,
) -> Option<OverlayRender> {
    let base = Style::default().fg(p.text).bg(p.panel_bg);
    let quiet = base.fg(p.subtext0);
    let bold = base.add_modifier(Modifier::BOLD);
    let mut body = Vec::new();
    let mut push = |text: &str, style: Style| {
        body.extend(text.lines().map(|line| Line::styled(line.to_owned(), style)));
    };
    match &view.stage {
        Stage::Working(step) => push(step, base.fg(p.accent)),
        Stage::Connecting(_) => push("Saved. Connecting…", base.fg(p.accent)),
        Stage::Question {
            kind, text, again, ..
        } => {
            if *kind == QuestionKind::Trust {
                push("You have not connected to this machine before.", bold);
                // The buttons ask the question instead of `(yes/no/[fingerprint])?`.
                let shown = text
                    .lines()
                    .filter(|line| !line.contains("(yes/no"))
                    .collect::<Vec<_>>();
                push(&shown.join("\n"), base);
            } else {
                push(text, base);
            }
            if *again {
                push("That was not right. Try again.", base.fg(p.red));
            }
        }
        Stage::Missing { command, .. } => {
            push("Apollo is not installed there yet. This runs on that machine:", base);
            push(command, bold);
        }
        Stage::Ready { .. } => push("Start something there:", quiet),
        Stage::ConfirmRemove => push(
            "It leaves the list. Its agents keep running there.",
            base,
        ),
        Stage::Failed { message, hint } => {
            push(message, base.fg(p.red));
            if let Some(hint) = hint {
                push(hint, base);
            }
        }
    }
    let width = 76_u16.min(b.area.width.saturating_sub(4)).saturating_sub(4);
    let body = Paragraph::new(body).style(base).wrap(Wrap { trim: false });
    let input = view.takes_text();
    let choices = if matches!(view.stage, Stage::Ready { .. }) {
        LAUNCHES.len() as u16
    } else {
        0
    };
    // Title and gap above the text; the field or the choices, a gap and the buttons below.
    let below = choices + if input { 2 } else { 0 } + 2;
    let lines = u16::try_from(body.line_count(width.max(1))).unwrap_or(u16::MAX);
    let popup = popup(b.area, 76, lines.saturating_add(4 + below))?;
    let inner = panel(b, popup, p.accent, p.panel_bg)?;
    let inner = Rect::new(
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(2),
        inner.height,
    );
    let title = crate::ui::truncate_end(&view.title(), usize::from(inner.width));
    put_text(b, inner.x, inner.y, inner.width, &title, bold);
    let room = inner.height.saturating_sub(2 + below);
    body.render(Rect::new(inner.x, inner.y + 2, inner.width, room), b);
    let mut y = inner.y.saturating_add(2 + room);
    let mut rendered = OverlayRender {
        area: popup,
        ..OverlayRender::default()
    };
    if let Stage::Question { answer, .. } = &view.stage {
        if input && y + 1 < inner.bottom() {
            y += 1;
            let field = Rect::new(inner.x, y, inner.width, 1);
            let style = base.bg(p.surface0);
            b.set_style(field, style);
            let mask = answer.chars().min(usize::from(field.width.saturating_sub(2)));
            put_text(b, field.x + 1, y, field.width.saturating_sub(1), &"•".repeat(mask), style);
            rendered.cursor = (field.width > 1).then(|| crate::protocol::CursorState {
                x: field.x + 1 + mask as u16,
                y,
                visible: true,
                shape: 0,
            });
        }
    }
    if let Stage::Ready { selected, .. } = &view.stage {
        for (index, (label, _)) in LAUNCHES.iter().enumerate() {
            if y + 1 >= inner.bottom() {
                break;
            }
            let rect = Rect::new(inner.x, y, inner.width, 1);
            let style = if index == *selected {
                base.fg(p.accent_foreground()).bg(p.accent)
            } else {
                base
            };
            b.set_style(rect, style);
            put_text(b, rect.x + 1, y, rect.width.saturating_sub(1), label, style);
            rendered.worktree_rows.push((rect, index));
            y += 1;
        }
    }
    let labels = [view.primary(), view.secondary(), Some(view.cancel())];
    let widths = labels.map(|label| label.map_or(0, display_width));
    let shown = labels.iter().flatten().count() as u16;
    let total = widths.iter().sum::<u16>() + 2 * shown.saturating_sub(1);
    let mut x = inner.x + inner.width.saturating_sub(total) / 2;
    for (index, (label, width)) in labels.into_iter().zip(widths).enumerate() {
        let Some(label) = label else { continue };
        let rect = Rect::new(
            x.min(inner.right()),
            inner.bottom().saturating_sub(1),
            width.min(inner.right().saturating_sub(x)),
            1,
        );
        let style = if index == 0 {
            base.fg(p.accent_foreground()).bg(p.accent)
        } else {
            base.bg(p.surface0)
        };
        button(b, rect, label, style.add_modifier(Modifier::BOLD));
        match index {
            0 => rendered.primary = rect,
            1 => rendered.clear = rect,
            _ => rendered.cancel = rect,
        }
        x = x.saturating_add(width + 2);
    }
    Some(rendered)
}
