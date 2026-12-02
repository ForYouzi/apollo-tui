//! Layered config: herdr's config.toml is a read-only base; apollo's own
//! config.toml is the overlay that wins and is the only file apollo writes.

use std::path::{Path, PathBuf};

use tracing::warn;

use super::{model::LoadedConfig, Config};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LayerState {
    Missing,
    Ok,
    Broken(String),
}

/// One layer as `config check` reports it.
#[derive(Debug)]
pub(crate) struct LayerReport {
    pub(crate) name: &'static str,
    pub(crate) path: PathBuf,
    pub(crate) state: LayerState,
    /// This layer's own semantic problems, checked as if it stood alone.
    pub(crate) diagnostics: Vec<String>,
}

/// serde key aliases in model.rs: (section, alias, canonical key). Each
/// layer spells keys canonically before the merge, so an overlay key always
/// replaces the base's whole alias group.
pub(super) const KEY_ALIASES: &[(&str, &str, &str)] = &[
    ("advanced", "scrollback_lines", "scrollback_limit_bytes"),
    ("keys", "fullscreen", "zoom"),
];

/// herdr's config file, found as stock herdr finds it: `HERDR_CONFIG_PATH`,
/// else `$XDG_CONFIG_HOME/herdr/config.toml`, else the platform config dir
/// (`$HOME/.config/herdr` on unix, `%APPDATA%\herdr` on Windows).
pub(crate) fn base_config_path() -> PathBuf {
    let path = match std::env::var(super::BASE_CONFIG_PATH_ENV_VAR) {
        Ok(path) => PathBuf::from(path),
        Err(_) => super::io::herdr_config_dir().join("config.toml"),
    };
    // Unit tests never read the developer's real herdr config: the file
    // itself, links followed, must really be in temp. The fallback file is
    // checked the same way; if it leaks out of temp too, the base is a name
    // that does not exist.
    #[cfg(test)]
    if !super::io::is_test_temp(&path) {
        let dir = super::io::test_base_fallback_dir();
        let dir_is_link = std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_symlink());
        let fallback = dir.join("config.toml");
        if !dir_is_link && super::io::is_test_temp(&fallback) {
            return fallback;
        }
        return std::env::temp_dir().join(format!(
            "apollo-unit-no-herdr-{}-missing.toml",
            std::process::id()
        ));
    }
    path
}

/// The env var each layer's path comes from.
fn layer_env_var(name: &str) -> &'static str {
    if name == "base" {
        super::BASE_CONFIG_PATH_ENV_VAR
    } else {
        super::CONFIG_PATH_ENV_VAR
    }
}

/// Why the overlay's path from the environment cannot be used, if it can't.
pub(crate) fn overlay_env_problem() -> Option<String> {
    super::io::env_path_problem(super::CONFIG_PATH_ENV_VAR)
}

