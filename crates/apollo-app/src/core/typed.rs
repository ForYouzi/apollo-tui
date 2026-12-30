//! What a person types into a terminal of core, also while the connection is away.
//!
//! Core confirms what it passed on to the program. Each byte is kept until then. When the
//! connection is back, core says how many bytes of this viewer the program got in all. If the same
//! program still runs, the rest goes in, once and in order. When that is not possible any more
//! nothing of it goes in, nor the rest of the line: a part of it could be a command of its own.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use crate::shared::sync::{Clock as _, SystemClock};

/// How much can wait for a connection, and how long.
const MOST: usize = 64 * 1024;
pub(super) const LONGEST: Duration = Duration::from_secs(10);
/// Who types without such a pause is still in the same line.
pub(crate) const PAUSE: Duration = Duration::from_secs(1);

/// What one viewer types into one terminal, over all its streams.
pub(super) struct Typing {
    /// Names this viewer to core, whenever it comes back.
    id: String,
    /// The number of the stream that gets what is typed, or of the next one when that is over. This
    /// and the next ones are beside the lock, as one who types holds that while a write goes on,
    /// and core may wait for its reader then.
    turn: AtomicU64,
    /// The last stream that went on with the typing. Until it is that of this turn, all waits.
    open: AtomicU64,
    /// A stream was lost already.
    was_lost: AtomicBool,
    /// Confirmed bytes that are still in `waits`.
    passed: AtomicU64,
    /// Whether the person is at this viewer. Core has to hear it again on every stream.
    focused: AtomicBool,
    typed: Mutex<Typed>,
}

impl Default for Typing {
    fn default() -> Self {
        Self {
            id: format!("{:016x}{:016x}", SystemClock.random(), SystemClock.random()),
            turn: AtomicU64::new(1),
            open: AtomicU64::default(),
            was_lost: AtomicBool::default(),
            passed: AtomicU64::default(),
            focused: AtomicBool::default(),
            typed: Mutex::default(),
        }
    }
}

impl Typing {
    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn set_focus(&self, focused: bool) {
        self.focused.store(focused, Ordering::Release);
    }

    pub(super) fn has_focus(&self) -> bool {
        self.focused.load(Ordering::Acquire)
    }

