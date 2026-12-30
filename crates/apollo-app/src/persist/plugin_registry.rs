//! The installed plugins. All sessions of this machine share them, so they are in a file, which
//! commands without a running core change too; each session's core has a copy, the document
//! `tui.plugins`. `revision` goes up with every change, and the copy with the higher one counts.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::api::schema::InstalledPluginInfo;

pub const MANIFEST_UNAVAILABLE_WARNING_PREFIX: &str = "manifest unavailable: ";
pub(crate) const DOCUMENT: &str = "tui.plugins";
const REGISTRY_LOCK_FILE: &str = ".plugins.lock";
const SCHEMA: u32 = 1;
const TRIES: usize = 8;

/// The revision that this process's core has for sure. The first one is no revision.
static SHARED: AtomicU64 = AtomicU64::new(u64::MAX);

#[derive(Clone, Default, Serialize, Deserialize)]
struct Registry {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    plugins: Vec<Entry>,
    /// What a newer Apollo wrote.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    plugin: InstalledPluginInfo,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Registry {
    fn plugins(&self) -> Vec<InstalledPluginInfo> {
        self.plugins
            .iter()
            .map(|entry| entry.plugin.clone())
            .collect()
    }

    /// Takes over a changed list.
    fn change(&mut self, mut plugins: Vec<InstalledPluginInfo>) {
        plugins.sort_by(|left, right| left.plugin_id.cmp(&right.plugin_id));
        let mut before = std::mem::take(&mut self.plugins);
        self.plugins = plugins
            .into_iter()
            .map(|plugin| {
                let same = before
                    .iter()
                    .position(|entry| entry.plugin.plugin_id == plugin.plugin_id);
                Entry {
                    extra: same.map_or_else(Map::new, |at| before.swap_remove(at).extra),
                    plugin,
                }
            })
            .collect();
        self.schema = self.schema.max(SCHEMA);
        self.revision += 1;
    }
}

fn registry_path() -> PathBuf {
    crate::plugin_paths::managed_plugins_dir().join("registry.json")
}

fn registry_lock_path() -> PathBuf {
    crate::config::config_dir().join(REGISTRY_LOCK_FILE)
}

pub(crate) fn with_registry_lock<T>(
    operation: impl FnOnce() -> std::io::Result<T>,
) -> std::io::Result<T> {
    if crate::plugin_there::there().is_some() {
        // A lock on a file doesn't reach another machine. A change there looks at the file again.
        return operation();
    }
    let lock_path = registry_lock_path();
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;
    lock.lock()?;
    operation()
}

// Resolve the file link before replacing it, including a missing target in a
// stow-managed directory. Keep this separate from session persistence, which
// has its own write/error behavior.
fn resolve_write_target(path: &Path) -> std::io::Result<PathBuf> {
    let mut target = path.to_path_buf();
    for _ in 0..40 {
        let metadata = match std::fs::symlink_metadata(&target) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(target),
            Err(err) => return Err(err),
        };
        if !metadata.file_type().is_symlink() {
            return Ok(target);
        }
        let link = std::fs::read_link(&target)?;
        target = if link.is_absolute() {
            link
        } else {
            target.parent().unwrap_or_else(|| Path::new(".")).join(link)
        };
    }
    Err(std::io::Error::other("too many plugin registry symlinks"))
}

