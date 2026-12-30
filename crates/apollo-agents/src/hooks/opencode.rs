//! The settings of OpenCode, whose TUI loads a plugin of ours. They can have comments.

use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstInputValue, CstRootNode};
use serde_json::Value;

use super::draft::Draft;

const TUI_CONFIG_NAME: &str = "tui.jsonc";

fn tui_configs(draft: &Draft<'_>, folder: &str) -> [String; 2] {
    [TUI_CONFIG_NAME, "tui.json"].map(|name| draft.machine.join(folder, name))
}

fn cli_config(draft: &Draft<'_>, folder: &str) -> String {
    draft.machine.join(folder, "cli.json")
}

pub(super) fn validate_tui_plugin_config(draft: &Draft<'_>, folder: &str) -> Result<(), String> {
    let tui = tui_configs(draft, folder).map(|path| (path, "plugin"));
    for (path, key) in tui
        .into_iter()
        .chain([(cli_config(draft, folder), "plugins")])
    {
        let Some(content) = draft.text(&path)? else {
            continue;
        };
        let object = root_object(&parse_root(&content, &path)?, &path)?;
        if object
            .get(key)
            .is_some_and(|property| property.array_value().is_none())
        {
            return Err(invalid_plugin_list(&path));
        }
    }
    Ok(())
}

/// The file that names the plugin.
pub(super) fn add_tui_plugin(
    draft: &mut Draft<'_>,
    folder: &str,
    plugin_spec: &str,
) -> Result<String, String> {
    let paths = tui_configs(draft, folder);
    if let Some(path) = paths
        .iter()
        .find(|path| plugin_is_configured(draft, path, "plugin", plugin_spec))
    {
        return Ok(path.clone());
    }
    // Keep tui.json absent on fresh installs so OpenCode can migrate its settings.
    let [path, _] = paths;
    add_plugin(draft, &path, "plugin", plugin_spec)?;
    Ok(path)
}

/// False when OpenCode has to start once before.
pub(super) fn add_cli_plugin(
    draft: &mut Draft<'_>,
    folder: &str,
    state: &str,
    plugin_spec: &str,
) -> Result<bool, String> {
    let path = cli_config(draft, folder);
    // OpenCode imports V1 TUI preferences (`tui.json`, `kv.json`) into cli.json on
    // its first V2 start, but only while cli.json is absent. Defer registration
    // while those sources still exist so we do not skip the migration; otherwise
    // create cli.json ourselves, since OpenCode will never do it for a fresh V2
    // install with nothing to migrate.
    let old = [
        draft.machine.join(folder, "tui.json"),
        draft.machine.join(state, "kv.json"),
    ];
    if !draft.exists(&path)? && (draft.exists(&old[0])? || draft.exists(&old[1])?) {
        return Ok(false);
    }
    add_plugin(draft, &path, "plugins", plugin_spec)?;
    Ok(true)
}

fn add_plugin(
    draft: &mut Draft<'_>,
    path: &str,
    key: &str,
    plugin_spec: &str,
) -> Result<(), String> {
    let content = draft.text(path)?.unwrap_or_else(|| "{}\n".to_string());
    let root = parse_root(&content, path)?;
    let object = root_object(&root, path)?;
    match object.get(key) {
        Some(property) => {
            let plugins = property
                .array_value()
                .ok_or_else(|| invalid_plugin_list(path))?;
            if plugins.elements().iter().any(|entry| {
                entry
                    .to_serde_value()
                    .is_some_and(|entry| plugin_entry_matches(&entry, plugin_spec))
            }) {
                return Ok(());
            }
            plugins.append(CstInputValue::String(plugin_spec.to_string()));
        }
        None => {
            object.append(
                key,
                CstInputValue::Array(vec![CstInputValue::String(plugin_spec.to_string())]),
            );
        }
    }
    draft.change(path, root.to_string())?;
    Ok(())
}

