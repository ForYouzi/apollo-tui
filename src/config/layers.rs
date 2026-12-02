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
}

/// herdr's config file, found as stock herdr finds it: `HERDR_CONFIG_PATH`,
/// else `$XDG_CONFIG_HOME/herdr/config.toml`, else the platform config dir
/// (`$HOME/.config/herdr` on unix, `%APPDATA%\\herdr` on Windows).
pub(crate) fn base_config_path() -> PathBuf {
    if let Ok(path) = std::env::var(super::BASE_CONFIG_PATH_ENV_VAR) {
        let path = PathBuf::from(path);
        // Unit tests never read the developer's real herdr config.
        #[cfg(all(test, not(windows)))]
        if !super::io::is_test_temp(&path) {
            return std::env::temp_dir().join("herdr/config.toml");
        }
        return path;
    }
    super::io::herdr_config_dir().join("config.toml")
}

fn layer_paths() -> [(&'static str, PathBuf); 2] {
    [
        ("base", base_config_path()),
        ("overlay", super::config_path()),
    ]
}

/// One layer read, parsed, validated and rebased on its own. `Ok(None)` when
/// the file is missing; `Err` names the file. Reading never writes anything.
fn read_layer(name: &str, path: &Path) -> Result<Option<(toml::Table, Vec<String>)>, String> {
    if name == "overlay" {
        // The overlay is the file apollo writes, so it may not be herdr's.
        super::refuse_stock_target(path).map_err(|err| format!("config refused: {err}"))?;
    }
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
    rebase(&mut table, path.parent().unwrap_or(Path::new("")));
    Ok(Some((table, diagnostics)))
}

/// Startup config plus each layer's state, for `config check`. A broken layer
/// is skipped with a diagnostic naming its file.
pub(crate) fn load_with_layers() -> (LoadedConfig, Vec<LayerReport>) {
    let read: Vec<_> = layer_paths()
        .into_iter()
        .map(|(name, path)| {
            let result = read_layer(name, &path);
            (name, path, result)
        })
        .collect();
    let any_ok = read
        .iter()
        .any(|(_, _, result)| matches!(result, Ok(Some(_))));
    let mut merged = toml::Table::new();
    let mut diagnostics = Vec::new();
    let mut reports = Vec::new();
    for (name, path, result) in read {
        let state = match result {
            Ok(None) => LayerState::Missing,
            Ok(Some((table, layer_diagnostics))) => {
                merge(&mut merged, table);
                diagnostics.extend(layer_diagnostics);
                LayerState::Ok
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
                LayerState::Broken(diagnostic)
            }
        };
        reports.push(LayerReport { name, path, state });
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
            Ok(Some((table, _))) => merge(&mut merged, table),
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
    let target = crate::integration::resolve_config_target(path)
        .map_err(|err| format!("failed to read config {}: {err}", path.display()))?;
    for candidate in [path, target.as_path()] {
        super::refuse_stock_target(candidate).map_err(|err| err.to_string())?;
    }
    let base = base_config_path();
    let base_target =
        crate::integration::resolve_config_target(&base).unwrap_or_else(|_| base.clone());
    if same_file(&target, &base_target) {
        return Err(format!(
            "refusing to write {}: it is herdr's base config {}, which apollo only reads",
            path.display(),
            base.display()
        ));
    }
    Ok(target)
}

/// Same file when both exist (same device and inode); else the same location
/// (real parent dir plus file name).
fn same_file(a: &Path, b: &Path) -> bool {
    if let (Ok(left), Ok(right)) = (std::fs::metadata(a), std::fs::metadata(b)) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            return (left.dev(), left.ino()) == (right.dev(), right.ino());
        }
        #[cfg(not(unix))]
        {
            let _ = (left, right);
            // shortcut: no portable file id on Windows. A hard-linked overlay
            // cannot be told apart from the base, so any file with more than
            // one link counts as the base.
            if !matches!(crate::platform::config_file_link_count(a), Ok(1)) {
                return true;
            }
            return matches!(
                (std::fs::canonicalize(a), std::fs::canonicalize(b)),
                (Ok(left), Ok(right)) if left == right
            );
        }
    }
    real_location(a) == real_location(b)
}

#[cfg(unix)]
fn real_location(path: &Path) -> PathBuf {
    super::io::resolve_path(path, 0).map_or_else(|| path.to_path_buf(), |(real, _)| real)
}