fn save_json_to_path<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> std::io::Result<()> {
    let target = resolve_write_target(path)?;
    let path = target.as_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(value)?;
    let tmp_path = path.with_extension("json.tmp");
    std::fs::write(&tmp_path, json)?;
    if let Err(err) = crate::platform::replace_file(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn save(registry: &Registry) -> std::io::Result<()> {
    save_json_to_path(&registry_path(), registry)
}

/// Changes the plugins, one process at a time.
pub fn update<T>(
    mut mutation: impl FnMut(&mut Vec<InstalledPluginInfo>) -> T,
) -> std::io::Result<(T, Vec<InstalledPluginInfo>)> {
    if let Some(there) = crate::plugin_there::there() {
        return update_there(&there, mutation);
    }
    with_registry_lock(|| {
        let mut registry = newest()?;
        let mut plugins = registry.plugins();
        let result = mutation(&mut plugins);
        registry.change(plugins);
        save(&registry)?;
        share(&registry);
        Ok((result, registry.plugins()))
    })
}

/// The same on another machine. Core there writes the file only if it still is as it was read, so
/// sessions and computers can't undo what another one did.
fn update_there<T>(
    there: &crate::plugin_there::There,
    mut mutation: impl FnMut(&mut Vec<InstalledPluginInfo>) -> T,
) -> std::io::Result<(T, Vec<InstalledPluginInfo>)> {
    for _ in 0..TRIES {
        let (text, mut registry) = newest_there(there)?;
        let mut plugins = registry.plugins();
        let result = mutation(&mut plugins);
        registry.change(plugins);
        if save_there(there, text.as_deref(), &registry)? {
            share(&registry);
            return Ok((result, registry.plugins()));
        }
    }
    Err(std::io::Error::other("others keep changing the plugins"))
}

/// Whether it was written: false when the file is no longer `before`.
fn save_there(
    there: &crate::plugin_there::There,
    before: Option<&str>,
    registry: &Registry,
) -> std::io::Result<bool> {
    let text = serde_json::to_string_pretty(registry)?;
    match there.replace(&registry_path(), before, &text) {
        Err(error) if is_conflict(&error) => Ok(false),
        written => written.map(|()| true),
    }
}

/// The file there and the registry with the last change.
fn newest_there(
    there: &crate::plugin_there::There,
) -> std::io::Result<(Option<String>, Registry)> {
    let text = match there.read(&registry_path()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let registry: Registry = text
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?
        .unwrap_or_default();
    let (copy, _) = copy_of_core()?;
    let newer = copy.revision > registry.revision;
    Ok((text, if newer { copy } else { registry }))
}

/// The list of plugins that v0.5.8 has.
pub(crate) fn file_of_before() -> PathBuf {
    crate::config::config_dir().join("plugins.json")
}

/// Adds the plugins of the file that Apollo had before, except those that are here already, and
/// leaves that file as it is. Gives the ids of the added ones; with `only_look`, nothing is added.
pub(crate) fn add_from(path: &Path, only_look: bool) -> std::io::Result<Vec<String>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let old: Vec<InstalledPluginInfo> = serde_json::from_str(&std::fs::read_to_string(path)?)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let add = |plugins: &mut Vec<InstalledPluginInfo>| {
        let new: Vec<_> = old
            .iter()
            .filter(|plugin| plugins.iter().all(|one| one.plugin_id != plugin.plugin_id))
            .cloned()
            .collect();
        let added = new.iter().map(|plugin| plugin.plugin_id.clone()).collect();
        plugins.extend(new);
        added
    };
    if only_look {
        return read(|mut plugins| Ok(add(&mut plugins)));
    }
    Ok(update(add)?.0)
}

pub fn try_load() -> std::io::Result<Vec<InstalledPluginInfo>> {
    read(Ok)
}

pub(crate) fn read<T>(
    operation: impl FnOnce(Vec<InstalledPluginInfo>) -> std::io::Result<T>,
) -> std::io::Result<T> {
    with_registry_lock(|| operation(newest()?.plugins()))
}

/// Load the global registry. Returns an empty vec on failure so a corrupt or
/// missing file never blocks a start; mutations still use strict reads.
pub fn load() -> Vec<InstalledPluginInfo> {
    match try_load() {
        Ok(plugins) => plugins,
        Err(err) => {
            tracing::error!(
                "cannot read the installed plugins: {}",
                crate::logging::known(&err)
            );
            Vec::new()
        }
    }
}

/// The plugins as they are now, also when another session changed them.
pub(crate) fn try_load_anew() -> std::io::Result<Vec<InstalledPluginInfo>> {
    SHARED.store(u64::MAX, Ordering::Relaxed);
    try_load()
}

fn load_from_path(path: &Path) -> std::io::Result<Registry> {
    if !path.exists() {
        return Ok(Registry::default());
    }
    let content = std::fs::read_to_string(path)?;
    serde_json::from_str(&content)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}

/// The registry with the last change, which file and core both have afterwards.
fn newest() -> std::io::Result<Registry> {
    if let Some(there) = crate::plugin_there::there() {
        if SHARED.load(Ordering::Relaxed) != u64::MAX {
            // It costs a trip, so only `try_load_anew` looks at the file again.
            return copy_of_core().map(|(copy, _)| copy);
        }
        let (text, registry) = newest_there(&there)?;
        if registry.revision > 0 && text.is_none() {
            // Somebody removed the file, and core still knows the plugins.
            save_there(&there, None, &registry)?;
        }
        share(&registry);
        return Ok(registry);
    }
    let registry = load_from_path(&registry_path())?;
    if crate::core::active().is_none() || registry.revision == SHARED.load(Ordering::Relaxed) {
        return Ok(registry);
    }
    match copy_of_core() {
        Ok((copy, _)) if copy.revision > registry.revision => {
            save(&copy)?;
            SHARED.store(copy.revision, Ordering::Relaxed);
            Ok(copy)
        }
        _ => {
            share(&registry);
            Ok(registry)
        }
    }
}

/// The document, and its version.
fn copy_of_core() -> std::io::Result<(Registry, u64)> {
    let core = crate::core::active().ok_or(std::io::ErrorKind::NotConnected)?;
    let mut answer = core.call("doc.get", json!({"name": DOCUMENT}))?;
    let version = answer["version"].as_u64().unwrap_or(0);
    let copy = match answer["value"].take() {
        Value::Null => Registry::default(),
        value => serde_json::from_value(value)?,
    };
    Ok((copy, version))
}

/// Gives core the registry. If that fails, the next process that looks does it.
fn share(registry: &Registry) {
    if crate::core::active().is_none() {
        return;
    }
    for _ in 0..TRIES {
        let written = copy_of_core().and_then(|(copy, version)| {
            if copy.revision >= registry.revision {
                return Ok(());
            }
            write_document(registry, version)
        });
        match written {
            Ok(()) => return SHARED.store(registry.revision, Ordering::Relaxed),
            Err(error) if is_conflict(&error) => {}
            Err(error) => {
                return crate::logging::core_failed!(
                    error,
                    "apollo-core has no copy of the plugins"
                )
            }
        }
    }
}

fn write_document(registry: &Registry, version: u64) -> std::io::Result<()> {
    let core = crate::core::active().ok_or(std::io::ErrorKind::NotConnected)?;
    let write = json!({"name": DOCUMENT, "value": registry, "version": version});
    core.call("doc.set", write).map(drop).map_err(Into::into)
}

fn is_conflict(error: &std::io::Error) -> bool {
    crate::core::CoreError::inside(error).is_some_and(|error| error.kind == "conflict")
}

/// Re-read each entry's manifest from disk using the provided reload function.
///
/// If the manifest parses successfully, replace cached fields but keep the
/// stored `enabled` flag.  If the file is gone or unparseable, keep the stored
/// entry and append a warning so `plugin.list` surfaces it.
pub fn reload_manifests(
    mut entries: Vec<InstalledPluginInfo>,
    reload_fn: impl Fn(&str, bool) -> Result<InstalledPluginInfo, String>,
) -> Vec<InstalledPluginInfo> {
    for entry in &mut entries {
        entry.warnings.clear();
        match reload_fn(&entry.manifest_path, entry.enabled) {
            Ok(mut fresh) => {
                fresh.enabled = entry.enabled;
                fresh.source = entry.source.clone();
                *entry = fresh;
            }
            Err(warn_msg) => {
                entry
                    .warnings
                    .push(format!("{MANIFEST_UNAVAILABLE_WARNING_PREFIX}{warn_msg}"));
            }
        }
    }
    entries
}

#[cfg(test)]
pub(crate) fn save_to_path(path: &Path, plugins: &[InstalledPluginInfo]) -> std::io::Result<()> {
    let mut registry = Registry::default();
    registry.change(plugins.to_vec());
    save_json_to_path(path, &registry)
}

#[cfg(test)]
pub(crate) fn plugins_in(path: &Path) -> Vec<InstalledPluginInfo> {
    load_from_path(path).unwrap().plugins()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_registry_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir()
            .join(format!(
                "apollo-registry-{name}-{}-{nanos}",
                std::process::id()
            ))
            .join("registry.json")
    }

    fn sample_plugin(id: &str) -> InstalledPluginInfo {
        InstalledPluginInfo {
            plugin_id: id.to_string(),
            name: "Test Plugin".to_string(),
            version: "0.1.0".to_string(),
            min_apollo_version: crate::build_info::BASE_VERSION.to_string(),
            description: None,
            manifest_path: format!("/tmp/{id}/apollo-plugin.toml"),
            plugin_root: format!("/tmp/{id}"),
            enabled: true,
            platforms: None,
            build: vec![],
            startup: vec![],
            actions: vec![],
            events: vec![],
            panes: vec![],
            link_handlers: vec![],
            source: Default::default(),
            warnings: vec![],
        }
    }

    #[test]
    fn a_change_keeps_what_a_newer_apollo_wrote() {
        let mut registry: Registry = serde_json::from_value(json!({
            "schema": 7, "revision": 4, "later": true, "plugins": [],
        }))
        .unwrap();
        let mut first = serde_json::to_value(sample_plugin("example.a")).unwrap();
        first["later"] = json!({"kept": 1});
        registry.plugins = vec![serde_json::from_value(first.clone()).unwrap()];

        let mut plugins = registry.plugins();
        plugins.insert(0, sample_plugin("example.b"));
        registry.change(plugins);

        let written = serde_json::to_value(&registry).unwrap();
        assert_eq!(
            (&written["schema"], &written["revision"], &written["later"]),
            (&json!(7), &json!(5), &json!(true))
        );
        assert_eq!(written["plugins"][0], first);
        assert_eq!(written["plugins"][1]["plugin_id"], "example.b");
    }

    #[test]
    fn the_file_of_before_is_read_and_left_alone() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let old = temp_registry_path("before");
        let base = old.parent().unwrap().to_path_buf();
        let previous_config_home = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &base);
        std::fs::create_dir_all(&base).unwrap();
        let mut here = sample_plugin("example.here");
        here.enabled = false;
        let mut there = here.clone();
        there.enabled = true;
        let text = serde_json::to_string(&[there, sample_plugin("example.new")]).unwrap();
        std::fs::write(&old, &text).unwrap();
        update(|plugins| plugins.push(here.clone())).unwrap();

        let looked = add_from(&old, true).unwrap();
        let before = try_load().unwrap().len();
        let added = [&old, &old, &base.join("none")].map(|path| add_from(path, false));
        let plugins = try_load();
        match previous_config_home {
            Some(previous) => std::env::set_var("XDG_CONFIG_HOME", previous),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }

        assert_eq!((looked, before), (vec!["example.new".to_string()], 1));
        let added = added.map(Result::unwrap);
        assert_eq!(added, [vec!["example.new".to_string()], vec![], vec![]]);
        let plugins = plugins.unwrap();
        assert_eq!(plugins.len(), 2);
        assert_eq!(plugins[0], here, "a plugin that is here stays as it is");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), text);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn save_and_load_roundtrip() {
        let path = temp_registry_path("roundtrip");
        let plugins = vec![sample_plugin("example.a"), sample_plugin("example.b")];

        save_to_path(&path, &plugins).unwrap();

        let loaded = plugins_in(&path);
        assert_eq!(loaded.len(), 2);
        let ids: Vec<_> = loaded.iter().map(|p| p.plugin_id.as_str()).collect();
        assert!(ids.contains(&"example.a"));
        assert!(ids.contains(&"example.b"));
    }

    #[test]
    fn missing_file_returns_empty() {
        let path = temp_registry_path("missing");
        let loaded = plugins_in(&path);
        assert!(loaded.is_empty());
    }

    #[test]
    fn corrupt_file_is_an_error_and_stays() {
        let path = temp_registry_path("corrupt");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let corrupt = b"this is not valid json {{{{";
        std::fs::write(&path, corrupt).unwrap();

        assert!(load_from_path(&path).is_err());
        assert_eq!(std::fs::read(path).unwrap(), corrupt);
    }

    #[test]
    fn reload_manifests_keeps_entry_with_warning_on_missing_manifest() {
        let entry = sample_plugin("example.missing");
        let entries = vec![entry];

        let result = reload_manifests(entries, |path, _enabled| {
            Err(format!("manifest not found at {path}"))
        });

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].plugin_id, "example.missing");
        assert!(!result[0].warnings.is_empty());
        assert!(result[0].warnings[0].contains("manifest not found"));
    }

    #[test]
    fn reload_manifests_uses_fresh_parse_and_keeps_enabled_flag() {
        let mut entry = sample_plugin("example.reload");
        entry.enabled = false;
        entry.source = crate::api::schema::PluginSourceInfo {
            kind: crate::api::schema::PluginSourceKind::Github,
            owner: Some("ogulcancelik".into()),
            repo: Some("apollo-plugin-examples".into()),
            subdir: Some("worktree-bootstrap".into()),
            requested_ref: Some("main".into()),
            resolved_commit: Some("abc123".into()),
            managed_path: Some("/tmp/apollo/plugins/github/example.reload".into()),
            installed_unix_ms: Some(42),
        };

        let result = reload_manifests(vec![entry], |_path, _enabled| {
            Ok(InstalledPluginInfo {
                plugin_id: "example.reload".to_string(),
                name: "Fresh Name".to_string(),
                version: "0.2.0".to_string(),
                min_apollo_version: crate::build_info::BASE_VERSION.to_string(),
                description: Some("refreshed".to_string()),
                manifest_path: "/tmp/example.reload/apollo-plugin.toml".to_string(),
                plugin_root: "/tmp/example.reload".to_string(),
                enabled: true, // caller would pass stored enabled; fresh parse returns true
                platforms: None,
                build: vec![],
                startup: vec![],
                actions: vec![],
                events: vec![],
                panes: vec![],
                link_handlers: vec![],
                source: Default::default(),
                warnings: vec![],
            })
        });

        assert_eq!(result[0].name, "Fresh Name");
        assert_eq!(result[0].version, "0.2.0");
        // enabled preserved from stored entry
        assert!(!result[0].enabled);
        assert_eq!(
            result[0].source.kind,
            crate::api::schema::PluginSourceKind::Github
        );
        assert_eq!(result[0].source.owner.as_deref(), Some("ogulcancelik"));
        assert!(result[0].warnings.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn save_preserves_relative_registry_symlink() {
        let path = temp_registry_path("relative-symlink");
        let root = path.parent().unwrap();
        let target = root.join("dotfiles/apollo/registry.json");
        save_to_path(&target, &[sample_plugin("example.first")]).unwrap();
        std::os::unix::fs::symlink("dotfiles/apollo/registry.json", &path).unwrap();

        let result = save_to_path(&path, &[sample_plugin("example.second")]);
        let preserved = std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink();
        let link_text = std::fs::read_link(&path);
        let loaded = plugins_in(&target);
        let same_content = std::fs::read(&path).unwrap() == std::fs::read(&target).unwrap();
        std::fs::remove_dir_all(root).unwrap();

        result.unwrap();
        assert!(preserved, "saving the registry must preserve its symlink");
        assert_eq!(
            link_text.unwrap(),
            Path::new("dotfiles/apollo/registry.json")
        );
        assert!(same_content);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].plugin_id, "example.second");
    }

    #[cfg(unix)]
    #[test]
    fn save_follows_absolute_and_relative_links_to_missing_target() {
        let path = temp_registry_path("dangling-chain");
        let root = path.parent().unwrap();
        let middle = root.join("links/registry.json");
        let target = root.join("dotfiles/apollo/registry.json");
        std::fs::create_dir_all(middle.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&middle, &path).unwrap();
        std::os::unix::fs::symlink("../dotfiles/apollo/registry.json", &middle).unwrap();

        save_to_path(&path, &[sample_plugin("example.new")]).unwrap();

        assert_eq!(std::fs::read_link(&path).unwrap(), middle);
        assert_eq!(
            std::fs::read_link(&middle).unwrap(),
            Path::new("../dotfiles/apollo/registry.json")
        );
        assert_eq!(plugins_in(&target)[0].plugin_id, "example.new");
        assert!(!target.with_extension("json.tmp").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn save_rejects_symlink_cycle_without_replacing_links() {
        let path = temp_registry_path("cycle");
        let root = path.parent().unwrap();
        let other = root.join("other.json");
        std::fs::create_dir_all(root).unwrap();
        std::os::unix::fs::symlink("other.json", &path).unwrap();
        std::os::unix::fs::symlink("registry.json", &other).unwrap();

        assert!(save_to_path(&path, &[sample_plugin("example.new")]).is_err());

        assert_eq!(std::fs::read_link(&path).unwrap(), Path::new("other.json"));
        assert_eq!(
            std::fs::read_link(&other).unwrap(),
            Path::new("registry.json")
        );
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 2);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn save_failure_preserves_symlink_and_target_directory() {
        let path = temp_registry_path("invalid-target");
        let root = path.parent().unwrap();
        let target = root.join("directory");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep"), "unchanged").unwrap();
        std::os::unix::fs::symlink("directory", &path).unwrap();

        assert!(save_to_path(&path, &[sample_plugin("example.new")]).is_err());

        assert_eq!(std::fs::read_link(&path).unwrap(), Path::new("directory"));
        assert_eq!(
            std::fs::read_to_string(target.join("keep")).unwrap(),
            "unchanged"
        );
        assert!(!target.with_extension("json.tmp").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn update_preserves_symlink_and_existing_plugin_settings() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let base = temp_registry_path("update");
        let base = base.parent().unwrap();
        let previous_config_home = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", base);
        let path = registry_path();
        let target = base.join("dotfiles/registry.json");
        let mut existing = sample_plugin("example.existing");
        existing.enabled = false;
        existing.source.kind = crate::api::schema::PluginSourceKind::Github;
        existing.source.owner = Some("example".into());
        save_to_path(&target, &[existing.clone()]).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();

        let result = update(|plugins| plugins.push(sample_plugin("example.added")));
        match previous_config_home {
            Some(previous) => std::env::set_var("XDG_CONFIG_HOME", previous),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }

        let (_, entries) = result.unwrap();
        assert_eq!(std::fs::read_link(&path).unwrap(), target);
        assert_eq!(entries[0].plugin_id, "example.added");
        assert_eq!(
            serde_json::to_value(&entries[1]).unwrap(),
            serde_json::to_value(existing).unwrap()
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            std::fs::read(&target).unwrap()
        );
        assert_eq!(plugins_in(&target).len(), 2);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn save_replaces_existing_registry_file() {
        let path = temp_registry_path("replace-existing");
        save_to_path(&path, &[sample_plugin("example.first")]).unwrap();
        save_to_path(&path, &[sample_plugin("example.second")]).unwrap();

        let loaded = plugins_in(&path);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].plugin_id, "example.second");
    }

    #[test]
    fn failed_save_preserves_previous_registry() {
        let path = temp_registry_path("failed-save");
        save_to_path(&path, &[sample_plugin("example.original")]).unwrap();
        let original = std::fs::read(&path).unwrap();
        std::fs::create_dir(path.with_extension("json.tmp")).unwrap();
        assert!(save_to_path(&path, &[sample_plugin("example.replacement")]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