/// The files that named the plugin. One that can't be read stays, and the others are changed.
pub(super) fn remove_plugins(
    draft: &mut Draft<'_>,
    folder: &str,
    tui_spec: &str,
    cli_spec: &str,
) -> Vec<String> {
    let cli = cli_config(draft, folder);
    if let Err(why) = remove_plugin(draft, &cli, "plugins", cli_spec) {
        draft.trouble(why);
    }
    let mut changed = Vec::new();
    for path in tui_configs(draft, folder) {
        match remove_plugin(draft, &path, "plugin", tui_spec) {
            Ok(true) => changed.push(path),
            Ok(false) => {}
            Err(why) => draft.trouble(why),
        }
    }
    changed
}

fn remove_plugin(
    draft: &mut Draft<'_>,
    path: &str,
    key: &str,
    plugin_spec: &str,
) -> Result<bool, String> {
    let Some(content) = draft.text(path)? else {
        return Ok(false);
    };
    let root = parse_root(&content, path)?;
    let object = root_object(&root, path)?;
    let Some(property) = object.get(key) else {
        return Ok(false);
    };
    let plugins = property
        .array_value()
        .ok_or_else(|| invalid_plugin_list(path))?;
    let mut removed = false;
    for entry in plugins.elements() {
        if entry
            .to_serde_value()
            .is_some_and(|entry| plugin_entry_matches(&entry, plugin_spec))
        {
            entry.remove();
            removed = true;
        }
    }
    if !removed {
        return Ok(false);
    }
    if plugins.elements().is_empty() {
        property.remove();
    }
    draft.change(path, root.to_string())
}

pub(super) fn tui_plugin_is_configured(draft: &Draft<'_>, folder: &str, plugin_spec: &str) -> bool {
    tui_configs(draft, folder)
        .iter()
        .any(|path| plugin_is_configured(draft, path, "plugin", plugin_spec))
}

pub(super) fn cli_plugin_is_configured(draft: &Draft<'_>, folder: &str, plugin_spec: &str) -> bool {
    plugin_is_configured(draft, &cli_config(draft, folder), "plugins", plugin_spec)
}

fn plugin_is_configured(draft: &Draft<'_>, path: &str, key: &str, plugin_spec: &str) -> bool {
    let Ok(Some(content)) = draft.text(path) else {
        return false;
    };
    let Ok(object) = parse_root(&content, path).and_then(|root| root_object(&root, path)) else {
        return false;
    };
    object
        .get(key)
        .and_then(|property| property.array_value())
        .is_some_and(|plugins| {
            plugins.elements().iter().any(|entry| {
                entry
                    .to_serde_value()
                    .is_some_and(|entry| plugin_entry_matches(&entry, plugin_spec))
            })
        })
}

fn parse_root(content: &str, path: &str) -> Result<CstRootNode, String> {
    CstRootNode::parse(content, &jsonc_parse_options())
        .map_err(|err| format!("failed to parse OpenCode TUI config at {path}: {err}"))
}

fn root_object(root: &CstRootNode, path: &str) -> Result<jsonc_parser::cst::CstObject, String> {
    root.value()
        .and_then(|value| value.as_object())
        .ok_or_else(|| invalid_root(path))
}

fn jsonc_parse_options() -> ParseOptions {
    ParseOptions {
        allow_comments: true,
        allow_loose_object_property_names: false,
        allow_trailing_commas: true,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    }
}

fn plugin_entry_matches(entry: &Value, plugin_spec: &str) -> bool {
    entry.as_str() == Some(plugin_spec)
        || entry.get("package").and_then(Value::as_str) == Some(plugin_spec)
        || entry
            .as_array()
            .and_then(|parts| parts.first())
            .and_then(Value::as_str)
            == Some(plugin_spec)
}

fn invalid_root(path: &str) -> String {
    format!("OpenCode TUI config at {path} must be a JSON object")
}

fn invalid_plugin_list(path: &str) -> String {
    format!("OpenCode TUI config plugin list at {path} must be an array")
}
