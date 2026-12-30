use crate::api::schema::InstalledPluginInfo;

pub(super) fn plugin_config_dir(plugin_id: &str) -> std::path::PathBuf {
    crate::plugin_paths::plugin_config_dir(plugin_id)
}

pub(super) fn plugin_state_dir(plugin_id: &str) -> std::path::PathBuf {
    crate::plugin_paths::plugin_state_dir(plugin_id)
}

pub(super) fn ensure_plugin_user_dirs(plugin: &InstalledPluginInfo) -> std::io::Result<()> {
    crate::plugin_paths::ensure_plugin_user_dirs(&plugin.plugin_id)
}

/// How a plugin finds Apollo. The script on another machine sets its own.
pub(super) fn program_env() -> Option<(String, String)> {
    let program = crate::plugin_hooks::program()?;
    Some(("APOLLO_BIN_PATH".to_string(), program))
}

/// What the script gives a command of a plugin.
#[cfg(test)]
pub(super) fn plugin_env(plugin: &InstalledPluginInfo) -> Vec<(String, String)> {
    let mut env = plugin_path_env(plugin);
    env.push(("APOLLO_ENV".to_string(), "1".to_string()));
    env.push(("APOLLO_PLUGIN_ID".to_string(), plugin.plugin_id.clone()));
    env.extend(program_env());
    env
}

pub(super) fn plugin_path_env(plugin: &InstalledPluginInfo) -> Vec<(String, String)> {
    let config_dir = plugin_config_dir(&plugin.plugin_id);
    let state_dir = plugin_state_dir(&plugin.plugin_id);

    vec![
        ("APOLLO_PLUGIN_ROOT".to_string(), plugin.plugin_root.clone()),
        (
            "APOLLO_PLUGIN_CONFIG_DIR".to_string(),
            config_dir.display().to_string(),
        ),
        (
            "APOLLO_PLUGIN_STATE_DIR".to_string(),
            state_dir.display().to_string(),
        ),
    ]
}
