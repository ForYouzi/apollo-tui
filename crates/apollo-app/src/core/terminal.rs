//! A terminal of core as a pane uses it: started or found, attached, and ended.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use portable_pty::CommandBuilder;
use serde_json::{json, Value};

use super::typed::Typing;
use super::{Core, CoreError, Stream, Viewer};
use crate::shared::sync::{Clock as _, SystemClock};
use crate::terminal_theme::{HostAppearance, RgbColor, TerminalTheme};

/// Lines of history in a paint of escape sequences. A snapshot has all of it.
const HISTORY_LINES: usize = 10_000;
const BYTES_PER_MB: f64 = 1024.0 * 1024.0;
/// Core refuses to keep more history than this.
const MOST_HISTORY_MB: f64 = 1024.0;
/// The most that core types at once.
const WRITE_PIECE: usize = 1024 * 1024;
/// The most that core takes of a file at once.
const PUT_PIECE: usize = 1024 * 1024;

/// How a viewer shows a terminal.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Attach {
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    /// In pixels; 0 when unknown.
    pub(crate) cell: (u32, u32),
    pub(crate) theme: TerminalTheme,
    pub(crate) appearance: Option<HostAppearance>,
}

impl Attach {
    /// `Display` of core's schema.
    fn display(&self) -> Value {
        let mut display = theme_facts(&self.theme);
        if let Some(appearance) = self.appearance {
            display["appearance"] = json!(appearance_fact(appearance));
        }
        display["graphics"] = json!(crate::kitty_graphics::is_enabled());
        if self.cell.0 > 0 && self.cell.1 > 0 {
            display["cell"] = json!([self.cell.0, self.cell.1]);
        }
        display
    }
}

fn appearance_fact(appearance: HostAppearance) -> &'static str {
    match appearance {
        HostAppearance::Dark => "dark",
        HostAppearance::Light => "light",
    }
}

fn theme_facts(theme: &TerminalTheme) -> Value {
    let hex = |color: RgbColor| format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b);
    let palette: BTreeMap<String, String> = theme
        .palette
        .iter()
        .enumerate()
        .filter_map(|(index, color)| Some((index.to_string(), hex((*color)?))))
        .collect();
    let mut facts = json!({"palette": palette});
    if let Some(color) = theme.foreground {
        facts["fg"] = json!(hex(color));
        facts["cursor"] = json!(hex(color));
    }
    if let Some(color) = theme.background {
        facts["bg"] = json!(hex(color));
    }
    facts
}

/// What a pane runs, and the variables it must not take over from core.
pub(crate) struct Launch<'a> {
    pub(crate) command: &'a CommandBuilder,
    /// In place of its words, for the shell of the machine.
    pub(crate) line: Option<&'a str>,
    pub(crate) unset: &'a [&'a str],
    pub(crate) scrollback_bytes: usize,
    pub(crate) labels: BTreeMap<String, String>,
    /// Not in the layout and gone with its end, as a popup.
    pub(crate) temporary: bool,
}

/// What a person set in the shell that this window started from, for the programs that only this
/// window has. Core starts programs with a clean login environment.
const OWN_VARIABLES: [&str; 3] = ["PATH", "EDITOR", "VISUAL"];

/// How long a window looks for a program whose start core did not confirm.
const START_SEEN: Duration = Duration::from_secs(3);
/// How long it is looked for after that, to end it.
const LATE_START: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_secs(1);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The same as `run`, for a program that only this window has. `label` is only for this start. If
/// the answer is lost, it finds the program: nobody else would see it or end it.
pub(crate) fn run_own(
    core: &Arc<Core>,
    launch: &Launch<'_>,
    view: &Attach,
    label: (&str, &str),
) -> Result<Value, CoreError> {
    run(core, launch, view).or_else(|error| {
        if !error.may_have_started() {
            return Err(error);
        }
        find_own(core, label, START_SEEN).ok_or_else(|| {
            end_own(core, label);
            error
        })
    })
}

