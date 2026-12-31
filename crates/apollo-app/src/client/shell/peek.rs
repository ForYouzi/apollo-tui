//! The box over the tab with an agent that another one started: its screen, a field for text to
//! it, and the keys that need no prefix.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};

use super::render::{display_width, put_cells};
use super::tree_render::notebook;
use super::*;
use crate::api::schema::{
    AgentMessageParams, AgentStatus, AgentTarget, Method,
};
use crate::protocol::{ClientPaneInputEvent, ClientShellPeek, CursorState, PeekState};

/// The field grows with its text up to this, over the last rows of the screen.
const FIELD_ROWS: usize = 5;
const NARROW: u16 = 60;
/// How long a second Escape is still meant for a box that is gone.
const LATE: Duration = Duration::from_secs(1);

/// What a person began to write to each agent, and who has the keys now.
#[derive(Default)]
pub(super) struct Peek {
    drafts: HashMap<(ClientEndpointId, String), TextEditor>,
    /// The program has the keys, not the field.
    pub(super) direct: bool,
    /// The width of the field on the last picture.
    width: u16,
    /// The last text of each agent that came back into its field, by the start of whoever counts.
    given_back: HashMap<(ClientEndpointId, String), (String, u64)>,
    /// When a box was in front the last time.
    left: Option<Instant>,
}

impl Peek {
    pub(super) fn note_size(&mut self, outer: Rect) {
        self.width = text_width(PeekView::width(outer));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PeekCommand {
    Send,
    NewLine,
    Switch,
    Close,
}

/// What the box shows besides the screen.
pub(super) struct PeekView<'a> {
    peek: &'a ClientShellPeek,
    draft: Option<&'a TextEditor>,
    direct: bool,
}

/// Its program gets nothing any more.
fn is_over(state: PeekState) -> bool {
    matches!(state, PeekState::Ended | PeekState::HasTab)
}

fn state_text(state: PeekState) -> &'static str {
    match state {
        PeekState::Unknown => status_text(AgentStatus::Unknown),
        PeekState::Idle => status_text(AgentStatus::Idle),
        PeekState::Working => status_text(AgentStatus::Working),
        PeekState::Blocked => status_text(AgentStatus::Blocked),
        PeekState::NoAgent => "no agent",
        PeekState::Ended => "ended",
        PeekState::HasTab => "in a tab",
    }
}

