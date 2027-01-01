//! The card over the tab with an agent that another one started: a bar with who it is, its screen,
//! and the dimmed panes around it. All keys but the prefix are for the program.

use std::time::{Duration, Instant};

use crossterm::event::KeyCode;

use super::render::{display_width, put_cells};
use super::tree_render::{mix, notebook};
use ratatui::style::Color;
use super::*;
use crate::api::schema::{AgentStatus, AgentTarget, Method};
use crate::protocol::{ClientPaneInputEvent, ClientShellPeek, PeekState};

/// How long a second Escape is still meant for a card that is gone.
const LATE: Duration = Duration::from_secs(1);
/// How much of its color a cell behind the card loses.
const FADED: f32 = 0.62;
/// The cells of the name before the icon gets any.
const NAME_LEAST: u16 = 6;
const CLOSE: &str = " ✕ ";

#[derive(Default)]
pub(super) struct Peek {
    /// When a card was in front the last time.
    pub(super) left: Option<Instant>,
}

/// Its program gets nothing any more.
fn is_over(state: PeekState) -> bool {
    matches!(state, PeekState::Ended | PeekState::HasTab)
}

/// The words of the sidebar, and two for what is over.
fn state_of(state: PeekState) -> (AgentStatus, &'static str) {
    let status = match state {
        PeekState::Idle => AgentStatus::Idle,
        PeekState::Working => AgentStatus::Working,
        PeekState::Blocked => AgentStatus::Blocked,
        PeekState::NoAgent => return (AgentStatus::Unknown, "No agent"),
        PeekState::Ended => return (AgentStatus::Unknown, "Ended"),
        PeekState::HasTab => return (AgentStatus::Unknown, "In a tab"),
        PeekState::Unknown => AgentStatus::Unknown,
    };
    (status, notebook::status_word(status))
}

/// Takes most of the color from the panes behind the card. They keep their size and go on.
pub(super) fn dim(
    buffer: &mut Buffer,
    area: Rect,
    palette: &Palette,
    host: &crate::terminal_theme::TerminalTheme,
) {
    let rgb = |own: Color, host: Option<crate::terminal_theme::RgbColor>| match own {
        Color::Rgb(..) => Some(own),
        _ => host.map(|color| Color::Rgb(color.r, color.g, color.b)),
    };
    let ground = rgb(palette.panel_bg, host.background);
    let text = rgb(palette.text, host.foreground);
    let area = area.intersection(buffer.area);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buffer[(x, y)];
            let (Some(ground), Some(text)) = (ground, text) else {
                // Nobody knows the colors of this terminal, so it has to do it.
                cell.modifier.insert(Modifier::DIM);
                continue;
            };
            let ink = if matches!(cell.fg, Color::Rgb(..)) { cell.fg } else { text };
            cell.fg = mix(ink, ground, FADED);
            cell.bg = match cell.bg {
                Color::Rgb(..) => mix(cell.bg, ground, FADED),
                _ => Color::Reset,
            };
        }
    }
}

/// What the bar of the card says.
pub(super) struct Bar<'a> {
    peek: &'a ClientShellPeek,
    /// Since when it is in its state.
    age: Option<tree_age::Age>,
}

