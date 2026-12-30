//! The other machines. The core of this computer knows them, dials them and keeps the list, which
//! the Apollo app shows too. A process that works on one talks to the core there.

use crate::start_program::StartProgram as _;
use std::io::IsTerminal as _;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};

use super::find::{command as connect_here, program};
use super::{Core, CoreError, Viewer};
use crate::config::LoadedConfig;
use crate::place::{Facts, Place, POWERSHELL};
use crate::session::DEFAULT_SESSION_NAME;

/// How long core may dial a machine before it answers.
const DIAL: Duration = Duration::from_secs(70);

/// How often a process looks whether its machine still answers, and for how long it waits then. A
/// line can go without an end, such as when a computer sleeps.
const LOOK_EVERY: Duration = Duration::from_secs(5);
const SILENCE: Duration = Duration::from_secs(10);

/// Core gives a copy up after an hour.
const UPDATE: Duration = Duration::from_secs(61 * 60);

/// The longest name that core takes.
pub(crate) const NAME_LENGTH: usize = 32;

/// What `machine.list` says about a machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct Machine {
    /// The id of the core there. A rename keeps it.
    pub(crate) id: String,
    pub(crate) name: String,
    /// How `ssh` reaches it, or with `via` a command in its place.
    pub(crate) target: String,
    #[serde(default)]
    pub(crate) via: bool,
    #[serde(default)]
    pub(crate) session: Option<String>,
    /// Core asks its clients to keep these out of their lists.
    #[serde(default)]
    pub(crate) temporary: bool,
    #[serde(default)]
    pub(crate) paused: bool,
    #[serde(default)]
    pub(crate) state: String,
    #[serde(default)]
    pub(crate) why: Option<String>,
    /// What kind of machine it is.
    #[serde(default)]
    pub(crate) facts: Value,
}

impl Machine {
    pub(crate) fn is_connected(&self) -> bool {
        self.state == "connected"
    }

    /// The machine in an answer of core.
    pub(crate) fn read(answer: &Value) -> std::io::Result<Self> {
        Self::deserialize(answer).map_err(std::io::Error::other)
    }

    /// Why nobody can work there now, for a person.
    pub(crate) fn trouble(&self) -> Option<CoreError> {
        let Self { name, state, .. } = self;
        let what = match state.as_str() {
            "connected" => return None,
            "needs_login" => format!("{name} needs a login"),
            "needs_update" => self.is_too_old(),
            state => format!("{name} is {}", state.replace('_', " ")),
        };
        let why = self.why.as_deref().filter(|why| !why.is_empty());
        let message = why.map_or_else(|| what.clone(), |why| format!("{what}: {why}"));
        Some(CoreError::new(state, message))
    }

    /// Whether it is this session there. No name means the default one.
    pub(crate) fn uses(&self, session: Option<&str>) -> bool {
        let named = |name: Option<&str>| name.unwrap_or(DEFAULT_SESSION_NAME).to_owned();
        named(self.session.as_deref()) == named(session)
    }

    fn is_too_old(&self) -> String {
        format!(
            "apollo-core on {} is too old; update it with: apollo machine update {0}",
            self.name
        )
    }

    /// From now on, files, git and shells of this process are those of this machine.
    pub(super) fn works_here(&self, core: &Arc<Core>) -> Result<(), CoreError> {
        let facts = Facts::deserialize(&core.hello()["facts"])
            .map_err(|_| CoreError::new("needs_update", self.is_too_old()))?;
        crate::place::work_at(Place::There {
            core: core.clone(),
            facts,
        })
        .map_err(|error| CoreError::new("busy", error.to_string()))?;
        let core = core.clone();
        crate::thread_spawn::spawn_named("apollo-line", move || loop {
            let answer = core.call_for("server.status", json!({}), SILENCE);
            if answer.is_err_and(|error| error.kind == "timeout") {
                core.hang_up();
            }
            std::thread::sleep(LOOK_EVERY);
        })
        .map(drop)
        .map_err(|error| CoreError::new("unavailable", error.to_string()))
    }

    /// A connection to the core there, as one of its own clients.
    fn connect(&self) -> Result<Command, CoreError> {
        let mut command = program(None)?;
        command.args(["connect", "--on", &self.id]);
        Ok(command)
    }
}