fn layer_paths() -> [(&'static str, PathBuf); 2] {
    [
        ("base", base_config_path()),
        ("overlay", super::config_path()),
    ]
}

/// The file a read of the layer at `path` reaches: the same resolution the
/// writer uses (`walk_path`), so reader and writer always mean one file.
pub(super) fn layer_read_target(path: &Path) -> std::io::Result<PathBuf> {
    crate::integration::walk_path(path).map(|walk| walk.real)
}

/// One layer, loaded and checked on its own.
struct Layer {
    table: toml::Table,
    /// Unknown keys and sections.
    diagnostics: Vec<String>,
    /// Semantic problems of this layer alone.
    semantic: Vec<String>,
}

/// One layer read, parsed, validated and rebased on its own. `Ok(None)` when
/// the file is missing; `Err` names the file. Reading runs no write guard and
/// never writes anything.
fn read_layer(name: &str, path: &Path) -> Result<Option<Layer>, String> {
    if let Some(problem) = super::io::env_path_problem(layer_env_var(name)) {
        return Err(problem);
    }
    // Unit tests read a base only when it really is in temp.
    #[cfg(test)]
    if name == "base" && !super::io::is_test_temp(path) {
        return Ok(None);
    }
    // The file the writer would replace, resolved by the same walker: a
    // path the kernel cannot open (`missing/..`) is a missing layer.
    let target = match layer_read_target(path) {
        Ok(target) => target,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("config read error: {}: {err}", path.display())),
    };
    let content = match super::io::read_optional_config(&target) {
        Ok(Some(content)) => content,
        Ok(None) => return Ok(None),
        Err(err) => return Err(format!("config read error: {}: {err}", path.display())),
    };
    let parse_error =
        |err: &dyn std::fmt::Display| format!("config parse error: {}: {err}", path.display());
    // shortcut: unknown-key diagnostics name the key, not the layer file.
    let diagnostics = super::io::layer_diagnostics(&content).map_err(|err| parse_error(&err))?;
    let mut table: toml::Table = content.parse().map_err(|err| parse_error(&err))?;
    rebase(&mut table, &layer_dir(path));
    normalize_aliases(&mut table);
    let semantic = toml::Value::Table(table.clone())
        .try_into::<Config>()
        .map_err(|err| parse_error(&err))?
        .collect_diagnostics();
    Ok(Some(Layer {
        table,
        diagnostics,
        semantic,
    }))
}

/// The absolute dir a layer's relative paths are relative to.
fn layer_dir(path: &Path) -> PathBuf {
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    };
    std::fs::canonicalize(&dir)
        .or_else(|_| std::path::absolute(&dir))
        .unwrap_or(dir)
}

/// Startup config plus each layer's state, for `config check`. A broken layer
/// is skipped with a diagnostic naming its file.
pub(crate) fn load_with_layers() -> (LoadedConfig, Vec<LayerReport>) {
    let read: Vec<_> = layer_paths()
        .into_iter()
        .map(|(name, path)| (name, read_layer(name, &path), path))
        .collect();
    let any_ok = read
        .iter()
        .any(|(_, result, _)| matches!(result, Ok(Some(_))));
    let mut merged = toml::Table::new();
    let mut diagnostics = Vec::new();
    let mut reports = Vec::new();
    for (name, result, path) in read {
        let (state, layer_diagnostics) = match result {
            Ok(None) => (LayerState::Missing, Vec::new()),
            Ok(Some(layer)) => {
                merge(&mut merged, layer.table);
                diagnostics.extend(layer.diagnostics);
                (LayerState::Ok, layer.semantic)
            }
            Err(err) => {
                warn!(layer = name, err = %err, "config layer skipped");
                let impact = if any_ok {
                    "skipping this file"
                } else {
                    "using defaults"
                };
                let diagnostic = format!("{err}; {impact}");
                diagnostics.push(diagnostic.clone());
                (LayerState::Broken(diagnostic), Vec::new())
            }
        };
        reports.push(LayerReport {
            name,
            path,
            state,
            diagnostics: layer_diagnostics,
        });
    }
    let config = match toml::Value::Table(merged).try_into::<Config>() {
        Ok(config) => config,
        Err(err) => {
            diagnostics.push(format!("config merge error: {err}; using defaults"));
            Config::default()
        }
    };
    diagnostics.extend(config.collect_diagnostics());
    let loaded = LoadedConfig {
        config,
        diagnostics,
        invalid_sections: Vec::new(),
    };
    (loaded, reports)
}

pub(crate) fn load_merged() -> LoadedConfig {
    load_with_layers().0
}

