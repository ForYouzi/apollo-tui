//! What a person types before the pane is there that it is for: while the window starts, while a new
//! tab, split, workspace or popup is on its way, and while the window changes to another machine.
//!
//! Every key waits, Apollo's own too, and is played as if it came now once the new pane is in front:
//! so `new tab, ls, Enter, close pane` act in the order they were pressed. The program that was in
//! front before gets none of it. When the pane never comes, or the person went elsewhere, or it takes
//! too long, all of it is dropped, and the rest of the line too: a part could be a command of its own.
//! A person is told once that it was.
//!
//! What waits has one owner: the program that the answer names, or the one that had the focus when it
//! was typed. Another one never gets it, whatever pane that one is in. A line whose beginning was
//! dropped is dropped to its end, or until a person pauses, also when something else has the focus by
//! then.

use std::time::{Duration, Instant};

use super::*;
use crate::api::schema::{Method, ResponseResult};
use crate::core::PAUSE;
use crate::raw_input::RawInputEvent;
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};

/// How long keys wait, from the first one on.
const LONGEST: Duration = Duration::from_secs(10);
/// When a pane is made it is in front at once. If it is not, it ended or something else is in front.
const IN_FRONT: Duration = Duration::from_secs(1);
/// The notice about keys that nobody got.
const NOT_SENT: &str = "keys_not_sent";
const UNSENT: &str = "Your keys were not sent";

/// Why keys are dropped: a word for the log, and what a person reads. The log never has text that
/// came from elsewhere.
struct Why(&'static str, String);

impl Why {
    fn new(word: &'static str, text: impl Into<String>) -> Self {
        Self(word, text.into())
    }

    /// The person chose it, so no other notice says it better.
    fn elsewhere() -> Self {
        Self::new(ELSEWHERE, "You went elsewhere.")
    }
}

const ELSEWHERE: &str = "elsewhere";

/// What a person typed for a machine that is out of reach.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keys {
    Enter,
    Any,
}

/// What became of the keys for a machine whose line is lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unsent {
    /// The process for it here still keeps them, and it can be back in time.
    Wait,
    /// A person knows that nobody gets them, until the line is back.
    Told,
}

/// A program that a person types for. Another one can come into the same pane.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Recipient {
    /// The pane in the tab in front, or the terminal of a card.
    pane: String,
    /// Its machine, how often the line there was lost, its core, and its terminal there. None while
    /// no layout says it.
    program: Option<(ClientEndpointId, u64, String, String)>,
}

impl Recipient {
    fn is(&self, other: &Self) -> bool {
        let unknown = self.program.is_none() || other.program.is_none();
        self.pane == other.pane && (unknown || self.program == other.program)
    }
}

/// What gets the keys.
#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// A new pane that nobody knows yet.
    New,
    Pane(String),
    /// The card of an agent without a pane, by its terminal.
    Card(String),
    Tab(String),
    Workspace(String),
    /// Where a request such as `pane to the right` leads. Only its answer says that.
    Next,
}

/// A person opened something that gets the focus, or went elsewhere while that was on its way.
struct Opening {
    endpoint: ClientEndpointId,
    /// The request whose answer comes next, or a name for what has several of them.
    request: String,
    place: Place,
    /// The program in it, once that is known.
    program: Option<Recipient>,
    /// Since when it is ready.
    made: Option<Instant>,
    /// It is on a machine that is not in front yet. The change there comes after it.
    is_elsewhere: bool,
    /// Only the focus moves. What the window does with a key doesn't wait for that.
    is_step: bool,
}

/// Why keys that nobody got were dropped.
struct Unsaid {
    text: String,
    /// The end of the notice that was there before. A newer one says it better. Without this none
    /// does, as the person chose it.
    before: Option<Option<Instant>>,
}

/// Where a click that waits went. The pane can be elsewhere by then.
struct Click {
    /// Its place among the events that wait.
    at: usize,
    on: Recipient,
    room: Rect,
}

/// A machine that the person goes to, and what there.
struct Machine {
    id: ClientEndpointId,
    target: Option<ClientEndpointFocusTarget>,
    /// The program that started there, when the window goes to one.
    program: Option<Recipient>,
    /// The end of the notice that was there before, which says nothing about this change.
    notice: Option<Instant>,
}

#[derive(Default)]
pub(super) struct TypingAhead {
    /// Since when the window waits for the first picture of its session.
    starts: Option<Instant>,
    opening: Option<Opening>,
    /// It is in front when the change to it is over, and no pane gets keys before.
    machine: Option<Machine>,
    /// The end of the notice that was there when the wait began.
    before: Option<Instant>,
    unsaid: Option<Unsaid>,
    /// There is a new notice about keys that nobody got.
    told: bool,
    /// How many waits had a name of their own.
    named: u64,
    popup: bool,
    held: Vec<RawInputEvent>,
    /// Who gets all of that.
    owner: Option<Recipient>,
    clicks: Vec<Click>,
    since: Option<Instant>,
    /// When the last of it was typed.
    typed: Option<Instant>,
    /// Since when nothing but the picture is missing.
    undrawn: Option<Instant>,
    /// It took too long, so keys do what they always do.
    late: bool,
    /// When something of a line was dropped whose end did not come yet.
    lost: Option<Instant>,
    /// When a part of a line went out whose end did not come yet, and to which machine.
    sent: Option<(Instant, ClientEndpointId)>,
    /// That was a choice which led nowhere, and nothing was typed since.
    refused: bool,
    /// The person went elsewhere with a part of a line. Later a new line can begin there, but not
    /// with the Enter of that one.
    lone: Option<Instant>,
}

