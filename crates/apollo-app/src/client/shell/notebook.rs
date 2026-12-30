//! Apollo agent entries, with one measured text column. Grouped entries use two
//! lines; only ungrouped entries add a third workspace line.
use super::*;

/// The entry has one text column, measured *after* painting the CLI glyph.
/// Terminal command facts supply their own status and elapsed duration.
pub(super) struct Note<'a> {
    pub(super) cli: Option<crate::detect::Agent>,
    pub(super) name: &'a str,
    pub(super) task: &'a str,
    pub(super) workspace: &'a str,
    pub(super) status: Option<crate::api::schema::AgentStatus>,
    pub(super) age: Option<tree_age::Age>,
    pub(super) terminal: Option<&'a tree::TerminalDetail>,
}
/// Draws the sign of an agent that another one started, and gives the column of its text.
pub(super) fn draw_below(
    buffer: &mut Buffer,
    (x, y, right): (u16, u16, u16),
    below: u8,
    colors: TreeHighlight,
) -> u16 {
    if below == 0 {
        return x;
    }
    let at = x + 2 * (u16::from(below) - 1);
    let ink = match colors.solid {
        Some(ink) => colors.row.fg(ink),
        None => colors.row.add_modifier(Modifier::DIM),
    };
    put_cells(buffer, at, y, right, families::SIGN, ink);
    (at + 2).min(right)
}

impl Note<'_> {
    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        colors: TreeHighlight,
        config: &ClientShellConfig,
        now: Instant,
        deadline: &mut Option<Instant>,
    ) {
        if rect.is_empty() {
            return;
        }
        let right = rect.right();
        let mut x = rect.x;
        let style = colors.row;
        let detail = colors.solid.map_or(
            style.add_modifier(Modifier::DIM | Modifier::ITALIC),
            |ink| style.fg(ink).add_modifier(Modifier::ITALIC),
        );
        // The slanted end of the active block moves one cell left on each row.
        let lean = u16::from(colors.solid.is_some() && leans(config.tab_look.caps.as_ref()));
        let name_style = colors
            .name
            .map_or(style, |ink| style.fg(ink))
            .add_modifier(Modifier::BOLD);
        let mut end = right;
        if let Some(status) = self.terminal.map(|detail| detail.status()).or(self.status) {
            let word =
                if self.terminal.is_some() && status == crate::api::schema::AgentStatus::Working {
                    "running"
                } else {
                    status_text(status)
                };
            let tone = style
                .fg(colors.state_ink(status))
                .add_modifier(Modifier::BOLD);
            let glyph =
                if self.terminal.is_some() && status == crate::api::schema::AgentStatus::Working {
                    "▶"
                } else if status == crate::api::schema::AgentStatus::Blocked {
                    "!"
                } else {
                    status_icon(status, config.status_indicators)
                };
            if right.saturating_sub(x) >= word.len() as u16 + 7 {
                let at = right - word.len() as u16 - 2;
                put_cells(buffer, at, rect.y, right, glyph, tone);
                put_cells(buffer, at + 2, rect.y, right, word, tone);
                end = at.saturating_sub(1);
            } else if right > x {
                put_cells(buffer, right - 1, rect.y, right, glyph, tone);
                end = right.saturating_sub(2);
            }
            let (icon, ink) = if self.terminal.is_some() {
                (config.sidebar_icons.terminal.as_str(), config.palette.blue)
            } else {
                let (icon, ink) = cli_icon(self.cli, &config.tab_look);
                (icon, ink.unwrap_or(config.palette.text))
            };
            if !icon.is_empty()
                && tab_look::cell_width(icon).saturating_add(2) <= end.saturating_sub(x)
            {
                // Lightened or darkened only where the row's background needs it.
                let ink = match colors.solid {
                    Some(_) => colors.identity,
                    None => signal_color(ink, style.bg.unwrap_or(config.palette.sidebar_bg)),
                };
                x = put_cells(buffer, x, rect.y, end, icon, style.fg(ink)) + 1;
            }
        }
        ledger_label(
            buffer,
            x,
            rect.y,
            end,
            self.name,
            display_width(self.name),
            name_style,
        );
        if rect.height < 2 {
            return;
        }
        let right = right.saturating_sub(lean).max(x);
        let mut end = right;
        let label = self
            .terminal
            .and_then(|detail| detail.age(now))
            .or_else(|| self.age.map(|age| (age.label(now), Some(age.next(now)))));
        if let Some((label, next)) = label {
            let at = right.saturating_sub(display_width(&label));
            if at > x {
                put_cells(
                    buffer,
                    at,
                    rect.y + 1,
                    right,
                    &label,
                    detail,
                );
                end = at - 1;
                if let Some(next) = next {
                    *deadline = Some(deadline.map_or(next, |d| d.min(next)));
                }
            }
        }
        ledger_label(
            buffer,
            x,
            rect.y + 1,
            end,
            self.task,
            display_width(self.task),
            detail,
        );
        if rect.height < 3 {
            return;
        }
        ledger_label(
            buffer,
            x,
            rect.y + 2,
            right.saturating_sub(lean).max(x),
            self.workspace,
            display_width(self.workspace),
            name_style,
        );
    }
}

