//! The helper: this program without a window, in a terminal of core. It does what has to go on
//! while no window is open.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::brand::APOLLO_VERSION;
use crate::core::Core;
use crate::shared::repair::HELPER_LABEL;

/// Core gives a name to one terminal only, so there is one helper. The others are for when a
/// program of somebody else has the first one.
const NAMES: [&str; 3] = ["tui-helper", "tui-helper-2", "tui-helper-3"];
pub(crate) const COMMAND: &str = "helper";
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
    if crate::core::machines::elsewhere().is_some() {
        // This program isn't there.
        return;
    }
    if let Err(error) = start(core) {
        tracing::error!("cannot start the helper: {}", crate::logging::known(&error));
    }
}

fn start(core: &Core) -> std::io::Result<()> {
    let program = std::env::current_exe()?;
    let argv = json!([program, COMMAND]);
    let env: std::collections::BTreeMap<_, _> = VARIABLES
        .into_iter()
        .filter_map(|name| Some((name, std::env::var(name).ok()?)))
        .collect();
    let mut names = NAMES.into_iter();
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

/// Runs until core ends it.
pub(crate) fn run() -> std::io::Result<()> {
    crate::logging::started();
    crate::engine::start(crate::engine::Role::Helper)?;
    loop {
        std::thread::park();
    }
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
