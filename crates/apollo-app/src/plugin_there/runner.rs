//! Runs the script that does the work of plugins on a machine which has only apollo-core. It knows
//! nothing of the client that uses it: that gives the names, and a way to call the core there.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde_json::{json, Value};

const SCRIPT: &str = include_str!("plugins.sh");
/// The same for Windows.
const WINDOWS_SCRIPT: &str = include_str!("plugins.ps1");
const POWERSHELL: [&str; 6] = [
    "powershell.exe",
    "-NoLogo",
    "-NoProfile",
    "-NonInteractive",
    "-ExecutionPolicy",
    "Bypass",
];
/// How long a job may take that only looks at files.
const SHORT: Duration = Duration::from_secs(30);
const GET: Duration = Duration::from_secs(600);
const BUILD: Duration = Duration::from_secs(3600);
/// How long core's answer may take longer than the job.
const ANSWER: Duration = Duration::from_secs(20);
/// The script keeps one byte more, so that a cut can be seen.
pub(crate) const OUTPUT_MAX_BYTES: usize = 64 * 1024;
/// So many runs in one answer: core gives at most 8 MB.
const PAGE: usize = 30;
const TRIES: usize = 20;

/// The terminal in which `follow` runs. Core gives a name to one terminal only.
const FOLLOWER: &str = "apollo-hooks";
/// The label of that terminal, with the version of its script. 0: it isn't ready.
const FOLLOWS: &str = "apollo.hooks";

/// Why core didn't do something, and its short name for that.
pub(crate) struct Refused {
    pub(crate) kind: String,
    pub(crate) error: io::Error,
}

impl From<Refused> for io::Error {
    fn from(refused: Refused) -> Self {
        refused.error
    }
}

/// The core of the machine.
pub(crate) trait Machine {
    fn ask(&self, method: &str, params: Value, limit: Duration) -> Result<Value, Refused>;
}

/// What the client that uses this calls its things.
pub(crate) struct Names {
    /// Its folder in the folder of states, where its plugins keep theirs.
    pub(crate) app: &'static str,
    /// The label of terminals that this client doesn't show, and its value for the follower.
    pub(crate) hidden: (&'static str, &'static str),
}

/// Where things are on the machine, which only that knows.
#[derive(Debug, Clone)]
pub(crate) struct Folders {
    /// The client's own state.
    pub(crate) state: String,
    /// What the script has there, for all clients.
    pub(crate) base: String,
    /// The part of that for this session.
    session: String,
    /// The newest script that a client put there, and its version.
    script: (String, u64),
}

pub(crate) struct Runner<'a, M> {
    pub(crate) machine: &'a M,
    pub(crate) windows: bool,
    pub(crate) names: Names,
}

/// What a job wrote, and its exit code.
pub(crate) struct Done {
    pub(crate) code: Option<i64>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

impl Done {
    fn error(&self) -> String {
        let said = String::from_utf8_lossy(&self.stderr).trim().to_owned();
        match self.code {
            _ if !said.is_empty() => said,
            Some(code) => format!("it failed with exit code {code}"),
            None => "it was ended".to_owned(),
        }
    }

    /// What it printed, or why it failed.
    fn printed(self) -> io::Result<Vec<u8>> {
        if self.code != Some(0) {
            return Err(io::Error::other(self.error()));
        }
        Ok(self.stdout)
    }

    /// The lines of its output, or why it failed.
    fn lines(self) -> io::Result<Vec<String>> {
        let output = self.printed()?;
        let text = String::from_utf8_lossy(&output);
        Ok(text.lines().map(str::to_owned).collect())
    }
}

/// The text of a manifest and where it is, or `None` without one.
pub(crate) type Manifest = Option<(String, String)>;

/// A command of a plugin.
#[derive(serde::Serialize)]
pub(crate) struct Command<'a> {
    pub(crate) id: &'a str,
    /// The name of its folders.
    pub(crate) plugin: String,
    pub(crate) root: &'a str,
    pub(crate) config: String,
    /// What the client wants back with the run.
    pub(crate) about: String,
    pub(crate) argv: &'a [String],
}

