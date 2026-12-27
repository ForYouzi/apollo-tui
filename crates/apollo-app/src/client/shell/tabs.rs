use super::*;

use super::super::pills::{
    pills_width, render_pills, shorten, ControlLook, PillContext, CONTROL_MODE, SESSION_MAX_CELLS,
};
use super::super::tab_look::{cell_width, stock_label, tab_attention, PieceKind, TabLook};

const TAB_SCROLL_BUTTON_WIDTH: u16 = 3;
const MIN_TAB_STRIP_WIDTH: u16 =
    MIN_TAB_WIDTH + NEW_TAB_WIDTH + TAB_SCROLL_BUTTON_WIDTH.saturating_mul(2);

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_tab_bar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    tab_scroll: &mut usize,
    reveal_focused_tab: &mut bool,
    tab_drag_insert_index: Option<usize>,
    pills: &PillContext,
    hits: &mut ShellHitMap,
) {
    let control = pills.prefix.then(|| ControlLook::new(&config.palette));
    let bar_palette = control.map(|control| control.bar_palette(&config.palette));
    let palette = bar_palette.as_ref().unwrap_or(&config.palette);
    let look = &config.tab_look;
    buffer.set_style(area, Style::default().bg(palette.panel_bg));
    let tabs = snapshot
        .tabs
        .iter()
        .filter(|tab| Some(tab.workspace_id.as_str()) == snapshot.focused_workspace_id.as_deref())
        .collect::<Vec<_>>();
    let desired_widths = tabs
        .iter()
        .map(|tab| look.width(tab, snapshot))
        .collect::<Vec<_>>();
    let shaped = look.shaped();
    // The stock look measures as upstream does; an apollo shape measures as
    // the drawer draws.
    let gap = if shaped {
        cell_width(&look.separator)
    } else {
        display_width(&look.separator)
    };
    let status = tab_bar_status_areas(snapshot, config, pills, area);
    let content = status.content;
    let mouse_chrome = config.mouse_capture;
    let new_tab_width = if mouse_chrome && look.new_tab_button {
        NEW_TAB_WIDTH
    } else {
        0
    };
    let gaps = tabs.len().saturating_sub(1).min(u16::MAX as usize) as u16;
    let desired_total = desired_widths
        .iter()
        .copied()
        .fold(0_u16, u16::saturating_add)
        .saturating_add(gap.saturating_mul(gaps))
        .saturating_add(new_tab_width);
    let overflow =
        desired_total > content.width && (!mouse_chrome || content.width >= MIN_TAB_STRIP_WIDTH);
    // An apollo shape keeps one cell at each end of an overflowing strip for
    // the `…` markers: they are never hits and never cover a cap. The stock
    // look draws them over its own padding, as upstream does.
    let marker = u16::from(overflow && shaped);
    let available = if overflow && mouse_chrome {
        content
            .width
            .saturating_sub(new_tab_width)
            .saturating_sub(TAB_SCROLL_BUTTON_WIDTH.saturating_mul(2))
    } else {
        content.width.saturating_sub(new_tab_width)
    }
    .saturating_sub(marker.saturating_mul(2));
    let max_scroll = max_tab_scroll(&desired_widths, available, gap);
    if !overflow {
        *tab_scroll = 0;
    } else if *reveal_focused_tab {
        if let Some(focused) = tabs.iter().position(|tab| tab.focused) {
            *tab_scroll =
                centered_tab_scroll(focused, &desired_widths, available, gap).min(max_scroll);
        }
    } else {
        *tab_scroll = (*tab_scroll).min(max_scroll);
    }
    *reveal_focused_tab = false;

    let mut x = content.x;
    let tab_right = if overflow && mouse_chrome {
        hits.tab_scroll_left = Rect::new(
            content.x,
            content.y,
            TAB_SCROLL_BUTTON_WIDTH.min(content.width),
            1,
        );
        put_text(
            buffer,
            hits.tab_scroll_left.x,
            content.y,
            hits.tab_scroll_left.width,
            " < ",
            Style::default()
                .fg(if *tab_scroll > 0 {
                    palette.overlay1
                } else {
                    palette.overlay0
                })
                .bg(palette.surface0),
        );
        x = hits.tab_scroll_left.right();
        content
            .right()
            .saturating_sub(new_tab_width + TAB_SCROLL_BUTTON_WIDTH)
    } else {
        content.right().saturating_sub(new_tab_width)
    };

    x = x.saturating_add(marker);
    // Where tabs may end; the scroll button and `…` keep their stock place.
    let strip_right = tab_right.saturating_sub(marker);
    let mut first_visible = None;
    let mut last_visible = None;
    for (index, tab) in tabs.iter().enumerate().skip(*tab_scroll) {
        let desired = desired_widths[index];
        // Separators sit only between tabs: painted, never hits.
        let separator = if first_visible.is_some() { gap } else { 0 };
        let start = x.saturating_add(separator);
        let width = desired.min(strip_right.saturating_sub(start));
        if width == 0 {
            break;
        }
        if width < desired && shaped {
            // A shaped tab shrinks (a template cuts its name but keeps ` #n`)
            // and keeps both caps; one that cannot is left out rather than cut.
            let (left_cap, right_cap) = look.cap_widths();
            let fits = match width.checked_sub(left_cap.saturating_add(right_cap)) {
                Some(body) if look.label.is_some() => look.fit_label(tab, snapshot, body).is_some(),
                Some(body) => body > 0,
                None => false,
            };
            if !fits {
                break;
            }
        }
        if separator > 0 {
            put_text(
                buffer,
                x,
                area.y,
                separator,
                &look.separator,
                control.map_or(Style::default().bg(palette.panel_bg), |control| control.row()),
            );
        }
        let rect = Rect::new(start, area.y, width, 1);
        render_tab(buffer, rect, tab, snapshot, look, palette, control);
        hits.tabs.push((rect, tab.tab_id.clone()));
        first_visible.get_or_insert(index);
        last_visible = Some(index);
        x = rect.right();
        if width < desired {
            break;
        }
    }
    if first_visible.is_some() {
        // The stock one-cell gap before the new-tab button, whatever the separator.
        x = x.saturating_add(1);
    }

    if overflow && mouse_chrome {
        hits.tab_scroll_right = Rect::new(tab_right, area.y, TAB_SCROLL_BUTTON_WIDTH, 1);
        let can_scroll_right = *tab_scroll < max_scroll;
        put_text(
            buffer,
            hits.tab_scroll_right.x,
            area.y,
            hits.tab_scroll_right.width,
            " > ",
            Style::default()
                .fg(if can_scroll_right {
                    palette.overlay1
                } else {
                    palette.overlay0
                })
                .bg(palette.surface0),
        );
        hits.new_tab = Rect::new(
            hits.tab_scroll_right.right(),
            area.y,
            content
                .right()
                .saturating_sub(hits.tab_scroll_right.right())
                .min(new_tab_width),
            1,
        );
    } else if mouse_chrome {
        hits.new_tab = Rect::new(
            x.min(content.right()),
            area.y,
            content.right().saturating_sub(x).min(NEW_TAB_WIDTH),
            1,
        );
    }
    if new_tab_width == 0 {
        hits.new_tab = Rect::default();
    } else {
        put_text(
            buffer,
            hits.new_tab.x,
            area.y,
            hits.new_tab.width,
            " + ",
            Style::default().fg(palette.overlay1).bg(palette.panel_bg),
        );
    }

    // A shaped look draws a marker only in the cell it reserved for it.
    let markers = !shaped || marker == 1;
    if markers && first_visible.is_some_and(|index| index > 0) {
        let ellipsis_x = if hits.tab_scroll_left.width > 0 {
            hits.tab_scroll_left.right()
        } else {
            content.x
        };
        put_text(
            buffer,
            ellipsis_x,
            area.y,
            u16::from(ellipsis_x < content.right()),
            "…",
            Style::default().fg(palette.overlay0),
        );
    }
    if markers && last_visible.is_some_and(|index| index + 1 < tabs.len()) {
        let ellipsis_x = if hits.tab_scroll_right.width > 0 {
            hits.tab_scroll_right.x.saturating_sub(1)
        } else {
            content.right().saturating_sub(1)
        };
        put_text(
            buffer,
            ellipsis_x,
            area.y,
            u16::from(ellipsis_x >= content.x && ellipsis_x < content.right()),
            "…",
            Style::default().fg(palette.overlay0),
        );
    }

    if let Some(insert_index) = tab_drag_insert_index {
        if let Some(indicator_x) = tab_drop_indicator_x(hits, &tabs, insert_index) {
            put_text(
                buffer,
                indicator_x.min(content.right().saturating_sub(1)),
                area.y,
                1,
                "│",
                Style::default().fg(control.map_or(palette.accent, |_| palette.text)),
            );
        }
    }
    hits.tab_bar_prefix = render_tab_bar_sides(buffer, &status, snapshot, config, pills, palette);
    if let Some(control) = control.filter(|_| !overflow) {
        let used = if first_visible.is_some() { x } else { content.x };
        let from = used.max(hits.new_tab.right()).saturating_add(1);
        let free = Rect {
            x: from,
            width: content.right().saturating_sub(1).saturating_sub(from),
            ..content
        };
        let labelled = render_control_hint(
            buffer,
            free,
            config,
            control,
            hits.tab_bar_prefix.is_empty(),
            pills.hint,
        );
        if hits.tab_bar_prefix.is_empty() {
            hits.tab_bar_prefix = labelled;
        }
    }
}

