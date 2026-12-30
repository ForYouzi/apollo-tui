//! What a person types into a terminal of core, also while the connection is away.
//!
//! Core confirms what it passed on to the program. Each byte is kept until then. When the
//! connection is back, core says how many bytes of this viewer the program got in all. If the same
//! program still runs, the rest goes in, once and in order. When that is not possible any more
//! nothing of it goes in, nor the rest of the line: a part of it could be a command of its own.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::shared::sync::{Clock as _, SystemClock};

/// How much is typed while the connection is away, and how long that may take.
const MOST: usize = 64 * 1024;
pub(super) const LONGEST: Duration = Duration::from_secs(10);
/// Who types without such a pause is still in the same line.
pub(crate) const PAUSE: Duration = Duration::from_secs(1);

/// What one viewer types into one terminal, over all its streams.
pub(super) struct Typing {
    /// Names this viewer to core, whenever it comes back.
    id: String,
    /// The connection is away, or its stream is over. This and the next are beside the lock, as
    /// one who types holds that while a write goes on, and core may wait for its reader then.
    away: AtomicBool,
    /// Confirmed bytes that are still in `waits`.
    passed: AtomicU64,
    typed: Mutex<Typed>,
}

impl Default for Typing {
    fn default() -> Self {
        Self {
            id: format!("{:016x}{:016x}", SystemClock.random(), SystemClock.random()),
            away: AtomicBool::default(),
            passed: AtomicU64::default(),
            typed: Mutex::default(),
        }
    }
}

impl Typing {
    pub(super) fn id(&self) -> &str {
        &self.id
    }

    fn lock(&self) -> MutexGuard<'_, Typed> {
        let mut typed = self.typed.lock().unwrap_or_else(PoisonError::into_inner);
        let passed = self.passed.swap(0, Ordering::AcqRel);
        typed.passed(usize::try_from(passed).unwrap_or(usize::MAX));
        typed
    }

    /// Types these bytes, or keeps them. `write` gives them to core if there is a connection.
    pub(super) fn add(&self, bytes: &[u8], write: impl FnOnce(&[u8]) -> bool) {
        let mut typed = self.lock();
        let bytes = typed.after_dropped(bytes, Instant::now());
        if bytes.is_empty() {
            return;
        }
        let away = self.away.load(Ordering::Acquire) || typed.since.is_some();
        if away || !write(bytes) {
            typed.keep(bytes, Instant::now());
        } else if typed.confirms {
            typed.waits.extend_from_slice(bytes);
        }
    }

    pub(super) fn lost(&self) {
        self.away.store(true, Ordering::Release);
    }

    pub(super) fn passed(&self, bytes: u32) {
        self.passed.fetch_add(bytes.into(), Ordering::AcqRel);
    }

    /// There is a stream again. `received` is how many bytes of this viewer the program got since
    /// its first stream; a core that can't tell confirms nothing either. `program` says which
    /// program the terminal has now. It is asked only when something waits, and nobody who types
    /// waits for the answer.
    pub(super) fn attached(
        &self,
        received: Option<u64>,
        program: impl FnOnce() -> Option<Program>,
        write: impl FnOnce(&[u8]) -> bool,
    ) {
        let mut typed = self.lock();
        typed.received(received.unwrap_or(0));
        // What was typed before core answered for the first time can only be for this program.
        let first = !std::mem::replace(&mut typed.begun, true) && !self.away.load(Ordering::Acquire);
        if typed.since.is_some() || !typed.waits.is_empty() {
            if first {
                typed.settle(true, Instant::now());
            } else {
                drop(typed);
                let now = program();
                typed = self.lock();
                let before = typed.program.take().and_then(|before| before());
                typed.settle(before.is_some() && before == now, Instant::now());
            }
            if !typed.waits.is_empty() {
                write(&typed.waits);
            }
        }
        typed.confirms = received.is_some();
        if !typed.confirms {
            typed.waits.clear();
        }
        self.away.store(false, Ordering::Release);
    }

    /// The program that gets what is typed from now on.
    pub(super) fn is_for(&self, program: impl FnOnce() -> Option<Program> + Send + 'static) {
        self.lock().program = Some(Box::new(program));
    }
}

/// The process of a terminal, and which start of it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Program(Value, Value);

impl Program {
    pub(super) fn of(record: &Value) -> Option<Self> {
        (!record["pid"].is_null()).then(|| Self(record["pid"].clone(), record["instance"].clone()))
    }
}

/// Enter, or Ctrl+C, which gives a line up.
fn ends_line(byte: u8) -> bool {
    matches!(byte, b'\r' | b'\n' | 3)
}

type Ask = Box<dyn FnOnce() -> Option<Program> + Send>;

