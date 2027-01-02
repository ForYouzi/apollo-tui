//! One connection to core: calls, and streams of terminals and events, over the pipes of
//! `apollo-core connect`.

use crate::start_program::StartProgram as _;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::kept::{About, Kept, Seen};
use super::typed::{Lost, Program, Typing};

/// The protocol generation of core that Apollo speaks.
pub(crate) const GENERATION: u32 = 2;
/// What Apollo calls. A core without one of them is too old.
const METHODS: &[&str] = &[
    "doc.get",
    "doc.list",
    "doc.set",
    "events.emit",
    "events.subscribe",
    "file.read",
    "file.stat",
    "file.write",
    "machine.add",
    "machine.connect",
    "machine.disconnect",
    "machine.exec",
    "machine.list",
    "machine.rename",
    "machine.rm",
    "machine.update",
    "network.status",
    "server.status",
    "server.stop",
    "terminal.attach",
    "terminal.clear",
    "terminal.get",
    "terminal.interrupt",
    "terminal.keep",
    "terminal.kill",
    "terminal.label",
    "terminal.list",
    "terminal.park",
    "terminal.processes",
    "terminal.put_abort",
    "terminal.put_begin",
    "terminal.put_chunk",
    "terminal.put_finish",
    "terminal.read",
    "terminal.recover",
    "terminal.report",
    "terminal.resume",
    "terminal.rm",
    "terminal.run",
    "terminal.send",
    "terminal.wait",
    "terminal.write",
];
const MAX_FRAME: usize = 16 * 1024 * 1024;
/// Core answers its own calls at once; a call that waits says how long.
const CALL_TIMEOUT: Duration = Duration::from_secs(20);

const DATA: u8 = 0;
const CREDIT: u8 = 1;
const CLOSE: u8 = 2;
const RESIZE: u8 = 3;
const FOCUS: u8 = 4;
const FACTS: u8 = 5;
const AUTOMATIC_INPUT: u8 = 6;
const SIZE_CONTROL: u8 = 7;
const SNAPSHOT: u8 = 8;
const REATTACHED: u8 = 9;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CoreError {
    /// Core's own word, such as `not_found` or `conflict`; `missing`, `unreachable`, `lost`,
    /// `not_running` and `timeout` are ours.
    pub(crate) kind: String,
    pub(crate) message: String,
    pub(crate) data: Value,
}

impl CoreError {
    pub(crate) fn new(kind: &str, message: impl Into<String>) -> Self {
        Self {
            kind: kind.to_owned(),
            message: message.into(),
            data: Value::Null,
        }
    }

    /// Whether the call was done is not known.
    pub(crate) fn unanswered(method: &str) -> Self {
        Self::new("timeout", format!("apollo-core did not answer {method}"))
    }

    /// Whether a program that was to start can run in spite of this error. Core itself can be
    /// unsure.
    pub(crate) fn may_have_started(&self) -> bool {
        matches!(self.kind.as_str(), "timeout" | "lost" | "unavailable")
            || !self.data["started"].is_null()
    }

    pub(super) fn unreachable(message: impl Into<String>) -> Self {
        Self::new("unreachable", message)
    }

    /// What a command of core printed when it failed: a line of JSON for people and programs.
    pub(crate) fn from_stderr(stderr: &[u8]) -> Self {
        let error = &serde_json::from_slice::<Value>(stderr).unwrap_or_default()["error"];
        let Some(message) = error["message"].as_str() else {
            let said = String::from_utf8_lossy(stderr);
            return Self::unreachable(format!("apollo-core failed: {}", said.trim()));
        };
        let hint = error["hint"].as_str().filter(|hint| !hint.is_empty());
        Self::new(
            error["kind"].as_str().unwrap_or("error"),
            match hint {
                Some(hint) => format!("{message}; {hint}"),
                None => message.to_owned(),
            },
        )
    }

    /// The error of core that an I/O error carries.
    pub(crate) fn inside(error: &std::io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }

