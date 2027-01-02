//! Machine names in the sidebar: section titles, machine rows, and the one row
//! for the machines that have nothing to list.
use super::*;
use tree::MachineTitle;

/// What a machine reports about its connection: a mark, a word, and their color.
/// The local machine has nothing to report while it is online.
fn signal(
    endpoint: &ClientShellEndpoint,
    diagnostics: &machine_diagnostics::MachineDiagnostics,
    palette: &Palette,
) -> (&'static str, &'static str, Color) {
    let (glyph, word, color) = endpoints::endpoint_status_presentation(endpoint.reach(), palette);
    if diagnostics.required_for(endpoint) {
        return ("!", "auth", color);
    }
    match endpoint.reach() {
        ClientEndpointStatus::Attention => ("!", "error", color),
        ClientEndpointStatus::Online if endpoint.endpoint_id.is_local() => ("", "", color),
        ClientEndpointStatus::Online => (glyph, "", color),
        ClientEndpointStatus::Disabled => ("", "off", color),
        _ => (glyph, word, color),
    }
}

fn joined(glyph: &str, word: &str) -> String {
    let gap = if glyph.is_empty() || word.is_empty() { "" } else { " " };
    format!("{glyph}{gap}{word}")
}

impl TreeView<'_> {
    /// A machine name in a pill that starts at `x`: its icon, or the way to unfold it.
    /// Returns the pill, the cells that fold the machine, and those with the sign of a lost line.
    fn draw_machine_pill(
        &self,
        buffer: &mut Buffer,
        (x, y, right): (u16, u16, u16),
        (endpoint, folded): (&ClientShellEndpoint, Option<bool>),
        (behind, hover): (Color, bool),
        config: &ClientShellConfig,
        caps: Option<&[String; 2]>,
        says_lost: bool,
    ) -> [Rect; 3] {
        let highlights = &self.tree.highlights;
        let local = endpoint.endpoint_id.is_local();
        // Where a person is stands out, as the heading of that workspace does.
        let active = self.endpoints.len() > 1
            && self.tree.focus.as_ref().is_some_and(|focus| focus.id.target.endpoint() == &endpoint.endpoint_id);
        let sign = if says_lost { mark::lost_sign(endpoint.reach()) } else { "" };
        let is_off = endpoint.status == ClientEndpointStatus::Disabled;
        let (fill, ink) = if !sign.is_empty() || is_off {
            highlights.disabled_pill
        } else if hover {
            let hovered = highlights.hovered.row;
            (hovered.bg.unwrap_or(behind), hovered.fg.unwrap_or(config.palette.text))
        } else if active {
            highlights.active_pill
        } else if local {
            highlights.folded_pill
        } else {
            highlights.remote_pill
        };
        let style = Style::default().fg(ink).bg(fill);
        let icon_x = put_cells(buffer, x, y, right, "  ", style);
        let icon = config.sidebar_icons.machine(local, folded == Some(true));
        let icon_end = put_cells(buffer, icon_x, y, right, icon, style);
        let toggle = Rect::new(icon_x, y, icon_end - icon_x, 1);
        let name_x = if icon_end > icon_x {
            put_cells(buffer, icon_end, y, right, " ", style)
        } else {
            icon_x
        };
        // One blank cell and one end after the name, and the sign of a lost line before them.
        let behind_name = if sign.is_empty() { 0 } else { display_width(sign) + 1 };
        let limit = right.saturating_sub(2 + behind_name).max(name_x);
        let name = endpoint.label.as_str();
        let width = display_width(name);
        ledger_label(buffer, name_x, y, limit, name, width, style.add_modifier(Modifier::BOLD));
        let name_end = name_x.saturating_add(width).min(limit);
        let end = (name_end + behind_name + 2).min(right.max(x));
        let pill = Rect::new(x, y, end - x, 1);
        buffer.set_style(pill, style);
        let mut badge = Rect::default();
        if behind_name > 0 && name_end + behind_name < end {
            let (_, _, color) = signal(endpoint, self.diagnostics, &config.palette);
            let bold = style.fg(signal_color(color, fill)).add_modifier(Modifier::BOLD);
            let bold = self.diagnostics.badge_style(endpoint, &config.palette, bold);
            badge = Rect::new(name_end + 1, y, behind_name - 1, 1);
            put_cells(buffer, badge.x, y, badge.right(), sign, bold);
        }
        shape_ends(buffer, pill, fill, behind, caps);
        let toggle = if folded.is_some() { toggle } else { Rect::default() };
        [pill, toggle, badge]
    }

    /// `Agents` or `Terminals`, the machine, and how many entries it has there.
    pub(super) fn draw_machine_title(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        right: u16,
        (title, show_count): (MachineTitle, bool),
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) {
        let palette = &config.palette;
        let row = &self.tree.rows[title.machine];
        let RowKind::Machine { index, count } = row.kind else {
            return;
        };
        let endpoint = &self.endpoints[index];
        let word = if title.terminals { "  Terminals " } else { "  Agents " };
        let style = Style::default().fg(palette.text).add_modifier(Modifier::BOLD);
        let mut x = put_cells(buffer, rect.x, rect.y, right, word, style);
        // The one at the top stands for the whole list.
        let is_heading = self.tree.pin.is_none() && rect.y < hits.workspace_body.y;
        if is_heading {
            let at = (rect.x, x.saturating_sub(1), rect.y, right);
            x = self.draw_list_sign(buffer, at, config, hits);
        }
        let mut right = right.max(x);
        if show_count {
            // A folded machine answers for all its agents, also those not listed below a title.
            let summary = self.tree.roster.scoped_summary.unwrap_or((count, row.status));
            let (agents, status) = summary;
            // In a narrow sidebar the name matters more than a plain count or a long word.
            let local = endpoint.endpoint_id.is_local();
            let icon = config.sidebar_icons.machine(local, row.folded == Some(true));
            let icon = display_width(icon) + u16::from(!icon.is_empty());
            let pill = icon.saturating_add(display_width(&endpoint.label)).saturating_add(4);
            let fits = |text: &str| pill.saturating_add(display_width(text)) < right - x;
            let (text, ink) = if row.folded == Some(true) && agents > 0 {
                let long = tree_render::notebook::folded_summary(agents, status);
                let text = if fits(&long) {
                    long
                } else if status == crate::api::schema::AgentStatus::Blocked {
                    format!("{agents} !")
                } else {
                    format!("{agents} {}", status_icon(status, config.status_indicators))
                };
                (text, self.tree.highlights.normal.state_ink(status))
            } else {
                let text = title.count.to_string();
                (if fits(&text) { text } else { String::new() }, palette.subtext0)
            };
            let width = display_width(&text).min(right - x);
            if width > 0 {
                let at = right - width;
                put_cells(buffer, at, rect.y, right, &text, Style::default().fg(ink));
                right = at.saturating_sub(1).max(x);
            }
        }
        let hover = config.mouse_capture && self.tree.hover.as_ref() == Some(&row.id);
        let [pill, toggle, badge] = self.draw_machine_pill(
            buffer,
            (x, rect.y, right),
            (endpoint, row.folded),
            (palette.sidebar_bg, hover),
            config,
            row_caps(config, rect.width),
            true,
        );
        let rect = Rect::new(rect.x, rect.y, pill.right() - rect.x, 1);
        hits.machines.push(MachineHit {
            rect,
            status_badge: badge,
            collapse_toggle: toggle,
            endpoint_id: endpoint.endpoint_id.clone(),
        });
        hits.tree_rows.push((rect, row.id.clone()));
    }

    /// The machine row of the workspaces view. Returns the signal cells.
    pub(super) fn draw_machine_row(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        (endpoint, folded): (&ClientShellEndpoint, Option<bool>),
        highlight: TreeHighlight,
        marker: bool,
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) -> Rect {
        let palette = &config.palette;
        if let Some(bg) = highlight.row.bg {
            buffer.set_style(rect, Style::default().bg(bg));
        }
        let behind = highlight.row.bg.unwrap_or(palette.sidebar_bg);
        let right = rect.right() - row_pad(rect.width);
        let (glyph, word, color) = signal(endpoint, self.diagnostics, palette);
        let text = joined(glyph, word);
        let width = display_width(&text).min(right.saturating_sub(rect.x));
        let badge = Rect::new(right - width, rect.y, width, 1);
        let style = Style::default().fg(signal_color(color, behind)).add_modifier(Modifier::BOLD);
        let style = self.diagnostics.badge_style(endpoint, palette, style);
        put_cells(buffer, badge.x, rect.y, right, &text, style);
        let limit = if width == 0 { right } else { badge.x.saturating_sub(1).max(rect.x) };
        let [_, toggle, _] = self.draw_machine_pill(
            buffer,
            (rect.x, rect.y, limit),
            (endpoint, folded),
            (behind, false),
            config,
            row_caps(config, rect.width),
            false,
        );
        if marker && rect.width > 1 {
            buffer[(rect.x + 1, rect.y)].set_symbol(">");
        }
        hits.machines.push(MachineHit {
            rect,
            status_badge: badge,
            collapse_toggle: toggle,
            endpoint_id: endpoint.endpoint_id.clone(),
        });
        badge
    }

    /// Every machine without a title, on one row. Words show when all of them fit.
    pub(super) fn draw_machines(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        machines: &[usize],
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) {
        let palette = &config.palette;
        let card = self.tree.highlights.card.row;
        let backdrop = card.bg.unwrap_or(palette.sidebar_bg);
        buffer.set_style(rect, card);
        let right = rect.right() - row_pad(rect.width);
        let icon_x = (rect.x + 2).min(right);
        let muted = card.fg(signal_color(palette.overlay0, backdrop));
        let icon_end = put_cells(buffer, icon_x, rect.y, right, &config.sidebar_icons.remote, muted);
        let mut x = (icon_end + u16::from(icon_end > icon_x)).min(right);
        let shown: Vec<_> = machines
            .iter()
            .filter_map(|&machine| {
                let row = &self.tree.rows[machine];
                let RowKind::Machine { index, .. } = row.kind else {
                    return None;
                };
                let endpoint = &self.endpoints[index];
                let mut state = signal(endpoint, self.diagnostics, palette);
                if self.tree.roster.spaces.is_some() {
                    // All machines are here then, and only what is not as usual needs a sign.
                    match endpoint.reach() {
                        ClientEndpointStatus::Online => (state.0, state.1) = ("", ""),
                        ClientEndpointStatus::Reconnecting => state.1 = "away",
                        _ => {}
                    }
                }
                Some((row, endpoint, state))
            })
            .collect();
        let text = |(glyph, word): (&str, &str), words: bool| match glyph {
            "" => word.to_owned(),
            _ if words => joined(glyph, word),
            _ => glyph.to_owned(),
        };
        let width = |words| {
            shown
                .iter()
                .map(|(_, endpoint, (glyph, word, _))| {
                    let state = display_width(&text((glyph, word), words));
                    display_width(&endpoint.label) + u16::from(state > 0) + state + 2
                })
                .sum::<u16>()
                .saturating_sub(2)
        };
        let words = width(true) <= right.saturating_sub(x);
        let all = width(false) <= right.saturating_sub(x);
        for (at, (row, endpoint, (glyph, word, color))) in shown.iter().enumerate() {
            if x >= right {
                break;
            }
            let state = text((glyph, word), words);
            let (name, state_width) = (display_width(&endpoint.label), display_width(&state));
            // Keep room to say how many more there are; the workspaces view lists them.
            let more = |count: usize| format!("+{count}");
            let left = shown.len() - at;
            let reserved = |count| if count == 0 { 0 } else { display_width(&more(count)) + 2 };
            let gap = u16::from(state_width > 0);
            let needed = name.saturating_add(gap).saturating_add(state_width);
            let room = right.saturating_sub(if all { 0 } else { reserved(left - 1) }).max(x);
            let end = x.saturating_add(needed).min(room);
            if end == x || (at > 0 && end - x < needed) {
                put_cells(buffer, x, rect.y, right, &more(left), muted);
                break;
            }
            let hover = config.mouse_capture && self.tree.hover.as_ref() == Some(&row.id);
            let base = if hover { self.tree.highlights.hovered.row } else { card };
            let under = base.bg.unwrap_or(backdrop);
            let ink = if endpoint.status == ClientEndpointStatus::Disabled {
                base.fg(signal_color(palette.overlay0, under))
            } else {
                base
            };
            let hit = Rect::new(x, rect.y, end - x, 1);
            buffer.set_style(hit, base);
            let badge_x = end.saturating_sub(state_width).max(x);
            let badge = Rect::new(badge_x, rect.y, end - badge_x, 1);
            let bold = ink.add_modifier(Modifier::BOLD);
            let name_end = badge.x.saturating_sub(gap).max(x);
            ledger_label(buffer, x, rect.y, name_end, &endpoint.label, name, bold);
            let style = bold.fg(signal_color(*color, under));
            let style = self.diagnostics.badge_style(endpoint, palette, style);
            put_cells(buffer, badge.x, rect.y, end, &state, style);
            hits.machines.push(MachineHit {
                rect: hit,
                status_badge: badge,
                collapse_toggle: Rect::default(),
                endpoint_id: endpoint.endpoint_id.clone(),
            });
            hits.tree_rows.push((hit, row.id.clone()));
            x = end.saturating_add(2);
        }
    }
}
