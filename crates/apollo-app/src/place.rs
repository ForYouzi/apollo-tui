//! Where the state code works: this computer, or another machine that core reaches.
//!
//! Everything that touches files, programs or paths of that machine goes through here. A path of
//! another machine is never opened or tested on this computer, also when it exists here.
//!
//! `run`, `read_text`, `stat` and `make_folder` can take a trip to the other machine, so they are
//! never called on the thread that draws. The path verbs only look at the text of a path.

use crate::start_program::StartProgram as _;
use std::collections::BTreeMap;
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde_json::{json, Value};

use crate::core::Core;

/// How long core's answer may take longer than the program it runs.
const ANSWER: Duration = Duration::from_secs(20);
/// How long something may take that is done with one path.
const ONE_PATH: Duration = Duration::from_secs(10);
/// A file is not any more what somebody read.
pub(crate) const CHANGED: io::ErrorKind = io::ErrorKind::ResourceBusy;
/// Runs the command that follows, on a machine with Windows.
pub(crate) const POWERSHELL: [&str; 5] = [
    "powershell.exe",
    "-NoLogo",
    "-NoProfile",
    "-NonInteractive",
    "-Command",
];
const REMOVE_FOLDER: Duration = Duration::from_secs(120);

/// What a machine says about itself. It does not change while an engine runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct Facts {
    /// `linux`, `macos` or `windows`.
    pub(crate) os: String,
    #[serde(default)]
    pub(crate) arch: String,
    #[serde(default)]
    pub(crate) user: String,
    pub(crate) home: PathBuf,
    /// The login shell.
    #[serde(default)]
    pub(crate) shell: String,
    /// Where programs keep their settings, such as `~/.config`.
    #[serde(default)]
    pub(crate) config_home: PathBuf,
}

impl Facts {
    pub(crate) fn is_windows(&self) -> bool {
        self.os == "windows"
    }

    fn of_this_computer() -> Self {
        let text = |name: &str| std::env::var(name).unwrap_or_default();
        let home = crate::integration::home_dir().unwrap_or_default();
        let config_home = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(folder) if !folder.is_empty() => folder.into(),
            _ if cfg!(windows) => PathBuf::from(text("APPDATA")),
            _ => home.join(".config"),
        };
        Self {
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            user: text(if cfg!(windows) { "USERNAME" } else { "USER" }),
            home,
            shell: text(if cfg!(windows) { "COMSPEC" } else { "SHELL" }),
            config_home,
        }
    }
}

/// A program to run without a terminal.
#[derive(Debug, Clone, Default)]
pub(crate) struct Run<'a> {
    pub(crate) argv: &'a [&'a str],
    /// Without it: the home folder there, and here where core or this process is.
    pub(crate) cwd: Option<&'a Path>,
    /// On top of the variables of this process here, and of those that programs get there.
    pub(crate) env: &'a [(&'a str, &'a str)],
    /// Here too it gets the variables that core gives to panes, not those of this process.
    pub(crate) as_in_panes: bool,
    pub(crate) input: Option<&'a [u8]>,
    /// After this time it is ended.
    pub(crate) limit: Duration,
    /// What it left in the background goes on when it ends by itself.
    pub(crate) keep_background: bool,
}

/// How a program ended. A code other than 0 is no error of `run`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Ended {
    /// `None` when a signal or the time limit ended it.
    pub(crate) code: Option<i32>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub(crate) timed_out: bool,
}

impl Ended {
    pub(crate) fn succeeded(&self) -> bool {
        self.code == Some(0)
    }

    /// What it wrote, without the end of the line.
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_owned()
    }

    /// Why it failed, in its own words if it has some. `what` names the program.
    pub(crate) fn failure(&self, what: &str) -> String {
        let said = String::from_utf8_lossy(&self.stderr).trim().to_owned();
        let said = if said.is_empty() { self.text() } else { said };
        match self.code {
            _ if !said.is_empty() => said,
            Some(code) => format!("{what} failed with exit code {code}"),
            None => format!("{what} was ended by a signal"),
        }
    }
}

/// What a path leads to; links are followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Folder,
    Other,
}

/// What is at a path, with the content of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    Nothing,
    Folder,
    File(Vec<u8>),
    Other,
}

