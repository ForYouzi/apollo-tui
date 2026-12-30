//! The helper: this program without a window, in a terminal of core. It does what has to go on
//! while no window is open. A machine that core knows has one of its own, also on this computer.

use crate::start_program::StartProgram as _;
use std::io::Read as _;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::brand::APOLLO_VERSION;
use crate::core::{machines, Core, CoreError};
use crate::shared::repair::HELPER_LABEL;

/// Core gives a name to one terminal only, so there is one helper. The others are for when a
/// program of somebody else has the first one.
const NAME: &str = "tui-helper";
const NAMES: usize = 3;
pub(crate) const COMMAND: &str = "helper";
/// Before the id of the machine that a helper is for.
const ON: &str = "--on";
/// The process that works there. The one before it waits for the line, so that core sees one
/// program that runs on.
const NOW: &str = "--now";
/// How long after a lost line the next try comes, if no news about the machine come before.
const TRY_AGAIN: Duration = Duration::from_secs(60);
const AFTER_LOSS: Duration = Duration::from_secs(3);
const VERSION_LABEL: &str = "tui.helper-version";
/// How long to wait for the end of the helper of another version.
const REPLACE_FOR: Duration = Duration::from_secs(10);

/// Where the helper finds the same files and programs as the one who starts it.
const VARIABLES: [&str; 12] = [
    "HOME",
    "PATH",
    "SHELL",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    crate::config::CONFIG_PATH_ENV_VAR,
    crate::session::SESSION_ENV_VAR,
];

/// Starts the helper if none runs.
pub(crate) fn ensure(core: &Core) {
    let started = match machines::elsewhere() {
        // This program isn't there.
        Some(machine) => machines::home()
            .map_err(Into::into)
            .and_then(|home| start(&home, Some(&machine.id))),
        None => start(core, None),
    };
    if let Err(error) = started {
        tracing::error!("cannot start the helper: {}", crate::logging::known(&error));
    }
}

fn names(machine: Option<&str>) -> impl Iterator<Item = String> {
    let first = match machine {
        // Core takes 32 characters.
        Some(id) => format!("{NAME}-{id:.12}"),
        None => NAME.to_owned(),
    };
    (1..=NAMES).map(move |number| match number {
        1 => first.clone(),
        _ => format!("{first}-{number}"),
    })
}

