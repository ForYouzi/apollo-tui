use super::*;

mod settings_overlay;
mod worktree_overlays;
#[path = "machine_overlay.rs"]
mod machine_overlay;

#[derive(Default)]
pub(crate) struct OverlayRender {
    pub(crate) area: Rect,
    pub(crate) menu_rows: Vec<(Rect, usize)>,
    pub(crate) primary: Rect,
    pub(crate) clear: Rect,
    pub(crate) cancel: Rect,
    pub(crate) navigator_popup: Rect,
    pub(crate) navigator_search: Rect,
    pub(crate) navigator_rows: Vec<(Rect, ClientNavigatorTarget)>,
    pub(crate) navigator_selected_row: Option<usize>,
    pub(crate) navigator_scrollbar: Rect,
    pub(crate) navigator_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) worktree_search: Rect,
    pub(crate) worktree_rows: Vec<(Rect, usize)>,
    pub(crate) machine_box: Vec<(Rect, crate::client::shell::machine_box::BoxHit)>,
    pub(crate) help_popup: Rect,
    pub(crate) help_scrollbar: Rect,
    pub(crate) help_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) help_max_scroll: usize,
    /// How many lines of the list one sees, and how many there are.
    pub(crate) close_list_lines: Option<(usize, usize)>,
    pub(crate) about_max_scroll: Option<u16>,
    pub(crate) settings_popup: Rect,
    pub(crate) settings_tabs: Vec<(Rect, ClientSettingsSection)>,
    pub(crate) settings_choices: Vec<(Rect, usize)>,
    pub(crate) cursor: Option<crate::protocol::CursorState>,
}

fn dim_behind(b: &mut Buffer) {
    for y in b.area.y..b.area.bottom() {
        for x in b.area.x..b.area.right() {
            let c = &mut b[(x, y)];
            c.set_style(c.style().add_modifier(Modifier::DIM));
        }
    }
}

pub(crate) fn render_machine_overlay(
    b: &mut Buffer,
    view: &super::super::machine_box::MachineBox,
    shown: &super::super::machine_box::Shown,
    p: &Palette,
) -> Option<OverlayRender> {
    dim_behind(b);
    machine_overlay::render_machine_box(b, view, shown, p)
}

pub(crate) fn render_start_agent_overlay(
    b: &mut Buffer,
    view: &super::super::start_agent::StartAgent,
    programs: (super::super::start_agent::Programs, &[(String, bool)]),
    p: &Palette,
) -> Option<OverlayRender> {
    dim_behind(b);
    machine_overlay::render_start_agent(b, view, programs, p)
}

pub(crate) fn render_client_overlay(
    b: &mut Buffer,
    o: &ClientShellOverlay,
    s: &ClientShellSnapshot,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    config: &ClientShellConfig,
) -> Option<OverlayRender> {
    let (k, p) = (&config.keybinds, &config.palette);
    if !matches!(
        o,
        ClientShellOverlay::Navigator(_)
            | ClientShellOverlay::ContextMenu(_)
            | ClientShellOverlay::GlobalMenu(_)
    ) {
        dim_behind(b);
    }
    match o {
        ClientShellOverlay::Onboarding => render_onboarding_overlay(b, k, p),
        ClientShellOverlay::Rename(v) => render_rename_overlay(b, v, p),
        ClientShellOverlay::ConfirmClose(v) => match v.space.as_ref().or(v.list.as_ref()) {
            Some(question) => render_space_close(b, question, endpoints, config),
            None => render_confirm_close_overlay(b, v, p),
        },
        ClientShellOverlay::Help(v) => render_help_overlay(b, v, config, p),
        ClientShellOverlay::Inspection(v) if v.about => render_about(b, v, p),
        ClientShellOverlay::Inspection(v) => {
            use ratatui::widgets::{Paragraph, Wrap, Widget};
            let outer = popup(b.area, 100, 24)?;
            let inner = panel(b, outer, p.accent, p.panel_bg)?;
            Paragraph::new(v.lines.join("\n"))
                .style(Style::default().fg(p.text).bg(p.panel_bg))
                .wrap(Wrap { trim: false }).scroll((v.scroll, 0))
                .render(Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(1)), b);
            put_text(b, inner.x, inner.bottom().saturating_sub(1), inner.width,
                "↑/↓ scroll · Esc close · snapshot only", Style::default().fg(p.subtext0));
            Some(OverlayRender { area: outer, ..Default::default() })
        }
        ClientShellOverlay::Navigator(v) => {
            render_navigator_overlay(b, v, endpoints, active_endpoint_id, p)
        }
        ClientShellOverlay::Settings(v) => {
            settings_overlay::render_settings_overlay(b, v, s.integration_updates_available, p)
        }
        ClientShellOverlay::WorktreeCreate(v) => {
            worktree_overlays::render_worktree_create_overlay(b, v, p)
        }
        ClientShellOverlay::WorktreeOpen(v) => {
            worktree_overlays::render_worktree_open_overlay(b, v, p)
        }
        ClientShellOverlay::WorktreeRemove(v) => {
            worktree_overlays::render_worktree_remove_overlay(b, v, p)
        }
        ClientShellOverlay::CommandPalette(_)
        | ClientShellOverlay::ContextMenu(_)
        | ClientShellOverlay::GlobalMenu(_)
        | ClientShellOverlay::Machine(_)
        | ClientShellOverlay::StartAgent(_)
        | ClientShellOverlay::Place(_) => None,
    }
}