impl PeekView<'_> {
    /// The text that is on its way.
    fn sending(&self) -> Option<&str> {
        let message = self.peek.message.as_ref()?;
        (!message.failed).then_some(message.text.as_str())
    }

    fn is_asking(&self) -> bool {
        self.peek.state == PeekState::Blocked
    }

    fn pad(outer: Rect) -> u16 {
        if outer.width < NARROW {
            1
        } else {
            2
        }
    }

    fn width(outer: Rect) -> u16 {
        outer.width.saturating_sub(2 + 2 * Self::pad(outer))
    }

    /// How many rows of the text are shown.
    fn rows(&self, outer: Rect) -> u16 {
        let text = self
            .draft
            .map_or(1, |draft| draft.rows(text_width(Self::width(outer))).len());
        // The screen keeps a row.
        let room = usize::from(outer.height.saturating_sub(5)).max(1);
        text.min(FIELD_ROWS).min(room) as u16
    }

    /// The part of the screen that the field leaves free.
    pub(super) fn screen(&self, outer: Rect, inner: Rect) -> Rect {
        let covered = self.rows(outer) - 1;
        Rect {
            height: inner.height.saturating_sub(covered),
            ..inner
        }
    }

    /// Draws all but the screen. The cursor is only given when the field has the keys.
    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        outer: Rect,
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) -> Option<CursorState> {
        let palette = &config.palette;
        let base = Style::default().fg(palette.text).bg(palette.panel_bg);
        let accent = base.fg(palette.accent).add_modifier(Modifier::BOLD);
        let quiet = base.fg(palette.subtext0);
        let (upper, lower) = match self.direct {
            true => (base.fg(palette.accent), base.fg(palette.overlay0)),
            false => (base.fg(palette.overlay0), base.fg(palette.accent)),
        };
        let rows = self.rows(outer);
        let (right, bottom) = (outer.right() - 1, outer.bottom() - 1);
        let line = bottom.saturating_sub(2 + rows).max(outer.y);

        // As two panes of a split: the part that has the keys has the accent.
        let bar = "─".repeat(usize::from(outer.width.saturating_sub(2)));
        for (y, from, to, style) in [
            (outer.y, "┌", "┐", upper),
            (line, "├", "┤", base.fg(palette.accent)),
            (bottom, "└", "┘", lower),
        ] {
            let x = put_cells(buffer, outer.x, y, outer.right(), from, style);
            let x = put_cells(buffer, x, y, right, &bar, style);
            put_cells(buffer, x, y, outer.right(), to, style);
        }
        for y in outer.y + 1..bottom {
            if y != line {
                let style = if y < line { upper } else { lower };
                put_cells(buffer, outer.x, y, outer.right(), "│", style);
                put_cells(buffer, right, y, outer.right(), "│", style);
            }
        }
        for y in line + 1..bottom {
            let blank = " ".repeat(usize::from(outer.width.saturating_sub(2)));
            put_cells(buffer, outer.x + 1, y, right, &blank, base);
        }

        // The sign, the icon and the name as in the list, then the details.
        let kind = self.peek.agent.as_deref();
        let kind = kind.and_then(crate::detect::parse_agent_label);
        let (icon, ink) = notebook::cli_icon(kind, &config.tab_look);
        let ink = tree_render::signal_color(ink.unwrap_or(palette.text), palette.panel_bg);
        let x = put_cells(buffer, outer.x + 1, outer.y, right, " ", base);
        let sign = base.add_modifier(Modifier::DIM);
        let x = put_cells(buffer, x, outer.y, right, families::SIGN, sign);
        let x = put_cells(buffer, x, outer.y, right, " ", base);
        let x = put_cells(buffer, x, outer.y, right, &icon, base.fg(ink));
        let title = format!(
            " {} · {} · from {} ",
            self.peek.name,
            state_text(self.peek.state),
            self.peek.starter
        );
        put_cells(buffer, x, outer.y, right, &title, upper);

        // The field, as the active one in the box for a machine. Its text begins where the words
        // of the keys begin, and without the keys it looks the same.
        let pad = Self::pad(outer);
        let field = Rect::new(outer.x + 1 + pad, line + 1, Self::width(outer), rows);
        let filled = base.bg(palette.surface0);
        let blank = " ".repeat(usize::from(field.width));
        for y in field.y..field.bottom() {
            put_cells(buffer, field.x, y, field.right(), &blank, filled);
            if !self.direct {
                put_cells(buffer, field.x - 1, y, field.x, "▌", accent);
            }
        }
        hits.peek_field = Rect::new(outer.x + 1, field.y, outer.width.saturating_sub(2), rows);
        let mut cursor = (field.x, field.y);
        match self.draft {
            Some(draft) => {
                let text = draft.rows(text_width(field.width));
                let (row, column) = draft.place(&text);
                let first = (row + 1).saturating_sub(usize::from(rows));
                for (y, row) in (field.y..field.bottom()).zip(&text[first..]) {
                    put_cells(
                        buffer,
                        field.x,
                        y,
                        field.right(),
                        &draft[row.clone()],
                        filled,
                    );
                }
                cursor = (field.x + column, field.y + (row - first) as u16);
            }
            None => {
                let hint = match self.peek.state {
                    _ if self.sending().is_some() => self.sending().unwrap_or_default().to_owned(),
                    PeekState::Blocked => "Tab to answer with keys".to_owned(),
                    PeekState::NoAgent => "No agent runs here now".to_owned(),
                    PeekState::Ended => format!("{} has ended", self.peek.name),
                    PeekState::HasTab => format!("{} has a tab now", self.peek.name),
                    _ => format!("Message to {}", self.peek.name),
                };
                let hint = hint.replace('\n', " ");
                let hint = crate::ui::truncate_end(&hint, usize::from(field.width));
                let style = filled.fg(palette.subtext0).add_modifier(Modifier::ITALIC);
                put_cells(buffer, field.x, field.y, field.right(), &hint, style);
            }
        }

        let narrow = pad == 1;
        let area = Rect::new(field.x, field.bottom(), field.width, 1);
        let mut row = |buffer: &mut Buffer, keys: &[Key], back: Option<Key>| {
            draw_keys(
                buffer,
                area,
                (keys, back),
                (accent, quiet),
                &mut hits.peek_keys,
            );
        };
        let close = ("esc", "close", PeekCommand::Close);
        let switch = ("tab", "keys to the program", PeekCommand::Switch);
        if is_over(self.peek.state) {
            row(buffer, &[], Some(close));
        } else if self.peek.state == PeekState::NoAgent && !self.direct {
            row(buffer, &[switch], Some(close));
        } else if self.sending().is_some() && !self.direct {
            // The next text waits until this one is there.
            row(
                buffer,
                &[("sending…", "", PeekCommand::Send), switch],
                Some(close),
            );
        } else if self.direct {
            row(
                buffer,
                &[("tab", "back to the text", PeekCommand::Switch)],
                None,
            );
        } else if self.is_asking() && self.draft.is_some() {
            // The text waits here until the question is answered.
            row(
                buffer,
                &[("tab", "to answer with keys", PeekCommand::Switch)],
                Some(close),
            );
        } else if narrow {
            let switch = ("tab", "its screen", PeekCommand::Switch);
            row(
                buffer,
                &[("↵", "send", PeekCommand::Send), switch],
                Some(close),
            );
        } else {
            let keys = [
                ("↵", "send", PeekCommand::Send),
                ("shift+↵", "new line", PeekCommand::NewLine),
                switch,
            ];
            row(buffer, &keys, Some(close));
        }
        (!self.direct).then_some(CursorState {
            x: cursor.0.min(field.right() - 1),
            y: cursor.1,
            visible: true,
            shape: 0,
        })
    }
}