/// The machines that core lists for a person.
pub(crate) fn list(core: &Core) -> Result<Vec<Machine>, CoreError> {
    let mut machines = all(core)?;
    machines.retain(|machine| !machine.temporary);
    Ok(machines)
}

/// A machine to add.
#[derive(Clone, Copy)]
pub(crate) struct New<'a> {
    pub(crate) target: &'a str,
    pub(crate) name: Option<&'a str>,
    pub(crate) session: Option<&'a str>,
    /// Stays out of the lists.
    pub(crate) temporary: bool,
}

impl New<'_> {
    /// Always named, as the login there can name another one.
    fn session(&self) -> &str {
        self.session.unwrap_or(DEFAULT_SESSION_NAME)
    }
}

type Same = fn(&str, &str) -> bool;

fn known(core: &Core, new: New<'_>, is_same: Same) -> Result<Option<Machine>, CoreError> {
    Ok(all(core)?.into_iter().find(|machine| {
        !machine.via && machine.uses(new.session) && is_same(&machine.target, new.target)
    }))
}

/// The machine at this address. Core adds it if it is new, and asks in this terminal what `ssh`
/// asks. It stays out of the lists then, as nobody saved it.
pub(crate) fn reach(
    core: &Core,
    target: &str,
    session: Option<&str>,
    is_same: Same,
) -> std::io::Result<Machine> {
    let new = New {
        target,
        name: None,
        session,
        temporary: true,
    };
    let machine = match known(core, new, is_same)? {
        Some(machine) => machine,
        None => match add_here(core, new, is_same) {
            Ok(machine) => machine,
            Err(error) => match listed(&error) {
                Some(id) => find(core, id)?,
                None => return Err(error),
            },
        },
    };
    if machine.paused {
        turn(core, &machine.name, true)?;
    }
    match reached(core, &machine.id) {
        Err(error) if error.kind == "needs_login" && crate::remote::machine_in_this_terminal(&["login", &machine.name])? => {
            Ok(reached(core, &machine.id)?)
        }
        reached => Ok(reached?),
    }
}

/// Adds a machine, and asks in this terminal if `ssh` needs a person or core is missing there.
pub(crate) fn add_here(core: &Core, new: New<'_>, is_same: Same) -> std::io::Result<Machine> {
    let params = json!({"target": new.target, "name": new.name, "session": new.session(),
                        "temporary": new.temporary});
    let add = || core.call_for("machine.add", params.clone(), DIAL);
    let explain = |error| explain(core, new.target, error);
    let mut added = add().map_err(explain);
    if added.as_ref().is_err_and(|error| made_room(core, new, error)) {
        added = add().map_err(explain);
    }
    let error = match added {
        Ok(machine) => return Machine::read(&machine),
        Err(error) => error,
    };
    let is_final = ["already_added", "name_taken", "invalid_params", "denied"];
    if is_final.contains(&error.kind.as_str()) || !std::io::stdin().is_terminal() {
        return Err(error.into());
    }
    let mut arguments = vec!["add"];
    if new.temporary {
        arguments.push("--hidden");
    }
    for (option, value) in [("--name", new.name), ("--session", Some(new.session()))] {
        if let Some(value) = value {
            arguments.extend([option, value]);
        }
    }
    arguments.extend(["--", new.target]);
    if !crate::remote::machine_in_this_terminal(&arguments)? {
        return Err(std::io::Error::other(format!("{} was not added", new.target)));
    }
    known(core, new, is_same)?
        .ok_or_else(|| std::io::Error::other(format!("{} was not added", new.target)))
}

/// Says which machine it is when core has the one at this address already. Its own words are about
/// copies of disks.
pub(crate) fn explain(core: &Core, target: &str, error: CoreError) -> CoreError {
    if error.kind != "already_added" {
        return error;
    }
    let is_named = |machine: &Machine| {
        let after = error.message.rsplit(" as ").next().unwrap_or_default();
        after == machine.name || after.starts_with(&format!("{}'s core", machine.name))
    };
    let machine = all(core).unwrap_or_default().into_iter().find(is_named);
    let Some(machine) = machine else {
        return CoreError::new("already_added", format!("{target} is in the list already"));
    };
    let message = format!("{target} is the machine '{}', which is here already", machine.name);
    CoreError {
        data: json!({"machine": machine.id}),
        ..CoreError::new("already_added", message)
    }
}

