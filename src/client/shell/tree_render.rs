//! Draw only the viewport of the cached projection. Every painted row has one hit identity.
use super::*;
use ratatui::style::Color;
use render::{display_width, put_cells, put_right_text, put_text};
use std::time::Instant;
use tree::RowKind;

#[derive(Clone, Copy, Default)]
struct TreeHighlight {
    row: Style,
    online_badge_bg: Color,
    reconnect_badge_bg: Color,
    attention_badge_bg: Color,
    disabled_label_fg: Color,
}

#[derive(Default)]
pub(super) struct TreeHighlights {
    inputs: Option<[Color; 11]>,
    selected: TreeHighlight,
    hovered: TreeHighlight,
    focused: TreeHighlight,
}

fn contrast(fg: Color, bg: Color) -> Option<f64> {
    let (Color::Rgb(r, g, b), Color::Rgb(br, bg, bb)) = (fg, bg) else {
        return None;
    };
    use crate::terminal_theme::RgbColor;
    Some(RgbColor { r, g, b }.contrast_ratio(RgbColor {
        r: br,
        g: bg,
        b: bb,
    }))
}

fn readable(preferred: Color, against: Color, floor: f64) -> Color {
    if contrast(preferred, against).is_none_or(|ratio| ratio >= floor) {
        return preferred;
    }
    let black = Color::Rgb(0, 0, 0);
    if contrast(black, against).is_some_and(|ratio| ratio >= floor) {
        black
    } else {
        Color::Rgb(255, 255, 255)
    }
}

impl TreeHighlights {
    pub(super) fn refresh(&mut self, p: &Palette) {
        let selection = sidebar::workspace_selection_background(p);
        let inputs = [
            p.text,
            selection,
            p.active_row_bg,
            p.sidebar_bg,
            p.surface1,
            p.surface0,
            p.green,
            p.yellow,
            p.red,
            p.overlay0,
            p.subtext0,
        ];
        if self.inputs == Some(inputs) {
            return;
        }
        self.inputs = Some(inputs);
        let surfaces = [p.surface1, p.surface0];
        let distinct = |bg: &Color| ![selection, p.active_row_bg, p.sidebar_bg].contains(bg);
        let hover = surfaces
            .into_iter()
            .filter(distinct)
            .find(|&bg| contrast(p.text, bg).is_none_or(|ratio| ratio >= 4.5))
            .or_else(|| surfaces.into_iter().find(distinct))
            .unwrap_or(p.surface1);
        let style = |bg| TreeHighlight {
            row: Style::default().fg(readable(p.text, bg, 4.5)).bg(bg),
            // Online is a glyph; the other badges also contain text.
            online_badge_bg: readable(bg, p.green, 3.0),
            reconnect_badge_bg: readable(bg, p.yellow, 4.5),
            attention_badge_bg: readable(bg, p.red, 4.5),
            disabled_label_fg: if contrast(p.overlay0, bg).is_some_and(|ratio| ratio < 4.5) {
                readable(p.subtext0, bg, 4.5)
            } else {
                p.overlay0
            },
        };
        self.selected = style(selection);
        self.hovered = style(hover);
        self.focused = style(p.active_row_bg);
    }
}

