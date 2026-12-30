//! What a person types before the window has its first picture of the session.
//!
//! A window asks its terminal what it can do and joins the session first. A key of that time would
//! find no workspace and no pane, and do nothing. So it waits, in order. When the picture takes too
//! long nothing of it goes in, nor the rest of the line: a part could be a command of its own.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};

use super::ClientLoopEvent;
use crate::core::PAUSE;
use crate::raw_input::RawInputEvent;

/// How long the picture may take. The keys that leave the window must work then.
const LONGEST: Duration = Duration::from_secs(5);

enum Picture {
    /// Keys wait until then.
    Awaited(Instant),
    /// It takes too long.
    Late,
    There,
}

pub(super) struct EarlyInput {
    picture: Picture,
    held: VecDeque<ClientLoopEvent>,
    /// When something of a line got lost whose end did not come yet.
    lost: Option<Instant>,
}

impl EarlyInput {
    /// `has_session` says that a picture will come.
    pub(super) fn new(has_session: bool, now: Instant) -> Self {
        Self {
            picture: match has_session {
                true => Picture::Awaited(now + LONGEST),
                false => Picture::There,
            },
            held: VecDeque::new(),
            lost: None,
        }
    }

    /// The next of the keys that waited. `ready` says that the window has its picture.
    pub(super) fn next(&mut self, ready: bool, now: Instant) -> Option<ClientLoopEvent> {
        match self.picture {
            Picture::There => {}
            _ if ready => self.picture = Picture::There,
            Picture::Awaited(until) if now >= until => {
                self.picture = Picture::Late;
                let ends = self.held.drain(..).rev().find_map(|event| ends_line(&event));
                self.lost = ends.filter(|ends| !ends).map(|_| now);
            }
            _ => {}
        }
        match self.picture {
            Picture::There => self.held.pop_front(),
            _ => None,
        }
    }

    /// Keeps what was typed too early, and gives everything else back.
    pub(super) fn hold(&mut self, event: ClientLoopEvent, now: Instant) -> Option<ClientLoopEvent> {
        if matches!(self.picture, Picture::There) && self.lost.is_none() || !is_typed(&event) {
            return Some(event);
        }
        match self.picture {
            Picture::Awaited(_) => {
                self.held.push_back(event);
                None
            }
            Picture::Late => {
                // It can still leave the window. No pane gets it.
                self.goes_on(&event, now);
                Some(event)
            }
            Picture::There => {
                if self.lost.is_none_or(|last| now - last > PAUSE) {
                    self.lost = None;
                    return Some(event);
                }
                self.goes_on(&event, now);
                None
            }
        }
    }

    fn goes_on(&mut self, lost: &ClientLoopEvent, now: Instant) {
        if let Some(ends) = ends_line(lost) {
            self.lost = (!ends).then_some(now);
        }
    }
}

fn events_of(event: &ClientLoopEvent) -> Vec<RawInputEvent> {
    match event {
        #[cfg(unix)]
        ClientLoopEvent::StdinInput(data) => crate::raw_input::parse_framed_input(data),
        #[cfg(windows)]
        ClientLoopEvent::StdinEvents(events) => events
            .iter()
            .map(crate::protocol::ClientInputEvent::to_raw_input_event)
            .collect(),
        _ => Vec::new(),
    }
}

/// Answers of the terminal come the same way, and the window needs them at once.
fn is_typed(event: &ClientLoopEvent) -> bool {
    events_of(event).iter().any(|event| {
        matches!(
            event,
            RawInputEvent::Key(_) | RawInputEvent::Text(_) | RawInputEvent::Paste(_)
        )
    })
}

/// Whether the last of these keys is Enter, or Ctrl+C, which gives a line up. A key that is let go
/// says nothing about that.
fn ends_line(event: &ClientLoopEvent) -> Option<bool> {
    let events = events_of(event);
    let last = events.iter().rev().find(|event| match event {
        RawInputEvent::Key(key) => key.kind != KeyEventKind::Release,
        RawInputEvent::Text(_) | RawInputEvent::Paste(_) => true,
        _ => false,
    })?;
    Some(matches!(last, RawInputEvent::Key(key) if key.code == KeyCode::Enter
        || (key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn input(data: &str) -> ClientLoopEvent {
        ClientLoopEvent::StdinInput(data.as_bytes().to_vec())
    }

    fn typed(event: Option<ClientLoopEvent>) -> Option<String> {
        event.map(|event| match event {
            ClientLoopEvent::StdinInput(data) => String::from_utf8(data).unwrap(),
            _ => panic!("nothing else is typed"),
        })
    }

    #[test]
    fn keys_wait_for_the_first_picture_and_answers_of_the_terminal_do_not() {
        let now = Instant::now();
        let mut early = EarlyInput::new(true, now);
        assert!(early.hold(input("\x11"), now).is_none());
        assert!(early.hold(input("\x1b]11;rgb:0000/0000/0000\x1b\\"), now).is_some());
        assert!(early.hold(input("c"), now).is_none());
        assert!(early.hold(ClientLoopEvent::Timer, now).is_some());
        assert!(early.next(false, now).is_none());
        assert_eq!(typed(early.next(true, now)).unwrap(), "\x11");
        // Only the start is early, and what came first goes first.
        assert_eq!(typed(early.next(false, now)).unwrap(), "c");
        assert!(early.next(false, now).is_none());
        assert!(early.hold(input("d"), now).is_some());

        let mut never = EarlyInput::new(false, now);
        assert!(never.hold(input("q"), now).is_some());
    }

    #[test]
    fn a_line_goes_in_whole_or_not_at_all() {
        let start = Instant::now();
        let late = start + LONGEST;
        let begun = || {
            let mut early = EarlyInput::new(true, start);
            assert!(early.hold(input("r"), start).is_none());
            assert!(early.hold(input("m"), late - PAUSE / 2).is_none());
            assert!(early.next(false, late).is_none());
            early
        };
        // The picture comes in the middle of the line.
        let mut early = begun();
        assert!(early.next(true, late).is_none(), "what waited is gone");
        assert!(early.hold(input(" x"), late).is_none());
        assert!(early.hold(input("\r"), late).is_none());
        assert!(early.hold(input("l"), late).is_some(), "the next line");

        // While it does not come, the keys that leave the window work.
        let mut early = begun();
        assert!(early.hold(input("\x11"), late).is_some());
        assert!(early.hold(input("l"), late).is_some());
        assert!(early.next(true, late).is_none());
        assert!(early.hold(input("s"), late + PAUSE / 2).is_none(), "half a line");
        let later = late + PAUSE * 2;
        assert!(early.hold(input("p"), later).is_some(), "after a pause it is another one");

        // It ended before the picture came.
        let mut early = begun();
        assert!(early.hold(input("\r"), late).is_some());
        assert!(early.next(true, late).is_none());
        assert!(early.hold(input("l"), late).is_some());
    }
}