/// The machine that [`explain`] found.
pub(crate) fn listed(error: &std::io::Error) -> Option<&str> {
    CoreError::inside(error)?.data["machine"].as_str()
}

/// The sessions of core there that have terminals. None when core there can't tell.
pub(crate) fn sessions(core: &Core, machine: &Machine) -> Vec<String> {
    // Core there needs not be in the PATH that it gives its programs.
    let ask = r#"for core in apollo-core "$HOME/.local/bin/apollo-core" apc; do
        command -v "$core" >/dev/null && exec "$core" --json server ls
    done"#;
    let ask_on_windows = r"$installed = Join-Path $env:LOCALAPPDATA 'Programs\apollo-core\apollo-core.exe'
    foreach ($name in 'apollo-core', $installed, 'apc') {
        $core = Get-Command $name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($core) { & $core.Source --json server ls; exit $LASTEXITCODE }
    }";
    let mut params = match machine.facts["os"] == "windows" {
        true => json!({"argv": ([&POWERSHELL[..], &[ask_on_windows]].concat())}),
        false => json!({"argv": ["/bin/sh", "-c", ask]}),
    };
    params["on"] = json!(machine.name);
    let answer = core.call("machine.exec", params).unwrap_or_default();
    let said = base64::engine::general_purpose::STANDARD
        .decode(answer["stdout"].as_str().unwrap_or_default())
        .unwrap_or_default();
    let list: Value = serde_json::from_slice(&said).unwrap_or_default();
    let used = |session: &&Value| {
        session["running"] == true && session["terminals"].as_u64().unwrap_or(0) > 0
    };
    let sessions = list["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(used);
    sessions
        .filter_map(|session| session["session"].as_str().map(str::to_owned))
        .collect()
}

/// The machine once its line is up, which takes a moment after it was added or after core started.
/// One that is off stays off. The error says why nobody can work there.
pub(crate) fn reached(core: &Core, id: &str) -> Result<Machine, CoreError> {
    let mut machine = find(core, id)?;
    if !machine.is_connected() && !machine.paused {
        machine = turn(core, &machine.name, true)?;
    }
    machine.trouble().map_or(Ok(machine), Err)
}

/// Core has a machine only once, and one that `--remote` opened is in no list. Forgets that one,
/// if it is in the way of one that a person adds. Its open window says how to open it again.
pub(crate) fn made_room(core: &Core, new: New<'_>, error: &CoreError) -> bool {
    let id = error.data["machine"].as_str().filter(|_| !new.temporary);
    id.and_then(|id| find(core, id).ok())
        .filter(|machine| machine.temporary)
        .is_some_and(|machine| remove(core, &machine.name).is_ok())
}

/// Also the temporary ones.
fn all(core: &Core) -> Result<Vec<Machine>, CoreError> {
    let answer = core.call("machine.list", json!({}))?;
    Ok(read_all(&answer["machines"]))
}

/// The machine with this id.
pub(crate) fn find(core: &Core, id: &str) -> Result<Machine, CoreError> {
    all(core)?
        .into_iter()
        .find(|machine| machine.id == id)
        .ok_or_else(|| CoreError::new("machine_unknown", "this machine was removed"))
}

/// Adds a machine that needs no person: core dials it with `ssh`, which can't ask.
pub(crate) fn add(
    core: &Core,
    name: &str,
    target: &str,
    session: &str,
) -> Result<(), CoreError> {
    let machine = json!({"name": name, "target": target, "session": session});
    core.call_for("machine.add", machine, DIAL).map(drop)
}

pub(crate) fn rename(core: &Core, machine: &str, name: &str) -> Result<(), CoreError> {
    if machine == name {
        return Ok(());
    }
    core.call(
        "machine.rename",
        json!({"machine": machine, "new_name": name}),
    )
    .map(drop)
}

/// Brings core on a machine to the version of the one here, and starts it again.
pub(crate) fn update(core: &Core, name: &str) -> Result<(), CoreError> {
    core.call_for("machine.update", json!({"machine": name}), UPDATE)
        .map(drop)
}

/// Installs the newest core on this computer. `apollo-core update` takes none that this Apollo
/// can't talk to.
pub(crate) fn update_here() -> Result<(), CoreError> {
    let output = program(None)?
        .args(["--json", "update"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .start_and_read()
        .map_err(|error| CoreError::new("unavailable", error.to_string()))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let error = serde_json::from_str::<Value>(said.trim()).unwrap_or_default();
    let text = |name: &str| error["error"][name].as_str().unwrap_or_default();
    let message = text("message");
    let message = if message.contains("protocol generation") {
        "The newest apollo-core needs a newer Apollo. Update Apollo first.".to_owned()
    } else if message.is_empty() {
        said.trim().to_owned()
    } else {
        format!("{message}. {}", text("hint"))
    };
    Err(CoreError::new("refused", message))
}

/// Core forgets the machine. What runs there runs on.
pub(crate) fn remove(core: &Core, name: &str) -> Result<(), CoreError> {
    core.call("machine.rm", json!({"machine": name, "ssh_only": true}))
        .map(drop)
}

/// Leaves a machine alone, or dials it again. The answer says how its line is then.
pub(crate) fn turn(core: &Core, name: &str, on: bool) -> Result<Machine, CoreError> {
    let method = if on {
        "machine.connect"
    } else {
        "machine.disconnect"
    };
    let answer = core.call_for(method, json!({"machine": name}), DIAL)?;
    Machine::read(&answer).map_err(|error| CoreError::new("unavailable", error.to_string()))
}

/// Gives a machine another address. Core can't change one, so the new one is added beside the old
/// one, which stays until the new one works. `add` gets the name and the session to add it with.
pub(crate) fn move_to(
    core: &Core,
    old: &Machine,
    name: Option<&str>,
    mut add: impl FnMut(&str, Option<&str>) -> std::io::Result<Machine>,
) -> std::io::Result<Machine> {
    let name = name.unwrap_or(&old.name);
    let session = old.session.as_deref();
    let new = match add(&format!("{name:.28}-new"), session) {
        Ok(new) => {
            // Another machine can have the name, so the old one stays until the new one has it.
            if name == old.name {
                remove(core, &old.name).inspect_err(|_| forget(core, &new.name))?;
                rename(core, &new.name, name)?;
            } else {
                rename(core, &new.name, name).inspect_err(|_| forget(core, &new.name))?;
                remove(core, &old.name).inspect_err(|_| forget(core, name))?;
            }
            new
        }
        // The new address leads to the same core, which can be in the list only once.
        Err(error) if listed(&error) == Some(&old.id) => {
            remove(core, &old.name)?;
            add(name, session).inspect_err(|_| {
                let how = if old.via { "via" } else { "target" };
                let back = json!({"name": old.name, "session": session, how: old.target});
                if let Err(error) = core.call_for("machine.add", back, DIAL) {
                    tracing::error!(
                        "a machine is gone from the list, as its old address did not go back: {}",
                        crate::logging::known(&error)
                    );
                }
            })?
        }
        Err(error) => return Err(error),
    };
    Ok(find(core, &new.id)?)
}

/// Takes a machine away that nobody wanted in the end.
pub(crate) fn forget(core: &Core, name: &str) {
    if let Err(error) = remove(core, name) {
        tracing::error!(
            "a machine stays in the list that nobody saved: {}",
            crate::logging::known(&error)
        );
    }
}

fn read_all(machines: &Value) -> Vec<Machine> {
    machines
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|machine| Machine::deserialize(machine).ok())
        .collect()
}

/// Calls `look` now, and each time after something about a machine changed.
pub(crate) fn watch(
    core: &Arc<Core>,
    look: impl FnMut(&Core) + Send + 'static,
) -> Result<(), CoreError> {
    let mut watch = Watch {
        core: Arc::downgrade(core),
        lines: Vec::new(),
        look,
    };
    // No document has this name, so only news about machines come.
    let about = json!({"machines": true, "docs": ["apollo.none"]});
    core.open("events.subscribe", about, move |_, _| {
        watch.look();
        Box::new(watch)
    })
    .map(drop)
}

struct Watch<L> {
    core: Weak<Core>,
    lines: Vec<u8>,
    look: L,
}

impl<L: FnMut(&Core)> Watch<L> {
    fn look(&mut self) {
        if let Some(core) = self.core.upgrade() {
            (self.look)(&core);
        }
    }
}

impl<L: FnMut(&Core) + Send> Viewer for Watch<L> {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        self.lines.extend_from_slice(bytes);
        let Some(end) = self.lines.iter().rposition(|byte| *byte == b'\n') else {
            return Vec::new();
        };
        let lines: Vec<u8> = self.lines.drain(..=end).collect();
        let changed = lines.split(|byte| *byte == b'\n').any(|line| {
            serde_json::from_slice::<Value>(line).is_ok_and(|message| {
                message["method"] == "missed" || message["params"]["type"] == "machine"
            })
        });
        if changed {
            self.look();
        }
        Vec::new()
    }

    fn reopened(&mut self, _answer: &Value) {
        self.lines.clear();
        self.look();
    }
}

/// The machine and the connection to it. There is never one without the other, so nothing that is
/// meant for another machine can happen here because the line to it is gone.
static THERE: OnceLock<(Machine, Arc<Core>)> = OnceLock::new();
/// This process works for a window that shows nothing but its machine.
static IS_ALONE: AtomicBool = AtomicBool::new(false);
type Tell = Box<dyn Fn() + Send + Sync>;
static AWAY: OnceLock<Tell> = OnceLock::new();

/// Connects this process to another machine, which the core of this computer knows, and lets it
/// work there. Call it before the first [`super::connect`].
pub(crate) fn work_on(home: &Core, machine: Machine) -> Result<(), CoreError> {
    let busy = || CoreError::new("busy", "this process works on a machine already");
    crate::engine::is_on(home.id());
    let core = Core::connect_far(machine.connect()?)?;
    machine.works_here(&core)?;
    THERE
        .set((machine, core.clone()))
        .map_err(|_| busy())?;
    super::CORE.set(core).map_err(|_| busy())?;
    crate::logging::rare(format_args!("connected to apollo-core"));
    Ok(())
}

/// The machine that this process works on, if it is another one.
pub(crate) fn elsewhere() -> Option<&'static Machine> {
    THERE.get().map(|(machine, _)| machine)
}