#[cfg(not(unix))]
fn real_location(path: &Path) -> PathBuf {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .and_then(|parent| std::fs::canonicalize(parent).ok())
        .zip(path.file_name())
        .map(|(parent, name)| parent.join(name))
        .unwrap_or_else(|| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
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

/// Makes a layer's relative paths relative to that layer's own dir.
fn rebase(table: &mut toml::Table, dir: &Path) {
    let rebase_value = |value: &mut toml::Value| {
        if let toml::Value::String(text) = value {
            if Path::new(text.as_str()).is_relative() && !text.starts_with('~') {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::config::{
        config_path, test_config_env_lock, write_edit, ConfigEdit, TempAppRoot, TestEnv,
        ToastDelivery, BASE_CONFIG_PATH_ENV_VAR, CONFIG_PATH_ENV_VAR,
    };

    fn table(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn merge_nested_tables_arrays_and_scalars_replace() {
        let mut base = table("a = 1\narr = [1, 2]\n[s]\nq = 1\n[t]\nx = 1\ny = 1\n[t.n]\nk = 1\n");
        let over = table("arr = [3]\ns = 5\n[t]\ny = 2\n[t.n]\nj = 2\n");
        merge(&mut base, over);
        assert_eq!(
            base,
            table("a = 1\narr = [3]\ns = 5\n[t]\nx = 1\ny = 2\n[t.n]\nk = 1\nj = 2\n")
        );
    }

    /// Layer paths under a fresh app root; env restored on drop.
    #[cfg(unix)]
    struct Layers {
        _env: TestEnv,
        root: TempAppRoot,
        base: PathBuf,
        overlay: PathBuf,
    }

    #[cfg(unix)]
    impl Layers {
        fn new(name: &str) -> Self {
            let root = TempAppRoot::new(name);
            let base = root.root.join("b/config.toml");
            let overlay = root.root.join("o/config.toml");
            let env = TestEnv::set(&[
                (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
                (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
            ]);
            Self {
                _env: env,
                root,
                base,
                overlay,
            }
        }
    }

    #[cfg(unix)]
    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[cfg(unix)]
    fn running_as_root() -> bool {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }

    #[cfg(unix)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Missing,
        Malformed,
        Unreadable,
        WrongType,
    }

    #[cfg(unix)]
    fn write_case(path: &Path, case: Case) {
        use std::os::unix::fs::PermissionsExt;
        match case {
            Case::Missing => {}
            Case::Malformed => write(path, "[ui\nconfirm_close = false\n"),
            Case::Unreadable => {
                write(path, "[ui]\nconfirm_close = false\n");
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
            }
            Case::WrongType => write(path, "[ui]\nmouse_capture = \"x\"\n"),
        }
    }

    #[cfg(unix)]
    const BASE_GOOD: &str = "[ui]\nconfirm_close = false\n";
    #[cfg(unix)]
    const OVERLAY_GOOD: &str = "[ui]\nprompt_new_workspace_name = true\n";

    #[cfg(unix)]
    #[test]
    fn layer_failure_matrix() {
        let _guard = test_config_env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        for broken_base in [true, false] {
            for case in [
                Case::Missing,
                Case::Malformed,
                Case::Unreadable,
                Case::WrongType,
            ] {
                if case == Case::Unreadable && running_as_root() {
                    continue;
                }
                let layers = Layers::new("matrix");
                let (broken, good, good_text) = if broken_base {
                    (&layers.base, &layers.overlay, OVERLAY_GOOD)
                } else {
                    (&layers.overlay, &layers.base, BASE_GOOD)
                };
                write(good, good_text);
                write_case(broken, case);
                let label = format!("broken {} {case:?}", broken.display());

                let startup = load_merged();
                if broken_base {
                    assert!(startup.config.ui.prompt_new_workspace_name, "{label}");
                    assert!(startup.config.ui.confirm_close, "{label}");
                } else {
                    assert!(!startup.config.ui.confirm_close, "{label}");
                    assert!(!startup.config.ui.prompt_new_workspace_name, "{label}");
                }
                assert!(startup.config.ui.mouse_capture, "{label}");
                let names_file =
                    |diagnostic: &String| diagnostic.contains(&broken.display().to_string());
                if case == Case::Missing {
                    assert!(
                        startup.diagnostics.is_empty(),
                        "{label}: {:?}",
                        startup.diagnostics
                    );
                } else {
                    assert!(
                        startup.diagnostics.iter().any(names_file),
                        "{label}: {:?}",
                        startup.diagnostics
                    );
                }

                match (case, load_live_merged()) {
                    (Case::Missing, Ok(loaded)) => {
                        assert_eq!(
                            loaded.config.ui.prompt_new_workspace_name, broken_base,
                            "{label}"
                        );
                        assert_eq!(loaded.config.ui.confirm_close, broken_base, "{label}");
                    }
                    (Case::Missing, Err(err)) => panic!("{label}: {err:?}"),
                    (_, Ok(_)) => panic!("{label}: reload must keep the current config"),
                    (_, Err(err)) => assert!(
                        err.iter().any(|diagnostic| names_file(diagnostic)
                            && diagnostic.contains("keeping current config")),
                        "{label}: {err:?}"
                    ),
                }
            }
        }

        let layers = Layers::new("matrix-both");
        write_case(&layers.base, Case::Malformed);
        write_case(&layers.overlay, Case::WrongType);
        let startup = load_merged();
        assert!(startup.config.ui.confirm_close);
        assert!(!startup.config.ui.prompt_new_workspace_name);
        assert!(startup.config.ui.mouse_capture);
        for path in [&layers.base, &layers.overlay] {
            assert!(
                startup
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.contains(&path.display().to_string())),
                "{}: {:?}",
                path.display(),
                startup.diagnostics
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn relative_paths_rebased_per_layer() {
        let _guard = test_config_env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let layers = Layers::new("rebase");
        let base_dir = layers.base.parent().unwrap().to_path_buf();
        let overlay_dir = layers.overlay.parent().unwrap().to_path_buf();
        write(
            &layers.base,
            "[ui.sound]\npath = \"sounds/all.mp3\"\n[worktrees]\ndirectory = \"wt\"\n",
        );
        write(
            &layers.overlay,
            "[ui.sound]\ndone_path = \"done.mp3\"\nrequest_path = \"/abs/r.mp3\"\n",
        );
        for config in [load_merged().config, load_live_merged().unwrap().config] {
            let sound = &config.ui.sound;
            assert_eq!(sound.path, Some(base_dir.join("sounds/all.mp3")));
            assert_eq!(sound.done_path, Some(overlay_dir.join("done.mp3")));
            assert_eq!(sound.request_path, Some(PathBuf::from("/abs/r.mp3")));
            assert_eq!(
                PathBuf::from(&config.worktrees.directory),
                base_dir.join("wt")
            );
        }

        write(&layers.overlay, "[worktrees]\ndirectory = \"~/x\"\n");
        assert_eq!(load_merged().config.worktrees.directory, "~/x");
        assert_eq!(
            load_live_merged().unwrap().config.worktrees.directory,
            "~/x"
        );
    }

    #[cfg(unix)]
    #[test]
    fn default_paths_without_env() {
        let _guard = test_config_env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let root = TempAppRoot::new("defaults");
        let _env = TestEnv::set(&[
            (CONFIG_PATH_ENV_VAR, None),
            (BASE_CONFIG_PATH_ENV_VAR, None),
            ("XDG_CONFIG_HOME", None),
            ("HOME", Some(root.root.as_os_str())),
        ]);
        assert_eq!(
            base_config_path(),
            root.root.join(".config/herdr/config.toml")
        );
        assert_eq!(
            config_path(),
            root.root.join(format!(
                ".config/{}/config.toml",
                crate::config::app_dir_name()
            ))
        );
        assert!(crate::config::app_dir_name().starts_with("apollo"));
    }

    #[cfg(unix)]
    fn identity(path: &Path) -> (u64, Vec<u8>) {
        use std::os::unix::fs::MetadataExt;
        (
            std::fs::metadata(path).unwrap().ino(),
            std::fs::read(path).unwrap(),
        )
    }

    #[cfg(unix)]
    fn save() -> Result<(), String> {
        write_edit(ConfigEdit::ToastDelivery(ToastDelivery::Herdr))
    }

    #[cfg(unix)]
    #[test]
    fn write_guard_matrix() {
        use std::os::unix::fs::symlink;
        let _guard = test_config_env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let layers = Layers::new("guard");
        let root = layers.root.root.clone();
        write(&layers.base, "[keys]\nprefix = \"ctrl+a\"\n");
        let before = identity(&layers.base);

        let link = root.join("o/link.toml");
        let hard = root.join("o/hard.toml");
        std::fs::create_dir_all(root.join("o")).unwrap();
        symlink(&layers.base, &link).unwrap();
        std::fs::hard_link(&layers.base, &hard).unwrap();
        for overlay in [&layers.base, &link, &hard] {
            let _env = TestEnv::set(&[(CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str()))]);
            let err = save().unwrap_err();
            assert!(err.contains("base"), "{}: {err}", overlay.display());
            assert!(guard_overlay_write(overlay).is_err());
            assert_eq!(identity(&layers.base), before, "{}", overlay.display());
        }
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());

        // Both layers name the same missing file in a missing dir.
        let same = root.join("none/config.toml");
        {
            let _env = TestEnv::set(&[
                (CONFIG_PATH_ENV_VAR, Some(same.as_os_str())),
                (BASE_CONFIG_PATH_ENV_VAR, Some(same.as_os_str())),
            ]);
            assert!(save().is_err());
            assert!(!root.join("none").exists(), "nothing is created");
        }

        // A dangling chain whose end is the missing base path.
        let missing_base = root.join("b2/config.toml");
        let first = root.join("o/first.toml");
        symlink("second.toml", &first).unwrap();
        symlink(&missing_base, root.join("o/second.toml")).unwrap();
        {
            let _env = TestEnv::set(&[
                (CONFIG_PATH_ENV_VAR, Some(first.as_os_str())),
                (BASE_CONFIG_PATH_ENV_VAR, Some(missing_base.as_os_str())),
            ]);
            assert!(save().is_err());
            assert!(!root.join("b2").exists(), "nothing is created");
            assert!(std::fs::symlink_metadata(&first)
                .unwrap()
                .file_type()
                .is_symlink());
        }

        // A first save creates a missing overlay.
        let fresh = root.join("new/sub/config.toml");
        {
            let _env = TestEnv::set(&[(CONFIG_PATH_ENV_VAR, Some(fresh.as_os_str()))]);
            save().unwrap();
            let written = std::fs::read_to_string(&fresh).unwrap();
            assert!(written.contains("delivery = \"herdr\""), "{written}");
        }

        // A save through an overlay symlink updates its target; the link stays.
        let real = root.join("o2/real.toml");
        let via = root.join("o2/config.toml");
        write(&real, "onboarding = false\n");
        symlink("real.toml", &via).unwrap();
        {
            let _env = TestEnv::set(&[(CONFIG_PATH_ENV_VAR, Some(via.as_os_str()))]);
            save().unwrap();
            let written = std::fs::read_to_string(&real).unwrap();
            assert!(written.contains("onboarding = false"), "{written}");
            assert!(written.contains("delivery = \"herdr\""), "{written}");
            assert!(std::fs::symlink_metadata(&via)
                .unwrap()
                .file_type()
                .is_symlink());
        }
        assert_eq!(identity(&layers.base), before);
    }

    #[cfg(unix)]
    #[test]
    fn apollo_overlay_path_in_stock_root_is_refused() {
        use std::os::unix::fs::symlink;
        let _guard = test_config_env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let root = TempAppRoot::new("stock-overlay");
        let stock = root.root.join("config/herdr");
        write(&stock.join("config.toml"), "[keys]\nprefix = \"ctrl+a\"\n");
        let base_before = std::fs::read(stock.join("config.toml")).unwrap();
        let inside = stock.join("apollo.toml");
        let outside = root.root.join("o/config.toml");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        symlink(stock.join("other.toml"), &outside).unwrap();

        for overlay in [&inside, &outside] {
            let _env = TestEnv::set(&[
                (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
                (BASE_CONFIG_PATH_ENV_VAR, None),
            ]);
            assert_eq!(base_config_path(), stock.join("config.toml"));
            let err = save().unwrap_err();
            assert!(err.contains("herdr"), "{}: {err}", overlay.display());
            let (_, reports) = load_with_layers();
            let report = reports.iter().find(|r| r.name == "overlay").unwrap();
            assert!(
                matches!(&report.state, LayerState::Broken(msg) if msg.contains("herdr")),
                "{report:?}"
            );
        }
        assert!(!inside.exists());
        assert!(!stock.join("other.toml").exists());
        assert_eq!(
            std::fs::read(stock.join("config.toml")).unwrap(),
            base_before
        );
    }
}