    fn from_reply(error: &Value) -> Self {
        let data = error["data"].clone();
        Self {
            kind: data["kind"].as_str().unwrap_or("error").to_owned(),
            message: error["message"].as_str().unwrap_or("error").to_owned(),
            data,
        }
    }
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CoreError {}

impl From<CoreError> for std::io::Error {
    fn from(error: CoreError) -> Self {
        let kind = match (error.kind.as_str(), error.data["cause"].as_str()) {
            ("not_found" | "missing", _) | (_, Some("no_program" | "no_folder")) => {
                std::io::ErrorKind::NotFound
            }
            ("unreachable" | "not_running", _) => std::io::ErrorKind::ConnectionRefused,
            ("denied", _) | (_, Some("denied")) => std::io::ErrorKind::PermissionDenied,
            ("invalid_params", _) => std::io::ErrorKind::InvalidInput,
            ("timeout", _) => std::io::ErrorKind::TimedOut,
            _ => std::io::ErrorKind::Other,
        };
        Self::new(kind, error)
    }
}

/// How long to wait before the next try to reach core again.
const RETRY: [Duration; 5] = [
    Duration::from_millis(50),
    Duration::from_millis(200),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

/// Receives one stream, on a thread of its own and in order.
pub(crate) trait Viewer: Send {
    /// Bytes to use now. What it returns goes back as answers of the terminal.
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes>;
    /// The terminal has this size from here on; `leads` when it is the size this viewer asked for.
    fn size(&mut self, _cols: u16, _rows: u16, _leads: bool) {}
    /// A whole snapshot, in place of everything before. `record` waits for what core says about
    /// the terminal.
    fn snapshot(&mut self, _snapshot: &[u8], _record: &dyn Fn() -> Option<Value>) {}
    /// The connection broke and is back: a new start of the stream follows. `answer` is what core
    /// said to the call that opened it again.
    fn reopened(&mut self, _answer: &Value) {}
    /// The stream is over. `reason` is core's JSON.
    fn closed(&mut self, _reason: Value) {}
}

enum Item {
    Reopened(Value),
    Data(Vec<u8>),
    Size(u16, u16, bool),
    Snapshot(Vec<u8>),
    Close(Value),
    /// The line to the machine of the terminal was cut and is back.
    /// With what core sent, which it wants back, how many bytes of this viewer the program got, and
    /// the turn of typing that begins.
    Reattached(Vec<u8>, Option<u64>, u64),
}

type Reply = Result<Value, CoreError>;

/// A stream, and how to open it again on another connection.
#[derive(Clone)]
struct Open {
    items: Sender<Item>,
    method: String,
    params: Arc<Mutex<Value>>,
    /// Changes with every connection: `NOWHERE` until it is open there, `CLOSED` when nobody
    /// needs it any more.
    channel: Arc<AtomicU32>,
    typing: Arc<Typing>,
    /// Its number for `typing`.
    turn: u64,
    record: LastRecord,
    /// It was open before, and its viewer has to know that it begins anew.
    again: bool,
}

/// Channel 0 has the calls, so it is no stream.
const NOWHERE: u32 = 0;
const CLOSED: u32 = u32::MAX;

/// A call that is on its way.
pub(crate) struct Asked {
    method: &'static str,
    id: u64,
    answer: Receiver<Reply>,
}

impl Asked {
    /// What [`Core::cancel`] takes.
    pub(crate) fn id(&self) -> u64 {
        self.id
    }
}

/// Calls that were sent before anybody needs their answers.
#[derive(Default)]
struct Ahead {
    calls: HashMap<String, std::collections::VecDeque<Sent>>,
    streams: HashMap<String, Opening>,
    /// The versions that a subscription gave after them.
    versions: HashMap<String, u64>,
}

enum Sent {
    Waits(u64, Receiver<Reply>),
    Came(Reply),
}

/// A stream whose answer has not come yet.
struct Opening {
    open: Open,
    items: Receiver<Item>,
    answer: Receiver<Reply>,
}

/// What core says about the terminal of a stream. It is asked together with the stream, so that
/// nobody waits for one trip after the other.
#[derive(Clone, Default)]
struct Record(Arc<Mutex<Known>>);

/// That of the connection of now.
type LastRecord = Arc<Mutex<Record>>;

#[derive(Default)]
enum Known {
    #[default]
    Nothing,
    Asked(Weak<Core>, Asked),
    Heard(Value),
}

impl Record {
    fn ask(core: &Arc<Core>, terminal: &Value) -> Self {
        if terminal.is_null() {
            return Self::default();
        }
        let asked = core.ask("terminal.get", json!({"terminal": terminal}));
        Self(Arc::new(Mutex::new(asked.map_or(Known::Nothing, |asked| {
            Known::Asked(Arc::downgrade(core), asked)
        }))))
    }

    fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    fn hear(&self) -> Option<Value> {
        let mut known = lock(&self.0);
        if let Known::Asked(core, asked) = &*known {
            let heard = core.upgrade().and_then(|core| core.hear(asked).ok());
            *known = heard.map_or(Known::Nothing, Known::Heard);
        }
        match &*known {
            Known::Heard(record) => Some(record.clone()),
            _ => None,
        }
    }
}

fn key(method: &str, params: &Value) -> String {
    format!("{method} {params}")
}

impl Ahead {
    /// Whether a document of this answer changed before anybody listened.
    fn is_old(&self, method: &str, params: &Value, answer: &Value) -> bool {
        let older = |name: &Value, version: &Value| {
            let name = name.as_str().unwrap_or_default();
            let known = self.versions.get(name).copied().unwrap_or(0);
            version.as_u64().unwrap_or(0) < known
        };
        match method {
            "doc.get" => older(&params["name"], &answer["version"]),
            "doc.list" => {
                let prefix = params["prefix"].as_str().unwrap_or_default();
                let listed = answer["docs"].as_array().map_or(&[][..], Vec::as_slice);
                let known = self.versions.keys();
                listed.iter().any(|doc| older(&doc["name"], &doc["version"]))
                    || known
                        .filter(|name| name.starts_with(prefix))
                        .any(|name| listed.iter().all(|doc| doc["name"] != name.as_str()))
            }
            _ => false,
        }
    }
}

struct Waiting {
    reply: Sender<Reply>,
    /// Receives the channel that the answer opens.
    stream: Option<Open>,
    about: Option<About>,
}

#[derive(Default)]
struct Shared {
    waiting: HashMap<u64, Waiting>,
    streams: HashMap<u32, Open>,
    /// Streams that could not be opened again before the next connection was lost too.
    homeless: Vec<Open>,
    lost: bool,
    /// Core ends now: don't dial it again, which would start it.
    leaving: bool,
}

/// One connection.
struct Line {
    writer: ChildStdin,
    /// Which connection of this process it is.
    number: u64,
}

pub(crate) struct Core {
    command: Mutex<Command>,
    line: Mutex<Line>,
    /// The process that carries the connection. It is beside the line, as a write can hold that
    /// for as long as this lives.
    child: Mutex<Child>,
    shared: Mutex<Shared>,
    next_id: AtomicU64,
    hello: Value,
    is_far: bool,
    /// It can change when core ends and a newer one comes.
    knows_agents: AtomicBool,
    ahead: Mutex<Ahead>,
    /// All that is followed on another machine. Here a call takes no time.
    kept: Mutex<Kept>,
    /// News came that `kept` knows now, or none will.
    told: Condvar,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Starts `command` and greets core.
type Dialed = (Child, Line, BufReader<ChildStdout>, Value);

fn dial(command: &mut Command, is_far: bool) -> Result<Dialed, CoreError> {
    // A terminal that closes hangs up on all in its group. This line has to live longer than the
    // process that it serves, whose last words go over it. It asks nobody anything.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .start()
        .map_err(|error| CoreError::unreachable(format!("cannot start apollo-core: {error}")))?;
    let (Some(mut writer), Some(reader), Some(mut errors)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(CoreError::unreachable("apollo-core has no pipes"));
    };
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "hello",
                       "params": {"generation": GENERATION, "framed": true}});
    let mut line = String::new();
    let greeted = writeln!(writer, "{hello}")
        .and_then(|()| writer.flush())
        .and_then(|()| reader.read_line(&mut line));
    if greeted.is_err() || line.is_empty() {
        let mut why = Vec::new();
        let _ = errors.read_to_end(&mut why);
        let _ = child.wait();
        return Err(CoreError::unreachable(CoreError::from_stderr(&why).message));
    }
    let reply: Value = serde_json::from_str(&line)
        .map_err(|error| CoreError::unreachable(format!("bad greeting of apollo-core: {error}")))?;
    let hello = &reply["result"];
    match reply["error"]["data"]["kind"].as_str() {
        _ if reply["error"].is_null() => check(hello, is_far)?,
        Some("unsupported_generation") => return Err(too_new("")),
        _ => return Err(CoreError::from_reply(&reply["error"])),
    }
    if let Some(now_ms) = hello["now_ms"].as_u64() {
        crate::app::follow_clock_of_core(now_ms);
    }
    // Core says there what it thinks of itself. A full pipe would stop it.
    std::thread::spawn(move || std::io::copy(&mut errors, &mut std::io::sink()));
    let line = Line { writer, number: 0 };
    Ok((child, line, reader, reply["result"].clone()))
}

fn too_new(version: &str) -> CoreError {
    CoreError::new(
        "too_new",
        format!(
            "apollo-core{version} is too new for this apollo; install the newest apollo with: {}",
            crate::brand::INSTALL_COMMAND
        ),
    )
}

/// Whether core says which agents run, or that a person turned that off. One before 0.1.4 can't.
fn knows_agents(hello: &Value) -> bool {
    hello["agents"].is_boolean()
}

/// Whether Apollo can work with the core that said this about itself. One on another machine works
/// without a word about its agents: somebody else may have to update it.
fn check(hello: &Value, is_far: bool) -> Result<(), CoreError> {
    let version = hello["version"].as_str().unwrap_or("?");
    let generation = hello["generation"].as_u64().unwrap_or(0);
    if generation > GENERATION.into() {
        return Err(too_new(&format!(" {version}")));
    }
    let has = |method: &&str| {
        let methods = hello["methods"].as_array();
        methods.is_some_and(|methods| methods.iter().any(|known| known == method))
    };
    if generation == u64::from(GENERATION)
        && METHODS.iter().all(has)
        && (is_far || knows_agents(hello))
    {
        return Ok(());
    }
    Err(CoreError::new(
        "needs_update",
        format!(
            "apollo-core {version} is too old for this apollo; run `{}`",
            super::find::update_command()
        ),
    ))
}

impl Core {
    pub(crate) fn connect(command: Command) -> Result<Arc<Self>, CoreError> {
        Self::connect_with(command, Kept::only(apollo_hooks::DOCUMENT), false)
    }

    /// Keeps documents: each call takes a trip to another machine.
    pub(crate) fn connect_far(command: Command) -> Result<Arc<Self>, CoreError> {
        Self::connect_with(command, Kept::default(), true)
    }

