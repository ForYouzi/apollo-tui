//! The helper: this program without a window, in a terminal of core. It does what has to go on
//! while no window is open.

use serde_json::json;

use crate::core::Core;
use crate::shared::repair::HELPER_LABEL;

/// Core gives a name to one terminal only, so there is one helper.
const NAME: &str = "tui-helper";
pub(crate) const COMMAND: &str = "helper";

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
    let started = core.call(
        "terminal.run",
        json!({
            "argv": argv,
            "literal": true,
            "name": NAME,
            "env": env,
            "keep": true,
            "rm": true,
            "no_parent": true,
            "no_notify": true,
            "history_mb": 0.1,
            "labels": {HELPER_LABEL: "1"},
        }),
    );
    let record = match started {
        Ok(record) => record,
        Err(error) if error.kind == "name_taken" => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    core.call(
        "terminal.resume",
        json!({"terminal": record["address"], "argv": argv, "how": "direct"}),
    )?;
    Ok(())
}

/// Runs until core ends it.
pub(crate) fn run() -> std::io::Result<()> {
    crate::logging::init_file_logging("apollo-helper.log");
    crate::engine::start(crate::engine::Role::Helper)?;
    loop {
        std::thread::park();
    }
}
