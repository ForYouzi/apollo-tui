//! What a person types before the pane is there that it is for: while the window starts, and while a
//! new tab, split, workspace or popup is on its way.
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
}

#[derive(Default)]
pub(super) struct TypingAhead {
    /// Since when the window waits for the first picture of its session.
    starts: Option<Instant>,
    opening: Option<Opening>,
    popup: bool,
    held: Vec<RawInputEvent>,
    since: Option<Instant>,
    /// It took too long, so keys do what they always do.
    late: bool,
    /// When something of a line was dropped whose end did not come yet.
    lost: Option<Instant>,
}

impl TypingAhead {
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
        self.ahead.starts.is_some() || self.ahead.opening.is_some() || self.popup_pending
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
            _ => return Some(event),
        }
        self.expire_early(now);
        // A dialog or a popup has the keyboard.
        if self.overlay.is_some() || self.awaiting_workspace() || self.popup_target().is_some() {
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
        if opening.endpoint != self.active_endpoint_id {
            return Some(Err("another machine is in front"));
        }
        let made = opening.made?;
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

    /// A request goes out that moves the person: to something new, or elsewhere.
    pub(super) fn note_focus_request(&mut self, method: &Method, request: &str) {
        self.begin_early_line();
        let place = match method {
            Method::TabCreate(params) if params.focus => Place::New,
            Method::WorkspaceCreate(params) if params.focus => Place::New,
            Method::PaneSplit(params) if params.focus => Place::New,
            // What is on the screen already gets the keys at once.
            _ if self.ahead.opening.is_none() => return,
            Method::PaneFocus(target) => Place::Pane(target.pane_id.clone()),
            Method::TabFocus(target) => Place::Tab(target.tab_id.clone()),
            Method::WorkspaceFocus(target) => Place::Workspace(target.workspace_id.clone()),
            _ => Place::Next,
        };
        if place != Place::New {
            self.drop_early("the person went elsewhere", Instant::now());
            self.begin_early_line();
        }
        // With two at once, the keys are for the last one.
        self.ahead.late = false;
        self.ahead.opening = Some(Opening {
            endpoint: self.active_endpoint_id.clone(),
            request: request.to_owned(),
            place,
            made: None,
        });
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