/// The cursor needs a cell after the text.
fn text_width(field: u16) -> u16 {
    field.saturating_sub(1).max(1)
}

type Key = (&'static str, &'static str, PeekCommand);

/// A key and what it does, for each that has room. The way back is on the right.
fn draw_keys(
    buffer: &mut Buffer,
    area: Rect,
    (keys, back): (&[Key], Option<Key>),
    (bold, quiet): (Style, Style),
    hits: &mut Vec<(Rect, PeekCommand)>,
) {
    let width = |(key, label, _): &Key| display_width(key) + 1 + display_width(label);
    let mut put = |buffer: &mut Buffer, x: u16, key: &Key| {
        let end = put_cells(buffer, x, area.y, area.right(), key.0, bold);
        put_cells(buffer, end + 1, area.y, area.right(), key.1, quiet);
        hits.push((
            Rect::new(x, area.y, width(key), 1).intersection(area),
            key.2,
        ));
    };
    let mut end = area.right();
    if let Some(back) = &back {
        let x = area.right().saturating_sub(width(back)).max(area.x);
        put(buffer, x, back);
        end = x.saturating_sub(2);
    }
    let mut x = area.x;
    for key in keys {
        let next = x + width(key);
        if next > end {
            break;
        }
        put(buffer, x, key);
        x = next + 3;
    }
}

impl ClientShellState {
    /// What the box over the tab shows, which is there until a person closes it.
    pub(super) fn peeked(&self) -> Option<&ClientShellPeek> {
        self.popup_terminal_id.as_ref()?;
        let popup = self.pane_surface.as_ref()?.popup.as_deref()?;
        popup.peek.as_ref()
    }

