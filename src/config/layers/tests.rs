use super::*;
#[cfg(unix)]
use crate::config::{
    config_path, test_config_env_lock, write_edit, ConfigEdit, TempAppRoot, TestEnv, ToastDelivery,
    BASE_CONFIG_PATH_ENV_VAR, CONFIG_PATH_ENV_VAR,
};
#[cfg(unix)]
use check::ConfigCheck;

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
    write(&layers.base, "");
    write(&layers.overlay, "");
    // Each layer's paths are rebased onto its real, absolute dir.
    let base_dir = std::fs::canonicalize(layers.base.parent().unwrap()).unwrap();
    let overlay_dir = std::fs::canonicalize(layers.overlay.parent().unwrap()).unwrap();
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
        // Reads never run the write guard (QA item 5).
        let (_, reports) = load_with_layers();
        let report = reports.iter().find(|r| r.name == "overlay").unwrap();
        assert!(!matches!(report.state, LayerState::Broken(_)), "{report:?}");
    }
    assert!(!inside.exists());
    assert!(!stock.join("other.toml").exists());
    assert_eq!(
        std::fs::read(stock.join("config.toml")).unwrap(),
        base_before
    );
}

// ---------------------------------------------------------------------------
// T5 QA cycle 1
// ---------------------------------------------------------------------------

/// Item 1: a backup never writes through a link, least of all to the base.
#[cfg(unix)]
#[test]
fn backup_never_writes_through_a_link_to_the_base() {
    use std::os::unix::fs::symlink;
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("backup");
    write(&layers.base, "[keys]\nprefix = \"ctrl+a\"\n");
    write(&layers.overlay, "[keys]\nprefix = \"ctrl+b\"\n");
    let before = identity(&layers.base);
    let backup = layers.overlay.with_file_name("config.toml.bak");
    symlink(&layers.base, &backup).unwrap();

    let result = crate::config::write_new_backup(&backup, b"overlay bytes");
    assert_eq!(identity(&layers.base), before);
    if let Ok(fresh) = &result {
        assert_ne!(fresh, &backup);
        assert_eq!(std::fs::read(fresh).unwrap(), b"overlay bytes");
    }
    assert!(std::fs::symlink_metadata(&backup)
        .unwrap()
        .file_type()
        .is_symlink());

    // A link elsewhere is never followed either: a fresh name is used.
    let elsewhere = layers.root.root.join("o/elsewhere.toml");
    let other = layers.overlay.with_file_name("other.bak");
    symlink(&elsewhere, &other).unwrap();
    let fresh = crate::config::write_new_backup(&other, b"copy").unwrap();
    assert_ne!(fresh, other);
    assert_eq!(fresh.parent(), other.parent());
    assert!(!elsewhere.exists(), "the link target is never created");
}

