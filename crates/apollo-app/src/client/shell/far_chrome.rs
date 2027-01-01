//! What this window draws itself on the panes of a tab: a line over each one when the tab has
//! programs of several machines, and a veil over those whose machine is out of reach.

use std::time::Instant;

use ratatui::style::Color;

use super::far_panes::Content;
use super::render::{display_width, put_cells, put_text};
use super::tree::{cli_kind, pane_details::terminal_name, short_name, TerminalDetail};
use super::tree_render::{ledger_label, lost_sign, mix, notebook::PaneHead};
use super::*;

/// How much of a picture of a machine that is away goes into the background.
const DIMMED: f32 = 0.42;
/// A pane without this room gets no words.
const LEAST: (u16, u16) = (8, 3);

#[derive(Default)]
pub(super) struct Drawn {
    /// Where to click, for which machine.
    pub(super) veils: Vec<(Rect, ClientEndpointId)>,
    /// When all this looks different without any news.
    pub(super) next: Option<Instant>,
    /// Nobody types into the pane with the focus now.
    pub(super) hides_cursor: bool,
}

impl Drawn {
    fn changes_at(&mut self, at: Option<Instant>) {
        self.next = [self.next, at].into_iter().flatten().min();
    }
}

impl ClientShellState {
    pub(super) fn has_far_chrome(&self) -> bool {
        let active = self.endpoints.iter().find(|one| one.endpoint_id == self.active_endpoint_id);
        self.has_mixed_tab() || active.is_some_and(|one| one.away_since.is_some())
    }

    /// Draws on the picture of the tab, whose panes are in the hits.
    pub(super) fn draw_far_chrome(&self, buffer: &mut Buffer) -> Drawn {
        let now = self.last_composed_at.unwrap_or_else(Instant::now);
        let has_heads = self.has_mixed_tab();
        let focused = self.pane_surface.as_ref().and_then(|tab| {
            tab.panes.iter().find(|pane| pane.focused).map(|pane| pane.pane_id.clone())
        });
        let mut drawn = Drawn::default();
        for hit in self.hits.panes.iter().filter(|hit| !hit.popup && !hit.inner_rect.is_empty()) {
            let is_focused = focused.as_ref() == Some(&hit.pane_id);
            let right = hit.scrollbar_rect.map_or(0, |bar| bar.right()).max(hit.inner_rect.right());
            let room = Rect { width: right - hit.inner_rect.x, ..hit.inner_rect };
            let head = (has_heads && room.y > hit.rect.y).then(|| Rect { y: room.y - 1, height: 1, ..room });
            let (machine, pane) = match self.far_content(&hit.pane_id) {
                Some(Content::Program { machine, pane }) => (machine, pane),
                None => (&self.active_endpoint_id, &hit.pane_id),
                Some(Content::Moved) => {
                    self.draw_empty(buffer, head, (room, is_focused), "Moved away");
                    continue;
                }
                Some(Content::Unknown) => {
                    self.draw_empty(buffer, head, (room, is_focused), "Its machine is not in this window");
                    continue;
                }
            };
            let Some(endpoint) = self.endpoints.iter().find(|one| one.endpoint_id == *machine) else {
                continue;
            };
            let away = spaces::away(endpoint, now);
            if let Some(head) = head {
                self.draw_head(buffer, head, (endpoint, pane), (is_focused, away.is_some()));
            }
            let Some(since) = away else {
                // Only its sign changes until then.
                drawn.changes_at(endpoint.away_since.map(|at| at + spaces::BLINK));
                continue;
            };
            drawn.hides_cursor |= is_focused;
            let age = mark::away_age(since, now);
            let minute = since + std::time::Duration::from_secs(60);
            drawn.changes_at(Some(age.as_ref().map_or(minute, |(_, next)| *next)));
            if let Some(words) = self.draw_veil(buffer, room, endpoint, age.map(|(age, _)| age)) {
                drawn.veils.push((words, endpoint.endpoint_id.clone()));
            }
        }
        drawn
    }

    /// Whether the tab in front has a program of another machine, also when one pane covers it.
    fn has_mixed_tab(&self) -> bool {
        let Some(snapshot) = self.snapshot.as_deref() else { return false };
        let active = self.endpoints.iter().find(|one| one.endpoint_id == self.active_endpoint_id);
        let shared = active.and_then(|one| one.facts.as_ref()).and_then(|facts| facts.shared.as_ref());
        shared.is_some_and(|shared| {
            let mut panes = shared.layout.panes();
            let front = snapshot.focused_tab_id.as_deref();
            panes.any(|(_, tab, _, pane)| front == Some(tab.id.as_str()) && pane.shows().is_some())
        })
    }

    fn draw_empty(&self, buffer: &mut Buffer, head: Option<Rect>, (room, is_focused): (Rect, bool), words: &str) {
        if let Some(head) = head {
            let none = PaneHead { is_focused, ..PaneHead::default() };
            self.tree.highlights.draw_pane_head(buffer, head, &none, &self.config);
        }
        let width = display_width(words).min(room.width);
        let style = Style::default().fg(self.config.palette.overlay0);
        put_text(buffer, room.x + (room.width - width) / 2, room.y + room.height / 2, width, words, style);
    }