#[derive(Default)]
struct Typed {
    /// What core did not confirm, and what was typed since.
    waits: Vec<u8>,
    /// How many bytes core confirmed before these.
    passed: u64,
    /// Whether core confirms at all.
    confirms: bool,
    /// When the first byte was typed that core did not take, and how many there are.
    since: Option<Instant>,
    away: usize,
    /// The last of those.
    last: Option<u8>,
    program: Option<Ask>,
    /// When something of a line was dropped whose end did not come yet.
    dropped: Option<Instant>,
    /// There was a stream already.
    begun: bool,
}

impl Typed {
    fn passed(&mut self, bytes: usize) {
        self.passed += bytes as u64;
        self.waits.drain(..bytes.min(self.waits.len()));
    }

    /// The program got so many bytes in all, also those that core had no time to confirm. After a
    /// crash it can be less than what was confirmed: the count goes on from there.
    fn received(&mut self, bytes: u64) {
        let more = bytes.saturating_sub(self.passed);
        self.passed(usize::try_from(more).unwrap_or(usize::MAX));
        self.passed = bytes;
    }

    fn keep(&mut self, bytes: &[u8], now: Instant) {
        self.since.get_or_insert(now);
        self.away += bytes.len();
        self.last = bytes.last().copied();
        if self.away <= MOST {
            self.waits.extend_from_slice(bytes);
        }
    }

    /// Drops what waits if not all of it can still go in.
    fn settle(&mut self, is_same: bool, at: Instant) {
        let in_time = self.since.take().is_none_or(|since| at - since <= LONGEST);
        let whole = std::mem::take(&mut self.away) <= MOST && in_time;
        let last = self.last.take();
        if !whole || !is_same {
            tracing::debug!("what was typed while core was away is dropped");
            let last = last.or(self.waits.last().copied());
            let open = last.is_some_and(|last| !ends_line(last));
            self.dropped = open.then_some(at);
            self.waits.clear();
        }
    }