fn render_about(b: &mut Buffer, view: &super::inspection::Inspection, p: &Palette) -> Option<OverlayRender> {
    use ratatui::text::Line;
    use ratatui::widgets::{Paragraph, Widget, Wrap};
    let outer = popup(b.area, 52, 24)?;
    let inner = panel(b, outer, p.accent, p.panel_bg)?;
    let heading = Style::default().fg(p.accent).add_modifier(Modifier::BOLD);
    put_text(b, inner.x, inner.y, inner.width, &view.lines[0], heading);
    let body = Rect::new(inner.x, inner.y + 1, inner.width, inner.height.saturating_sub(2));
    let mut lines = Vec::new();
    for line in &view.lines[1..] {
        let style = if matches!(line.as_str(), "System" | "Runtime") {
            heading
        } else if line.contains("mismatch") || line.contains("Incompatible") || line.contains("Warning") {
            Style::default().fg(p.yellow)
        } else {
            Style::default().fg(p.text)
        };
        if line.len() > usize::from(body.width) {
            if let Some((label,value)) = line.split_once("  ") {
                lines.push(Line::styled(label, style));
                lines.push(Line::styled(value.trim_start(), style));
                continue;
            }
        }
        lines.push(Line::styled(line.as_str(), style));
    }
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let max = text.line_count(body.width).saturating_sub(usize::from(body.height)) as u16;
    text.scroll((view.scroll.min(max), 0)).render(body, b);
    let footer = match (view.copy_sent, inner.width, max) {
        (Some(true), 39.., _) => "Copy sent. Review before sharing.  Esc",
        (Some(true), _, _) => "Copy sent  Esc",
        (Some(false), _, _) => "Copy failed Esc",
        (_, 41.., 1..) => "c Copy debug info   ↑↓ Scroll   Esc Close",
        (_, 29.., 1..) => "c Copy debug info  ↑↓  Esc",
        (_, 29.., 0) => "c Copy debug info   Esc Close",
        _ => "c Copy  ↑↓  Esc",
    };
    put_text(b, inner.x, inner.bottom()-1, inner.width, footer, Style::default().fg(p.subtext0));
    Some(OverlayRender { area: outer, about_max_scroll: Some(max), ..Default::default() })
}

pub(crate) fn render_global_menu(
    buffer: &mut Buffer,
    launcher: Rect,
    menu: &ClientGlobalMenuOverlay,
    snapshot: &ClientShellSnapshot,
    palette: &Palette,
) -> Option<OverlayRender> {
    let items = super::super::global_menu::GLOBAL_MENU_ITEMS;
    let screen = buffer.area;
    let width = items
        .iter()
        .map(|(label, action)| {
            display_width(label)
                + u16::from(super::super::global_menu::global_menu_item_has_badge(
                    snapshot, *action,
                )) * 2
        })
        .max()
        .unwrap_or(8)
        .saturating_add(4)
        .min(screen.width.max(1));
    let height = (items.len() as u16)
        .saturating_add(2)
        .min(screen.height.max(1));
    let x = launcher
        .right()
        .saturating_sub(width)
        .min(screen.right().saturating_sub(width));
    let y = launcher.y.saturating_sub(height).max(screen.y);
    let rect = Rect::new(x, y, width, height);
    let inner = panel(buffer, rect, palette.accent, palette.panel_bg)?;
    let mut rows = Vec::new();
    for (index, (label, action)) in items.iter().enumerate() {
        let row_y = inner.y.saturating_add(index as u16);
        if row_y >= inner.bottom() {
            break;
        }
        let row = Rect::new(inner.x, row_y, inner.width, 1);
        let highlighted = index == menu.highlighted;
        let style = if highlighted {
            Style::default()
                .fg(palette.accent_foreground())
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.text).bg(palette.panel_bg)
        };
        buffer.set_style(row, style);
        let has_badge = super::super::global_menu::global_menu_item_has_badge(snapshot, *action);
        if has_badge {
            let badge_style = if highlighted {
                style
            } else {
                Style::default()
                    .fg(palette.accent)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD)
            };
            put_text(buffer, row.x, row.y, row.width.min(2), " ●", badge_style);
            put_text(
                buffer,
                row.x.saturating_add(2),
                row.y,
                row.width.saturating_sub(2),
                &format!(" {label}"),
                style,
            );
        } else {
            put_text(buffer, row.x, row.y, row.width, &format!(" {label}"), style);
        }
        rows.push((row, index));
    }
    Some(OverlayRender {
        area: rect,
        menu_rows: rows,
        ..OverlayRender::default()
    })
}

pub(crate) fn render_context_menu(
    buffer: &mut Buffer,
    menu: &ClientContextMenuOverlay,
    palette: &Palette,
) -> Option<OverlayRender> {
    let items = menu.items();
    let screen = buffer.area;
    let max_item_width = items
        .iter()
        .map(|item| display_width(&item.label))
        .max()
        .unwrap_or(0);
    let width = max_item_width
        .saturating_add(4)
        .max(14)
        .min(screen.width.max(1));
    let height = (items.len() as u16)
        .saturating_add(2)
        .min(screen.height.max(1));
    let x = menu
        .x
        .min(screen.x.saturating_add(screen.width.saturating_sub(width)));
    let y = menu.y.min(
        screen
            .y
            .saturating_add(screen.height.saturating_sub(height)),
    );
    let rect = Rect::new(x, y, width, height);
    let inner = panel(buffer, rect, palette.accent, palette.panel_bg)?;
    let mut rows = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let row_y = inner.y.saturating_add(index as u16);
        if row_y >= inner.bottom() {
            break;
        }
        let row = Rect::new(inner.x, row_y, inner.width, 1);
        let is_heading = item.action == ClientContextMenuAction::Heading;
        let highlighted = index == menu.highlighted && !is_heading;
        let style = if is_heading {
            Style::default()
                .fg(palette.subtext0)
                .bg(palette.panel_bg)
                .add_modifier(Modifier::BOLD)
        } else if highlighted {
            Style::default()
                .fg(palette.accent_foreground())
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.text).bg(palette.panel_bg)
        };
        buffer.set_style(row, style);
        put_text(buffer, row.x, row.y, row.width, &item.label, style);
        if !is_heading {
            rows.push((row, index));
        }
    }
    Some(OverlayRender {
        area: rect,
        menu_rows: rows,
        ..OverlayRender::default()
    })
}

fn panel(
    b: &mut Buffer,
    a: Rect,
    c: ratatui::style::Color,
    bg: ratatui::style::Color,
) -> Option<Rect> {
    if a.width < 2 || a.height < 2 {
        return None;
    }
    let background = Style::default().bg(bg).remove_modifier(Modifier::DIM);
    let border = Style::default().fg(c).bg(bg).remove_modifier(Modifier::DIM);
    for y in a.y..a.bottom() {
        for x in a.x..a.right() {
            b[(x, y)].set_symbol(" ").set_style(background);
        }
    }
    for x in a.x..a.right() {
        b[(x, a.y)]
            .set_symbol(if x == a.x {
                "┌"
            } else if x + 1 == a.right() {
                "┐"
            } else {
                "─"
            })
            .set_style(border);
        let y = a.bottom() - 1;
        b[(x, y)]
            .set_symbol(if x == a.x {
                "└"
            } else if x + 1 == a.right() {
                "┘"
            } else {
                "─"
            })
            .set_style(border);
    }
    for y in a.y + 1..a.bottom() - 1 {
        b[(a.x, y)].set_symbol("│").set_style(border);
        b[(a.right() - 1, y)].set_symbol("│").set_style(border);
    }
    Some(Rect::new(a.x + 1, a.y + 1, a.width - 2, a.height - 2))
}
fn popup(a: Rect, w: u16, h: u16) -> Option<Rect> {
    popup_with_width_cap(a, w, h, 4)
}

