use super::*;

#[path = "../shell/overlays.rs"]
mod overlays;
#[path = "../shell/sidebar.rs"]
pub(in crate::client::shell) mod sidebar;
#[path = "../shell/tabs.rs"]
mod tabs;

#[cfg(test)]
pub(in crate::client::shell) use overlays::help_lines;

pub(super) use super::agent_sidebar::render_agent_panel;
pub(super) use super::aggregate_navigation::navigator_rows as client_navigator_rows;
pub(super) use overlays::{
    render_client_overlay, render_command_palette, render_context_menu, render_global_menu,
    render_machine_overlay, render_start_agent_overlay,
    render_rename_overlay,
};
pub(super) use sidebar::{render_collapsed_sidebar, render_sidebar, workspace_entries};
pub(super) use tabs::{render_tab_bar, tab_bar_status_widths};

pub(in crate::client::shell) fn render_sidebar_background(
    buffer: &mut Buffer,
    area: Rect,
    palette: &Palette,
    right: bool,
) -> (Rect, Rect) {
    if area.is_empty() {
        return (Rect::default(), Rect::default());
    }
    buffer.set_style(area, Style::default().bg(palette.sidebar_bg));
    let separator_x = if right { area.x } else { area.right() - 1 };
    for y in area.y..area.bottom() {
        if let Some(cell) = buffer.cell_mut((separator_x, y)) {
            cell.set_symbol("│");
            cell.set_style(Style::default().fg(palette.surface_dim));
        }
    }
    let content = Rect::new(
        area.x + u16::from(right),
        area.y,
        area.width - 1,
        area.height,
    );
    (content, Rect::new(separator_x, area.y, 1, area.height))
}