pub(super) struct TreeView<'a> {
    pub tree: &'a tree::Tree,
    pub endpoints: &'a [ClientShellEndpoint],
    pub diagnostics: &'a machine_diagnostics::MachineDiagnostics,
    pub active: Option<&'a ClientShellSnapshot>,
    pub selecting: bool,
    pub reveal: bool,
    pub now: Instant,
}
impl TreeView<'_> {
    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        config: &ClientShellConfig,
        scroll: &mut usize,
        hits: &mut ShellHitMap,
    ) {
        let palette = &config.palette;
        let tree = self.tree;
        let (content, divider) =
            render::render_sidebar_background(buffer, area, palette, config.sidebar_right);
        if config.mouse_capture {
            hits.sidebar_divider = divider;
        }
        if content.is_empty() {
            return;
        }
        let style = Style::default().fg(palette.text);
        let secondary = Style::default().fg(palette.subtext0);
        let title = if self.endpoints.len() > 1 || self.active.is_none() {
            " machines"
        } else {
            " spaces"
        };
        put_text(
            buffer,
            content.x,
            content.y,
            content.width,
            title,
            secondary,
        );
        let custom = self.active.and_then(|s| s.agent_view_label.as_deref());
        let order = custom.unwrap_or(match config.agent_panel_sort {
            crate::config::AgentPanelSortConfig::Spaces => "grouped",
            crate::config::AgentPanelSortConfig::Priority => "priority",
        });
        let width =
            display_width(order).min(content.width.saturating_sub(display_width(title) + 1));
        let sort = Rect::new(content.right() - width, content.y, width, 1);
        put_cells(buffer, sort.x, sort.y, sort.right(), order, secondary);
        if custom.is_none() && config.mouse_capture {
            hits.agent_sort_toggle = sort;
        }
        let footer = content.bottom() - 1;
        if content.height > 1 {
            let arrow = if config.sidebar_right {
                content.x
            } else {
                content.right() - 1
            };
            if config.mouse_capture {
                hits.sidebar_toggle = Rect::new(arrow, footer, 1, 1);
            }
            put_text(
                buffer,
                arrow,
                footer,
                1,
                if config.sidebar_right { "»" } else { "«" },
                secondary,
            );
            if config.mouse_capture && content.width >= 10 {
                let left = content.x + u16::from(config.sidebar_right);
                let right = content.right() - u16::from(!config.sidebar_right);
                hits.new_workspace = Rect::new(left, footer, 4, 1);
                put_text(buffer, left, footer, 4, " new", secondary);
                let attention = self.active.is_some_and(global_menu::global_menu_attention);
                let w = if attention { 8 } else { 6 };
                hits.global_launcher = Rect::new(right - w, footer, w, 1);
                put_right_text(
                    buffer,
                    hits.global_launcher,
                    footer,
                    "menu",
                    Style::default().fg(palette.overlay0),
                );
                if attention {
                    put_cells(
                        buffer,
                        right - 6,
                        footer,
                        right - 4,
                        "● ",
                        Style::default().fg(palette.accent),
                    );
                }
            }
        }
        let body = Rect::new(
            content.x,
            content.y + 1,
            content.width,
            content.height.saturating_sub(2),
        );
        hits.workspace_body = body;
        if body.is_empty() {
            return;
        }
        if self.reveal {
            let target = if self.selecting {
                tree.rows
                    .iter()
                    .position(|r| Some(&r.id) == tree.selected.as_ref())
            } else {
                tree.rows
                    .iter()
                    .position(|r| r.focused && matches!(r.kind, RowKind::Workspace { .. }))
            };
            if let Some(i) = target {
                *scroll = scroll::list_scroll_start_to_reveal(
                    &tree.heights,
                    &[],
                    body.height,
                    *scroll,
                    i,
                );
            }
        }
        let metrics = scroll::list_scroll_metrics(&tree.heights, &[], body.height, *scroll);
        *scroll = metrics.max_offset_from_bottom - metrics.offset_from_bottom;
        hits.workspace_max_scroll = metrics.max_offset_from_bottom;
        hits.workspace_scroll_metrics = Some(metrics);
        let bar = metrics.max_offset_from_bottom > 0 && body.width > 1;
        if bar {
            hits.workspace_scrollbar = Rect::new(body.right() - 1, body.y, 1, body.height);
            scroll::render_list_scrollbar(buffer, hits.workspace_scrollbar, metrics, palette);
        }
        let mut y = body.y;
        for (i, row) in tree
            .rows
            .iter()
            .enumerate()
            .skip(*scroll)
            .take(metrics.viewport_rows)
        {
            let rect = Rect::new(
                body.x,
                y,
                body.width - u16::from(bar),
                tree.heights[i].min(body.height),
            );
            y += rect.height;
            let selected = self.selecting
                && tree.retired_at.is_none()
                && tree.selected.as_ref() == Some(&row.id);
            let hover = tree.hover.as_ref() == Some(&row.id);
            let highlight = if selected {
                tree.highlights.selected
            } else if hover {
                tree.highlights.hovered
            } else if row.focused && !(self.selecting && palette.selection_bg == Color::Reset) {
                tree.highlights.focused
            } else {
                TreeHighlight::default()
            };
            let mut badge_backdrop = None;
            let mut style = style.patch(highlight.row);
            let secondary = if selected || hover || row.focused {
                style
            } else {
                secondary
            };
            if hover {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            let x = (rect.x + 2 + row.depth).min(rect.right());
            let right = rect.right();
            put_cells(
                buffer,
                rect.x,
                rect.y,
                right,
                if selected { ">" } else { " " },
                style,
            );
            put_cells(
                buffer,
                rect.x + 1,
                rect.y,
                right,
                if row.focused { "*" } else { " " },
                style,
            );
            if selected {
                hits.tree_selected = Some(row.id.clone());
            }
            match &row.kind {
                RowKind::Machine { index, count } => {
                    let e = &self.endpoints[*index];
                    let inner = Rect::new(x, rect.y, right - x, 1);
                    let marker = if row.folded == Some(true) {
                        "▸"
                    } else {
                        "▾"
                    };
                    let badge = endpoint_sidebar::render_endpoint_row(
                        buffer,
                        inner,
                        marker,
                        e,
                        false,
                        self.diagnostics,
                        palette,
                    );
                    if rect.height > 1 && row.folded == Some(true) {
                        let summary = format!(
                            "{count} agent{} · {}",
                            if *count == 1 { "" } else { "s" },
                            status_text(row.status)
                        );
                        put_cells(buffer, x, rect.y + 1, right, &summary, secondary);
                    }
                    if e.status == ClientEndpointStatus::Disabled {
                        if highlight.row.bg.is_some()
                            && highlight.disabled_label_fg != palette.overlay0
                        {
                            buffer
                                .set_style(inner, Style::default().fg(highlight.disabled_label_fg));
                        }
                    } else if let Some(fg) = highlight.row.fg.filter(|&fg| fg != palette.text) {
                        buffer.set_style(
                            Rect::new(inner.x, inner.y, badge.x.saturating_sub(inner.x), 1),
                            Style::default().fg(fg),
                        );
                    }
                    if let Some(row_bg) = highlight.row.bg.filter(|_| !badge.is_empty()) {
                        let bg = match e.status {
                            ClientEndpointStatus::Online => highlight.online_badge_bg,
                            ClientEndpointStatus::Connecting
                            | ClientEndpointStatus::Reconnecting => highlight.reconnect_badge_bg,
                            ClientEndpointStatus::Attention => highlight.attention_badge_bg,
                            ClientEndpointStatus::Disabled => row_bg,
                        };
                        if bg != row_bg {
                            badge_backdrop = Some((badge, bg));
                        }
                    }
                    hits.machines.push(MachineHit {
                        rect,
                        status_badge: badge,
                        collapse_toggle: Rect::new(x + 1, rect.y, 1, 1),
                        endpoint_id: e.endpoint_id.clone(),
                    });
                }
                RowKind::Workspace {
                    group,
                    indented,
                    count,
                    git,
                } => {
                    let toggle = Rect::new(x, rect.y, 1, 1);
                    let x = put_cells(
                        buffer,
                        x,
                        rect.y,
                        right,
                        match row.folded {
                            Some(true) => "▸ ",
                            Some(false) => "▾ ",
                            None => "  ",
                        },
                        style,
                    );
                    let end = if row.folded == Some(true) && *count > 0 {
                        let summary = format!("{count}·{}", status_text(row.status));
                        let w = display_width(&summary).min(right.saturating_sub(x));
                        let at = right - w;
                        put_cells(buffer, at, rect.y, right, &summary, secondary);
                        at.saturating_sub(1)
                    } else {
                        right
                    };
                    put_cells(buffer, x, rect.y, end, &row.label, style);
                    if rect.height > 1 {
                        put_cells(buffer, x, rect.y + 1, right, git.trim_start(), secondary);
                    }
                    if let ClientNavigatorTarget::Workspace {
                        endpoint_id,
                        workspace_id,
                    } = &row.id.target
                    {
                        hits.workspaces.push(WorkspaceHit {
                            rect,
                            endpoint_id: endpoint_id.clone(),
                            workspace_id: workspace_id.clone(),
                            indented: *indented,
                            group_toggle: group.as_ref().map(|k| (toggle, k.clone())),
                        });
                    }
                    if config.mouse_capture && row.folded.is_some() {
                        hits.tree_toggles.push((toggle, row.id.clone()));
                    }
                }
                RowKind::Agent { detail, age } => {
                    let badge = if row.status == crate::api::schema::AgentStatus::Blocked {
                        "blocked"
                    } else {
                        ""
                    };
                    // Drop the gap after the icon before sacrificing the gap before the badge.
                    let icon = x.saturating_add(2).min(right);
                    let badge_x = right
                        - display_width(badge).min(right.saturating_sub(icon.saturating_add(1)));
                    let after_icon = put_cells(
                        buffer,
                        icon,
                        rect.y,
                        right,
                        status_icon(row.status, config.status_indicators),
                        Style::default().fg(status_color(row.status, palette)),
                    );
                    let spare = badge_x
                        .saturating_sub(after_icon)
                        .saturating_sub(display_width(&row.label));
                    let badge_gap = u16::from(!badge.is_empty());
                    let name = after_icon.saturating_add(u16::from(spare > badge_gap));
                    let end = badge_x.saturating_sub(badge_gap);
                    put_cells(buffer, name, rect.y, end, &row.label, style);
                    put_cells(
                        buffer,
                        badge_x,
                        rect.y,
                        right,
                        badge,
                        style.add_modifier(Modifier::BOLD),
                    );
                    if rect.height > 1 {
                        let mut end = right;
                        if let Some(age) = age {
                            let label = age.label(self.now);
                            let w = display_width(&label).min(right.saturating_sub(rect.x));
                            put_cells(buffer, right - w, rect.y + 1, right, &label, secondary);
                            end = (right - w).saturating_sub(1);
                            let next = age.next(self.now);
                            hits.tree_age_deadline =
                                Some(hits.tree_age_deadline.map_or(next, |d| d.min(next)));
                        }
                        put_cells(buffer, name, rect.y + 1, end, detail, secondary);
                    }
                }
            }
            // Apply after the text: writing a wide glyph resets its continuation cells.
            if let Some(bg) = highlight.row.bg {
                buffer.set_style(rect, Style::default().bg(bg));
            }
            if let Some((badge, bg)) = badge_backdrop {
                buffer.set_style(badge, Style::default().bg(bg));
            }
            hits.tree_rows.push((rect, row.id.clone()));
        }
    }
}
