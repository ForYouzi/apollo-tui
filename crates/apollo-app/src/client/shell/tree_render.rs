//! Draw only the viewport of the cached projection. Every painted row has one hit identity.
use super::*;
use ratatui::style::Color;
use render::{display_width, put_cells, put_right_text, put_text};
use std::time::Instant;
use tree::{RosterEntry, RowKind};

#[derive(Clone, Copy, Default)]
struct TreeHighlight {
    row: Style,
    status: [Color; 5],
    identity: Color,
    workspace_inks: [Color; 4],
    /// The name of an idle agent.
    rest: Color,
}

#[derive(Default)]
pub(super) struct TreeHighlights {
    inputs: Option<Palette>,
    normal: TreeHighlight,
    /// Workspace header rows.
    strip: TreeHighlight,
    /// Agents and terminals.
    card: TreeHighlight,
    selected: TreeHighlight,
    hovered: TreeHighlight,
    /// The machine that holds the input focus.
    focused: TreeHighlight,
    /// The agent or terminal that holds the input focus.
    active: TreeHighlight,
    /// Workspace name pills as (fill, ink), one per workspace color slot.
    bright_pills: [(Color, Color); 4],
    dim_pills: [(Color, Color); 4],
    folded_pill: (Color, Color),
    /// Machine name pills.
    remote_pill: (Color, Color),
    disabled_pill: (Color, Color),
    /// The machine where the person is.
    active_pill: (Color, Color),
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

pub(super) fn readable(preferred: Color, against: Color, floor: f64) -> Color {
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
pub(super) fn signal_color(fg: Color, bg: Color) -> Color {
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

pub(super) fn mix(a: Color, b: Color, t: f32) -> Color {
    let (Color::Rgb(r, g, bl), Color::Rgb(r2, g2, b2)) = (a, b) else {
        return a;
    };
    let channel = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color::Rgb(channel(r, r2), channel(g, g2), channel(bl, b2))
}

impl TreeHighlight {
    fn state_ink(self, status: crate::api::schema::AgentStatus) -> Color {
        self.status[usize::from(status_priority(status))]
    }
}
impl TreeHighlights {
    /// The sign at the left of a tab, as (fill, ink).
    pub(super) fn sign_of_tab(&self, is_lost: bool, palette: &Palette) -> (Color, Color) {
        match is_lost {
            true => (self.disabled_pill.0, signal_color(palette.yellow, self.disabled_pill.0)),
            false => self.remote_pill,
        }
    }

    /// A tab where nothing can be reached.
    pub(super) fn away_tab(&self, style: Style, palette: &Palette) -> Style {
        let fill = style.bg.unwrap_or(palette.panel_bg);
        let under = mix(fill, palette.panel_bg, 0.4);
        style.bg(under).fg(signal_color(palette.overlay0, under)).remove_modifier(Modifier::BOLD)
    }

    /// The chip with the name of a machine. It is quiet while the line is lost, and has its sign.
    pub(super) fn machine_mark(
        &self,
        endpoint: &ClientShellEndpoint,
        icons: &render::sidebar::SidebarIcons,
    ) -> mark::Mark {
        let is_lost = endpoint.reach() != ClientEndpointStatus::Online;
        let icon = if endpoint.endpoint_id.is_local() { &icons.local } else { &icons.remote };
        mark::Mark {
            icon: icon.clone(),
            name: endpoint.label.clone(),
            sign: mark::lost_sign(endpoint.reach()),
            colors: if is_lost { self.disabled_pill } else { self.remote_pill },
        }
    }

    /// Header row, card, preview and hover backgrounds.
    #[cfg(test)]
    pub(super) fn backgrounds(&self) -> [Color; 4] {
        [self.strip, self.card, self.selected, self.hovered].map(|c| c.row.bg.unwrap())
    }

    /// The tint of the entry that holds the input focus.
    #[cfg(test)]
    pub(super) fn active_background(&self) -> Color {
        self.active.row.bg.unwrap()
    }

    pub(super) fn refresh(&mut self, p: &Palette) {
        let selection = sidebar::workspace_selection_background(p);
        if self.inputs.as_ref() == Some(p) {
            return;
        }
        self.inputs = Some(p.clone());
        // Themes that keep the terminal's own background still name a panel color.
        let base = match p.sidebar_bg {
            Color::Rgb(..) => p.sidebar_bg,
            _ => p.panel_bg,
        };
        let raise = |amount| match (base, p.text) {
            (Color::Rgb(..), Color::Rgb(..)) => mix(base, p.text, amount),
            _ => p.sidebar_bg,
        };
        let (card, strip) = (raise(0.06), raise(0.13));
        // Preview and hover must stand out from both the header rows and the cards.
        let stands_out = |bg: Color| {
            [card, strip]
                .into_iter()
                .all(|under| contrast(bg, under).is_none_or(|ratio| ratio >= 1.12) && bg != under)
        };
        let selected = if p.selection_bg != Color::Reset || stands_out(selection) {
            selection
        } else {
            raise(0.3)
        };
        let surfaces = [p.surface1, p.surface0];
        let distinct = |bg: &Color| *bg != selected && *bg != p.active_row_bg && stands_out(*bg);
        let hover = surfaces
            .into_iter()
            .filter(distinct)
            .find(|&bg| contrast(p.text, bg).is_none_or(|ratio| ratio >= 4.5))
            .unwrap_or_else(|| match raise(0.22) {
                Color::Reset => p.surface1,
                bg => bg,
            });
        // A pill in the accent color would look like the active entry.
        let workspaces =
            [p.mauve, p.green, p.teal, p.peach].map(|c| if c == p.accent { p.blue } else { c });
        let style = |bg| {
            let status =
                [p.overlay0, p.green, p.yellow, p.teal, p.red].map(|color| signal_color(color, bg));
            TreeHighlight {
                status,
                identity: signal_color(p.blue, bg),
                workspace_inks: workspaces.map(|c| signal_color(c, bg)),
                rest: readable(p.text, bg, 4.5),
                row: Style::default().fg(readable(p.text, bg, 4.5)).bg(bg),
            }
        };
        self.normal = style(p.sidebar_bg);
        self.normal.row.bg = None;
        self.strip = style(strip);
        self.card = style(card);
        self.card.rest = signal_color(mix(self.card.rest, card, 0.25), card);
        self.selected = style(selected);
        self.hovered = style(hover);
        self.focused = style(p.active_row_bg);
        // As in the Apollo app: a light tint of the accent, on which every color stays.
        self.active = style(match (card, p.accent) {
            (Color::Rgb(..), Color::Rgb(..)) => mix(card, p.accent, 36.0 / 255.0),
            _ => p.active_row_bg,
        });
        self.bright_pills = workspaces.map(|c| (c, readable(p.fill_foreground(), c, 4.5)));
        self.dim_pills = workspaces.map(|c| {
            let fill = match base {
                Color::Rgb(..) => mix(base, c, 0.3),
                _ => p.active_row_bg,
            };
            (fill, signal_color(c, fill))
        });
        let folded = match raise(0.3) {
            Color::Reset => p.active_row_bg,
            bg => bg,
        };
        self.folded_pill = (folded, signal_color(p.text, folded));
        let off = match strip {
            Color::Reset => p.active_row_bg,
            bg => bg,
        };
        self.disabled_pill = (off, signal_color(p.overlay0, off));
        let remote = match base {
            Color::Rgb(..) => mix(base, p.blue, 0.45),
            _ => p.active_row_bg,
        };
        self.remote_pill = (remote, signal_color(p.text, remote));
        self.active_pill = (p.blue, readable(p.fill_foreground(), p.blue, 4.5));
    }
}

/// Draws a text, cut with `…` before `right`, and gives the column behind it.
pub(super) fn ledger_label(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    right: u16,
    text: &str,
    cells: u16,
    style: Style,
) -> u16 {
    if x >= right {
        return x;
    }
    if cells <= right - x {
        put_cells(buffer, x, y, right, text, style)
    } else {
        let end = put_cells(buffer, x, y, right - 1, text, style);
        put_cells(buffer, end, y, right, "…", style)
    }
}

/// The default tab caps. Only these two lean, so only they may shape a tall block.
const SLANTS: [&str; 2] = ["\u{e0ba}", "\u{e0bc}"];

/// Cells kept free on the right of a row, so slanted ends never touch the text.
fn row_pad(width: u16) -> u16 {
    if width >= 24 { 2 } else { 0 }
}

/// The tab caps, when they fit the ends of a row this wide.
fn row_caps(config: &ClientShellConfig, width: u16) -> Option<&[String; 2]> {
    config.tab_look.caps.as_ref().filter(|caps| {
        row_pad(width) > 0 && caps.iter().all(|cap| tab_look::cell_width(cap) == 1)
    })
}

pub(super) fn leans(caps: Option<&[String; 2]>) -> bool {
    caps.is_some_and(|[left, right]| [left.as_str(), right.as_str()] == SLANTS)
}

/// The edge of an agent or terminal in the color of its workspace: wide where the person is.
pub(super) fn draw_edge(buffer: &mut Buffer, rect: Rect, ink: Color, here: bool, row: Style) {
    let (edge, ink) = match row.bg {
        _ if here => ("▌", ink),
        Some(back @ Color::Rgb(..)) => ("▎", mix(back, ink, 0.6)),
        _ => ("▎", ink),
    };
    for y in rect.y..rect.bottom() {
        put_cells(buffer, rect.x, y, rect.right(), edge, row.fg(ink));
    }
}

/// Shape the two ends of an already painted pill like a tab. Without caps it stays straight.
pub(super) fn shape_ends(
    buffer: &mut Buffer,
    rect: Rect,
    fill: Color,
    behind: Color,
    caps: Option<&[String; 2]>,
) {
    let Some([left, right]) = caps else { return };
    // A fill without a color would draw the ends in the text color.
    if fill == Color::Reset || rect.width < 2 {
        return;
    }
    let outside = Style::reset().fg(fill).bg(behind);
    buffer[(rect.x, rect.y)].set_symbol(left).set_style(outside);
    buffer[(rect.right() - 1, rect.y)].set_symbol(right).set_style(outside);
}

#[path = "notebook.rs"]
pub(super) mod notebook;
use notebook::Note;
#[path = "machine_titles.rs"]
mod machine_titles;

pub(super) struct TreeView<'a> {
    pub tree: &'a tree::Tree,
    pub endpoints: &'a [ClientShellEndpoint],
    pub diagnostics: &'a machine_diagnostics::MachineDiagnostics,
    pub active: Option<&'a ClientShellSnapshot>,
    pub selecting: bool,
    pub input_to_pane: bool,
    pub reveal: bool,
    pub now: Instant,
    pub icons: &'a render::sidebar::SidebarIcons,
}
impl TreeView<'_> {
    /// The sign that the heading of the list opens a menu. Gives the column behind it.
    fn draw_list_sign(
        &self,
        buffer: &mut Buffer,
        (from, x, y, right): (u16, u16, u16, u16),
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) -> u16 {
        let style = Style::default().fg(config.palette.yellow);
        let end = put_cells(buffer, x + 1, y, right, "▾ ", style);
        if config.mouse_capture {
            hits.list_menu = Rect::new(from, y, end.saturating_sub(from), 1);
        }
        end
    }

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
            content.height.saturating_sub(3).clamp(1, 2)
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
                    "  Focused pane",
                    style.add_modifier(Modifier::BOLD),
                );
            }
            if let Some(f) = focus {
                let colors = tree.highlights.card;
                let rect = Rect::new(content.x, content.y + 1, content.width, pin_height);
                buffer.set_style(rect, colors.row);
                let x = (rect.x + 3).min(rect.right());
                let right = (rect.right() - row_pad(rect.width)).max(x);
                let name = match f.terminal {
                    Some(_) => format!("{} · {}", f.workspace_label, f.name),
                    None => f.name.clone(),
                };
                Note {
                    cli: f.cli,
                    name: &name,
                    prefix: "",
                    place: &f.workspace_label,
                    status: f.status,
                    age: f.age,
                    terminal: f.terminal.as_ref(),
                    ..Note::default()
                }
                .draw(
                    buffer,
                    Rect::new(x, rect.y, right.saturating_sub(x), rect.height),
                    colors,
                    config,
                    self.now,
                    &mut hits.tree_age_deadline,
                );
                if let Some(bg) = colors.row.bg {
                    buffer.set_style(rect, Style::default().bg(bg));
                }
                if let Some(ink) = f.workspace_ink {
                    draw_edge(buffer, rect, colors.workspace_inks[ink], true, colors.row);
                }
            } else {
                put_cells(
                    buffer,
                    content.x,
                    content.y + 1,
                    content.right(),
                    "  No active pane",
                    secondary,
                );
            }
        }
        let by_space = tree.roster.spaces.as_ref().filter(|_| index);
        let title = if by_space.is_some() && !tree.roster.flat {
            "  Workspaces"
        } else if index {
            "  Agents"
        } else if self.endpoints.len() > 1 || self.active.is_none() {
            "  machines"
        } else {
            "  workspaces"
        };
        let text_right = content.right() - row_pad(content.width);
        // A title that names its machine follows the scroll position; it is drawn below.
        let titled = index && tree.roster.title_at(usize::MAX).is_some();
        let title_end = put_cells(
            buffer,
            content.x,
            heading_y,
            content.right(),
            if titled { "" } else { title },
            style.add_modifier(Modifier::BOLD),
        );
        let title_end = match index && !titled {
            true => self.draw_list_sign(buffer, (content.x, title_end, heading_y, text_right), config, hits),
            false => title_end,
        };
        let custom = self.active.and_then(|s| s.agent_view_label.as_deref());
        let order = custom.unwrap_or(match config.agent_panel_sort {
            crate::config::AgentPanelSortConfig::Spaces => "in order",
            crate::config::AgentPanelSortConfig::Priority => "priority",
        });
        let mut sort = Rect::default();
        let mut title_right = text_right;
        if index {
            let label = if tree.pin.is_some() {
                "All workspaces".to_owned()
            } else if titled {
                String::new()
            } else if let Some(spaces) = by_space {
                let agents = tree.roster.agents;
                (if tree.roster.flat { agents } else { spaces.len() }).to_string()
            } else {
                format!("{} live", tree.roster.agents)
            };
            let room = Rect::new(title_end, heading_y, text_right.saturating_sub(title_end), 1);
            title_right = title_right.min(room.right() - display_width(&label).min(room.width));
            put_right_text(buffer, room, heading_y, &label, secondary);
            if tree.pin.is_some() && config.mouse_capture {
                let width = display_width(&label).min(room.width);
                hits.clear_workspace_pin = Rect::new(room.right() - width, heading_y, width, 1);
            }
        } else {
            let width = display_width(order)
                .min(text_right.saturating_sub(title_end.saturating_add(1)));
            sort = Rect::new(text_right - width, heading_y, width, 1);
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
        let heading = |buffer: &mut Buffer, hits: &mut ShellHitMap, scroll: usize| {
            if !titled {
                return;
            }
            let pinned = tree.pin.is_some();
            // Leave one cell before the button that ends the pin.
            let right = title_right.saturating_sub(u16::from(pinned)).max(content.x);
            let rect = Rect::new(content.x, heading_y, content.width, 1);
            if let Some(title) = tree.roster.title_at(scroll) {
                self.draw_machine_title(buffer, rect, right, (title, !pinned), config, hits);
                return;
            }
            let bold = style.add_modifier(Modifier::BOLD);
            let end = put_cells(buffer, content.x, heading_y, right, title, bold);
            if !pinned {
                let room = Rect::new(end, heading_y, right.saturating_sub(end), 1);
                put_right_text(buffer, room, heading_y, "0 live", secondary);
            }
        };
        if body.is_empty() {
            heading(buffer, hits, 0);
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
        heading(buffer, hits, *scroll);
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
                    RosterEntry::Space(at) => &tree.roster.spaces.as_ref().expect("headings")[*at],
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
            let entry = matches!(row.kind, RowKind::Agent { .. } | RowKind::Terminal { .. });
            let active = entry && row.focused;
            let focused = !index && row.focused;
            let highlight = if selected || previewed {
                tree.highlights.selected
            } else if active {
                tree.highlights.active
            } else if hover {
                tree.highlights.hovered
            } else if matches!(row.kind, RowKind::Workspace { .. }) {
                tree.highlights.strip
            } else if entry || matches!(row.kind, RowKind::DetachedAgent { .. }) {
                tree.highlights.card
            } else if focused && !(self.selecting && palette.selection_bg == Color::Reset) {
                tree.highlights.focused
            } else {
                tree.highlights.normal
            };
            let style = style.patch(highlight.row);
            let secondary = if selected || previewed || hover || active {
                style
            } else {
                secondary.fg(signal_color(
                    palette.subtext0,
                    highlight.row.bg.unwrap_or(palette.sidebar_bg),
                ))
            };
            let banded = row.workspace_ink.is_some();
            let header = banded && matches!(row.kind, RowKind::Workspace { .. });
            let item = banded && entry;
            let indent = match &row.kind {
                RowKind::Workspace { indented: true, .. } => 2,
                _ => 0,
            };
            // Columns: pill end or edge 0, preview/select marker 1, folder 2, item text 3.
            let x = if header {
                rect.x + 2 + indent
            } else if item {
                rect.x + 3
            } else {
                rect.x + 3 + if index { 0 } else { row.depth }
            }
            .min(rect.right());
            let caps = row_caps(config, rect.width);
            let right = if matches!(row.kind, RowKind::Machine { .. }) {
                rect.right()
            } else {
                (rect.right() - row_pad(rect.width)).max(x)
            };
            let mut pill = None;
            let marker_x = rect.x + indent + u16::from(banded);
            put_cells(
                buffer,
                marker_x,
                rect.y,
                right,
                if selected || previewed { ">" } else { " " },
                style,
            );
            if selected {
                hits.tree_selected = Some(row.id.clone());
            }
            match &row.kind {
                RowKind::Machine {
                    index: endpoint_index,
                    count,
                } => {
                    let e = &self.endpoints[*endpoint_index];
                    let marker = selected || previewed;
                    self.draw_machine_row(
                        buffer,
                        rect,
                        (e, row.folded),
                        highlight,
                        marker,
                        config,
                        hits,
                    );
                    let (count, status) = tree
                        .roster
                        .scoped_summary
                        .filter(|_| index)
                        .unwrap_or((*count, row.status));
                    let detail = (rect.x + 4).min(right);
                    if rect.height > 1 && row.folded == Some(true) {
                        let mut summary =
                            format!("{count} agent{}", if count == 1 { "" } else { "s" });
                        let word = notebook::status_word(status);
                        if !word.is_empty() {
                            summary = format!("{summary} · {word}");
                        }
                        let ink = secondary.fg(highlight.state_ink(status));
                        put_cells(buffer, detail, rect.y + 1, right, &summary, ink);
                    }
                    if rect.height > 1 && e.status == ClientEndpointStatus::Reconnecting {
                        put_cells(buffer, detail, rect.y + 1, right, "no live agent data", secondary);
                    }
                }
                RowKind::Workspace {
                    group,
                    indented,
                    count,
                    git,
                } => {
                    let folder = config.sidebar_icons.folder(row.folded == Some(true));
                    let folder_end = put_cells(buffer, x, rect.y, right, folder, style);
                    let toggle = Rect::new(x, rect.y, folder_end - x, 1);
                    let x = if folder_end > x {
                        put_cells(buffer, folder_end, rect.y, right, " ", style)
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
                        let summary = notebook::folded_summary(count, status);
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
                    if let Some(ink) = row.workspace_ink {
                        let colors = if row.folded == Some(true) && !row.focused {
                            tree.highlights.folded_pill
                        } else if row.focused && (!index || tree.roster.leads_to_focus(i)) {
                            tree.highlights.bright_pills[ink]
                        } else {
                            tree.highlights.dim_pills[ink]
                        };
                        // One blank cell, and one end when it has a shape, follow the name.
                        // The pill never reaches the branch or the summary.
                        let limit = end;
                        let tail = 1 + u16::from(caps.is_some());
                        end = end.saturating_sub(tail).max(x);
                        let left = rect.x + indent;
                        let pill_end = (x.saturating_add(name_width).min(end) + tail).min(limit);
                        if pill_end > left {
                            pill = Some((Rect::new(left, rect.y, pill_end - left, 1), colors));
                        }
                    }
                    ledger_label(
                        buffer,
                        x,
                        rect.y,
                        end,
                        name,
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
                    if config.mouse_capture && row.folded.is_some() && !toggle.is_empty() {
                        hits.tree_toggles.push((toggle, row.id.clone()));
                    }
                }
                RowKind::Agent {
                    below,
                    age,
                    cli,
                    place,
                } => {
                    let mut colors = highlight;
                    colors.row = style;
                    let x = notebook::draw_below(buffer, (x, rect.y, right), *below, colors);
                    Note {
                        cli: *cli,
                        name: &row.label,
                        prefix: "",
                        place,
                        status: Some(row.status),
                        age: *age,
                        ..Note::default()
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
                RowKind::Terminal { detail } => {
                    let mut colors = highlight;
                    colors.row = style;
                    Note {
                        name: &row.label,
                        terminal: Some(detail),
                        ..Note::default()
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
                    workspace,
                    cli,
                    age,
                } => {
                    let prefix = put_cells(buffer, x, rect.y, right, "bg ", secondary);
                    let mut colors = highlight;
                    colors.row = style;
                    Note {
                        cli: *cli,
                        name: &row.label,
                        prefix: "",
                        place: workspace,
                        status: Some(row.status),
                        age: *age,
                        ..Note::default()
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
            // A machine row has painted its own background, under its pill.
            let machine = matches!(row.kind, RowKind::Machine { .. });
            if let Some(bg) = highlight.row.bg.filter(|_| !machine) {
                buffer.set_style(rect, Style::default().bg(bg));
            }
            let behind = highlight.row.bg.unwrap_or(palette.sidebar_bg);
            if let Some((rect, (fill, ink))) = pill {
                buffer.set_style(rect, Style::default().fg(ink).bg(fill));
                shape_ends(buffer, rect, fill, behind, caps);
            }
            if let Some(ink) = row.workspace_ink.filter(|_| item) {
                let ink = highlight.workspace_inks[ink];
                draw_edge(buffer, rect, ink, row.focused, highlight.row);
            }
            hits.tree_rows.push((rect, row.id.clone()));
        }
    }
}

#[cfg(test)]
mod highlight_tests {
    use super::*;

    #[test]
    fn every_built_in_theme_keeps_the_cards_pills_and_active_entry_readable() {
        for &name in crate::config::THEME_NAMES {
            let palette = Palette::from_name(name).unwrap();
            if !matches!(palette.panel_bg, Color::Rgb(..)) {
                continue;
            }
            let mut highlights = TreeHighlights::default();
            highlights.refresh(&palette);
            let bg = |colors: TreeHighlight| colors.row.bg.unwrap_or(palette.panel_bg);
            let (card, strip) = (bg(highlights.card), bg(highlights.strip));
            for (state, colors) in [
                ("strip", highlights.strip),
                ("card", highlights.card),
                ("selected", highlights.selected),
                ("hovered", highlights.hovered),
                ("focused", highlights.focused),
                ("active", highlights.active),
            ] {
                let bg = bg(colors);
                let brands = crate::detect::Agent::ALL
                    .map(|cli| notebook::brand_color(cli).unwrap_or(palette.text));
                let icons = brands.map(|brand| signal_color(brand, bg));
                let inks = colors.workspace_inks.into_iter().chain(icons);
                for ink in inks.chain(colors.status).chain([colors.rest]).chain(colors.row.fg) {
                    let ratio = contrast(ink, bg).unwrap();
                    assert!(ratio >= 4.5, "{name}/{state}: {ink:?} on {bg:?} is {ratio:.1}");
                }
            }
            let pills = highlights.bright_pills.into_iter().chain(highlights.dim_pills);
            let machines = [highlights.remote_pill, highlights.disabled_pill];
            for (fill, ink) in pills.chain([highlights.folded_pill]).chain(machines) {
                let ratio = contrast(ink, fill).unwrap();
                assert!(ratio >= 4.5, "{name}: pill {ink:?} on {fill:?} is {ratio:.1}");
            }
            for slot in 0..4 {
                assert_ne!(highlights.bright_pills[slot].0, palette.accent, "{name}: {slot}");
                assert_ne!(highlights.bright_pills[slot].0, highlights.dim_pills[slot].0);
            }
            // The three layers and both pointers are told apart by their backgrounds.
            let layers = [card, strip, bg(highlights.hovered), bg(highlights.active)];
            for (at, layer) in layers.iter().enumerate() {
                assert!(!layers[..at].contains(layer), "{name}: {layers:?}");
            }
            for under in [card, strip] {
                assert_ne!(bg(highlights.selected), under, "{name}");
                assert!(contrast(bg(highlights.hovered), under).unwrap() >= 1.1, "{name}");
            }
        }
    }

    #[test]
    fn colors_follow_every_part_of_the_palette() {
        let mut palette = Palette::catppuccin();
        palette.accent_fg = Some(Color::Rgb(0, 0, 0));
        let mut highlights = TreeHighlights::default();
        highlights.refresh(&palette);
        let before = highlights.backgrounds();
        palette.panel_bg = Color::Rgb(0, 60, 0);
        highlights.refresh(&palette);
        assert_ne!(highlights.backgrounds()[0], before[0], "a new panel color");
        let before = highlights.backgrounds();
        palette.selection_bg = Color::Rgb(90, 0, 0);
        highlights.refresh(&palette);
        assert_ne!(highlights.backgrounds()[2], before[2], "a new selection color");
    }

    #[test]
    fn a_theme_without_known_colors_gets_no_text_colored_ends() {
        let palette = Palette::terminal();
        let mut highlights = TreeHighlights::default();
        highlights.refresh(&palette);
        for (fill, _) in [highlights.disabled_pill, highlights.remote_pill, highlights.folded_pill] {
            assert_ne!(fill, Color::Reset);
        }
        let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 1));
        let caps = SLANTS.map(str::to_owned);
        shape_ends(&mut buffer, Rect::new(0, 0, 8, 1), Color::Reset, Color::Black, Some(&caps));
        assert_eq!(buffer[(0, 0)].symbol(), " ");
    }

    #[test]
    fn a_pill_is_shaped_like_a_tab_and_stays_inside_its_cells() {
        let caps = |left: &str, right: &str| [left.to_owned(), right.to_owned()];
        let draw = |width: u16, caps: Option<&[String; 2]>| {
            let mut buffer = Buffer::empty(Rect::new(0, 0, 10, 1));
            put_cells(&mut buffer, 1, 0, 1 + width, "xxxxxxxx", Style::default());
            shape_ends(&mut buffer, Rect::new(1, 0, width, 1), Color::Yellow, Color::Black, caps);
            (0..10).map(|x| buffer[(x, 0)].symbol()).collect::<String>()
        };
        let [l, r] = SLANTS;
        assert_eq!(draw(8, Some(&caps(l, r))), format!(" {l}xxxxxx{r} "));
        assert_eq!(draw(8, Some(&caps("(", ")"))), " (xxxxxx) ");
        assert_eq!(draw(8, None), " xxxxxxxx ");
        assert_eq!(draw(1, Some(&caps(l, r))), " x        ", "too narrow");
    }

    #[test]
    fn an_edge_has_the_color_of_the_workspace_and_is_wider_where_you_are() {
        let row = Style::default().bg(Color::Rgb(0, 0, 0)).fg(Color::Rgb(9, 9, 9));
        let draw = |ink: Color, here: bool, row: Style| {
            let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 2));
            draw_edge(&mut buffer, Rect::new(0, 0, 4, 2), ink, here, row);
            assert_eq!(buffer[(0, 0)], buffer[(0, 1)], "both lines");
            assert_eq!(buffer[(1, 0)].symbol(), " ");
            (buffer[(0, 0)].symbol().to_owned(), buffer[(0, 0)].fg)
        };
        let green = Color::Rgb(0, 200, 0);
        assert_eq!(draw(green, true, row), ("▌".into(), green));
        assert_eq!(draw(green, false, row), ("▎".into(), Color::Rgb(0, 120, 0)));
        assert_eq!(draw(Color::Green, false, Style::default()).1, Color::Green, "a theme without known colors");
    }
}