#[derive(Clone)]
pub(crate) enum Place {
    /// This computer.
    Here(Facts),
    /// The machine of the core that this process is connected to.
    There { core: Arc<Core>, facts: Facts },
}

static PLACE: OnceLock<Place> = OnceLock::new();

/// The place of this process. It is this computer unless [`work_at`] said otherwise before.
pub(crate) fn place() -> &'static Place {
    PLACE.get_or_init(Place::here)
}

/// Lets a test work as if this computer had another system. Each test has a process of its own.
#[cfg(test)]
pub(crate) fn work_as(os: &str) {
    let facts = Facts { os: os.to_owned(), ..Facts::of_this_computer() };
    work_at(Place::Here(facts)).unwrap();
}

/// Lets this process work on another machine. Call it before anything asks for [`place`].
pub(crate) fn work_at(place: Place) -> io::Result<()> {
    PLACE
        .set(place)
        .map_err(|_| io::Error::other("this process works somewhere already"))
}

impl Place {
    pub(crate) fn here() -> Self {
        Self::Here(Facts::of_this_computer())
    }

    pub(crate) fn facts(&self) -> &Facts {
        match self {
            Self::Here(facts) | Self::There { facts, .. } => facts,
        }
    }

    pub(crate) fn is_here(&self) -> bool {
        matches!(self, Self::Here(_))
    }

    /// Its name in the network. A core has that name unless somebody gave it another one.
    pub(crate) fn hostname(&self) -> Option<String> {
        match self {
            Self::Here(_) => crate::platform::hostname(),
            Self::There { core, .. } => {
                core.hello()["core"]["name"].as_str().map(str::to_owned)
            }
        }
    }

    /// The home folder, as shells know it.
    pub(crate) fn home(&self) -> Option<PathBuf> {
        match self {
            Self::Here(_) => std::env::var_os("HOME").map(PathBuf::from),
            Self::There { facts, .. } => Some(facts.home.clone()),
        }
    }

    /// Where a program starts when nobody says it: where this one did, or there at home.
    pub(crate) fn start_folder(&self) -> PathBuf {
        match self {
            Self::Here(_) => std::env::current_dir().unwrap_or_else(|_| "/".into()),
            Self::There { facts, .. } => facts.home.clone(),
        }
    }

    /// Runs a program to its end. It ends with this process. An error means that it did not start
    /// or that core can't tell.
    pub(crate) fn run(&self, run: &Run<'_>) -> io::Result<Ended> {
        match self {
            Self::Here(_) => match crate::core::active() {
                Some(core) => {
                    // Core has other variables than this process.
                    let own = (!run.as_in_panes).then(std::env::vars_os);
                    let own = own.into_iter().flatten();
                    let own = own.filter_map(|(name, value)| {
                        Some((name.into_string().ok()?, value.into_string().ok()?))
                    });
                    run_by_core(core, run, run.cwd, own)
                }
                None => run_here(run),
            },
            Self::There { core, facts } => {
                run_by_core(core, run, Some(run.cwd.unwrap_or(&facts.home)), [])
            }
        }
    }

    /// The text of a file. `NotFound` when it isn't there, `InvalidData` when it is no text.
    pub(crate) fn read_text(&self, path: &Path) -> io::Result<String> {
        match self {
            Self::Here(_) => std::fs::read_to_string(path),
            Self::There { core, .. } => {
                let answer = core
                    .call("file.read", json!({"path": text(path)}))
                    .map_err(|error| {
                        if error.kind == "not_text" {
                            io::Error::new(io::ErrorKind::InvalidData, error)
                        } else {
                            error.into()
                        }
                    })?;
                Ok(answer["text"].as_str().unwrap_or_default().to_owned())
            }
        }
    }

