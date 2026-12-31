//! The commands and hooks of plugins, on this computer and on another one in the same way. A script
//! of `apollo_hooks` runs them there, in a terminal of core that belongs to no process of Apollo.

use std::cell::Cell;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use apollo_hooks::manifest::Hook;
use apollo_hooks::{About, End, Hooks, Run, Table, STARTUP};
use serde_json::Value;

use crate::api::schema::{InstalledPluginInfo, PluginCommandLogInfo, PluginCommandStatus};
use crate::core::{Core, CoreError};

/// The word for this program in what all clients share.
pub(crate) const CLIENT: &str = "tui";
/// Core tells a program with it in which terminal it runs.
pub(crate) const TERMINAL_VARIABLE: &str = "APC_TERMINAL_ID";

struct Calls {
    core: Arc<Core>,
    /// It wrote, or tried to: the answer can be lost.
    wrote: Cell<bool>,
}

impl apollo_hooks::Core for Calls {
    fn ask(
        &self,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, apollo_hooks::Error> {
        let is_write = method == "doc.set";
        let answer = if is_write && self.core.is_away() {
            // Not even sent, so this can be done again.
            Err(CoreError::new("lost", "the connection to apollo-core is lost"))
        } else {
            let answer = self.core.call_for(method, params, limit);
            if is_write && can_be_written(&answer) {
                self.wrote.set(true);
            }
            answer
        };
        answer.map_err(|error| apollo_hooks::Error::new(error.kind.to_string(), error.message))
    }
}

/// Core refuses a write when somebody else wrote meanwhile. Then nothing is written.
fn can_be_written(answer: &Result<Value, CoreError>) -> bool {
    match answer {
        Ok(_) => true,
        Err(error) => matches!(error.kind.as_str(), "timeout" | "lost" | "unavailable"),
    }
}

/// The plugins of the computer that a core is on.
pub(crate) struct Plugins {
    core: Calls,
    /// The folder of Windows, if that computer has it.
    windows: Option<&'static str>,
}

impl Plugins {
    pub(crate) fn of(core: &Arc<Core>) -> Self {
        static WINDOWS: OnceLock<String> = OnceLock::new();
        let place = crate::place::place();
        let windows = place.facts().is_windows().then(|| {
            WINDOWS.get_or_init(|| {
                let root = place.variables(&["SystemRoot"]).unwrap_or_default();
                root.into_values().next().unwrap_or_default()
            })
        });
        Self {
            core: Calls { core: core.clone(), wrote: Cell::new(false) },
            windows: windows.map(String::as_str),
        }
    }

    /// Whether this can have written a document. Then nobody may do the same again.
    pub(crate) fn wrote_document(&self) -> bool {
        self.core.wrote.get()
    }

    pub(crate) fn hooks(&self) -> Hooks<'_> {
        Hooks {
            core: &self.core,
            client: CLIENT,
            windows: self.windows,
        }
    }

    /// The hooks of these plugins that run on their computer.
    pub(crate) fn table<'a>(
        &self,
        plugins: impl IntoIterator<Item = &'a InstalledPluginInfo>,
    ) -> Table {
        let plugins = plugins.into_iter().map(|plugin| {
            let id = &plugin.plugin_id;
            apollo_hooks::Plugin {
                id: id.clone(),
                version: Some(plugin.version.clone()),
                root: plugin.plugin_root.clone(),
                config: text(&crate::plugin_paths::plugin_config_dir(id)),
                state: text(&crate::plugin_paths::plugin_state_dir(id)),
                bin: program(),
                hooks: hooks_of(plugin),
            }
        });
        let plugins: Vec<_> = plugins.filter(|plugin| !plugin.hooks.is_empty()).collect();
        Table::of(CLIENT, &plugins, self.windows.is_some())
    }

    /// The same for the plugins as they are now. When nobody can read them, this fails.
    pub(crate) fn table_of_now(&self) -> io::Result<Table> {
        let plugins = crate::persist::plugin_registry::try_load_anew()?;
        let plugins = crate::app::reload_plugin_manifests(plugins);
        Ok(self.table(plugins.iter()))
    }

    /// Makes the script run with the hooks that there are now.
    pub(crate) fn set(&self) -> Result<(), apollo_hooks::Error> {
        self.hooks().set(|| {
            let table = self.table_of_now();
            table.map_err(|error| apollo_hooks::Error::new(apollo_hooks::FAILED, error.to_string()))
        })
    }
}

fn text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Apollo, for a plugin that calls it. `None`: it isn't on that computer.
pub(crate) fn program() -> Option<String> {
    if crate::plugin_there::there().is_some() {
        return None;
    }
    let program = crate::platform::launch_executable().ok()?;
    Some(text(&program))
}