    /// The terminal of the agent in that box.
    pub(super) fn peeked_id(&self) -> Option<String> {
        self.popup_terminal_id
            .clone()
            .filter(|_| self.peeked().is_some())
    }

    /// Whether the program in the box gets the keys.
    pub(super) fn peek_is_direct(&self) -> bool {
        self.peek.direct && self.peeked().is_some_and(|peek| !is_over(peek.state))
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

    fn draft_key(&self) -> Option<(ClientEndpointId, String)> {
        Some((self.active_endpoint_id.clone(), self.peeked_id()?))
    }

    pub(super) fn peek_view(&self) -> Option<PeekView<'_>> {
        let peek = self.peeked()?;
        let draft = self.peek.drafts.get(&self.draft_key()?);
        Some(PeekView {
            peek,
            draft: draft.filter(|draft| !draft.is_empty()),
            direct: self.peek_is_direct(),
        })
    }

    fn edit(&mut self, change: impl FnOnce(&mut TextEditor)) {
        let Some(key) = self.draft_key() else { return };
        change(
            self.peek
                .drafts
                .entry(key)
                .or_insert_with(TextEditor::with_lines),
        );
    }

    /// A key while the box is open. What the program should get is given back.
    pub(super) fn route_peek_key(
        &mut self,
        key: &crate::input::TerminalKey,
        out: &mut ClientShellInput,
    ) -> Option<ClientInputTarget> {
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        // A key that is held down since before must not send or close anything.
        let held = key.kind == crossterm::event::KeyEventKind::Repeat;
        let command = match code {
            KeyCode::Tab if modifiers.is_empty() => Some(PeekCommand::Switch),
            _ if self.peek_is_direct() => {
                return self.popup_terminal_id.clone().map(ClientInputTarget::Popup);
            }
            KeyCode::Esc => Some(PeekCommand::Close),
            KeyCode::Enter if modifiers.is_empty() => Some(PeekCommand::Send),
            KeyCode::Enter if matches!(modifiers, KeyModifiers::SHIFT | KeyModifiers::ALT) => {
                Some(PeekCommand::NewLine)
            }
            KeyCode::Char('j') if modifiers == KeyModifiers::CONTROL => Some(PeekCommand::NewLine),
            _ => None,
        };
        out.repaint = true;
        if let Some(command) = command {
            if !held || command == PeekCommand::NewLine {
                self.run_peek_command(command, out);
            }
            return None;
        }
        let width = self.peek.width;
        self.edit(|draft| match code {
            KeyCode::Up | KeyCode::Down if modifiers.is_empty() => {
                draft.go_row(width, code == KeyCode::Down);
            }
            _ => {
                draft.handle_key(key);
            }
        });
        None
    }

    /// Whether the field takes what is typed now.
    pub(super) fn types_into_peek(&self) -> bool {
        self.overlay.is_none()
            && self.mode == ClientShellMode::Terminal
            && self.peeked().is_some()
            && !self.peek_is_direct()
    }

    /// Text that was typed or pasted while the box is open.
    pub(super) fn take_peek_text(
        &mut self,
        event: ClientPaneInputEvent,
        out: &mut ClientShellInput,
    ) {
        let target = self
            .popup_terminal_id
            .clone()
            .filter(|_| self.peek_is_direct());
        match (event, target) {
            (event, Some(target)) => {
                super::push_target_event(ClientInputTarget::Popup(target), event, out);
            }
            (ClientPaneInputEvent::TextCommit(text) | ClientPaneInputEvent::Paste(text), None) => {
                self.edit(|draft| {
                    draft.insert(&text);
                });
                out.repaint = true;
            }
            _ => {}
        }
    }

