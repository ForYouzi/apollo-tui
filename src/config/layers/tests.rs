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
    let sources = [
        include_str!("../model.rs"),
        include_str!("../keybinds.rs"),
        include_str!("../sidebar.rs"),
        include_str!("../sidebar/rules.rs"),
        include_str!("../sound.rs"),
        include_str!("../tab_bar.rs"),
        include_str!("../theme.rs"),
        include_str!("../window_title.rs"),
    ];
    let missing: Vec<_> = sources
        .iter()
        .flat_map(|source| serde_key_aliases(source))
        .filter(|(alias, key)| {
            !KEY_ALIASES
                .iter()
                .any(|(_, known, canonical)| known == alias && canonical == key)
        })
        .map(|(alias, key)| format!("{alias} -> {key}"))
        .collect();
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

// ---------------------------------------------------------------------------
// T5 QA cycle 2
// ---------------------------------------------------------------------------

/// Item 1: `..` in the base path never hides that the overlay is inside it.
/// The exact repro: `channel set`'s write with base `B/../B`, `B` absent.
/// Since T5 QA cycle 3 a `..` in an env config path is refused outright.
#[cfg(unix)]
#[test]
fn dotdot_base_path_still_contains_the_overlay() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("dotdot");
    let base = root.root.join("B/../B");
    let overlay = root.root.join("B/overlay.toml");
    let _env = TestEnv::set(&[
        (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
        (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
    ]);
    let result = crate::config::update_file_at(&config_path(), "update channel", |content| {
        Ok(crate::config::upsert_section_value(
            content,
            "update",
            "channel",
            "\"stable\"",
        ))
    });
    let err = result.unwrap_err();
    assert!(
        err.contains("HERDR_CONFIG_PATH must not contain '.' or '..' components"),
        "{err}"
    );
    assert!(!root.root.join("B").exists(), "B was created");
}

/// Item 2: next to a missing base, a name that may be the same file on a
/// normalizing or case-folding filesystem is refused; a plain ASCII name is
/// allowed.
#[cfg(unix)]
#[test]
fn unicode_variants_of_a_missing_base_are_refused() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("unicode");
    let dir = root.root.join("d");
    std::fs::create_dir(&dir).unwrap();
    for (base, overlay) in [
        ("caf\u{e9}.toml", "cafe\u{301}.toml"),
        ("\u{3a3}.toml", "\u{3c2}.toml"),
    ] {
        let (base, overlay) = (dir.join(base), dir.join(overlay));
        let _env = TestEnv::set(&[
            (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
            (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
        ]);
        let err = save().unwrap_err();
        assert!(err.contains("non-ASCII"), "{}: {err}", overlay.display());
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "{} created a file",
            overlay.display()
        );
    }
    let base = dir.join("config.toml");
    let overlay = dir.join("apollo.toml");
    let _env = TestEnv::set(&[
        (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
        (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
    ]);
    save().unwrap();
    assert!(overlay.exists());
    assert!(!base.exists());
}

/// Item 3: a directory link in any component is followed hop by hop, and a
/// hop that sits in herdr's dir is refused, even when it points outside.
#[cfg(unix)]
#[test]
fn directory_links_in_any_component_are_guarded() {
    use std::os::unix::fs::symlink;
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("dir-links");
    let stock = root.root.join("config/herdr");
    let outside = root.root.join("outside");
    std::fs::create_dir_all(&stock).unwrap();
    std::fs::create_dir(&outside).unwrap();
    symlink(&outside, stock.join("redirect")).unwrap();
    symlink(stock.join("redirect"), root.root.join("via")).unwrap();
    let overlay = root.root.join("via/x.toml");
    let _env = TestEnv::set(&[
        (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
        (BASE_CONFIG_PATH_ENV_VAR, None),
    ]);
    let err = save().unwrap_err();
    assert!(err.contains("herdr"), "{err}");
    assert!(!outside.join("x.toml").exists(), "written outside");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

    // The chain names every hop, and ends at the real file.
    let chain = crate::integration::resolve_config_target_chain(&overlay).unwrap();
    let real_outside = std::fs::canonicalize(&outside).unwrap();
    assert_eq!(
        chain.last(),
        Some(&real_outside.join("x.toml")),
        "{chain:?}"
    );
    assert!(
        chain.iter().any(|hop| hop.ends_with("herdr/redirect")),
        "{chain:?}"
    );
}

/// Item 4: a bare file name (empty parent) resolves against the current
/// dir, on every OS.
#[test]
fn bare_file_name_resolves_against_the_current_dir() {
    let cwd = std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
    let name = Path::new("apollo-no-such-config.toml");
    assert_eq!(crate::config::io::real_path(name), Some(cwd.join(name)));
    assert_eq!(
        crate::config::io::real_path(Path::new("")),
        Some(cwd.clone())
    );
    crate::config::io::refuse_stock_entry(name).unwrap();
    let chain = crate::integration::resolve_config_target_chain(name).unwrap();
    assert_eq!(chain.last(), Some(&cwd.join(name)), "{chain:?}");
}

/// Item 5: in unit tests, the default base FILE is never read through a link
/// out of the temp dir, even when its dir is in temp.
#[cfg(unix)]
#[test]
fn default_base_file_link_out_of_temp_is_not_read() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("base-file-link");
    let _env = TestEnv::set(&[
        (BASE_CONFIG_PATH_ENV_VAR, None),
        (CONFIG_PATH_ENV_VAR, None),
    ]);
    let herdr = root.root.join("config/herdr");
    std::fs::create_dir_all(&herdr).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/outside-base.toml");
    std::os::unix::fs::symlink(&fixture, herdr.join("config.toml")).unwrap();

    assert_ne!(base_config_path(), herdr.join("config.toml"));
    assert!(
        load_merged().config.ui.confirm_close,
        "the outside file was read"
    );
}

/// Item 6: only `~`, `~/…` (and `~\…` on Windows) name home; any other
/// leading `~` is a relative name, rebased onto its own layer's dir.
#[cfg(unix)]
#[test]
fn home_like_names_are_rebased_per_layer() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("tilde");
    write(
        &layers.base,
        "[ui.sound]\npath = \"~bell.mp3\"\n[worktrees]\ndirectory = \"~wt\"\n",
    );
    write(
        &layers.overlay,
        "[ui.sound]\ndone_path = \"~\"\nrequest_path = \"~/r.mp3\"\n",
    );
    let base_dir = std::fs::canonicalize(layers.base.parent().unwrap()).unwrap();
    for config in [load_merged().config, load_live_merged().unwrap().config] {
        assert_eq!(config.ui.sound.path, Some(base_dir.join("~bell.mp3")));
        assert_eq!(config.ui.sound.done_path, Some(PathBuf::from("~")));
        assert_eq!(config.ui.sound.request_path, Some(PathBuf::from("~/r.mp3")));
        assert_eq!(
            PathBuf::from(&config.worktrees.directory),
            base_dir.join("~wt")
        );
    }
}

/// Item 7: one problem reported twice by the merged config prints once.
#[cfg(unix)]
#[test]
fn identical_merged_problems_print_once() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("dedupe");
    write(
        &layers.overlay,
        "[keys]\nnew_tab = [\"not-a-key\", \"not-a-key\"]\n",
    );
    let check = check_layers();
    assert!(check.failed(), "{check:?}");
    let lines = all_lines(&check)
        .into_iter()
        .filter(|line| line.contains("keys.new_tab"))
        .count();
    assert_eq!(lines, 1, "{check:?}");
}

/// Item 7: documents current behaviour. An unknown field in a base
/// `keys.command` entry is ignored with an unknown-key diagnostic: the layer
/// still loads (it is not Broken), and the check fails (exit 1).
#[cfg(unix)]
#[test]
fn base_keys_command_unknown_field_fails_check() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("command-field");
    write(
        &layers.base,
        "[[keys.command]]\nkey = \"prefix+g\"\ncommand = \"lazygit\"\nbogus = 1\n",
    );
    let check = check_layers();
    assert!(check.failed(), "{check:?}");
    assert!(
        check
            .other
            .iter()
            .any(|line| line == "unknown config key keys.command.0.bogus; ignoring key"),
        "{check:?}"
    );
    let base = check
        .layers
        .iter()
        .find(|layer| layer.name == "base")
        .unwrap();
    assert_eq!(base.state, LayerState::Ok);
}