pub(super) fn render_mode_bar(
    buffer: &mut Buffer,
    pane_area: Rect,
    mode: ClientShellMode,
    control_mode_used: bool,
    copy_mode: Option<&ClientCopyModeState>,
    endpoint_error: Option<&str>,
    update_available: bool,
    config: &ClientShellConfig,
    tree_selector: bool,
) -> Option<Rect> {
    let (keybinds, palette) = (&config.keybinds, &config.palette);
    if (mode == ClientShellMode::Terminal && endpoint_error.is_none()) || pane_area.is_empty() {
        return None;
    }

    let bar = Rect::new(
        pane_area.x,
        pane_area.y + pane_area.height.saturating_sub(1),
        pane_area.width,
        1,
    );
    let control = (mode == ClientShellMode::Prefix && endpoint_error.is_none())
        .then(|| super::pills::ControlLook::new(palette));
    let base = control.map_or(
        Style::default().fg(palette.overlay0).bg(palette.panel_bg),
        |control| control.row(),
    );
    for x in bar.x..bar.x + bar.width {
        buffer[(x, bar.y)].set_symbol(" ").set_style(base);
    }

    let key = control
        .map_or(
            Style::default().fg(palette.accent).bg(palette.panel_bg),
            |control| control.row(),
        )
        .add_modifier(Modifier::BOLD);
    let mode_style = Style::default()
        .fg(match palette.panel_bg {
            ratatui::style::Color::Reset => palette.surface_dim,
            color => color,
        })
        .bg(match mode {
            ClientShellMode::Resize => palette.mauve,
            ClientShellMode::Prefix => palette.red,
            _ => palette.accent,
        })
        .add_modifier(Modifier::BOLD);
    let prefix = keybinds.primary_prefix_label();
    let prefix_rhs = |bindings: &crate::config::ActionKeybinds| {
        bindings
            .prefix_rhs_label()
            .unwrap_or_else(|| "unset".to_owned())
    };

    let mut segments = Vec::<(String, Style)>::new();
    if let Some(error) = endpoint_error {
        segments.extend([
            (" ERROR ".to_owned(), mode_style),
            (format!(" {error}"), base),
        ]);
    } else {
        match mode {
            ClientShellMode::Prefix => {
                segments.extend([
                    (
                        format!(" {} ", super::pills::CONTROL_MODE),
                        control.map_or(mode_style, |control| control.label()),
                    ),
                    (" ".to_owned(), base),
                    ("esc".to_owned(), key),
                    (format!(" {}  ", crate::input::NORMAL_MODE), base),
                ]);
                if !control_mode_used {
                    let send = format!(" send {prefix}  ");
                    segments.extend([(prefix, key), (send, base)]);
                }
                use crate::input::KeybindAction::{Help, WorkspacePicker};
                let keys = &keybinds.keybinds;
                for (action, bindings, name) in [
                    (WorkspacePicker, &keys.workspace_picker, " workspace nav  "),
                    (Help, &keys.help, " all keys"),
                ] {
                    if let Some(shown) = config.control_key(action, bindings) {
                        segments.extend([(shown, key), (name.to_owned(), base)]);
                    }
                }
            }
            ClientShellMode::Navigate if tree_selector => {
                segments.extend([
                    (" TREE ".into(), mode_style),
                    (" ↑/↓".into(), key),
                    (" select  ".into(), base),
                    ("←/→".into(), key),
                    (" fold/expand  ".into(), base),
                    ("enter".into(), key),
                    (" focus  esc back".into(), base),
                ]);
            }
            ClientShellMode::Navigate => {
                segments.extend([
                    (" NAVIGATE ".to_owned(), mode_style),
                    (" esc back  ".to_owned(), base),
                    ("↑/↓".to_owned(), key),
                    (" workspace  ".to_owned(), base),
                    ("tab".to_owned(), key),
                    (" pane  ".to_owned(), base),
                    (prefix_rhs(&keybinds.keybinds.help), key),
                    (" keybinds".to_owned(), base),
                ]);
            }
            ClientShellMode::Resize => {
                segments.extend([
                    (" RESIZE ".to_owned(), mode_style),
                    ("  ".to_owned(), base),
                    ("h/l".to_owned(), key),
                    (" width  ".to_owned(), base),
                    ("j/k".to_owned(), key),
                    (" height  ".to_owned(), base),
                    ("esc".to_owned(), key),
                    (" done".to_owned(), base),
                ]);
            }
            ClientShellMode::Copy => {
                let copy_mode = copy_mode?;
                if let Some(prompt) = copy_mode.search_prompt.as_ref() {
                    let marker = match prompt.direction {
                        crate::api::schema::PaneCopySearchDirection::Forward => "/",
                        crate::api::schema::PaneCopySearchDirection::Backward => "?",
                    };
                    buffer.set_stringn(bar.x, bar.y, " COPY ", usize::from(bar.width), mode_style);
                    let prefix = 8.min(bar.width);
                    if bar.width >= 8 {
                        buffer.set_string(bar.x + 7, bar.y, marker, key);
                    }
                    let footer = "  enter search  esc cancel";
                    let footer_width = if bar.width >= 50 {
                        footer.len() as u16
                    } else {
                        0
                    };
                    let field = Rect::new(
                        bar.x + prefix,
                        bar.y,
                        bar.width.saturating_sub(prefix + footer_width),
                        1,
                    );
                    if let Some(cursor) = text_editor::render(
                        buffer,
                        field,
                        &prompt.query,
                        Style::default().fg(palette.text).bg(palette.panel_bg),
                    ) {
                        buffer[(cursor.x, cursor.y)]
                            .set_style(Style::default().fg(palette.panel_bg).bg(palette.text));
                    }
                    if footer_width > 0 {
                        buffer.set_string(bar.right() - footer_width, bar.y, footer, base);
                    }
                    return Some(bar);
                } else {
                    let select = if copy_mode.selection.is_some() {
                        "selecting"
                    } else {
                        "select"
                    };
                    let match_status = copy_mode
                        .search_current_global
                        .map(|current| format!(" {}/{}", current + 1, copy_mode.search_total))
                        .or_else(|| (!copy_mode.search_query.is_empty()).then(|| " 0/0".to_owned()))
                        .unwrap_or_default();
                    let (exit_keys, exit_label) =
                        if copy_mode.search_query.is_empty() && copy_mode.selection.is_none() {
                            ("q/esc", " exit")
                        } else {
                            ("esc", " clear  q exit")
                        };
                    segments.extend([
                        (" COPY ".to_owned(), mode_style),
                        (" ".to_owned(), base),
                        ("h/j/k/l w/b/e { }".to_owned(), key),
                        (" move  ".to_owned(), base),
                        ("/ ?".to_owned(), key),
                        (" search  ".to_owned(), base),
                        ("n/N".to_owned(), key),
                        (format!(" repeat{match_status}  "), base),
                        ("v/space".to_owned(), key),
                        (format!(" {select}  "), base),
                        ("y/enter".to_owned(), key),
                        (" copy  ".to_owned(), base),
                    ]);
                    if config.apollo_ui {
                        segments.extend([("o".to_owned(), key), (" open link  ".to_owned(), base)]);
                    }
                    segments.extend([(exit_keys.to_owned(), key), (exit_label.to_owned(), base)]);
                }
            }
            ClientShellMode::Terminal => unreachable!(),
        }
    }

    let mut x = bar.x;
    let end = bar.x + bar.width;
    for (text, style) in segments {
        if x >= end {
            break;
        }
        let remaining = end - x;
        buffer.set_stringn(x, bar.y, &text, usize::from(remaining), style);
        x = x.saturating_add(
            u16::try_from(UnicodeWidthStr::width(text.as_str()))
                .unwrap_or(u16::MAX)
                .min(remaining),
        );
    }
    if update_available && mode == ClientShellMode::Navigate {
        let width = 13.min(bar.width);
        let area = Rect::new(bar.right().saturating_sub(width), bar.y, width, 1);
        buffer.set_style(area, Style::default().bg(palette.panel_bg));
        put_right_text(
            buffer,
            area,
            area.y,
            " update ready",
            Style::default()
                .fg(palette.accent)
                .bg(palette.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
    }
    Some(bar)
}

pub(super) struct ShellRenderState<'a> {
    pub(super) tree: &'a tree::Tree,
    pub(super) tree_selector: bool,
    pub(super) input_to_pane: bool,
    pub(super) now: std::time::Instant,
    pub(super) machine_diagnostics: &'a super::machine_diagnostics::MachineDiagnostics,
    pub(super) endpoints: &'a [ClientShellEndpoint],
    pub(super) active_endpoint_id: &'a ClientEndpointId,
    pub(super) collapsed_endpoints: &'a HashSet<ClientEndpointId>,
    pub(super) collapsed_groups: &'a HashSet<String>,
    pub(super) remote_collapsed_groups: &'a HashMap<ClientEndpointId, HashSet<String>>,
    pub(super) workspace_scroll: &'a mut usize,
    pub(super) agent_scroll: &'a mut usize,
    pub(super) tab_scroll: &'a mut usize,
    pub(super) reveal_focused_workspace: &'a mut bool,
    pub(super) reveal_focused_tab: &'a mut bool,
    pub(super) sidebar_collapsed: bool,
    pub(super) sidebar_section_split: f32,
    pub(super) tab_drag_insert_index: Option<usize>,
    pub(super) selected_workspace_id: Option<&'a WorkspaceNavigationTarget>,
    pub(super) reveal_navigation_workspace: &'a mut bool,
    pub(super) dragged_workspace_id: Option<&'a str>,
    pub(super) workspace_drop_indicator_row: Option<u16>,
    /// What the apollo pills read.
    pub(super) pills: super::pills::PillContext<'a>,
}

impl ShellRenderState<'_> {
    pub(super) fn draw_tree(
        &mut self,
        buffer: &mut Buffer,
        area: Rect,
        snapshot: Option<&ClientShellSnapshot>,
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) {
        let reveal = area.height > 2
            && (std::mem::take(self.reveal_navigation_workspace)
                | std::mem::take(self.reveal_focused_workspace));
        tree_render::TreeView {
            tree: self.tree,
            endpoints: self.endpoints,
            diagnostics: self.machine_diagnostics,
            active: snapshot,
            selecting: self.tree_selector,
            input_to_pane: self.input_to_pane,
            reveal,
            now: self.now,
        }
        .draw(buffer, area, config, self.workspace_scroll, hits);
        if let Some(y) = self
            .workspace_drop_indicator_row
            .filter(|y| *y >= hits.workspace_body.y && *y < hits.workspace_body.bottom())
        {
            let body = hits.workspace_body;
            put_text(
                buffer,
                body.x,
                y,
                body.width,
                &"─".repeat(usize::from(body.width)),
                Style::default().fg(config.palette.accent),
            );
        }
    }
}
/// What the only machine told besides its snapshot.
pub(super) fn first_facts(
    endpoints: &[ClientShellEndpoint],
) -> Option<&crate::protocol::endpoint::SessionFacts> {
    endpoints.first()?.facts.as_deref()
}