    fn draw_head(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        (endpoint, pane): (&ClientShellEndpoint, &str),
        (is_focused, is_away): (bool, bool),
    ) {
        let Some(snapshot) = endpoint.snapshot.as_deref() else { return };
        let facts = endpoint.facts.as_deref();
        let highlights = &self.tree.highlights;
        let mark = (!endpoint.endpoint_id.is_local())
            .then(|| highlights.machine_mark(endpoint, &self.config.sidebar_icons));
        let mut head = PaneHead { is_focused, is_away, mark, ..PaneHead::default() };
        if let Some(agent) = snapshot.agents.iter().find(|agent| agent.pane_id == pane) {
            head.cli = cli_kind(agent);
            head.name = short_name(facts, agent).to_owned();
            head.status = Some(agent.agent_status);
        } else if let Some(one) = snapshot.panes.iter().find(|one| one.pane_id == pane) {
            head.name = terminal_name(endpoint, one);
            head.terminal = Some(TerminalDetail::from_endpoint(endpoint, pane));
        }
        highlights.draw_pane_head(buffer, rect, &head, &self.config);
    }

    /// What the programs there showed last stays readable. The last row says what happens next, and
    /// is the place to click.
    fn draw_veil(
        &self,
        buffer: &mut Buffer,
        room: Rect,
        endpoint: &ClientShellEndpoint,
        age: Option<String>,
    ) -> Option<Rect> {
        let palette = &self.config.palette;
        for y in room.top()..room.bottom() {
            for x in room.left()..room.right() {
                let Some(cell) = buffer.cell_mut((x, y)) else { continue };
                let text = if cell.fg == Color::Reset { palette.text } else { cell.fg };
                if let (Color::Rgb(..), Color::Rgb(..)) = (text, palette.panel_bg) {
                    cell.fg = mix(text, palette.panel_bg, DIMMED);
                    cell.bg = mix(cell.bg, palette.panel_bg, DIMMED);
                } else {
                    cell.modifier |= Modifier::DIM;
                }
            }
        }
        if room.width < LEAST.0 || room.height < LEAST.1 {
            return None;
        }
        let status = endpoint.reach();
        let (is, next) = match status {
            ClientEndpointStatus::Disabled => ("is disconnected", "Connect: click or press Enter."),
            ClientEndpointStatus::Attention if self.machine_diagnostics.required_for(endpoint) => {
                ("needs you to sign in", "Click or press Enter.")
            }
            ClientEndpointStatus::Attention => ("is away", "Connect: click or press Enter."),
            ClientEndpointStatus::Connecting => ("is away", "Apollo connects now."),
            _ => ("is away", "Apollo connects again by itself."),
        };
        let head = format!("{} {is}", endpoint.label);
        let age = age.map(|age| format!(" for {age}")).unwrap_or_default();
        let whole = format!("{age}. Its programs run on. {next}");
        let sign = lost_sign(status);
        let cells = (room.width - 2).saturating_sub(display_width(sign) + 1 + display_width(&head));
        let rest = [whole, format!(". {next}")].into_iter().find(|rest| display_width(rest) <= cells);

        let y = room.bottom() - 1;
        let line = Style::default().fg(palette.surface1).bg(palette.panel_bg);
        for x in room.left()..room.right() {
            buffer[(x, y - 1)].reset();
            buffer[(x, y - 1)].set_symbol("─").set_style(line);
            buffer[(x, y)].reset();
            buffer[(x, y)].set_style(Style::default().fg(palette.text).bg(palette.surface_dim));
        }
        let ink = if status == ClientEndpointStatus::Disabled { palette.overlay0 } else { palette.yellow };
        let style = Style::default().bg(palette.surface_dim);
        let bold = style.add_modifier(Modifier::BOLD);
        let end = room.right() - 1;
        let x = (put_cells(buffer, room.x + 1, y, end, sign, bold.fg(ink)) + 1).min(end);
        let x = ledger_label(buffer, x, y, end, &head, display_width(&head), bold.fg(palette.text));
        put_cells(buffer, x, y, end, rest.as_deref().unwrap_or_default(), style.fg(palette.subtext0));
        (!endpoint.endpoint_id.is_local()).then(|| Rect { y: y - 1, height: 2, ..room })
    }

    /// A click on the words of a veil. The machine is connected now, or asks what it needs.
    pub(super) fn veil_click(&mut self, point: (u16, u16), outcome: &mut ClientShellInput) -> bool {
        let veil = self.hits.veils.iter().find(|(rect, _)| contains(*rect, point));
        let Some(machine) = veil.map(|(_, machine)| machine.clone()) else {
            return false;
        };
        self.connect_again(&machine);
        outcome.repaint = true;
        true
    }

    pub(super) fn connect_again(&mut self, machine: &ClientEndpointId) {
        match self.endpoint_status(machine) {
            Some(ClientEndpointStatus::Online | ClientEndpointStatus::Connecting) | None => {}
            Some(ClientEndpointStatus::Disabled) => {
                let label = self.endpoint_label(machine).to_owned();
                self.open_machine_box(&label);
            }
            Some(_) => self.select_unready_machine(machine, &mut ClientShellInput::default()),
        }
    }
}