impl TreeView<'_> {
    /// Paint only the visible rows; section labels have no hit target.
    pub(super) fn draw_roster_entry(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        row: &RosterEntry,
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) {
        let t = self.tree;
        let x = (rect.x + 3).min(rect.right());
        let right = (rect.right() - row_pad(rect.width)).max(x);
        let title = Style::default()
            .fg(config.palette.text)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(config.palette.subtext0);
        let pane = match row {
            RosterEntry::Terminals => {
                let at = put_cells(buffer, rect.x, rect.y, right, "  Terminals", title);
                put_right_text(
                    buffer,
                    Rect::new(at, rect.y, right.saturating_sub(at), 1),
                    rect.y,
                    &t.roster.terminals.to_string(),
                    muted,
                );
                return;
            }
            RosterEntry::DetachedHeader => {
                let at = put_cells(buffer, rect.x, rect.y, right, "  BACKGROUND", title);
                put_right_text(
                    buffer,
                    Rect::new(at, rect.y, right.saturating_sub(at), 1),
                    rect.y,
                    &t.roster.detached_agents.to_string(),
                    muted,
                );
                return;
            }
            RosterEntry::DetachedAgent {
                id,
                terminal_id,
                label,
                cli,
                status,
                detail,
                workspace,
            } => {
                let colors = if t.hover.as_ref() == Some(id) {
                    t.highlights.hovered
                } else {
                    t.highlights.card
                };
                put_cells(buffer, rect.x, rect.y, right, "bg", muted);
                Note {
                    cli: *cli,
                    name: label,
                    task: detail,
                    workspace,
                    status: Some(*status),
                    age: None,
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
                if let Some(bg) = colors.row.bg {
                    buffer.set_style(rect, Style::default().bg(bg));
                }
                hits.detached_agents.push((
                    rect,
                    id.target.endpoint().clone(),
                    terminal_id.clone(),
                ));
                hits.tree_rows.push((rect, id.clone()));
                return;
            }
            RosterEntry::Empty(text) => {
                put_cells(buffer, x, rect.y, right, text, muted);
                return;
            }
            RosterEntry::Title(title) => {
                self.draw_machine_title(buffer, rect, right, (*title, true), config, hits);
                return;
            }
            RosterEntry::Machines(machines) => {
                self.draw_machines(buffer, rect, machines, config, hits);
                return;
            }
            RosterEntry::Management(_) => unreachable!("management rows use the tree renderer"),
            RosterEntry::Terminal(p, ..) | RosterEntry::Agent(p, ..) => p,
        };
        let preview = t.index_preview.as_ref() == Some(&pane.id);
        let active_row = pane.focused && self.input_to_pane;
        let mut colors = if preview {
            t.highlights.selected
        } else if active_row {
            t.highlights.active
        } else if t.hover.as_ref() == Some(&pane.id) {
            t.highlights.hovered
        } else {
            t.highlights.card
        };
        colors.name = pane.focused.then(|| colors.workspace_inks[pane.ink]);
        // Preview `>` at column 1, text from column 4.
        put_cells(
            buffer,
            rect.x + 1,
            rect.y,
            right,
            if preview { ">" } else { " " },
            colors.row.fg(colors.identity),
        );
        let x = (rect.x + 4).min(right);
        let x = draw_below(buffer, (x, rect.y, right), pane.below, colors);
        match row {
            RosterEntry::Agent(_, cli, status, task, age) => Note {
                cli: *cli,
                name: &pane.label,
                task,
                workspace: &pane.workspace_label,
                status: Some(*status),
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
            ),
            RosterEntry::Terminal(_, detail) => Note {
                cli: None,
                name: &pane.label,
                task: &detail.text,
                workspace: &pane.workspace_label,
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
            ),
            _ => unreachable!(),
        }
        // The workspace header before each group is the workspace click target.
        if let Some(bg) = colors.row.bg {
            buffer.set_style(rect, Style::default().bg(bg));
        }
        if colors.solid.is_some() {
            let palette = &config.palette;
            let behind = t.highlights.card.row.bg.unwrap_or(palette.sidebar_bg);
            shape_ends(buffer, rect, palette.accent, behind, row_caps(config, rect.width));
        }
        hits.tree_rows.push((rect, pane.id.clone()));
    }
}

