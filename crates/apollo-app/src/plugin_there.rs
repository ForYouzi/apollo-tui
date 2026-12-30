//! Plugins of another machine. They live there and their commands run there, though only
//! apollo-core is there and no Apollo: a script that this program brings along does the rest. Its
//! short jobs run with `machine.exec`, one trip each. One job, `follow`, runs in a terminal of core
//! and starts hooks while no helper of Apollo is connected.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde_json::json;

use crate::api::schema::{
    InstalledPluginInfo, PluginCommandLogInfo, PluginCommandStatus, PluginPlatform,
};
use crate::core::{Core, CoreError};
use crate::place::{Facts, Place};

const SCRIPT: &str = include_str!("plugin_there/plugins.sh");
/// The same for Windows.
const WINDOWS_SCRIPT: &str = include_str!("plugin_there/plugins.ps1");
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
const OUTPUT_MAX_BYTES: usize = 64 * 1024;
/// So many runs in one answer: core gives at most 8 MB.
const PAGE: usize = 30;

/// Core gives a name to one terminal only.
const FOLLOWER: &str = "tui-plugin-hooks";
/// What a terminal that follows has as `tui.helper`.
pub(crate) const FOLLOWS: &str = "plugins";
/// Which hooks and which script the follower has.
pub(crate) const HOOKS_LABEL: &str = "tui.plugin-hooks";
/// The event of hooks that run when core starts.
const STARTUP: &str = "startup";

/// The machine of this process, if it is another one.
#[derive(Clone)]
pub(crate) struct There {
    core: Arc<Core>,
    facts: Facts,
}

/// The folder of the state there, which only that machine knows.
static STATE: OnceLock<String> = OnceLock::new();

/// The machine whose plugins this process works with, unless it is this computer.
pub(crate) fn there() -> Option<There> {
    crate::core::machines::elsewhere()?;
    // It is known once there is a connection.
    crate::core::connect().ok()?;
    match crate::place::place() {
        Place::There { core, facts } => Some(There {
            core: core.clone(),
            facts: facts.clone(),
        }),
        Place::Here(_) => None,
    }
}

/// What a job wrote, and its exit code.
struct Done {
    code: Option<i64>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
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

    /// The lines of its output, or why it failed.
    fn lines(self) -> io::Result<Vec<String>> {
        if self.code != Some(0) {
            return Err(io::Error::other(self.error()));
        }
        let text = String::from_utf8_lossy(&self.stdout);
        Ok(text.lines().map(str::to_owned).collect())
    }
}

/// A command of a plugin to start.
pub(crate) struct Start<'a> {
    pub(crate) plugin: &'a InstalledPluginInfo,
    pub(crate) log: PluginCommandLogInfo,
    pub(crate) env: Vec<(String, String)>,
}

/// How a command that built a plugin ended.
pub(crate) struct Built {
    pub(crate) code: Option<i64>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

/// The text of a manifest and where it is, or `None` without one.
pub(crate) type Manifest = Option<(String, String)>;

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn unreadable() -> io::Error {
    io::Error::other("the answer of the machine is not readable")
}

impl There {
    fn place(&self) -> Place {
        Place::There {
            core: self.core.clone(),
            facts: self.facts.clone(),
        }
    }

    pub(crate) fn platform(&self) -> PluginPlatform {
        match self.facts.os.as_str() {
            "macos" => PluginPlatform::Macos,
            "windows" => PluginPlatform::Windows,
            _ => PluginPlatform::Linux,
        }
    }