    /// What is left of these bytes when the rest of a dropped line goes too.
    fn after_dropped<'a>(&mut self, bytes: &'a [u8], now: Instant) -> &'a [u8] {
        if self.dropped.take().is_none_or(|last| now - last > PAUSE) {
            return bytes;
        }
        match bytes.iter().position(|byte| ends_line(*byte)) {
            Some(end) => &bytes[end + 1..],
            None => {
                self.dropped = Some(now);
                &[]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn program(pid: u32) -> Option<Program> {
        Program::of(&json!({"pid": pid, "instance": "a"}))
    }

    fn typing(confirms: bool) -> Typing {
        let typing = Typing::default();
        typing.attached(confirms.then_some(0), || panic!("asked"), |_| panic!("typed"));
        typing.is_for(|| program(7));
        typing
    }

    /// A new pane is on the screen before core answers.
    #[test]
    fn what_is_typed_before_the_first_stream_goes_in_when_it_opens() {
        for lost in [false, true] {
            let typing = Typing::default();
            typing.add(b"ls", |_| false);
            typing.add(b"\r", |_| false);
            if lost {
                // Core ended meanwhile: nobody knows what runs in this terminal now.
                typing.lost();
            }
            let mut got = Vec::new();
            typing.attached(Some(0), || program(7), |bytes| {
                got.extend_from_slice(bytes);
                true
            });
            assert_eq!(got, if lost { &b""[..] } else { b"ls\r" });
            typing.add(b"x", |bytes| {
                got.extend_from_slice(bytes);
                true
            });
            assert!(got.ends_with(b"x"));
        }
    }

    /// Another program is there when the connection is back in the middle of a line.
    #[test]
    fn the_rest_of_a_dropped_line_goes_too() {
        let typing = typing(true);
        let got = std::cell::RefCell::new(Vec::new());
        let write = |bytes: &[u8]| {
            got.borrow_mut().extend_from_slice(bytes);
            true
        };
        let back = |pid| {
            let received = got.borrow().len() as u64;
            typing.attached(Some(received), || program(pid), write);
            typing.is_for(move || program(pid));
        };
        typing.lost();
        typing.add(b"rm -r", |_| false);
        back(8);
        typing.add(b"f x", write);
        typing.add(b"\rls\r", write);
        assert_eq!(*got.borrow(), b"ls\r");
        typing.lost();
        typing.add(b"exit\r", |_| false);
        back(9);
        typing.add(b"pwd\r", write);
        assert_eq!(*got.borrow(), b"ls\rpwd\r", "that line had ended");
        typing.lost();
        typing.add(b"a", |_| false);
        back(10);
        typing.lock().dropped = Instant::now().checked_sub(PAUSE + Duration::from_millis(1));
        typing.add(b"id\r", write);
        assert_eq!(*got.borrow(), b"ls\rpwd\rid\r", "a person began again");
    }

    /// The connection ends at every byte of a line, and is back at every later one. Of what was
    /// written before, the last bytes never reached core, and of those that did core had no time
    /// to confirm the last ones.
    #[test]
    fn a_line_typed_across_a_loss_arrives_whole_and_once() {
        let line: Vec<u8> = (0..60).map(|at| b'a' + at % 26).chain(*b"\r").collect();
        for ends_at in 0..=line.len() {
            for unread in 0..=ends_at.min(5) {
                for (back_at, unconfirmed) in (ends_at..=line.len()).flat_map(|at| [(at, 0), (at, 3)]) {
                    let typing = typing(true);
                    let mut got = Vec::new();
                    let back = |got: &mut Vec<u8>| {
                        let received = got.len() as u64;
                        typing.attached(Some(received), || program(7), |bytes| {
                            got.extend_from_slice(bytes);
                            true
                        });
                    };
                    for (at, byte) in line.iter().enumerate() {
                        if at == ends_at {
                            typing.lost();
                        }
                        if at == back_at {
                            back(&mut got);
                        }
                        typing.add(&[*byte], |bytes| {
                            if at + unconfirmed < ends_at - unread {
                                typing.passed(1);
                            }
                            if at < ends_at - unread || at >= back_at {
                                got.extend_from_slice(bytes);
                            }
                            at < ends_at || at >= back_at
                        });
                    }
                    if back_at == line.len() {
                        back(&mut got);
                    }
                    assert_eq!(got, line, "{ends_at} {unread} {back_at} {unconfirmed}");
                }
            }
        }
    }

    #[test]
    fn what_cannot_go_in_whole_does_not_go_in_at_all() {
        for (bytes, now) in [(10, program(8)), (10, None), (MOST + 1, program(7))] {
            let typing = typing(true);
            typing.add(b"unconfirmed", |_| true);
            typing.lost();
            for piece in vec![b'x'; bytes].chunks(1000) {
                typing.add(piece, |_| panic!("typed"));
            }
            typing.attached(Some(4), || now, |_| panic!("typed a part"));
            // The rest of that line goes too, and what comes after it is new.
            let mut got = Vec::new();
            typing.add(b"xx\rnew", |bytes| {
                got.extend_from_slice(bytes);
                true
            });
            assert_eq!(got, b"new");
            // The count of core goes on, without what never went in.
            typing.lost();
            typing.is_for(|| program(7));
            typing.attached(Some(6), || program(7), |bytes| {
                assert_eq!(bytes, b"w");
                true
            });
        }
    }

    /// The line to another machine is cut again before the first answer came through.
    #[test]
    fn two_cuts_in_a_row_type_nothing_twice() {
        let typing = typing(true);
        typing.add(b"abcdef", |_| true);
        typing.passed(1);
        let mut sent = Vec::new();
        for received in [2, 5] {
            typing.lost();
            typing.is_for(|| program(7));
            typing.attached(Some(received), || program(7), |bytes| {
                sent.push(bytes.to_vec());
                true
            });
        }
        assert_eq!(sent, [b"cdef".to_vec(), b"f".to_vec()]);
        typing.passed(1);
        assert!(typing.lock().waits.is_empty());

        // Core died, and what keeps the program counts less than was confirmed.
        typing.add(b"gh", |_| true);
        typing.lost();
        typing.is_for(|| program(7));
        typing.attached(Some(4), || program(7), |bytes| {
            assert_eq!(bytes, b"gh");
            true
        });
        typing.lost();
        typing.is_for(|| program(7));
        typing.attached(Some(5), || program(7), |bytes| {
            assert_eq!(bytes, b"h");
            true
        });
    }

    #[test]
    fn it_waits_only_for_a_while() {
        let now = Instant::now();
        for (later, whole) in [(LONGEST, true), (LONGEST + Duration::from_millis(1), false)] {
            let mut typed = Typed {
                program: Some(Box::new(|| program(7))),
                ..Typed::default()
            };
            typed.keep(b"rm x\r", now);
            typed.settle(true, now + later);
            assert_eq!(!typed.waits.is_empty(), whole);
        }
    }

    /// A core that confirms nothing: what was written counts as typed.
    #[test]
    fn an_older_core_gets_only_what_was_typed_while_it_was_away() {
        let typing = typing(false);
        typing.add(b"ec", |_| true);
        typing.lost();
        typing.add(b"ho", |_| panic!("typed"));
        let mut got = Vec::new();
        typing.attached(None, || program(7), |bytes| {
            got.extend_from_slice(bytes);
            true
        });
        assert_eq!(got, b"ho");
        assert!(typing.lock().waits.is_empty());
    }
}