/// How to leave control mode and list its keys, right-aligned in the tab row's
/// `free` cells. The longest form that fits is drawn, or nothing. `name_mode`
/// puts the label first, for a bar without a session pill; its cells are
/// returned. Without `hint` only that label is drawn.
fn render_control_hint(
    buffer: &mut Buffer,
    free: Rect,
    config: &ClientShellConfig,
    control: ControlLook,
    name_mode: bool,
    hint: bool,
) -> Rect {
    let row = control.row();
    let key = row.add_modifier(Modifier::BOLD);
    let back = format!(" {}", crate::input::NORMAL_MODE);
    let mut long = vec![("esc".to_owned(), key), (back, row)];
    let short = vec![("esc".to_owned(), key), (" back".to_owned(), row)];
    let mut full = long.clone();
    if let Some(help) = config.control_key(crate::input::KeybindAction::Help, &config.keybinds.keybinds.help) {
        full.extend([
            ("   ".to_owned(), row),
            (help, key),
            (" all keys".to_owned(), row),
        ]);
    }
    let label = (format!(" {CONTROL_MODE} "), control.label());
    let forms = if name_mode {
        let named = |mut hint: Vec<(String, Style)>| {
            hint.splice(0..0, [label.clone(), ("  ".to_owned(), row)]);
            hint
        };
        vec![named(full), named(std::mem::take(&mut long)), named(short), vec![label.clone()]]
    } else {
        vec![full, long, short]
    };
    let forms = match (hint, name_mode) {
        (true, _) => forms,
        // A popup is open: Esc closes that first.
        (false, true) => vec![vec![label.clone()]],
        (false, false) => return Rect::default(),
    };
    let width = |form: &[(String, Style)]| {
        form.iter()
            .fold(0u16, |sum, (text, _)| sum.saturating_add(cell_width(text)))
    };
    let Some(form) = forms.into_iter().find(|form| width(form) <= free.width) else {
        return Rect::default();
    };
    let start = free.right().saturating_sub(width(&form));
    let mut x = start;
    for (text, style) in &form {
        x = put_cells(buffer, x, free.y, free.right(), text, *style);
    }
    if name_mode {
        Rect::new(start, free.y, cell_width(&label.0), 1)
    } else {
        Rect::default()
    }
}