pub(super) fn render_shell(
    buffer: &mut Buffer,
    layout: ClientShellLayout,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    mut state: ShellRenderState<'_>,
) -> ShellHitMap {
    let mut hits = ShellHitMap::default();
    if layout.mobile_header.height > 0 {
        super::mobile::render_mobile_header(
            buffer,
            layout.mobile_header,
            snapshot,
            config,
            &mut hits,
        );
    }
    if layout.sidebar.width > 0 {
        if config.apollo_ui && !state.sidebar_collapsed {
            state.draw_tree(buffer, layout.sidebar, Some(snapshot), config, &mut hits);
        } else if state.endpoints.len() > 1 {
            if state.sidebar_collapsed {
                super::endpoint_sidebar::render_collapsed(
                    buffer,
                    layout.sidebar,
                    config,
                    &mut state,
                    &mut hits,
                );
            } else {
                super::endpoint_sidebar::render_expanded(
                    buffer,
                    layout.sidebar,
                    config.sidebar_right,
                    Some(snapshot),
                    config,
                    &mut state,
                    &mut hits,
                );
            }
        } else if state.sidebar_collapsed {
            render_collapsed_sidebar(
                buffer,
                layout.sidebar,
                (snapshot, first_facts(state.endpoints)),
                config,
                state
                    .selected_workspace_id
                    .map(|target| target.workspace_id.as_str()),
                &mut hits,
            );
        } else {
            render_sidebar(
                buffer,
                layout.sidebar,
                snapshot,
                config,
                &mut state,
                &mut hits,
            );
        }
    }
    if layout.tab_bar.height > 0 {
        render_tab_bar(
            buffer,
            layout.tab_bar,
            snapshot,
            config,
            state.tab_scroll,
            state.reveal_focused_tab,
            state.tab_drag_insert_index,
            &state.pills,
            &mut hits,
        );
    }
    if !config.mouse_capture {
        hits.sidebar_divider = Rect::default();
        hits.sidebar_section_divider = Rect::default();
        hits.workspace_scrollbar = Rect::default();
        hits.agent_scrollbar = Rect::default();
        hits.agent_sort_toggle = Rect::default();
        hits.new_workspace = Rect::default();
        hits.machines.clear();
        hits.workspaces.clear();
        hits.agents.clear();
        hits.endpoint_agents.clear();
        hits.detached_agents.clear();
        hits.tab_scroll_left = Rect::default();
        hits.tab_scroll_right = Rect::default();
        hits.new_tab = Rect::default();
        hits.pane_splits.clear();
    }
    hits
}