impl Command<'_> {
    fn words(&self) -> impl Iterator<Item = &str> {
        let words = [self.plugin.as_str(), self.root, &self.config, &self.about];
        words
            .into_iter()
            .chain(self.argv.iter().map(String::as_str))
    }
}

/// A command that runs for an event.
pub(crate) struct Hook<'a> {
    pub(crate) event: &'static str,
    /// Its place among the hooks of its plugin.
    pub(crate) place: usize,
    pub(crate) command: Command<'a>,
}

impl Hook<'_> {
    /// The end of what is given as `once`. It begins with the event.
    fn name(&self) -> String {
        format!("{}-{}", self.command.plugin, self.place)
    }
}

/// What a start of a hook is for: this event, and this hook of this plugin.
pub(crate) fn once(event: &str, plugin: &str, place: usize) -> String {
    format!("{event}-{plugin}-{place}")
}

/// A command that was started. The script counts them.
pub(crate) struct Started {
    pub(crate) number: u64,
    pub(crate) since_ms: u64,
    /// Too many run: it was only noted.
    pub(crate) refused: bool,
}

/// Why a command didn't start.
#[derive(Debug)]
pub(crate) enum NotStarted {
    /// It never will.
    Failed(io::Error),
    /// Nobody can say whether it did. The next start with the same words will.
    Unknown(io::Error),
}

/// How a command is or was.
#[derive(Debug, PartialEq)]
pub(crate) enum End {
    Running,
    Code(i64),
    /// The machine went down, or somebody ended it.
    Lost,
    /// Too many ran, so it never did.
    Refused,
}