impl Bar<'_> {
    /// Draws the bar and the line around the card. Gives the sign that closes it, and when the bar
    /// looks different.
    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        outer: Rect,
        config: &ClientShellConfig,
        now: Instant,
    ) -> (Rect, Option<Instant>) {
        let palette = &config.palette;
        let (y, right) = (outer.y, outer.right());
        let name = Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD);
        let name = config.tab_look.active.over(name);
        let fill = name.bg.unwrap_or(palette.accent);
        let bar = Style::default().fg(palette.text).bg(palette.surface0);

        // The bar is the upper side.
        let line = Style::default().fg(fill).bg(palette.panel_bg);
        for y in outer.y + 1..outer.bottom() - 1 {
            put_cells(buffer, outer.x, y, right, "│", line);
            put_cells(buffer, right - 1, y, right, "│", line);
        }
        let below = "─".repeat(usize::from(outer.width.saturating_sub(2)));
        let y_last = outer.bottom() - 1;
        put_cells(buffer, outer.x, y_last, right, &format!("└{below}┘"), line);
        let blank = " ".repeat(usize::from(outer.width));
        put_cells(buffer, outer.x, y, right, &blank, bar);

        // The sign stays at every width, then the name, the state and the key.
        let sign = Rect::new(right - display_width(CLOSE).min(outer.width), y, display_width(CLOSE), 1);
        let sign = sign.intersection(outer);
        put_cells(buffer, sign.x, y, right, CLOSE, bar.bg(palette.surface1).add_modifier(Modifier::BOLD));

        let kind = self.peek.agent.as_deref();
        let kind = kind.and_then(crate::detect::parse_agent_label);
        let (icon, _) = notebook::cli_icon(kind, &config.tab_look);
        let cap = config.tab_look.caps.as_ref().map_or("", |[_, cap]| cap.as_str());
        let room = |mark: &str, cap: &str| {
            let around = tab_look::cell_width(mark) + 1 + tab_look::cell_width(cap);
            sign.x.saturating_sub(outer.x.saturating_add(around))
        };
        // The name says more than the icon and the end of its shape.
        let least = display_width(&self.peek.name).min(NAME_LEAST);
        let with_icon = format!(" {icon} ");
        let forms = [(with_icon.as_str(), cap), (" ", cap), ("", "")];
        let fits = |(mark, cap): &(&str, &str)| {
            (*mark != with_icon || !icon.is_empty()) && room(mark, cap) >= least
        };
        let (mark, cap) = forms.into_iter().find(fits).unwrap_or_default();
        let own = crate::ui::truncate_end(&self.peek.name, usize::from(room(mark, cap)));
        let x = put_cells(buffer, outer.x, y, sign.x, &format!("{mark}{own} "), name);
        let x = put_cells(buffer, x, y, sign.x, cap, bar.fg(fill));

        let (status, word) = state_of(self.peek.state);
        let ink = match status {
            AgentStatus::Working => palette.yellow,
            AgentStatus::Blocked => palette.red,
            _ => palette.subtext0,
        };
        let ink = tree_render::signal_color(ink, palette.surface0);
        let age = self.age.filter(|_| !is_over(self.peek.state));
        let time = age.map(|age| age.label(now));
        let between = if word.is_empty() || time.is_none() { "" } else { " · " };
        let time = format!("{between}{}", time.unwrap_or_default());
        let mut end = x;
        if x + 1 + display_width(word) + display_width(&time) < sign.x {
            end = put_cells(buffer, x + 1, y, sign.x, word, bar.fg(ink));
            end = put_cells(buffer, end, y, sign.x, &time, bar);
        }

        if let Some(key) = self.close_key(config) {
            let cells = display_width(&key) + display_width(" close  ");
            if end + 2 + cells <= sign.x {
                let bold = bar.fg(palette.accent).add_modifier(Modifier::BOLD);
                let x = put_cells(buffer, sign.x - cells, y, sign.x, &key, bold);
                put_cells(buffer, x, y, sign.x, " close", bar);
            }
        }
        (sign, age.map(|age| age.next(now)))
    }

    /// The key that closes the card. Escape is for the program as long as there is one.
    fn close_key(&self, config: &ClientShellConfig) -> Option<String> {
        if is_over(self.peek.state) {
            return Some("esc".to_owned());
        }
        let keys = &config.keybinds.keybinds;
        let key = config.control_key(crate::input::KeybindAction::ClosePane, &keys.close_pane)?;
        Some(format!("{} {key}", config.keybinds.primary_prefix_label()))
    }
}

impl ClientShellState {
    /// What the card over the tab shows, which is there until a person closes it.
    pub(super) fn peeked(&self) -> Option<&ClientShellPeek> {
        self.popup_terminal_id.as_ref()?;
        let popup = self.pane_surface.as_ref()?.popup.as_deref()?;
        popup.peek.as_ref()
    }

    /// The terminal of the agent in that card.
    pub(super) fn peeked_id(&self) -> Option<String> {
        self.popup_terminal_id
            .clone()
            .filter(|_| self.peeked().is_some())
    }

    /// The program in the card, while it takes keys.
    pub(super) fn peek_target(&self) -> Option<ClientInputTarget> {
        let id = self.peeked_id().filter(|_| self.peeked().is_some_and(|peek| !is_over(peek.state)));
        id.map(ClientInputTarget::Popup)
    }