/// Draws one tab into `rect`, clipping from the right: left cap, body, right
/// cap. Caps take the tab's bg as fg over the panel background. A templated
/// label too wide for the body shrinks its name (see `TabLook::fit_label`).
fn render_tab(
    buffer: &mut Buffer,
    rect: Rect,
    tab: &ClientShellTab,
    snapshot: &ClientShellSnapshot,
    look: &TabLook,
    palette: &Palette,
    control: Option<ControlLook>,
) {
    let attention = tab_attention(tab);
    let style = match control {
        Some(control) => control.tab(tab.focused, attention),
        None => look.style(tab, attention, palette),
    };
    let cap_style = TabLook::cap_style(style, palette);
    let (left_cap, right_cap) = look.cap_widths();
    let body_desired = look
        .width(tab, snapshot)
        .saturating_sub(left_cap)
        .saturating_sub(right_cap);
    let right = rect.right();
    let mut x = rect.x;
    if let Some([left, _]) = look.caps.as_ref() {
        x = put_segment(buffer, x, rect.y, right, left, cap_style);
    }
    // The right cap keeps its cells; without caps this is the stock clip.
    let body = body_desired.min(right.saturating_sub(x).saturating_sub(right_cap));
    if look.label.is_none() {
        // The v0.9.5 drawing: padding and label as one string, so a label
        // that starts with a combining mark joins the padding as upstream.
        let name = stock_label(tab);
        let padding = body.saturating_sub(display_width(&name));
        let left = padding / 2;
        let text = format!(
            "{empty:left$}{name}{empty:right_padding$}",
            empty = "",
            left = left as usize,
            right_padding = padding.saturating_sub(left) as usize,
        );
        put_text(buffer, x, rect.y, body, &text, style);
        underline_words_only(buffer, rect);
        if let Some([_, right_glyph]) = look.caps.as_ref() {
            put_segment(
                buffer,
                x.saturating_add(body),
                rect.y,
                right,
                right_glyph,
                cap_style,
            );
        }
        return;
    }
    let label = look
        .fit_label(tab, snapshot, body)
        .unwrap_or_else(|| look.pieces(tab, snapshot));
    let padding = body.saturating_sub(label.width());
    let left = padding / 2;
    let body_right = x.saturating_add(body);
    let pad = |cells: u16| " ".repeat(usize::from(cells));
    let mut cursor = put_cells(buffer, x, rect.y, body_right, &pad(left), style);
    for piece in &label.pieces {
        let piece_style = if piece.kind == PieceKind::Status && control.is_none() {
            look.mark_style(tab, style, palette)
        } else {
            style
        };
        cursor = put_cells(buffer, cursor, rect.y, body_right, &piece.text, piece_style);
    }
    put_cells(
        buffer,
        cursor,
        rect.y,
        body_right,
        &pad(padding - left),
        style,
    );
    if let Some([_, right_glyph]) = look.caps.as_ref() {
        put_cells(buffer, body_right, rect.y, right, right_glyph, cap_style);
    }
    underline_words_only(buffer, rect);
}