fn popup_with_width_cap(a: Rect, w: u16, h: u16, width_cap: u16) -> Option<Rect> {
    let w = w.min(a.width.saturating_sub(width_cap));
    let h = h.min(a.height.saturating_sub(2));
    if w < 4 || h < 4 {
        return None;
    }
    Some(Rect::new(
        a.x + (a.width - w) / 2,
        a.y + (a.height - h) / 2,
        w,
        h,
    ))
}
fn button(b: &mut Buffer, r: Rect, t: &str, s: Style) {
    b.set_style(r, s);
    let w = display_width(t).min(r.width);
    put_text(b, r.x + (r.width - w) / 2, r.y, w, t, s)
}
fn row(i: Rect, ws: &[u16], gap: u16, off: u16) -> Vec<Rect> {
    let total = ws.iter().sum::<u16>() + gap * (ws.len().saturating_sub(1) as u16);
    let mut x = i.x + i.width.saturating_sub(total) / 2;
    ws.iter()
        .map(|w| {
            let r = Rect::new(
                x,
                i.y + off.min(i.height.saturating_sub(1)),
                (*w).min(i.width.saturating_sub(x - i.x)),
                1,
            );
            x += *w + gap;
            r
        })
        .collect()
}

fn render_onboarding_overlay(
    b: &mut Buffer,
    k: &LiveKeybindConfig,
    p: &Palette,
) -> Option<OverlayRender> {
    let prefix = k.primary_prefix_label();
    let hint_width = display_width("  ")
        + display_width(&prefix)
        + display_width(crate::ui::ONBOARDING_PREFIX_SUFFIX)
        + display_width(crate::ui::ONBOARDING_HELP_LABEL)
        + display_width(crate::ui::ONBOARDING_HELP_SUFFIX);
    let outer = popup_with_width_cap(b.area, (hint_width + 5).max(64), 16, 3)?;
    let inner = panel(b, outer, p.accent, p.panel_bg)?;
    if inner.height < 11 {
        return Some(OverlayRender {
            area: outer,
            ..OverlayRender::default()
        });
    }
    let stack = crate::ui::modal_stack_areas(inner, 2, 0, 1, 1);
    let base = Style::default()
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);
    let title = base.fg(p.text).add_modifier(Modifier::BOLD);
    let muted = base.fg(p.overlay0);
    let text = base.fg(p.overlay1);
    let accent = base.fg(p.accent).add_modifier(Modifier::BOLD);

    put_text(
        b,
        stack.header.x,
        stack.header.y,
        stack.header.width,
        crate::ui::ONBOARDING_TITLE,
        title,
    );
    put_text(
        b,
        stack.header.x,
        stack.header.y.saturating_add(1),
        stack.header.width,
        crate::ui::ONBOARDING_SUBTITLE,
        muted,
    );

    let content = stack.content;
    for (offset, line) in crate::ui::ONBOARDING_DESCRIPTION.iter().enumerate() {
        put_text(
            b,
            content.x,
            content.y.saturating_add(offset as u16),
            content.width,
            line,
            text,
        );
    }

    let key_y = content.y.saturating_add(4);
    let mut key_x = content.x;
    for (value, style) in [
        ("  ", base),
        (prefix.as_str(), accent),
        (crate::ui::ONBOARDING_PREFIX_SUFFIX, text),
        (crate::ui::ONBOARDING_HELP_LABEL, accent),
        (crate::ui::ONBOARDING_HELP_SUFFIX, text),
    ] {
        let width = display_width(value);
        put_text(
            b,
            key_x,
            key_y,
            content.right().saturating_sub(key_x),
            value,
            style,
        );
        key_x = key_x.saturating_add(width);
    }
    put_text(
        b,
        content.x,
        content.y.saturating_add(5),
        content.width,
        crate::ui::ONBOARDING_NEXT,
        text,
    );

    let primary = crate::ui::onboarding_welcome_continue_rect(stack.actions.unwrap_or_default());
    button(
        b,
        primary,
        " ↵ continue ",
        Style::default()
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM),
    );
    Some(OverlayRender {
        area: outer,
        primary,
        ..OverlayRender::default()
    })
}

pub(in crate::client::shell) fn render_rename_overlay(
    b: &mut Buffer,
    v: &ClientRenameOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let q = popup(b.area, 56, 7)?;
    let i = panel(b, q, p.accent, p.panel_bg)?;
    put_text(
        b,
        i.x,
        i.y,
        i.width,
        v.title,
        Style::default()
            .fg(p.text)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    if let ClientRenameTarget::Agent(e) = &v.target {
        let msg = e.error.as_deref().unwrap_or(if e.saving() {
            "Saving…"
        } else {
            "Empty name clears the label"
        });
        put_text(
            b,
            i.x,
            i.y + 1,
            i.width,
            msg,
            Style::default()
                .fg(if e.error.is_some() { p.red } else { p.text })
                .bg(p.panel_bg),
        );
    }
    let input = Rect::new(i.x, i.y + 2, i.width, 1);
    b.set_style(input, Style::default().fg(p.text).bg(p.surface0));
    let cursor = text_editor::render(
        b,
        Rect::new(input.x + 1, input.y, input.width.saturating_sub(1), 1),
        &v.input,
        Style::default().fg(p.text).bg(p.surface0),
    );
    let rs = row(i, &[8, 10, 12], 2, 3);
    let [save, clear, cancel] = rs.as_slice() else {
        return None;
    };
    button(
        b,
        *save,
        " ↵ save ",
        Style::default()
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD),
    );
    let n = Style::default()
        .fg(p.text)
        .bg(p.surface0)
        .add_modifier(Modifier::BOLD);
    button(b, *clear, " ^c clear ", n);
    button(b, *cancel, " esc cancel ", n);
    Some(OverlayRender {
        area: q,
        primary: *save,
        clear: *clear,
        cancel: *cancel,
        navigator_popup: Rect::default(),
        navigator_search: Rect::default(),
        navigator_rows: Vec::new(),
        worktree_search: Rect::default(),
        worktree_rows: Vec::new(),
        cursor,
        ..OverlayRender::default()
    })
}