    pub(super) fn peek_bar(&self) -> Option<Bar<'_>> {
        let peek = self.peeked()?;
        let age = self.tree.age(&self.active_endpoint_id, &self.peeked_id()?);
        Some(Bar { peek, age })
    }

    /// The pane or the agent without one that has the attention of the person.
    pub(super) fn looked_at_id(&self) -> Option<String> {
        self.peeked_id().or_else(|| self.focused_pane_id())
    }

    /// The agent that the person looks at, while it works.
    pub(super) fn working_agent(&self) -> Option<String> {
        let id = self.looked_at_id()?;
        let agents = &self.snapshot.as_deref()?.agents;
        let agent = agents.iter().find(|agent| agent.pane_id == id)?;
        (agent.agent_status == AgentStatus::Working).then_some(id)
    }

    /// A key while the card is open. What the program should get is given back.
    pub(super) fn route_peek_key(
        &mut self,
        key: &crate::input::TerminalKey,
        out: &mut ClientShellInput,
    ) -> Option<ClientInputTarget> {
        let target = self.peek_target();
        let pressed = key.kind == crossterm::event::KeyEventKind::Press;
        if target.is_none() && pressed && key.code == KeyCode::Esc && key.modifiers.is_empty() {
            self.close_peek(out);
        }
        target
    }

    /// Text that was typed or pasted while the card is open.
    pub(super) fn push_peek_text(
        &mut self,
        event: ClientPaneInputEvent,
        out: &mut ClientShellInput,
    ) {
        if let Some(target) = self.peek_target() {
            super::push_target_event(target, event, out);
        }
    }

    /// Whether this is for the card of a program that gets nothing any more.
    pub(super) fn is_for_what_is_over(&self, target: &ClientInputTarget) -> bool {
        let ClientInputTarget::Popup(id) = target else { return false };
        self.peeked_id().as_ref() == Some(id) && self.peek_target().is_none()
    }

    /// Closes the card. Its agent goes on.
    pub(super) fn close_peek(&mut self, out: &mut ClientShellInput) {
        self.push_endpoint_method(Method::PopupClose(Default::default()), out);
        out.repaint = true;
    }

    /// Whether this Escape came for a card that closed a moment ago.
    pub(super) fn is_late_escape(&self, key: &crate::input::TerminalKey) -> bool {
        let left = self.peek.left.is_some_and(|at| at.elapsed() < LATE);
        left && key.code == KeyCode::Esc && key.modifiers.is_empty()
    }

    /// The mouse while the card is open. False when it is for something beside the panes.
    pub(super) fn peek_mouse(
        &mut self,
        mouse: crossterm::event::MouseEvent,
        out: &mut ClientShellInput,
    ) -> bool {
        use crossterm::event::{MouseButton, MouseEventKind};
        let (point, size) = ((mouse.column, mouse.row), self.last_composed_size);
        let Some(hit) = self.hits.popup.clone().filter(|_| self.overlay.is_none()) else {
            return false;
        };
        let on = |rect: Rect| super::contains(rect, point);
        let is_left = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        // A message is in front of the card, and what is behind both gets no click on it.
        if is_left && on(self.hits.notification_toast) {
            let is_plain = mouse.modifiers.is_empty();
            let is_there = self.visible_endpoint_notice.is_some() || self.visible_notification.is_some();
            return !(is_plain && is_there);
        }
        if is_left && on(self.hits.peek_close) {
            self.close_peek(out);
            return true;
        }
        let on_bar = on(hit.rect) && point.1 == hit.rect.y;
        let is_right = mouse.kind == MouseEventKind::Down(MouseButton::Right);
        if on_bar && is_right && self.config.mouse_capture {
            self.open_pane_context_menu(hit.pane_id, mouse.column, mouse.row, None);
            out.repaint = true;
            return true;
        }
        if on(hit.rect) {
            if self.peek_target().is_some() {
                self.popup_mouse(hit, mouse, out);
            }
            return true;
        }
        let behind = size.is_some_and(|(cols, rows)| on(self.layout(cols, rows).pane_surface));
        if behind && is_left {
            self.close_peek(out);
        }
        behind
    }

    pub(super) fn keep_child(&mut self, target: String, out: &mut ClientShellInput) {
        self.note_kept(&target);
        let method = self.reattach_method(target);
        self.push_endpoint_method(method, out);
    }

    pub(super) fn interrupt_agent(&mut self, target: String, out: &mut ClientShellInput) {
        self.push_endpoint_method(Method::AgentInterrupt(AgentTarget { target }), out);
    }

    pub(super) fn ask_to_end_agent(&mut self, target: String, out: &mut ClientShellInput) {
        let agents = self.snapshot.as_deref().map(|snapshot| &snapshot.agents);
        let agent = agents.and_then(|agents| agents.iter().find(|agent| agent.pane_id == target));
        let Some(agent) = agent else { return };
        let active = self.endpoints.iter().find(|e| e.endpoint_id == self.active_endpoint_id);
        let facts = active.and_then(|endpoint| endpoint.facts.as_deref());
        let name = tree::full_name(facts, agent);
        if !self.config.confirm_close {
            return self.request_stop_detached_agent(target, out);
        }
        self.overlay = Some(ClientShellOverlay::ConfirmClose(
            ClientConfirmCloseOverlay {
                origin: None,
                workspace_id: agent.workspace_id.clone(),
                close_group: false,
                tab_target: None,
                detach_close_params: None,
                title: format!("End {}?", name),
                detail: "Its program ends now.".into(),
                space: None,
                named: Default::default(),
                ends_too: self.ends_with(vec![target.clone()]),
                end_agent: Some(target),
            },
        ));
        self.remember_named();
        out.repaint = true;
    }
}