/// Live reload: any present layer that fails on its own keeps the current
/// config, with a diagnostic naming the file.
pub(crate) fn load_live_merged() -> Result<LoadedConfig, Vec<String>> {
    let mut merged = toml::Table::new();
    let mut errors = Vec::new();
    for (name, path) in layer_paths() {
        match read_layer(name, &path) {
            Ok(None) => {}
            Ok(Some(layer)) => merge(&mut merged, layer.table),
            Err(err) => errors.push(format!("{err}; keeping current config")),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    super::io::load_live_config_from_table(&merged)
}

/// Errors unless a write at `path` reaches only apollo's overlay: never
/// herdr's base (through symlinks or hard links too), never herdr's roots.
pub(crate) fn guard_overlay_write(path: &Path) -> Result<(), String> {
    overlay_write_target(path).map(|_| ())
}

/// The file a write at `path` replaces, after the overlay write guard.
// shortcut: check-then-write is not atomic; a link swapped in between is not
// caught. Single-user trust, as the T2 root guard documents.
pub(super) fn overlay_write_target(path: &Path) -> Result<PathBuf, String> {
    // The same rule as reads: an env path with `.` or `..` is never used.
    for var in [super::CONFIG_PATH_ENV_VAR, super::BASE_CONFIG_PATH_ENV_VAR] {
        if let Some(problem) = super::io::env_path_problem(var) {
            return Err(problem);
        }
    }
    if super::io::has_dot_segment(path) {
        return Err(format!(
            "{} must not contain '.' or '..' components",
            path.display()
        ));
    }
    let chain = crate::integration::resolve_config_target_chain(path)
        .map_err(|err| format!("failed to read config {}: {err}", path.display()))?;
    let target = chain.last().cloned().unwrap_or_else(|| path.to_path_buf());
    // The path itself and every link on the way, not only where they lead.
    for entry in &chain {
        refuse_stock_location(entry)?;
    }
    super::refuse_stock_target(&target).map_err(|err| err.to_string())?;
    refuse_base(path, &target, real_location(&target))?;
    Ok(target)
}

/// Errors unless a new backup file may be created at `path` itself. The
/// caller creates it exclusively, so no link at `path` is ever followed.
pub(super) fn refuse_backup_location(path: &Path) -> Result<(), String> {
    refuse_stock_location(path)?;
    refuse_base(path, path, entry_location(path))
}

/// Errors when the entry `path` sits in herdr's roots, lexically or through
/// its real parent dir. A link at `path` itself is not followed.
fn refuse_stock_location(path: &Path) -> Result<(), String> {
    super::io::refuse_stock_entry(path).map_err(|err| err.to_string())?;
    let lexical = super::io::lexical_path(path);
    if super::io::stock_roots()
        .iter()
        .any(|root| path_within(&lexical, &super::io::lexical_path(root)))
    {
        return Err(format!(
            "{} is in herdr's own directory; refusing",
            path.display()
        ));
    }
    Ok(())
}

/// Errors when `location`, the real place a write at `path` lands, is
/// herdr's base or inside it, or `target` is the base through a hard link.
/// A missing base cannot be compared by inode, so below its deepest
/// existing dir the names are compared strictly: any non-ASCII name there
/// is refused, and ASCII names (case folded on macOS and Windows) at, above
/// or below the base path are refused.
fn refuse_base(path: &Path, target: &Path, location: PathBuf) -> Result<(), String> {
    let base = base_config_path();
    let base_real = real_location(&base);
    let refused = |why: &str| {
        Err(format!(
            "refusing to write {}: {why} herdr's base config {}, which apollo only reads",
            path.display(),
            base.display()
        ))
    };
    if path_within(&location, &base_real) || same_existing_file(target, &base_real) {
        return refused("it is, or is inside,");
    }
    if std::fs::symlink_metadata(&base_real).is_ok() {
        return Ok(());
    }
    let Some(anchor) = base_real
        .ancestors()
        .skip(1)
        .find(|dir| std::fs::symlink_metadata(dir).is_ok())
    else {
        return Ok(());
    };
    if !path_within(&location, anchor) {
        return Ok(());
    }
    let depth = anchor.components().count();
    let rest = |path: &Path| -> Vec<std::ffi::OsString> {
        path.components()
            .skip(depth)
            .map(|part| part.as_os_str().to_owned())
            .collect()
    };
    let (base_rest, over_rest) = (rest(&base_real), rest(&location));
    if base_rest
        .iter()
        .chain(&over_rest)
        .any(|part| !part.to_str().is_some_and(str::is_ascii))
    {
        return refused(
            "a name below the deepest existing dir is non-ASCII, so it may be the same file as",
        );
    }
    let fold = |part: &std::ffi::OsString| {
        let part = part.to_str().unwrap_or_default();
        if super::io::CASE_INSENSITIVE {
            part.to_ascii_lowercase()
        } else {
            part.to_owned()
        }
    };
    let base_keys: Vec<_> = base_rest.iter().map(fold).collect();
    let over_keys: Vec<_> = over_rest.iter().map(fold).collect();
    let shared = base_keys.len().min(over_keys.len());
    if base_keys[..shared] == over_keys[..shared] {
        return refused("it is at, above or below the path of");
    }
    Ok(())
}

/// Same existing file: same device and inode.
fn same_existing_file(a: &Path, b: &Path) -> bool {
    let (Ok(left), Ok(right)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (left.dev(), left.ino()) == (right.dev(), right.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = (left, right);
        // shortcut: no portable file id on Windows. A hard-linked overlay
        // cannot be told apart from the base, so any file with more than
        // one link counts as the base.
        !matches!(crate::platform::config_file_link_count(a), Ok(1))
            || matches!(
                (std::fs::canonicalize(a), std::fs::canonicalize(b)),
                (Ok(left), Ok(right)) if left == right
            )
    }
}

/// Where `path` really is: existing parts and links resolved, missing tail
/// kept.
fn real_location(path: &Path) -> PathBuf {
    super::io::real_path(path).unwrap_or_else(|| super::io::lexical_path(path))
}

/// Where the entry `path` itself is: its real parent dir plus its name.
fn entry_location(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real_location(parent).join(name),
        _ => real_location(path),
    }
}

use super::io::path_within;

/// Overlay wins: tables merge key by key; anything else replaces.
fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(base_table)), toml::Value::Table(over_table)) => {
                merge(base_table, over_table);
            }
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Spells each aliased key by its canonical name. A layer that used both
/// spellings already failed validation on its own.
fn normalize_aliases(table: &mut toml::Table) {
    for (section, alias, canonical) in KEY_ALIASES {
        let Some(section) = table.get_mut(*section).and_then(toml::Value::as_table_mut) else {
            continue;
        };
        if section.contains_key(*canonical) {
            continue;
        }
        if let Some(value) = section.remove(*alias) {
            section.insert((*canonical).to_string(), value);
        }
    }
}

