//! Draw only the viewport of the cached projection. Every painted row has one hit identity.
use super::*;
use ratatui::style::Color;
use render::{display_width, put_cells, put_right_text, put_text};
use std::time::Instant;
use tree::{BranchGuide, RowKind};

#[derive(Clone, Copy, Default)]
struct TreeHighlight {
    row: Style,
    online_badge_bg: Color,
    reconnect_badge_bg: Color,
    attention_badge_bg: Color,
    disabled_label_fg: Color,
    status: [Color; 5],
    identity: Color,
}

#[derive(Default)]
pub(super) struct TreeHighlights {
    inputs: Option<[Color; 13]>,
    normal: TreeHighlight,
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

// Move toward the higher-contrast pole just far enough to keep the original hue legible.
fn signal_color(fg: Color, bg: Color) -> Color {
    if contrast(fg, bg).is_none_or(|r| r >= 4.5) {
        return fg;
    }
    let Color::Rgb(r, g, b) = fg else { return fg };
    let floor = readable(fg, bg, 4.5);
    let end = if floor == Color::Rgb(0, 0, 0) { 0 } else { 255 };
    for n in 1..16_u16 {
        let mix = |x: u8| ((u16::from(x) * (16 - n) + end * n) / 16) as u8;
        let c = Color::Rgb(mix(r), mix(g), mix(b));
        if contrast(c, bg).is_some_and(|r| r >= 4.5) {
            return c;
        }
    }
    floor
}

impl TreeHighlight {
    fn state_ink(self, status: crate::api::schema::AgentStatus) -> Color {
        self.status[usize::from(status_priority(status))]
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
            p.teal,
            p.blue,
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
            status: [p.overlay0, p.green, p.yellow, p.teal, p.red]
                .map(|color| signal_color(color, bg)),
            identity: signal_color(p.blue, bg),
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
        self.normal = style(p.sidebar_bg);
        self.normal.row.bg = None;
        self.selected = style(selection);
        self.hovered = style(hover);
        self.focused = style(p.active_row_bg);
    }
}

fn ledger_label(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    right: u16,
    text: &str,
    cells: u16,
    style: Style,
) {
    if x >= right {
        return;
    }
    if cells <= right - x {
        put_cells(buffer, x, y, right, text, style);
    } else {
        let end = put_cells(buffer, x, y, right - 1, text, style);
        put_cells(buffer, end, y, right, "…", style);
    }
}

pub(super) struct TreeView<'a> {
    pub tree: &'a tree::Tree,
    pub endpoints: &'a [ClientShellEndpoint],
    pub diagnostics: &'a machine_diagnostics::MachineDiagnostics,
    pub active: Option<&'a ClientShellSnapshot>,
    pub selecting: bool,
    pub input_to_pane: bool,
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
        let index = !self.selecting && content.height >= 7;
        hits.focus_index = index;
        let pinned = content.height >= 7;
        let heading_y = if pinned { content.y + 4 } else { content.y };
        if pinned {
            let focus = self.active.and(tree.focus.as_ref());
            let title = if self.input_to_pane && focus.is_some() {
                " Input goes to"
            } else {
                " Focused pane"
            };
            put_cells(
                buffer,
                content.x,
                content.y,
                content.right(),
                title,
                style.add_modifier(Modifier::BOLD),
            );
            if self.input_to_pane && focus.is_some() && content.width >= 32 {
                put_right_text(
                    buffer,
                    Rect::new(content.x, content.y, content.width, 1),
                    content.y,
                    "focused",
                    secondary,
                );
            }
            if let Some(f) = focus {
                let colors = tree.highlights.focused;
                let rect = Rect::new(content.x, content.y + 1, content.width, 2);
                buffer.set_style(rect, colors.row);
                let x = put_cells(buffer, rect.x, rect.y, rect.right(), " ▎ ", colors.row);
                let mut end = rect.right();
                if let Some(status) = f.status {
                    let word = status_text(status);
                    let tone = colors
                        .row
                        .fg(colors.state_ink(status))
                        .add_modifier(Modifier::BOLD);
                    let glyph = if status == crate::api::schema::AgentStatus::Blocked {
                        "!"
                    } else {
                        status_icon(status, config.status_indicators)
                    };
                    if end.saturating_sub(x) >= word.len() as u16 + 4 {
                        let at = end - word.len() as u16 - 2;
                        put_cells(buffer, at, rect.y, end, glyph, tone);
                        put_cells(buffer, at + 2, rect.y, end, word, tone);
                        end = at.saturating_sub(1);
                    } else if end > x {
                        put_cells(buffer, end - 1, rect.y, end, glyph, tone);
                        end = end.saturating_sub(2);
                    }
                }
                ledger_label(
                    buffer,
                    x,
                    rect.y,
                    end,
                    &f.name,
                    display_width(&f.name),
                    colors.row.fg(colors.identity).add_modifier(Modifier::BOLD),
                );
                let mut detail_end = rect.right();
                if let Some(age) = f.age {
                    let label = age.label(self.now);
                    let at = rect
                        .right()
                        .saturating_sub(display_width(&label))
                        .max(rect.x);
                    put_cells(buffer, at, rect.y + 1, rect.right(), &label, colors.row);
                    detail_end = at.saturating_sub(1);
                    let next = age.next(self.now);
                    hits.tree_age_deadline =
                        Some(hits.tree_age_deadline.map_or(next, |d| d.min(next)));
                }
                ledger_label(
                    buffer,
                    x,
                    rect.y + 1,
                    detail_end,
                    &f.context,
                    display_width(&f.context),
                    colors.row,
                );
                if !self.selecting {
                    if let Some(id) = &f.id {
                        hits.tree_rows
                            .push((Rect::new(rect.x, rect.y, rect.width, 1), id.clone()));
                    }
                    let width = f.workspace_width.min(detail_end.saturating_sub(x));
                    if let ClientNavigatorTarget::Workspace {
                        endpoint_id,
                        workspace_id,
                    } = &f.workspace.target
                    {
                        if width > 0 {
                            let rect = Rect::new(x, rect.y + 1, width, 1);
                            hits.tree_rows.push((rect, f.workspace.clone()));
                            hits.workspaces.push(WorkspaceHit {
                                rect,
                                endpoint_id: endpoint_id.clone(),
                                workspace_id: workspace_id.clone(),
                                indented: false,
                                group_toggle: None,
                            });
                        }
                    }
                }
            } else {
                put_cells(
                    buffer,
                    content.x,
                    content.y + 1,
                    content.right(),
                    " No active pane",
                    secondary,
                );
            }
        }
        let count = tree.other_count;
        let title = if !index {
            if self.endpoints.len() > 1 || self.active.is_none() {
                " machines"
            } else {
                " workspaces"
            }
        } else {
            " Other agents"
        };
        let title_end = put_cells(
            buffer,
            content.x,
            heading_y,
            content.right(),
            title,
            style.add_modifier(Modifier::BOLD),
        );
        let custom = self.active.and_then(|s| s.agent_view_label.as_deref());
        let order = custom.unwrap_or(match config.agent_panel_sort {
            crate::config::AgentPanelSortConfig::Spaces => "grouped",
            crate::config::AgentPanelSortConfig::Priority => "priority",
        });
        let mut sort = Rect::default();
        if index {
            let label = count.to_string();
            put_right_text(
                buffer,
                Rect::new(title_end, heading_y, content.right() - title_end, 1),
                heading_y,
                &label,
                secondary,
            );
        } else {
            let width = display_width(order)
                .min(content.right().saturating_sub(title_end.saturating_add(1)));
            sort = Rect::new(content.right() - width, heading_y, width, 1);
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
        if index {
            let right = if hits.global_launcher.is_empty() {
                content.right() - u16::from(!config.sidebar_right)
            } else {
                hits.global_launcher.x.saturating_sub(1)
            };
            let mut left = content.x + 6;
            if content.width >= 24 && right.saturating_sub(left) >= 10 {
                let button = Rect::new(left, footer, 10, 1);
                put_text(buffer, left, footer, button.width, "workspaces", secondary);
                if config.mouse_capture {
                    hits.open_workspace_tree = button;
                }
                left = button.right() + 1;
            }
            let width = display_width(order);
            if width > 0 && width <= right.saturating_sub(left) {
                sort = Rect::new(right - width, footer, width, 1);
            }
        }
        if !sort.is_empty() {
            put_cells(buffer, sort.x, sort.y, sort.right(), order, secondary);
            if custom.is_none() && config.mouse_capture {
                hits.agent_sort_toggle = sort;
            }
        }
        let body = Rect::new(
            content.x,
            heading_y + 1,
            content.width,
            footer.saturating_sub(heading_y + 1),
        );
        hits.workspace_body = body;
        if body.is_empty() {
            return;
        }
        if index && tree.index.is_empty() {
            put_cells(
                buffer,
                body.x,
                body.y,
                body.right(),
                "  No other live agents",
                secondary,
            );
        }
        let heights = tree.view_heights(body.width, index);
        if self.reveal {
            let target = if self.selecting {
                tree.rows
                    .iter()
                    .position(|r| Some(&r.id) == tree.selected.as_ref())
            } else if index && tree.index_preview.is_some() {
                tree.index
                    .iter()
                    .position(|&i| Some(&tree.rows[i].id) == tree.index_preview.as_ref())
            } else {
                None
            };
            if let Some(i) = target {
                *scroll =
                    scroll::list_scroll_start_to_reveal(heights, &[], body.height, *scroll, i);
            }
        }
        let metrics = scroll::list_scroll_metrics(heights, &[], body.height, *scroll);
        *scroll = metrics.max_offset_from_bottom - metrics.offset_from_bottom;
        hits.workspace_max_scroll = metrics.max_offset_from_bottom;
        hits.workspace_scroll_metrics = Some(metrics);
        let bar = metrics.max_offset_from_bottom > 0 && body.width > 1;
        if bar {
            hits.workspace_scrollbar = Rect::new(body.right() - 1, body.y, 1, body.height);
            scroll::render_list_scrollbar(buffer, hits.workspace_scrollbar, metrics, palette);
        }
        let mut y = body.y;
        for (i, &height) in heights
            .iter()
            .enumerate()
            .skip(*scroll)
            .take(metrics.viewport_rows)
        {
            let row = &tree.rows[if index { tree.index[i] } else { i }];
            let rect = Rect::new(
                body.x,
                y,
                body.width - u16::from(bar),
                height.min(body.height),
            );
            y += rect.height;
            let selected = self.selecting
                && tree.retired_at.is_none()
                && tree.selected.as_ref() == Some(&row.id);
            let previewed = index && tree.index_preview.as_ref() == Some(&row.id);
            let hover = tree.hover.as_ref() == Some(&row.id);
            let focused = !index && row.focused;
            let highlight = if selected || previewed {
                tree.highlights.selected
            } else if hover {
                tree.highlights.hovered
            } else if focused && !(self.selecting && palette.selection_bg == Color::Reset) {
                tree.highlights.focused
            } else {
                tree.highlights.normal
            };
            let mut badge_backdrop = None;
            let mut style = style.patch(highlight.row);
            let secondary = if selected || previewed || hover || focused {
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
                if selected || previewed { ">" } else { " " },
                style,
            );
            put_cells(
                buffer,
                rect.x + 1,
                rect.y,
                right,
                if focused { "▎" } else { " " },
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
                        put_cells(
                            buffer,
                            x,
                            rect.y + 1,
                            right,
                            &summary,
                            secondary.fg(highlight.state_ink(row.status)),
                        );
                    }
                    if rect.height > 1 && e.status == ClientEndpointStatus::Reconnecting {
                        put_cells(
                            buffer,
                            if self.selecting { x + 1 } else { x + 4 },
                            rect.y + 1,
                            right,
                            "no live agent data",
                            secondary,
                        );
                    }
                    if e.status == ClientEndpointStatus::Disabled {
                        if highlight.disabled_label_fg != palette.overlay0 {
                            buffer
                                .set_style(inner, Style::default().fg(highlight.disabled_label_fg));
                        }
                    } else if let Some(fg) = highlight.row.fg.filter(|&fg| fg != palette.text) {
                        buffer.set_style(
                            Rect::new(inner.x, inner.y, badge.x.saturating_sub(inner.x), 1),
                            Style::default().fg(fg),
                        );
                    }
                    if !badge.is_empty() {
                        let row_bg = highlight.row.bg.unwrap_or(palette.sidebar_bg);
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
                    let name_width = display_width(&row.label);
                    let available = right.saturating_sub(x);
                    let mut end = right;
                    if row.folded == Some(true) && *count > 0 {
                        let summary = format!("{count}·{}", status_text(row.status));
                        let at = right - display_width(&summary).min(available);
                        put_cells(
                            buffer,
                            at,
                            rect.y,
                            right,
                            &summary,
                            secondary
                                .fg(highlight.state_ink(row.status))
                                .add_modifier(Modifier::BOLD),
                        );
                        end = at.saturating_sub(1);
                    } else if body.width >= 24 {
                        let git = git.trim_start();
                        let width = display_width(git);
                        if width > 0 && width < available.saturating_sub(name_width.min(12)) {
                            let at = right - width;
                            put_cells(buffer, at, rect.y, right, git, secondary);
                            end = at - 1;
                        }
                    }
                    ledger_label(
                        buffer,
                        x,
                        rect.y,
                        end,
                        &row.label,
                        name_width,
                        style.add_modifier(Modifier::BOLD),
                    );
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
                RowKind::Agent {
                    guide,
                    workspace,
                    detail,
                    age,
                } => {
                    if index {
                        let tone = style.fg(highlight.state_ink(row.status));
                        let word = status_text(row.status);
                        let w = word.len() as u16;
                        let name = rect
                            .x
                            .saturating_add(if self.endpoints.len() > 1 { 6 } else { 2 })
                            .min(right);
                        let glyph = if row.status == crate::api::schema::AgentStatus::Blocked {
                            "!"
                        } else {
                            status_icon(row.status, config.status_indicators)
                        };
                        let mut end = right;
                        if right.saturating_sub(name) >= w + 4 {
                            let at = right - w - 2;
                            put_cells(buffer, at, rect.y, right, glyph, tone);
                            put_cells(
                                buffer,
                                at + 2,
                                rect.y,
                                right,
                                word,
                                tone.add_modifier(Modifier::BOLD),
                            );
                            end = at.saturating_sub(1);
                        } else if right > name {
                            put_cells(buffer, right - 1, rect.y, right, glyph, tone);
                            end = right.saturating_sub(2);
                        }
                        ledger_label(
                            buffer,
                            name,
                            rect.y,
                            end,
                            &row.label,
                            display_width(&row.label),
                            style,
                        );
                        if rect.height > 1 {
                            ledger_label(
                                buffer,
                                name,
                                rect.y + 1,
                                right,
                                workspace,
                                display_width(workspace),
                                secondary,
                            );
                        }
                    } else {
                        let start = (rect.x + 2 + row.depth.saturating_sub(1)).min(right);
                        let connector = match guide {
                            BranchGuide::Sibling => "├─",
                            BranchGuide::Last => "└─",
                            BranchGuide::Unattached => "  ",
                        };
                        let icon = put_cells(buffer, start, rect.y, right, connector, secondary);
                        let word = status_text(row.status);
                        let word_width = word.len() as u16;
                        let name_width = display_width(&row.label);
                        let available = right.saturating_sub(icon);
                        let urgent = row.status == crate::api::schema::AgentStatus::Blocked;
                        let show_word = available > word_width
                            && (urgent || available >= word_width + 3 + name_width.min(6));
                        let tone = style.fg(highlight.state_ink(row.status));
                        let glyph = if urgent && !show_word {
                            "!"
                        } else {
                            status_icon(row.status, config.status_indicators)
                        };
                        let after_icon = put_cells(buffer, icon, rect.y, right, glyph, tone);
                        let end = if show_word {
                            let at = right - word_width;
                            put_cells(
                                buffer,
                                at,
                                rect.y,
                                right,
                                word,
                                if urgent {
                                    tone.add_modifier(Modifier::BOLD)
                                } else {
                                    tone
                                },
                            );
                            at.saturating_sub(1)
                        } else {
                            right
                        };
                        let name = after_icon + u16::from(after_icon < end);
                        ledger_label(buffer, name, rect.y, end, &row.label, name_width, style);
                        if rect.height > 1 {
                            if *guide == BranchGuide::Sibling {
                                put_cells(buffer, start, rect.y + 1, right, "│", secondary);
                            }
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
