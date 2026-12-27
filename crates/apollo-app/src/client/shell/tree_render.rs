//! Draw only the viewport of the cached projection. Every painted row has one hit identity.
use super::*;
use ratatui::style::Color;
use render::{display_width, put_cells, put_right_text, put_text};
use std::time::Instant;
use tree::{RosterEntry, RowKind};

#[derive(Clone, Copy, Default)]
struct TreeHighlight {
    row: Style,
    online_badge_bg: Color,
    reconnect_badge_bg: Color,
    attention_badge_bg: Color,
    disabled_label_fg: Color,
    status: [Color; 5],
    identity: Color,
    /// The workspace color for the active agent, terminal and workspace name.
    name: Option<Color>,
    workspace_inks: [Color; 4],
    item_inks: [Color; 4],
}

#[derive(Default)]
pub(super) struct TreeHighlights {
    inputs: Option<[Color; 15]>,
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

fn mix(a: Color, b: Color, t: f32) -> Color {
    let (Color::Rgb(r, g, bl), Color::Rgb(r2, g2, b2)) = (a, b) else {
        return a;
    };
    let channel = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color::Rgb(channel(r, r2), channel(g, g2), channel(bl, b2))
}

fn hue_and_saturation(color: Color) -> Option<(f64, f64)> {
    let Color::Rgb(r, g, b) = color else {
        return None;
    };
    let (r, g, b) = (f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let sat = if max == 0.0 { 0.0 } else { delta / max };
    let hue = if delta == 0.0 {
        0.0
    } else if (max - r).abs() < f64::EPSILON {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() < f64::EPSILON {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    Some((hue, sat))
}

fn hue_distance_deg(a: Color, b: Color) -> f64 {
    let (Some((ha, sa)), Some((hb, sb))) = (hue_and_saturation(a), hue_and_saturation(b)) else {
        return 180.0;
    };
    if sa < 0.08 || sb < 0.08 {
        return 180.0;
    }
    let d = (ha - hb).abs();
    d.min(360.0 - d)
}

/// Four item base colors that stay distinct from workspace and status hues across backdrops.
fn select_item_bases(p: &Palette, backdrops: &[Color]) -> [Color; 4] {
    let candidates = [
        p.blue,
        mix(p.blue, p.mauve, 0.5),
        mix(p.blue, p.teal, 0.5),
        mix(p.mauve, p.blue, 0.25),
    ];
    let rgb_theme = candidates.iter().all(|c| matches!(c, Color::Rgb(..)));
    let status_chrom = [p.green, p.yellow, p.teal, p.red];
    let rgb_pool = [
        Color::Rgb(110, 175, 255),
        Color::Rgb(200, 135, 255),
        Color::Rgb(245, 135, 220),
        Color::Rgb(105, 220, 195),
        Color::Rgb(150, 135, 255),
        Color::Rgb(95, 200, 245),
        Color::Rgb(225, 125, 245),
        Color::Rgb(125, 145, 255),
        Color::Rgb(175, 115, 240),
        Color::Rgb(235, 125, 195),
        Color::Rgb(120, 215, 235),
        Color::Rgb(145, 115, 250),
    ];
    let ansi_pool = [
        Color::Blue,
        Color::LightBlue,
        Color::LightMagenta,
        Color::Magenta,
        Color::LightCyan,
        Color::White,
    ];
    let check_bgs: Vec<Color> = std::iter::once(p.panel_bg)
        .chain(backdrops.iter().copied())
        .filter(|bg| !rgb_theme || matches!(bg, Color::Rgb(..)))
        .collect();
    let pool: &[Color] = if rgb_theme { &rgb_pool } else { &ansi_pool };
    let mut picked: Vec<Color> = Vec::with_capacity(4);

    let tiers: &[(f64, f64, f64)] = if rgb_theme {
        &[
            (22.0, 20.0, 32.0),
            (22.0, 20.0, 22.0),
            (22.0, 20.0, 18.0),
            (12.0, 10.0, 10.0),
            (0.0, 0.0, 0.0),
        ]
    } else {
        &[(0.0, 0.0, 0.0)]
    };

    for &(raw_status_floor, bg_status_floor, pair_floor) in tiers {
        if picked.len() == 4 {
            break;
        }
        for cand in candidates.into_iter().chain(pool.iter().copied()) {
            if picked.len() == 4 {
                break;
            }
            if rgb_theme && raw_status_floor > 0.0 {
                if hue_and_saturation(cand).is_some_and(|(_, sat)| sat < 0.15) {
                    continue;
                }
                if status_chrom
                    .iter()
                    .any(|&st| hue_distance_deg(cand, st) < raw_status_floor)
                {
                    continue;
                }
                if picked
                    .iter()
                    .any(|&prev| hue_distance_deg(cand, prev) < pair_floor)
                {
                    continue;
                }
            }
            let collides = check_bgs.iter().any(|&bg| {
                let col = signal_color(cand, bg);
                let taken = [
                    p.overlay0, p.green, p.yellow, p.teal, p.red, p.mauve, p.peach,
                ]
                .map(|c| signal_color(c, bg));
                if taken.contains(&col) || picked.iter().any(|&prev| signal_color(prev, bg) == col) {
                    return true;
                }
                if rgb_theme && bg_status_floor > 0.0 {
                    return status_chrom
                        .iter()
                        .any(|&st| hue_distance_deg(col, signal_color(st, bg)) < bg_status_floor);
                }
                false
            });
            if !collides && !picked.contains(&cand) {
                picked.push(cand);
            }
        }
    }
    let first = picked.first().copied().unwrap_or(candidates[0]);
    std::array::from_fn(|i| picked.get(i).copied().unwrap_or(first))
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
            p.mauve,
            p.peach,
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
        let item_bases = select_item_bases(p, &[p.sidebar_bg, p.active_row_bg, selection, hover]);
        let style = |bg| {
            let status =
                [p.overlay0, p.green, p.yellow, p.teal, p.red].map(|color| signal_color(color, bg));
            let workspace_inks = [p.mauve, p.green, p.teal, p.peach].map(|c| signal_color(c, bg));
            TreeHighlight {
                status,
                identity: signal_color(p.blue, bg),
                name: None,
                workspace_inks,
                item_inks: item_bases.map(|c| signal_color(c, bg)),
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
            }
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

fn draw_workspace_edge(buffer: &mut Buffer, rect: Rect, colors: TreeHighlight, ink: usize) {
    draw_edge(
        buffer,
        rect,
        rect.x,
        colors.row.fg(colors.workspace_inks[ink]),
        "┃",
    );
}

/// The agent/terminal scope indicator: a thinner edge inside the workspace edge.
fn draw_item_edge(buffer: &mut Buffer, rect: Rect, colors: TreeHighlight) {
    draw_edge(buffer, rect, rect.x + 2, colors.row.fg(colors.identity), "│");
}

fn draw_edge(buffer: &mut Buffer, rect: Rect, x: u16, style: Style, line: &str) {
    for y in rect.y..rect.bottom() {
        put_cells(buffer, x, y, rect.right(), line, style);
    }
}

/// Item rows draw their scope indicator in their item slot's color.
fn item_colors(mut colors: TreeHighlight, item_ink: Option<usize>) -> TreeHighlight {
    if let Some(ink) = item_ink.and_then(|i| colors.item_inks.get(i % 4)).copied() {
        colors.identity = ink;
    }
    colors
}

#[path = "notebook.rs"]
mod notebook;
use notebook::Note;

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
        // Keep the same resize hit target as stock, with a visible notebook rule.
        buffer.set_style(divider, Style::default().fg(palette.overlay1));
        let index = !self.selecting;
        hits.focus_index = index;
        let pinned = !index && content.height >= 7;
        let focus = self.active.and(tree.focus.as_ref());
        let pin_height = if pinned && focus.is_some() {
            content.height.saturating_sub(3).clamp(1, 3)
        } else if pinned {
            1
        } else {
            0
        };
        let heading_y = if pinned && !index {
            content.y + 4
        } else {
            content.y
        };
        if pinned {
            if !index {
                put_cells(
                    buffer,
                    content.x,
                    content.y,
                    content.right(),
                    " Focused pane",
                    style.add_modifier(Modifier::BOLD),
                );
            }
            if let Some(f) = focus {
                let mut colors = tree.highlights.focused;
                if let Some(ink) = f
                    .workspace_ink
                    .and_then(|i| colors.workspace_inks.get(i))
                    .copied()
                {
                    colors.name = Some(ink);
                }
                let rect = Rect::new(content.x, content.y + 1, content.width, pin_height);
                buffer.set_style(rect, colors.row);
                let x = put_cells(buffer, rect.x, rect.y, rect.right(), "  ", colors.row);
                Note {
                    cli: f.cli,
                    name: &f.name,
                    task: &f.task,
                    workspace: &f.workspace_label,
                    status: f.status,
                    age: f.age,
                    terminal: f.terminal.as_ref(),
                }
                .draw(
                    buffer,
                    Rect::new(x, rect.y, rect.right() - x, rect.height),
                    colors,
                    config,
                    self.now,
                    &mut hits.tree_age_deadline,
                );
                if let Some(bg) = colors.row.bg {
                    buffer.set_style(rect, Style::default().bg(bg));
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
        let title = if index {
            " Agents"
        } else if self.endpoints.len() > 1 || self.active.is_none() {
            " machines"
        } else {
            " workspaces"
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
            let label = if tree.pin.is_some() {
                "All workspaces".to_owned()
            } else {
                format!("{} live", tree.roster.agents)
            };
            let room = Rect::new(title_end, heading_y, content.right() - title_end, 1);
            put_right_text(buffer, room, heading_y, &label, secondary);
            if tree.pin.is_some() && config.mouse_capture {
                let width = display_width(&label).min(room.width);
                hits.clear_workspace_pin = Rect::new(room.right() - width, heading_y, width, 1);
            }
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
        let body_y = heading_y + 1;
        let body = Rect::new(
            content.x,
            body_y,
            content.width,
            footer.saturating_sub(body_y),
        );
        hits.workspace_body = body;
        if body.is_empty() {
            return;
        }
        let heights = tree.view_heights(body.width, index);
        let gaps = tree.view_gaps(index);
        if self.reveal {
            let target = if self.selecting {
                tree.rows
                    .iter()
                    .position(|r| Some(&r.id) == tree.selected.as_ref())
            } else if index && tree.index_preview.is_some() {
                tree.index_preview
                    .as_ref()
                    .and_then(|id| tree.roster.position(id))
            } else {
                None
            };
            if let Some(i) = target {
                *scroll =
                    scroll::list_scroll_start_to_reveal(heights, gaps, body.height, *scroll, i);
            }
        }
        let metrics = scroll::list_scroll_metrics(heights, gaps, body.height, *scroll);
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
            let rect = Rect::new(
                body.x,
                y,
                body.width - u16::from(bar),
                height.min(body.height),
            );
            y = y.saturating_add(rect.height);
            let gap = gaps.get(i).copied().unwrap_or(0).min(body.bottom().saturating_sub(y));
            if gap > 0 && i + 1 < *scroll + metrics.viewport_rows {
                y = y.saturating_add(gap);
            }
            let row = if index {
                match &tree.roster.rows[i] {
                    RosterEntry::Management(index) => &tree.rows[*index],
                    entry => {
                        self.draw_roster_entry(buffer, rect, entry, config, hits);
                        continue;
                    }
                }
            } else {
                &tree.rows[i]
            };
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
            } else if focused
                && (matches!(row.kind, RowKind::Agent { .. } | RowKind::Terminal { .. })
                    || !(self.selecting && palette.selection_bg == Color::Reset))
            {
                tree.highlights.focused
            } else {
                tree.highlights.normal
            };
            let mut badge_backdrop = None;
            let style = style.patch(highlight.row);
            let secondary = if selected || previewed || hover || focused {
                style
            } else {
                secondary
            };
            let workspace_ink = row
                .workspace_ink
                .and_then(|i| highlight.workspace_inks.get(i))
                .copied();
            let workspace_style = workspace_ink.map_or(style, |ink| style.fg(ink));
            // Only the active names are colored; everything else is plain text.
            let name_ink = workspace_ink.filter(|_| row.focused);
            let banded = row.workspace_ink.is_some();
            let header = banded && matches!(row.kind, RowKind::Workspace { .. });
            let item = banded && row.item_ink.is_some();
            let indent = match &row.kind {
                RowKind::Workspace { indented: true, .. } => 2,
                _ => 0,
            };
            // Layers: workspace edge 0, preview/select marker 1, folder or item edge 2, gap 3, item text 4.
            let x = if header {
                rect.x + 2 + indent
            } else if item {
                rect.x + 4
            } else {
                rect.x + 3 + if index { 0 } else { row.depth }
            }
            .min(rect.right());
            let right = rect.right();
            if let Some(ink) = row.workspace_ink {
                // Preserve the workspace hue, adjusted for this row's actual backdrop.
                draw_workspace_edge(buffer, rect, highlight, ink);
            }
            let marker_x = rect.x + u16::from(banded);
            put_cells(
                buffer,
                marker_x,
                rect.y,
                right,
                if selected || previewed { ">" } else { " " },
                style,
            );
            if item {
                let mut colors = item_colors(highlight, row.item_ink);
                colors.row = style;
                draw_item_edge(buffer, rect, colors);
            }
            if selected {
                hits.tree_selected = Some(row.id.clone());
            }
            match &row.kind {
                RowKind::Machine {
                    index: endpoint_index,
                    count,
                } => {
                    let e = &self.endpoints[*endpoint_index];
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
                    let (count, status) = tree
                        .roster
                        .scoped_summary
                        .filter(|_| index)
                        .unwrap_or((*count, row.status));
                    if rect.height > 1 && row.folded == Some(true) {
                        let summary = format!(
                            "{count} agent{} · {}",
                            if count == 1 { "" } else { "s" },
                            status_text(status)
                        );
                        put_cells(
                            buffer,
                            x,
                            rect.y + 1,
                            right,
                            &summary,
                            secondary.fg(highlight.state_ink(status)),
                        );
                    }
                    if rect.height > 1 && e.status == ClientEndpointStatus::Reconnecting {
                        put_cells(
                            buffer,
                            if self.selecting { x + 1 } else { rect.x + 4 },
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
                    let folder = config.sidebar_icons.folder(row.folded == Some(true));
                    let folder_end = put_cells(buffer, x, rect.y, right, folder, workspace_style);
                    let toggle = Rect::new(x, rect.y, folder_end - x, 1);
                    let x = if folder_end > x {
                        put_cells(buffer, folder_end, rect.y, right, " ", workspace_style)
                    } else {
                        x
                    };
                    let name = row.label.as_str();
                    let name_width = display_width(name);
                    let available = right.saturating_sub(x);
                    let mut end = right;
                    let (count, status) = tree
                        .roster
                        .scoped_summary
                        .filter(|_| index)
                        .unwrap_or((*count, row.status));
                    if row.folded == Some(true) && count > 0 {
                        let summary = format!("{count}·{}", status_text(status));
                        let at = right - display_width(&summary).min(available);
                        put_cells(
                            buffer,
                            at,
                            rect.y,
                            right,
                            &summary,
                            secondary
                                .fg(highlight.state_ink(status))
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
                        name,
                        name_width,
                        name_ink
                            .map_or(style, |ink| style.fg(ink))
                            .add_modifier(Modifier::BOLD),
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
                    if config.mouse_capture && row.folded.is_some() && !toggle.is_empty() {
                        hits.tree_toggles.push((toggle, row.id.clone()));
                    }
                }
                RowKind::Agent {
                    detail,
                    age,
                    cli,
                    workspace,
                } => {
                    let mut colors = item_colors(highlight, row.item_ink);
                    colors.row = style;
                    colors.name = name_ink;
                    Note {
                        cli: *cli,
                        name: &row.label,
                        task: detail,
                        workspace,
                        status: Some(row.status),
                        age: *age,
                        terminal: None,
                    }
                    .draw(
                        buffer,
                        Rect::new(x, rect.y, right - x, rect.height),
                        colors,
                        config,
                        self.now,
                        &mut hits.tree_age_deadline,
                    );
                }
                RowKind::Terminal { detail, workspace } => {
                    let mut colors = item_colors(highlight, row.item_ink);
                    colors.row = style;
                    colors.name = name_ink;
                    Note {
                        cli: None,
                        name: &row.label,
                        task: &detail.text,
                        workspace,
                        status: None,
                        age: None,
                        terminal: Some(detail),
                    }
                    .draw(
                        buffer,
                        Rect::new(x, rect.y, right - x, rect.height),
                        colors,
                        config,
                        self.now,
                        &mut hits.tree_age_deadline,
                    );
                }
                RowKind::DetachedAgent {
                    terminal_id,
                    detail,
                    workspace,
                    cli,
                } => {
                    let prefix = put_cells(buffer, x, rect.y, right, "bg ", secondary);
                    let mut colors = highlight;
                    colors.row = style;
                    Note {
                        cli: *cli,
                        name: &row.label,
                        task: detail,
                        workspace,
                        status: Some(row.status),
                        age: None,
                        terminal: None,
                    }
                    .draw(
                        buffer,
                        Rect::new(prefix, rect.y, right - prefix, rect.height),
                        colors,
                        config,
                        self.now,
                        &mut hits.tree_age_deadline,
                    );
                    hits.detached_agents.push((
                        rect,
                        row.id.target.endpoint().clone(),
                        terminal_id.clone(),
                    ));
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

#[cfg(test)]
mod item_color_tests {
    use super::*;

    fn hue_and_saturation(color: Color) -> Option<(f64, f64)> {
        let Color::Rgb(r, g, b) = color else {
            return None;
        };
        let (r, g, b) = (f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let sat = if max == 0.0 { 0.0 } else { delta / max };
        let hue = if delta == 0.0 {
            0.0
        } else if (max - r).abs() < f64::EPSILON {
            60.0 * (((g - b) / delta).rem_euclid(6.0))
        } else if (max - g).abs() < f64::EPSILON {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };
        Some((hue, sat))
    }

    fn hue_distance_deg(a: Color, b: Color) -> f64 {
        let (Some((ha, sa)), Some((hb, sb))) = (hue_and_saturation(a), hue_and_saturation(b)) else {
            return 180.0;
        };
        if sa < 0.08 || sb < 0.08 {
            return 180.0;
        }
        let d = (ha - hb).abs();
        d.min(360.0 - d)
    }

    #[test]
    fn rgb_themes_keep_every_item_slot_rgb_distinct_and_readable() {
        for &name in crate::config::THEME_NAMES {
            let mut palette = Palette::from_name(name).unwrap();
            if !matches!(palette.panel_bg, Color::Rgb(..)) {
                continue;
            }
            // Built-in sidebars inherit the host background; use the theme's
            // explicit panel backdrop so every state has measurable contrast.
            palette.sidebar_bg = palette.panel_bg;
            let mut highlights = TreeHighlights::default();
            highlights.refresh(&palette);
            for (state, colors) in [
                ("normal", highlights.normal),
                ("focused", highlights.focused),
                ("selected", highlights.selected),
                ("hovered", highlights.hovered),
            ] {
                let bg = colors.row.bg.unwrap_or(palette.sidebar_bg);
                // Names and agent icons, on the same backdrops.
                let brands = crate::detect::Agent::ALL
                    .map(|cli| notebook::brand_color(cli).unwrap_or(palette.text));
                let icons = brands.map(|brand| signal_color(brand, bg));
                for ink in colors.workspace_inks.into_iter().chain(icons) {
                    let ratio = contrast(ink, bg).unwrap();
                    assert!(ratio >= 4.5, "{name}/{state}: {ink:?} on {bg:?} is {ratio:.1}");
                }
                assert!(contrast(colors.row.fg.unwrap(), bg).unwrap() >= 4.5, "{name}/{state}");
                for (slot, &ink) in colors.item_inks.iter().enumerate() {
                    assert!(matches!(ink, Color::Rgb(..)), "{name}/{state}/{slot}: {ink:?}");
                    assert!(contrast(ink, bg).unwrap() >= 4.5, "{name}/{state}/{slot}: {ink:?} on {bg:?}");
                    assert!(!colors.status.contains(&ink), "{name}/{state}/{slot}: status collision");
                    assert!(!colors.workspace_inks.contains(&ink), "{name}/{state}/{slot}: workspace collision");
                    assert!(!colors.item_inks[..slot].contains(&ink), "{name}/{state}/{slot}: duplicate");
                    // Avoid chromatic status hues (idle/green, working/yellow, unseen/teal, blocked/red).
                    for (status_idx, &status_ink) in colors.status[1..].iter().enumerate() {
                        let deg = hue_distance_deg(ink, status_ink);
                        assert!(
                            deg >= 20.0,
                            "{name}/{state}/slot={slot} ({ink:?}) is only {deg:.1} deg from status[{status_idx}] ({status_ink:?})"
                        );
                    }
                    // Keep item colors clearly separated from one another.
                    for (prev_slot, &prev_ink) in colors.item_inks[..slot].iter().enumerate() {
                        let deg = hue_distance_deg(ink, prev_ink);
                        assert!(
                            deg >= 20.0,
                            "{name}/{state}/slot={slot} ({ink:?}) is only {deg:.1} deg from slot={prev_slot} ({prev_ink:?})"
                        );
                    }
                }
            }
        }
    }
}