/// Item 9: every `alias = "…"` in any `#[serde(…)]` form on a field (one
/// attribute or several, one line or many, mixed with other keys), with the
/// field's serialized key: its `rename` when it has one, else its name.
/// Aliases on enum variants name values, not keys, and are skipped.
fn serde_key_aliases(source: &str) -> Vec<(String, String)> {
    /// Every `key = "value"` pair in an attribute body, in order.
    fn pairs(body: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut rest = body;
        while let Some(eq) = rest.find('=') {
            let key = rest[..eq]
                .rsplit(|c: char| c == ',' || c == '(' || c.is_whitespace())
                .find(|part| !part.is_empty())
                .unwrap_or("")
                .to_string();
            let after = rest[eq + 1..].trim_start();
            // "x", r"x" or r#"x"# (any number of #).
            let (hashes, quoted) = match after.strip_prefix('r') {
                Some(raw) => {
                    let hashes = raw.len() - raw.trim_start_matches('#').len();
                    match raw[hashes..].strip_prefix('"') {
                        Some(quoted) => (hashes, quoted),
                        None => {
                            rest = &rest[eq + 1..];
                            continue;
                        }
                    }
                }
                None => match after.strip_prefix('"') {
                    Some(quoted) => (0, quoted),
                    None => {
                        rest = &rest[eq + 1..];
                        continue;
                    }
                },
            };
            let closing = format!("\"{}", "#".repeat(hashes));
            let Some(close) = quoted.find(&closing) else {
                break;
            };
            out.push((key, quoted[..close].to_string()));
            rest = &quoted[close + closing.len()..];
        }
        out
    }

    let mut found = Vec::new();
    let mut aliases: Vec<String> = Vec::new();
    let mut rename: Option<String> = None;
    let mut attr = String::new();
    let mut depth = 0usize;
    for line in source.lines() {
        let trimmed = line.trim();
        if depth == 0 && trimmed.starts_with("///") {
            continue;
        }
        if depth == 0 && trimmed.starts_with("#[") {
            attr.clear();
        }
        if depth > 0 || trimmed.starts_with("#[") {
            attr.push_str(trimmed);
            attr.push(' ');
            depth += trimmed.matches('[').count();
            depth = depth.saturating_sub(trimmed.matches(']').count());
            if depth == 0 {
                if let Some(body) = attr.trim().strip_prefix("#[serde(") {
                    for (key, value) in pairs(body) {
                        match key.as_str() {
                            "alias" => aliases.push(value),
                            "rename" => rename = Some(value),
                            _ => {}
                        }
                    }
                }
            }
            continue;
        }
        // The item the pending attributes belong to.
        if !aliases.is_empty() {
            if let Some((name, _)) = trimmed.split_once(':') {
                let name = name
                    .trim()
                    .trim_start_matches("pub(crate) ")
                    .trim_start_matches("pub(super) ")
                    .trim_start_matches("pub ")
                    .trim();
                let key = rename.clone().unwrap_or_else(|| name.to_string());
                for alias in &aliases {
                    found.push((alias.clone(), key.clone()));
                }
            }
        }
        aliases.clear();
        rename = None;
    }
    found
}