    /// `None` when nothing is there, or only a link that leads nowhere.
    pub(crate) fn stat(&self, path: &Path) -> io::Result<Option<Kind>> {
        match self {
            Self::Here(_) => match std::fs::metadata(path) {
                Ok(found) if found.is_dir() => Ok(Some(Kind::Folder)),
                Ok(found) if found.is_file() => Ok(Some(Kind::File)),
                Ok(_) => Ok(Some(Kind::Other)),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    Ok(None)
                }
                Err(error) => Err(error),
            },
            Self::There { core, .. } => {
                let answer = core.call("file.stat", json!({"path": text(path)}))?;
                Ok(kind_of(&answer))
            }
        }
    }

    /// Looks at many paths, in one trip. There a file has to be text.
    pub(crate) fn look_at(&self, paths: &[PathBuf]) -> Vec<io::Result<Found>> {
        let Self::There { core, .. } = self else {
            return paths.iter().map(|path| look_here(path)).collect();
        };
        let asked: Vec<_> = paths
            .iter()
            .map(|path| {
                let ask = |method| core.ask(method, json!({"path": text(path)}));
                (ask("file.stat"), ask("file.read"))
            })
            .collect();
        asked
            .into_iter()
            .map(|(kind, content)| {
                let kind = kind_of(&core.hear(&kind?)?);
                let content = core.hear(&content?);
                match kind {
                    None => Ok(Found::Nothing),
                    Some(Kind::Folder) => Ok(Found::Folder),
                    Some(Kind::Other) => Ok(Found::Other),
                    Some(Kind::File) => {
                        let text = content?["text"].take();
                        Ok(Found::File(text.as_str().unwrap_or_default().into()))
                    }
                }
            })
            .collect()
    }

    /// Writes a whole file, and makes the folders above it. One that is there keeps its rights.
    pub(crate) fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Here(_) => {
                if let Some(folder) = path.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                crate::integration::write_config(path, bytes)
            }
            Self::There { core, .. } => {
                let data = BASE64.encode(bytes);
                core.call("file.write", json!({"path": text(path), "data": data}))?;
                Ok(())
            }
        }
    }

    /// Writes a file that has to be as it was read, `None` when nothing was there. The error is
    /// [`CHANGED`] when somebody else wrote it meanwhile. Nothing is written then.
    pub(crate) fn replace(&self, path: &Path, old: Option<&[u8]>, new: &[u8]) -> io::Result<()> {
        let Self::There { core, .. } = self else {
            let same = match (look_here(path)?, old) {
                (Found::File(now), Some(old)) => now == old,
                (Found::Nothing, None) => true,
                _ => false,
            };
            return if same { self.write(path, new) } else { Err(changed(path)) };
        };
        let mut params = json!({"path": text(path), "data": BASE64.encode(new)});
        match old {
            Some(old) => params["replaces"] = BASE64.encode(old).into(),
            None => params["create"] = true.into(),
        }
        match core.call("file.write", params) {
            Ok(_) => Ok(()),
            Err(error) if error.kind == "conflict" => Err(changed(path)),
            Err(error) => Err(error.into()),
        }
    }

    /// Whether [`Self::write`] can take the place of this file, which is there. A new file would
    /// only take the place of one of its names.
    pub(crate) fn may_replace(&self, path: &Path) -> io::Result<()> {
        if self.is_here() {
            return crate::integration::check_config_target(path);
        }
        if self.facts().is_windows() {
            return Ok(());
        }
        let ended = self.run(&Run {
            argv: &["find", "-L", &text(path), "-maxdepth", "0", "-links", "+1"],
            limit: ONE_PATH,
            ..Run::default()
        })?;
        if !ended.succeeded() {
            // It went away meanwhile: then its write says so.
            return match self.stat(path)? {
                None => Ok(()),
                Some(_) => Err(io::Error::other(ended.failure("find"))),
            };
        }
        if ended.text().is_empty() {
            return Ok(());
        }
        Err(crate::integration::has_more_names(path))
    }

    /// Lets everybody run a file. Windows has no such right.
    pub(crate) fn make_executable(&self, path: &Path) -> io::Result<()> {
        match self {
            Self::Here(_) => crate::integration::make_executable(path),
            Self::There { facts, .. } if facts.is_windows() => Ok(()),
            Self::There { .. } => self.do_with(path, &["chmod", "755"], ""),
        }
    }

    /// Removes one file. It may be gone already.
    pub(crate) fn remove_file(&self, path: &Path) -> io::Result<()> {
        match self {
            Self::Here(_) => match std::fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
            Self::There { .. } => {
                self.do_with(path, &["rm", "-f"], "[System.IO.File]::Delete($env:APOLLO_PATH)")
            }
        }
    }

    /// Removes a file that has to be as it was read, else the error is [`CHANGED`]. It may be gone.
    pub(crate) fn remove_same(&self, path: &Path, old: &[u8]) -> io::Result<()> {
        match self.look_at(&[path.to_path_buf()]).remove(0)? {
            Found::Nothing => Ok(()),
            Found::File(now) if now == old => self.remove_file(path),
            _ => Err(changed(path)),
        }
    }

    /// Removes a folder if nothing is in it.
    pub(crate) fn remove_empty_folder(&self, path: &Path) {
        // It says no when something is there, and then the folder stays.
        let _ = match self {
            Self::Here(_) => std::fs::remove_dir(path),
            Self::There { .. } => {
                self.do_with(path, &["rmdir"], "[System.IO.Directory]::Delete($env:APOLLO_PATH)")
            }
        };
    }

    /// Makes a folder and those above it. It may be there already.
    pub(crate) fn make_folder(&self, path: &Path) -> io::Result<()> {
        match self {
            Self::Here(_) => std::fs::create_dir_all(path),
            Self::There { .. } => self.do_with(
                path,
                &["mkdir", "-p"],
                "$null = [System.IO.Directory]::CreateDirectory($env:APOLLO_PATH)",
            ),
        }
    }

    /// Gives a folder another name in the same file system. Nothing may be there yet.
    pub(crate) fn move_folder(&self, from: &Path, to: &Path) -> io::Result<()> {
        let Self::There { .. } = self else {
            return std::fs::rename(from, to);
        };
        let (from, to) = (text(from), text(to));
        let argv = if self.facts().is_windows() {
            let rename = "[System.IO.Directory]::Move($env:APOLLO_PATH, $env:APOLLO_TO)";
            [&POWERSHELL[..], &[rename]].concat()
        } else {
            vec!["mv", from.as_str(), to.as_str()]
        };
        let ended = self.run(&Run {
            argv: &argv,
            env: &[("APOLLO_PATH", from.as_str()), ("APOLLO_TO", to.as_str())],
            limit: REMOVE_FOLDER,
            ..Run::default()
        })?;
        if ended.succeeded() {
            return Ok(());
        }
        Err(io::Error::other(ended.failure("moving the folder")))
    }

    /// Runs a small program of the other system on one path, which is absolute.
    fn do_with(&self, path: &Path, unix: &[&str], windows: &str) -> io::Result<()> {
        let path = text(path);
        // PowerShell takes the path from a variable, so nothing in it is read as a command.
        let argv = if self.facts().is_windows() {
            [&POWERSHELL[..], &[windows]].concat()
        } else {
            [unix, &[path.as_str()]].concat()
        };
        let ended = self.run(&Run {
            argv: &argv,
            env: &[("APOLLO_PATH", path.as_str())],
            limit: ONE_PATH,
            ..Run::default()
        })?;
        if ended.succeeded() {
            return Ok(());
        }
        Err(io::Error::other(ended.failure(unix[0])))
    }

    /// A variable that a process of the machine was started with, empty without one. `None`: its
    /// variables can't be seen. `argv` started it.
    pub(crate) fn process_variable(
        &self,
        pid: u32,
        name: &str,
        argv: &[String],
    ) -> Option<String> {
        let Self::There { facts, .. } = self else {
            return crate::platform::process_variable(pid, name);
        };
        let id = pid.to_string();
        let strings = format!("/proc/{id}/environ");
        let look = match facts.os.as_str() {
            "linux" => vec!["cat", strings.as_str()],
            "macos" => vec!["ps", "eww", "-o", "command=", "-p", id.as_str()],
            _ => return None,
        };
        let run = Run {
            argv: &look,
            limit: ONE_PATH,
            ..Run::default()
        };
        let ended = self.run(&run).ok().filter(Ended::succeeded)?;
        let said = String::from_utf8_lossy(&ended.stdout);
        let variables: Vec<(&str, &str)> = match facts.os.as_str() {
            "linux" => said.split('\0').filter_map(|string| string.split_once('=')).collect(),
            _ => variables_after(&argv.join(" "), &said)?,
        };
        // Every process has some: without any, the system hides them.
        variables.first()?;
        let found = variables.iter().find(|(known, _)| *known == name);
        Some(found.map_or_else(String::new, |(_, value)| (*value).to_owned()))
    }

    /// Those of the variables that programs get and that aren't empty.
    pub(crate) fn variables(&self, names: &[&str]) -> io::Result<BTreeMap<String, String>> {
        let Self::There { facts, .. } = self else {
            let of = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
            return Ok(names
                .iter()
                .filter_map(|&name| Some((name.to_owned(), of(name)?)))
                .collect());
        };
        let names_there = names.join(" ");
        let windows = "foreach ($name in $env:APOLLO_NAMES.Split(' ')) \
                       { $name + '=' + [Environment]::GetEnvironmentVariable($name) }";
        let unix = "for name in $APOLLO_NAMES; do \
                    printf '%s=%s\\n' \"$name\" \"$(printenv \"$name\")\"; done";
        let argv = if facts.is_windows() {
            [&POWERSHELL[..], &[windows]].concat()
        } else {
            vec!["sh", "-c", unix]
        };
        let ended = self.run(&Run {
            argv: &argv,
            env: &[("APOLLO_NAMES", names_there.as_str())],
            limit: ONE_PATH,
            ..Run::default()
        })?;
        if !ended.succeeded() {
            return Err(io::Error::other(ended.failure("printenv")));
        }
        Ok(ended
            .text()
            .lines()
            .filter_map(|line| line.trim_end().split_once('='))
            .filter(|(name, value)| names.contains(name) && !value.is_empty())
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect())
    }

    /// Removes a folder with all that is in it.
    pub(crate) fn remove_folder(&self, path: &Path) -> io::Result<()> {
        let Self::There { facts, .. } = self else {
            return std::fs::remove_dir_all(path);
        };
        if !self.is_absolute(path) || self.parent(path).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is no folder to remove", path.display()),
            ));
        }
        let path = text(path);
        let argv = if facts.is_windows() {
            let delete = "[System.IO.Directory]::Delete($env:APOLLO_FOLDER, $true)";
            [&POWERSHELL[..], &[delete]].concat()
        } else {
            vec!["rm", "-rf", "--", path.as_str()]
        };
        let ended = self.run(&Run {
            argv: &argv,
            env: &[("APOLLO_FOLDER", path.as_str())],
            limit: REMOVE_FOLDER,
            ..Run::default()
        })?;
        if ended.succeeded() {
            return Ok(());
        }
        Err(io::Error::other(ended.failure("removing the folder")))
    }

    /// The path without links. There it stays as it is: git and shells give such paths anyway.
    pub(crate) fn real_path(&self, path: &Path) -> PathBuf {
        match self {
            Self::Here(_) => std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
            Self::There { .. } => path.to_path_buf(),
        }
    }

    /// How the system wants a folder in which a program starts.
    pub(crate) fn launch_folder(&self, path: &Path) -> PathBuf {
        match self {
            Self::Here(_) => crate::platform::normalize_cwd_for_launch(path),
            Self::There { .. } => path.to_path_buf(),
        }
    }

    /// Whether a program can say that it is in this folder. There nobody looks.
    pub(crate) fn may_be_folder(&self, path: &Path) -> bool {
        match self {
            Self::Here(_) => path.is_absolute() && path.is_dir(),
            Self::There { .. } => self.is_absolute(path),
        }
    }

    pub(crate) fn is_absolute(&self, path: &Path) -> bool {
        match self {
            Self::Here(_) => path.is_absolute(),
            Self::There { facts, .. } => is_absolute(&text(path), facts.is_windows()),
        }
    }

    /// `path` as seen from `folder`. An absolute one stays as it is.
    pub(crate) fn join(&self, folder: &Path, path: &str) -> PathBuf {
        match self {
            Self::Here(_) => folder.join(path),
            Self::There { facts, .. } => {
                join(&text(folder), path, facts.is_windows()).into()
            }
        }
    }

    /// The program of a command, whose path can start at `folder`. A bare name stays: the system
    /// there looks for it.
    pub(crate) fn program(&self, program: &str, folder: &Path) -> PathBuf {
        let Self::There { facts, .. } = self else {
            return crate::plugin_command::program_for_cwd(program, folder);
        };
        let windows = facts.is_windows();
        if !program.contains(|c| is_separator(c, windows)) {
            return program.into();
        }
        let rest = program.strip_prefix('.');
        let rest = rest.and_then(|rest| rest.strip_prefix(|c| is_separator(c, windows)));
        self.join(folder, rest.unwrap_or(program))
    }

    /// The folder that a path is in.
    pub(crate) fn parent(&self, path: &Path) -> Option<PathBuf> {
        match self {
            Self::Here(_) => path.parent().map(Path::to_path_buf),
            Self::There { facts, .. } => {
                parent(&text(path), facts.is_windows()).map(PathBuf::from)
            }
        }
    }

    /// The last part of a path, if it has one.
    pub(crate) fn name(&self, path: &Path) -> Option<String> {
        match self {
            Self::Here(_) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            Self::There { facts, .. } => name(&text(path), facts.is_windows()),
        }
    }

    /// Puts the home folder in place of `~` at the start. `~name` stays as it is.
    pub(crate) fn expand_home(&self, path: &str) -> PathBuf {
        let Self::There { facts, .. } = self else {
            return crate::worktree::expand_tilde_path(path);
        };
        let windows = facts.is_windows();
        let rest = path
            .strip_prefix('~')
            .filter(|rest| rest.is_empty() || rest.starts_with(|c| is_separator(c, windows)));
        match rest.map(|rest| rest.trim_start_matches(|c| is_separator(c, windows))) {
            Some("") => facts.home.clone(),
            Some(rest) => join(&text(&facts.home), rest, windows).into(),
            None => path.into(),
        }
    }
}