    fn connect_with(
        mut command: Command,
        kept: Kept,
        is_far: bool,
    ) -> Result<Arc<Self>, CoreError> {
        let (child, line, reader, hello) = dial(&mut command, is_far)?;
        let core = Arc::new(Self {
            command: Mutex::new(command),
            line: Mutex::new(line),
            child: Mutex::new(child),
            shared: Mutex::default(),
            next_id: AtomicU64::new(1),
            knows_agents: AtomicBool::new(knows_agents(&hello)),
            hello,
            is_far,
            ahead: Mutex::default(),
            kept: Mutex::new(kept),
            told: Condvar::new(),
        });
        core.read_from(reader)?;
        Ok(core)
    }

    fn read_from(self: &Arc<Self>, mut reader: BufReader<ChildStdout>) -> Result<(), CoreError> {
        let weak = Arc::downgrade(self);
        crate::thread_spawn::spawn_named("apollo-core-read", move || {
            while let Ok((channel, kind, payload)) = read_frame(&mut reader) {
                let Some(core) = weak.upgrade() else { return };
                core.receive(channel, kind, payload);
            }
            if let Some(core) = weak.upgrade() {
                let streams = core.lose();
                drop(core);
                come_back(&weak, streams);
            }
        })
        .map(drop)
        .map_err(|error| CoreError::new("unavailable", error.to_string()))
    }

    /// What core said about itself.
    pub(crate) fn hello(&self) -> &Value {
        &self.hello
    }

    /// Whether it says which agents run and how they are.
    pub(crate) fn knows_agents(&self) -> bool {
        self.knows_agents.load(Ordering::Acquire)
    }

    /// The permanent id of this core.
    pub(crate) fn id(&self) -> &str {
        self.hello["core"]["id"].as_str().unwrap_or_default()
    }

    /// What it calls itself, which is the name of its computer.
    pub(crate) fn name(&self) -> &str {
        self.hello["core"]["name"].as_str().unwrap_or_default()
    }

    /// Core is about to end, and this process must not start it again.
    pub(crate) fn leave(&self) {
        lock(&self.shared).leaving = true;
    }