/// The window of this process has no other machine to show, so both stay while this one is away.
pub(crate) fn stay_without_line() {
    IS_ALONE.store(true, Ordering::Release);
}

/// `tell` is called when the connection is away for long: this process stays although its machine
/// is, or somebody stopped its session here.
pub(crate) fn when_away(tell: impl Fn() + Send + Sync + 'static) {
    let _ = AWAY.set(Box::new(tell));
}

/// The connection of this process is lost. It is dialed again meanwhile, and what is typed waits.
/// After that a window with other machines shows this one as away and starts the next process for
/// it, and one whose session somebody stopped here ends.
pub(super) fn lost(core: &Weak<Core>) {
    let Some(main) = core.upgrade().filter(|core| core.is_main()) else {
        return;
    };
    let (core, line) = (core.clone(), main.connection());
    let waits = crate::thread_spawn::spawn_named("apollo-line-lost", move || {
        std::thread::sleep(super::typed::LONGEST);
        let still = core
            .upgrade()
            .filter(|core| core.is_away() && core.connection() == line);
        if still.is_none() {
            return;
        }
        let stopped = !may_dial();
        if let Some(machine) = elsewhere() {
            if stopped || !IS_ALONE.load(Ordering::Acquire) {
                crate::remote::end_lost(&machine.name);
            }
        } else if !stopped {
            return;
        }
        if let Some(tell) = AWAY.get() {
            tell();
        }
    });
    if let (Err(_), Some(machine)) = (waits, elsewhere()) {
        crate::remote::end_lost(&machine.name);
    }
}