/// Item 2: an overlay below the base path never creates a dir at the base.
#[cfg(unix)]
#[test]
fn overlay_below_the_base_path_is_refused() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("below-base");
    for (base, overlay) in [
        (root.root.join("B"), root.root.join("B/overlay.toml")),
        (
            root.root.join("b/config.toml"),
            root.root.join("b/config.toml/sub/x.toml"),
        ),
    ] {
        let _env = TestEnv::set(&[
            (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
            (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
        ]);
        let err = save().unwrap_err();
        assert!(err.contains("base"), "{}: {err}", overlay.display());
        assert!(!base.exists(), "{} was created", base.display());
    }
}

/// Item 3: on a case-insensitive filesystem, a case-only variant of a
/// missing base names the same file.
#[cfg(target_os = "macos")]
#[test]
fn case_variant_of_a_missing_base_is_refused() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("case");
    std::fs::create_dir(root.root.join("b")).unwrap();
    let base = root.root.join("b/config.toml");
    for overlay in [
        root.root.join("b/Config.toml"),
        root.root.join("B/CONFIG.TOML"),
    ] {
        let _env = TestEnv::set(&[
            (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
            (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
        ]);
        let err = save().unwrap_err();
        assert!(err.contains("base"), "{}: {err}", overlay.display());
        assert!(!base.exists(), "{} was created", overlay.display());
    }
}

/// Item 4: a link that sits in a stock root is refused even when it points
/// out of it, anywhere in the chain.
#[cfg(unix)]
#[test]
fn stock_links_anywhere_in_the_chain_are_refused() {
    use std::os::unix::fs::symlink;
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("stock-chain");
    let stock = root.root.join("config/herdr");
    std::fs::create_dir_all(&stock).unwrap();
    let real = root.root.join("o/real.toml");
    write(&real, "onboarding = false\n");
    symlink(&real, stock.join("direct.toml")).unwrap();
    symlink(&real, stock.join("hop.toml")).unwrap();
    let first = root.root.join("o/first.toml");
    symlink(stock.join("hop.toml"), &first).unwrap();

    for overlay in [stock.join("direct.toml"), first] {
        let _env = TestEnv::set(&[
            (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
            (BASE_CONFIG_PATH_ENV_VAR, None),
        ]);
        let err = save().unwrap_err();
        assert!(err.contains("herdr"), "{}: {err}", overlay.display());
        assert_eq!(
            std::fs::read_to_string(&real).unwrap(),
            "onboarding = false\n"
        );
    }
}

/// Item 4: herdr's Windows roots are stock roots, and the guard refuses them.
/// Runs on every OS with Windows-style roots under a temp dir.
#[test]
fn windows_stock_roots_cover_appdata_and_are_refused() {
    let root = std::env::temp_dir().join(format!(
        "aut-winroots-{}-{:x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let appdata = root.join("Roaming");
    let local = root.join("Local");
    let profile = root.join("profile");
    let env = |key: &str| -> Option<std::ffi::OsString> {
        match key {
            "APPDATA" => Some(appdata.clone().into()),
            "LOCALAPPDATA" => Some(local.clone().into()),
            "USERPROFILE" => Some(profile.clone().into()),
            _ => None,
        }
    };
    let roots = crate::config::io::stock_roots_for(true, &env, &root.join("tmp"));
    for expected in [
        appdata.join("herdr"),
        appdata.join("herdr-dev"),
        local.join("herdr"),
        local.join("herdr-dev"),
        profile.join("AppData/Roaming/herdr"),
        profile.join("AppData/Local/herdr"),
    ] {
        assert!(roots.contains(&expected), "{expected:?}: {roots:?}");
    }
    std::fs::create_dir_all(appdata.join("herdr")).unwrap();
    assert!(crate::config::io::is_stock_among(
        &appdata.join("herdr/config.toml"),
        &roots
    ));
    assert!(crate::config::io::is_stock_among(
        &local.join("herdr-dev/missing/x.toml"),
        &roots
    ));
    assert!(!crate::config::io::is_stock_among(
        &appdata.join("apollo/config.toml"),
        &roots
    ));
    let _ = std::fs::remove_dir_all(&root);
}

/// Item 4: the stock guard is live on this OS, not a no-op.
#[test]
fn stock_target_guard_is_live_on_every_os() {
    let _guard = crate::config::test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = crate::config::TempAppRoot::new("guard-live");
    let stock = root.root.join("config/herdr");
    std::fs::create_dir_all(&stock).unwrap();
    assert!(crate::config::refuse_stock_target(&stock.join("config.toml")).is_err());
    assert!(crate::config::refuse_stock_target(&root.root.join("config/apollo/x")).is_ok());
}

/// Item 5: reading an overlay never runs the write guard.
#[cfg(unix)]
#[test]
fn overlay_in_stock_root_reads_without_the_write_guard() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("stock-read");
    let stock = root.root.join("config/herdr");
    write(&stock.join("config.toml"), BASE_GOOD);
    let overlay = stock.join("apollo.toml");
    let _env = TestEnv::set(&[
        (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
        (BASE_CONFIG_PATH_ENV_VAR, None),
    ]);
    let (loaded, reports) = load_with_layers();
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    assert!(!loaded.config.ui.confirm_close);
    assert!(
        reports
            .iter()
            .all(|report| !matches!(report.state, LayerState::Broken(_))),
        "{reports:?}"
    );
    assert!(!load_live_merged().unwrap().config.ui.confirm_close);
    assert!(save().is_err(), "writes are still refused");
    assert!(!overlay.exists());
}

/// Item 6: a FIFO (or any non-regular file) is a broken layer, never a hang.
#[cfg(unix)]
#[test]
fn fifo_layer_is_broken_not_blocking() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("fifo");
    std::fs::create_dir_all(layers.base.parent().unwrap()).unwrap();
    let c_path = std::ffi::CString::new(layers.base.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: c_path is a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    write(&layers.overlay, OVERLAY_GOOD);

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let startup = load_merged();
        let live = load_live_merged();
        let _ = tx.send((startup, live));
    });
    let Ok((startup, live)) = rx.recv_timeout(std::time::Duration::from_secs(5)) else {
        // Unblock the reader before failing.
        let _ = std::fs::OpenOptions::new().write(true).open(&layers.base);
        panic!("reading a FIFO layer blocked");
    };
    let names = |diagnostic: &String| diagnostic.contains(&layers.base.display().to_string());
    assert!(
        startup.diagnostics.iter().any(names),
        "{:?}",
        startup.diagnostics
    );
    assert!(startup.config.ui.prompt_new_workspace_name);
    assert!(live.unwrap_err().iter().any(names));
}

/// Item 7: the playback resolver leaves absolute and `~/` paths alone and
/// joins anything else onto an absolute dir.
#[cfg(unix)]
#[test]
fn playback_resolver_keeps_absolute_and_home_paths() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("playback");
    let home = root.root.join("home");
    let resolve = crate::config::io::resolve_config_relative_path;
    assert_eq!(
        resolve(Path::new("/abs/a.mp3")),
        PathBuf::from("/abs/a.mp3")
    );
    assert_eq!(resolve(Path::new("~/a.mp3")), home.join("a.mp3"));
    assert!(resolve(Path::new("a.mp3")).is_absolute());
}

/// Item 8: aliased keys across layers: the overlay's spelling replaces the
/// base's, and nothing else is lost.
#[cfg(unix)]
#[test]
fn aliases_across_layers_take_the_overlay_value() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("alias");
    write(
        &layers.base,
        "[advanced]\nscrollback_lines = 5000\n[ui]\nconfirm_close = false\n[keys]\nfullscreen = \"prefix+f\"\n",
    );
    write(
        &layers.overlay,
        "[advanced]\nscrollback_limit_bytes = 7000\n[keys]\nzoom = \"prefix+g\"\n",
    );
    let startup = load_merged();
    assert!(startup.diagnostics.is_empty(), "{:?}", startup.diagnostics);
    let live = load_live_merged().unwrap();
    for config in [&startup.config, &live.config] {
        assert_eq!(config.advanced.scrollback_limit_bytes, 7000);
        assert!(!config.ui.confirm_close);
        let labels: Vec<_> = config
            .keybinds()
            .zoom
            .bindings
            .iter()
            .map(|binding| binding.label.clone())
            .collect();
        assert_eq!(labels, vec!["prefix+g".to_string()]);
    }
}

/// Item 8: the alias table names every serde key alias in model.rs.
#[test]
fn alias_table_covers_every_serde_key_alias() {
    let source = include_str!("../model.rs");
    let lines: Vec<&str> = source.lines().collect();
    let mut missing = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(rest) = line.trim().strip_prefix("#[serde(alias = \"") else {
            continue;
        };
        let alias = &rest[..rest.find('"').unwrap()];
        // The item the attribute is on: skip docs and other attributes.
        let item = lines[index + 1..]
            .iter()
            .map(|line| line.trim())
            .find(|line| !line.starts_with("///") && !line.starts_with("#["))
            .unwrap();
        let Some((name, _)) = item.split_once(':') else {
            continue; // an enum variant alias names a value, not a key
        };
        let name = name
            .trim()
            .trim_start_matches("pub(crate) ")
            .trim_start_matches("pub ");
        if !KEY_ALIASES
            .iter()
            .any(|(_, known, canonical)| *known == alias && *canonical == name)
        {
            missing.push(format!("{alias} -> {name}"));
        }
    }
    assert!(missing.is_empty(), "add to KEY_ALIASES: {missing:?}");
}