fn changed(path: &Path) -> io::Error {
    let why = format!("{} was changed meanwhile; try again", path.display());
    io::Error::new(CHANGED, why)
}

fn look_here(path: &Path) -> io::Result<Found> {
    match std::fs::metadata(path) {
        Ok(found) if found.is_dir() => Ok(Found::Folder),
        Ok(found) if found.is_file() => Ok(Found::File(std::fs::read(path)?)),
        Ok(_) => Ok(Found::Other),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(Found::Nothing)
        }
        Err(error) => Err(error),
    }
}

/// The variables in what `ps` writes: the command, and then all of them with only a space between.
/// The next name ends a value. `None` when it isn't this command.
fn variables_after<'a>(command: &str, said: &'a str) -> Option<Vec<(&'a str, &'a str)>> {
    let rest = said.trim_end().strip_prefix(command)?;
    let name_at = |at: usize| {
        let (name, _) = rest[at + 1..].split_once('=')?;
        let is_name = !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        is_name.then_some((at, name))
    };
    let names: Vec<_> = rest.match_indices(' ').filter_map(|(at, _)| name_at(at)).collect();
    let ends = names.iter().skip(1).map(|(at, _)| *at).chain([rest.len()]);
    let variables = names.iter().zip(ends);
    Some(variables.map(|((at, name), end)| (*name, &rest[at + name.len() + 2..end])).collect())
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn is_separator(c: char, windows: bool) -> bool {
    c == '/' || (windows && c == '\\')
}

fn is_absolute(path: &str, windows: bool) -> bool {
    if !windows {
        return path.starts_with('/');
    }
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    drive || path.starts_with("\\\\")
}

fn join(folder: &str, path: &str, windows: bool) -> String {
    if is_absolute(path, windows) || folder.is_empty() {
        return path.to_owned();
    }
    if path.is_empty() || folder.ends_with(|c| is_separator(c, windows)) {
        return format!("{folder}{path}");
    }
    let between = if windows { '\\' } else { '/' };
    format!("{folder}{between}{path}")
}

fn parent(path: &str, windows: bool) -> Option<String> {
    let last = name(path, windows)?;
    let path = path.trim_end_matches(|c| is_separator(c, windows));
    let folder = path.strip_suffix(&last)?;
    let short = folder.trim_end_matches(|c| is_separator(c, windows));
    // `/` and `C:\` keep their separator.
    let is_root = short.is_empty() || (windows && short.ends_with(':'));
    Some(if is_root { folder } else { short }.to_owned())
}

/// The last part of a path on a machine that this process knows nothing about, such as the one that
/// a window shows. The path itself says which system it is of.
pub(crate) fn name_on_another_machine(path: &str) -> String {
    let windows = !path.starts_with('/');
    name(path, windows).unwrap_or_else(|| path.to_owned())
}

fn name(path: &str, windows: bool) -> Option<String> {
    let path = path.trim_end_matches(|c| is_separator(c, windows));
    let last = path.rsplit(|c| is_separator(c, windows)).next()?;
    let drive = windows && last.len() == 2 && last.ends_with(':');
    (!matches!(last, "" | "." | "..") && !drive).then(|| last.to_owned())
}

fn kind_of(answer: &Value) -> Option<Kind> {
    if answer["exists"] != true {
        return None;
    }
    let kind = match answer["kind"].as_str() {
        Some("link") => answer["to_kind"].as_str(),
        kind => kind,
    };
    match kind {
        Some("file") => Some(Kind::File),
        Some("folder") => Some(Kind::Folder),
        Some("missing") => None,
        _ => Some(Kind::Other),
    }
}

fn run_by_core(
    core: &Core,
    run: &Run<'_>,
    cwd: Option<&Path>,
    variables: impl IntoIterator<Item = (String, String)>,
) -> io::Result<Ended> {
    let own = run.env.iter();
    let own = own.map(|&(name, value)| (name.to_owned(), value.to_owned()));
    let env: BTreeMap<_, _> = variables.into_iter().chain(own).collect();
    let mut params = json!({
        "argv": run.argv,
        "env": env,
        "timeout": run.limit.as_secs().clamp(1, 3600),
    });
    if run.keep_background {
        params["keep_background"] = json!(true);
    }
    if let Some(cwd) = cwd {
        params["cwd"] = json!(text(cwd));
    }
    if let Some(input) = run.input {
        params["input"] = json!(BASE64.encode(input));
    }
    ended(&core.call_for("machine.exec", params, run.limit + ANSWER)?)
}

fn ended(answer: &Value) -> io::Result<Ended> {
    if answer["truncated"] == true {
        return Err(io::Error::other("the program wrote too much"));
    }
    let bytes = |name: &str| {
        BASE64
            .decode(answer[name].as_str().unwrap_or_default())
            .map_err(io::Error::other)
    };
    Ok(Ended {
        code: answer["code"].as_i64().and_then(|code| code.try_into().ok()),
        stdout: bytes("stdout")?,
        stderr: bytes("stderr")?,
        timed_out: answer["timed_out"] == true,
    })
}

/// The same without core.
fn run_here(run: &Run<'_>) -> io::Result<Ended> {
    let (program, args) = run
        .argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no program to run"))?;
    let mut command = crate::noninteractive_process::command(program);
    command
        .args(args)
        .envs(run.env.iter().copied())
        .stdin(if run.input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = run.cwd {
        command.current_dir(cwd);
    }
    let mut child = command.start()?;
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), run.input) {
        let input = input.to_vec();
        crate::thread_spawn::spawn_named("apollo-program-input", move || {
            // A program may end without reading all of it.
            let _ = stdin.write_all(&input);
        })?;
    }
    let (stdout, stderr) = (read(child.stdout.take())?, read(child.stderr.take())?);
    let end = Instant::now() + run.limit;
    let mut pause = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= end {
            let _ = child.kill();
            // One that waits for a disk may not end; nobody waits for it.
            let _ = child.try_wait();
            break None;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(20));
    };
    // What it started can keep them open.
    let all = |pipe: Receiver<Vec<u8>>| pipe.recv_timeout(Duration::from_secs(1));
    let (stdout, stderr) = (all(stdout), all(stderr));
    Ok(Ended {
        code: status.and_then(|status| status.code()),
        timed_out: status.is_none() || stdout.is_err() || stderr.is_err(),
        stdout: stdout.unwrap_or_default(),
        stderr: stderr.unwrap_or_default(),
    })
}