    /// Ends the line, as one that nothing comes over any more. It is dialed again.
    pub(super) fn hang_up(&self) {
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Sends calls that will be needed soon, all at once: over a long line each one takes a trip.
    /// The next equal call gets the answer. Listen to the documents before.
    pub(crate) fn send_ahead(&self, calls: impl IntoIterator<Item = (&'static str, Value)>) {
        for (method, params) in calls {
            let key = key(method, &params);
            if let Ok(sent) = self.send_call(method, params, None) {
                lock(&self.ahead)
                    .calls
                    .entry(key)
                    .or_default()
                    .push_back(Sent::Waits(sent.0, sent.1));
            }
        }
    }

    /// The same for a stream: the next equal [`Self::open`] gets it.
    pub(crate) fn open_ahead(self: &Arc<Self>, method: &str, params: Value) {
        let key = key(method, &params);
        if let Ok(opening) = self.begin_open(method, params, Arc::default()) {
            lock(&self.ahead).streams.insert(key, opening);
        }
    }

    /// Waits for the answer of a call that was sent ahead. Whether it is there and not old.
    pub(crate) fn has_ahead(&self, method: &str, params: &Value) -> bool {
        let key = key(method, params);
        let sent = lock(&self.ahead)
            .calls
            .get_mut(&key)
            .and_then(std::collections::VecDeque::pop_front);
        let Some(sent) = sent else {
            return false;
        };
        let reply = self.came(method, sent);
        let mut ahead = lock(&self.ahead);
        let good = reply
            .as_ref()
            .is_ok_and(|answer| !ahead.is_old(method, params, answer));
        let sent = ahead.calls.entry(key).or_default();
        sent.push_front(Sent::Came(reply));
        good
    }

    fn came(&self, method: &str, sent: Sent) -> Reply {
        match sent {
            Sent::Waits(id, answer) => self.wait(method, id, &answer, CALL_TIMEOUT),
            Sent::Came(reply) => reply,
        }
    }

    /// Forgets what was sent ahead and not used: later it would be old.
    pub(crate) fn drop_ahead(&self) {
        let left = std::mem::take(&mut *lock(&self.ahead));
        for opening in left.streams.into_values() {
            opening.open.channel.store(CLOSED, Ordering::Release);
        }
    }

    /// The versions of documents that a subscription began with.
    pub(crate) fn heard_versions(&self, docs: &Value) {
        let versions = docs.as_array().into_iter().flatten().filter_map(|doc| {
            Some((doc["name"].as_str()?.to_owned(), doc["version"].as_u64()?))
        });
        lock(&self.ahead).versions.extend(versions);
    }

    fn take_ahead(&self, method: &str, params: &Value) -> Option<Reply> {
        let sent = {
            let mut ahead = lock(&self.ahead);
            if ahead.calls.is_empty() {
                return None;
            }
            ahead.calls.get_mut(&key(method, params))?.pop_front()?
        };
        let reply = self.came(method, sent);
        let good = reply
            .as_ref()
            .is_ok_and(|answer| !lock(&self.ahead).is_old(method, params, answer));
        good.then_some(reply)
    }

    /// The answer, when it is here already.
    fn known(&self, method: &str, params: &Value) -> Option<Reply> {
        self.take_ahead(method, params)
            .or_else(|| lock(&self.kept).answer(method, params).map(Ok))
    }

    /// A document that this process follows, as far as core told, without a call. `None`: only core
    /// knows it.
    pub(crate) fn followed(&self, name: &str) -> Option<(Value, Seen)> {
        lock(&self.kept).followed(name)
    }

    /// The name of this process in the messages to all others, whose numbers are in `sent`.
    pub(crate) fn knows_itself(&self, me: &str) {
        lock(&self.kept).knows_itself(me);
    }

    /// Waits until a message of this process came back, and with it all that core told before. False
    /// when that is not known.
    pub(crate) fn heard_back(&self, message: u64, seen: Seen, patience: Duration) -> bool {
        let end = Instant::now() + patience;
        let mut kept = lock(&self.kept);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match kept.has_heard(message, seen) {
                Some(false) if !left.is_zero() => {}
                heard => return heard == Some(true),
            }
            let waited = self.told.wait_timeout(kept, left);
            kept = waited.unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
    }

    /// Calls a method and waits for its answer.
    pub(crate) fn call(&self, method: &str, params: Value) -> Reply {
        if let Some(reply) = self.known(method, &params) {
            return reply;
        }
        self.call_for(method, params, CALL_TIMEOUT)
    }

    /// Calls a method whose answer nobody needs.
    pub(crate) fn post(&self, method: &str, params: Value) {
        if let Err(error) = self.send_call(method, params, None) {
            tracing::debug!(
                "a call of {method} was lost: {}",
                crate::logging::known(&error)
            );
        }
    }

    /// Whether the connection is lost and not back yet.
    pub(crate) fn is_away(&self) -> bool {
        lock(&self.shared).lost
    }

    /// Which connection this is. The next one can be to a core that started again and has not
    /// kept everything.
    pub(crate) fn connection(&self) -> u64 {
        lock(&self.line).number
    }

    /// The same as `call`, but only on this connection.
    pub(crate) fn call_on(&self, connection: u64, method: &str, params: Value) -> Reply {
        if let Some(reply) = self.known(method, &params) {
            return reply;
        }
        let (id, answer) = self.send(Way::Calls(Some(connection)), method, params, None)?;
        self.wait(method, id, &answer, CALL_TIMEOUT)
    }

    /// Sends a call now; [`Self::hear`] waits for what comes of it.
    pub(crate) fn ask(&self, method: &'static str, params: Value) -> Result<Asked, CoreError> {
        let (id, answer) = self.send_call(method, params, None)?;
        Ok(Asked { method, id, answer })
    }

    pub(crate) fn hear(&self, asked: &Asked) -> Reply {
        self.hear_for(asked, CALL_TIMEOUT)
    }

    /// The same for a call that takes its time.
    pub(crate) fn hear_for(&self, asked: &Asked, timeout: Duration) -> Reply {
        self.wait(asked.method, asked.id, &asked.answer, timeout)
    }

    /// Makes core end what a call started, such as the program of `machine.exec`. Whoever waits for
    /// the answer hears that at once, as core gives none then.
    pub(crate) fn cancel(&self, call: u64) {
        let Some(waiting) = lock(&self.shared).waiting.remove(&call) else {
            return;
        };
        let _ = waiting.reply.send(Err(CoreError::new("cancelled", "the call was cancelled")));
        let cancel = json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": call}});
        // Without a line core ended it already.
        let _ = self.write(Way::Calls(None), DATA, cancel.to_string().as_bytes());
    }

    /// The next read of this document asks core, also when it is kept.
    pub(crate) fn doubt(&self, name: &str) {
        lock(&self.kept).doubt(name);
    }

    /// The answer if it is there already.
    pub(crate) fn heard(&self, asked: &Asked) -> Option<Reply> {
        match asked.answer.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            answer => Some(answer.unwrap_or_else(|_| Err(CoreError::unanswered(asked.method)))),
        }
    }

    fn wait(&self, method: &str, id: u64, answer: &Receiver<Reply>, timeout: Duration) -> Reply {
        answer.recv_timeout(timeout).unwrap_or_else(|_| {
            let waiting = lock(&self.shared).waiting.remove(&id);
            let about = waiting.and_then(|waiting| waiting.about);
            if let Some(About::Set(name, _)) = about {
                // Core can have done it.
                lock(&self.kept).doubt(&name);
            }
            Err(CoreError::unanswered(method))
        })
    }

    /// The same as `call` for one that takes its time.
    pub(crate) fn call_for(&self, method: &str, params: Value, timeout: Duration) -> Reply {
        let (id, answer) = self.send_call(method, params, None)?;
        self.wait(method, id, &answer, timeout)
    }

    /// Calls a method whose answer opens a stream, and gives that to `viewer`.
    pub(crate) fn open(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        viewer: impl FnOnce(&Value, &Stream) -> Box<dyn Viewer> + Send + 'static,
    ) -> Result<(Value, Stream), CoreError> {
        self.open_to_type(method, params, Arc::default(), viewer)
    }

    /// The same for a stream that goes on with what was typed before it.
    pub(super) fn open_to_type(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        typing: Arc<Typing>,
        viewer: impl FnOnce(&Value, &Stream) -> Box<dyn Viewer> + Send + 'static,
    ) -> Result<(Value, Stream), CoreError> {
        let ahead = lock(&self.ahead).streams.remove(&key(method, &params));
        let Opening {
            open,
            items: received,
            answer,
        } = match ahead {
            Some(opening) => opening,
            None => self.begin_open(method, params, typing)?,
        };
        let answer = answer.recv_timeout(CALL_TIMEOUT).map_err(|_| {
            CoreError::new("timeout", format!("apollo-core did not answer {method}"))
        })??;
        channel_of(&answer)
            .ok_or_else(|| CoreError::new("unavailable", format!("{method} opened no stream")))?;
        let stream = Stream {
            core: self.clone(),
            channel: open.channel,
            params: open.params,
            typing: open.typing,
            record: open.record,
        };
        stream.go_on_typing(open.turn, answer["input_received"].as_u64());
        let viewer = viewer(&answer, &stream);
        let used = stream.clone();
        crate::thread_spawn::spawn_named("apollo-core-stream", move || {
            view(received, viewer, &used);
        })
        .map_err(|error| CoreError::new("unavailable", error.to_string()))?;
        Ok((answer, stream))
    }

    /// The same without waiting for the answer. What is typed meanwhile goes in when it is there.
    pub(super) fn open_later(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        typing: Arc<Typing>,
        viewer: impl FnOnce(&Value, &Stream) -> Box<dyn Viewer> + Send + 'static,
    ) -> Result<Stream, CoreError> {
        let sent = params.clone();
        let Opening {
            open,
            items: received,
            answer,
        } = self.begin_open(method, params, typing)?;
        let stream = self.stream_of(&open);
        let used = stream.clone();
        crate::thread_spawn::spawn_named("apollo-core-stream", move || {
            let answer = answer
                .recv_timeout(CALL_TIMEOUT)
                .unwrap_or_else(|_| Err(CoreError::new("timeout", "apollo-core did not answer")));
            let viewer = viewer(answer.as_ref().unwrap_or(&Value::Null), &used);
            match answer {
                Ok(answer) => {
                    used.go_on_typing(open.turn, answer["input_received"].as_u64());
                    used.catch_up(&sent);
                }
                Err(error) => used.core.not_open(&open, &error),
            }
            // Only the core keeps the way in, so that this ends with the stream.
            drop(open);
            view(received, viewer, &used);
        })
        .map_err(|error| CoreError::new("unavailable", error.to_string()))?;
        Ok(stream)
    }

    fn stream_of(self: &Arc<Self>, open: &Open) -> Stream {
        Stream {
            core: self.clone(),
            channel: open.channel.clone(),
            params: open.params.clone(),
            typing: open.typing.clone(),
            record: open.record.clone(),
        }
    }

    fn begin_open(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        typing: Arc<Typing>,
    ) -> Result<Opening, CoreError> {
        let (items, received) = mpsc::channel();
        let open = Open {
            items,
            method: method.to_owned(),
            params: Arc::new(Mutex::new(params.clone())),
            channel: Arc::default(),
            turn: typing.begin(),
            typing,
            record: Arc::default(),
            again: false,
        };
        let terminal = params["terminal"].clone();
        let (_, answer) = self.send_call(method, params, Some(open.clone()))?;
        *lock(&open.record) = Record::ask(self, &terminal);
        Ok(Opening {
            open,
            items: received,
            answer,
        })
    }

    fn send_call(
        &self,
        method: &str,
        params: Value,
        stream: Option<Open>,
    ) -> Result<(u64, Receiver<Reply>), CoreError> {
        self.send(Way::Calls(None), method, params, stream)
    }

    fn send(
        &self,
        way: Way<'_>,
        method: &str,
        params: Value,
        stream: Option<Open>,
    ) -> Result<(u64, Receiver<Reply>), CoreError> {
        debug_assert!(METHODS.contains(&method), "add {method} to METHODS");
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = mpsc::channel();
        {
            let mut shared = lock(&self.shared);
            if shared.lost {
                return Err(lost());
            }
            let about = lock(&self.kept).about(method, &params);
            shared.waiting.insert(
                id,
                Waiting {
                    reply,
                    stream,
                    about,
                },
            );
        }
        let call = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(error) = self.write(way, DATA, call.to_string().as_bytes()) {
            lock(&self.shared).waiting.remove(&id);
            return Err(error);
        }
        Ok((id, answer))
    }

    fn write(&self, way: Way<'_>, kind: u8, payload: &[u8]) -> Result<(), CoreError> {
        let mut line = lock(&self.line);
        // The line can't change while it is locked, so the frame can't go to another terminal.
        let channel = match way {
            Way::Calls(Some(connection)) if connection != line.number => return Err(lost()),
            Way::Calls(_) => 0,
            Way::Stream(channel) => match channel.load(Ordering::Acquire) {
                NOWHERE | CLOSED => return Err(lost()),
                channel => channel,
            },
        };
        let mut frame = Vec::with_capacity(9 + payload.len());
        frame.extend_from_slice(&channel.to_le_bytes());
        frame.push(kind);
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(payload);
        line.writer
            .write_all(&frame)
            .and_then(|()| line.writer.flush())
            .map_err(|_| lost())
    }

    fn receive(&self, channel: u32, kind: u8, payload: Vec<u8>) {
        if channel == 0 {
            for line in payload.split(|byte| *byte == b'\n') {
                if let Ok(message) = serde_json::from_slice(line) {
                    self.answer(message);
                }
            }
            return;
        }
        if let (CREDIT, [c0, c1, c2, c3]) = (kind, payload.as_slice()) {
            // At once: when the connection ends right after this, it has to count.
            if let Some(stream) = lock(&self.shared).streams.get(&channel) {
                stream.typing.passed(u32::from_le_bytes([*c0, *c1, *c2, *c3]));
            }
            return;
        }
        let mut shared = lock(&self.shared);
        let item = match (kind, payload.as_slice()) {
            (DATA, _) => Item::Data(payload),
            (SNAPSHOT, _) => Item::Snapshot(payload),
            (SIZE_CONTROL, [c0, c1, r0, r1, flags]) => Item::Size(
                u16::from_le_bytes([*c0, *c1]),
                u16::from_le_bytes([*r0, *r1]),
                flags & 1 != 0,
            ),
            (REATTACHED, _) => {
                let Some(stream) = shared.streams.get_mut(&channel) else {
                    return;
                };
                stream.turn = stream.typing.lost(stream.turn);
                let received = payload.get(4..12).and_then(|count| count.try_into().ok());
                Item::Reattached(payload, received.map(u64::from_le_bytes), stream.turn)
            }
            (CLOSE, _) => Item::Close(serde_json::from_slice(&payload).unwrap_or(Value::Null)),
            _ => return,
        };
        if let Item::Data(news) = &item {
            let stream = shared.streams.get(&channel);
            if stream.is_some_and(|stream| stream.method == "events.subscribe") {
                lock(&self.kept).news(channel, news);
                self.told.notify_all();
            }
        }
        if kind == CLOSE {
            if let Some(stream) = shared.streams.remove(&channel) {
                stream.typing.lost(stream.turn);
                // The number can be another terminal's later.
                stream.channel.store(CLOSED, Ordering::Release);
                let _ = stream.items.send(item);
            }
        } else if let Some(stream) = shared.streams.get(&channel) {
            let _ = stream.items.send(item);
        }
    }

    fn answer(&self, message: Value) {
        let Some(id) = message["id"].as_u64() else {
            return;
        };
        let mut shared = lock(&self.shared);
        let Some(waiting) = shared.waiting.remove(&id) else {
            return;
        };
        let reply = if message["error"].is_null() {
            Ok(message["result"].clone())
        } else {
            Err(CoreError::from_reply(&message["error"]))
        };
        if let Some(about) = waiting.about {
            lock(&self.kept).came(about, &reply);
        }
        // Before the next frame is read: that can be on the new channel already.
        let mut unneeded = None;
        if let (Some(stream), Some(channel)) =
            (waiting.stream, reply.as_ref().ok().and_then(channel_of))
        {
            let opened = stream
                .channel
                .try_update(Ordering::AcqRel, Ordering::Acquire, |now| (now != CLOSED).then_some(channel));
            if opened.is_ok() {
                if let Some(answer) = reply.as_ref().ok().filter(|_| stream.again) {
                    let _ = stream.items.send(Item::Reopened(answer.clone()));
                }
                shared.streams.insert(channel, stream);
            } else {
                unneeded = Some(AtomicU32::new(channel));
            }
        }
        let _ = waiting.reply.send(reply);
        drop(shared);
        if let Some(channel) = unneeded {
            // Nobody waited for it.
            let _ = self.write(Way::Stream(&channel), CLOSE, &[]);
        }
    }

    /// Whether this is the connection of this process, and not one more to the same core.
    pub(super) fn is_main(&self) -> bool {
        super::active().is_some_and(|main| std::ptr::eq(&**main, self))
    }

    /// Fails what waits for an answer, and gives the streams that need a new connection.
    fn lose(&self) -> Vec<Open> {
        self.drop_ahead();
        let mut shared = lock(&self.shared);
        shared.lost = true;
        lock(&self.kept).forget();
        self.told.notify_all();
        if !shared.leaving && self.is_main() {
            crate::logging::rare(format_args!("lost apollo-core, tries to connect again"));
        }
        for (_, waiting) in shared.waiting.drain() {
            let _ = waiting.reply.send(Err(lost()));
        }
        let homeless = std::mem::take(&mut shared.homeless);
        let mut open: Vec<_> = shared.streams.drain().map(|(_, stream)| stream).collect();
        for stream in &mut open {
            stream.turn = stream.typing.lost(stream.turn);
            // Its channel can be another terminal's on the next connection.
            let _ = stream
                .channel
                .try_update(Ordering::AcqRel, Ordering::Acquire, |channel| {
                    (channel != CLOSED).then_some(NOWHERE)
                });
        }
        open.into_iter().chain(homeless).collect()
    }

    /// Opens a stream on the new connection as it was on the old one.
    fn reopen(self: &Arc<Self>, open: &Open) {
        if open.channel.load(Ordering::Acquire) == CLOSED {
            return;
        }
        let known = lock(&open.params).clone();
        let mut params = known.clone();
        params["resumed"] = json!(true);
        if open.method != "terminal.attach" {
            params
                .as_object_mut()
                .map(|params| params.remove("resumed"));
        }
        let terminal = params["terminal"].clone();
        let again = Open {
            again: true,
            ..open.clone()
        };
        let sent = {
            // The viewer can have the new start already, and must not see the old record then.
            let mut record = lock(&open.record);
            let sent = self.send_call(&open.method, params, Some(again));
            if sent.is_ok() {
                *record = Record::ask(self, &terminal);
            }
            sent
        };
        let answer = sent.and_then(|(_, answer)| {
            answer
                .recv_timeout(CALL_TIMEOUT)
                .unwrap_or_else(|_| Err(lost()))
        });
        match answer {
            Ok(answer) => {
                let received = answer["input_received"].as_u64();
                let stream = self.stream_of(open);
                stream.go_on_typing(open.turn, received);
                stream.catch_up(&known);
            }
            Err(error) => self.not_open(open, &error),
        }
    }

    /// Core did not open a stream.
    fn not_open(self: &Arc<Self>, open: &Open, error: &CoreError) {
        if error.kind == "lost" {
            let mut shared = lock(&self.shared);
            if shared.lost {
                // The next connection opens it.
                shared.homeless.push(open.clone());
            } else {
                drop(shared);
                self.reopen(open);
            }
            return;
        }
        tracing::debug!(
            "no stream of {}: {}",
            open.method,
            crate::logging::known(error)
        );
        // Only a terminal that is gone has ended. Another one can wait for its recovery.
        let ended = matches!(error.kind.as_str(), "not_found" | "finished");
        let reason = if ended { "exited" } else { "unavailable" };
        open.channel.store(CLOSED, Ordering::Release);
        let _ = open.items.send(Item::Close(json!({"reason": reason})));
    }
}

/// Dials until core answers again, then opens the streams that were open.
fn come_back(core: &Weak<Core>, streams: Vec<Open>) {
    super::machines::lost(core);
    for pause in RETRY
        .iter()
        .chain(std::iter::repeat(&RETRY[RETRY.len() - 1]))
    {
        std::thread::sleep(*pause);
        let Some(core) = core.upgrade() else { return };
        if lock(&core.shared).leaving {
            return;
        }
        if !super::machines::may_dial() {
            continue;
        }
        let dialed = dial(&mut lock(&core.command), core.is_far);
        let (child, mut line, reader, hello) = match dialed {
            Ok(dialed) => dialed,
            Err(error) => {
                tracing::debug!(
                    "apollo-core is not back yet: {}",
                    crate::logging::known(&error)
                );
                super::machines::end_if_stuck();
                continue;
            }
        };
        core.hang_up();
        core.knows_agents.store(knows_agents(&hello), Ordering::Release);
        *lock(&core.child) = child;
        {
            let mut current = lock(&core.line);
            line.number = current.number + 1;
            *current = line;
        }
        let homeless = {
            let mut shared = lock(&core.shared);
            shared.lost = false;
            std::mem::take(&mut shared.homeless)
        };
        if let Err(error) = core.read_from(reader) {
            tracing::error!(
                "cannot connect to apollo-core again: {}",
                crate::logging::known(&error)
            );
            return;
        }
        if core.is_main() {
            crate::logging::rare(format_args!("connected to apollo-core again"));
        }
        for stream in streams.iter().chain(&homeless) {
            core.reopen(stream);
        }
        return;
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.hang_up();
    }
}

/// Where a frame goes.
#[derive(Clone, Copy)]
enum Way<'a> {
    /// A call, perhaps only on one connection.
    Calls(Option<u64>),
    Stream(&'a AtomicU32),
}

fn lost() -> CoreError {
    CoreError::new("lost", "the connection to apollo-core is lost")
}

fn channel_of(answer: &Value) -> Option<u32> {
    answer["channel"].as_u64()?.try_into().ok()
}

fn read_frame(reader: &mut impl Read) -> std::io::Result<(u32, u8, Vec<u8>)> {
    let mut head = [0; 9];
    reader.read_exact(&mut head)?;
    let [c0, c1, c2, c3, kind, l0, l1, l2, l3] = head;
    let length = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
    if length > MAX_FRAME {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload)?;
    Ok((u32::from_le_bytes([c0, c1, c2, c3]), kind, payload))
}

/// Hands the items of a stream to its viewer and gives the credit back.
fn view(received: Receiver<Item>, mut viewer: Box<dyn Viewer>, stream: &Stream) {
    let mut snapshot = Vec::new();
    let mut last: Option<Record> = None;
    for item in received {
        // Something of the screen before the end of a snapshot: it was cut short.
        if !matches!(item, Item::Snapshot(_) | Item::Reattached(..)) {
            snapshot.clear();
        }
        match item {
            Item::Reopened(answer) => viewer.reopened(&answer),
            Item::Data(bytes) => {
                if !bytes.is_empty() {
                    for answer in viewer.data(&bytes) {
                        stream.answer(&answer);
                    }
                }
                stream.used(bytes.len());
            }
            Item::Snapshot(piece) => {
                let record = stream.record();
                if snapshot.is_empty() && last.is_some_and(|last| last.is(&record)) {
                    // This viewer fell behind, and what it missed can have changed the terminal.
                    stream.ask_record();
                }
                last = Some(stream.record());
                snapshot.extend_from_slice(&piece);
                stream.used(piece.len());
                if let Some((length, rest)) = snapshot.split_first_chunk::<4>() {
                    if rest.len() >= u32::from_le_bytes(*length) as usize {
                        let whole = &rest[..u32::from_le_bytes(*length) as usize];
                        viewer.snapshot(whole, &|| stream.record().hear());
                        snapshot.clear();
                    }
                }
            }
            Item::Size(cols, rows, leads) => viewer.size(cols, rows, leads),
            Item::Reattached(told, received, turn) => {
                // Core takes nothing until it hears this.
                let _ = stream.write(REATTACHED, &told);
                stream.ask_record();
                stream.go_on_typing(turn, received);
            }
            Item::Close(reason) => {
                viewer.closed(reason);
                return;
            }
        }
    }
}

/// The way back to core on a stream.
#[derive(Clone)]
pub(crate) struct Stream {
    core: Arc<Core>,
    channel: Arc<AtomicU32>,
    params: Arc<Mutex<Value>>,
    typing: Arc<Typing>,
    record: LastRecord,
}

impl Stream {
    fn record(&self) -> Record {
        lock(&self.record).clone()
    }