#[cfg(test)]
pub(super) fn brand_color(cli: crate::detect::Agent) -> Option<Color> {
    cli_icon(Some(cli), &tab_look::TabLook::default()).1
}

/// The reported CLI, never the mutable alias, selects a mark. A user can replace
/// or suppress any known mark through the existing per-agent icon table.
/// The color is the product's own; `None` is for logos in black or white, which
/// follow the text color, and for products without a known color.
pub(in crate::client::shell) fn cli_icon(
    cli: Option<crate::detect::Agent>,
    look: &tab_look::TabLook,
) -> (&str, Option<Color>) {
    use crate::detect::Agent::*;
    let Some(cli) = cli else {
        return (
            look.icons
                .get("default")
                .map_or("\u{f120}", String::as_str)
                .trim(),
            None,
        );
    };
    let (glyph, brand) = match cli {
        Claude => ("\u{ec82}", Some(0xd97757)),
        Codex => ("\u{ec81}", Some(0x7a9dff)),
        Gemini => ("\u{f0ae2}", Some(0x3186ff)),
        Pi => ("\u{f03ff}", None),
        GithubCopilot => ("\u{ec1e}", Some(0x8534f3)),
        Cursor => ("\u{ec5c}", None),
        Devin => ("\u{ec20}", Some(0x3969ca)),
        Antigravity => ("\u{f0018}", Some(0x3186ff)),
        Cline => ("\u{f07b7}", None),
        Omp => ("\u{ebd2}", None),
        Mastracode => ("\u{f0628}", None),
        OpenCode => ("\u{f1cb}", None),
        Kimi => ("\u{f0b12}", Some(0x1783ff)),
        Kiro => ("\u{ebcf}", Some(0x9046ff)),
        Droid => ("\u{f0032}", None),
        Amp => ("\u{f0241}", Some(0xf34e3f)),
        Grok => ("\u{ea61}", None),
        Hermes => ("\u{f06d3}", None),
        Kilo => ("\u{f029a}", Some(0xf8f676)),
        Qodercli => ("\u{f0432}", Some(0x2adb5c)),
        Qwen => ("\u{f1b3}", Some(0x082dff)),
        Letta => ("\u{f01a7}", None),
        Maki => ("\u{ebd5}", None),
        Muse => ("\u{ec1b}", None),
    };
    (
        look.icons
            .get(crate::detect::agent_label(cli))
            .map_or(glyph, String::as_str)
            .trim(),
        brand.map(Color::from_u32),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_detected_cli_has_a_distinct_default_mark() {
        let look = tab_look::TabLook::default();
        let marks = crate::detect::Agent::ALL.map(|cli| cli_icon(Some(cli), &look).0);
        assert!(marks.iter().all(|mark| tab_look::cell_width(mark) == 1));
        assert_eq!(
            marks.iter().collect::<std::collections::HashSet<_>>().len(),
            marks.len()
        );
    }

    #[test]
    fn a_cli_mark_has_its_product_color() {
        use crate::detect::Agent;
        let look = tab_look::TabLook::default();
        let brand = |cli| cli_icon(Some(cli), &look).1;
        assert_eq!(brand(Agent::Claude), Some(Color::Rgb(0xd9, 0x77, 0x57)));
        assert_eq!(brand(Agent::Codex), Some(Color::Rgb(0x7a, 0x9d, 0xff)));
        assert_eq!(brand(Agent::Cursor), None);
        assert_eq!(cli_icon(None, &look).1, None);
    }
}