fn read(pipe: Option<impl Read + Send + 'static>) -> io::Result<Receiver<Vec<u8>>> {
    let (send, received) = channel();
    if let Some(mut pipe) = pipe {
        crate::thread_spawn::spawn_named("apollo-program-output", move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            let _ = send.send(bytes);
        })?;
    }
    Ok(received)
}

#[cfg(all(test, unix))]
pub(crate) mod there_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_of_another_system_is_read_by_its_own_rules() {
        assert!(is_absolute("/srv/app", false) && !is_absolute("srv", false));
        assert!(!is_absolute(r"C:\work", false));
        for path in [r"C:\work", "c:/work", r"\\server\share"] {
            assert!(is_absolute(path, true), "{path}");
        }
        for path in ["C:work", "/work", "work", "C:"] {
            assert!(!is_absolute(path, true), "{path}");
        }
        assert_eq!(join("/srv", "app", false), "/srv/app");
        assert_eq!(join("/", "app", false), "/app");
        assert_eq!(join("/srv", "/etc", false), "/etc");
        assert_eq!(join(r"C:\work", "app", true), r"C:\work\app");
        assert_eq!(join(r"C:\", "app", true), r"C:\app");
        assert_eq!(join(r"C:\work", r"D:\x", true), r"D:\x");
        assert_eq!(name("/srv/app/", false).as_deref(), Some("app"));
        assert_eq!(name(r"C:\work\app", true).as_deref(), Some("app"));
        assert_eq!(name(r"C:\work\app", false).as_deref(), Some(r"C:\work\app"));
        assert_eq!(parent("/srv/app/", false).as_deref(), Some("/srv"));
        assert_eq!(parent("/srv", false).as_deref(), Some("/"));
        assert_eq!(parent(r"C:\work\app", true).as_deref(), Some(r"C:\work"));
        assert_eq!(parent(r"C:\work", true).as_deref(), Some(r"C:\"));
        assert_eq!(parent("/", false), None);
        for (path, windows) in [("/", false), (r"C:\", true), ("..", false), ("", true)] {
            assert_eq!(name(path, windows), None, "{path}");
        }
    }

    #[test]
    fn the_variables_come_behind_the_command_and_never_from_it() {
        let command = "claude say CLAUDE_CONFIG_DIR=/x please";
        let said = format!("{command} A=1 HOME=/a b/c d E= Z=x=9\n");
        let all = [("A", "1"), ("HOME", "/a b/c d"), ("E", ""), ("Z", "x=9")];
        assert_eq!(variables_after(command, &said).unwrap(), all);
        assert_eq!(variables_after(command, &format!("{command}\n")), Some(vec![]));
        assert_eq!(variables_after("codex", &said), None);
    }

    #[test]
    fn a_link_is_what_it_leads_to() {
        let kind = |answer: Value| kind_of(&answer);
        assert_eq!(kind(json!({"exists": false})), None);
        assert_eq!(kind(json!({"exists": true, "kind": "folder"})), Some(Kind::Folder));
        let link = |to: &str| json!({"exists": true, "kind": "link", "to_kind": to});
        assert_eq!(kind(link("folder")), Some(Kind::Folder));
        assert_eq!(kind(link("missing")), None);
        assert_eq!(kind(link("unknown")), Some(Kind::Other));
    }

    #[test]
    fn an_answer_of_core_becomes_the_end_of_a_program() {
        let said = json!({
            "code": 3, "stdout": BASE64.encode("out"), "stderr": BASE64.encode("why"),
            "timed_out": false, "truncated": false, "ms": 1,
        });
        let program = ended(&said).unwrap();
        assert_eq!((program.code, program.succeeded()), (Some(3), false));
        assert_eq!((program.stdout, program.stderr), (b"out".to_vec(), b"why".to_vec()));
        let mut cut = said;
        cut["truncated"] = json!(true);
        assert!(ended(&cut).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_program_here_gets_its_input_and_ends_in_time() {
        let here = Place::here();
        let run = |argv: &[&str], limit| {
            here.run(&Run {
                argv,
                input: Some(b"hello"),
                env: &[("WHO", "me")],
                limit: Duration::from_millis(limit),
                ..Run::default()
            })
            .unwrap()
        };
        let program = run(&["/bin/sh", "-c", "cat; printf \"$WHO\" >&2; exit 4"], 10_000);
        assert_eq!(program.code, Some(4));
        assert_eq!((program.stdout, program.stderr), (b"hello".to_vec(), b"me".to_vec()));
        for slow in [&["/bin/sleep", "30"][..], &["/bin/sh", "-c", "sleep 30; :"]] {
            let begun = Instant::now();
            let slow = run(slow, 50);
            assert!(slow.timed_out && slow.code.is_none());
            assert!(begun.elapsed() < Duration::from_secs(20));
        }
        let line = "i=0; while [ $i -lt 20000 ]; do echo 0123456789; i=$((i+1)); done; \
                    echo wrong >&2; exit 3";
        let long = run(&["/bin/sh", "-c", line], 60_000);
        assert_eq!((long.code, long.stdout.len()), (Some(3), 220_000));
        assert_eq!(long.failure("sh"), "wrong");
    }
}
