//! What a person types before the pane is there that it is for: while the window starts, while a new
//! tab, split, workspace or popup is on its way, and while the window changes to another machine.
//!
//! Every key waits, Apollo's own too, and is played as if it came now once the new pane is in front:
//! so `new tab, ls, Enter, close pane` act in the order they were pressed. The program that was in
//! front before gets none of it. When the pane never comes, or the person went elsewhere, or it takes
//! too long, all of it is dropped, and the rest of the line too: a part could be a command of its own.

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

/// So long after the answer the next picture is there.
const NEXT: Duration = Duration::from_millis(100);

/// What gets the keys.
#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// A new pane that nobody knows yet.
    New,
    Pane(String),
    Tab(String),
    Workspace(String),
    /// Where a request such as `pane to the right` leads.
    Next,
}

/// A person opened something that gets the focus, or went elsewhere while that was on its way.
struct Opening {
    endpoint: ClientEndpointId,
    /// The request whose answer comes next.
    request: String,
    place: Place,
    /// Since when it is ready.
    made: Option<Instant>,
    /// It is on a machine that is not in front yet. The change there comes after it.
    is_elsewhere: bool,
    /// Only the focus moves. What the window does with a key doesn't wait for that.
    is_step: bool,
}

/// A machine that the person goes to, and what there.
struct Machine {
    id: ClientEndpointId,
    target: Option<ClientEndpointFocusTarget>,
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
    /// There is a new notice about keys that did not go there.
    told: bool,
    popup: bool,
    held: Vec<RawInputEvent>,
    since: Option<Instant>,
    /// It took too long, so keys do what they always do.
    late: bool,
    /// When something of a line was dropped whose end did not come yet.
    lost: Option<Instant>,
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
    fn drop_early(&mut self, why: &str, now: Instant) {
        self.ahead.since = None;
        let mut dropped = std::mem::take(&mut self.ahead.held);
        if dropped.is_empty() {
            return;
        }
        tracing::info!("dropped {} early keys: {why}", dropped.len());
        if self.mode == ClientShellMode::Prefix {
            // These were commands, and no line. Esc still leaves control mode, or else what comes
            // next would be commands too. A line can begin after it.
            let Some(at) = dropped.iter().rposition(is_escape) else {
                return;
            };
            self.ahead.held.extend(dropped.drain(..=at).next_back());
        }
        let ends = dropped.iter().rev().find_map(ends_line);
        self.ahead.lost = ends.filter(|ends| !ends).map(|_| now);
    }

    fn expire_early(&mut self, now: Instant) {
        if self.ahead.since.is_some_and(|since| now - since >= LONGEST) {
            self.tell_dropped();
            self.drop_early("it took too long", now);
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
            None => *id == self.active_endpoint_id,
        };
        if goes_there {
            return;
        }
        // A window can start with this change. What was typed before is for its first picture.
        let starts = self.ahead.starts.is_some()
            && self.ahead.machine.is_none()
            && self.ahead.opening.is_none();
        // What was typed since a start on that machine is for what started.
        let started = self.ahead.opening.take_if(|one| one.is_elsewhere && one.endpoint == *id);
        if !starts && started.is_none() {
            self.ahead.opening = None;
            self.drop_early("the person went elsewhere", now);
            self.begin_early_line();
        }
        self.ahead.late = false;
        self.ahead.machine = Some(Machine {
            id: id.clone(),
            target: target.cloned(),
            notice: self.visible_endpoint_notice.as_ref().map(|notice| notice.deadline),
        });
    }

    /// The window can't go where the person asked. What was in front stays there, or what the
    /// change before this one leads to, and neither gets these keys.
    pub(crate) fn machine_refused(&mut self, now: Instant) {
        self.tell_dropped();
        self.drop_early("the window can't go there", now);
    }

    /// Whether the change to another machine still goes on, and whether the machine in front takes
    /// keys. Once the change is over, that machine gets what was typed, or nobody when it is another
    /// one. Gives whether there is a new notice to draw.
    pub(crate) fn machine_change(&mut self, goes_on: bool, takes_keys: bool, now: Instant) -> bool {
        self.expire_early(now);
        if let Some(machine) = self.ahead.machine.as_ref().filter(|_| !goes_on) {
            if machine.id != self.active_endpoint_id || !takes_keys {
                self.tell_dropped();
                self.drop_early("the other machine is not in front", now);
            }
            self.ahead.machine = None;
        }
        std::mem::take(&mut self.ahead.told)
    }