/// The hooks of a plugin for the system that it is on, if it can be used.
pub(crate) fn hooks_of(plugin: &InstalledPluginInfo) -> Vec<Hook> {
    if !plugin.enabled || !crate::app::plugin_manifest_available(plugin) {
        return Vec::new();
    }
    let known = |name: &str| apollo_hooks::NAMES.iter().any(|(known, _)| *known == name);
    let startup = plugin.startup.iter().enumerate();
    let startup = startup.map(|(place, hook)| (STARTUP, place, &hook.platforms, &hook.command));
    let events = plugin.events.iter().enumerate();
    let events = events.map(|(place, hook)| (hook.on.as_str(), place, &hook.platforms, &hook.command));
    let events = events.filter(|(event, ..)| known(event));
    let hooks = startup.chain(events).filter(|(event, _, platforms, _)| {
        crate::app::is_for_this_system(platforms, &plugin.platforms, event)
    });
    let hooks = hooks.map(|(event, place, _, argv)| Hook {
        event: event.to_owned(),
        place,
        argv: argv.clone(),
    });
    hooks.collect()
}

/// What the log of Apollo can have of an error.
pub(crate) fn known(error: &apollo_hooks::Error) -> String {
    let plain = error.kind.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'_'));
    if error.kind == apollo_hooks::FAILED || !plain {
        "the script for plugins failed".to_owned()
    } else {
        format!("apollo-core: {}", error.kind)
    }
}