/// Item 9: a layer's own semantic problem that the other layer masks is a
/// note under that layer, never a failure.
#[cfg(unix)]
#[test]
fn masked_layer_semantic_errors_are_reported() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("semantic");
    write(&layers.base, "[server]\nheadless_cols = 0\n");
    write(&layers.overlay, "[server]\nheadless_cols = 80\n");
    let (loaded, _) = load_with_layers();
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    assert_eq!(loaded.config.headless_size().0, 80);

    let check = check_layers();
    assert!(!check.failed(), "{check:?}");
    let base = check
        .layers
        .iter()
        .find(|layer| layer.name == "base")
        .unwrap();
    assert_eq!(base.state, LayerState::Ok);
    assert!(base.errors.is_empty(), "{base:?}");
    assert!(
        base.notes.iter().any(|note| note.contains("headless_cols")),
        "{base:?}"
    );
    let overlay = check
        .layers
        .iter()
        .find(|layer| layer.name == "overlay")
        .unwrap();
    assert!(
        overlay.errors.is_empty() && overlay.notes.is_empty(),
        "{overlay:?}"
    );
    assert!(
        check.merged.is_empty() && check.other.is_empty(),
        "{check:?}"
    );
}

/// Every finding of `check`, in print order.
#[cfg(unix)]
fn all_lines(check: &ConfigCheck) -> Vec<&String> {
    check
        .layers
        .iter()
        .flat_map(|layer| layer.errors.iter().chain(&layer.notes))
        .chain(&check.merged)
        .chain(&check.other)
        .collect()
}