/// Dialing starts the core of this computer. It must not do that after somebody stopped the
/// session, or while it starts again by itself. A core that crashed leaves its socket.
pub(super) fn may_dial() -> bool {
    // A pipe of Windows is gone with its core, however that ended.
    if cfg!(windows) && elsewhere().is_none() {
        return true;
    }
    let Ok(session) = super::sessions::look_up(None) else {
        return elsewhere().is_none();
    };
    session.is_some_and(|session| {
        session.state != super::sessions::State::Stopped
            || session
                .socket
                .is_some_and(|socket| std::path::Path::new(&socket).exists())
    })
}

/// Ends this process when its machine needs a person, and says so to its window.
pub(super) fn end_if_stuck() {
    let Some(machine) = elsewhere() else {
        return;
    };
    let why = match home().and_then(|home| find(&home, &machine.id)) {
        Ok(machine) => machine.trouble(),
        Err(error) if error.kind == "machine_unknown" => Some(error),
        Err(_) => None,
    };
    let passes = |error: &CoreError| matches!(error.kind.as_str(), "connecting" | "unreachable");
    if let Some(why) = why.filter(|why| !passes(why)) {
        crate::remote::end_because(&why.message);
    }
}

/// What reads the settings of Apollo on the machine of this process.
fn settings_file(core: &Core) -> Option<(&'static str, Value)> {
    let folder = core.hello()["facts"]["config_home"].as_str()?;
    let path = format!("{folder}/{}/config.toml", crate::config::app_dir_name());
    Some(("file.read", json!({"path": path})))
}