    fn lock(&self) -> MutexGuard<'_, Typed> {
        let mut typed = self.typed.lock().unwrap_or_else(PoisonError::into_inner);
        let passed = self.passed.swap(0, Ordering::AcqRel);
        typed.passed(usize::try_from(passed).unwrap_or(usize::MAX));
        typed
    }

    /// Types these bytes, or keeps them. `write` gives them to core if there is a connection.
    pub(super) fn add(&self, bytes: &[u8], write: impl FnOnce(&[u8]) -> bool) {
        let typed_at = Moment::of_typing();
        let mut typed = self.lock();
        let bytes = typed.after_dropped(bytes, typed_at.0);
        if bytes.is_empty() {
            return;
        }
        let away = !self.is_open() || typed.away > 0;
        if away || !write(bytes) {
            typed.keep(bytes, typed_at);
        } else if typed.confirms {
            typed.wait(bytes, typed_at);
        }
    }

    fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire) == self.turn.load(Ordering::Acquire)
    }

    /// Another stream begins, and gets this number. What is typed waits for it.
    pub(super) fn begin(&self) -> u64 {
        self.turn.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// The stream with this number is over. Gives the number of the one that goes on after it. A
    /// late word about an old stream changes nothing for the one of now.
    pub(super) fn lost(&self, turn: u64) -> u64 {
        let next = turn + 1;
        let was_now = self
            .turn
            .compare_exchange(turn, next, Ordering::AcqRel, Ordering::Acquire);
        if was_now.is_ok() {
            self.was_lost.store(true, Ordering::Release);
        }
        next
    }

    pub(super) fn passed(&self, bytes: u32) {
        self.passed.fetch_add(bytes.into(), Ordering::AcqRel);
    }

    /// The stream with the number `turn` is open. `received` is how many bytes of this viewer the
    /// program got since its first stream; a core that can't tell confirms nothing either. `program`
    /// says which program the terminal has now. It is asked only when something waits, and nobody
    /// who types waits for the answer. What is typed from now on is for `later`.
    ///
    /// When this stream is lost too meanwhile, everything stays as it is for the next one.
    pub(super) fn attached(
        &self,
        turn: u64,
        received: Option<u64>,
        program: impl FnOnce() -> Result<Option<Program>, Lost>,
        later: impl FnOnce() -> Option<Program> + Send + 'static,
        write: impl FnOnce(&[u8]) -> bool,
    ) {
        let is_over = || self.turn.load(Ordering::Acquire) != turn;
        let mut typed = self.lock();
        if is_over() {
            return;
        }
        typed.received(received.unwrap_or(0));
        // What was typed before core answered for the first time can only be for this program.
        let first = !typed.begun && !self.was_lost.load(Ordering::Acquire);
        if typed.away == 0 && typed.waits.is_empty() {
            typed.learn();
        } else if first {
            typed.settle(true, Moment::now());
        } else {
            drop(typed);
            let now = program();
            typed = self.lock();
            let Ok(now) = now else { return };
            if is_over() {
                return;
            }
            typed.learn();
            let is_same = now.is_some() && now == typed.program;
            typed.program = now;
            typed.settle(is_same, Moment::now());
        }
        typed.later = Some(Box::new(later));
        if !typed.waits.is_empty() && !write(&typed.waits) {
            typed.away = typed.waits.len();
            return;
        }
        typed.begun = true;
        typed.confirms = received.is_some();
        if !typed.confirms {
            typed.forget();
        }
        self.open.store(turn, Ordering::Release);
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

/// The connection went away before core answered.
#[derive(Debug, Clone, Copy)]
pub(super) struct Lost;

/// A point in time. The one clock stands still while the computer sleeps, and somebody can set the
/// other one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moment(Instant, SystemTime);

thread_local! {
    static TYPED_AT: Cell<Option<Moment>> = const { Cell::new(None) };
}

/// Passes on what a person typed at that moment and what waited since. Its time goes on: it doesn't
/// begin anew when the connection is away too.
pub(crate) fn typed_at<R>(moment: Moment, pass_on: impl FnOnce() -> R) -> R {
    let before = TYPED_AT.replace(Some(moment));
    let result = pass_on();
    TYPED_AT.set(before);
    result
}

impl Moment {
    fn now() -> Self {
        Self(Instant::now(), SystemTime::now())
    }

    /// When a person typed what this thread passes on.
    pub(crate) fn of_typing() -> Self {
        TYPED_AT.get().unwrap_or_else(Self::now)
    }

    /// How long what was typed then may still wait.
    pub(crate) fn left(self) -> Duration {
        LONGEST.saturating_sub(Self::now().since(self))
    }

    /// How long it is from `before` to this.
    fn since(self, before: Self) -> Duration {
        let by_date = self.1.duration_since(before.1).unwrap_or_default();
        self.0.saturating_duration_since(before.0).max(by_date)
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
    /// When those were typed, for so many bytes each.
    times: VecDeque<(Moment, usize)>,
    /// How many bytes core confirmed before these.
    passed: u64,
    /// Whether core confirms at all.
    confirms: bool,
    /// How many bytes were typed that core did not take, and the last of them.
    away: usize,
    last: Option<u8>,
    /// The program that had the last stream. The newer one that `later` gives may never come,
    /// but when this one still runs, it had all streams.
    program: Option<Program>,
    later: Option<Ask>,
    /// When something of a line was dropped whose end did not come yet.
    dropped: Option<Instant>,
    /// There was a stream already.
    begun: bool,
}

impl Typed {
    fn passed(&mut self, bytes: usize) {
        self.passed += bytes as u64;
        let mut left = bytes.min(self.waits.len());
        self.waits.drain(..left);
        while let Some((_, count)) = self.times.front_mut().filter(|_| left > 0) {
            let gone = left.min(*count);
            left -= gone;
            *count -= gone;
            if *count == 0 {
                self.times.pop_front();
            }
        }
    }

    fn wait(&mut self, bytes: &[u8], now: Moment) {
        self.waits.extend_from_slice(bytes);
        self.times.push_back((now, bytes.len()));
    }

    fn forget(&mut self) {
        self.waits.clear();
        self.times.clear();
    }

    /// Asks which program had the last stream, if nobody did yet.
    fn learn(&mut self) {
        if let Some(program) = self.later.take().and_then(|later| later()) {
            self.program = Some(program);
        }
    }

    /// The program got so many bytes in all, also those that core had no time to confirm. After a
    /// crash it can be less than what was confirmed: the count goes on from there.
    fn received(&mut self, bytes: u64) {
        let more = bytes.saturating_sub(self.passed);
        self.passed(usize::try_from(more).unwrap_or(usize::MAX));
        self.passed = bytes;
    }

    fn keep(&mut self, bytes: &[u8], now: Moment) {
        self.away += bytes.len();
        self.last = bytes.last().copied();
        if self.away <= MOST {
            self.wait(bytes, now);
        }
    }

    /// Drops what waits if not all of it can still go in.
    fn settle(&mut self, is_same: bool, now: Moment) {
        // What waited for a file comes after its path, and is older.
        let mut times = self.times.iter();
        let in_time = times.all(|(typed, _)| now.since(*typed) <= LONGEST);
        let away = std::mem::take(&mut self.away);
        let whole = away.max(self.waits.len()) <= MOST && in_time;
        let last = self.last.take();
        if !whole || !is_same {
            tracing::debug!("what was typed while core was away is dropped");
            let last = last.or(self.waits.last().copied());
            let open = last.is_some_and(|last| !ends_line(last));
            self.dropped = open.then_some(now.0);
            self.forget();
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

    impl Typing {
        fn now(&self) -> u64 {
            self.turn.load(Ordering::Acquire)
        }

        fn cut(&self) {
            self.lost(self.now());
        }

        /// The stream is back, and this program runs in the terminal.
        fn back(&self, received: u64, pid: u32, write: impl FnOnce(&[u8]) -> bool) {
            let later = move || program(pid);
            self.attached(self.now(), Some(received), || Ok(program(pid)), later, write);
        }
    }

    fn typing(confirms: bool) -> Typing {
        let typing = Typing::default();
        let received = confirms.then_some(0);
        let later = || program(7);
        typing.attached(typing.begin(), received, || panic!("asked"), later, |_| panic!("typed"));
        typing
    }

    fn typed_into(got: &mut Vec<u8>) -> impl FnMut(&[u8]) -> bool + '_ {
        |bytes| {
            got.extend_from_slice(bytes);
            true
        }
    }

    /// A new pane is on the screen before core answers.
    #[test]
    fn what_is_typed_before_the_first_stream_goes_in_when_it_opens() {
        for lost in [false, true] {
            let typing = Typing::default();
            typing.begin();
            typing.add(b"ls", |_| panic!("typed"));
            typing.add(b"\r", |_| panic!("typed"));
            if lost {
                // Core ended meanwhile: nobody knows what runs in this terminal now.
                typing.cut();
            }
            let mut got = Vec::new();
            typing.back(0, 7, typed_into(&mut got));
            assert_eq!(got, if lost { &b""[..] } else { b"ls\r" });
            typing.add(b"x", typed_into(&mut got));
            assert!(got.ends_with(b"x"));
        }
    }

    /// The channel of a new pane can be open for a moment before its stream goes on with the
    /// typing. A key of that moment is confirmed like any other.
    #[test]
    fn the_first_key_counts_too() {
        let typing = Typing::default();
        typing.begin();
        let mut got = Vec::new();
        typing.add(b"a", typed_into(&mut got));
        typing.back(0, 7, typed_into(&mut got));
        typing.add(b"b", typed_into(&mut got));
        assert_eq!(got, b"ab");
        // Core had time for the first one.
        typing.passed(1);
        typing.cut();
        got.clear();
        typing.back(1, 7, typed_into(&mut got));
        assert_eq!(got, b"b");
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
            typing.back(received, pid, write);
        };
        typing.cut();
        typing.add(b"rm -r", |_| false);
        back(8);
        typing.add(b"f x", write);
        typing.add(b"\rls\r", write);
        assert_eq!(*got.borrow(), b"ls\r");
        typing.cut();
        typing.add(b"exit\r", |_| false);
        back(9);
        typing.add(b"pwd\r", write);
        assert_eq!(*got.borrow(), b"ls\rpwd\r", "that line had ended");
        typing.cut();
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
                        typing.back(received, 7, typed_into(got));
                    };
                    for (at, byte) in line.iter().enumerate() {
                        if at == ends_at {
                            typing.cut();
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
                        if ends_at == line.len() {
                            typing.cut();
                        }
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
            typing.cut();
            for piece in vec![b'x'; bytes].chunks(1000) {
                typing.add(piece, |_| panic!("typed"));
            }
            let later = || program(7);
            typing.attached(typing.now(), Some(4), || Ok(now), later, |_| panic!("typed a part"));
            // The rest of that line goes too, and what comes after it is new.
            let mut got = Vec::new();
            typing.add(b"xx\rnew", typed_into(&mut got));
            assert_eq!(got, b"new");
            // The count of core goes on, without what never went in.
            typing.cut();
            typing.back(6, 7, |bytes| {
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
            typing.cut();
            typing.back(received, 7, |bytes| {
                sent.push(bytes.to_vec());
                true
            });
        }
        assert_eq!(sent, [b"cdef".to_vec(), b"f".to_vec()]);
        typing.passed(1);
        assert!(typing.lock().waits.is_empty());

        // Core died, and what keeps the program counts less than was confirmed.
        typing.add(b"gh", |_| true);
        typing.cut();
        typing.back(4, 7, |bytes| {
            assert_eq!(bytes, b"gh");
            true
        });
        typing.cut();
        typing.back(5, 7, |bytes| {
            assert_eq!(bytes, b"h");
            true
        });
    }

    /// The connection is back for so short a time that it ends at each step of going on.
    #[test]
    fn a_second_cut_while_the_first_one_heals_loses_nothing() {
        for step in 0..4 {
            let typing = typing(true);
            typing.add(b"a", |_| true);
            typing.cut();
            typing.add(b"b", |_| panic!("typed"));
            let turn = typing.now();
            if step == 0 {
                typing.cut();
            }
            let ask = || {
                if step == 1 {
                    // The call fails before anybody says that the stream is lost.
                    return Err(Lost);
                }
                if step == 2 {
                    typing.cut();
                }
                Ok(program(7))
            };
            // Nobody hears any more which program this connection had.
            typing.attached(turn, Some(0), ask, || None, |_| {
                assert_eq!(step, 3, "typed");
                false
            });
            typing.add(b"c", |_| panic!("typed out of turn"));
            if typing.now() == turn {
                typing.cut();
            }
            let mut got = Vec::new();
            typing.back(0, 7, typed_into(&mut got));
            typing.add(b"d", typed_into(&mut got));
            assert_eq!(got, b"abcd", "step {step}");
        }
    }

    /// Nothing waited when the connection came back, and it is lost before core said which program
    /// the terminal has.
    #[test]
    fn a_program_that_had_all_streams_is_the_same() {
        for (pid, whole) in [(7, true), (8, false)] {
            let typing = typing(true);
            typing.cut();
            let turn = typing.now();
            typing.attached(turn, Some(0), || panic!("asked"), || None, |_| panic!("typed"));
            typing.add(b"x\r", |_| true);
            typing.cut();
            let mut got = Vec::new();
            typing.back(0, pid, typed_into(&mut got));
            assert_eq!(got == b"x\r", whole);
        }
    }

    /// Core says that an old stream is over when the next one goes on already.
    #[test]
    fn the_late_end_of_an_old_stream_stops_nothing() {
        let typing = typing(true);
        let old = typing.now();
        let new = typing.begin();
        typing.add(b"a", |_| panic!("typed"));
        typing.lost(old);
        let mut got = Vec::new();
        typing.attached(new, Some(0), || Ok(program(7)), || program(7), typed_into(&mut got));
        typing.lost(old);
        typing.add(b"b", typed_into(&mut got));
        assert_eq!(got, b"ab");
    }

    #[test]
    fn it_waits_only_for_a_while() {
        let now = Moment::now();
        let a_little = Duration::from_millis(1);
        // The computer slept: one of the clocks stood still.
        let slept = Moment(now.0, now.1 + Duration::from_secs(3600));
        let later = |by| Moment(now.0 + by, now.1);
        for (at, whole) in [(later(LONGEST), true), (later(LONGEST + a_little), false), (slept, false)] {
            // Also what core did not confirm, though nobody typed after the cut.
            for add in [Typed::keep, Typed::wait] {
                let mut typed = Typed::default();
                add(&mut typed, b"rm x\r", now);
                typed.settle(true, at);
                assert_eq!(!typed.waits.is_empty(), whole);
            }
        }
        // A person types on and on. Only what still waits counts.
        let mut typed = Typed::default();
        typed.wait(b"old", now);
        typed.wait(b"new", later(LONGEST));
        typed.passed(3);
        typed.settle(true, later(LONGEST + LONGEST));
        assert_eq!(typed.waits, b"new");
    }

    /// It waited behind the copy of a file, whose path comes first and is newer.
    #[test]
    fn what_waited_somewhere_else_has_less_time_left() {
        let ago = |seconds| {
            let by = Duration::from_secs(seconds);
            Moment(Instant::now().checked_sub(by).unwrap(), SystemTime::now() - by)
        };
        for (seconds, whole) in [(9, true), (11, false)] {
            let typing = typing(true);
            typing.cut();
            typing.add(b"/there/plan ", |_| panic!("typed"));
            typed_at(ago(seconds), || {
                assert_eq!(Moment::of_typing().left().is_zero(), !whole);
                typing.add(b"&& rm x\r", |_| panic!("typed"));
            });
            assert!(Moment::of_typing().left() > Duration::from_secs(9), "only there");
            let mut got = Vec::new();
            typing.back(0, 7, typed_into(&mut got));
            assert_eq!(!got.is_empty(), whole, "{seconds}");
        }
    }

    #[test]
    fn too_much_without_a_word_of_core_is_dropped_too() {
        for (bytes, whole) in [(MOST, true), (MOST + 1, false)] {
            let typing = typing(true);
            typing.add(&vec![b'x'; bytes], |_| true);
            typing.cut();
            let mut got = Vec::new();
            typing.back(0, 7, typed_into(&mut got));
            assert_eq!(got.len(), if whole { bytes } else { 0 });
        }
    }

    /// A core that confirms nothing: what was written counts as typed.
    #[test]
    fn an_older_core_gets_only_what_was_typed_while_it_was_away() {
        let typing = typing(false);
        typing.add(b"ec", |_| true);
        typing.cut();
        typing.add(b"ho", |_| panic!("typed"));
        let mut got = Vec::new();
        let turn = typing.now();
        typing.attached(turn, None, || Ok(program(7)), || program(7), typed_into(&mut got));
        assert_eq!(got, b"ho");
        assert!(typing.lock().waits.is_empty());
    }
}