pub(super) fn put_right_text(buffer: &mut Buffer, area: Rect, y: u16, text: &str, style: Style) {
    let width = display_width(text).min(area.width);
    put_text(
        buffer,
        area.right().saturating_sub(width),
        y,
        width,
        text,
        style,
    );
}

pub(super) fn put_segment(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    right: u16,
    text: &str,
    style: Style,
) -> u16 {
    let width = display_width(text).min(right.saturating_sub(x));
    put_text(buffer, x, y, width, text, style);
    x.saturating_add(width)
}

/// apollo's drawer: one grapheme at a time, by the widths layout measured
/// ([`super::tab_look::cell_width`]), so a laid-out cell is never lost. A
/// control grapheme (a TAB) draws as one space, as layout counts it.
pub(super) fn put_cells(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    right: u16,
    text: &str,
    style: Style,
) -> u16 {
    use unicode_segmentation::UnicodeSegmentation;
    let right = right.min(buffer.area.right());
    let mut cursor = x;
    if y >= buffer.area.bottom() {
        return cursor;
    }
    for grapheme in text.graphemes(true) {
        let (symbol, cells) = if grapheme.contains(char::is_control) {
            (" ", 1)
        } else {
            (grapheme, super::tab_look::cell_width(grapheme))
        };
        if cells == 0 {
            continue;
        }
        if cursor.saturating_add(cells) > right {
            break;
        }
        buffer.set_stringn(cursor, y, symbol, usize::from(cells), style);
        cursor = cursor.saturating_add(cells);
    }
    cursor
}

pub(super) fn put_text(buffer: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) {
    if width == 0 || y >= buffer.area.bottom() || x >= buffer.area.right() {
        return;
    }
    buffer.set_stringn(x, y, text, width as usize, style);
}

pub(super) fn display_width(text: &str) -> u16 {
    UnicodeWidthStr::width(text).min(u16::MAX as usize) as u16
}