/// A merged-config problem prints once: under the layer whose own keys cause
/// it, else under "merged". Either way it fails the check.
#[cfg(unix)]
#[test]
fn merged_problems_print_once_under_their_layer() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("attribute");

    // The overlay alone causes it: min 40 against the default max 36.
    write(&layers.base, BASE_GOOD);
    write(&layers.overlay, "[ui]\nsidebar_min_width = 40\n");
    let check = check_layers();
    assert!(check.failed(), "{check:?}");
    let overlay = check
        .layers
        .iter()
        .find(|layer| layer.name == "overlay")
        .unwrap();
    assert_eq!(overlay.errors.len(), 1, "{check:?}");
    assert!(overlay.errors[0].contains("sidebar_min_width (40)"));
    assert!(overlay.notes.is_empty(), "{check:?}");
    let sidebar = all_lines(&check)
        .into_iter()
        .filter(|line| line.contains("sidebar_min_width"))
        .count();
    assert_eq!(sidebar, 1, "printed once: {check:?}");

    // Only the merge causes it: base max 30, overlay min 32.
    write(&layers.base, "[ui]\nsidebar_max_width = 30\n");
    write(&layers.overlay, "[ui]\nsidebar_min_width = 32\n");
    let check = check_layers();
    assert!(check.failed(), "{check:?}");
    assert_eq!(check.merged.len(), 1, "{check:?}");
    assert!(check.merged[0].contains("sidebar_min_width (32)"));
    assert!(check
        .layers
        .iter()
        .all(|layer| layer.errors.is_empty() && layer.notes.is_empty()));
    assert!(check.other.is_empty(), "{check:?}");
}

/// Bounds split across layers that are valid once merged are no error.
#[cfg(unix)]
#[test]
fn cross_layer_sidebar_bounds_are_not_an_error() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("cross-bounds");
    write(&layers.base, "[ui]\nsidebar_max_width = 50\n");
    write(&layers.overlay, "[ui]\nsidebar_min_width = 40\n");
    let check = check_layers();
    assert!(!check.failed(), "{check:?}");
    let overlay = check
        .layers
        .iter()
        .find(|layer| layer.name == "overlay")
        .unwrap();
    assert!(overlay.errors.is_empty(), "{check:?}");
    assert!(
        overlay
            .notes
            .iter()
            .any(|note| note.contains("sidebar_min_width (40)")),
        "{check:?}"
    );
}

/// Item 10: a write-protected overlay is refused, not replaced.
#[cfg(unix)]
#[test]
fn write_protected_overlay_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return;
    }
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("readonly");
    write(&layers.overlay, "onboarding = false\n");
    std::fs::set_permissions(&layers.overlay, std::fs::Permissions::from_mode(0o444)).unwrap();
    let before = identity(&layers.overlay);
    let err = save().unwrap_err();
    assert!(err.contains("read-only"), "{err}");
    assert_eq!(identity(&layers.overlay), before);
    let leftovers: Vec<_> = std::fs::read_dir(layers.overlay.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, vec![std::ffi::OsString::from("config.toml")]);
}

/// Item 11: in unit tests the base never leaves the temp dir, even through
/// a link out of it, and defaults to temp without overrides.
#[test]
fn test_base_never_leaves_temp() {
    let _guard = crate::config::test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    // Holds the temp app roots; the unix block also makes a link in it.
    #[cfg_attr(not(unix), allow(unused_variables))]
    let root = crate::config::TempAppRoot::new("base-temp");
    let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let in_temp = |path: &Path| {
        let real = crate::config::io::real_path(path).unwrap();
        real.starts_with(&temp) || (cfg!(unix) && real.starts_with("/private/tmp"))
    };
    {
        let _env = crate::config::TestEnv::set(&[
            (crate::config::BASE_CONFIG_PATH_ENV_VAR, None),
            ("XDG_CONFIG_HOME", None),
            ("HOME", None),
        ]);
        assert!(in_temp(&base_config_path()), "{:?}", base_config_path());
    }
    #[cfg(unix)]
    {
        let out = root.root.join("out");
        std::os::unix::fs::symlink(env!("CARGO_MANIFEST_DIR"), &out).unwrap();
        let via = out.join("config.toml");
        let _env = crate::config::TestEnv::set(&[(
            crate::config::BASE_CONFIG_PATH_ENV_VAR,
            Some(via.as_os_str()),
        )]);
        assert!(in_temp(&base_config_path()), "{:?}", base_config_path());
        let _env = crate::config::TestEnv::set(&[
            (crate::config::BASE_CONFIG_PATH_ENV_VAR, None),
            ("XDG_CONFIG_HOME", Some(out.as_os_str())),
        ]);
        assert!(in_temp(&base_config_path()), "{:?}", base_config_path());
    }
}