pub(crate) struct Run {
    pub(crate) number: u64,
    pub(crate) about: String,
    pub(crate) started_ms: u64,
    pub(crate) ended_ms: Option<u64>,
    pub(crate) end: End,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

pub(crate) fn unreadable() -> io::Error {
    io::Error::other("the answer of the machine is not readable")
}

impl<M: Machine> Runner<'_, M> {
    fn script(&self) -> &'static str {
        if self.windows {
            WINDOWS_SCRIPT
        } else {
            SCRIPT
        }
    }

    fn job(
        &self,
        job: &str,
        args: &[&str],
        env: &[(String, String)],
        input: Option<&str>,
        limit: Duration,
    ) -> io::Result<Done> {
        let mut words = vec![self.names.app, job];
        words.extend(args);
        let mut variables: BTreeMap<&str, &str> = env
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        variables.insert("APOLLO_SCRIPT", self.script());
        let in_json;
        let argv = if self.windows {
            // PowerShell reads what follows `-Command` as code.
            in_json = json!(words).to_string();
            variables.insert("APOLLO_ARGS", &in_json);
            let run = "& ([scriptblock]::Create($env:APOLLO_SCRIPT))";
            [&POWERSHELL[..], &["-Command", run]].concat()
        } else {
            let run = "eval \"$APOLLO_SCRIPT\"";
            [&["/bin/sh", "-c", run, "apollo-plugins"], &words[..]].concat()
        };
        let mut params = json!({
            "argv": argv,
            "env": variables,
            // What `start` starts goes on.
            "keep_background": true,
            "timeout": limit.as_secs(),
        });
        if let Some(input) = input {
            params["input"] = json!(BASE64.encode(input));
        }
        let answer = self.machine.ask("machine.exec", params, limit + ANSWER)?;
        if answer["truncated"] == true {
            return Err(io::Error::other("the machine wrote too much"));
        }
        let bytes = |name: &str| {
            BASE64
                .decode(answer[name].as_str().unwrap_or_default())
                .map_err(io::Error::other)
        };
        Ok(Done {
            code: answer["code"].as_i64(),
            stdout: bytes("stdout")?,
            stderr: bytes("stderr")?,
        })
    }

    /// Reads manifests, each given by its path or its folder.
    pub(crate) fn manifests(&self, paths: &[&str]) -> io::Result<(Folders, Vec<Manifest>)> {
        let output = self.job("manifests", paths, &[], None, SHORT)?.printed()?;
        let mut answer = Answer(&output);
        let mut line = || answer.line().ok_or_else(unreadable);
        let folders = Folders {
            state: line()?,
            base: line()?,
            session: line()?,
            script: (line()?, line()?.parse().map_err(|_| unreadable())?),
        };
        let manifests = paths.iter().map(|_| {
            let path = answer.line().ok_or_else(unreadable)?;
            let size = answer.line().ok_or_else(unreadable)?;
            let Ok(size) = size.parse() else {
                return Ok(None);
            };
            let text = answer.bytes(size).ok_or_else(unreadable)?;
            Ok(Some((path, String::from_utf8_lossy(text).into_owned())))
        });
        let manifests = manifests.collect::<io::Result<_>>()?;
        Ok((folders, manifests))
    }

    /// Starts a command, which goes on without this process. `once` says what for: a second start
    /// with the same words starts nothing and gives the first one. They can be in a file name.
    pub(crate) fn start(
        &self,
        once: &str,
        command: &Command<'_>,
        env: &[(String, String)],
    ) -> Result<Started, NotStarted> {
        let args: Vec<_> = std::iter::once(once).chain(command.words()).collect();
        let start = || self.job("start", &args, env, None, SHORT);
        // When an answer got lost, the second try says what became of the first one.
        let done = start().or_else(|_| start()).map_err(NotStarted::Unknown)?;
        done.lines()
            .and_then(|lines| Self::started(&lines))
            .map_err(NotStarted::Failed)
    }

    fn started(lines: &[String]) -> io::Result<Started> {
        let words: Vec<_> = lines
            .first()
            .map(|line| line.split(' ').collect())
            .unwrap_or_default();
        let [word, number, since] = words[..] else {
            return Err(unreadable());
        };
        Ok(Started {
            number: number.parse().map_err(|_| unreadable())?,
            since_ms: seconds(since).ok_or_else(unreadable)?,
            refused: word == "limit",
        })
    }

    /// The last runs, or those of the plugin whose folders have this name, the oldest first.
    pub(crate) fn runs(&self, plugin: Option<&str>, limit: usize) -> io::Result<Vec<Run>> {
        let mut runs = Vec::new();
        let mut before = u64::from(u32::MAX);
        while runs.len() < limit {
            let most = PAGE.min(limit - runs.len());
            let (from, count) = (before.to_string(), most.to_string());
            let mut args = vec![from.as_str(), count.as_str()];
            args.extend(plugin);
            let output = self.job("logs", &args, &[], None, SHORT)?.printed()?;
            let mut answer = Answer(&output);
            let mut read = 0;
            while let Some(run) = answer.run() {
                before = before.min(run.number);
                runs.push(run);
                read += 1;
            }
            if read < most {
                break;
            }
        }
        runs.reverse();
        Ok(runs)
    }

    /// Gets a repository into a new folder below `plugins`. Gives that and the commit.
    pub(crate) fn get(
        &self,
        plugins: &str,
        url: &str,
        reference: &str,
    ) -> io::Result<(String, String)> {
        let lines = self
            .job("get", &[plugins, url, reference], &[], None, GET)?
            .lines()
            .map_err(|error| io::Error::other(format!("git failed: {error}")))?;
        match &lines[..] {
            [folder, commit] => Ok((folder.clone(), commit.clone())),
            _ => Err(unreadable()),
        }
    }

    /// Moves what `get` made to where plugins stay. Gives the folder of the installation, with the
    /// repository in `checkout`.
    pub(crate) fn place(&self, plugins: &str, name: &str, checkout: &str) -> io::Result<String> {
        let args = [plugins, name, checkout];
        let lines = self.job("place", &args, &[], None, SHORT)?.lines()?;
        lines.into_iter().next().ok_or_else(unreadable)
    }

    /// Nobody works at this installation any more.
    pub(crate) fn built(&self, installation: &str) -> io::Result<()> {
        self.job("built", &[installation], &[], None, SHORT)?
            .printed()
            .map(drop)
    }

    /// Removes what `get` or `place` made.
    pub(crate) fn remove(&self, folder: &str) -> io::Result<()> {
        self.job("drop", &[folder], &[], None, SHORT)?
            .printed()
            .map(drop)
    }

    pub(crate) fn build(&self, folder: &str, command: &[String]) -> io::Result<Done> {
        let mut args = vec![folder];
        args.extend(command.iter().map(String::as_str));
        self.job("build", &args, &[], None, BUILD)
    }

    /// Removes installed files that nothing uses. `used` has folders that are in use.
    pub(crate) fn clean(&self, plugins: &str, used: &[&str]) -> io::Result<()> {
        let args = [&[plugins], used].concat();
        self.job("clean", &args, &[], None, SHORT)?
            .printed()
            .map(drop)
    }

    /// These hooks, each with its event, as the script reads them.
    pub(crate) fn table(&self, hooks: &[Hook<'_>]) -> String {
        if hooks.is_empty() {
            String::new()
        } else if self.windows {
            table_for_powershell(hooks)
        } else {
            table_for_sh(hooks)
        }
    }

    /// Lets the script run the hooks in this table while no client does, or ends it when there are
    /// none. `now` reads the plugins anew, for the table as it is then: somebody else can have
    /// written a newer one.
    pub(crate) fn follow(
        &self,
        folders: &Folders,
        mut table: String,
        mut now: impl FnMut() -> io::Result<String>,
    ) -> io::Result<()> {
        let path = if self.windows {
            format!("{}\\hooks", folders.session)
        } else {
            format!("{}/hooks", folders.session)
        };
        let mut tries = 0;
        loop {
            let there = self.text(&path)?;
            if there.as_deref().unwrap_or_default() == table {
                break;
            }
            table = now()?;
            if there.as_deref().unwrap_or_default() == table {
                break;
            }
            let mut write = json!({"path": path, "data": BASE64.encode(&table)});
            match &there {
                Some(there) => write["replaces"] = json!(BASE64.encode(there)),
                None => write["create"] = json!(true),
            }
            match self.machine.ask("file.write", write, SHORT) {
                Ok(_) => break,
                Err(refused) if refused.kind == "conflict" && tries < TRIES => tries += 1,
                Err(refused) => return Err(refused.into()),
            }
        }
        self.keep_follower(folders, !table.is_empty())
    }

    /// What a file has, or `None` without one.
    fn text(&self, path: &str) -> io::Result<Option<String>> {
        match self
            .machine
            .ask("file.read", json!({"path": path}), SHORT)
        {
            Ok(file) => Ok(Some(file["text"].as_str().unwrap_or_default().to_owned())),
            Err(refused) if refused.kind == "not_found" => Ok(None),
            Err(refused) => Err(refused.into()),
        }
    }

    /// Starts the terminal in which the script runs hooks, or ends it. One with a newer script
    /// stays.
    fn keep_follower(&self, folders: &Folders, wanted: bool) -> io::Result<()> {
        let (hidden, helps) = self.names.hidden;
        let (script, version) = &folders.script;
        // Somebody else can be at the same.
        for round in 0..TRIES {
            let running = self.follower()?;
            let good = matches!(&running, Some((_, runs)) if runs.is_some_and(|runs| runs >= *version));
            if good == wanted && (wanted || running.is_none()) {
                return Ok(());
            }
            if let Some((terminal, version)) = &running {
                // Somebody is about to make it ready, or died before.
                if !(wanted && *version == Some(0) && round < TRIES / 2) {
                    self.end(terminal)?;
                }
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            let words = [script.as_str(), self.names.app, "follow"];
            let argv = if self.windows {
                json!([&POWERSHELL[..], &["-File"], &words].concat())
            } else {
                json!([&["/bin/sh"][..], &words].concat())
            };
            let run = json!({
                "argv": argv,
                "literal": true,
                "name": FOLLOWER,
                "keep": true,
                "rm": true,
                "no_parent": true,
                "no_notify": true,
                "history_mb": 0.1,
                "labels": {hidden: helps, FOLLOWS: "0"},
            });
            let record = match self.machine.ask("terminal.run", run, SHORT) {
                Ok(record) => record,
                // Another process was faster, or the one that was ended still has the name.
                Err(refused) if refused.kind == "name_taken" => {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
                Err(refused) => return Err(refused.into()),
            };
            let terminal = &record["address"];
            // Core starts it again after a loss. Without that it isn't ready.
            let again = json!({"terminal": terminal, "argv": argv, "how": "direct"});
            let ready = json!({"terminal": terminal, "labels": {FOLLOWS: version.to_string()}});
            let made_ready = self
                .machine
                .ask("terminal.resume", again, SHORT)
                .and_then(|_| self.machine.ask("terminal.label", ready, SHORT));
            match made_ready {
                Ok(_) => return Ok(()),
                // Somebody ended it.
                Err(refused) if matches!(refused.kind.as_str(), "not_found" | "finished") => {}
                Err(refused) => return Err(refused.into()),
            }
        }
        Err(io::Error::other("others keep changing who runs hooks"))
    }

    /// The terminal where the script should run hooks, and the version of the one that does so.
    fn follower(&self) -> io::Result<Option<(String, Option<u64>)>> {
        let which = json!({"terminal": FOLLOWER});
        let record = match self.machine.ask("terminal.get", which, SHORT) {
            Ok(record) if record["labels"][FOLLOWS].is_string() => record,
            Err(refused) if refused.kind != "not_found" => return Err(refused.into()),
            _ => return Ok(None),
        };
        let Some(terminal) = record["address"].as_str().filter(|_| record["state"] == "live")
        else {
            return Ok(None);
        };
        // Core starts a shell in place of a program that died twice in a short time.
        let front = &record["foreground"];
        let words = front["argv"].as_array();
        let is_shell = front["pid"] == record["pid"]
            && words.is_some_and(|words| !words.iter().any(|word| word == "follow"));
        let version = record["labels"][FOLLOWS].as_str();
        let version = version.and_then(|version| version.parse().ok());
        let runs = record["pid"].is_u64() && !is_shell;
        Ok(Some((terminal.to_owned(), version.filter(|_| runs))))
    }

    fn end(&self, terminal: &str) -> io::Result<()> {
        let which = json!({"terminal": terminal});
        match self.machine.ask("terminal.kill", which, SHORT) {
            Err(refused) if !matches!(refused.kind.as_str(), "not_found" | "finished") => {
                Err(refused.into())
            }
            _ => Ok(()),
        }
    }
}

fn table_for_sh(hooks: &[Hook<'_>]) -> String {
    let mut table = String::from("hooks() {\n");
    for hook in hooks {
        let words: Vec<_> = hook.command.words().map(quoted).collect();
        // One that can't start ends only its own shell.
        let _ = writeln!(
            table,
            "    [ \"$1\" != {} ] || (export APOLLO_PLUGIN_ID={}; start \"$once\"{} {})",
            hook.event,
            quoted(hook.command.id),
            quoted(&format!("-{}", hook.name())),
            words.join(" ")
        );
    }
    table + "}\n"
}

fn table_for_powershell(hooks: &[Hook<'_>]) -> String {
    let mut table: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    for hook in hooks {
        let mut command = json!(hook.command);
        command["name"] = json!(hook.name());
        table.entry(hook.event).or_default().push(command);
    }
    json!(table).to_string()
}

/// A word for `sh` as it is.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

fn seconds(text: &str) -> Option<u64> {
    text.parse::<u64>().ok().map(|seconds| seconds * 1000)
}

/// The output of a job: lines, and texts whose size a line gave.
struct Answer<'a>(&'a [u8]);

impl<'a> Answer<'a> {
    fn line(&mut self) -> Option<String> {
        let end = self.0.iter().position(|byte| *byte == b'\n')?;
        let line = String::from_utf8_lossy(&self.0[..end]).into_owned();
        self.0 = &self.0[end + 1..];
        Some(line)
    }

    fn bytes(&mut self, size: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(size)?;
        self.0 = rest;
        Some(bytes)
    }

    fn output(&mut self, size: &str) -> Option<String> {
        let bytes = self.bytes(size.parse().ok()?)?;
        let kept = &bytes[..bytes.len().min(OUTPUT_MAX_BYTES)];
        let mut text = String::from_utf8_lossy(kept).into_owned();
        if bytes.len() > OUTPUT_MAX_BYTES {
            let _ = write!(
                text,
                "\n[apollo truncated plugin output after {OUTPUT_MAX_BYTES} bytes]"
            );
        }
        Some(text)
    }

    fn run(&mut self) -> Option<Run> {
        let line = self.line()?;
        let words: Vec<_> = line.split(' ').collect();
        let [number, started, ended, code, out, err] = words[..] else {
            return None;
        };
        let about = self.line()?;
        let (stdout, stderr) = (self.output(out)?, self.output(err)?);
        Some(Run {
            number: number.parse().ok()?,
            about,
            started_ms: seconds(started).unwrap_or(0),
            ended_ms: seconds(ended),
            end: match code {
                "-" => End::Running,
                "limit" => End::Refused,
                code => code.parse().map_or(End::Lost, End::Code),
            },
            stdout,
            stderr,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scripts_have_the_same_limits() {
        for (name, value) in [
            ("MOST", crate::plugin_runs::MAX_IN_FLIGHT),
            ("KEPT", crate::plugin_runs::KEPT),
            ("OUTPUT", OUTPUT_MAX_BYTES + 1),
        ] {
            let line = format!("\n{name}={value}\n");
            assert!(SCRIPT.contains(&line), "{line}");
            let line = format!("\n${name} = {value}\n");
            assert!(WINDOWS_SCRIPT.contains(&line), "{line}");
        }
    }

    /// Older and newer clients use one machine, so what differs has another number.
    #[test]
    fn a_changed_script_has_a_new_version() {
        let sum = |text: &str| {
            text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| {
                (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            })
        };
        let known = (1, 0x17b6b579dc0a34b1, 0x269d56e578ce70);
        for script in [SCRIPT, WINDOWS_SCRIPT] {
            let version = script.lines().find(|line| line.contains("VERSION") && line.contains('='));
            assert!(version.unwrap().ends_with(&known.0.to_string()));
        }
        let now = (known.0, sum(SCRIPT), sum(WINDOWS_SCRIPT));
        assert_eq!(now, known, "count VERSION up in both once a release has this one");
    }

    #[test]
    fn a_word_reaches_the_shell_as_it_is() {
        assert_eq!(quoted("a b"), "'a b'");
        assert_eq!(quoted("it's $HOME"), r"'it'\''s $HOME'");
    }

    #[cfg(unix)]
    #[test]
    fn the_table_starts_each_hook_with_its_own_words() {
        let argv = ["it's".to_owned(), "$HOME `x`".to_owned()];
        let hook = |event, id| Hook {
            event,
            place: 2,
            command: Command {
                id,
                plugin: id.to_owned(),
                root: "/a b",
                config: "/c".to_owned(),
                about: "{\"n\":1}".to_owned(),
                argv: &argv,
            },
        };
        let hooks = [
            hook("pane.exited", "a"),
            hook("x", "b"),
            hook("pane.exited", "c"),
        ];
        let table = table_for_sh(&hooks);
        let script = format!(
            "start() {{ printf '%s|' \"$APOLLO_PLUGIN_ID\" \"$@\"; exit 1; }}\n{table}once=e1; hooks pane.exited"
        );
        let ran = std::process::Command::new("sh")
            .args(["-c", &script])
            .output()
            .unwrap();
        let words = |id: &str| format!("{id}|{}|{id}|/a b|/c|{{\"n\":1}}|it's|$HOME `x`|", once("e1", id, 2));
        assert_eq!(
            String::from_utf8_lossy(&ran.stdout),
            words("a") + &words("c")
        );
        let table: Value = serde_json::from_str(&table_for_powershell(&hooks)).unwrap();
        assert_eq!(table["pane.exited"][1]["id"], "c");
        assert_eq!(table["pane.exited"][1]["name"], "c-2");
        assert_eq!(table["x"][0]["argv"], json!(argv));
    }

    #[test]
    fn runs_are_read_with_what_they_wrote() {
        let text = "7 100 101 3 4 2\na\nab\ncno6 90 - - 0 0\nb\n5 80 - lost 0 0\nc\n";
        let mut answer = Answer(text.as_bytes());
        let run = answer.run().unwrap();
        assert_eq!((run.number, run.about.as_str()), (7, "a"));
        assert_eq!((run.started_ms, run.ended_ms), (100_000, Some(101_000)));
        assert_eq!(run.end, End::Code(3));
        assert_eq!((run.stdout.as_str(), run.stderr.as_str()), ("ab\nc", "no"));
        assert_eq!(answer.run().unwrap().end, End::Running);
        assert_eq!(answer.run().unwrap().end, End::Lost);
        assert!(answer.run().is_none());
    }
}

#[cfg(test)]
#[path = "runner/script_tests.rs"]
mod script_tests;