impl TypingAhead {
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    fn goes_on(&mut self, lost: &RawInputEvent, now: Instant) {
        if let Some(ends) = ends_line(lost) {
            self.lost = (!ends).then_some(now);
        }
    }
}

impl ClientShellState {
    /// Nobody gets what waits. Says whether that was something that a person typed.
    fn drop_early(&mut self, Why(word, text): Why, now: Instant) -> bool {
        self.ahead.since = None;
        self.ahead.owner = None;
        self.ahead.undrawn = None;
        self.ahead.clicks.clear();
        let typed = self.ahead.typed.take();
        let mut dropped = std::mem::take(&mut self.ahead.held);
        if dropped.is_empty() {
            return false;
        }
        tracing::info!("dropped {} early keys: {word}", dropped.len());
        let by_person = word == ELSEWHERE;
        let is_typed = dropped.iter().any(|event| ends_line(event).is_some());
        if is_typed {
            let before = (!by_person).then_some(self.ahead.before);
            self.ahead.unsaid = Some(Unsaid { text, before });
        }
        if self.mode == ClientShellMode::Prefix {
            // These were commands, and no line. Esc still leaves control mode, or else what comes
            // next would be commands too. A line can begin after it.
            let Some(at) = dropped.iter().rposition(is_escape) else {
                return is_typed;
            };
            self.ahead.held.extend(dropped.drain(..=at).next_back());
        }
        if dropped.iter().rev().find_map(ends_line) == Some(false) {
            // Who went elsewhere knows it, and begins anew after a pause.
            self.ahead.lost = if by_person { typed } else { Some(now) };
            self.ahead.lone = by_person.then_some(now);
        }
        is_typed
    }

    /// A part of a line did not reach its program.
    pub(crate) fn line_is_lost(&mut self, now: Instant) {
        self.ahead.lost = Some(now);
    }

    /// The process for this machine kept what was typed while its line was lost, and ended with it.
    pub(super) fn kept_is_lost(&mut self, machine: &ClientEndpointId) {
        if let Some((last, _)) = self.ahead.sent.take_if(|(_, to)| to == machine) {
            self.line_is_lost(last);
        }
    }

    /// A command with a popup begins. Keys are for that now, and for nothing older.
    pub(super) fn waits_for_popup(&mut self) {
        self.ahead.opening = None;
        self.drop_early(Why::elsewhere(), Instant::now());
        self.note_wait();
        self.ahead.late = false;
    }

    /// Nobody gets this, nor the rest of its line.
    pub(super) fn drop_typed(&mut self, event: &RawInputEvent, why: &str) {
        if let Some(ends) = ends_line(event) {
            self.ahead.lost = (!ends).then(Instant::now);
            self.ahead.unsaid = Some(Unsaid { text: why.into(), before: None });
        }
    }

    /// The person chose something that is not there. What is in front stays, and what was typed
    /// right after the choice is not for that.
    pub(super) fn choice_refused(&mut self) {
        let now = Instant::now();
        self.ahead.opening = None;
        self.drop_early(Why::elsewhere(), now);
        self.ahead.lost = Some(now);
        self.ahead.refused = true;
    }

    /// Says once that keys were dropped, and why.
    pub(super) fn say_unsent(&mut self) -> bool {
        let Some(Unsaid { text, before }) = self.ahead.unsaid.take() else {
            return false;
        };
        let newer = self.visible_endpoint_notice.as_ref().filter(|notice| {
            before.is_some_and(|before| Some(notice.deadline) != before) && notice.key.code != NOT_SENT
        });
        let text = newer.map_or(text, |notice| match notice.key.kind {
            ClientEndpointNoticeKind::Failed => format!("{}. {}", notice.title, notice.body),
            _ => notice.body.clone(),
        });
        let is_new = self.push_endpoint_notice(ClientEndpointNoticeKind::Failed, NOT_SENT, UNSENT, text);
        self.ahead.told |= is_new;
        is_new
    }

    /// Another notice says it.
    pub(super) fn keys_are_said(&mut self) {
        self.ahead.unsaid = None;
    }

    /// Whether there is a notice about keys that is not drawn yet.
    pub(crate) fn take_told(&mut self) -> bool {
        std::mem::take(&mut self.ahead.told)
    }

    /// A notice has to be drawn.
    pub(crate) fn note_told(&mut self, is_told: bool) {
        self.ahead.told |= is_told;
    }

    /// The machine in front did not get a picture or a file.
    pub(crate) fn not_brought(&mut self) {
        self.line_is_lost(Instant::now());
        let id = self.active_endpoint_id.clone();
        let is_told = self.note_typing(&id, Some(Keys::Any), false);
        self.note_told(is_told);
    }

    fn note_wait(&mut self) {
        self.ahead.before = self.visible_endpoint_notice.as_ref().map(|notice| notice.deadline);
    }

    fn expire_early(&mut self, now: Instant) {
        if self.ahead.since.is_some_and(|since| now - since >= LONGEST) {
            let text = match &self.ahead.machine {
                Some(machine) => self.not_in_front(&machine.id),
                None => "It took too long.".into(),
            };
            self.drop_early(Why::new("too late", text), now);
            self.ahead.late = true;
        }
        // After so long without a picture the first key is one to leave the window with.
        let hangs = self.ahead.starts.is_some_and(|starts| now - starts >= LONGEST);
        self.ahead.late |= hangs && self.ahead.held.is_empty();
    }

    /// A picture of the session will come, and keys wait for it.
    pub(crate) fn expects_picture(&mut self, now: Instant) {
        self.ahead.starts = Some(now);
    }