#[test]
fn alias_parser_reads_every_serde_attribute_form() {
    let fixture = r##"
struct S {
    #[serde(default, alias = "old")]
    new: u32,
    #[serde(
        rename = "x",
        alias = "a1", alias = "a2"
    )]
    pub(crate) y: u32,
    /// doc
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(alias = "z_old")]
    pub z: Option<u32>,
    #[serde(alias = "w_old", skip_serializing_if = "Option::is_none")]
    w: Option<u32>,
}
    #[serde(alias = r#"raw_old"#, alias = r"raw2")]
    raw: u32,
}
enum E {
    #[serde(alias = "v_old")]
    V,
}
"##;
    let mut found = serde_key_aliases(fixture);
    found.sort();
    let mut expected: Vec<(String, String)> = [
        ("a1", "x"),
        ("a2", "x"),
        ("raw2", "raw"),
        ("raw_old", "raw"),
        ("old", "new"),
        ("w_old", "w"),
        ("z_old", "z"),
    ]
    .iter()
    .map(|(alias, key)| (alias.to_string(), key.to_string()))
    .collect();
    expected.sort();
    assert_eq!(found, expected);
}

/// Item 10: a failure after the staging file exists leaves no staging file
/// behind, and a failed cleanup is reported, not ignored.
#[cfg(unix)]
#[test]
fn failed_replace_after_staging_leaves_no_staging_file() {
    use crate::config::write::{ReplaceFault, REPLACE_FAULT};
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return;
    }
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let layers = Layers::new("staging");
    write(&layers.overlay, "onboarding = false\n");
    let dir = layers.overlay.parent().unwrap().to_path_buf();
    let before = identity(&layers.overlay);
    let entries = || -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };

    REPLACE_FAULT.with(|fault| fault.set(ReplaceFault::FailReplace));
    let err = save();
    REPLACE_FAULT.with(|fault| fault.set(ReplaceFault::None));
    let err = err.unwrap_err();
    assert!(err.contains("injected replace failure"), "{err}");
    assert!(!err.contains("also failed to remove"), "{err}");
    assert_eq!(identity(&layers.overlay), before);
    assert_eq!(entries(), vec![std::ffi::OsString::from("config.toml")]);

    // The staging file cannot be removed: the error says so.
    REPLACE_FAULT.with(|fault| fault.set(ReplaceFault::FailReplaceAndCleanup));
    let err = save();
    REPLACE_FAULT.with(|fault| fault.set(ReplaceFault::None));
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let err = err.unwrap_err();
    assert!(err.contains("also failed to remove"), "{err}");
    assert_eq!(identity(&layers.overlay), before);
}