/// `~`, `~/…` and, on Windows, `~\\…` name the home dir. Any other leading `~`
/// (`~bell.mp3`) is an ordinary relative name.
pub(super) fn names_home(text: &str) -> bool {
    text == "~" || text.starts_with("~/") || (cfg!(windows) && text.starts_with("~\\"))
}

/// Makes a layer's relative paths absolute under that layer's own dir.
fn rebase(table: &mut toml::Table, dir: &Path) {
    let rebase_value = |value: &mut toml::Value| {
        if let toml::Value::String(text) = value {
            if Path::new(text.as_str()).is_relative() && !names_home(text) {
                *text = dir.join(text.as_str()).to_string_lossy().into_owned();
            }
        }
    };
    let sound = table
        .get_mut("ui")
        .and_then(|ui| ui.get_mut("sound"))
        .and_then(toml::Value::as_table_mut);
    if let Some(sound) = sound {
        for key in ["path", "done_path", "request_path"] {
            if let Some(value) = sound.get_mut(key) {
                rebase_value(value);
            }
        }
    }
    let directory = table
        .get_mut("worktrees")
        .and_then(|worktrees| worktrees.get_mut("directory"));
    if let Some(value) = directory {
        rebase_value(value);
    }
}

mod check;
pub(crate) use check::check_layers;

#[cfg(test)]
mod tests;