fn start(core: &Core, machine: Option<&str>) -> std::io::Result<()> {
    let program = std::env::current_exe()?;
    let argv = match machine {
        Some(id) => json!([program, COMMAND, ON, id]),
        None => json!([program, COMMAND]),
    };
    let env: std::collections::BTreeMap<_, _> = VARIABLES
        .into_iter()
        .filter_map(|name| Some((name, std::env::var(name).ok()?)))
        .collect();
    let mut names = names(machine);
    let mut run = json!({
        "argv": argv,
        "literal": true,
        "name": names.next(),
        "env": env,
        "keep": true,
        "rm": true,
        "no_parent": true,
        "no_notify": true,
        "history_mb": 0.1,
        "labels": {HELPER_LABEL: "1", VERSION_LABEL: APOLLO_VERSION},
    });
    let deadline = Instant::now() + REPLACE_FOR;
    let record = loop {
        match core.call("terminal.run", run.clone()) {
            Ok(record) => break record,
            Err(error) if error.kind == "name_taken" => {
                let name = run["name"].as_str().unwrap_or_default();
                match holder(core, name)? {
                    Holder::Helper => return Ok(()),
                    Holder::OldHelper(address) => {
                        let _ = core.call("terminal.kill", json!({"terminal": address}));
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    Holder::Nobody => {}
                    Holder::SomebodyElse => match names.next() {
                        Some(name) => run["name"] = json!(name),
                        None => return Err(error.into()),
                    },
                }
                if Instant::now() >= deadline {
                    return Err(error.into());
                }
            }
            Err(error) => return Err(error.into()),
        }
    };
    core.call(
        "terminal.resume",
        json!({"terminal": record["address"], "argv": argv, "how": "direct"}),
    )?;
    Ok(())
}

/// Ends the helper on this computer for the machine that this process works on. One that has no line
/// to it yet doesn't hear that Apollo stops there.
pub(crate) fn end() -> Result<(), CoreError> {
    let Some(machine) = machines::elsewhere() else {
        return Ok(());
    };
    let home = machines::home()?;
    for name in names(Some(&machine.id)) {
        let record = match home.call("terminal.get", json!({"terminal": name})) {
            Err(error) if error.kind == "not_found" => continue,
            record => record?,
        };
        if record["labels"][HELPER_LABEL] == "1" {
            match home.call("terminal.kill", json!({"terminal": record["address"]})) {
                Err(error) if !matches!(error.kind.as_str(), "not_found" | "finished") => {
                    return Err(error);
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Who has the name of the helper.
#[derive(Debug, PartialEq)]
enum Holder {
    Helper,
    /// The helper of another version of Apollo, or a terminal where none runs any more, by its
    /// address.
    OldHelper(String),
    /// A program of somebody else, which is never ended.
    SomebodyElse,
    Nobody,
}

fn holder(core: &Core, name: &str) -> std::io::Result<Holder> {
    match core.call("terminal.get", json!({"terminal": name})) {
        Ok(record) => Ok(who_is(&record)),
        Err(error) if error.kind == "not_found" => Ok(Holder::Nobody),
        Err(error) => Err(error.into()),
    }
}

fn who_is(record: &serde_json::Value) -> Holder {
    let labels = &record["labels"];
    match record["address"].as_str() {
        Some(address) if labels[HELPER_LABEL] == "1" => {
            // Core starts a shell in place of a helper that died twice in a short time.
            let front = &record["foreground"];
            let argv = front["argv"].as_array();
            let is_shell = front["pid"] == record["pid"]
                && argv.is_some_and(|argv| !argv.iter().any(|word| word == COMMAND));
            let runs = record["pid"].is_u64() && !is_shell;
            if runs && labels[VERSION_LABEL] == APOLLO_VERSION {
                Holder::Helper
            } else {
                Holder::OldHelper(address.to_owned())
            }
        }
        _ => Holder::SomebodyElse,
    }
}

/// Runs until core ends it. `args` are those after the name of this command.
pub(crate) fn run(args: &[String]) -> std::io::Result<()> {
    match args {
        [] => {}
        [on, id] if on == ON => return stay_with(id),
        [on, id, now] if on == ON && now == NOW => {
            // It ends with the process that waits for it.
            crate::thread_spawn::spawn_named("apollo-helper-ends", || {
                let _ = std::io::stdin().read(&mut [0]);
                std::process::exit(1);
            })?;
            let home = machines::home()?;
            machines::work_on(&home, machines::reached(&home, id)?)?;
        }
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "this command is for Apollo only",
            ))
        }
    }
    crate::logging::started();
    crate::engine::start(crate::engine::Role::Helper)?;
    loop {
        std::thread::park();
    }
}

enum News {
    /// Something about a machine changed.
    Machine,
    /// The helper there ended, and whether somebody stopped Apollo there.
    Ended(bool),
}

/// Helps on a machine whenever core has a line to it, until it is off or gone from the list, or
/// somebody stopped Apollo there. The next window on it starts another helper.
fn stay_with(id: &str) -> std::io::Result<()> {
    let core = crate::core::connect()?;
    let (tell, news) = channel();
    let told = tell.clone();
    machines::watch(&core, move |_| {
        let _ = told.send(News::Machine);
    })?;
    // The helper there ends when this closes.
    let mut runs: Option<ChildStdin> = None;
    loop {
        match machines::find(&core, id) {
            Err(error) if error.kind == "machine_unknown" => break,
            Ok(machine) if machine.paused => break,
            Ok(machine) if machine.is_connected() && runs.is_none() => {
                runs = help_there(id, tell.clone())?;
            }
            _ => {}
        }
        match news.recv_timeout(TRY_AGAIN) {
            Ok(News::Ended(true)) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(News::Ended(false)) => {
                runs = None;
                std::thread::sleep(AFTER_LOSS);
            }
            Ok(News::Machine) | Err(RecvTimeoutError::Timeout) => {}
        }
    }
    drop(runs);
    if let Ok(terminal) = std::env::var(crate::plugin_hooks::TERMINAL_VARIABLE) {
        // Else core starts it again.
        core.call("terminal.kill", json!({"terminal": terminal}))?;
    }
    Ok(())
}

fn help_there(id: &str, tell: Sender<News>) -> std::io::Result<Option<ChildStdin>> {
    let mut helper = Command::new(std::env::current_exe()?)
        .args([COMMAND, ON, id, NOW])
        .stdin(Stdio::piped())
        .start()?;
    let input = helper.stdin.take();
    crate::thread_spawn::spawn_named("apollo-helper-there", move || {
        let left = helper.wait().is_ok_and(|status| status.success());
        let _ = tell.send(News::Ended(left));
    })?;
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_helper_that_is_dead_or_of_another_version_is_ended() {
        let record = |labels| json!({"address": "t3", "pid": 7, "labels": labels});
        let helper = record(json!({HELPER_LABEL: "1", VERSION_LABEL: APOLLO_VERSION}));
        assert_eq!(who_is(&helper), Holder::Helper);
        let mut dead = helper;
        dead["pid"] = json!(null);
        assert_eq!(who_is(&dead), Holder::OldHelper("t3".into()));
        for (front, argv, holder) in [
            (7, json!(["/bin/sh"]), Holder::OldHelper("t3".into())),
            (7, json!(["/bin/apollo", COMMAND]), Holder::Helper),
            // A program that the helper started.
            (8, json!(["/bin/sh"]), Holder::Helper),
            (7, json!(null), Holder::Helper),
        ] {
            let mut helper = record(json!({HELPER_LABEL: "1", VERSION_LABEL: APOLLO_VERSION}));
            helper["foreground"] = json!({"pid": front, "argv": argv});
            assert_eq!(who_is(&helper), holder, "{helper}");
        }
        let old = record(json!({HELPER_LABEL: "1", VERSION_LABEL: "0.0.1"}));
        assert_eq!(who_is(&old), Holder::OldHelper("t3".into()));
        for labels in [json!({}), json!(null), json!({VERSION_LABEL: "0.0.1"})] {
            assert_eq!(who_is(&record(labels)), Holder::SomebodyElse);
        }
    }
}