    fn script(&self) -> &'static str {
        if self.facts.is_windows() {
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
        let app = crate::config::app_dir_name();
        let mut words = vec![app, job];
        words.extend(args);
        let mut variables: BTreeMap<&str, &str> = env
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        variables.insert("APOLLO_SCRIPT", self.script());
        let in_json;
        let argv = if self.facts.is_windows() {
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
        let answer = self.core.call_for("machine.exec", params, limit + ANSWER)?;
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

    /// The folder of Apollo's settings.
    pub(crate) fn config_dir(&self) -> PathBuf {
        let app = crate::config::app_dir_name();
        self.place().join(&self.facts.config_home, app)
    }

    /// The folder of Apollo's state.
    pub(crate) fn state_dir(&self) -> PathBuf {
        match STATE.get() {
            Some(state) => PathBuf::from(state),
            None => {
                if let Err(error) = self.manifests(&[]) {
                    tracing::debug!(
                        "the state folder is a guess: {}",
                        crate::logging::known(&error)
                    );
                }
                STATE.get().map_or_else(
                    || {
                        let app = format!(".local/state/{}", crate::config::app_dir_name());
                        self.place().join(&self.facts.home, &app)
                    },
                    PathBuf::from,
                )
            }
        }
    }

    /// What plugins there get as `APOLLO_BIN_PATH`: it only says that Apollo isn't there.
    pub(crate) fn stand_in(&self) -> PathBuf {
        let name = if self.facts.is_windows() {
            "plugin-bin/apollo.cmd"
        } else {
            "plugin-bin/apollo"
        };
        self.place().join(&self.state_dir(), name)
    }

    /// Reads manifests, each given by its path or its folder.
    pub(crate) fn manifests(&self, paths: &[&str]) -> io::Result<Vec<Manifest>> {
        let done = self.job("manifests", paths, &[], None, SHORT)?;
        if done.code != Some(0) {
            return Err(io::Error::other(done.error()));
        }
        let mut answer = Answer(&done.stdout);
        let state = answer.line().ok_or_else(unreadable)?;
        let _ = STATE.set(state);
        paths
            .iter()
            .map(|_| {
                let path = answer.line().ok_or_else(unreadable)?;
                let size = answer.line().ok_or_else(unreadable)?;
                let Ok(size) = size.parse() else {
                    return Ok(None);
                };
                let text = answer.bytes(size).ok_or_else(unreadable)?;
                Ok(Some((path, String::from_utf8_lossy(text).into_owned())))
            })
            .collect()
    }

    /// Makes folders and those above them.
    pub(crate) fn make_folders(&self, folders: &[&Path]) -> io::Result<()> {
        for folder in folders {
            self.place().make_folder(folder)?;
        }
        Ok(())
    }

    pub(crate) fn read(&self, path: &Path) -> io::Result<String> {
        self.place().read_text(path)
    }

    pub(crate) fn write(&self, path: &Path, content: &str) -> io::Result<()> {
        let data = BASE64.encode(content);
        self.core
            .call("file.write", json!({"path": text(path), "data": data}))?;
        Ok(())
    }

    /// Starts a command, which goes on without this process. Gives its log.
    pub(crate) fn start(
        &self,
        start: Start<'_>,
    ) -> Result<PluginCommandLogInfo, (&'static str, String)> {
        let Start {
            plugin,
            mut log,
            env,
        } = start;
        let failed = |error: String| ("plugin_log_unwritable", error);
        let about = serde_json::to_string(&log).map_err(|error| failed(error.to_string()))?;
        let component = crate::plugin_paths::plugin_path_component(&plugin.plugin_id);
        let config = text(&crate::plugin_paths::plugin_config_dir(&plugin.plugin_id));
        let mut args = vec![
            component.as_str(),
            plugin.plugin_root.as_str(),
            config.as_str(),
            about.as_str(),
        ];
        args.extend(log.command.iter().map(String::as_str));
        let lines = self
            .job("start", &args, &env, None, SHORT)
            .and_then(Done::lines)
            .map_err(|error| failed(error.to_string()))?;
        let words: Vec<_> = lines
            .first()
            .map(|line| line.split(' ').collect())
            .unwrap_or_default();
        let [word, number, since] = words[..] else {
            return Err(failed(unreadable().to_string()));
        };
        log.log_id = format!("plugin-log-{number}");
        log.started_unix_ms = seconds(since).unwrap_or(log.started_unix_ms);
        if word == "limit" {
            return Err(("plugin_command_limit_reached", too_many()));
        }
        Ok(log)
    }

    /// The last runs, or those of one plugin, the oldest first.
    pub(crate) fn logs(
        &self,
        plugin_id: Option<&str>,
        limit: usize,
    ) -> io::Result<Vec<PluginCommandLogInfo>> {
        let plugin = plugin_id.map(crate::plugin_paths::plugin_path_component);
        let mut logs = Vec::new();
        let mut before = u64::from(u32::MAX);
        while logs.len() < limit {
            let most = PAGE.min(limit - logs.len());
            let (from, count) = (before.to_string(), most.to_string());
            let mut args = vec![from.as_str(), count.as_str()];
            args.extend(plugin.as_deref());
            let done = self.job("logs", &args, &[], None, SHORT)?;
            if done.code != Some(0) {
                return Err(io::Error::other(done.error()));
            }
            let mut answer = Answer(&done.stdout);
            let mut read = 0;
            while let Some((number, log)) = answer.log() {
                before = before.min(number);
                logs.extend(log);
                read += 1;
            }
            if read < most {
                break;
            }
        }
        logs.reverse();
        Ok(logs)
    }

    /// Gets a repository into a new folder. Gives that and the commit.
    pub(crate) fn get(&self, url: &str, reference: &str) -> io::Result<(PathBuf, String)> {
        let plugins = text(&crate::plugin_paths::managed_plugins_dir());
        let lines = self
            .job("get", &[&plugins, url, reference], &[], None, GET)?
            .lines()
            .map_err(|error| io::Error::other(format!("git failed: {error}")))?;
        match &lines[..] {
            [folder, commit] => Ok((folder.into(), commit.clone())),
            _ => Err(unreadable()),
        }
    }

    /// Moves what `get` made to where plugins stay. Gives the folder of the installation, with the
    /// repository in `checkout`.
    pub(crate) fn place_checkout(&self, plugin_id: &str, checkout: &Path) -> io::Result<PathBuf> {
        let plugins = text(&crate::plugin_paths::managed_plugins_dir());
        let name = crate::api::schema::plugin_managed_path_component(plugin_id);
        let args = [plugins.as_str(), name.as_str(), &text(checkout)];
        let lines = self.job("place", &args, &[], None, SHORT)?.lines()?;
        lines.first().map(PathBuf::from).ok_or_else(unreadable)
    }

    /// Nobody works at this installation any more.
    pub(crate) fn built(&self, installation: &Path) -> io::Result<()> {
        let args = [&*text(installation)];
        self.job("built", &args, &[], None, SHORT)?
            .lines()
            .map(drop)
    }

    /// Removes what `get` or `place_checkout` made.
    pub(crate) fn remove(&self, folder: &Path) -> io::Result<()> {
        let args = [&*text(folder)];
        self.job("drop", &args, &[], None, SHORT)?.lines().map(drop)
    }

    pub(crate) fn build(&self, folder: &Path, command: &[String]) -> io::Result<Built> {
        let folder = text(folder);
        let mut args = vec![folder.as_str()];
        args.extend(command.iter().map(String::as_str));
        let done = self.job("build", &args, &[], None, BUILD)?;
        Ok(Built {
            code: done.code,
            stdout: done.stdout,
            stderr: done.stderr,
        })
    }

    /// Removes installed files that no plugin, no command and no terminal uses.
    pub(crate) fn clean(&self, plugins: &[InstalledPluginInfo]) -> io::Result<()> {
        let all = text(&crate::plugin_paths::managed_plugins_dir());
        let terminals = self.core.call("terminal.list", json!({}))?;
        let terminals = terminals["terminals"].as_array().into_iter().flatten();
        let folders = terminals.flat_map(|terminal| {
            let folders = [&terminal["cwd"], &terminal["foreground"]["cwd"]];
            folders.map(|folder| folder.as_str().unwrap_or_default())
        });
        let roots = plugins.iter().map(|plugin| plugin.plugin_root.as_str());
        let mut args = vec![all.as_str()];
        args.extend(roots.chain(folders).filter(|folder| !folder.is_empty()));
        self.job("clean", &args, &[], None, SHORT)?
            .lines()
            .map(drop)
    }

    /// Lets the script run the hooks of these plugins while no helper does, or ends it when there
    /// are none. `running` is the terminal where it does so, with the label [`HOOKS_LABEL`].
    pub(crate) fn follow<'a>(
        &self,
        plugins: impl Iterator<Item = &'a InstalledPluginInfo>,
        running: Option<(String, String)>,
    ) -> io::Result<()> {
        let Some(table) = self.hooks_table(plugins) else {
            if let Some((terminal, _)) = &running {
                self.job("no-hooks", &[], &[], None, SHORT)?.lines()?;
                end(&self.core, terminal)?;
            }
            return Ok(());
        };
        let hash = crate::api::schema::short_plugin_id_hash_for_path_component;
        let script = hash(self.script());
        let hooks = format!("{script}-{}", hash(&table));
        if running.as_ref().is_some_and(|(_, has)| *has == hooks) {
            return Ok(());
        }
        let lines = self.job("hooks", &[], &[], Some(&table), SHORT)?.lines()?;
        let program = lines.first().ok_or_else(unreadable)?;
        if let Some((terminal, has)) = &running {
            // The hooks are read anew for each event.
            if has.starts_with(&script) {
                let label = json!({"terminal": terminal, "labels": {HOOKS_LABEL: hooks}});
                self.core.call("terminal.label", label)?;
                return Ok(());
            }
            end(&self.core, terminal)?;
        }
        let words = [program, crate::config::app_dir_name(), "follow"];
        let argv = if self.facts.is_windows() {
            [&POWERSHELL[..], &["-File"], &words].concat()
        } else {
            [&["/bin/sh"][..], &words].concat()
        };
        let argv = json!(argv);
        let run = json!({
            "argv": argv,
            "literal": true,
            "name": FOLLOWER,
            "keep": true,
            "rm": true,
            "no_parent": true,
            "no_notify": true,
            "history_mb": 0.1,
            "labels": {crate::shared::repair::HELPER_LABEL: FOLLOWS, HOOKS_LABEL: hooks},
        });
        // The one that was ended can have the name a little longer.
        let mut tries = if running.is_some() { 20 } else { 0 };
        let record = loop {
            match self.core.call("terminal.run", run.clone()) {
                Ok(record) => break record,
                Err(error) if error.kind == "name_taken" && tries > 0 => {
                    tries -= 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                // Another process was faster.
                Err(error) if error.kind == "name_taken" => return Ok(()),
                Err(error) => return Err(error.into()),
            }
        };
        // Core starts it again after a loss.
        let again = json!({"terminal": record["address"], "argv": argv, "how": "direct"});
        self.core.call("terminal.resume", again)?;
        Ok(())
    }

    /// The same in a process that doesn't know the terminals.
    pub(crate) fn follow_all(&self) -> io::Result<()> {
        let plugins = crate::persist::plugin_registry::try_load()?;
        let plugins = crate::app::reload_plugin_manifests(plugins);
        let label = crate::shared::repair::HELPER_LABEL;
        let list = self
            .core
            .call("terminal.list", json!({"labels": {label: FOLLOWS}}))?;
        let running = &list["terminals"][0];
        let running = running["address"].as_str().map(|terminal| {
            let hooks = running["labels"][HOOKS_LABEL].as_str();
            (terminal.to_owned(), hooks.unwrap_or_default().to_owned())
        });
        self.follow(plugins.iter(), running)
    }

    /// The hooks that the script runs, as a function for it. `None` without any.
    fn hooks_table<'a>(
        &self,
        plugins: impl Iterator<Item = &'a InstalledPluginInfo>,
    ) -> Option<String> {
        let mut plugins: Vec<_> = plugins.filter(|plugin| plugin.enabled).collect();
        plugins.sort_by(|left, right| left.plugin_id.cmp(&right.plugin_id));
        let supported = |platforms: &Option<Vec<PluginPlatform>>| {
            platforms
                .as_ref()
                .is_none_or(|platforms| platforms.contains(&self.platform()))
        };
        let mut hooks = Vec::new();
        for plugin in &plugins {
            let wanted = plugin.startup.iter().filter(|hook| {
                let platforms = hook.platforms.as_ref();
                supported(platforms.map_or(&plugin.platforms, |_| &hook.platforms))
            });
            hooks.extend(wanted.map(|hook| (STARTUP, *plugin, &hook.command)));
        }
        // The script finds out some events itself, and runs the hooks for others when the process
        // that made them died.
        let events = crate::api::schema::PLUGIN_HOOK_EVENT_KINDS;
        for event in events.iter().map(|kind| kind.dot_name()) {
            for plugin in &plugins {
                let wanted = plugin.events.iter().filter(|hook| {
                    let platforms = if hook.platforms.is_some() {
                        &hook.platforms
                    } else {
                        &plugin.platforms
                    };
                    hook.on == event && supported(platforms)
                });
                hooks.extend(wanted.map(|hook| (event, *plugin, &hook.command)));
            }
        }
        if hooks.is_empty() {
            return None;
        }
        let hooks = hooks.into_iter().filter_map(|(event, plugin, command)| {
            let id = &plugin.plugin_id;
            let log = log_of(id, None, Some(event.to_owned()), command.clone());
            Some(Hook {
                event,
                id,
                plugin: crate::plugin_paths::plugin_path_component(id),
                root: &plugin.plugin_root,
                config: text(&crate::plugin_paths::plugin_config_dir(id)),
                about: serde_json::to_string(&log).ok()?,
                argv: command,
            })
        });
        Some(if self.facts.is_windows() {
            table_for_powershell(hooks)
        } else {
            table_for_sh(hooks)
        })
    }
}

/// A hook as the script needs it.
#[derive(serde::Serialize)]
struct Hook<'a> {
    #[serde(skip)]
    event: &'a str,
    id: &'a str,
    /// The name of its folders.
    plugin: String,
    root: &'a str,
    config: String,
    about: String,
    argv: &'a [String],
}

fn table_for_sh<'a>(hooks: impl Iterator<Item = Hook<'a>>) -> String {
    let mut table = String::from("hooks() {\n");
    for hook in hooks {
        let words = [hook.plugin.as_str(), hook.root, &hook.config, &hook.about];
        let words = words
            .into_iter()
            .chain(hook.argv.iter().map(String::as_str));
        let words: Vec<_> = words.map(quoted).collect();
        let _ = writeln!(
            table,
            "    [ \"$1\" != {} ] || {{ export APOLLO_PLUGIN_ID={}; start {}; }}",
            hook.event,
            quoted(hook.id),
            words.join(" ")
        );
    }
    table + "}\n"
}