// ---------------------------------------------------------------------------
// T5 QA cycle 3 (strict paths)
// ---------------------------------------------------------------------------

/// Item 1: a config path from the environment with a `.` or `..` segment
/// is invalid, for reads and writes alike. The exact repro: `missing/..`
/// let a save replace `victim.toml` while the reader saw no file.
#[cfg(unix)]
#[test]
fn env_config_paths_with_dot_segments_are_invalid() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("env-dots");
    let victim = root.root.join("victim.toml");
    write(&victim, "[keys]\nprefix = \"ctrl+b\"\n");
    let before = identity(&victim);
    let overlay = root.root.join("missing/../victim.toml");
    let base = root.root.join("./b.toml");
    let _env = TestEnv::set(&[
        (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
        (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
    ]);

    let err = save().unwrap_err();
    assert!(
        err.contains("APOLLO_CONFIG_PATH must not contain '.' or '..' components"),
        "{err}"
    );
    assert_eq!(identity(&victim), before, "the victim was replaced");
    assert!(!root.root.join("missing").exists());

    let check = check_layers();
    assert!(check.failed(), "{check:?}");
    for (name, var) in [
        ("overlay", "APOLLO_CONFIG_PATH"),
        ("base", "HERDR_CONFIG_PATH"),
    ] {
        let layer = check
            .layers
            .iter()
            .find(|layer| layer.name == name)
            .unwrap();
        assert!(
            matches!(&layer.state, LayerState::Broken(msg) if msg.contains(var)),
            "{layer:?}"
        );
    }
    let live = load_live_merged().unwrap_err();
    assert!(
        live.iter().any(|line| line.contains("APOLLO_CONFIG_PATH")),
        "{live:?}"
    );
    assert_eq!(identity(&victim), before);
}

/// Item 2: a missing base is protected at any depth. Below its deepest
/// existing ancestor, a non-ASCII name anywhere is refused, and ASCII names
/// that fold to the base path (or a path at, below or above it) are refused.
#[cfg(unix)]
#[test]
fn missing_base_is_protected_at_any_depth() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("deep-base");
    let nfc = "caf\u{e9}";
    let nfd = "cafe\u{301}";
    let cases = [
        // Both parents absent; the dirs differ only in Unicode form.
        (
            format!("{nfc}/base.toml"),
            format!("{nfd}/base.toml"),
            "non-ASCII",
        ),
        // The overlay sits below a path spelled like the missing base.
        (
            format!("{nfc}.toml"),
            format!("{nfd}.toml/o.toml"),
            "non-ASCII",
        ),
        // ASCII: below, at and above the missing base path.
        (
            "a/b/config.toml".into(),
            "a/b/config.toml/o.toml".into(),
            "base",
        ),
        ("a/b/config.toml".into(), "a/b".into(), "base"),
    ];
    for (base, overlay, why) in &cases {
        let (base, overlay) = (root.root.join(base), root.root.join(overlay));
        let _env = TestEnv::set(&[
            (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
            (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
        ]);
        let err = save().unwrap_err();
        assert!(err.contains(why), "{}: {err}", overlay.display());
        let created: Vec<_> = std::fs::read_dir(&root.root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| !["config", "state", "home"].contains(&name.to_str().unwrap_or("")))
            .collect();
        assert!(
            created.is_empty(),
            "{} created {created:?}",
            overlay.display()
        );
    }

    // A sibling path that is not the base is still allowed.
    let base = root.root.join("a/b/config.toml");
    let overlay = root.root.join("a/c/o.toml");
    let _env = TestEnv::set(&[
        (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
        (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
    ]);
    save().unwrap();
    assert!(overlay.exists());
    assert!(!base.exists());
}

/// Item 2, macOS: ASCII names fold case below the deepest existing ancestor.
#[cfg(target_os = "macos")]
#[test]
fn missing_base_case_variants_at_depth_are_refused() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("deep-case");
    let base = root.root.join("x/Y/config.toml");
    let overlay = root.root.join("X/y/CONFIG.toml");
    let _env = TestEnv::set(&[
        (BASE_CONFIG_PATH_ENV_VAR, Some(base.as_os_str())),
        (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
    ]);
    let err = save().unwrap_err();
    assert!(err.contains("base"), "{err}");
    assert!(!root.root.join("x").exists() && !root.root.join("X").exists());
}

/// Item 4: the unit-test fallback base FILE is never read through a link
/// out of the temp dir. The test uses a fallback dir it created itself and
/// never creates anything in the shared one.
#[cfg(unix)]
#[test]
fn fallback_base_file_link_out_of_temp_is_not_read() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("fallback-link");
    let _env = TestEnv::set(&[
        (
            BASE_CONFIG_PATH_ENV_VAR,
            Some("/apollo-no-such-dir/config.toml".as_ref()),
        ),
        (
            CONFIG_PATH_ENV_VAR,
            Some(root.root.join("o/config.toml").as_os_str()),
        ),
    ]);
    let shared = std::env::temp_dir().join("apollo-unit-no-herdr");
    let shared_before = std::fs::symlink_metadata(&shared)
        .ok()
        .map(|meta| meta.len());
    let fallback = root.root.join("fallback");
    std::fs::create_dir(&fallback).unwrap(); // exclusively ours
    let file = fallback.join("config.toml");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/outside-base.toml");
    std::os::unix::fs::symlink(&fixture, &file).unwrap();

    crate::config::io::TEST_FALLBACK_DIR.with(|dir| *dir.borrow_mut() = Some(fallback.clone()));
    let base = base_config_path();
    let confirm_close = load_merged().config.ui.confirm_close;
    crate::config::io::TEST_FALLBACK_DIR.with(|dir| *dir.borrow_mut() = None);

    assert_ne!(base, file, "the linked fallback file was used");
    assert!(confirm_close, "the outside file was read");
    assert_eq!(
        std::fs::symlink_metadata(&shared)
            .ok()
            .map(|meta| meta.len()),
        shared_before,
        "the shared fallback dir was touched"
    );
}

/// Item 3 (POSIX QA): a test's own fallback dir is honoured.
#[cfg(unix)]
#[test]
fn own_fallback_dir_is_honoured() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("fallback-own");
    let _env = TestEnv::set(&[(
        BASE_CONFIG_PATH_ENV_VAR,
        Some("/apollo-no-such-dir/config.toml".as_ref()),
    )]);
    let fallback = root.root.join("fallback");
    std::fs::create_dir(&fallback).unwrap();
    crate::config::io::TEST_FALLBACK_DIR.with(|dir| *dir.borrow_mut() = Some(fallback.clone()));
    let base = base_config_path();
    crate::config::io::TEST_FALLBACK_DIR.with(|dir| *dir.borrow_mut() = None);
    assert_eq!(base, fallback.join("config.toml"));
}

// ---------------------------------------------------------------------------
// POSIX path resolution (T5 root cause)
// ---------------------------------------------------------------------------

/// The reviewer's repro: an overlay link whose target is
/// `missing/../victim.toml`. The OS cannot open that path (ENOENT), so the
/// layer is missing and a save refuses; the victim is never replaced.
#[cfg(unix)]
#[test]
fn link_to_dotdot_after_missing_never_replaces_the_victim() {
    use std::os::unix::fs::symlink;
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("posix-victim");
    let dir = root.root.join("o");
    std::fs::create_dir(&dir).unwrap();
    let victim = dir.join("victim.toml");
    write(&victim, "[ui]\nconfirm_close = false\n");
    let before = identity(&victim);
    let relative = dir.join("relative.toml");
    symlink("missing/../victim.toml", &relative).unwrap();
    let absolute = dir.join("absolute.toml");
    symlink(dir.join("missing/../victim.toml"), &absolute).unwrap();

    for overlay in [&relative, &absolute] {
        let _env = TestEnv::set(&[
            (CONFIG_PATH_ENV_VAR, Some(overlay.as_os_str())),
            (
                BASE_CONFIG_PATH_ENV_VAR,
                Some(root.root.join("b/config.toml").as_os_str()),
            ),
        ]);
        let err = save().unwrap_err();
        assert!(
            err.contains("path does not exist"),
            "{}: {err}",
            overlay.display()
        );
        assert!(
            load_merged().config.ui.confirm_close,
            "{}: the victim was read",
            overlay.display()
        );
        let live = load_live_merged().unwrap();
        assert!(live.config.ui.confirm_close, "{}", overlay.display());
        assert_eq!(identity(&victim), before, "{}", overlay.display());
        assert!(!dir.join("missing").exists(), "{}", overlay.display());
    }
}

/// A relative `../real.toml` link in an existing dir (as dot-configs makes)
/// still reads and writes, and the link stays a link.
#[cfg(unix)]
#[test]
fn relative_parent_link_reads_and_writes() {
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("posix-parent-link");
    let real = root.root.join("real.toml");
    write(&real, "[ui]\nconfirm_close = false\n");
    let dir = root.root.join("o");
    std::fs::create_dir(&dir).unwrap();
    let link = dir.join("config.toml");
    std::os::unix::fs::symlink("../real.toml", &link).unwrap();
    let _env = TestEnv::set(&[
        (CONFIG_PATH_ENV_VAR, Some(link.as_os_str())),
        (
            BASE_CONFIG_PATH_ENV_VAR,
            Some(root.root.join("b/config.toml").as_os_str()),
        ),
    ]);
    assert!(!load_merged().config.ui.confirm_close);
    assert!(!load_live_merged().unwrap().config.ui.confirm_close);
    save().unwrap();
    let written = std::fs::read_to_string(&real).unwrap();
    assert!(written.contains("delivery = \"herdr\""), "{written}");
    assert!(written.contains("confirm_close = false"), "{written}");
    assert!(std::fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
}

/// Reader and writer resolve every path alike, and never to an existing
/// file the OS itself cannot open at that path.
#[cfg(unix)]
#[test]
fn reader_and_writer_resolve_alike() {
    use std::os::unix::fs::symlink;
    let _guard = test_config_env_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let root = TempAppRoot::new("posix-agree");
    let r = root.root.clone();
    write(&r.join("real.toml"), "a = 1\n");
    std::fs::create_dir(r.join("o")).unwrap();
    write(&r.join("o/victim.toml"), "a = 2\n");
    symlink("missing/../victim.toml", r.join("o/dotdot.toml")).unwrap();
    symlink(r.join("missing/../real.toml"), r.join("o/abs-dotdot.toml")).unwrap();
    symlink("../real.toml", r.join("o/parent.toml")).unwrap();
    symlink("o", r.join("dirlink")).unwrap();
    symlink("../o/./parent.toml", r.join("o/dot-hop.toml")).unwrap();
    let paths = [
        r.join("o/dotdot.toml"),
        r.join("o/abs-dotdot.toml"),
        r.join("o/parent.toml"),
        r.join("dirlink/parent.toml"),
        r.join("dirlink/../real.toml"),
        r.join("o/./parent.toml"),
        r.join("o/../real.toml"),
        r.join("o/dot-hop.toml"),
        r.join("missing/../real.toml"),
        r.join("missing/./real.toml"),
        r.join("new/sub/config.toml"),
    ];
    for path in &paths {
        let read = super::layer_read_target(path);
        let write = crate::integration::resolve_config_target_chain(path)
            .map(|chain| chain.last().cloned().unwrap());
        assert_eq!(
            read.as_ref().ok(),
            write.as_ref().ok(),
            "{}: reader {read:?}, writer {write:?}",
            path.display()
        );
        assert_eq!(read.is_err(), write.is_err(), "{}", path.display());
        match std::fs::metadata(path) {
            Ok(_) => assert_eq!(
                read.as_ref().ok(),
                Some(&std::fs::canonicalize(path).unwrap()),
                "{}",
                path.display()
            ),
            Err(_) => {
                if let Ok(real) = &read {
                    assert!(
                        !real.exists(),
                        "{} resolves to {}, which the OS cannot open at that path",
                        path.display(),
                        real.display()
                    );
                }
            }
        }
    }
}

/// Windows drive-relative paths (a prefix with no root) are invalid in the
/// env vars. The predicate reads the text, so this runs on every OS.
#[test]
fn drive_relative_paths_are_detected_on_every_os() {
    use crate::config::io::has_prefix_without_root;
    for text in ["C:x", "C:..\\x", "c:config.toml", "C:", "z:./a"] {
        assert!(has_prefix_without_root(text.as_ref()), "{text}");
    }
    for text in [
        "C:\\x",
        "C:/x",
        "/x",
        "x",
        "./x",
        "ab:c",
        "\\\\server\\share\\x",
        "/C:x",
        "",
    ] {
        assert!(!has_prefix_without_root(text.as_ref()), "{text}");
    }
}