    /// Whether what is typed now is for a pane that is not there yet.
    pub(super) fn types_ahead(&self) -> bool {
        self.ahead.starts.is_some()
            || self.ahead.opening.is_some()
            || self.ahead.machine.is_some()
            || self.popup_pending
    }

    /// The person goes to another machine.
    pub(super) fn goes_elsewhere(&self) -> bool {
        self.ahead.machine.is_some()
    }

    /// Whether the notice is about keys for a machine that the window still changes to. It was just
    /// drawn, so the end of the change does not take it away.
    pub(super) fn tells_about_keys(&self) -> bool {
        let (Some(machine), Some(notice)) = (&self.ahead.machine, &self.visible_endpoint_notice) else {
            return false;
        };
        notice.key.code == NOT_SENT && Some(notice.deadline) != machine.notice
    }

    /// Finds the change to another machine that an event began. The next one can be in the same write.
    pub(super) fn note_machine_change(&mut self, actions: &[ClientShellAction]) {
        let change = actions.iter().rev().find_map(|action| match action {
            ClientShellAction::ActivateEndpoint { endpoint_id, target, .. } => Some((endpoint_id, target)),
            _ => None,
        });
        if let Some((machine, target)) = change {
            self.goes_to_machine(machine, target.as_ref(), Instant::now());
        }
    }

    /// The window will change to this machine. Keys are for what is in front there.
    pub(crate) fn goes_to_machine(
        &mut self,
        id: &ClientEndpointId,
        target: Option<&ClientEndpointFocusTarget>,
        now: Instant,
    ) {
        let goes_there = match &self.ahead.machine {
            Some(machine) => machine.id == *id && machine.target.as_ref() == target,
            None => *id == self.active_endpoint_id && !target.is_some_and(|target| self.leads_away(target)),
        };
        if goes_there {
            return;
        }
        // A window can start with this change. What was typed before is for its first picture.
        let starts = self.ahead.starts.is_some()
            && self.ahead.machine.is_none()
            && self.ahead.opening.is_none();
        // What was typed since a start on that machine is for what started, and for nothing else there.
        let started = self.ahead.opening.take_if(|one| {
            one.is_elsewhere && one.endpoint == *id && one.place.is(target)
        });
        if !starts && started.is_none() {
            self.ahead.opening = None;
            self.drop_early(Why::elsewhere(), now);
        }
        self.note_wait();
        self.ahead.late = false;
        self.ahead.machine = Some(Machine {
            id: id.clone(),
            target: target.cloned(),
            program: started.and_then(|started| started.program),
            notice: self.ahead.before,
        });
    }

    /// The window can't go where the person asked. What was in front stays there, or what the
    /// change before this one leads to, and neither gets these keys.
    pub(crate) fn machine_refused(&mut self, now: Instant) {
        self.drop_early(Why::new("refused", "The window can't go there."), now);
        self.say_unsent();
    }

    fn not_in_front(&self, machine: &ClientEndpointId) -> String {
        format!("{} is not in front", self.endpoint_label(machine))
    }

    /// Whether the change to another machine still goes on, and whether the machine in front takes
    /// keys. Once the change is over, that machine gets what was typed, or nobody when it is another
    /// one. Gives whether there is a new notice to draw.
    pub(crate) fn machine_change(&mut self, goes_on: bool, takes_keys: bool, now: Instant) -> bool {
        self.expire_early(now);
        self.note_owner();
        if let Some(machine) = self.ahead.machine.take_if(|_| !goes_on) {
            if machine.id != self.active_endpoint_id || !takes_keys {
                let text = self.not_in_front(&machine.id);
                self.drop_early(Why::new("not in front", text), now);
            }
        }
        self.say_unsent();
        self.take_told()
    }

    /// A person typed for this machine. Says once for each loss that it got nothing. Gives whether
    /// the screen has to be drawn again.
    pub(crate) fn note_typing(&mut self, id: &ClientEndpointId, keys: Option<Keys>, is_there: bool) -> bool {
        let Some(keys) = keys else { return false };
        let Some(endpoint) = self.endpoints.iter_mut().find(|one| one.endpoint_id == *id) else {
            return false;
        };
        if is_there {
            if endpoint.reach() != ClientEndpointStatus::Online {
                endpoint.unsent.get_or_insert(Unsent::Wait);
            }
            return false;
        }
        let asks = matches!(
            endpoint.status,
            ClientEndpointStatus::Attention | ClientEndpointStatus::Disabled
        );
        if asks && keys == Keys::Enter {
            self.connect_again(id);
            return true;
        }
        self.tell_unsent(id)
    }

    pub(super) fn tell_unsent(&mut self, id: &ClientEndpointId) -> bool {
        let Some(endpoint) = self.endpoints.iter_mut().find(|one| one.endpoint_id == *id) else {
            return false;
        };
        if endpoint.snapshot.is_none() || endpoint.unsent.replace(Unsent::Told) == Some(Unsent::Told) {
            return false;
        }
        let body = format!("{} is away. They are not sent later either.", endpoint.label);
        self.push_endpoint_notice(ClientEndpointNoticeKind::Failed, NOT_SENT, UNSENT, body)
    }

    /// Nobody got what was typed, for another reason than that its machine is away.
    pub(super) fn say_not_sent(&mut self, why: &str) -> bool {
        self.push_endpoint_notice(ClientEndpointNoticeKind::Failed, NOT_SENT, UNSENT, why)
    }