/// Asks for the settings before somebody needs them.
pub(crate) fn ask_settings_ahead(core: &Core) {
    core.send_ahead(elsewhere().and_then(|_| settings_file(core)));
}

/// The text of the settings on the machine of this process, empty without any.
fn settings_there(core: &Core) -> Result<String, CoreError> {
    let Some((method, params)) = settings_file(core) else {
        return Ok(String::new());
    };
    match core.call(method, params) {
        Ok(answer) => Ok(answer["text"].as_str().unwrap_or_default().to_owned()),
        Err(error) if error.kind == "not_found" => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// The settings that [`with_settings`] brings together, as they are written: here and there.
pub(crate) fn settings_text() -> std::io::Result<(Option<String>, String)> {
    let here = crate::config::text()?;
    let there = match THERE.get() {
        Some((_, core)) => settings_there(core)?,
        None => String::new(),
    };
    Ok((here, there))
}

/// The settings for this process, which on another machine has some of those there.
pub(crate) fn with_settings(here: LoadedConfig) -> LoadedConfig {
    let Some((machine, core)) = THERE.get() else {
        return here;
    };
    let there = settings_there(core).map_err(|error| {
        crate::logging::failing!(
            "settings there",
            "cannot read the settings of a machine, so no agent starts by itself there: {}",
            crate::logging::known(&error)
        );
        error.message
    });
    if there.is_ok() {
        crate::logging::works("settings there");
    }
    let there = there.as_deref().map_err(Clone::clone);
    crate::config::for_machine(here, &machine.name, there)
}

/// The connection to the core that this process works with.
pub(super) fn command() -> Result<Command, CoreError> {
    match elsewhere() {
        Some(machine) => machine.connect(),
        None => connect_here(None),
    }
}

/// The core of this computer, wherever this process works.
pub(crate) fn home() -> Result<Arc<Core>, CoreError> {
    match super::active().filter(|_| elsewhere().is_none()) {
        Some(core) => Ok(core.clone()),
        None => Core::connect(connect_here(None)?),
    }
}

/// A name as core takes it: small letters, and `-` for a space.
pub(crate) fn plain(name: &str) -> String {
    let words: Vec<_> = name.split_whitespace().collect();
    words.join("-").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_fields_of_a_machine_do_no_harm() {
        let machines = json!([
            {"id": "a", "name": "box", "target": "you@box", "host": "h", "version": "1",
             "state": "connected", "paused": false, "facts": {"os": "linux"}},
            {"id": "b", "name": "sandbox", "target": "x", "temporary": true, "state": "connected"},
            {"name": "not a machine"},
        ]);
        let read = read_all(&machines);
        assert_eq!(read.len(), 2);
        assert_eq!(
            (read[0].name.as_str(), read[0].is_connected()),
            ("box", true)
        );
        assert_eq!(read[0].trouble(), None);
        assert!(!read[0].temporary && read[1].temporary);
    }

    #[test]
    fn a_machine_without_a_line_says_why() {
        let machine = |state: &str, why: Option<&str>| Machine {
            name: "box".into(),
            state: state.into(),
            why: why.map(str::to_owned),
            ..Machine::default()
        };
        let said = |machine: Machine| machine.trouble().unwrap().message;
        assert_eq!(said(machine("unreachable", None)), "box is unreachable");
        assert_eq!(
            said(machine(
                "needs_login",
                Some("Permission denied (publickey).")
            )),
            "box needs a login: Permission denied (publickey)."
        );
    }

    #[test]
    fn a_typed_name_becomes_one_that_core_takes() {
        assert_eq!(plain("  Build  Box "), "build-box");
        assert_eq!(plain("vps"), "vps");
    }
}