pub(crate) fn too_many() -> String {
    format!(
        "maximum concurrent plugin commands reached ({})",
        apollo_hooks::MOST_AT_ONCE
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

pub(crate) fn log_id(number: u64) -> String {
    format!("plugin-log-{number}")
}

fn written(text: apollo_hooks::Text) -> String {
    let apollo_hooks::Text { mut text, is_cut } = text;
    if is_cut {
        let most = apollo_hooks::OUTPUT_MAX_BYTES;
        text += &format!("\n[apollo truncated plugin output after {most} bytes]");
    }
    text
}

/// `None` when nobody can read what was noted about it.
pub(crate) fn log_from(run: Run) -> Option<PluginCommandLogInfo> {
    let About {
        plugin,
        action,
        event,
        argv,
        ..
    } = run.about?;
    let mut log = log_of(&plugin, action, event, argv);
    log.log_id = log_id(run.number);
    log.started_unix_ms = run.started_ms;
    if run.end == End::Running {
        return Some(log);
    }
    log.finished_unix_ms = run.ended_ms.or(Some(run.started_ms));
    (log.stdout, log.stderr) = (Some(written(run.stdout)), Some(written(run.stderr)));
    (log.status, log.exit_code, log.error) = match run.end {
        End::Code(0) => (PluginCommandStatus::Succeeded, Some(0), None),
        End::Code(code) => (PluginCommandStatus::Failed, code.try_into().ok(), None),
        End::Refused => (PluginCommandStatus::Failed, None, Some(too_many())),
        End::TooLong => {
            let error = "what this command gets is too long for this system, so it did not run";
            (PluginCommandStatus::Failed, None, Some(error.to_owned()))
        }
        End::Lost | End::Running => {
            let error = "the plugin command was interrupted".to_owned();
            (PluginCommandStatus::Failed, None, Some(error))
        }
    };
    Some(log)
}

/// Where the script has all on this computer. It takes no relative folder.
fn folder_here() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
    let state = state.filter(|state| state.is_absolute());
    let state = state.or_else(|| Some(crate::config::platform_state_dir().parent()?.to_owned()))?;
    Some(state.join("apollo.hooks"))
}

/// The folder of the plugin whose command runs, which is there a moment after the command got its
/// number.
pub(crate) fn root_of_run(read: impl Fn() -> io::Result<String>) -> Option<String> {
    for _ in 0..5 {
        match read() {
            Ok(root) => return Some(root.trim_end_matches(['\r', '\n']).to_owned()),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    None
}

/// Forgets what ran in a session of this computer that is deleted.
pub(crate) fn forget_session(session: &str) -> io::Result<()> {
    let Some(folder) = folder_here() else {
        return Ok(());
    };
    match std::fs::remove_dir_all(folder.join("sessions").join(session)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The folders of the plugins that a file with the hooks of a client names.
pub(crate) fn folders_of_table(text: &str) -> Vec<String> {
    let abouts: Vec<Value> = if text.starts_with('{') {
        let table: Value = serde_json::from_str(text).unwrap_or_default();
        let hooks = table["hooks"].as_array().cloned().unwrap_or_default();
        let abouts = hooks.iter().filter_map(|hook| serde_json::from_str(hook["about"].as_str()?).ok());
        abouts.collect()
    } else {
        let lines = text.lines().filter_map(|line| line.strip_prefix("# "));
        lines.filter_map(|line| serde_json::from_str(line).ok()).collect()
    };
    abouts.iter().filter_map(|about| Some(about["root"].as_str()?.to_owned())).collect()
}

/// The folders of the plugins whose commands run on this computer or whose hooks can run, in every
/// session.
pub(crate) fn folders_in_use() -> io::Result<Vec<PathBuf>> {
    let list = |folder: PathBuf| {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        entries.map(|entry| entry.path())
    };
    let mut bases: Vec<_> = folder_here().into_iter().collect();
    if let Some(core) = crate::core::active() {
        // The script gets its variables from core, which can have others than this process.
        let (places, _) = Plugins::of(core).hooks().manifests(&[]).map_err(io::Error::other)?;
        bases.push(places.base.into());
    }
    let sessions = bases.into_iter().flat_map(|base| list(base.join("sessions")));
    let sessions: Vec<_> = sessions.collect();
    let runs = sessions.iter().flat_map(|session| {
        let runs = session.join("runs");
        list(session.join("going")).filter_map(move |run| Some(runs.join(run.file_name()?)))
    });
    let goes_on = runs.filter(|run| {
        let pid = std::fs::read_to_string(run.join("pid")).ok();
        let pid = pid.and_then(|text| text.lines().next()?.parse().ok());
        // Without one it is just starting.
        !run.join("code").exists() && pid.is_none_or(crate::platform::process_exists)
    });
    let roots = goes_on.filter_map(|run| root_of_run(|| std::fs::read_to_string(run.join("root"))));
    let tables = sessions.iter().flat_map(|session| list(session.join("tables")));
    let tables = tables.filter_map(|table| std::fs::read_to_string(table).ok());
    let folders = roots.chain(tables.flat_map(|table| folders_of_table(&table)));
    Ok(folders.map(PathBuf::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_hooks::Text;

    struct Nowhere;

    impl apollo_hooks::Core for Nowhere {
        fn ask(&self, _: &str, _: Value, _: Duration) -> Result<Value, apollo_hooks::Error> {
            unreachable!()
        }
    }

    #[test]
    fn the_folders_of_a_table_are_known() {
        for (folder, windows) in [("/it's a/\"b\" \nc", false), (r"C:\a b\'c'", true)] {
            let plugin = |id: &str, root: &str| apollo_hooks::Plugin {
                id: id.to_owned(),
                version: None,
                root: root.to_owned(),
                config: String::new(),
                state: String::new(),
                bin: None,
                hooks: vec![Hook {
                    event: STARTUP.to_owned(),
                    place: 0,
                    argv: vec!["# {\"root\": \"x\"}".to_owned()],
                }],
            };
            let table = Table::of(CLIENT, &[plugin("a", folder), plugin("b", "/b")], windows);
            let hooks = Hooks {
                core: &Nowhere,
                client: CLIENT,
                windows: windows.then_some(r"C:\Windows"),
            };
            let seen = apollo_hooks::Seen {
                places: apollo_hooks::Places {
                    state: String::new(),
                    base: String::new(),
                    session: String::new(),
                    script: String::new(),
                    version: 1,
                },
                document: (0, Value::Null),
                tables: Default::default(),
                terminal: Value::Null,
                now_ms: 7,
            };
            let plan = hooks.plan(&seen, &table, true).unwrap();
            let apollo_hooks::Step::Put { bytes, .. } = &plan[0] else {
                panic!("{plan:?}");
            };
            let file = std::str::from_utf8(bytes).unwrap();
            assert_eq!(folders_of_table(file), [folder, "/b"]);
        }
        assert_eq!(folders_of_table(""), Vec::<String>::new());
    }

    #[test]
    fn a_run_becomes_the_log_of_its_command() {
        let run = |end| Run {
            number: 7,
            about: Some(About {
                plugin: "a.b".to_owned(),
                action: Some("go".to_owned()),
                argv: vec!["x".to_owned()],
                ..About::default()
            }),
            started_ms: 100_000,
            ended_ms: Some(101_000),
            end,
            stdout: Text {
                text: "ab".to_owned(),
                is_cut: true,
            },
            stderr: Text::default(),
        };
        let log = log_from(run(End::Code(3))).unwrap();
        assert_eq!((log.log_id.as_str(), log.action_id.as_deref()), ("plugin-log-7", Some("go")));
        assert_eq!(
            (log.exit_code, log.status, log.finished_unix_ms),
            (Some(3), PluginCommandStatus::Failed, Some(101_000))
        );
        assert_eq!(
            log.stdout.as_deref(),
            Some("ab\n[apollo truncated plugin output after 65536 bytes]")
        );
        let running = log_from(run(End::Running)).unwrap();
        assert_eq!(
            (running.status, running.stdout),
            (PluginCommandStatus::Running, None)
        );
        let too_long = log_from(run(End::TooLong)).unwrap();
        assert_eq!(too_long.status, PluginCommandStatus::Failed);
        assert_eq!(too_long.exit_code, None);
        assert!(too_long.error.unwrap().contains("did not run"));

        let lost = log_from(run(End::Lost)).unwrap();
        assert_eq!(
            lost.error.as_deref(),
            Some("the plugin command was interrupted")
        );
        let unknown = Run {
            about: None,
            ..run(End::Lost)
        };
        assert!(log_from(unknown).is_none());
    }

    #[test]
    fn only_a_write_that_core_refused_can_be_done_again() {
        let failed = |kind: &str| Err(CoreError::new(kind, "no"));
        assert!(!can_be_written(&failed("conflict")));
        for kind in ["timeout", "lost"] {
            assert!(can_be_written(&failed(kind)), "{kind}");
        }
        assert!(can_be_written(&Ok(Value::Null)));
    }
}
