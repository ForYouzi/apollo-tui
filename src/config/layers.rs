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
    // itself, links followed, must really be in temp.
    #[cfg(test)]
    if !super::io::is_test_temp(&path) {
        return super::io::test_base_fallback_dir().join("config.toml");
    }
    path
}

fn layer_paths() -> [(&'static str, PathBuf); 2] {
    [
        ("base", base_config_path()),
        ("overlay", super::config_path()),
    ]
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
fn read_layer(path: &Path) -> Result<Option<Layer>, String> {
    let content = match super::io::read_optional_config(path) {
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
        .map(|(name, path)| (name, read_layer(&path), path))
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
    for (_, path) in layer_paths() {
        match read_layer(&path) {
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
/// herdr's base or inside it (whether the base exists or not), when it may
/// name the missing base under another spelling, or when `target` is the
/// base file through a hard link.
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
    // A missing base cannot be compared by inode. In its own dir, a name may
    // be the same file under another spelling on APFS or NTFS.
    let base_missing = std::fs::symlink_metadata(&base_real).is_err();
    if let (true, Some(base_dir), Some(base_name), Some(dir), Some(name)) = (
        base_missing,
        base_real.parent(),
        base_real.file_name(),
        location.parent(),
        location.file_name(),
    ) {
        if same_dir(dir, base_dir) && !surely_distinct_names(name, base_name) {
            let ascii = name.to_str().is_some_and(str::is_ascii)
                && base_name.to_str().is_some_and(str::is_ascii);
            return refused(if ascii {
                "its name differs only in case from"
            } else {
                "its name or the base's is non-ASCII, so it may be the same file as"
            });
        }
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

/// Whether two real dirs are the same dir.
fn same_dir(a: &Path, b: &Path) -> bool {
    path_within(a, b) && path_within(b, a)
}

/// Names that can only name different files in one dir, on any filesystem:
/// both pure ASCII, and different even with ASCII case folded. Anything else
/// may be one file on APFS or NTFS (Unicode normalization or case folding).
fn surely_distinct_names(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    match (a.to_str(), b.to_str()) {
        (Some(a), Some(b)) if a.is_ascii() && b.is_ascii() => !a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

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