fn table_for_powershell<'a>(hooks: impl Iterator<Item = Hook<'a>>) -> String {
    let mut table: BTreeMap<&str, Vec<Hook>> = BTreeMap::new();
    for hook in hooks {
        table.entry(hook.event).or_default().push(hook);
    }
    json!(table).to_string()
}

fn end(core: &Core, terminal: &str) -> Result<(), CoreError> {
    match core.call("terminal.kill", json!({"terminal": terminal})) {
        Err(error) if !matches!(error.kind.as_str(), "not_found" | "finished") => Err(error),
        _ => Ok(()),
    }
}

/// A word for `sh` as it is.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

pub(crate) fn too_many() -> String {
    format!(
        "maximum concurrent plugin commands reached ({})",
        crate::plugin_runs::MAX_IN_FLIGHT
    )
}

/// The log of a command that begins.
pub(crate) fn log_of(
    plugin_id: &str,
    action_id: Option<String>,
    event: Option<String>,
    command: Vec<String>,
) -> PluginCommandLogInfo {
    PluginCommandLogInfo {
        log_id: String::new(),
        plugin_id: plugin_id.to_owned(),
        action_id,
        event,
        command,
        status: PluginCommandStatus::Running,
        started_unix_ms: 0,
        finished_unix_ms: None,
        exit_code: None,
        stdout: None,
        stderr: None,
        error: None,
    }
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

    /// The next run: its number, and its log unless that is not readable.
    fn log(&mut self) -> Option<(u64, Option<PluginCommandLogInfo>)> {
        let line = self.line()?;
        let words: Vec<_> = line.split(' ').collect();
        let [number, started, ended, code, out, err] = words[..] else {
            return None;
        };
        let about = self.line()?;
        let (stdout, stderr) = (self.output(out)?, self.output(err)?);
        let number = number.parse().ok()?;
        let Ok(mut log) = serde_json::from_str::<PluginCommandLogInfo>(&about) else {
            return Some((number, None));
        };
        log.log_id = format!("plugin-log-{number}");
        log.started_unix_ms = seconds(started).unwrap_or(0);
        if code == "-" {
            return Some((number, Some(log)));
        }
        log.finished_unix_ms = seconds(ended).or(Some(log.started_unix_ms));
        (log.stdout, log.stderr) = (Some(stdout), Some(stderr));
        log.exit_code = code.parse().ok();
        log.status = if log.exit_code == Some(0) {
            PluginCommandStatus::Succeeded
        } else {
            PluginCommandStatus::Failed
        };
        log.error = match code {
            "lost" => Some("the plugin command was interrupted".to_owned()),
            "limit" => Some(too_many()),
            _ => None,
        };
        Some((number, Some(log)))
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
        let hook = |event, id| Hook {
            event,
            id,
            plugin: id.to_owned(),
            root: "/a b",
            config: "/c".to_owned(),
            about: "{\"n\":1}".to_owned(),
            argv: &argv,
        };
        let hooks = || {
            [
                hook("pane.exited", "a"),
                hook("x", "b"),
                hook("pane.exited", "c"),
            ]
        };
        let table = table_for_sh(hooks().into_iter());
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
        let table: serde_json::Value =
            serde_json::from_str(&table_for_powershell(hooks().into_iter())).unwrap();
        assert_eq!(table["pane.exited"][1]["id"], "c");
        assert_eq!(table["x"][0]["argv"], json!(argv));
    }

    #[test]
    fn runs_are_read_with_what_they_wrote() {
        let about =
            serde_json::to_string(&log_of("a.b", Some("go".into()), None, vec!["x".into()]))
                .unwrap();
        let text = format!(
            "7 100 101 3 4 2\n{about}\nab\ncno6 90 - - 0 0\n{about}\n5 80 - lost 0 0\nnot\n"
        );
        let mut answer = Answer(text.as_bytes());
        let (number, log) = answer.log().unwrap();
        let log = log.unwrap();
        assert_eq!((number, log.log_id.as_str()), (7, "plugin-log-7"));
        assert_eq!(
            (log.exit_code, log.status),
            (Some(3), PluginCommandStatus::Failed)
        );
        assert_eq!(
            (log.stdout.as_deref(), log.stderr.as_deref()),
            (Some("ab\nc"), Some("no"))
        );
        assert_eq!(log.finished_unix_ms, Some(101_000));
        let running = answer.log().unwrap().1.unwrap();
        assert_eq!(
            (running.status, running.stdout),
            (PluginCommandStatus::Running, None)
        );
        assert_eq!(
            answer.log(),
            Some((5, None)),
            "one that is broken hides no other"
        );
        assert_eq!(answer.log(), None);
    }
}