    fn ask_record(&self) {
        let terminal = lock(&self.params)["terminal"].clone();
        *lock(&self.record) = Record::ask(&self.core, &terminal);
    }

    fn write(&self, kind: u8, payload: &[u8]) -> Result<(), CoreError> {
        self.core.write(Way::Stream(&self.channel), kind, payload)
    }

    /// What a person or a script types. While the connection is away it waits. It does so too
    /// when the stream is over, for the next stream of this viewer, but that may never come.
    pub(crate) fn input(&self, bytes: &[u8]) -> Result<(), CoreError> {
        self.typing.add(bytes, |bytes| self.types(bytes));
        match self.channel.load(Ordering::Acquire) {
            CLOSED => Err(lost()),
            _ => Ok(()),
        }
    }

    /// The stream is open: what waited goes in, if the same program still runs.
    fn go_on_typing(&self, turn: u64, received: Option<u64>) {
        let terminal = lock(&self.params)["terminal"].clone();
        if terminal.is_null() {
            return;
        }
        let terminal = json!({"terminal": terminal});
        let now = || match self.core.call("terminal.get", terminal) {
            Ok(record) => Ok(Program::of(&record)),
            Err(error) if error.kind == "lost" => Err(Lost),
            Err(_) => Ok(None),
        };
        // Heard only when somebody needs it, so that nobody waits for it now.
        let record = self.record();
        let later = move || Program::of(&record.hear()?);
        self.typing
            .attached(turn, received, now, later, |bytes| self.types(bytes));
        if self.typing.has_focus() {
            self.focus(true);
        }
    }