fn render_navigator_overlay(
    b: &mut Buffer,
    n: &ClientNavigatorOverlay,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    p: &Palette,
) -> Option<OverlayRender> {
    let a = b.area;
    let width = a.width.saturating_sub(4).min(116);
    let height = a.height.saturating_sub(2).min(42);
    if width < 4 || height < 9 {
        return None;
    }
    let q = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    )
    .intersection(a);
    let i = panel(b, q, p.accent, p.panel_bg)?;
    put_text(
        b,
        q.x + 2,
        q.y,
        q.width.saturating_sub(4),
        " Go to ",
        Style::default().fg(p.accent).bg(p.panel_bg),
    );
    let rows = super::aggregate_navigation::navigator_rows(endpoints, active_endpoint_id, n);
    let search = if n.search_focused {
        " / ".to_owned()
    } else if let Some(f) = n.filter {
        format!(
            " / {}",
            match f {
                ClientNavigatorFilter::Blocked => "blocked",
                ClientNavigatorFilter::Working => "working",
                ClientNavigatorFilter::Idle => "idle",
                ClientNavigatorFilter::Done => "done",
            }
        )
    } else if n.query.is_empty() {
        " / search agents and terminals".to_owned()
    } else {
        format!(" / {}", n.query)
    };
    let terminal_count = rows
        .iter()
        .filter(|row| matches!(row.target, ClientNavigatorTarget::Pane { .. }))
        .count();
    let count = format!(
        "{terminal_count} {}",
        if terminal_count == 1 {
            "terminal"
        } else {
            "terminals"
        }
    );
    put_text(
        b,
        i.x,
        i.y,
        i.width.saturating_sub(display_width(&count) + 1),
        &search,
        Style::default()
            .fg(if n.search_focused { p.text } else { p.overlay0 })
            .bg(p.panel_bg),
    );
    let cursor = if n.search_focused {
        text_editor::render(
            b,
            Rect::new(
                i.x + 3,
                i.y,
                i.width.saturating_sub(4 + display_width(&count)),
                1,
            ),
            &n.query,
            Style::default().fg(p.text).bg(p.panel_bg),
        )
    } else {
        None
    };
    put_right_text(
        b,
        i,
        i.y,
        &count,
        Style::default().fg(p.overlay0).bg(p.panel_bg),
    );
    put_text(
        b,
        i.x,
        i.y + 1,
        i.width,
        &"─".repeat(i.width as usize),
        Style::default().fg(p.surface1).bg(p.panel_bg),
    );
    let body = Rect::new(i.x, i.y + 2, i.width, i.height.saturating_sub(5));
    let selected_row = super::aggregate_navigation::navigator_selected_index(&rows, n);
    let selected = selected_row.unwrap_or(0);
    let max = rows.len().saturating_sub(body.height as usize);
    let scroll = n
        .scroll
        .max(selected.saturating_sub(body.height.saturating_sub(1) as usize))
        .min(selected)
        .min(max);
    let metrics = crate::pane::ScrollMetrics {
        offset_from_bottom: max.saturating_sub(scroll),
        max_offset_from_bottom: max,
        viewport_rows: usize::from(body.height),
    };
    let scrollbar =
        (max > 0 && body.width > 1).then_some(Rect::new(body.right() - 1, body.y, 1, body.height));
    let row_width = body.width.saturating_sub(u16::from(scrollbar.is_some()));
    let mut row_hits = Vec::new();
    if rows.is_empty() {
        put_text(
            b,
            body.x,
            body.y,
            body.width,
            " No matching agents or terminals",
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    for (ix, r) in rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(body.height as usize)
    {
        let rect = Rect::new(body.x, body.y + (ix - scroll) as u16, row_width, 1);
        row_hits.push((rect, r.target.clone()));
        let st = if r.stale {
            Style::default()
                .fg(p.overlay0)
                .bg(if ix == selected {
                    p.surface0
                } else {
                    p.panel_bg
                })
                .add_modifier(Modifier::DIM)
        } else if ix == selected {
            Style::default()
                .fg(p.accent_foreground())
                .bg(p.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(
                    if matches!(r.target, ClientNavigatorTarget::Machine { .. }) {
                        p.subtext0
                    } else {
                        p.text
                    },
                )
                .bg(p.panel_bg)
        };
        let is_pane = matches!(r.target, ClientNavigatorTarget::Pane { .. });
        let connector = if !is_pane {
            ""
        } else if rows
            .get(ix + 1)
            .is_some_and(|next| matches!(next.target, ClientNavigatorTarget::Pane { .. }))
        {
            "├─ "
        } else {
            "└─ "
        };
        let padding = u16::from(r.depth.saturating_sub(u8::from(is_pane))) * 2 + 1;
        let connector_x = rect.x + padding;
        let indent = format!("{:width$}{connector}", "", width = usize::from(padding));
        let current = if r.current { "◆ " } else { "" };
        let status = r.status.map(status_dot).unwrap_or_default();
        let status_separator = if status.is_empty() { "" } else { " " };
        let sign = match usize::from(r.below) {
            0 => String::new(),
            below => format!("{:>width$} ", super::families::SIGN, width = below * 2 - 1),
        };
        let label = format!("{indent}{current}{sign}{status}{status_separator}{}", r.label);
        let st = if r.status.is_none() {
            st.add_modifier(Modifier::BOLD)
        } else {
            st
        };
        b.set_style(rect, st);
        let columns = if r.status.is_some() {
            if rect.width >= 64 {
                24
            } else if rect.width >= 36 {
                12
            } else {
                0
            }
        } else {
            0
        };
        put_text(
            b,
            rect.x,
            rect.y,
            rect.width.saturating_sub(columns),
            &label,
            st,
        );
        if is_pane {
            put_text(
                b,
                connector_x,
                rect.y,
                rect.right().saturating_sub(connector_x).min(2),
                connector,
                if r.stale || ix == selected {
                    st
                } else {
                    st.fg(p.overlay0)
                },
            );
        }
        if let Some(status) = r.status {
            let prefix = format!("{indent}{current}{sign}");
            if !sign.is_empty() && !r.stale && ix != selected {
                let x = rect.x + display_width(&indent) + display_width(current);
                put_text(b, x, rect.y, display_width(&sign), &sign, st.fg(p.overlay0));
            }
            let status_style = if r.stale || ix == selected {
                st
            } else {
                Style::default().fg(status_color(status, p)).bg(p.panel_bg)
            };
            put_text(
                b,
                rect.x.saturating_add(display_width(&prefix)),
                rect.y,
                display_width(status_dot(status)),
                status_dot(status),
                status_style,
            );
            let meta_style = if r.stale || ix == selected {
                st
            } else {
                st.fg(p.overlay0)
            };
            if columns > 0 {
                put_text(
                    b,
                    rect.right() - columns + 1,
                    rect.y,
                    11,
                    r.agent.as_deref().unwrap_or("terminal"),
                    meta_style,
                );
            }
            if columns == 24 {
                put_text(
                    b,
                    rect.right() - 11,
                    rect.y,
                    11,
                    if r.agent.is_some() {
                        status_text(status)
                    } else {
                        "shell"
                    },
                    meta_style,
                );
            }
        }
        let machine_status = match &r.target {
            ClientNavigatorTarget::Machine { endpoint_id } if !endpoint_id.is_local() => endpoints
                .iter()
                .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
                .map(|endpoint| endpoint.status),
            _ => None,
        };
        if let Some(status) = machine_status {
            let (glyph, state, color) = endpoint_status_presentation(status, p);
            let signal = if status == ClientEndpointStatus::Online {
                glyph.to_owned()
            } else {
                format!("{glyph} {state}")
            };
            let signal_style = if ix == selected {
                st
            } else {
                Style::default()
                    .fg(color)
                    .bg(p.panel_bg)
                    .add_modifier(if r.stale {
                        Modifier::DIM
                    } else {
                        Modifier::empty()
                    })
            };
            put_right_text(b, rect, rect.y, &signal, signal_style);
        } else if r.status.is_none() && !r.meta.is_empty() {
            let label_width = display_width(&label).min(rect.width);
            let meta = Rect::new(
                rect.x.saturating_add(label_width).saturating_add(1),
                rect.y,
                rect.width.saturating_sub(label_width.saturating_add(1)),
                1,
            );
            put_right_text(b, meta, rect.y, &r.meta, st)
        }
    }
    if let Some(track) = scrollbar {
        crate::ui::render_scrollbar_buffer(b, metrics, track, p.overlay0, p.overlay1, "▐");
    }
    if let Some(r) = rows.get(selected) {
        put_text(
            b,
            i.x,
            i.bottom() - 3,
            i.width,
            &format!(" {}", r.detail),
            Style::default().fg(p.subtext0).bg(p.panel_bg),
        );
        put_text(
            b,
            i.x,
            i.bottom() - 2,
            i.width,
            &format!(" {}", r.meta),
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    put_text(
        b,
        i.x,
        i.bottom() - 1,
        i.width,
        if n.search_focused {
            " search type · move ↑↓/ctrl+n/p · open enter · back esc"
        } else {
            " ↑↓/j/k rows · ←→ workspace · / search · a/b/w/i/d filter · enter open · esc close"
        },
        Style::default().fg(p.overlay0).bg(p.panel_bg),
    );
    Some(OverlayRender {
        area: q,
        primary: Rect::default(),
        clear: Rect::default(),
        cancel: Rect::default(),
        navigator_popup: q,
        navigator_search: Rect::new(i.x, i.y, i.width, 1),
        navigator_selected_row: selected_row
            .and_then(|i| i.checked_sub(scroll))
            .filter(|i| *i < row_hits.len()),
        navigator_rows: row_hits,
        navigator_scrollbar: scrollbar.unwrap_or_default(),
        navigator_scroll_metrics: Some(metrics),
        worktree_search: Rect::default(),
        worktree_rows: Vec::new(),
        cursor,
        ..OverlayRender::default()
    })
}

/// Splits `text` into rows of at most `width` characters, breaking at spaces
/// where it can and inside a word only when the word alone is too long.
pub(crate) fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut row = String::new();
    for word in text.split(' ').filter(|word| !word.is_empty()) {
        let mut word: Vec<char> = word.chars().collect();
        let row_len = row.chars().count();
        if row_len > 0 && row_len + 1 + word.len() <= width {
            row.push(' ');
            row.extend(&word);
            continue;
        }
        if row_len > 0 {
            rows.push(std::mem::take(&mut row));
        }
        while word.len() > width {
            rows.push(word.drain(..width).collect());
        }
        row = word.into_iter().collect();
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows
}

/// Help rows for a `width`-column body. A label that does not fit continues
/// under the label column, not under the key.
pub(in crate::client::shell) fn help_lines(
    config: &ClientShellConfig,
    query: &str,
    palette: &Palette,
    width: usize,
) -> Vec<(usize, ratatui::text::Line<'static>)> {
    use ratatui::text::{Line, Span};

    let groups = crate::input::filter_keybind_help_groups(config.command_help(), query)
        .into_iter()
        .map(|(group, entries)| {
            let entries = entries
                .into_iter()
                .map(|(keys, label)| (crate::input::shown_keys(&keys), label))
                .collect::<Vec<_>>();
            (group, entries)
        })
        .collect::<Vec<_>>();
    let key_width = groups
        .iter()
        .flat_map(|(_, entries)| entries.iter().map(|(key, _)| key.chars().count()))
        .max()
        .unwrap_or(8);
    if groups.is_empty() {
        let message = " no matching keybinds";
        return vec![(
            message.chars().count(),
            Line::from(Span::styled(
                message,
                Style::default().fg(palette.overlay1).bg(palette.panel_bg),
            )),
        )];
    }

    let mut lines = Vec::new();
    for (group, entries) in groups {
        lines.push((
            group.len() + 1,
            Line::from(Span::styled(
                format!(" {}", group.to_lowercase()),
                Style::default()
                    .fg(palette.accent)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD),
            )),
        ));
        for (key, label) in entries {
            let padded_key = format!(" {key:<key_width$} ");
            let indent = padded_key.chars().count();
            let label_style = Style::default().fg(palette.text).bg(palette.panel_bg);
            // Too narrow for a label column: let the paragraph wrap the row.
            let rows = if width >= indent + 8 {
                wrap_words(&label, width - indent)
            } else {
                vec![label.into_owned()]
            };
            for (index, row) in rows.into_iter().enumerate() {
                let lead = if index == 0 {
                    Span::styled(
                        padded_key.clone(),
                        Style::default()
                            .fg(palette.mauve)
                            .bg(palette.panel_bg)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    Span::styled(" ".repeat(indent), label_style)
                };
                lines.push((
                    indent + row.chars().count(),
                    Line::from(vec![lead, Span::styled(row, label_style)]),
                ));
            }
        }
        lines.push((0, Line::raw("")));
    }
    lines
}

fn render_help_overlay(
    b: &mut Buffer,
    h: &ClientHelpOverlay,
    k: &ClientShellConfig,
    p: &Palette,
) -> Option<OverlayRender> {
    use ratatui::widgets::{Paragraph, Widget, Wrap};

    let q = popup(b.area, 76, 22)?;
    let i = panel(b, q, p.accent, p.panel_bg)?;
    if i.width < 20 || i.height < 6 {
        return None;
    }
    put_text(
        b,
        i.x,
        i.y,
        i.width,
        "keybinds",
        Style::default()
            .fg(p.text)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    let close = Rect::new(i.right() - 13, i.y, 13, 1);
    button(
        b,
        close,
        if h.search_focused {
            " esc back "
        } else {
            " esc close "
        },
        Style::default()
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD),
    );
    let sy = i.y + 1;
    put_text(
        b,
        i.x,
        sy,
        i.width,
        &if h.search_focused {
            " / ".to_owned()
        } else {
            " / press / to filter by command or shortcut".to_owned()
        },
        Style::default()
            .fg(if h.search_focused { p.text } else { p.overlay0 })
            .bg(p.panel_bg),
    );
    let cursor = if h.search_focused {
        text_editor::render(
            b,
            Rect::new(i.x + 3, sy, i.width.saturating_sub(3), 1),
            &h.query,
            Style::default().fg(p.text).bg(p.panel_bg),
        )
    } else {
        None
    };

    let body = Rect::new(i.x, i.y + 3, i.width, i.height.saturating_sub(5));
    let viewport_rows = usize::from(body.height.max(1));
    let wrapped_rows = |width: u16| {
        let lines = help_lines(k, &h.query, p, usize::from(width));
        let width = usize::from(width.max(1));
        let rows = lines
            .iter()
            .map(|(line_width, _)| line_width.max(&1).div_ceil(width))
            .sum::<usize>();
        (rows, lines)
    };
    let needs_scrollbar = wrapped_rows(body.width).0 > viewport_rows;
    let text_area = if needs_scrollbar {
        Rect::new(body.x, body.y, body.width.saturating_sub(1), body.height)
    } else {
        body
    };
    let (total_rows, lines) = wrapped_rows(text_area.width);
    let max_scroll = total_rows.saturating_sub(viewport_rows);
    let scroll = h.scroll.min(max_scroll);
    let metrics = crate::pane::ScrollMetrics {
        offset_from_bottom: max_scroll.saturating_sub(scroll),
        max_offset_from_bottom: max_scroll,
        viewport_rows,
    };
    let scrollbar = needs_scrollbar.then_some(Rect::new(
        body.right().saturating_sub(1),
        body.y,
        1,
        body.height,
    ));
    Widget::render(
        Paragraph::new(lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>())
            .wrap(Wrap { trim: false })
            .scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0)),
        text_area,
        b,
    );
    if let Some(track) = scrollbar {
        if let Some(thumb) = crate::ui::scrollbar_thumb(metrics, track) {
            for y in track.y..track.bottom() {
                b[(track.x, y)]
                    .set_symbol("▐")
                    .set_style(Style::default().fg(p.overlay0).bg(p.panel_bg));
            }
            for y in thumb.top..thumb.top.saturating_add(thumb.len) {
                b[(track.x, y)]
                    .set_symbol("▐")
                    .set_style(Style::default().fg(p.overlay1).bg(p.panel_bg));
            }
        }
    }

    put_text(
        b,
        i.x,
        i.bottom() - 1,
        i.width,
        if h.search_focused {
            " edit ←→/home/end · kill ^u/^k · yank ^y · scroll ↑↓ · back esc"
        } else {
            " search / · scroll j/k/↑↓/pgup/pgdn · close esc/enter"
        },
        Style::default().fg(p.overlay0).bg(p.panel_bg),
    );
    Some(OverlayRender {
        area: q,
        cancel: close,
        help_popup: q,
        help_scrollbar: scrollbar.unwrap_or_default(),
        help_scroll_metrics: Some(metrics),
        help_max_scroll: max_scroll,
        cursor,
        ..OverlayRender::default()
    })
}
/// Names each program that a close is about, with its machine at the right.
fn render_space_close(
    b: &mut Buffer,
    question: &super::super::space_close::CloseQuestion,
    endpoints: &[ClientShellEndpoint],
    config: &ClientShellConfig,
) -> Option<OverlayRender> {
    use super::super::space_close::Ends;
    use crate::api::schema::AgentStatus;
    use super::super::tree_render::{notebook::cli_icon, signal_color, TreeHighlights};
    enum Line<'a> {
        Gap,
        Title(String, bool),
        Program(&'a Ends),
        Note(String),
    }
    let p = &config.palette;
    let plan = &question.plan;
    let mut sections = vec![("Ends now".to_owned(), true, &plan.now)];
    let later = plan.later.iter();
    sections.extend(later.map(|(machine, programs)| (format!("Ends when {machine} is back"), false, programs)));
    sections.push(("Runs on".to_owned(), false, &plan.stays));
    let mut lines = Vec::new();
    for (title, is_now, programs) in sections.into_iter().filter(|(.., programs)| !programs.is_empty()) {
        lines.push(Line::Gap);
        lines.push(Line::Title(title, is_now));
        lines.extend(programs.iter().map(Line::Program));
    }
    if let Some(note) = &question.note {
        lines.push(Line::Gap);
        lines.push(Line::Note(note.clone()));
    }
    let again = "Something changed there. Look again.";
    let head = if question.again { 2 } else { 1 };
    // The frame, the title, a gap, and the buttons.
    let height = u16::try_from(lines.len() + head + 4).unwrap_or(u16::MAX);
    let area = popup(b.area, 72, height)?;
    let inner = panel(b, area, p.red, p.panel_bg)?;
    let base = Style::default().fg(p.text).bg(p.panel_bg);
    let red = base.fg(signal_color(p.red, p.panel_bg)).add_modifier(Modifier::BOLD);
    let (x, right) = (inner.x + 1, inner.right().saturating_sub(1));
    let end = put_cells(b, x, inner.y, right, &question.title, red);
    put_cells(b, end, inner.y, right, &format!("  {}", question.about), base);
    if question.again {
        put_cells(b, x, inner.y + 1, right, again, base.fg(signal_color(p.yellow, p.panel_bg)));
    }
    let y = inner.y + head as u16;
    let bottom = inner.bottom().saturating_sub(2);
    let room = usize::from(bottom.saturating_sub(y));
    if lines.len() > room {
        // In a low window the blank lines go first, then it scrolls.
        lines.retain(|line| !matches!(line, Line::Gap));
    }
    let all = lines.len().max(1);
    let (mut max, mut shown_lines) = (0, all);
    if lines.len() > room {
        let shown = room.saturating_sub(1).max(1);
        max = lines.len() - shown;
        shown_lines = shown;
        let first = question.scroll.min(max);
        lines.drain(..first);
        let more = lines.iter().skip(shown).filter(|line| matches!(line, Line::Program(_))).count();
        lines.truncate(shown);
        lines.push(Line::Note(match more {
            0 => "↑ ↓ scrolls".to_owned(),
            more => format!("↓ {more} more. Read them all before you say yes."),
        }));
    }
    let is_read = question.is_read() || max == 0 || (question.scroll >= max && question.is_next_read(shown_lines, all));
    let mut looks = TreeHighlights::default();
    looks.refresh(p);
    let quiet = base.fg(p.subtext0);
    for (y, line) in (y..).zip(lines) {
        match line {
            Line::Gap => {}
            Line::Title(text, is_now) => {
                let ink = if is_now { p.text } else { signal_color(p.yellow, p.panel_bg) };
                put_cells(b, x, y, right, &text, base.fg(ink).add_modifier(Modifier::BOLD));
            }
            Line::Note(text) => {
                put_cells(b, x, y, right, &text, quiet);
            }
            Line::Program(program) => {
                let endpoint = program.machine.as_ref().and_then(|machine| {
                    endpoints.iter().find(|endpoint| endpoint.endpoint_id == *machine)
                });
                let free = (right - x) / 3;
                let end = endpoint.map_or(right, |endpoint| {
                    let mark = looks.machine_mark(endpoint, &config.sidebar_icons);
                    mark.draw(b, (right, y), free, p.panel_bg, config).saturating_sub(1)
                });
                let (icon, color) = match program.cli {
                    Some(cli) => cli_icon(Some(cli), &config.tab_look),
                    None => (config.sidebar_icons.terminal.clone(), None),
                };
                let ink = color.map_or(quiet, |color| base.fg(signal_color(color, p.panel_bg)));
                put_cells(b, x + 1, y, end, &icon, ink);
                let middle = (x + 4 + free).min(end);
                let name = crate::ui::truncate_end(&program.name, usize::from(free.saturating_sub(1)));
                put_cells(b, x + 4, y, middle, &name, base.add_modifier(Modifier::BOLD));
                let says = crate::ui::truncate_end(&program.says, usize::from(end - middle));
                let ink = match program.status {
                    AgentStatus::Blocked => base.fg(signal_color(p.red, p.panel_bg)),
                    AgentStatus::Working => base.fg(signal_color(p.yellow, p.panel_bg)),
                    _ => quiet,
                };
                put_cells(b, middle, y, end, &says, ink);
            }
        }
    }
    let ok = if is_read { format!(" ↵ {} ", question.button) } else { " ↓ more ".to_owned() };
    let widths = [display_width(&ok), 12];
    let buttons = row(inner, &widths, 2, inner.height.saturating_sub(1));
    let [yes, cancel] = buttons.as_slice() else {
        return None;
    };
    let bold = |fg, bg| Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD);
    button(b, *yes, &ok, bold(p.fill_foreground(), p.red));
    button(b, *cancel, " esc cancel ", bold(p.text, p.surface0));
    let close_list_lines = Some((shown_lines, all));
    Some(OverlayRender { area, primary: *yes, cancel: *cancel, close_list_lines, ..OverlayRender::default() })
}

fn render_confirm_close_overlay(
    b: &mut Buffer,
    c: &ClientConfirmCloseOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let ends_too: Vec<&str> = c.ends_too.iter().flat_map(|lines| lines.lines()).collect();
    let more = ends_too.len() as u16;
    let q = popup(b.area, 64, 6 + more)?;
    let i = panel(b, q, p.red, p.panel_bg)?;
    put_text(
        b,
        i.x,
        i.y,
        i.width,
        &format!(" {}", c.title),
        Style::default()
            .fg(p.red)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    put_text(
        b,
        i.x,
        i.y + 1,
        i.width,
        &format!(" {}", c.detail),
        Style::default().fg(p.text).bg(p.panel_bg),
    );
    for (y, line) in (i.y + 2..).zip(ends_too) {
        let style = Style::default().fg(p.text).bg(p.panel_bg);
        put_text(b, i.x, y, i.width, &format!(" {line}"), style);
    }
    let rs = row(i, &[13, 12], 2, 3 + more);
    let [ok, cancel] = rs.as_slice() else {
        return None;
    };
    button(
        b,
        *ok,
        " ↵ confirm ",
        Style::default()
            .fg(p.fill_foreground())
            .bg(p.red)
            .add_modifier(Modifier::BOLD),
    );
    button(
        b,
        *cancel,
        " esc cancel ",
        Style::default()
            .fg(p.text)
            .bg(p.surface0)
            .add_modifier(Modifier::BOLD),
    );
    Some(OverlayRender {
        area: q,
        primary: *ok,
        clear: Rect::default(),
        cancel: *cancel,
        navigator_popup: Rect::default(),
        navigator_search: Rect::default(),
        navigator_rows: Vec::new(),
        worktree_search: Rect::default(),
        worktree_rows: Vec::new(),
        cursor: None,
        ..OverlayRender::default()
    })
}

pub(crate) fn render_command_palette(
    b: &mut Buffer,
    palette: &CommandPalette,
    rows: Vec<PaletteRow>,
    hits: &mut ShellHitMap,
    p: &Palette,
) -> OverlayRender {
    let mut rendered = OverlayRender::default();
    let Some(area) = popup(b.area, 76, 20) else {
        return rendered;
    };
    let Some(inner) = panel(b, area, p.accent, p.panel_bg) else {
        return rendered;
    };
    rendered.area = area;
    hits.palette_popup = area;
    let base = Style::default().fg(p.text).bg(p.panel_bg);
    put_text(
        b,
        inner.x,
        inner.y,
        inner.width,
        match palette.goal {
            None => "Command palette",
            Some(command_palette::Goal::Move(super::super::tab_place::Moved::Tab(_))) => "Move this tab into",
            Some(command_palette::Goal::Move(super::super::tab_place::Moved::Pane(_))) => "Move this pane into",
            Some(command_palette::Goal::Join(_)) => "Join this workspace with",
        },
        base.add_modifier(Modifier::BOLD),
    );
    rendered.cursor = text_editor::render(
        b,
        Rect::new(inner.x, inner.y + 1, inner.width, 1),
        &palette.query,
        base,
    );
    let height = inner.height.saturating_sub(3);
    let row_height = |row: &PaletteRow| -> u16 {
        let chips: usize = row
            .key_chips()
            .iter()
            .map(|chip| usize::from(display_width(chip)) + 1)
            .sum();
        let width = usize::from(display_width(&row.label))
            + usize::from(display_width(row.group))
            + 4
            + usize::from(display_width(row.disabled.unwrap_or_default()))
            + chips
            + if row.recent.is_some() {
                usize::from(display_width("Recent · "))
            } else {
                0
            };
        1 + u16::from(height >= 2 && width > usize::from(inner.width))
    };
    let selected = match &palette.anchor {
        Some(anchor) => rows.iter().position(|r| r.same_selection(anchor)),
        None => (!rows.is_empty()).then_some(palette.selected.min(rows.len().saturating_sub(1))),
    };
    if rows.is_empty() && height > 0 {
        put_text(
            b,
            inner.x,
            inner.y + 2,
            inner.width,
            "No matching commands",
            base,
        );
    }
    let mut start = selected.unwrap_or(0);
    if let Some(row) = rows.get(start) {
        let mut available = height.saturating_sub(row_height(row));
        while start > 0 {
            let needed = row_height(&rows[start - 1]);
            if needed > available {
                break;
            }
            available -= needed;
            start -= 1;
        }
    }
    let mut y = inner.y.saturating_add(2);
    for (n, row) in rows.into_iter().skip(start).enumerate() {
        let row_height = row_height(&row);
        if u32::from(y) + u32::from(row_height) > u32::from(inner.bottom().saturating_sub(1)) {
            break;
        }
        let rect = Rect::new(inner.x, y, inner.width, row_height);
        y = rect.bottom();
        let style = if Some(n + start) == selected {
            base.fg(p.accent_foreground()).bg(p.accent)
        } else {
            base
        };
        let style = if row.disabled.is_some() {
            style.add_modifier(Modifier::DIM)
        } else {
            style
        };
        b.set_style(rect, style);
        let mut x = rect.x;
        if row.recent.is_some() {
            x = put_segment(b, x, rect.y, rect.right(), "Recent · ", style);
        }
        let group = format!("  {}  ", row.group);
        if row_height == 2 {
            let group_width = display_width(&group).min(rect.right().saturating_sub(x) / 2);
            let group_x = rect.right() - group_width;
            let label = crate::ui::truncate_end(&row.label, usize::from(group_x.saturating_sub(x)));
            put_text(b, x, rect.y, group_x.saturating_sub(x), &label, style);
            put_text(b, group_x, rect.y, group_width, &group, style);
            x = rect.x;
        } else {
            x = put_segment(b, x, rect.y, rect.right(), &row.label, style);
            x = put_segment(b, x, rect.y, rect.right(), &group, style);
        }
        let detail_y = rect.bottom() - 1;
        if row_height == 2 {
            if let Some(reason) = row.disabled {
                x = put_segment(b, x, detail_y, rect.right(), reason, style).saturating_add(1);
            }
        }
        for chip in row.key_chips() {
            // A chip that does not fit ends in `…` inside the frame.
            let room = usize::from(rect.right().saturating_sub(x));
            let chip = crate::ui::truncate_end(&chip, room);
            x = put_segment(
                b,
                x,
                detail_y,
                rect.right(),
                &chip,
                style.add_modifier(Modifier::BOLD),
            );
            x = x.saturating_add(1);
        }
        if let Some(reason) = row.disabled.filter(|_| row_height == 1) {
            put_segment(
                b,
                x,
                rect.y,
                rect.right(),
                reason,
                style.add_modifier(Modifier::DIM),
            );
        }
        if Some(n + start) == selected {
            hits.palette_selected = Some(hits.palette_rows.len());
        }
        hits.palette_rows.push((rect, row));
    }
    if inner.height >= 3 {
        let label = if palette.query.is_empty() {
            "Esc close"
        } else {
            "Esc clear"
        };
        let width = display_width(label).min(inner.width);
        let control = Rect::new(inner.right() - width, inner.bottom() - 1, width, 1);
        if palette.query.is_empty() {
            hits.overlay_cancel = control;
        } else {
            hits.overlay_clear = control;
        }
        let message = palette
            .notice
            .unwrap_or(if selected.is_none() && palette.anchor.is_some() {
                "Target changed; use arrows or search again"
            } else {
                match palette.goal {
                    Some(command_palette::Goal::Move(_)) => "Enter show the place",
                    Some(command_palette::Goal::Join(_)) => "Enter join, programs run on",
                    None => "Enter run",
                }
            });
        let available = control.x.saturating_sub(inner.x).saturating_sub(1);
        put_text(
            b,
            inner.x,
            control.y,
            available,
            &crate::ui::truncate_end(message, usize::from(available)),
            base,
        );
        button(
            b,
            control,
            label,
            base.bg(p.surface0).add_modifier(Modifier::BOLD),
        );
    }
    rendered
}
