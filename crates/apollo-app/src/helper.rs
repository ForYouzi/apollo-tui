//! The helper: this program without a window, in a terminal of core. It does what has to go on
//! while no window is open.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::brand::APOLLO_VERSION;
use crate::core::Core;
use crate::shared::repair::HELPER_LABEL;

/// Core gives a name to one terminal only, so there is one helper.
const NAME: &str = "tui-helper";
pub(crate) const COMMAND: &str = "helper";
const VERSION_LABEL: &str = "tui.helper-version";
/// How long to wait for the end of the helper of another version.
const REPLACE_FOR: Duration = Duration::from_secs(10);

/// Where the helper finds the same files and programs as the one who starts it.
const VARIABLES: [&str; 13] = [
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
    "APOLLO_LOG",
];

/// Starts the helper if none runs.
pub(crate) fn ensure(core: &Core) {
    if let Err(error) = start(core) {
        tracing::warn!(%error, "could not start the helper");
    }
}

fn start(core: &Core) -> std::io::Result<()> {
    let program = std::env::current_exe()?;
    let argv = json!([program, COMMAND]);
    let env: std::collections::BTreeMap<_, _> = VARIABLES
        .into_iter()
        .filter_map(|name| Some((name, std::env::var(name).ok()?)))
        .collect();
    let run = json!({
        "argv": argv,
        "literal": true,
        "name": NAME,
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
                if Instant::now() >= deadline || !end_other_version(core) {
                    return Ok(());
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

/// Ends the helper of another version of Apollo. False when it is of this one.
fn end_other_version(core: &Core) -> bool {
    let helper = json!({"terminal": NAME});
    let other = match core.call("terminal.get", helper.clone()) {
        Ok(record) => record["labels"][VERSION_LABEL] != APOLLO_VERSION,
        Err(error) => error.kind == "not_found",
    };
    if other {
        let _ = core.call("terminal.kill", helper);
        std::thread::sleep(Duration::from_millis(100));
    }
    other
}

/// Runs until core ends it.
pub(crate) fn run() -> std::io::Result<()> {
    crate::logging::init_file_logging("apollo-helper.log");
    crate::engine::start(crate::engine::Role::Helper)?;
    loop {
        std::thread::park();
    }
}