    /// Whether the person is at this viewer. Core tells the program, which loses the focus only
    /// when no viewer has it any more. To gain it takes the size too.
    pub(crate) fn focus(&self, gained: bool) {
        let _ = self.write(FOCUS, &[u8::from(gained)]);
    }

    fn types(&self, bytes: &[u8]) -> bool {
        self.write(DATA, bytes).is_ok()
    }

    /// Tells what changed since core was asked with `sent`.
    fn catch_up(&self, sent: &Value) {
        let now = lock(&self.params).clone();
        let mut facts = json!({});
        if now["display"] != sent["display"] {
            facts = now["display"].clone();
        }
        if now["cols"] != sent["cols"] || now["rows"] != sent["rows"] {
            // It counts at once if this viewer leads, and takes the lead from nobody.
            facts["size"] = json!({"cols": now["cols"], "rows": now["rows"]});
        }
        if facts != json!({}) {
            self.facts(&facts);
        }
    }

    /// What the terminal itself answers to the program.
    pub(crate) fn answer(&self, bytes: &[u8]) {
        let _ = self.write(AUTOMATIC_INPUT, bytes);
    }

    fn used(&self, bytes: usize) {
        if bytes > 0 {
            let credit = (bytes as u32).to_le_bytes();
            let _ = self.write(CREDIT, &credit);
        }
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) {
        {
            let mut params = lock(&self.params);
            params["cols"] = json!(cols);
            params["rows"] = json!(rows);
        }
        let [c0, c1] = cols.to_le_bytes();
        let [r0, r1] = rows.to_le_bytes();
        let _ = self.write(RESIZE, &[c0, c1, r0, r1]);
    }