    pub(super) fn run_peek_command(&mut self, command: PeekCommand, out: &mut ClientShellInput) {
        out.repaint = true;
        let (Some(peek), Some(target)) = (self.peeked(), self.peeked_id()) else {
            return;
        };
        let sending = peek.message.as_ref().is_some_and(|message| !message.failed);
        let takes_text = matches!(
            peek.state,
            PeekState::Idle | PeekState::Working | PeekState::Unknown
        ) && !sending;
        match command {
            PeekCommand::Switch => self.peek.direct = !self.peek_is_direct(),
            PeekCommand::NewLine => self.edit(|draft| {
                draft.insert("\n");
            }),
            PeekCommand::Close => {
                self.push_endpoint_method(Method::PopupClose(Default::default()), out);
            }
            PeekCommand::Send => {
                let Some(key) = self.draft_key() else { return };
                let draft = self
                    .peek
                    .drafts
                    .get(&key)
                    .filter(|draft| !draft.trim().is_empty());
                let Some(text) = draft
                    .map(|draft| draft.as_str().to_owned())
                    .filter(|_| takes_text)
                else {
                    return;
                };
                let method = Method::AgentMessage(AgentMessageParams {
                    target,
                    text: text.clone(),
                });
                let kind = PendingEndpointKind::AgentMessage {
                    to: key.clone(),
                    text,
                };
                if self.push_endpoint_method_with_kind(method, kind, out) {
                    self.peek.drafts.remove(&key);
                }
            }
        }
    }

    /// Looks at the box in the picture that just came: a text that did not get there is in its
    /// field again. `was_open` says whether there was a box before.
    pub(super) fn follow_peek(&mut self, was_open: bool) {
        let failed = self.peeked().and_then(|peek| peek.message.clone());
        let is_open = self.peeked().is_some();
        if was_open && !is_open {
            self.peek.left = Some(Instant::now());
        }
        let (Some(message), Some(to)) = (failed.filter(|message| message.failed), self.draft_key())
        else {
            return;
        };
        let boot = self.pane_surface.as_ref().map(|surface| surface.boot_id.clone());
        let this = (boot.unwrap_or_default(), message.number);
        if self.peek.given_back.get(&to) != Some(&this) {
            self.peek.given_back.insert(to.clone(), this);
            self.give_message_back(to, message.text);
        }
    }

    /// Whether this Escape came for a box that closed a moment ago.
    pub(super) fn is_late_escape(&self, key: &crate::input::TerminalKey) -> bool {
        let left = self.peek.left.is_some_and(|at| at.elapsed() < LATE);
        left && key.code == KeyCode::Esc && key.modifiers.is_empty()
    }

    /// A message did not get there: it is in the field again, before what was written since.
    pub(super) fn give_message_back(&mut self, to: (ClientEndpointId, String), text: String) {
        let mut draft = TextEditor::with_lines();
        draft.insert(&text);
        if let Some(later) = self
            .peek
            .drafts
            .remove(&to)
            .filter(|later| !later.is_empty())
        {
            draft.insert("\n");
            draft.insert(&later);
        }
        self.peek.drafts.insert(to, draft);
    }

    /// The mouse while the box is open. False when it is for something beside the panes.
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
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            if let Some((_, command)) = self.hits.peek_keys.iter().find(|(rect, _)| on(*rect)) {
                self.run_peek_command(*command, out);
                return true;
            }
            if on(self.hits.peek_field) || on(hit.inner_rect) {
                self.peek.direct = on(hit.inner_rect);
                out.repaint = true;
            }
        }
        let on_title = on(hit.rect) && point.1 == hit.rect.y;
        let is_right = mouse.kind == MouseEventKind::Down(MouseButton::Right);
        if on_title && is_right && self.config.mouse_capture {
            self.open_pane_context_menu(hit.pane_id, mouse.column, mouse.row, None);
            out.repaint = true;
            return true;
        }
        if on(hit.rect) {
            self.popup_mouse(hit, mouse, out);
            return true;
        }
        size.is_some_and(|(cols, rows)| on(self.layout(cols, rows).pane_surface))
    }

    pub(super) fn keep_child(&mut self, target: String, out: &mut ClientShellInput) {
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
                ends_too: self.ends_with(vec![target.clone()]),
                end_agent: Some(target),
            },
        ));
        out.repaint = true;
    }
}