/// Takes the underline off a tab's blank cells.
fn underline_words_only(buffer: &mut Buffer, tab: Rect) {
    for x in tab.x..tab.right() {
        if let Some(cell) = buffer.cell_mut((x, tab.y)) {
            if cell.symbol() == " " {
                cell.modifier.remove(Modifier::UNDERLINED);
            }
        }
    }
}

/// Cells the server's `tab_bar_right` segments take (the stock status).
fn tab_bar_status_width(snapshot: &ClientShellSnapshot) -> u16 {
    let content = snapshot.tab_bar_right.iter().fold(0u16, |width, segment| {
        width.saturating_add(display_width(&segment.text))
    });
    let separators = snapshot.tab_bar_right.len().saturating_sub(1);
    content.saturating_add(
        display_width(&snapshot.tab_bar_right_separator)
            .saturating_mul(separators.min(u16::MAX as usize) as u16),
    )
}

/// Cells the left and right sides reserve (see [`PillContext::widest`]).
/// Apollo right pills replace the server's segments.
pub(crate) fn tab_bar_status_widths(
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    session: &str,
    control_mode: bool,
) -> (u16, u16) {
    let widest = PillContext::widest(session, SESSION_MAX_CELLS, control_mode);
    let look = &config.tab_look;
    let width = |pills: &[super::super::pills::Pill]| {
        pills_width(pills, &widest, look.caps.as_ref(), &look.separator)
    };
    let right = config
        .pills
        .right
        .as_deref()
        .map_or_else(|| tab_bar_status_width(snapshot), width);
    (width(&config.pills.left), right)
}

struct TabBarAreas {
    left: Option<Rect>,
    right: Option<Rect>,
    /// Cells each side's session pill text may take.
    left_session_cells: u16,
    right_session_cells: u16,
    /// What is left for the tabs: after the left pills plus one cell, before
    /// one cell and the right side.
    content: Rect,
}