    /// A click on a pane of the other machine, whose first picture is there already. The keys after
    /// it are for that pane, so it waits with them.
    fn clicks_ahead(&self, mouse: &crossterm::event::MouseEvent) -> bool {
        use crossterm::event::{MouseButton, MouseEventKind};
        let waits = self.ahead.held.iter().any(|event| matches!(event, RawInputEvent::Mouse(_)));
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let machine = self.ahead.machine.as_ref();
                let is_drawn = machine.is_some_and(|machine| machine.id == self.active_endpoint_id)
                    && self.hits.panes_of.as_ref() == Some(&self.active_endpoint_id);
                let point = (mouse.column, mouse.row);
                is_drawn && self.hits.panes.iter().any(|pane| super::contains(pane.inner_rect, point))
            }
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left) => waits,
            _ => false,
        }
    }

    /// A key for the window itself while only the focus moves, with nothing typed before it.
    fn is_for_window(&self, event: &RawInputEvent) -> bool {
        let only_steps = self.ahead.opening.as_ref().is_some_and(|one| one.is_step)
            && self.ahead.held.is_empty()
            && self.ahead.starts.is_none()
            && self.ahead.machine.is_none()
            && !self.popup_pending;
        only_steps && self.is_command(event) && !self.is_about_focus(event)
    }

    /// A command that ends something where the focus is, or that is no plain one of the window. It
    /// waits until the focus is where the person went.
    fn is_about_focus(&self, event: &RawInputEvent) -> bool {
        use crate::input::{resolve_direct_binding, resolve_prefix_binding, KeybindAction as Action, KeybindMatch};
        let RawInputEvent::Key(key) = event else { return false };
        let bindings = &self.config.keybinds.keybinds;
        let found = match self.mode {
            _ if self.config.keybinds.matches_prefix(key) || key.code == KeyCode::Esc => return false,
            ClientShellMode::Prefix => resolve_prefix_binding(bindings, key),
            ClientShellMode::Terminal => resolve_direct_binding(bindings, key),
            _ => return false,
        };
        let Some(KeybindMatch::Action(action)) = found else { return true };
        matches!(
            action,
            Action::ClosePane
                | Action::CloseTab
                | Action::CloseWorkspace
                | Action::ClearPane
                | Action::RemoveWorktree
        )
    }

    /// Whether this key is for the window, whatever pane has the focus.
    fn is_command(&self, event: &RawInputEvent) -> bool {
        let RawInputEvent::Key(key) = event else { return false };
        self.mode != ClientShellMode::Terminal
            || self.config.keybinds.matches_prefix(key)
            || crate::input::resolve_direct_binding(&self.config.keybinds.keybinds, key).is_some()
    }

    /// Keeps a key for later, or gives it back to be handled now.
    pub(super) fn hold(&mut self, event: RawInputEvent, now: Instant) -> Option<RawInputEvent> {
        match &event {
            RawInputEvent::Key(key) if matches!(key.code, KeyCode::Modifier(_)) => return Some(event),
            // The end of a key goes where its beginning went.
            RawInputEvent::Key(key) if key.kind == KeyEventKind::Release => {
                let mut held = self.ahead.held.iter();
                let waits = held.any(|event| matches!(event, RawInputEvent::Key(one) if one.code == key.code));
                if !waits {
                    return Some(event);
                }
                self.ahead.held.push(event);
                return None;
            }
            RawInputEvent::Key(_) | RawInputEvent::Text(_) | RawInputEvent::Paste(_) => {}
            RawInputEvent::Mouse(mouse) if self.clicks_ahead(mouse) => {}
            _ => return Some(event),
        }
        // It ends the drag, and is for nobody else.
        if self.drags_a_program() {
            return Some(event);
        }
        self.expire_early(now);
        // A dialog has the keyboard, and so has a popup. That of a machine has it once it is in front.
        let has_popup = self.popup_target().is_some() && self.ahead.machine.is_none();
        if self.overlay.is_some() || self.awaiting_workspace() {
            // The Enter of a line that was pasted over a place would accept the place.
            let places = matches!(self.overlay, Some(ClientShellOverlay::Place(_)));
            if places && is_enter(&event) && self.ends_early_line() {
                self.ahead.lost = None;
                return None;
            }
            return Some(event);
        }
        // The rest of a line that was dropped is for nobody, whatever has the focus now.
        let is_command = !has_popup && self.is_command(&event);
        if !is_command && self.ends_early_line() {
            if std::mem::take(&mut self.ahead.refused) {
                self.drop_typed(&event, "What you chose was not done.");
            }
            self.ahead.goes_on(&event, now);
            return None;
        }
        if is_command {
            // The person can go on with that line after it.
            self.ahead.lost = self.ahead.lost.filter(|_| self.ends_early_line()).map(|_| now);
        } else {
            self.ahead.refused = false;
            if let Some(last) = self.ahead.lone.take_if(|_| ends_line(&event).is_some()) {
                if is_enter(&event) && now - last <= PAUSE {
                    return None;
                }
            }
        }
        if has_popup {
            return Some(event);
        }
        if !is_command && !self.types_ahead() {
            self.wait_for_engine(now);
        }
        if self.ahead.held.is_empty() && matches!(self.opening_ended(now), Some(Ok(()))) {
            self.ahead.opening = None;
        }
        if self.is_for_window(&event) {
            return Some(event);
        }
        if !self.ahead.late && (self.types_ahead() || !self.ahead.held.is_empty()) {
            // A key that is still down since before: it is not for the new pane, nor opens another.
            if is_repeat_of_none(&event, &self.ahead.held) {
                return None;
            }
            self.ahead.popup |= self.popup_pending;
            self.ahead.since.get_or_insert(now);
            self.ahead.typed = ends_line(&event).map(|_| now).or(self.ahead.typed);
            self.note_click(&event);
            self.ahead.held.push(event);
            self.note_owner();
            return None;
        }
        if self.ahead.late && self.ahead.starts.is_some() {
            // It can still leave the window, and there is no pane that could get it.
            self.ahead.goes_on(&event, now);
            return Some(event);
        }
        if !is_command {
            self.ahead.lost = None;
        }
        if let Some(ends) = ends_line(&event).filter(|_| !is_command) {
            let machine = self.focused_pane_id().and_then(|pane| self.far_target(&pane)).map(|(machine, _)| machine);
            let machine = machine.unwrap_or_else(|| self.active_endpoint_id.clone());
            self.ahead.sent = (!ends).then_some((now, machine));
        }
        Some(event)
    }

    fn note_click(&mut self, event: &RawInputEvent) {
        use crossterm::event::{MouseButton, MouseEventKind};
        let RawInputEvent::Mouse(mouse) = event else { return };
        if mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        let point = (mouse.column, mouse.row);
        let hit = self.hits.panes.iter().find(|pane| super::contains(pane.inner_rect, point));
        if let Some((pane, room)) = hit.map(|hit| (hit.pane_id.clone(), hit.inner_rect)) {
            let (at, on) = (self.ahead.held.len(), self.program_in(&pane));
            self.ahead.clicks.push(Click { at, on, room });
        }
    }

    /// The program in this pane of the tab in front, or of this card.
    fn program_in(&self, pane: &str) -> Recipient {
        let (machine, there) = match self.far_content(pane) {
            Some(far_panes::Content::Program { machine, pane }) => (machine, pane.as_str()),
            _ => (&self.active_endpoint_id, pane),
        };
        let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == *machine);
        let program = endpoint.and_then(|endpoint| {
            let facts = endpoint.facts.as_deref()?;
            let shared = facts.shared.as_ref()?;
            let is_card = facts.children.contains_key(there)
                || facts.from_far.iter().any(|far| far.agent.pane_id == there);
            let terminal = match is_card {
                true => there.to_owned(),
                false => shared.layout.panes().find(|(.., id, _)| *id == there)?.3.terminal.clone()?,
            };
            Some((machine.clone(), endpoint.losses, shared.core.clone(), terminal))
        });
        Recipient { pane: pane.to_owned(), program }
    }

    /// The program that gets what is typed now, once a person sees it.
    fn recipient(&self) -> Option<Recipient> {
        let chosen = self.chosen()?;
        if self.popup_target().is_some() || self.peeked_id().is_some() {
            return Some(chosen);
        }
        let surface = self.pane_surface.as_ref()?;
        let is_drawn = surface.panes.iter().any(|one| one.pane_id == chosen.pane) && self.is_drawn_there(&chosen.pane);
        is_drawn.then_some(chosen)
    }

    /// The program that has the focus, drawn or not.
    fn chosen(&self) -> Option<Recipient> {
        if let Some(ClientInputTarget::Popup(terminal)) = self.popup_target() {
            return Some(Recipient { pane: terminal, program: None });
        }
        if let Some(card) = self.peeked_id() {
            return Some(self.program_in(&card));
        }
        Some(self.program_in(&self.focused_pane_id()?))
    }

    /// Binds what waits to its program: the one that the answer named, or the first one that has the
    /// focus where the window went. It can end before it is drawn, and the next one gets nothing.
    fn note_owner(&mut self) {
        // A click says itself which pane it is for.
        let is_clicked = self.ahead.clicks.first().is_some_and(|click| click.at == 0);
        if self.ahead.held.is_empty() || self.ahead.owner.is_some() || is_clicked {
            return;
        }
        let opening = self.ahead.opening.as_ref();
        let machine = self.ahead.machine.as_ref();
        let named = opening.and_then(|one| one.program.as_ref()).or(machine.and_then(|one| one.program.as_ref()));
        if named.is_some() {
            self.ahead.owner = named.cloned();
            return;
        }
        let is_there = match (opening, machine) {
            (Some(opening), _) => !opening.is_elsewhere && self.is_front(&opening.place),
            (None, Some(machine)) => {
                machine.id == self.active_endpoint_id
                    && machine.target.as_ref().is_none_or(|target| !self.leads_away(target))
            }
            (None, None) => self.ahead.starts.is_none() && !self.popup_pending,
        };
        if is_there {
            self.ahead.owner = self.chosen();
        }
    }

    /// The engine of a far pane with the focus did not say yet that it has that pane. Keys wait for it.
    fn wait_for_engine(&mut self, now: Instant) {
        if self.peeked_id().is_some() {
            return;
        }
        let Some(pane) = self.focused_pane_id().filter(|pane| !self.is_confirmed_there(pane)) else {
            return;
        };
        self.note_wait();
        self.ahead.opening = Some(Opening {
            endpoint: self.active_endpoint_id.clone(),
            request: String::new(),
            program: Some(self.program_in(&pane)),
            place: Place::Pane(pane),
            made: Some(now),
            is_elsewhere: false,
            is_step: true,
        });
    }

    /// Moves the clicks that waited to where their panes are now. `Err` when one of them has no such
    /// place any more, and `None` while nothing is drawn.
    fn clicks_now(&mut self) -> Option<Result<(), ()>> {
        if self.ahead.clicks.is_empty() {
            return Some(Ok(()));
        }
        if self.hits.panes_of.as_ref() != Some(&self.active_endpoint_id) {
            return None;
        }
        if self.ahead.clicks.iter().any(|click| !click.on.is(&self.program_in(&click.on.pane))) {
            return Some(Err(()));
        }
        let ahead = &mut self.ahead;
        let ends = ahead.clicks.iter().skip(1).map(|click| click.at).chain([ahead.held.len()]);
        for (click, end) in ahead.clicks.iter().zip(ends) {
            let pane = self.hits.panes.iter().find(|pane| pane.pane_id == click.on.pane);
            let Some(room) = pane.map(|pane| pane.inner_rect) else { return Some(Err(())) };
            // The first of them is the press. The others can be beside the pane.
            for (at, event) in ahead.held[click.at..end].iter_mut().enumerate() {
                let RawInputEvent::Mouse(mouse) = event else { continue };
                mouse.column = (mouse.column + room.x).saturating_sub(click.room.x);
                mouse.row = (mouse.row + room.y).saturating_sub(click.room.y);
                if at == 0 && !super::contains(room, (mouse.column, mouse.row)) {
                    return Some(Err(()));
                }
            }
        }
        ahead.clicks.clear();
        Some(Ok(()))
    }

    /// The keys that waited, once what they are for is there.
    pub(crate) fn typed_ahead(&mut self, now: Instant) -> Option<Vec<RawInputEvent>> {
        if self.ahead.starts.is_some() && self.has_picture() {
            self.ahead.starts = None;
        }
        self.ahead.popup |= self.popup_pending;
        if self.ahead.popup && !self.popup_pending {
            self.ahead.popup = false;
            if self.popup_target().is_none() {
                self.drop_early(Why::new("no popup", "The popup did not start."), now);
            }
        }
        self.note_owner();
        if let Some(why) = self.opening_ended(now) {
            self.ahead.opening = None;
            if let Err(why) = why {
                self.drop_early(why, now);
            }
        }
        self.expire_early(now);
        self.say_unsent();
        if !self.types_ahead() {
            self.ahead.late = false;
        } else if !self.ahead.late {
            return None;
        }
        if self.ahead.held.is_empty() || self.overlay.is_some() || self.awaiting_workspace() {
            return None;
        }
        if let Err(why) = self.owner_is_there(now)? {
            self.drop_early(why, now);
            self.say_unsent();
            return None;
        }
        self.ahead.since = None;
        self.ahead.owner = None;
        self.ahead.undrawn = None;
        Some(std::mem::take(&mut self.ahead.held))
    }

    /// Whether what waited goes to the program that it is for. `None` while that is not drawn yet.
    fn owner_is_there(&mut self, now: Instant) -> Option<Result<(), Why>> {
        // That only leaves control mode.
        if self.mode == ClientShellMode::Prefix && self.ahead.held.iter().all(is_escape) {
            return Some(Ok(()));
        }
        let recipient = self.recipient();
        // Without any pane there are only commands for the window.
        if recipient.is_none() && self.focused_pane_id().is_some() {
            let since = *self.ahead.undrawn.get_or_insert(now);
            return (now - since >= IN_FRONT).then(|| Err(Why::new("not drawn", "It was not drawn in time.")));
        }
        let owner = self.ahead.owner.as_ref();
        if owner.is_some_and(|owner| recipient.is_none_or(|now| !owner.is(&now))) {
            return Some(Err(Why::new("another program", "Something else is in front.")));
        }
        let clicked = self.clicks_now()?;
        Some(clicked.map_err(|()| Why::new("clicked", "What you clicked is not there any more.")))
    }

    fn is_front(&self, place: &Place) -> bool {
        let Some(snapshot) = self.snapshot.as_deref() else { return false };
        match place {
            Place::New | Place::Next => false,
            Place::Pane(id) => snapshot.focused_pane_id.as_ref() == Some(id),
            Place::Card(id) => self.peeked_id().as_ref() == Some(id),
            Place::Tab(id) => snapshot.focused_tab_id.as_ref() == Some(id),
            Place::Workspace(id) => snapshot.focused_workspace_id.as_ref() == Some(id),
        }
    }

    /// Whether the place is in front now, or why it never will be.
    fn opening_ended(&self, now: Instant) -> Option<Result<(), Why>> {
        let opening = self.ahead.opening.as_ref()?;
        if opening.is_elsewhere {
            return None;
        }
        if opening.endpoint != self.active_endpoint_id {
            return Some(Err(Why::new("another machine", "Another machine is in front.")));
        }
        // The next picture can be here before the answer.
        let made = opening.made.or(opening.is_step.then_some(now))?;
        let is_front = self.is_front(&opening.place);
        if is_front && self.recipient().is_some() {
            return Some(Ok(()));
        }
        let why = match is_front {
            true => Why::new("not drawn", "It was not drawn in time."),
            false => Why::new("something else", "Something else is in front."),
        };
        (now - made >= IN_FRONT).then_some(Err(why))
    }

    /// An agent without a pane, which has a card.
    fn has_card(&self, id: &str) -> bool {
        let active = self.endpoints.iter().find(|one| one.endpoint_id == self.active_endpoint_id);
        let facts = active.and_then(|endpoint| endpoint.facts.as_deref());
        facts.is_some_and(|facts| {
            facts.children.contains_key(id) || facts.from_far.iter().any(|far| far.agent.pane_id == id)
        })
    }

    /// Whether another pane has the focus after this. Until then the keys would go to the one
    /// before, and that can be on another machine.
    fn moves_focus(&self, method: &Method) -> bool {
        let Some(snapshot) = self.snapshot.as_deref() else { return false };
        let is_far = |pane: &str| self.far_content(pane).is_some();
        match method {
            Method::PaneFocus(target) if self.has_card(&target.pane_id) => {
                self.peeked_id().as_ref() != Some(&target.pane_id)
            }
            Method::PaneFocus(target) => snapshot.focused_pane_id.as_ref() != Some(&target.pane_id),
            Method::TabFocus(target) => snapshot.focused_tab_id.as_ref() != Some(&target.tab_id),
            Method::WorkspaceFocus(target) => {
                snapshot.focused_workspace_id.as_ref() != Some(&target.workspace_id)
            }
            // What moves takes the focus along.
            Method::TabJoin(_) | Method::PaneStep(_) | Method::PaneMove(_) | Method::AgentReattach(_) => true,
            // Nobody knows before whether there is a pane on that side.
            Method::PaneFocusDirection(_) => {
                let mut panes = snapshot.panes.iter();
                let tab = snapshot.focused_tab_id.as_ref();
                panes.any(|pane| Some(&pane.tab_id) == tab && is_far(&pane.pane_id))
            }
            _ => false,
        }
    }

    /// Whether this is not in front on the machine in front.
    fn leads_away(&self, target: &ClientEndpointFocusTarget) -> bool {
        let Some(snapshot) = self.snapshot.as_deref() else { return false };
        let (front, id) = match target {
            ClientEndpointFocusTarget::Workspace(id) => (&snapshot.focused_workspace_id, id),
            ClientEndpointFocusTarget::Tab(id) => (&snapshot.focused_tab_id, id),
            ClientEndpointFocusTarget::Pane(id) if self.has_card(id) => {
                return self.peeked_id().as_ref() != Some(id);
            }
            ClientEndpointFocusTarget::Pane(id) => (&snapshot.focused_pane_id, id),
            #[cfg(windows)]
            ClientEndpointFocusTarget::Notification { pane_id, .. } => (&snapshot.focused_pane_id, pane_id),
        };
        front.as_ref() != Some(id)
    }

    /// A request goes out that moves the person: to something new, or elsewhere.
    pub(super) fn note_focus_request(&mut self, method: &Method, request: &str) {
        let place = match method {
            Method::TabCreate(params) if params.focus => Place::New,
            Method::WorkspaceCreate(params) if params.focus => Place::New,
            Method::PaneSplit(params) if params.focus => Place::New,
            // What has the focus already gets the keys at once.
            _ if self.ahead.opening.is_none() && !self.moves_focus(method) => return,
            Method::PaneFocus(target) if self.has_card(&target.pane_id) => Place::Card(target.pane_id.clone()),
            Method::PaneFocus(target) => Place::Pane(target.pane_id.clone()),
            Method::TabFocus(target) => Place::Tab(target.tab_id.clone()),
            Method::WorkspaceFocus(target) => Place::Workspace(target.workspace_id.clone()),
            _ => Place::Next,
        };
        // The main loop goes now where the person went before.
        let is_known = self.ahead.machine.as_ref().is_some_and(|machine| {
            machine.id == self.active_endpoint_id && place.is(machine.target.as_ref())
        }) || self.ahead.opening.as_ref().is_some_and(|one| !one.is_elsewhere && one.place == place);
        // Each start has its own keys.
        if place == Place::New || !is_known {
            self.drop_early(Why::elsewhere(), Instant::now());
        }
        self.note_wait();
        // A step while something starts waits like that one.
        let is_step = place != Place::New && self.ahead.opening.as_ref().is_none_or(|one| one.is_step);
        let program = match &place {
            Place::Pane(id) | Place::Card(id) => Some(self.program_in(id)),
            _ => None,
        };
        self.ahead.late = false;
        self.ahead.opening = Some(Opening {
            endpoint: self.active_endpoint_id.clone(),
            request: request.to_owned(),
            place,
            program,
            made: None,
            is_elsewhere: false,
            is_step,
        });
    }

    /// Something begins that needs more than one answer, and then the focus goes to it. Keys are for
    /// it. Gives the name of the wait.
    fn waits_for(&mut self, endpoint: ClientEndpointId, is_elsewhere: bool) -> String {
        self.drop_early(Why::elsewhere(), Instant::now());
        self.note_wait();
        self.ahead.named += 1;
        let request = format!("wait:{}", self.ahead.named);
        self.ahead.late = false;
        self.ahead.opening = Some(Opening {
            endpoint,
            request: request.clone(),
            place: Place::New,
            program: None,
            made: None,
            is_elsewhere,
            is_step: false,
        });
        request
    }

    /// Something starts on another machine, and the window goes there once it runs.
    pub(super) fn waits_elsewhere(&mut self, machine: &ClientEndpointId) -> String {
        self.waits_for(machine.clone(), true)
    }

    /// Something moves into the tab in front.
    pub(super) fn waits_for_move(&mut self) -> String {
        self.waits_for(self.active_endpoint_id.clone(), false)
    }

    /// Whether the person still waits for this, and did not go elsewhere.
    pub(super) fn still_waits(&self, wait: &str) -> bool {
        self.ahead.opening.as_ref().is_some_and(|one| one.request == wait)
    }

    /// What `wait` is for runs in this pane, as its machine names both.
    pub(super) fn started_in(&mut self, wait: &str, pane: &crate::api::schema::PaneInfo) {
        let Some(opening) = self.ahead.opening.as_ref().filter(|one| one.request == wait) else { return };
        let program = self.program_of(&opening.endpoint, pane);
        if let Some(opening) = self.ahead.opening.as_mut() {
            opening.place = Place::Pane(pane.pane_id.clone());
            opening.program = Some(program);
        }
    }

    /// A program that just started, which no layout says yet.
    fn program_of(&self, machine: &ClientEndpointId, pane: &crate::api::schema::PaneInfo) -> Recipient {
        let endpoint = self.endpoints.iter().find(|one| one.endpoint_id == *machine);
        let program = endpoint.and_then(|endpoint| {
            let core = endpoint.facts.as_deref()?.shared.as_ref()?.core.clone();
            Some((machine.clone(), endpoint.losses, core, pane.terminal_id.clone()))
        });
        Recipient { pane: pane.pane_id.clone(), program }
    }

    /// What `wait` is for is not there, so what was typed for it goes nowhere. Says whether there
    /// was something.
    pub(super) fn wait_failed(&mut self, wait: &str, why: &str) -> bool {
        self.ahead.opening.take_if(|one| one.request == wait).is_some()
            && self.drop_early(Why::new("refused", why), Instant::now())
    }

    /// What moved is this pane, and it gets the focus next.
    pub(super) fn move_goes_on(&mut self, wait: &str, pane: &str) {
        if let Some(opening) = self.ahead.opening.as_mut().filter(|one| one.request == wait) {
            opening.place = Place::Pane(pane.to_owned());
        }
    }

    /// In the new pane a program starts next, with this request. The keys are for that.
    pub(super) fn opening_goes_on(&mut self, pane: &str, request: String) {
        let opening = self.ahead.opening.as_mut();
        if let Some(opening) = opening.filter(|one| one.place == Place::Pane(pane.to_owned())) {
            opening.request = request;
            opening.made = None;
        }
    }

    pub(super) fn note_opening_answer(
        &mut self,
        request: &str,
        answer: Result<&ResponseResult, ()>,
    ) {
        let Some(opening) = self.ahead.opening.as_ref().filter(|opening| opening.request == request) else {
            return;
        };
        let now = Instant::now();
        let found = match (&opening.place, answer) {
            (
                Place::New,
                Ok(
                    ResponseResult::TabCreated { root_pane: pane, .. }
                    | ResponseResult::WorkspaceCreated { root_pane: pane, .. }
                    | ResponseResult::PaneInfo { pane },
                ),
            ) => Some(self.program_of(&opening.endpoint, pane)),
            (Place::Next, Ok(answer)) => focus_after(answer).map(|pane| self.program_in(pane)),
            _ => None,
        };
        let opening = self.ahead.opening.as_mut().expect("just seen");
        if let Some(program) = found {
            opening.place = Place::Pane(program.pane.clone());
            opening.program = Some(program);
        }
        if answer.is_ok() && !matches!(opening.place, Place::New | Place::Next) {
            opening.made = Some(now);
        } else {
            let text = if opening.place == Place::New { "It did not start." } else { "It was not done." };
            self.ahead.opening = None;
            self.drop_early(Why::new("refused", text), now);
        }
    }

    /// Another server answers from now on.
    pub(super) fn forget_opening(&mut self) {
        self.ahead.opening = None;
        self.ahead.popup = false;
        if self.ahead.machine.is_some() {
            return;
        }
        self.drop_early(Why::new("another session", "Apollo is another one there now."), Instant::now());
    }

    /// Whether what is typed now is the rest of a line whose beginning was dropped.
    pub(super) fn ends_early_line(&self) -> bool {
        self.ahead.lost.is_some_and(|last| last.elapsed() <= PAUSE)
    }

    /// As if the person did not type for a while.
    #[cfg(test)]
    pub(super) fn pauses(&mut self) {
        (self.ahead.lost, self.ahead.lone, self.ahead.refused) = (None, None, false);
    }
}