/// The terminal with this label, once core shows it.
fn find_own(core: &Core, (name, value): (&str, &str), patience: Duration) -> Option<Value> {
    let end = Instant::now() + patience;
    loop {
        let labels = json!({"labels": {name: value}});
        let mut found = core
            .call_for("terminal.list", labels, LOOK)
            .unwrap_or_default();
        if let Some(terminal) = found["terminals"].get_mut(0) {
            return Some(terminal.take());
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// Ends a program that this window has but could not show, also when core shows it late.
pub(crate) fn end_own(core: &Arc<Core>, (name, value): (&str, &str)) {
    let (core, name, value) = (core.clone(), name.to_owned(), value.to_owned());
    let ending = crate::thread_spawn::spawn_named("apollo-core-end-own", move || {
        let mut patience = LATE_START;
        while let Some(terminal) = find_own(&core, (&name, &value), patience) {
            let _ = core.call("terminal.kill", json!({"terminal": terminal["address"]}));
            // Once more, as the connection can be lost again.
            patience = START_SEEN;
        }
    });
    if let Err(error) = ending {
        tracing::error!(
            "cannot start a thread to end a program that nobody sees: {}",
            crate::logging::known(&error)
        );
    }
}

static PANE_SHELL: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn pane_shell() -> MutexGuard<'static, Vec<String>> {
    PANE_SHELL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What core starts in every terminal from here on that loses its program, by the config.
pub(crate) fn set_pane_shell(argv: Vec<String>) {
    *pane_shell() = argv;
}

thread_local! {
    /// The folder of the next program, if its home folder does as well.
    static HOME_WILL_DO: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// A folder in place of which a program started at home, until somebody told that.
static LEFT_FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);

pub(crate) fn home_will_do(folder: &Path) {
    HOME_WILL_DO.replace(Some(folder.to_owned()));
}

pub(crate) fn take_left_folder() -> Option<PathBuf> {
    lock(&LEFT_FOLDER).take()
}

/// Starts a program in a new terminal and gives its record.
pub(crate) fn run(
    core: &Arc<Core>,
    launch: &Launch<'_>,
    view: &Attach,
) -> Result<Value, CoreError> {
    let text = |value: &std::ffi::OsStr| value.to_string_lossy().into_owned();
    let argv: Vec<_> = launch
        .command
        .get_argv()
        .iter()
        .map(|arg| text(arg))
        .collect();
    let elsewhere = super::machines::elsewhere().is_some();
    let own: Vec<_> = OWN_VARIABLES
        .into_iter()
        .filter(|_| launch.temporary && !elsewhere)
        .filter_map(|name| Some((name, std::env::var(name).ok()?)))
        .collect();
    let plugin = launch.command.get_env("APOLLO_PLUGIN_ID").is_some();
    let env: BTreeMap<_, _> = own
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .chain(launch.command.iter_extra_env_as_str())
        // No program of Apollo is on another machine, so nothing there may look for one. Plugins
        // get what is about them.
        .filter(|(name, _)| !elsewhere || plugin || !name.starts_with("APOLLO_"))
        .collect();
    let unset: Vec<_> = launch
        .unset
        .iter()
        .filter(|name| !env.contains_key(**name))
        .collect();
    let mut params = json!({
        "argv": argv,
        "literal": true,
        "env": env,
        "unset_env": unset,
        "size": {"cols": view.cols, "rows": view.rows},
        "display": view.display(),
        "history_mb": (launch.scrollback_bytes as f64 / BYTES_PER_MB).min(MOST_HISTORY_MB),
        "labels": launch.labels,
        "no_parent": true,
        "no_notify": true,
    });
    if let Some(line) = launch.line {
        params["line"] = json!(line);
        for words in ["argv", "literal"] {
            params.as_object_mut().map(|params| params.remove(words));
        }
    }
    if let Some(cwd) = launch.command.get_cwd() {
        params["cwd"] = json!(text(cwd));
    }
    if launch.temporary {
        params["rm"] = json!(true);
    } else {
        params["keep"] = json!(true);
    }
    let folder = HOME_WILL_DO.take();
    let folder = folder.filter(|folder| launch.command.get_cwd().is_some_and(|cwd| cwd == folder.as_os_str()));
    let mut started = core.call("terminal.run", params.clone());
    if let (Some(folder), Err(error)) = (folder, &started) {
        if error.data["cause"] == "no_folder" {
            params["cwd"] = json!(crate::place::place().start_folder());
            started = core.call("terminal.run", params);
            *lock(&LEFT_FOLDER) = started.is_ok().then_some(folder);
        }
    }
    let started = started.inspect_err(|error| {
        // A kept terminal stays although its program never ran.
        if let (Some(id), true) = (
            error.data["terminal"].as_str(),
            error.data["started"].is_null(),
        ) {
            kill(core, id, |_| {});
        }
    })?;
    let shell = pane_shell().clone();
    if !launch.temporary && !shell.is_empty() {
        // What the program says itself comes later, and counts then.
        core.post(
            "terminal.resume",
            json!({"terminal": started["address"], "argv": shell, "how": "direct"}),
        );
    }
    Ok(started)
}

/// Puts a file beside a terminal, where it stays as long as the terminal, and gives its path.
pub(crate) fn put(
    core: &Core,
    terminal: &str,
    name: &str,
    bytes: &[u8],
) -> Result<String, CoreError> {
    let transfer = format!("{:016x}", SystemClock.random());
    core.call(
        "terminal.put_begin",
        json!({"terminal": terminal, "name": name, "bytes": bytes.len(), "transfer": transfer}),
    )?;
    for (index, piece) in bytes.chunks(PUT_PIECE).enumerate() {
        let data = base64::engine::general_purpose::STANDARD.encode(piece);
        let sent = core.call(
            "terminal.put_chunk",
            json!({"transfer": transfer, "offset": index * PUT_PIECE, "data": data}),
        );
        if let Err(error) = sent {
            core.post("terminal.put_abort", json!({"transfer": transfer}));
            return Err(error);
        }
    }
    let answer = core.call("terminal.put_finish", json!({"transfer": transfer}))?;
    answer["path"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| CoreError::new("unavailable", "apollo-core gave no path for a file"))
}

/// What a viewer may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// Types, and has a say in the size.
    Use,
    /// Looks only. It changes neither the size nor the colors.
    Observe,
}

/// A viewer that can be cut off, and that tells when it got the first picture.
struct Watcher {
    viewer: Box<dyn Viewer>,
    grid: Arc<Mutex<Grid>>,
    picture: Arc<Picture>,
    /// The first picture comes whole, as a snapshot.
    whole: bool,
}

#[derive(Default)]
struct Picture {
    state: Mutex<PictureState>,
    changed: Condvar,
    /// The stream ended.
    over: AtomicBool,
}

#[derive(Default)]
struct PictureState {
    /// What core sends doesn't count any more.
    cut_off: bool,
    complete: bool,
    /// When a part of a picture came that has no known end.
    last_part: Option<Instant>,
}

/// A picture without an end is there when nothing more came for this long.
const QUIET: Duration = Duration::from_millis(50);

impl Picture {
    fn lock(&self) -> MutexGuard<'_, PictureState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait(&self, patience: Duration) -> bool {
        let end = Instant::now() + patience;
        let mut state = self.lock();
        loop {
            let now = Instant::now();
            let quiet_at = state.last_part.map(|last| last + QUIET);
            if state.complete || quiet_at.is_some_and(|at| now >= at) {
                return true;
            }
            if now >= end || state.cut_off {
                return false;
            }
            let until = quiet_at.map_or(end, |at| at.min(end));
            state = self
                .changed
                .wait_timeout(state, until.saturating_duration_since(now))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Viewer for Watcher {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        // The lock is held meanwhile: whoever cuts this off knows that nothing comes after it.
        let mut state = self.picture.lock();
        if state.cut_off {
            return Vec::new();
        }
        let answers = self.viewer.data(bytes);
        if !state.complete {
            // Core always sends the modes and the reports of agents right after a snapshot, and
            // they belong to the picture.
            if self.whole {
                state.complete = state.last_part.is_some();
            } else {
                state.last_part = Some(Instant::now());
            }
            self.picture.changed.notify_all();
        }
        answers
    }

    fn size(&mut self, cols: u16, rows: u16, leads: bool) {
        if !self.picture.lock().cut_off {
            *lock(&self.grid) = Grid {
                cols,
                rows,
                leads,
                of_others: false,
            };
            self.viewer.size(cols, rows, leads);
        }
    }

    fn snapshot(&mut self, snapshot: &[u8], record: &dyn Fn() -> Option<Value>) {
        let mut state = self.picture.lock();
        if !state.cut_off {
            self.viewer.snapshot(snapshot, record);
            state.last_part = Some(Instant::now());
            self.picture.changed.notify_all();
        }
    }

    fn reopened(&mut self, answer: &Value) {
        if !self.picture.lock().cut_off {
            // Another core can answer now, whose snapshots this one can't read.
            self.whole = answer["paint"] == "snapshot";
            self.viewer.reopened(answer);
        }
    }

    fn closed(&mut self, reason: Value) {
        let cut_off = std::mem::replace(&mut self.picture.lock().cut_off, true);
        self.picture.over.store(true, Ordering::Release);
        self.picture.changed.notify_all();
        if !cut_off {
            self.viewer.closed(reason);
        }
    }
}

/// The size of the terminal, and whether it is the one that this viewer asked for.
#[derive(Debug, Clone, Copy)]
struct Grid {
    cols: u16,
    rows: u16,
    leads: bool,
    /// Another client gave it this size while this one didn't follow it.
    of_others: bool,
}

struct Attached {
    stream: Stream,
    picture: Arc<Picture>,
}

impl Attached {
    fn goes_on(&self) -> bool {
        !self.picture.over.load(Ordering::Acquire)
    }
}

type MakeViewer = Box<dyn Fn() -> Box<dyn Viewer> + Send + Sync>;

/// A terminal of core. While it is attached, a viewer gets its first picture and all that follows.
/// Dropping it only looks away; the program runs on.
pub(crate) struct CoreTerminal {
    core: Arc<Core>,
    id: String,
    /// Belongs to this window only, as a popup.
    temporary: bool,
    part: Mutex<Part>,
    viewer: MakeViewer,
    /// What this viewer wants.
    view: Mutex<Attach>,
    /// What the terminal has.
    grid: Arc<Mutex<Grid>>,
    attached: Mutex<Option<Attached>>,
    typing: Arc<Typing>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl CoreTerminal {
    pub(crate) fn new(
        core: &Arc<Core>,
        id: &str,
        view: Attach,
        part: Part,
        temporary: bool,
        viewer: MakeViewer,
    ) -> Self {
        Self {
            core: core.clone(),
            id: id.to_owned(),
            temporary,
            part: Mutex::new(part),
            viewer,
            view: Mutex::new(view),
            grid: Arc::new(Mutex::new(Grid {
                cols: view.cols,
                rows: view.rows,
                leads: false,
                of_others: false,
            })),
            attached: Mutex::default(),
            typing: Arc::default(),
        }
    }

    fn part(&self) -> Part {
        *lock(&self.part)
    }

    /// Takes another part. Whoever follows the terminal begins again.
    pub(crate) fn take_part(&self, part: Part) {
        if std::mem::replace(&mut *lock(&self.part), part) != part {
            self.detach();
        }
    }

    /// Follows the terminal from now on. False when it did already. A `passive` viewer leaves the
    /// size to others until it is used.
    pub(crate) fn attach(&self, passive: bool) -> Result<bool, CoreError> {
        self.open(passive, true)
    }

    /// The same without waiting for core: when that fails, the viewer hears that it is closed.
    pub(crate) fn attach_later(&self, passive: bool) -> Result<bool, CoreError> {
        self.open(passive, false)
    }

    fn open(&self, passive: bool, waits: bool) -> Result<bool, CoreError> {
        let mut attached = lock(&self.attached);
        if attached.as_ref().is_some_and(Attached::goes_on) {
            return Ok(false);
        }
        let view = *lock(&self.view);
        let mut params = json!({
            "terminal": self.id,
            "cols": view.cols,
            "rows": view.rows,
            // Without a snapshot, as from a core of another version.
            "history": HISTORY_LINES,
            "paint": "snapshot",
            "codec": crate::ghostty::snapshot_codec(),
            "size_control": true,
        });
        match self.part() {
            Part::Use => {
                params["input_id"] = json!(self.typing.id());
                params["display"] = view.display();
                params["resumed"] = json!(passive);
                lock(&self.grid).leads = !passive;
            }
            Part::Observe => params["observe"] = json!(true),
        }
        let picture = Arc::<Picture>::default();
        let (viewer, watched, grid) = ((self.viewer)(), picture.clone(), self.grid.clone());
        let typing = self.typing.clone();
        let show = move |answer: &Value, _: &Stream| -> Box<dyn Viewer> {
            Box::new(Watcher {
                viewer,
                grid,
                picture: watched,
                whole: answer["paint"] == "snapshot",
            })
        };
        const METHOD: &str = "terminal.attach";
        let stream = if waits {
            self.core.open_to_type(METHOD, params, typing, show)?.1
        } else {
            self.core.open_later(METHOD, params, typing, show)?
        };
        *attached = Some(Attached { stream, picture });
        Ok(true)
    }

    /// Stops following it. Nothing comes to the viewer after this.
    pub(crate) fn detach(&self) {
        if let Some(attached) = lock(&self.attached).take() {
            attached.picture.lock().cut_off = true;
            attached.stream.close();
            lock(&self.grid).leads = false;
        }
    }

    pub(crate) fn is_attached(&self) -> bool {
        lock(&self.attached).as_ref().is_some_and(Attached::goes_on)
    }

    /// Whether the terminal has the size that this viewer asks for.
    pub(crate) fn leads(&self) -> bool {
        lock(&self.grid).leads
    }

    /// Core told the size of a terminal that isn't followed.
    pub(crate) fn has_size(&self, cols: u16, rows: u16) {
        let mut grid = lock(&self.grid);
        grid.of_others |= (grid.cols, grid.rows) != (cols, rows);
        (grid.cols, grid.rows) = (cols, rows);
    }

    /// Whether the size is that of another client, which may show the terminal now.
    pub(crate) fn leave_size_to_others(&self, leave: bool) {
        lock(&self.grid).of_others = leave;
    }

    /// Whether the terminal has another size than this viewer would give it, and nobody else gave
    /// it that size.
    pub(crate) fn wants_size(&self) -> bool {
        let (view, grid) = (*lock(&self.view), *lock(&self.grid));
        !grid.of_others && (view.cols, view.rows) != (grid.cols, grid.rows)
    }

    /// Gives the terminal the size of this viewer, which a person uses now.
    pub(crate) fn lead(&self) {
        if self.leads() || self.part() != Part::Use {
            return;
        }
        if let Some(stream) = self.stream() {
            let view = *lock(&self.view);
            stream.resize(view.cols, view.rows);
        }
    }

    /// Waits until the viewer got the first picture. False when it doesn't come.
    pub(crate) fn wait_for_picture(&self, patience: Duration) -> bool {
        let picture = lock(&self.attached)
            .as_ref()
            .map(|attached| attached.picture.clone());
        picture.is_some_and(|picture| picture.wait(patience))
    }

    fn stream(&self) -> Option<Stream> {
        lock(&self.attached)
            .as_ref()
            .map(|attached| attached.stream.clone())
    }

    pub(crate) fn is_temporary(&self) -> bool {
        self.temporary
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// Types these bytes. One who only looks waits until core passed them on.
    pub(crate) fn input(&self, bytes: &[u8]) -> Result<(), CoreError> {
        if let Some(stream) = self.stream().filter(|_| self.part() == Part::Use) {
            return stream.input(bytes);
        }
        for piece in bytes.chunks(WRITE_PIECE) {
            let data = base64::engine::general_purpose::STANDARD.encode(piece);
            self.core
                .call("terminal.write", json!({"terminal": self.id, "data": data}))?;
        }
        Ok(())
    }

    /// Passes on what the window tells the program, not a person: it is no use of the terminal, so
    /// the size stays with whoever has it.
    pub(crate) fn report(&self, bytes: &[u8]) {
        if let Some(stream) = self.stream().filter(|_| self.part() == Part::Use) {
            stream.answer(bytes);
        }
    }

    /// Whether the person is at this viewer, also when it is attached later.
    pub(crate) fn focus(&self, gained: bool) {
        if self.part() != Part::Use {
            return;
        }
        self.typing.set_focus(gained);
        if let Some(stream) = self.stream() {
            stream.focus(gained);
        }
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16, cell: (u32, u32)) {
        {
            let mut view = lock(&self.view);
            (view.cols, view.rows, view.cell) = (cols, rows, cell);
        }
        let Some(stream) = self.stream().filter(|_| self.part() == Part::Use) else {
            return;
        };
        let leads = self.leads();
        let mut facts = json!({});
        if cell.0 > 0 && cell.1 > 0 {
            facts["cell"] = json!([cell.0, cell.1]);
        }
        if !leads {
            // Counts when this viewer is used.
            facts["size"] = json!({"cols": cols, "rows": rows});
        }
        if facts != json!({}) {
            stream.facts(&facts);
        }
        if leads {
            stream.resize(cols, rows);
        }
    }

    pub(crate) fn theme(&self, theme: &TerminalTheme) {
        lock(&self.view).theme = *theme;
        self.tell(&theme_facts(theme));
    }

    pub(crate) fn appearance(&self, appearance: HostAppearance) {
        lock(&self.view).appearance = Some(appearance);
        self.tell(&json!({"appearance": appearance_fact(appearance)}));
    }

    fn tell(&self, facts: &Value) {
        if let Some(stream) = self.stream().filter(|_| self.part() == Part::Use) {
            stream.facts(facts);
        }
    }

    /// Drops the history and the screen, but not the line with the cursor. False when the program
    /// draws its own screen, which stays.
    pub(crate) fn clear(&self) -> Result<bool, CoreError> {
        let answer = self
            .core
            .call("terminal.clear", json!({"terminal": self.id}))?;
        Ok(answer["cleared"] == true)
    }

    /// Types text, a pause and Enter as one input, with nothing in between. The answer comes when
    /// all of it went in.
    pub(crate) fn submit(
        &self,
        text: bytes::Bytes,
        enter: bytes::Bytes,
        pause: Duration,
    ) -> std::sync::mpsc::Receiver<std::io::Result<()>> {
        type_steps(&self.core, &self.id, &text, &enter, pause, json!({}))
    }

    /// Ends the program and forgets the terminal.
    pub(crate) fn kill(&self) {
        kill(&self.core, &self.id, |_| {});
    }
}

/// Types text, a pause and Enter as one input. `conditions` are those of `terminal.write`. The
/// answer comes when all of it went in.
pub(crate) fn type_steps(
    core: &Arc<Core>,
    id: &str,
    text: &[u8],
    enter: &[u8],
    pause: std::time::Duration,
    conditions: Value,
) -> std::sync::mpsc::Receiver<std::io::Result<()>> {
    let data = |bytes: &[u8]| {
        json!({"data": base64::engine::general_purpose::STANDARD.encode(bytes)})
    };
    let mut steps = Vec::new();
    if !text.is_empty() {
        steps.push(data(text));
    }
    if !pause.is_zero() {
        steps.push(json!({"pause_ms": pause.as_millis() as u64}));
    }
    if !enter.is_empty() {
        steps.push(data(enter));
    }
    let mut params = conditions;
    params["terminal"] = json!(id);
    params["steps"] = json!(steps);
    let core = core.clone();
    let (done, answer) = std::sync::mpsc::channel();
    let failed = done.clone();
    let typing = crate::thread_spawn::spawn_named("apollo-core-type", move || {
        let written = core.call("terminal.write", params);
        let _ = done.send(written.map(drop).map_err(Into::into));
    });
    if let Err(error) = typing {
        let _ = failed.send(Err(error));
    }
    answer
}

/// Ends the program of a terminal and forgets the terminal. `ended` hears whether it is gone.
pub(crate) fn kill(core: &Arc<Core>, id: &str, ended: impl FnOnce(bool) + Send + 'static) {
    let (core, id) = (core.clone(), id.to_owned());
    // Sent before the lease of the layout is given back, so the terminal can't move in between.
    let asked = core.ask("terminal.kill", json!({"terminal": id}));
    // Core asks the program first; nobody has to wait for that.
    let ending = crate::thread_spawn::spawn_named("apollo-core-kill", move || {
        let terminal = json!({"terminal": id});
        let gone = match asked.and_then(|asked| core.hear(&asked)) {
            // Core gives up on a program that doesn't end, and says so in the record.
            Ok(record) if record["state"] == "finished" => {
                let _ = core.call("terminal.rm", terminal);
                true
            }
            Ok(_) => false,
            Err(error) if error.kind == "not_found" => true,
            Err(error) => {
                tracing::error!(
                    "cannot end {}: {}",
                    crate::logging::terminal(&id),
                    crate::logging::known(&error)
                );
                false
            }
        };
        ended(gone);
    });
    if let Err(error) = ending {
        tracing::error!(
            "cannot start a thread for the end of a terminal: {}",
            crate::logging::known(&error)
        );
    }
}

impl Drop for CoreTerminal {
    fn drop(&mut self) {
        self.detach();
    }
}
