//! Where the state code works: this computer, or another machine that core reaches.
//!
//! Everything that touches files, programs or paths of that machine goes through here. A path of
//! another machine is never opened or tested on this computer, also when it exists here.
//!
//! `run`, `read_text`, `stat` and `make_folder` can take a trip to the other machine, so they are
//! never called on the thread that draws. The path verbs only look at the text of a path.
// Until the state code uses all of it.
#![allow(dead_code)]

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde_json::{json, Value};

use crate::core::Core;

/// How long core's answer may take longer than the program it runs.
const ANSWER: Duration = Duration::from_secs(10);
const LOOK_EVERY: Duration = Duration::from_millis(5);
const MAKE_FOLDER: Duration = Duration::from_secs(10);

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
    /// Without it: the home folder.
    pub(crate) cwd: Option<&'a Path>,
    /// On top of the variables that programs get there.
    pub(crate) env: &'a [(&'a str, &'a str)],
    pub(crate) input: Option<&'a [u8]>,
    /// After this time it is ended.
    pub(crate) limit: Duration,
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
}

/// What a path leads to; links are followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Folder,
    Other,
}

#[derive(Clone)]
pub(crate) enum Place {
    /// This computer.
    Here(Facts),
    /// The machine that core knows as `on`, by its id: a name can change.
    There {
        core: Arc<Core>,
        on: String,
        facts: Facts,
    },
}

static PLACE: OnceLock<Place> = OnceLock::new();

/// The place of this process. It is this computer unless [`work_at`] said otherwise before.
pub(crate) fn place() -> &'static Place {
    PLACE.get_or_init(Place::here)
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

    /// Runs a program to its end. An error means that it did not start or that core can't tell.
    pub(crate) fn run(&self, run: &Run<'_>) -> io::Result<Ended> {
        match self {
            Self::Here(facts) => run_here(run, facts),
            Self::There { core, on, .. } => run_there(core, on, run),
        }
    }

    /// The text of a file. `NotFound` when it isn't there, `InvalidData` when it is no text.
    pub(crate) fn read_text(&self, path: &Path) -> io::Result<String> {
        match self {
            Self::Here(_) => std::fs::read_to_string(path),
            Self::There { core, on, .. } => {
                let answer = core
                    .call("file.read", json!({"on": on, "path": text(path)}))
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
            Self::There { core, on, .. } => {
                let answer = core.call("file.stat", json!({"on": on, "path": text(path)}))?;
                Ok(kind_of(&answer))
            }
        }
    }

    /// Makes a folder and those above it. It may be there already.
    pub(crate) fn make_folder(&self, path: &Path) -> io::Result<()> {
        let Self::There { facts, .. } = self else {
            return std::fs::create_dir_all(path);
        };
        let path = text(path);
        // PowerShell takes the path from a variable, so nothing in it is read as a command.
        let windows = [
            "powershell.exe",
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$null = [System.IO.Directory]::CreateDirectory($env:APOLLO_FOLDER)",
        ];
        let unix = ["mkdir", "-p", "--", path.as_str()];
        let ended = self.run(&Run {
            argv: if facts.is_windows() { &windows } else { &unix },
            env: &[("APOLLO_FOLDER", path.as_str())],
            limit: MAKE_FOLDER,
            ..Run::default()
        })?;
        if ended.succeeded() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&ended.stderr);
        Err(io::Error::other(format!(
            "could not make the folder {path}: {}",
            said.trim()
        )))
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

fn run_there(core: &Core, on: &str, run: &Run<'_>) -> io::Result<Ended> {
    let env: std::collections::BTreeMap<_, _> = run.env.iter().copied().collect();
    let mut params = json!({
        "on": on,
        "argv": run.argv,
        "env": env,
        "timeout": run.limit.as_secs().clamp(1, 3600),
    });
    if let Some(cwd) = run.cwd {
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

fn run_here(run: &Run<'_>, facts: &Facts) -> io::Result<Ended> {
    let (program, args) = run
        .argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no program to run"))?;
    let mut child = crate::noninteractive_process::command(program)
        .args(args)
        .current_dir(run.cwd.unwrap_or(&facts.home))
        .envs(run.env.iter().copied())
        .stdin(if run.input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    std::thread::scope(|scope| {
        scope.spawn(|| {
            if let (Some(mut stdin), Some(input)) = (stdin, run.input) {
                // A program may end without reading all of it.
                let _ = stdin.write_all(input);
            }
        });
        let stdout = scope.spawn(|| read_all(stdout));
        let stderr = scope.spawn(|| read_all(stderr));
        let end = Instant::now() + run.limit;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if Instant::now() >= end {
                child.kill()?;
                child.wait()?;
                break None;
            }
            std::thread::sleep(LOOK_EVERY);
        };
        Ok(Ended {
            code: status.and_then(|status| status.code()),
            stdout: stdout.join().unwrap_or_else(|_| Ok(Vec::new()))?,
            stderr: stderr.join().unwrap_or_else(|_| Ok(Vec::new()))?,
            timed_out: status.is_none(),
        })
    })
}

fn read_all(pipe: Option<impl io::Read>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        pipe.read_to_end(&mut bytes)?;
    }
    Ok(bytes)
}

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
        for (path, windows) in [("/", false), (r"C:\", true), ("..", false), ("", true)] {
            assert_eq!(name(path, windows), None, "{path}");
        }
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
        let slow = run(&["/bin/sleep", "30"], 50);
        assert!(slow.timed_out && slow.code.is_none());
    }
}