    /// Says that what waits for another machine does not go there, with the reason when there is one.
    fn tell_dropped(&mut self) {
        let has_keys = self.ahead.held.iter().any(|event| !matches!(event, RawInputEvent::Mouse(_)));
        let Some(machine) = self.ahead.machine.as_ref().filter(|_| has_keys) else {
            return;
        };
        let why = self.visible_endpoint_notice.as_ref();
        let why = why.filter(|notice| Some(notice.deadline) != machine.notice);
        let body = match why {
            Some(notice) => notice.body.clone(),
            None => format!("{} is not in front", self.endpoint_label(&machine.id)),
        };
        let title = "Your keys were not sent";
        self.ahead.told =
            self.push_endpoint_notice(ClientEndpointNoticeKind::Failed, NOT_SENT, title, body);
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
        let title = "Your keys were not sent";
        self.push_endpoint_notice(ClientEndpointNoticeKind::Failed, NOT_SENT, title, body)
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
        let RawInputEvent::Key(key) = event else { return false };
        only_steps
            && (self.mode != ClientShellMode::Terminal
                || self.config.keybinds.matches_prefix(key)
                || crate::input::resolve_direct_binding(&self.config.keybinds.keybinds, key).is_some())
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
        self.expire_early(now);
        // A dialog or a popup has the keyboard. A popup of a machine has it once that is in front.
        let has_popup = self.popup_target().is_some() && self.ahead.machine.is_none();
        if self.overlay.is_some() || self.awaiting_workspace() || has_popup {
            return Some(event);
        }
        // The window goes on to where it went before a refusal, and that does not get the rest.
        let rest = self.ahead.machine.is_some() && self.ends_early_line();
        if rest && self.mode != ClientShellMode::Prefix {
            self.ahead.goes_on(&event, now);
            return None;
        }
        if self.ahead.held.is_empty() && self.opening_ended(now) == Some(Ok(())) {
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
            self.ahead.held.push(event);
            return None;
        }
        if self.ahead.late && self.ahead.starts.is_some() {
            // It can still leave the window, and there is no pane that could get it.
            self.ahead.goes_on(&event, now);
            return Some(event);
        }
        if self.mode == ClientShellMode::Prefix {
            return Some(event);
        }
        if !self.ends_early_line() {
            self.ahead.lost = None;
            return Some(event);
        }
        self.ahead.goes_on(&event, now);
        None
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
                self.drop_early("the popup did not start", now);
            }
        }
        if let Some(why) = self.opening_ended(now) {
            self.ahead.opening = None;
            if let Err(why) = why {
                self.drop_early(why, now);
            }
        }
        self.expire_early(now);
        if !self.types_ahead() {
            self.ahead.late = false;
        } else if !self.ahead.late {
            return None;
        }
        if self.ahead.held.is_empty() || self.overlay.is_some() || self.awaiting_workspace() {
            return None;
        }
        self.ahead.since = None;
        Some(std::mem::take(&mut self.ahead.held))
    }

    /// Whether the place is in front now, or why it never will be.
    fn opening_ended(&self, now: Instant) -> Option<Result<(), &'static str>> {
        let opening = self.ahead.opening.as_ref()?;
        if opening.is_elsewhere {
            return None;
        }
        if opening.endpoint != self.active_endpoint_id {
            return Some(Err("another machine is in front"));
        }
        // The next picture can be here before the answer.
        let made = opening.made.or(opening.is_step.then_some(now))?;
        let waited = now - made >= IN_FRONT;
        let snapshot = self.snapshot.as_deref()?;
        let is_front = match &opening.place {
            Place::New => false,
            Place::Pane(id) => snapshot.focused_pane_id.as_ref() == Some(id),
            Place::Tab(id) => snapshot.focused_tab_id.as_ref() == Some(id),
            Place::Workspace(id) => snapshot.focused_workspace_id.as_ref() == Some(id),
            // Nobody says where it leads, but the next picture has it.
            Place::Next => now - made >= NEXT,
        };
        let is_drawn = self.pane_surface.as_ref().is_some_and(|surface| {
            let front = snapshot.focused_pane_id.as_ref();
            let mut panes = surface.panes.iter();
            panes.any(|pane| Some(&pane.pane_id) == front)
        });
        match is_front {
            true if is_drawn || waited => Some(Ok(())),
            false if waited => Some(Err("something else is in front")),
            _ => None,
        }
    }

    /// Whether another pane has the focus after this. Until then the keys would go to the one
    /// before, and that can be on another machine.
    fn moves_focus(&self, method: &Method) -> bool {
        let Some(snapshot) = self.snapshot.as_deref() else { return false };
        let is_far = |pane: &str| self.far_content(pane).is_some();
        match method {
            Method::PaneFocus(target) => snapshot.focused_pane_id.as_ref() != Some(&target.pane_id),
            Method::TabFocus(target) => snapshot.focused_tab_id.as_ref() != Some(&target.tab_id),
            Method::WorkspaceFocus(target) => {
                snapshot.focused_workspace_id.as_ref() != Some(&target.workspace_id)
            }
            // Nobody knows before whether there is a pane on that side.
            Method::PaneFocusDirection(_) => {
                let mut panes = snapshot.panes.iter();
                let tab = snapshot.focused_tab_id.as_ref();
                panes.any(|pane| Some(&pane.tab_id) == tab && is_far(&pane.pane_id))
            }
            _ => false,
        }
    }

    /// A request goes out that moves the person: to something new, or elsewhere.
    pub(super) fn note_focus_request(&mut self, method: &Method, request: &str) {
        self.begin_early_line();
        let place = match method {
            Method::TabCreate(params) if params.focus => Place::New,
            Method::WorkspaceCreate(params) if params.focus => Place::New,
            Method::PaneSplit(params) if params.focus => Place::New,
            // What has the focus already gets the keys at once.
            _ if self.ahead.opening.is_none() && !self.moves_focus(method) => return,
            Method::PaneFocus(target) => Place::Pane(target.pane_id.clone()),
            Method::TabFocus(target) => Place::Tab(target.tab_id.clone()),
            Method::WorkspaceFocus(target) => Place::Workspace(target.workspace_id.clone()),
            _ => Place::Next,
        };
        if place != Place::New {
            self.drop_early("the person went elsewhere", Instant::now());
            self.begin_early_line();
        }
        // A step while something starts waits like that one.
        let is_step = place != Place::New && self.ahead.opening.as_ref().is_none_or(|one| one.is_step);
        // With two at once, the keys are for the last one.
        self.ahead.late = false;
        self.ahead.opening = Some(Opening {
            endpoint: self.active_endpoint_id.clone(),
            request: request.to_owned(),
            place,
            made: None,
            is_elsewhere: false,
            is_step,
        });
    }

    /// Something starts on another machine, and the window goes there once it runs. Keys are for it.
    pub(super) fn waits_elsewhere(&mut self, machine: &ClientEndpointId) {
        if self.ahead.opening.as_ref().is_some_and(|one| one.is_elsewhere && one.endpoint == *machine) {
            return;
        }
        self.drop_early("the person went elsewhere", Instant::now());
        self.begin_early_line();
        self.ahead.late = false;
        self.ahead.opening = Some(Opening {
            endpoint: machine.clone(),
            request: String::new(),
            place: Place::New,
            made: None,
            is_elsewhere: true,
            is_step: false,
        });
    }

    /// It does not start, so what was typed for it goes nowhere.
    pub(super) fn elsewhere_refused(&mut self) {
        if self.ahead.opening.take_if(|one| one.is_elsewhere).is_some() {
            self.drop_early("it did not start", Instant::now());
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
        let opening = self.ahead.opening.as_mut();
        let Some(opening) = opening.filter(|opening| opening.request == request) else {
            return;
        };
        let now = Instant::now();
        if opening.place == Place::New {
            if let Ok(
                ResponseResult::TabCreated { root_pane: pane, .. }
                | ResponseResult::WorkspaceCreated { root_pane: pane, .. }
                | ResponseResult::PaneInfo { pane },
            ) = answer
            {
                opening.place = Place::Pane(pane.pane_id.clone());
            }
        }
        if answer.is_ok() && opening.place != Place::New {
            opening.made = Some(now);
        } else {
            self.ahead.opening = None;
            self.drop_early("it did not start", now);
        }
    }

    /// Another server answers from now on.
    pub(super) fn forget_opening(&mut self) {
        self.ahead.opening = None;
        self.ahead.popup = false;
        if self.ahead.machine.is_some() {
            return;
        }
        self.drop_early("the session is another one", Instant::now());
    }

    /// Whether what is typed now is the rest of a line whose beginning was dropped.
    pub(super) fn ends_early_line(&self) -> bool {
        self.ahead.lost.is_some_and(|last| last.elapsed() <= PAUSE)
    }

    /// Who moves begins another line, and that is typed whole.
    pub(super) fn begin_early_line(&mut self) {
        self.ahead.lost = None;
    }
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