impl Place {
    /// Whether the window comes to this place with that target.
    fn is(&self, target: Option<&ClientEndpointFocusTarget>) -> bool {
        match (self, target) {
            (Self::Workspace(id), Some(ClientEndpointFocusTarget::Workspace(to)))
            | (Self::Tab(id), Some(ClientEndpointFocusTarget::Tab(to)))
            | (Self::Pane(id) | Self::Card(id), Some(ClientEndpointFocusTarget::Pane(to))) => id == to,
            _ => false,
        }
    }
}

/// The pane that has the focus after this.
fn focus_after(answer: &ResponseResult) -> Option<&str> {
    match answer {
        ResponseResult::PaneFocusDirection { focus } => focus.focused_pane_id.as_deref(),
        ResponseResult::PaneMove { move_result } => Some(&move_result.focused_pane_id),
        ResponseResult::TabJoin { join } => Some(&join.layout.focused_pane_id),
        ResponseResult::AgentInfo { agent } => Some(&agent.pane_id),
        ResponseResult::PaneInfo { pane } => Some(&pane.pane_id),
        _ => None,
    }
}

fn is_enter(event: &RawInputEvent) -> bool {
    matches!(event, RawInputEvent::Key(key) if key.code == KeyCode::Enter)
}

fn is_escape(event: &RawInputEvent) -> bool {
    matches!(event, RawInputEvent::Key(key)
        if key.code == KeyCode::Esc && key.kind == KeyEventKind::Press)
}

fn is_repeat_of_none(event: &RawInputEvent, held: &[RawInputEvent]) -> bool {
    let RawInputEvent::Key(key) = event else {
        return false;
    };
    key.kind == KeyEventKind::Repeat
        && !held
            .iter()
            .any(|event| matches!(event, RawInputEvent::Key(one) if one.code == key.code))
}

/// Whether this is Enter, or Ctrl+C, which gives a line up. A key that is let go says nothing.
fn ends_line(event: &RawInputEvent) -> Option<bool> {
    match event {
        RawInputEvent::Key(key) if key.kind == KeyEventKind::Release => None,
        RawInputEvent::Key(key) => Some(
            key.code == KeyCode::Enter
                || (key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL),
        ),
        RawInputEvent::Text(_) | RawInputEvent::Paste(_) => Some(false),
        _ => None,
    }
}