    /// Changed colors, cell size and the like: `Display` of core's schema.
    pub(crate) fn facts(&self, facts: &Value) {
        {
            // They count on the next connection too.
            let mut params = lock(&self.params);
            for (name, fact) in facts.as_object().into_iter().flatten() {
                if name == "size" {
                    params["cols"] = fact["cols"].clone();
                    params["rows"] = fact["rows"].clone();
                } else {
                    params["display"][name] = fact.clone();
                }
            }
        }
        let _ = self.write(FACTS, facts.to_string().as_bytes());
    }

    pub(crate) fn close(&self) {
        let _ = self.write(CLOSE, &[]);
        self.channel.store(CLOSED, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello(generation: u32, methods: &[&str]) -> Value {
        json!({"generation": generation, "version": "0.0.9", "methods": methods, "agents": true})
    }

    #[test]
    fn a_core_that_lacks_a_method_has_to_be_updated() {
        assert_eq!(check(&hello(GENERATION, METHODS), false), Ok(()));
        for old in [
            hello(GENERATION, &METHODS[1..]),
            hello(0, METHODS),
            json!({}),
        ] {
            let error = check(&old, false).unwrap_err();
            assert_eq!(error.kind, "needs_update");
            assert!(error.message.ends_with(" update`"), "{error}");
        }
        assert!(check(&hello(GENERATION, &[]), false)
            .unwrap_err()
            .message
            .starts_with("apollo-core 0.0.9 is too old for this apollo; run `"));
    }

    #[test]
    fn a_core_that_says_nothing_about_agents_is_too_old_here_and_works_on_another_machine() {
        let mut hello = hello(GENERATION, METHODS);
        for off_or_on in [false, true] {
            hello["agents"] = json!(off_or_on);
            assert_eq!(check(&hello, false), Ok(()));
        }
        hello.as_object_mut().unwrap().remove("agents");
        assert_eq!(check(&hello, false).unwrap_err().kind, "needs_update");
        assert_eq!(check(&hello, true), Ok(()));
        assert!(check(&json!({}), true).is_err());
    }

    #[test]
    fn a_core_of_another_generation_wants_a_newer_apollo() {
        let error = check(&hello(GENERATION + 1, METHODS), false).unwrap_err();
        assert_eq!(error.kind, "too_new");
        assert!(error.message.ends_with(crate::brand::INSTALL_COMMAND));
        assert!(error.message.contains("apollo-core 0.0.9 is too new"));
    }

    #[test]
    fn a_failed_command_of_core_becomes_one_sentence() {
        let said = br#"{"error":{"hint":"try again","kind":"refused","message":"no"}}"#;
        let error = CoreError::from_stderr(said);
        assert_eq!(
            (error.kind.as_str(), error.message.as_str()),
            ("refused", "no; try again")
        );
        let error = CoreError::from_stderr(b"boom\n");
        assert_eq!(error.kind, "unreachable");
        assert_eq!(error.message, "apollo-core failed: boom");
    }

    #[test]
    fn an_error_of_core_is_found_inside_an_io_error() {
        let missing = CoreError::new("missing", "not here");
        let error = std::io::Error::from(missing.clone());
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(CoreError::inside(&error), Some(&missing));
        assert_eq!(CoreError::inside(&std::io::Error::other("x")), None);
    }

    /// A core that greets and then takes everything in. Its output stays open.
    #[cfg(unix)]
    fn greeting_core() -> Arc<Core> {
        core_that_writes("/dev/null")
    }

    /// The same. All that it gets is in this file.
    #[cfg(unix)]
    fn core_that_writes(file: &str) -> Arc<Core> {
        Core::connect(command_that_writes(file)).unwrap()
    }

    #[cfg(unix)]
    fn command_that_writes(file: &str) -> Command {
        let hello = json!({"jsonrpc": "2.0", "id": 0, "result": hello(GENERATION, METHODS)});
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "read hello; printf '%s\\n' \"$HELLO\"; cat >\"$FILE\"",
            ])
            .env("HELLO", hello.to_string())
            .env("FILE", file);
        command
    }

    /// Core can have done it, so what is kept from before is not the truth any more.
    #[cfg(unix)]
    #[test]
    fn a_document_is_asked_again_after_a_write_without_an_answer() {
        let core = Core::connect_far(command_that_writes("/dev/null")).unwrap();
        let kept = &core.kept;
        let answer = json!({"value": "old", "version": 3});
        let docs = json!({"docs": [{"name": "tui.a", "version": 3}]});
        lock(kept).came(About::Follow(vec!["tui.a".into()]), &Ok(docs));
        lock(kept).came(About::Get("tui.a".into()), &Ok(answer.clone()));
        let known = || core.known("doc.get", &json!({"name": "tui.a"}));
        assert_eq!(known().unwrap().unwrap(), answer);
        let soon = Duration::from_millis(20);
        let write = json!({"name": "tui.a", "value": "new", "version": 3});
        assert!(core.call_for("doc.set", write, soon).is_err());
        assert!(known().is_none());
    }

    #[cfg(unix)]
    fn stream_on(core: &Arc<Core>, channel: u32) -> Stream {
        let open = Open {
            items: mpsc::channel().0,
            method: "terminal.attach".into(),
            params: Arc::default(),
            channel: Arc::new(AtomicU32::new(channel)),
            typing: Arc::default(),
            turn: 1,
            record: Arc::default(),
            again: false,
        };
        let stream = core.stream_of(&open);
        lock(&core.shared).streams.insert(channel, open);
        stream
    }

