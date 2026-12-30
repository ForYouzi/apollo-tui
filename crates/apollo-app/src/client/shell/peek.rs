//! The box over the tab with an agent that another one started: its screen, a field for text to
//! it, and the keys that need no prefix.

use crossterm::event::{KeyCode, KeyModifiers};

use super::render::{display_width, put_cells};
use super::tree_render::notebook;
use super::*;
use crate::api::schema::{
    AgentMessageParams, AgentReattachParams, AgentStatus, AgentTarget, Method,
};
use crate::protocol::endpoint::Starter;
use crate::protocol::{ClientPaneInputEvent, ClientShellAgent, CursorState};

/// The field grows with its text up to this, over the last rows of the screen.
const FIELD_ROWS: usize = 5;
const NARROW: u16 = 60;

/// What a person began to write to each agent, and who has the keys now.
#[derive(Default)]
pub(super) struct Peek {
    drafts: HashMap<(ClientEndpointId, String), TextEditor>,
    /// The program has the keys, not the field.
    pub(super) direct: bool,
    /// The width of the field on the last picture.
    width: u16,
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
    agent: &'a ClientShellAgent,
    starter: &'a str,
    draft: Option<&'a TextEditor>,
    direct: bool,
}

impl PeekView<'_> {
    fn is_asking(&self) -> bool {
        self.agent.agent_status == AgentStatus::Blocked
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
        let (icon, ink) = notebook::cli_icon(tree::cli_kind(self.agent), &config.tab_look);
        let ink = tree_render::signal_color(ink.unwrap_or(palette.text), palette.panel_bg);
        let x = put_cells(buffer, outer.x + 1, outer.y, right, " ", base);
        let sign = base.add_modifier(Modifier::DIM);
        let x = put_cells(buffer, x, outer.y, right, families::SIGN, sign);
        let x = put_cells(buffer, x, outer.y, right, " ", base);
        let x = put_cells(buffer, x, outer.y, right, icon, base.fg(ink));
        let title = format!(
            " {} · {} · from {} ",
            tree::agent_label(self.agent),
            status_text(self.agent.agent_status),
            self.starter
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
                let hint = match self.is_asking() {
                    true => "Tab to answer with keys".to_owned(),
                    false => format!("Message to {}", tree::agent_label(self.agent)),
                };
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
        if self.direct {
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
                ("tab", "keys to the program", PeekCommand::Switch),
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
    /// The agent in the box over the tab, and who started it.
    pub(super) fn peeked(&self) -> Option<(&ClientShellAgent, &Starter)> {
        let terminal = self.popup_terminal_id.as_deref()?;
        let endpoint = self
            .endpoints
            .iter()
            .find(|e| e.endpoint_id == self.active_endpoint_id)?;
        let agents = &endpoint.snapshot.as_deref()?.agents;
        let agent = agents.iter().find(|agent| agent.pane_id == terminal)?;
        Some((
            agent,
            families::starter_of(endpoint.facts.as_deref(), agent)?,
        ))
    }

    /// The pane or the agent without one that has the attention of the person.
    pub(super) fn looked_at_id(&self) -> Option<String> {
        let peeked = self.peeked().map(|(agent, _)| agent.pane_id.clone());
        peeked.or_else(|| self.focused_pane_id())
    }

    /// The agent that the person looks at, while it works.
    pub(super) fn working_agent(&self) -> Option<String> {
        let id = self.looked_at_id()?;
        let agents = &self.snapshot.as_deref()?.agents;
        let agent = agents.iter().find(|agent| agent.pane_id == id)?;
        (agent.agent_status == AgentStatus::Working).then_some(id)
    }

    fn draft_key(&self) -> Option<(ClientEndpointId, String)> {
        let (agent, _) = self.peeked()?;
        Some((self.active_endpoint_id.clone(), agent.pane_id.clone()))
    }

    pub(super) fn peek_view(&self) -> Option<PeekView<'_>> {
        let (agent, starter) = self.peeked()?;
        let draft = self.peek.drafts.get(&self.draft_key()?);
        Some(PeekView {
            agent,
            starter: &starter.name,
            draft: draft.filter(|draft| !draft.is_empty()),
            direct: self.peek.direct,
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
        let command = match code {
            KeyCode::Tab if modifiers.is_empty() => Some(PeekCommand::Switch),
            _ if self.peek.direct => {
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
            self.run_peek_command(command, out);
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

    /// Text that was typed or pasted while the box is open.
    pub(super) fn take_peek_text(
        &mut self,
        event: ClientPaneInputEvent,
        out: &mut ClientShellInput,
    ) {
        let target = self.popup_terminal_id.clone().filter(|_| self.peek.direct);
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
        let Some((agent, _)) = self.peeked() else {
            return;
        };
        let (target, asks) = (
            agent.pane_id.clone(),
            agent.agent_status == AgentStatus::Blocked,
        );
        match command {
            PeekCommand::Switch => self.peek.direct = !self.peek.direct,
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
                    .filter(|_| !asks)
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
        let method = Method::AgentReattach(AgentReattachParams {
            target,
            workspace_id: None,
            tab_id: None,
            tab_label: None,
            split: None,
            focus: true,
        });
        self.push_endpoint_method(method, out);
    }

    pub(super) fn interrupt_agent(&mut self, target: String, out: &mut ClientShellInput) {
        self.push_endpoint_method(Method::AgentInterrupt(AgentTarget { target }), out);
    }

    pub(super) fn ask_to_end_agent(&mut self, target: String, out: &mut ClientShellInput) {
        let agents = self.snapshot.as_deref().map(|snapshot| &snapshot.agents);
        let agent = agents.and_then(|agents| agents.iter().find(|agent| agent.pane_id == target));
        let Some(agent) = agent else { return };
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
                title: format!("End {}?", tree::agent_label(agent)),
                detail: "Its program ends now.".into(),
                end_agent: Some(target),
            },
        ));
        out.repaint = true;
    }
}