/// Each side is drawn only while the tab strip keeps its minimum width; the
/// right side claims room first.
fn tab_bar_status_areas(
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    pills: &PillContext,
    area: Rect,
) -> TabBarAreas {
    // The first tab is as far from the pills as tabs are from each other.
    let left_gap = cell_width(&config.tab_look.separator);
    let fits = |room: u16, width: u16, gap: u16| {
        width > 0 && room.saturating_sub(width.saturating_add(gap)) >= MIN_TAB_STRIP_WIDTH
    };
    let (left_width, right_width) = tab_bar_status_widths(snapshot, config, pills.session, pills.prefix);
    let (right_session_cells, right_width) = match config.pills.right.as_deref() {
        Some(right_pills) => fit_side(
            config,
            right_pills,
            pills,
            right_width,
            area.width
                .saturating_sub(1)
                .saturating_sub(MIN_TAB_STRIP_WIDTH),
        ),
        None => (SESSION_MAX_CELLS, right_width),
    };
    let right = fits(area.width, right_width, 1).then(|| {
        Rect::new(
            area.right().saturating_sub(right_width),
            area.y,
            right_width,
            1,
        )
    });
    let mut content = Rect {
        width: area
            .width
            .saturating_sub(right.map_or(0, |right| right.width.saturating_add(1))),
        ..area
    };
    let room = content
        .width
        .saturating_sub(left_gap)
        .saturating_sub(MIN_TAB_STRIP_WIDTH);
    let (left_session_cells, left_width) =
        fit_side(config, &config.pills.left, pills, left_width, room);
    let left = fits(content.width, left_width, left_gap)
        .then(|| Rect::new(content.x, area.y, left_width, 1));
    if let Some(left) = left {
        let reserved = left.width.saturating_add(left_gap);
        content.x = content.x.saturating_add(reserved);
        content.width = content.width.saturating_sub(reserved);
    }
    TabBarAreas {
        left,
        right,
        left_session_cells,
        right_session_cells,
        content,
    }
}

/// The cells one side's session text may take, and the side's width. When the
/// pills are wider than `room`, the session name shrinks (to one character and `…` at least)
/// instead of the side being dropped, like tmux's session prefix.
fn fit_side(
    config: &ClientShellConfig,
    side: &[super::super::pills::Pill],
    ctx: &PillContext,
    full: u16,
    room: u16,
) -> (u16, u16) {
    if full <= room {
        return (SESSION_MAX_CELLS, full);
    }
    let look = &config.tab_look;
    let text = if ctx.prefix { CONTROL_MODE } else { ctx.session };
    let shown = cell_width(&shorten(text, SESSION_MAX_CELLS));
    let cells = shown.saturating_sub(full.saturating_sub(room)).max(2);
    let width = pills_width(
        side,
        &PillContext::widest(ctx.session, cells, ctx.prefix),
        look.caps.as_ref(),
        &look.separator,
    );
    (cells, width)
}

/// Draws the left pills and the right side; returns the drawn control mode
/// cells.
fn render_tab_bar_sides(
    buffer: &mut Buffer,
    status: &TabBarAreas,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    pills: &PillContext,
    bar_palette: &Palette,
) -> Rect {
    let look = &config.tab_look;
    let palette = &config.palette;
    let caps = look.caps.as_ref();
    let mut prefix = Rect::default();
    if let Some(left) = status.left {
        let left_pills = PillContext {
            session_cells: status.left_session_cells,
            ..*pills
        };
        let drawn = render_pills(
            buffer,
            left.x,
            left.y,
            left.width,
            &config.pills.left,
            &left_pills,
            caps,
            &look.separator,
            palette,
        );
        prefix = drawn.prefix_rect;
    }
    let Some(right) = status.right else {
        return prefix;
    };
    match config.pills.right.as_deref() {
        Some(right_pills) => {
            let right_ctx = PillContext {
                session_cells: status.right_session_cells,
                ..*pills
            };
            // Right-aligned inside the reserved cells, like tmux status-right.
            let width =
                pills_width(right_pills, &right_ctx, caps, &look.separator).min(right.width);
            let drawn = render_pills(
                buffer,
                right.right().saturating_sub(width),
                right.y,
                width,
                right_pills,
                &right_ctx,
                caps,
                &look.separator,
                palette,
            );
            if prefix.is_empty() {
                prefix = drawn.prefix_rect;
            }
        }
        None => render_server_status(buffer, right, snapshot, bar_palette),
    }
    prefix
}

