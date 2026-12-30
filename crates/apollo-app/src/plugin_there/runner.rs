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
    fn call(&self, method: &str, params: Value, limit: Duration) -> Result<Value, Refused>;
}

/// What the client that uses this calls its things.
pub(crate) struct Names {
    /// Its folder in the folder of states.
    pub(crate) app: &'static str,
    /// The terminal in which `follow` runs. Core gives a name to one terminal only.
    pub(crate) follower: &'static str,
    /// The label of that terminal, and its value.
    pub(crate) helps: (&'static str, &'static str),
    /// The label that says which hooks and which script it has.
    pub(crate) hooks: &'static str,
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

    fn output(self) -> io::Result<Vec<u8>> {
        if self.code != Some(0) {
            return Err(io::Error::other(self.error()));
        }
        Ok(self.stdout)
    }

    /// The lines of its output, or why it failed.
    fn lines(self) -> io::Result<Vec<String>> {
        let output = self.output()?;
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

/// A command that was started. Core counts them.
pub(crate) struct Started {
    pub(crate) number: u64,
    pub(crate) since_ms: u64,
    /// Too many run: it was only noted.
    pub(crate) refused: bool,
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
        let answer = self.machine.call("machine.exec", params, limit + ANSWER)?;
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

    /// Reads manifests, each given by its path or its folder. Also gives the folder of the state
    /// there, which only that machine knows.
    pub(crate) fn manifests(&self, paths: &[&str]) -> io::Result<(String, Vec<Manifest>)> {
        let output = self.job("manifests", paths, &[], None, SHORT)?.output()?;
        let mut answer = Answer(&output);
        let state = answer.line().ok_or_else(unreadable)?;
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
        Ok((state, manifests))
    }

    /// Starts a command, which goes on without this process.
    pub(crate) fn start(
        &self,
        command: &Command<'_>,
        env: &[(String, String)],
    ) -> io::Result<Started> {
        let args: Vec<_> = command.words().collect();
        let lines = self.job("start", &args, env, None, SHORT)?.lines()?;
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
            let output = self.job("logs", &args, &[], None, SHORT)?.output()?;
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
            .output()
            .map(drop)
    }

    /// Removes what `get` or `place` made.
    pub(crate) fn remove(&self, folder: &str) -> io::Result<()> {
        self.job("drop", &[folder], &[], None, SHORT)?
            .output()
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
            .output()
            .map(drop)
    }

    /// Lets the script run these hooks, each with its event, while no client does, or ends it when
    /// there are none. `running` is the terminal where it does so, with the label [`Names::hooks`].
    pub(crate) fn follow(
        &self,
        hooks: &[(&str, Command<'_>)],
        running: Option<(String, String)>,
    ) -> io::Result<()> {
        if hooks.is_empty() {
            if let Some((terminal, _)) = &running {
                self.job("no-hooks", &[], &[], None, SHORT)?.output()?;
                self.end(terminal)?;
            }
            return Ok(());
        }
        let table = if self.windows {
            table_for_powershell(hooks)
        } else {
            table_for_sh(hooks)
        };
        let script = hash(self.script());
        let hooks = format!("{script}-{}", hash(&table));
        if running.as_ref().is_some_and(|(_, has)| *has == hooks) {
            return Ok(());
        }
        let lines = self
            .job("hooks", &[], &[], Some(&table), SHORT)?
            .lines()?;
        let program = lines.first().ok_or_else(unreadable)?;
        if let Some((terminal, has)) = &running {
            // The hooks are read anew for each event.
            if has.starts_with(&script) {
                let label = json!({"terminal": terminal, "labels": {self.names.hooks: hooks}});
                self.machine.call("terminal.label", label, SHORT)?;
                return Ok(());
            }
            self.end(terminal)?;
        }
        let words = [program, self.names.app, "follow"];
        let argv = if self.windows {
            [&POWERSHELL[..], &["-File"], &words].concat()
        } else {
            [&["/bin/sh"][..], &words].concat()
        };
        let argv = json!(argv);
        let run = json!({
            "argv": argv,
            "literal": true,
            "name": self.names.follower,
            "keep": true,
            "rm": true,
            "no_parent": true,
            "no_notify": true,
            "history_mb": 0.1,
            "labels": {self.names.helps.0: self.names.helps.1, self.names.hooks: hooks},
        });
        // The one that was ended can have the name a little longer.
        let mut tries = if running.is_some() { 20 } else { 0 };
        let record = loop {
            match self.machine.call("terminal.run", run.clone(), SHORT) {
                Ok(record) => break record,
                Err(refused) if refused.kind == "name_taken" && tries > 0 => {
                    tries -= 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                // Another process was faster.
                Err(refused) if refused.kind == "name_taken" => return Ok(()),
                Err(refused) => return Err(refused.into()),
            }
        };
        // Core starts it again after a loss.
        let again = json!({"terminal": record["address"], "argv": argv, "how": "direct"});
        self.machine.call("terminal.resume", again, SHORT)?;
        Ok(())
    }

    /// The terminal where the script runs hooks, for [`Self::follow`].
    pub(crate) fn follower(&self) -> io::Result<Option<(String, String)>> {
        let (label, value) = self.names.helps;
        let which = json!({"labels": {label: value}});
        let list = self.machine.call("terminal.list", which, SHORT)?;
        let running = &list["terminals"][0];
        Ok(running["address"].as_str().map(|terminal| {
            let hooks = running["labels"][self.names.hooks].as_str();
            (terminal.to_owned(), hooks.unwrap_or_default().to_owned())
        }))
    }

    fn end(&self, terminal: &str) -> io::Result<()> {
        let which = json!({"terminal": terminal});
        match self.machine.call("terminal.kill", which, SHORT) {
            Err(refused) if !matches!(refused.kind.as_str(), "not_found" | "finished") => {
                Err(refused.into())
            }
            _ => Ok(()),
        }
    }
}

/// A short name for a text, the same in every version of a client.
fn hash(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn table_for_sh(hooks: &[(&str, Command<'_>)]) -> String {
    let mut table = String::from("hooks() {\n");
    for (event, hook) in hooks {
        let words: Vec<_> = hook.words().map(quoted).collect();
        let _ = writeln!(
            table,
            "    [ \"$1\" != {event} ] || {{ export APOLLO_PLUGIN_ID={}; start {}; }}",
            quoted(hook.id),
            words.join(" ")
        );
    }
    table + "}\n"
}

fn table_for_powershell(hooks: &[(&str, Command<'_>)]) -> String {
    let mut table: BTreeMap<&str, Vec<&Command>> = BTreeMap::new();
    for (event, hook) in hooks {
        table.entry(event).or_default().push(hook);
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

    #[test]
    fn a_word_reaches_the_shell_as_it_is() {
        assert_eq!(quoted("a b"), "'a b'");
        assert_eq!(quoted("it's $HOME"), r"'it'\''s $HOME'");
    }

    #[cfg(unix)]
    #[test]
    fn the_table_starts_each_hook_with_its_own_words() {
        let argv = ["it's".to_owned(), "$HOME `x`".to_owned()];
        let hook = |event, id| {
            let command = Command {
                id,
                plugin: id.to_owned(),
                root: "/a b",
                config: "/c".to_owned(),
                about: "{\"n\":1}".to_owned(),
                argv: &argv,
            };
            (event, command)
        };
        let hooks = [
            hook("pane.exited", "a"),
            hook("x", "b"),
            hook("pane.exited", "c"),
        ];
        let table = table_for_sh(&hooks);
        let script = format!(
            "start() {{ printf '%s|' \"$APOLLO_PLUGIN_ID\" \"$@\"; }}\n{table}hooks pane.exited"
        );
        let ran = std::process::Command::new("sh")
            .args(["-c", &script])
            .output()
            .unwrap();
        let words = |id: &str| format!("{id}|{id}|/a b|/c|{{\"n\":1}}|it's|$HOME `x`|");
        assert_eq!(
            String::from_utf8_lossy(&ran.stdout),
            words("a") + &words("c")
        );
        let table: Value = serde_json::from_str(&table_for_powershell(&hooks)).unwrap();
        assert_eq!(table["pane.exited"][1]["id"], "c");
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
