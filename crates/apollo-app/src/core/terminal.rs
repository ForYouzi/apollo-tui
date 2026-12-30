//! A terminal of core as a pane uses it: started or found, attached, and ended.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use portable_pty::CommandBuilder;
use serde_json::{json, Value};

use super::{Core, CoreError, Stream, Viewer};
use crate::shared::sync::{Clock as _, SystemClock};
use crate::terminal_theme::{HostAppearance, RgbColor, TerminalTheme};

/// Lines of history in a paint of escape sequences. A snapshot has all of it.
const HISTORY_LINES: usize = 10_000;
const BYTES_PER_MB: f64 = 1024.0 * 1024.0;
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
        display["graphics"] = json!(crate::kitty_graphics::are_shown());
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
    pub(crate) unset: &'a [&'a str],
    pub(crate) scrollback_bytes: usize,
    pub(crate) labels: BTreeMap<&'static str, String>,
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
        tracing::warn!(%error, "could not start the end of a program that nobody sees");
    }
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
    let own: Vec<_> = OWN_VARIABLES
        .into_iter()
        .filter(|_| launch.temporary)
        .filter_map(|name| Some((name, std::env::var(name).ok()?)))
        .collect();
    let env: BTreeMap<_, _> = own
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .chain(launch.command.iter_extra_env_as_str())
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
        "history_mb": launch.scrollback_bytes as f64 / BYTES_PER_MB,
        "labels": launch.labels,
        "no_parent": true,
        "no_notify": true,
    });
    if let Some(cwd) = launch.command.get_cwd() {
        params["cwd"] = json!(text(cwd));
    }
    if launch.temporary {
        params["rm"] = json!(true);
    } else {
        params["keep"] = json!(true);
        params["recovery"] = json!("manual");
    }
    core.call("terminal.run", params).inspect_err(|error| {
        // A kept terminal stays although its program never ran.
        if let (Some(id), true) = (
            error.data["terminal"].as_str(),
            error.data["started"].is_null(),
        ) {
            kill(core, id, |_| {});
        }
    })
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

/// An attached terminal. Dropping it detaches; the program runs on.
pub(crate) struct CoreTerminal {
    core: Arc<Core>,
    id: String,
    /// Belongs to this window only, as a popup.
    temporary: bool,
    stream: Stream,
}

impl CoreTerminal {
    /// Shows a terminal. Its first paint and all that follows go to `viewer`. A `passive` viewer
    /// leaves the size to others until it types.
    pub(crate) fn attach(
        core: &Arc<Core>,
        id: &str,
        view: &Attach,
        passive: bool,
        temporary: bool,
        viewer: Box<dyn Viewer>,
    ) -> Result<Self, CoreError> {
        let mut display = view.display();
        if !crate::engine::has_window() {
            // A command or the helper shows nothing, so it doesn't answer programs about images.
            display["graphics"] = Value::Null;
        }
        let (_, stream) = core.open(
            "terminal.attach",
            json!({
                "terminal": id,
                "cols": view.cols,
                "rows": view.rows,
                "display": display,
                // Without a snapshot, as from a core of another version.
                "history": HISTORY_LINES,
                "paint": "snapshot",
                "codec": crate::ghostty::snapshot_codec(),
                "size_control": true,
                "resumed": passive,
            }),
            |_, _| viewer,
        )?;
        Ok(Self {
            core: core.clone(),
            id: id.to_owned(),
            temporary,
            stream,
        })
    }

    pub(crate) fn is_temporary(&self) -> bool {
        self.temporary
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn input(&self, bytes: &[u8]) -> Result<(), CoreError> {
        self.stream.input(bytes)
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16, cell: (u32, u32)) {
        if cell.0 > 0 && cell.1 > 0 {
            self.stream.facts(&json!({"cell": [cell.0, cell.1]}));
        }
        self.stream.resize(cols, rows);
    }

    pub(crate) fn theme(&self, theme: &TerminalTheme) {
        self.stream.facts(&theme_facts(theme));
    }

    pub(crate) fn appearance(&self, appearance: HostAppearance) {
        self.stream
            .facts(&json!({"appearance": appearance_fact(appearance)}));
    }

    pub(crate) fn graphics(&self, shown: bool) {
        self.stream.facts(&json!({"graphics": shown}));
    }

    /// Types text, a pause and Enter as one input, with nothing in between. The answer comes when
    /// all of it went in.
    pub(crate) fn submit(
        &self,
        text: bytes::Bytes,
        enter: bytes::Bytes,
        pause: std::time::Duration,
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
                tracing::warn!(%error, id, "could not end a terminal");
                false
            }
        };
        ended(gone);
    });
    if let Err(error) = ending {
        tracing::warn!(%error, "could not start the end of a terminal");
    }
}

impl Drop for CoreTerminal {
    fn drop(&mut self) {
        self.stream.close();
    }
}