    #[cfg(unix)]
    #[test]
    fn a_cancelled_call_ends_here_and_core_hears_it() {
        let name = format!("apollo-cancel-{}", std::process::id());
        let file = std::env::temp_dir().join(name);
        let core = core_that_writes(file.to_str().unwrap());
        let ask = || core.ask("machine.exec", json!({"argv": ["sleep"]})).unwrap();
        let (ended, other) = (ask(), ask());
        core.cancel(ended.id());
        // That one is over.
        core.cancel(ended.id());
        assert_eq!(core.hear(&ended).unwrap_err().kind, "cancelled");
        assert!(core.heard(&other).is_none());
        let told = || String::from_utf8_lossy(&std::fs::read(&file).unwrap_or_default()).into_owned();
        let cancel = |id: u64| format!("\"$/cancelRequest\",\"params\":{{\"id\":{id}}}");
        let end = Instant::now() + Duration::from_secs(10);
        while !told().contains(&cancel(ended.id())) {
            assert!(Instant::now() < end, "{}", told());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(told().matches("cancelRequest").count(), 1);
        std::fs::remove_file(file).unwrap();
    }

    /// The line to another machine is cut and back while a picture comes.
    #[cfg(unix)]
    #[test]
    fn a_picture_goes_on_after_a_cut_but_not_after_other_output() {
        struct Pictures(mpsc::Sender<Vec<u8>>);
        impl Viewer for Pictures {
            fn data(&mut self, _bytes: &[u8]) -> Vec<bytes::Bytes> {
                Vec::new()
            }
            fn snapshot(&mut self, snapshot: &[u8], _record: &dyn Fn() -> Option<Value>) {
                self.0.send(snapshot.to_vec()).unwrap();
            }
        }
        let core = greeting_core();
        let stream = stream_on(&core, 5);
        let whole = [&4_u32.to_le_bytes()[..], b"seen"].concat();
        for (between, seen) in [
            (Item::Reattached(vec![0; 12], Some(0), 1), true),
            (Item::Data(b"new".to_vec()), false),
        ] {
            let (items, received) = mpsc::channel();
            let (first, rest) = whole.split_at(6);
            for item in [
                Item::Snapshot(first.to_vec()),
                between,
                Item::Snapshot(rest.to_vec()),
                Item::Close(Value::Null),
            ] {
                items.send(item).unwrap();
            }
            let (tell, pictures) = mpsc::channel();
            view(received, Box::new(Pictures(tell)), &stream);
            assert_eq!(pictures.try_iter().collect::<Vec<_>>().contains(&b"seen".to_vec()), seen);
        }
    }

    /// The connection breaks again and again. The viewer keeps its one queue, and what it asks
    /// about the terminal comes from the connection of now.
    #[cfg(unix)]
    #[test]
    fn a_stream_that_is_opened_again_keeps_its_queue_and_gets_the_new_record() {
        let core = greeting_core();
        let stream = stream_on(&core, 5);
        *lock(&stream.params) = json!({"terminal": "t1"});
        let (items, received) = mpsc::channel();
        lock(&core.shared).streams.get_mut(&5).unwrap().items = items;
        for round in 1..=3 {
            let open = core.lose().remove(0);
            lock(&core.shared).lost = false;
            let id = core.next_id.load(Ordering::Relaxed);
            std::thread::scope(|scope| {
                scope.spawn(|| core.reopen(&open));
                // The second call asks for the record.
                while core.next_id.load(Ordering::Relaxed) < id + 2 {
                    std::thread::yield_now();
                }
                while lock(&core.shared).waiting.len() < 2 {
                    std::thread::yield_now();
                }
                core.answer(json!({"id": id, "result": {"channel": 5, "input_received": 0}}));
                core.receive(5, DATA, vec![round]);
                core.answer(json!({"id": id + 1, "result": {"title": round}}));
            });
            // Without a thread that passes them on, both are here now.
            let first = received.try_recv();
            assert!(matches!(first, Ok(Item::Reopened(_))), "round {round}");
            let second = received.try_recv();
            assert!(matches!(second, Ok(Item::Data(data)) if data == [round]));
            assert_eq!(stream.record().hear().unwrap()["title"], round);
        }
    }

    /// A person changes the window or its colors while the line is away.
    #[cfg(unix)]
    #[test]
    fn what_changed_while_a_stream_was_opened_again_is_told() {
        let name = format!("apollo-reopen-{}", std::process::id());
        let file = std::env::temp_dir().join(name);
        let core = core_that_writes(file.to_str().unwrap());
        let stream = stream_on(&core, 5);
        *lock(&stream.params) =
            json!({"terminal": "t1", "cols": 80, "rows": 24, "display": {"bg": "#000000"}});
        let open = core.lose().remove(0);
        lock(&core.shared).lost = false;
        let id = core.next_id.load(Ordering::Relaxed);
        std::thread::scope(|scope| {
            scope.spawn(|| core.reopen(&open));
            while core.next_id.load(Ordering::Relaxed) < id + 2 || lock(&core.shared).waiting.len() < 2 {
                std::thread::yield_now();
            }
            stream.resize(100, 30);
            stream.facts(&json!({"bg": "#ffffff"}));
            core.answer(json!({"id": id, "result": {"channel": 5, "input_received": 0}}));
        });
        // Another viewer may lead by now, so this one doesn't claim the terminal.
        let told = json!({"bg": "#ffffff", "size": {"cols": 100, "rows": 30}});
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let got = std::fs::read(&file).unwrap_or_default();
            let mut frames = Vec::new();
            let mut rest = &got[..];
            while let Some((head, more)) = rest.split_first_chunk::<9>() {
                let length = u32::from_le_bytes(head[5..].try_into().unwrap()) as usize;
                let Some((payload, next)) = more.split_at_checked(length) else { break };
                frames.push((head[..4] == 5_u32.to_le_bytes(), head[4], payload));
                rest = next;
            }
            assert!(!frames.iter().any(|(_, kind, _)| *kind == RESIZE));
            let facts = frames.iter().find(|(ours, kind, _)| *ours && *kind == FACTS);
            if let Some((_, _, payload)) = facts {
                assert_eq!(serde_json::from_slice::<Value>(payload).unwrap(), told);
                break;
            }
            assert!(Instant::now() < end, "nothing was told");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::remove_file(file).unwrap();
    }

    /// The viewer fell behind and gets a new picture. What core said about the terminal when the
    /// stream began is old then.
    #[cfg(unix)]
    #[test]
    fn each_snapshot_comes_with_the_record_of_its_time() {
        struct Titles(mpsc::Sender<Value>);
        impl Viewer for Titles {
            fn data(&mut self, _bytes: &[u8]) -> Vec<bytes::Bytes> {
                Vec::new()
            }
            fn snapshot(&mut self, _snapshot: &[u8], record: &dyn Fn() -> Option<Value>) {
                self.0.send(record().unwrap()["title"].take()).unwrap();
            }
        }
        let core = greeting_core();
        let stream = stream_on(&core, 5);
        *lock(&stream.params) = json!({"terminal": "t1"});
        let (items, received) = mpsc::channel();
        let (tell, titles) = mpsc::channel();
        let first = core.next_id.load(Ordering::Relaxed);
        stream.ask_record();
        std::thread::scope(|scope| {
            // So that the view ends when this fails.
            let items = items;
            scope.spawn(|| view(received, Box::new(Titles(tell)), &stream));
            for at in 0..2 {
                while !lock(&core.shared).waiting.contains_key(&(first + at)) {
                    items.send(Item::Snapshot(0_u32.to_le_bytes().to_vec())).unwrap();
                    std::thread::sleep(Duration::from_millis(5));
                    assert!(at == 0 || titles.try_recv().is_err(), "the old record");
                }
                core.answer(json!({"id": first + at, "result": {"title": at}}));
                if at == 0 {
                    items.send(Item::Snapshot(0_u32.to_le_bytes().to_vec())).unwrap();
                }
                assert_eq!(titles.recv().unwrap(), at);
            }
            items.send(Item::Close(Value::Null)).unwrap();
        });
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_typed_on_a_channel_that_can_be_another_terminals() {
        let core = greeting_core();
        let (ended, lost, closed) = (
            stream_on(&core, 5),
            stream_on(&core, 6),
            stream_on(&core, 7),
        );
        for stream in [&ended, &lost, &closed] {
            assert_eq!(stream.input(b"x"), Ok(()));
        }
        // Core says that one is over, and this process closes another one.
        core.receive(5, CLOSE, br#"{"reason":"exited"}"#.to_vec());
        closed.close();
        assert_eq!(ended.input(b"rm x").unwrap_err().kind, "lost");
        assert_eq!(closed.input(b"rm x").unwrap_err().kind, "lost");
        assert_eq!(lost.input(b"x"), Ok(()));
        // The connection breaks. The next one gives the numbers anew.
        let again = core.lose();
        assert!(!lost.types(b"rm x"), "it waits");
        let open: Vec<_> = again
            .iter()
            .filter(|stream| stream.channel.load(Ordering::Acquire) == NOWHERE)
            .collect();
        assert_eq!(open.len(), 1, "only this one is opened again");
    }
}
