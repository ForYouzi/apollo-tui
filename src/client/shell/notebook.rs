//! Three-line Apollo agent entries, with one measured text column.
use super::*;

/// The entry has one text column, measured *after* painting the CLI glyph.
/// A plain pane has no CLI glyph or status. The returned rect is the painted workspace link.
pub(super) struct Note<'a> {
    pub(super) cli: Option<crate::detect::Agent>,
    pub(super) name: &'a str,
    pub(super) task: &'a str,
    pub(super) workspace: &'a str,
    pub(super) status: Option<crate::api::schema::AgentStatus>,
    pub(super) age: Option<tree_age::Age>,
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
    ) -> Rect {
        let right = rect.right();
        let mut x = rect.x;
        let style = colors.row;
        let mut end = right;
        if let Some(status) = self.status {
            let word = status_text(status);
            let tone = style
                .fg(colors.state_ink(status))
                .add_modifier(Modifier::BOLD);
            let glyph = if status == crate::api::schema::AgentStatus::Blocked {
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
            let (icon, ink) = cli_icon(self.cli, &config.tab_look);
            if !icon.is_empty()
                && tab_look::cell_width(icon).saturating_add(2) <= end.saturating_sub(x)
            {
                x = put_cells(buffer, x, rect.y, end, icon, style.fg(colors.cli_ink[ink])) + 1;
            }
        }
        ledger_label(
            buffer,
            x,
            rect.y,
            end,
            self.name,
            display_width(self.name),
            style.fg(colors.identity).add_modifier(Modifier::BOLD),
        );
        if rect.height < 2 {
            return Rect::default();
        }
        let mut end = right;
        if let Some(age) = self.age {
            let label = age.label(now);
            let at = right.saturating_sub(display_width(&label));
            if at > x {
                put_cells(
                    buffer,
                    at,
                    rect.y + 1,
                    right,
                    &label,
                    style.add_modifier(Modifier::DIM | Modifier::ITALIC),
                );
                end = at - 1;
                let next = age.next(now);
                *deadline = Some(deadline.map_or(next, |d| d.min(next)));
            }
        }
        ledger_label(
            buffer,
            x,
            rect.y + 1,
            end,
            self.task,
            display_width(self.task),
            style.add_modifier(Modifier::DIM | Modifier::ITALIC),
        );
        if rect.height < 3 {
            return Rect::default();
        }
        let width = display_width(self.workspace);
        ledger_label(
            buffer,
            x,
            rect.y + 2,
            right,
            self.workspace,
            width,
            style.fg(colors.workspace).add_modifier(Modifier::BOLD),
        );
        Rect::new(x, rect.y + 2, width.min(right.saturating_sub(x)), 1)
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
        let x = (rect.x + 2).min(rect.right());
        let right = rect.right();
        let title = Style::default()
            .fg(config.palette.text)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(config.palette.subtext0);
        let pane = match row {
            RosterEntry::Terminals => {
                let at = put_cells(buffer, rect.x, rect.y, right, " Terminals", title);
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
                let at = put_cells(buffer, rect.x, rect.y, right, " BACKGROUND", title);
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
            } => {
                let colors = if t.hover.as_ref() == Some(id) {
                    t.highlights.hovered
                } else {
                    t.highlights.normal
                };
                put_cells(buffer, rect.x, rect.y, right, "│", muted);
                let mut col = x;
                let (icon, ink) = cli_icon(*cli, &config.tab_look);
                if !icon.is_empty()
                    && tab_look::cell_width(icon).saturating_add(2) <= right.saturating_sub(col)
                {
                    col = put_cells(
                        buffer,
                        col,
                        rect.y,
                        right,
                        icon,
                        colors.row.fg(colors.cli_ink[ink]),
                    ) + 1;
                }
                let word = status_text(*status);
                let tone = colors
                    .row
                    .fg(colors.state_ink(*status))
                    .add_modifier(Modifier::BOLD);
                let end = if right.saturating_sub(col) >= word.len() as u16 + 4 {
                    let at = right - word.len() as u16;
                    put_cells(buffer, at, rect.y, right, word, tone);
                    at.saturating_sub(1)
                } else {
                    right
                };
                ledger_label(
                    buffer,
                    col,
                    rect.y,
                    end,
                    label,
                    display_width(label),
                    colors.row.fg(colors.identity).add_modifier(Modifier::BOLD),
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
            RosterEntry::Management(_) => unreachable!("management rows use the tree renderer"),
            RosterEntry::Terminal(p) | RosterEntry::Agent(p, ..) => p,
        };
        let preview = t.index_preview.as_ref() == Some(&pane.id);
        let mut colors = if preview {
            t.highlights.selected
        } else if t.hover.as_ref() == Some(&pane.id) {
            t.highlights.hovered
        } else if pane.focused {
            t.highlights.focused
        } else {
            t.highlights.normal
        };
        colors.workspace = colors.workspace_inks[pane.ink];
        let mark = if pane.focused {
            if self.input_to_pane {
                "▎"
            } else {
                "·"
            }
        } else if preview {
            ">"
        } else {
            "│"
        };
        put_cells(
            buffer,
            rect.x,
            rect.y,
            right,
            mark,
            colors.row.fg(colors.workspace),
        );
        let workspace_rect = match row {
            RosterEntry::Agent(_, cli, status, task, age) => Note {
                cli: *cli,
                name: &pane.label,
                task,
                workspace: &pane.workspace_label,
                status: Some(*status),
                age: *age,
            }
            .draw(
                buffer,
                Rect::new(x, rect.y, right - x, rect.height),
                colors,
                config,
                self.now,
                &mut hits.tree_age_deadline,
            ),
            RosterEntry::Terminal(_) => {
                let left = put_cells(
                    buffer,
                    x,
                    rect.y,
                    right,
                    ">_ ",
                    colors.row.fg(colors.cli_ink[2]),
                );
                let space = right.saturating_sub(left);
                // Share a narrow row; give unused name cells to the workspace.
                let name_width = display_width(&pane.label);
                let workspace_width = display_width(&pane.workspace_label);
                let width = workspace_width
                    .min((space / 2).max(space.saturating_sub(name_width.saturating_add(1))));
                let at = right - width;
                ledger_label(
                    buffer,
                    left,
                    rect.y,
                    at.saturating_sub(u16::from(width > 0)),
                    &pane.label,
                    name_width,
                    colors.row.add_modifier(Modifier::BOLD),
                );
                ledger_label(
                    buffer,
                    at,
                    rect.y,
                    right,
                    &pane.workspace_label,
                    workspace_width,
                    colors.row.fg(colors.workspace).add_modifier(Modifier::BOLD),
                );
                Rect::new(at, rect.y, width, 1)
            }
            _ => unreachable!(),
        };
        if let Some(bg) = colors.row.bg {
            buffer.set_style(rect, Style::default().bg(bg));
        }
        if !workspace_rect.is_empty() {
            if let ClientNavigatorTarget::Workspace {
                endpoint_id,
                workspace_id,
            } = &pane.workspace.target
            {
                hits.tree_rows
                    .push((workspace_rect, pane.workspace.clone()));
                hits.workspaces.push(WorkspaceHit {
                    rect: workspace_rect,
                    endpoint_id: endpoint_id.clone(),
                    workspace_id: workspace_id.clone(),
                    indented: false,
                    group_toggle: None,
                });
            }
        }
        hits.tree_rows.push((rect, pane.id.clone()));
    }
}

/// The reported CLI, never the mutable alias, selects a mark. A user can replace
/// or suppress any known mark through the existing per-agent icon table.
fn cli_icon(cli: Option<crate::detect::Agent>, look: &tab_look::TabLook) -> (&str, usize) {
    use crate::detect::Agent::*;
    let Some(cli) = cli else {
        return (
            look.icons
                .get("default")
                .map_or("\u{f120}", String::as_str)
                .trim(),
            1,
        );
    };
    let (glyph, ink) = match cli {
        Claude => ("\u{ec82}", 0),
        Codex => ("\u{ec81}", 1),
        Gemini => ("\u{f0ae2}", 2),
        Pi => ("\u{f03ff}", 3),
        GithubCopilot => ("\u{ec1e}", 2),
        Cursor => ("\u{ec5c}", 1),
        Devin => ("\u{ec20}", 2),
        Antigravity => ("\u{f0018}", 3),
        Cline => ("\u{f07b7}", 0),
        Omp => ("\u{ebd2}", 3),
        Mastracode => ("\u{f0628}", 1),
        OpenCode => ("\u{f1cb}", 2),
        Kimi => ("\u{f0b12}", 2),
        Kiro => ("\u{ebcf}", 0),
        Droid => ("\u{f0032}", 1),
        Amp => ("\u{f0241}", 3),
        Grok => ("\u{ea61}", 0),
        Hermes => ("\u{f06d3}", 1),
        Kilo => ("\u{f029a}", 3),
        Qodercli => ("\u{f0432}", 2),
        Qwen => ("\u{f1b3}", 0),
        Letta => ("\u{f01a7}", 2),
        Maki => ("\u{ebd5}", 1),
        Muse => ("\u{ec1b}", 3),
    };
    (
        look.icons
            .get(crate::detect::agent_label(cli))
            .map_or(glyph, String::as_str)
            .trim(),
        ink,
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
}