/// The stock `tab_bar_right` segments.
fn render_server_status(
    buffer: &mut Buffer,
    status: Rect,
    snapshot: &ClientShellSnapshot,
    palette: &Palette,
) {
    let separator_width = display_width(&snapshot.tab_bar_right_separator);
    let mut x = status.x;
    for (index, segment) in snapshot.tab_bar_right.iter().enumerate() {
        if index > 0 && separator_width > 0 {
            put_text(
                buffer,
                x,
                status.y,
                separator_width,
                &snapshot.tab_bar_right_separator,
                Style::default().fg(palette.overlay0).bg(palette.panel_bg),
            );
            x = x.saturating_add(separator_width);
        }
        let width = display_width(&segment.text);
        let style = if segment.accent {
            Style::default()
                .fg(palette.accent_foreground())
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.overlay1).bg(palette.panel_bg)
        };
        put_text(buffer, x, status.y, width, &segment.text, style);
        x = x.saturating_add(width);
    }
}

fn tab_drop_indicator_x(
    hits: &ShellHitMap,
    tabs: &[&ClientShellTab],
    insert_index: usize,
) -> Option<u16> {
    let visible = hits
        .tabs
        .iter()
        .filter_map(|(rect, tab_id)| {
            tabs.iter()
                .position(|tab| tab.tab_id == *tab_id)
                .map(|index| (index, *rect))
        })
        .collect::<Vec<_>>();
    let (first_index, first_rect) = *visible.first()?;
    let (last_index, last_rect) = *visible.last()?;
    if insert_index == 0 {
        return Some(if first_index == 0 {
            first_rect.x
        } else {
            hits.tab_scroll_left.right()
        });
    }
    if let Some((_, rect)) = visible.iter().find(|(index, _)| *index == insert_index) {
        return Some(rect.x.saturating_sub(1));
    }
    if insert_index >= tabs.len() {
        return Some(if last_index + 1 >= tabs.len() {
            last_rect.right()
        } else {
            hits.tab_scroll_right.x.saturating_sub(1)
        });
    }
    None
}

fn centered_tab_scroll(focused: usize, widths: &[u16], available: u16, gap: u16) -> usize {
    let mut best = focused;
    let mut best_distance = u16::MAX;
    for start in 0..=focused {
        let before = widths
            .iter()
            .copied()
            .enumerate()
            .skip(start)
            .take(focused.saturating_sub(start))
            .fold(0u16, |width, (_, tab)| {
                width.saturating_add(tab).saturating_add(gap)
            });
        if before >= available {
            continue;
        }
        let focused_width = widths[focused].min(available.saturating_sub(before));
        let center = before.saturating_mul(2).saturating_add(focused_width);
        let distance = center.abs_diff(available);
        if distance <= best_distance {
            best_distance = distance;
            best = start;
        }
    }
    best
}

fn max_tab_scroll(widths: &[u16], available: u16, gap: u16) -> usize {
    let Some((&last, preceding)) = widths.split_last() else {
        return 0;
    };
    let mut start = preceding.len();
    let mut used = u32::from(last);
    // Keep the longest fully visible suffix, not merely a sliver of the last tab.
    // An oversized last tab must still be reachable at the start of the strip.
    for width in preceding.iter().rev() {
        let required = used + u32::from(gap) + u32::from(*width);
        if required > u32::from(available) {
            break;
        }
        used = required;
        start -= 1;
    }
    start
}

#[cfg(test)]
mod tests {
    use super::max_tab_scroll;

    #[test]
    fn trailing_scroll_limit_accounts_for_full_widths_and_separators() {
        for (widths, available, expected) in [
            (&[][..], 0, 0),
            (&[8, 13][..], 0, 1),
            (&[8, 13][..], 1, 1),
            (&[8, 13][..], 12, 1),
            (&[8, 13][..], 21, 1),
            (&[8, 13][..], 22, 0),
            (&[8, 13][..], 30, 0),
            (&[8, u16::MAX][..], u16::MAX, 1),
        ] {
            assert_eq!(
                max_tab_scroll(widths, available, 1),
                expected,
                "widths={widths:?}, available={available}"
            );
        }
    }
}
