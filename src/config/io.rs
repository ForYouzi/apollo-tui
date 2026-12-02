use std::path::{Path, PathBuf};

use super::{model::LoadedConfig, Config, CONFIG_PATH_ENV_VAR};

const KNOWN_TOP_LEVEL_CONFIG_KEYS: &[&str] = &[
    "advanced",
    "experimental",
    "keys",
    "onboarding",
    "remote",
    "server",
    "session",
    "terminal",
    "theme",
    "ui",
    "update",
    "worktrees",
];

pub fn app_dir_name() -> &'static str {
    if cfg!(debug_assertions) {
        "apollo-dev"
    } else {
        "apollo"
    }
}

pub fn config_dir() -> PathBuf {
    config_dir_named(app_dir_name())
}

/// herdr's own config dir, found the way stock herdr finds it (release name).
pub(super) fn herdr_config_dir() -> PathBuf {
    let dir = config_dir_named("herdr");
    // Unit tests never read the developer's real herdr config, on any OS.
    #[cfg(test)]
    if !is_test_temp(&dir) {
        return test_base_fallback_dir();
    }
    dir
}

/// Where a unit test's base points when its env names no temp base.
#[cfg(test)]
pub(super) fn test_base_fallback_dir() -> PathBuf {
    TEST_FALLBACK_DIR
        .with(|dir| dir.borrow().clone())
        .unwrap_or_else(|| std::env::temp_dir().join("apollo-unit-no-herdr"))
}

// Test seam: a fallback dir a test created itself, for this thread only.
#[cfg(test)]
thread_local! {
    pub(super) static TEST_FALLBACK_DIR: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// A path that really lies under the temp dirs a unit test may own: links
/// are resolved first, so one pointing out of temp does not count.
#[cfg(test)]
pub(super) fn is_test_temp(path: &Path) -> bool {
    let Some(real) = real_path(path) else {
        return false;
    };
    let temps = [
        real_path(&std::env::temp_dir()),
        cfg!(unix).then(|| real_path(Path::new("/tmp"))).flatten(),
    ];
    temps
        .into_iter()
        .flatten()
        .any(|temp| real.starts_with(temp))
}

fn config_dir_named(name: &str) -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join(name);
    }
    platform_config_dir(name)
}

pub fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_STATE_HOME") {
        return PathBuf::from(dir).join(app_dir_name());
    }
    platform_state_dir()
}

#[cfg(windows)]
fn platform_config_dir(name: &str) -> PathBuf {
    if let Ok(dir) = std::env::var("APPDATA") {
        return PathBuf::from(dir).join(name);
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile)
            .join("AppData")
            .join("Roaming")
            .join(name);
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(format!(".config/{name}"));
    }
    std::env::temp_dir().join(name)
}

/// Unit tests never fall back to the developer's real dirs under HOME: only a
/// temp HOME a test made counts; otherwise they use the temp-dir fallback.
#[cfg(all(test, not(windows)))]
fn home_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    is_test_temp(&home).then_some(home)
}

#[cfg(all(not(test), not(windows)))]
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

#[cfg(not(windows))]
fn platform_config_dir(name: &str) -> PathBuf {
    if let Some(home) = home_dir() {
        home.join(format!(".config/{name}"))
    } else {
        std::env::temp_dir().join(name)
    }
}

#[cfg(windows)]
fn platform_state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(dir).join(app_dir_name());
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join(app_dir_name());
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(format!(".local/state/{}", app_dir_name()));
    }
    std::env::temp_dir().join(format!("{}-state", app_dir_name()))
}

#[cfg(not(windows))]
fn platform_state_dir() -> PathBuf {
    if let Some(home) = home_dir() {
        home.join(format!(".local/state/{}", app_dir_name()))
    } else {
        std::env::temp_dir().join(format!("{}-state", app_dir_name()))
    }
}

/// Refuses roots that resolve into herdr's directories, then makes the apollo
/// config and state roots private, user-owned directories. Runs before any
/// socket or log write.
// shortcut: trust boundary (spec-b1 item 6a): single user, no adversary. The
// roots (config, state, sessions dir, active and named session dirs) and every
// socket connect or bind are guarded. Links a user hand-places inside apollo's
// own private 0700 roots (per-file links, hard links, case-only aliases) are
// out of scope, like a hand-copied binary.
pub(crate) fn ensure_private_roots() -> std::io::Result<()> {
    // Checked first, so a bad root is never mistaken for a herdr root.
    for var in ["XDG_CONFIG_HOME", "XDG_STATE_HOME"] {
        if let Some(problem) = env_path_problem(var) {
            return Err(std::io::Error::other(problem));
        }
    }
    #[cfg(unix)]
    {
        let dirs = [config_dir(), state_dir()];
        let sessions = config_dir().join("sessions");
        for dir in dirs.iter().chain([&sessions, &crate::session::data_dir()]) {
            refuse_stock_alias(dir)?;
        }
        // shortcut: the check and the create are not atomic; a link swapped in
        // between them is not caught. Single-user trust, as upstream; upgrade
        // with openat/O_NOFOLLOW walks if an adversary can write these parents.
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        for dir in &dirs {
            ensure_private_dir_for(dir, uid)?;
        }
    }
    Ok(())
}

/// herdr's own roots, matching its `platform_*_dir`: the XDG, home and
/// temp-dir config and state dirs, release and dev; on Windows also the
/// `%APPDATA%` and `%LOCALAPPDATA%` dirs.
pub(super) fn stock_roots() -> Vec<PathBuf> {
    let mut roots = stock_roots_for(
        cfg!(windows),
        &|key| std::env::var_os(key),
        &std::env::temp_dir(),
    );
    roots.extend(["herdr", "herdr-dev"].map(config_dir_named));
    roots
}

/// herdr's roots for the env `env` gives, as on Windows when `is_windows`.
pub(super) fn stock_roots_for(
    is_windows: bool,
    env: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    temp: &Path,
) -> Vec<PathBuf> {
    let var = |key: &str| env(key).map(PathBuf::from);
    let home = var("HOME");
    let mut bases = vec![
        var("XDG_CONFIG_HOME"),
        var("XDG_STATE_HOME"),
        home.as_ref().map(|home| home.join(".config")),
        home.as_ref().map(|home| home.join(".local").join("state")),
    ];
    if is_windows {
        let profile = var("USERPROFILE");
        bases.extend([
            var("APPDATA"),
            var("LOCALAPPDATA"),
            profile
                .as_ref()
                .map(|profile| profile.join("AppData").join("Roaming")),
            profile
                .as_ref()
                .map(|profile| profile.join("AppData").join("Local")),
        ]);
    }
    bases
        .into_iter()
        .flatten()
        .flat_map(|base| [base.join("herdr"), base.join("herdr-dev")])
        .chain(["herdr", "herdr-dev", "herdr-state", "herdr-dev-state"].map(|name| temp.join(name)))
        .collect()
}

/// Whether `path` really lies in one of `roots`. A path or root that cannot
/// be resolved might be anywhere, so it counts as a match.
pub(super) fn is_stock_among(path: &Path, roots: &[PathBuf]) -> bool {
    real_path(path).is_none_or(|real| is_stock_real(&real, roots))
}

fn is_stock_real(real: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|stock| real_path(stock).is_none_or(|stock| path_within(real, &stock)))
}

/// Filesystems that ignore case by default: APFS/HFS+ and NTFS.
// shortcut: macOS and Windows always fold case, even on a case-sensitive
// volume. That can only refuse more, never write herdr's file.
pub(super) const CASE_INSENSITIVE: bool = cfg!(any(target_os = "macos", windows));

/// Whether `inner` is `outer` or below it, component by component (case
/// folded where the filesystem ignores case).
pub(super) fn path_within(inner: &Path, outer: &Path) -> bool {
    let key = |path: &Path| -> Vec<String> {
        path.components()
            .map(|part| {
                let part = part.as_os_str().to_string_lossy();
                if CASE_INSENSITIVE {
                    part.to_lowercase()
                } else {
                    part.into_owned()
                }
            })
            .collect()
    };
    let (inner, outer) = (key(inner), key(outer));
    inner.len() >= outer.len() && inner[..outer.len()] == outer[..]
}

/// Whether `path`, as written, has a `.` or `..` segment. Checked on the raw
/// text: `Path::components` drops inner `.` segments.
pub(crate) fn has_dot_segment(path: &Path) -> bool {
    path.as_os_str()
        .as_encoded_bytes()
        .split(|byte| *byte == b'/' || (cfg!(windows) && *byte == b'\\'))
        .any(|segment| segment == b"." || segment == b"..")
}

/// Whether `text` is a Windows drive-relative path: a drive prefix with no
/// root after it (`C:x`, `C:..\\x`). Judged on the text, so it means the same
/// on every OS.
pub(crate) fn has_prefix_without_root(text: &std::ffi::OsStr) -> bool {
    match text.as_encoded_bytes() {
        [drive, b':'] => drive.is_ascii_alphabetic(),
        [drive, b':', next, ..] => drive.is_ascii_alphabetic() && *next != b'/' && *next != b'\\',
        _ => false,
    }
}

/// An error naming `var` when the path it holds has a `.` or `..` segment.
/// One rule for reads and writes, so both always mean the same file.
pub(crate) fn env_path_problem(var: &str) -> Option<String> {
    let value = std::env::var_os(var)?;
    if has_dot_segment(Path::new(&value)) {
        return Some(format!("{var} must not contain '.' or '..' components"));
    }
    // `C:x` is relative to drive C's own current dir: never a fixed file.
    (cfg!(windows) && has_prefix_without_root(&value))
        .then(|| format!("{var} must not be a drive-relative path"))
}

/// `path` made absolute with `.` and `..` applied lexically, no link
/// followed: where the path as written points.
pub(super) fn lexical_path(path: &Path) -> PathBuf {
    let path = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The real path `path` names: every link in every component followed,
/// `.` and `..` applied, an empty path as the current dir, existing parts in
/// their stored spelling, a missing tail kept. `None` when it cannot be
/// judged (a loop, no permission, a file used as a dir). The one normalizer
/// every guard comparison uses.
pub(super) fn real_path(path: &Path) -> Option<PathBuf> {
    crate::integration::walk_path(path)
        .ok()
        .map(|walk| walk.real)
}

#[cfg(unix)]
fn is_stock_path(real: &Path) -> bool {
    // A stock root that cannot be resolved (no permission, link loop) might be
    // anywhere, so it counts as a match.
    is_stock_real(real, &stock_roots())
}

fn refuse_herdr(path: &Path) -> std::io::Error {
    std::io::Error::other(format!(
        "{} resolves to herdr's own directory; refusing",
        path.display()
    ))
}

/// Errors when `dir` is, or is inside, one of herdr's roots, or goes through a
/// dangling link. Never creates, changes or opens anything.
#[cfg(unix)]
pub(crate) fn refuse_stock_alias(dir: &Path) -> std::io::Result<()> {
    let Ok(walk) = crate::integration::walk_path(dir) else {
        return Err(refuse_herdr(dir));
    };
    // A link whose target is missing: what it names may appear anywhere.
    let dangling = walk.hops.iter().any(|hop| {
        matches!(std::fs::metadata(hop), Err(err) if err.kind() == std::io::ErrorKind::NotFound)
    });
    if dangling || is_stock_path(&walk.real) {
        Err(refuse_herdr(dir))
    } else {
        Ok(())
    }
}

/// Errors when the file a write, bind or connect at `path` would reach is in
/// herdr's roots. Dangling links are followed, as a save through them would be.
pub(crate) fn refuse_stock_target(path: &Path) -> std::io::Result<()> {
    if is_stock_among(path, &stock_roots()) {
        Err(refuse_herdr(path))
    } else {
        Ok(())
    }
}

/// Errors when the entry `path` itself (a link is not followed) sits in
/// herdr's roots: its real parent dir plus its own name.
pub(super) fn refuse_stock_entry(path: &Path) -> std::io::Result<()> {
    let location = path
        .file_name()
        .zip(real_path(path.parent().unwrap_or(Path::new(""))))
        .map(|(name, parent)| parent.join(name));
    match location {
        Some(location) if !is_stock_real(&location, &stock_roots()) => Ok(()),
        _ => Err(refuse_herdr(path)),
    }
}

/// Errors when any herdr root resolves to `dir` or inside it, so a recursive
/// delete of `dir` would reach herdr's files.
#[cfg(unix)]
pub(crate) fn refuse_stock_inside(dir: &Path) -> std::io::Result<()> {
    let Some(real) = real_path(dir) else {
        return Err(refuse_herdr(dir));
    };
    // An unresolvable stock root might lie inside `dir`, so it blocks the delete.
    let inside = stock_roots()
        .iter()
        .any(|stock| real_path(stock).is_none_or(|stock| path_within(&stock, &real)));
    if inside {
        return Err(std::io::Error::other(format!(
            "{} holds herdr's own directory; refusing",
            dir.display()
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn refuse_stock_inside(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn refuse_stock_alias(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Creates `dir` 0700 if missing, refuses one that is not a directory owned by
/// `uid`, and sets any other mode to exactly 0700.
#[cfg(unix)]
pub(crate) fn ensure_private_dir_for(dir: &Path, uid: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // Follows a user's linked root to the directory it names.
    let meta = std::fs::metadata(dir)?;
    if !meta.is_dir() || meta.uid() != uid {
        return Err(std::io::Error::other(format!(
            "{} must be a directory you own; refusing",
            dir.display()
        )));
    }
    if meta.mode() & 0o7777 != 0o700 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Normalize UTF-8 byte-order marks in config text.
///
/// TOML tolerates a single BOM at the very start of the document, but a BOM at
/// the start of a later line makes the parser reject the whole file. A
/// line-oriented edit can displace a leading BOM into the middle of the file,
/// so drop line-start BOMs that the TOML parser actually rejects. A U+FEFF that
/// is valid string data is kept, because its parse error would not point at it.
fn normalize_utf8_bom(content: &str) -> String {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    if !content.contains('\u{feff}') {
        return content.to_owned();
    }

    let mut normalized = content.to_owned();
    while let Err(error) = normalized.parse::<toml::Value>() {
        let Some(span) = error.span() else {
            break;
        };
        if normalized.get(span.clone()) != Some("\u{feff}") {
            break;
        }
        normalized.replace_range(span, "");
    }
    normalized
}

/// Reads a config file, or `None` when it is missing. Only a regular file is
/// read: the open never blocks (a FIFO has no writer), and anything else is
/// an error.
pub(crate) fn read_optional_config(path: &Path) -> std::io::Result<Option<String>> {
    let Some(bytes) = read_optional_config_bytes(path)? else {
        return Ok(None);
    };
    let content = String::from_utf8(bytes)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    Ok(Some(normalize_utf8_bom(&content)))
}

/// The raw bytes of a config file, as stored (BOM and line endings kept), or
/// `None` when it is missing. Same rules as `read_optional_config`.
pub(crate) fn read_optional_config_bytes(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

impl Config {
    /// Startup config: herdr's base layer under apollo's overlay.
    pub fn load() -> LoadedConfig {
        super::layers::load_merged()
    }
}

/// Validates one layer's text on its own: `Err` if it does not parse or
/// deserialize; else its unknown-key diagnostics.
pub(super) fn layer_diagnostics(content: &str) -> Result<Vec<String>, String> {
    let (_, ignored_keys) = deserialize_with_ignored::<Config, _>(toml::Deserializer::new(content))
        .map_err(|err| err.to_string())?;
    let (unknown_sections, mut diagnostics) = unknown_top_level_sections_from_str(content);
    diagnostics.extend(unknown_config_key_diagnostics(
        ignored_keys
            .into_iter()
            .filter(|path| {
                !matches!(path.as_slice(), [ConfigKeyPathSegment::Key(key)] if unknown_sections.contains(key))
            })
            .collect(),
        None,
    ));
    Ok(diagnostics)
}

/// The file a config path names: absolute paths as they are, `~/` under
/// home, anything else under the overlay's absolute dir. Layer loading has
/// already made each layer's relative paths absolute.
pub(super) fn resolve_config_relative_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    if let Some(text) = path.to_str() {
        if super::layers::names_home(text) {
            return crate::worktree::expand_tilde_path(text);
        }
    }
    let config = config_path();
    let dir = config.parent().unwrap_or_else(|| Path::new(""));
    std::path::absolute(dir)
        .unwrap_or_else(|_| dir.to_path_buf())
        .join(path)
}

pub fn config_path() -> PathBuf {
    if let Ok(path) = std::env::var(CONFIG_PATH_ENV_VAR) {
        return PathBuf::from(path);
    }
    config_dir().join("config.toml")
}

pub fn config_diagnostic_summary(diagnostics: &[String]) -> Option<String> {
    if diagnostics.is_empty() {
        return None;
    }

    let target = config_path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.toml")
        .to_string();
    let read_error = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.starts_with("config read error:"));
    let impact = if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.contains("using defaults"))
    {
        if read_error {
            " unreadable; using defaults"
        } else {
            " invalid; using defaults"
        }
    } else if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.contains("keeping current config"))
    {
        if read_error {
            " unreadable; keeping current config"
        } else {
            " invalid; keeping current config"
        }
    } else if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.contains("skipping this file"))
    {
        if read_error {
            " unreadable; skipping it"
        } else {
            " invalid; skipping it"
        }
    } else if diagnostics
        .iter()
        .all(|diagnostic| diagnostic.starts_with("unknown config key "))
    {
        " has unknown keys"
    } else {
        ""
    };

    Some(format!(
        "{target}{impact}; {} config check",
        crate::brand::BIN_NAME
    ))
}

/// Live reload: every present layer must load on its own, or the current
/// config is kept.
pub fn load_live_config() -> Result<LoadedConfig, Vec<String>> {
    super::layers::load_live_merged()
}

#[cfg(test)]
fn load_live_config_from_str(content: &str) -> Result<LoadedConfig, Vec<String>> {
    let value = content
        .parse::<toml::Value>()
        .map_err(|err| vec![format!("config parse error: {err}; keeping current config")])?;
    let table = value.as_table().ok_or_else(|| {
        vec![
            "config parse error: top-level config must be a table; keeping current config"
                .to_string(),
        ]
    })?;
    load_live_config_from_table(table)
}

pub(super) fn load_live_config_from_table(
    table: &toml::map::Map<String, toml::Value>,
) -> Result<LoadedConfig, Vec<String>> {
    let mut config = Config::default();
    let mut diagnostics = unknown_top_level_section_diagnostics(table);
    diagnostics.extend(unknown_top_level_config_key_diagnostics(table));
    let mut invalid_sections = Vec::new();

    if let Some(value) = table.get("onboarding") {
        match value.clone().try_into::<Option<bool>>() {
            Ok(onboarding) => config.onboarding = onboarding,
            Err(err) => diagnostics.push(format!(
                "invalid onboarding setting: {err}; keeping current onboarding state"
            )),
        }
    }

    load_live_section(
        table,
        "theme",
        "theme config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.theme = section,
    );
    load_live_section(
        table,
        "keys",
        "keybinding config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.keys = section,
    );
    load_live_section(
        table,
        "terminal",
        "terminal config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.terminal = section,
    );
    load_live_section(
        table,
        "session",
        "session config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.session = section,
    );
    load_live_section(
        table,
        "server",
        "server config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.server = section,
    );
    load_live_section(
        table,
        "update",
        "update config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.update = section,
    );
    load_live_section(
        table,
        "ui",
        "ui config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.ui = section,
    );
    load_live_section(
        table,
        "advanced",
        "advanced config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.advanced = section,
    );
    load_live_section(
        table,
        "worktrees",
        "worktree config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.worktrees = section,
    );
    load_live_section(
        table,
        "experimental",
        "experimental config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.experimental = section,
    );
    load_live_section(
        table,
        "remote",
        "remote config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.remote = section,
    );

    diagnostics.extend(config.theme.diagnostics());

    Ok(LoadedConfig {
        config,
        diagnostics,
        invalid_sections,
    })
}

fn unknown_top_level_sections_from_str(content: &str) -> (Vec<String>, Vec<String>) {
    let Ok(value) = content.parse::<toml::Value>() else {
        return (Vec::new(), Vec::new());
    };
    let Some(table) = value.as_table() else {
        return (Vec::new(), Vec::new());
    };

    let mut keys = Vec::new();
    let mut diagnostics = Vec::new();
    for (key, value) in table {
        if let Some(diagnostic) = unknown_top_level_section_diagnostic(key, value) {
            keys.push(key.clone());
            diagnostics.push(diagnostic);
        }
    }
    (keys, diagnostics)
}

fn unknown_top_level_section_diagnostics(
    table: &toml::map::Map<String, toml::Value>,
) -> Vec<String> {
    table
        .iter()
        .filter_map(|(key, value)| unknown_top_level_section_diagnostic(key, value))
        .collect()
}

fn unknown_top_level_section_diagnostic(key: &str, value: &toml::Value) -> Option<String> {
    if KNOWN_TOP_LEVEL_CONFIG_KEYS.contains(&key) {
        return None;
    }

    let header = if value.is_table() {
        format!("[{key}]")
    } else if value
        .as_array()
        .is_some_and(|items| !items.is_empty() && items.iter().all(toml::Value::is_table))
    {
        format!("[[{key}]]")
    } else {
        return None;
    };

    if key == "toast" {
        Some(format!(
            "unknown config section {header}; did you mean [ui.toast]? ignoring section"
        ))
    } else {
        Some(format!("unknown config section {header}; ignoring section"))
    }
}

fn unknown_top_level_config_key_diagnostics(
    table: &toml::map::Map<String, toml::Value>,
) -> Vec<String> {
    let paths = table
        .iter()
        .filter(|(key, value)| {
            !KNOWN_TOP_LEVEL_CONFIG_KEYS.contains(&key.as_str())
                && unknown_top_level_section_diagnostic(key, value).is_none()
        })
        .map(|(key, _)| vec![ConfigKeyPathSegment::Key(key.clone())])
        .collect();
    unknown_config_key_diagnostics(paths, None)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ConfigKeyPathSegment {
    Key(String),
    Index(usize),
}

fn config_key_path(path: &serde_ignored::Path<'_>) -> Vec<ConfigKeyPathSegment> {
    fn visit(path: &serde_ignored::Path<'_>, segments: &mut Vec<ConfigKeyPathSegment>) {
        match path {
            serde_ignored::Path::Root => {}
            serde_ignored::Path::Seq { parent, index } => {
                visit(parent, segments);
                segments.push(ConfigKeyPathSegment::Index(*index));
            }
            serde_ignored::Path::Map { parent, key } => {
                visit(parent, segments);
                segments.push(ConfigKeyPathSegment::Key(key.clone()));
            }
            serde_ignored::Path::Some { parent }
            | serde_ignored::Path::NewtypeStruct { parent }
            | serde_ignored::Path::NewtypeVariant { parent } => visit(parent, segments),
        }
    }

    let mut segments = Vec::new();
    visit(path, &mut segments);
    segments
}

fn format_config_key_path(path: &[ConfigKeyPathSegment]) -> String {
    path.iter()
        .map(|segment| match segment {
            ConfigKeyPathSegment::Key(key)
                if !key.is_empty()
                    && key.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
                    }) =>
            {
                key.clone()
            }
            ConfigKeyPathSegment::Key(key) => toml::Value::String(key.clone()).to_string(),
            ConfigKeyPathSegment::Index(index) => index.to_string(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

fn unknown_config_key_diagnostics(
    paths: Vec<Vec<ConfigKeyPathSegment>>,
    section: Option<&str>,
) -> Vec<String> {
    let mut paths: Vec<Vec<ConfigKeyPathSegment>> = paths
        .into_iter()
        .map(|mut path| {
            if let Some(section) = section {
                path.insert(0, ConfigKeyPathSegment::Key(section.to_string()));
            }
            path
        })
        .collect();
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .map(|path| {
            format!(
                "unknown config key {}; ignoring key",
                format_config_key_path(&path)
            )
        })
        .collect()
}

fn deserialize_with_ignored<'de, T, D>(
    deserializer: D,
) -> Result<(T, Vec<Vec<ConfigKeyPathSegment>>), D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    let mut ignored = Vec::new();
    let value = serde_ignored::deserialize(deserializer, |path| {
        ignored.push(config_key_path(&path));
    })?;
    Ok((value, ignored))
}

fn load_live_section<T>(
    table: &toml::map::Map<String, toml::Value>,
    section: &'static str,
    label: &str,
    diagnostics: &mut Vec<String>,
    invalid_sections: &mut Vec<String>,
    apply: impl FnOnce(T),
) where
    T: serde::de::DeserializeOwned,
{
    let Some(value) = table.get(section) else {
        return;
    };

    match deserialize_with_ignored(value.clone()) {
        Ok((section_config, ignored_keys)) => {
            diagnostics.extend(unknown_config_key_diagnostics(ignored_keys, Some(section)));
            apply(section_config);
        }
        Err(err) => {
            diagnostics.push(format!(
                "invalid {label}: {err}; keeping current {section} settings"
            ));
            invalid_sections.push(section.to_string());
        }
    }
}

pub(crate) fn upsert_top_level_bool(content: &str, key: &str, value: bool) -> String {
    let replacement = format!("{key} = {value}");
    let mut lines: Vec<String> = content.lines().map(|line| line.to_string()).collect();
    let mut in_section = false;

    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = true;
            continue;
        }
        if in_section {
            continue;
        }
        if trimmed.starts_with(&format!("{key} ")) || trimmed.starts_with(&format!("{key}=")) {
            *line = replacement.clone();
            return lines.join("\n") + "\n";
        }
    }

    if lines.is_empty() {
        format!("{replacement}\n")
    } else {
        format!("{replacement}\n{}\n", lines.join("\n").trim_end())
    }
}

/// Write a key = value pair in a TOML section (creates section if missing).
pub fn upsert_section_value(content: &str, section: &str, key: &str, value: &str) -> String {
    upsert_section_raw(content, section, key, value)
}

pub fn upsert_section_bool(content: &str, section: &str, key: &str, value: bool) -> String {
    upsert_section_raw(content, section, key, &value.to_string())
}

pub fn remove_section_key(content: &str, section: &str, key: &str) -> String {
    let header = format!("[{section}]");
    let lines: Vec<&str> = content.lines().collect();
    let mut result = Vec::new();
    let mut i = 0;
    let mut in_section = false;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == header;
            result.push(line.to_string());
            i += 1;
            continue;
        }

        if in_section
            && (trimmed.starts_with(&format!("{key} ")) || trimmed.starts_with(&format!("{key}=")))
        {
            i += 1;
            continue;
        }

        result.push(line.to_string());
        i += 1;
    }

    result.join("\n") + "\n"
}

pub fn remove_keybinding_config_sections(content: &str) -> (String, bool) {
    let mut result = Vec::new();
    let mut removed = false;
    let mut skipping_key_section = false;
    let mut in_table = false;

    for line in content.lines() {
        let trimmed = line.trim();

        if let Some(table_name) = toml_table_header_name(trimmed) {
            in_table = true;
            skipping_key_section = is_keys_table_name(table_name);
            if skipping_key_section {
                removed = true;
                continue;
            }
        } else if skipping_key_section || (!in_table && is_top_level_keys_assignment(trimmed)) {
            removed = true;
            continue;
        }

        result.push(line.to_string());
    }

    let mut updated = result.join("\n");
    if content.ends_with('\n') || !updated.is_empty() {
        updated.push('\n');
    }
    (updated, removed)
}

fn toml_table_header_name(trimmed: &str) -> Option<&str> {
    if let Some(name) = trimmed
        .strip_prefix("[[")
        .and_then(|value| value.strip_suffix("]]"))
    {
        return Some(name.trim());
    }
    trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .map(str::trim)
}

fn is_keys_table_name(name: &str) -> bool {
    name == "keys" || name.starts_with("keys.")
}

fn is_top_level_keys_assignment(trimmed: &str) -> bool {
    trimmed.starts_with("keys ") || trimmed.starts_with("keys=") || trimmed.starts_with("keys.")
}

fn upsert_section_raw(content: &str, section: &str, key: &str, value: &str) -> String {
    let header = format!("[{section}]");
    let assignment = format!("{key} = {value}");
    let lines: Vec<&str> = content.lines().collect();
    let mut result = Vec::new();
    let mut i = 0;
    let mut found_section = false;
    let mut inserted = false;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed == header {
            found_section = true;
            result.push(line.to_string());
            i += 1;

            while i < lines.len() {
                let current = lines[i];
                let current_trimmed = current.trim();
                if current_trimmed.starts_with('[') && current_trimmed.ends_with(']') {
                    if !inserted {
                        result.push(assignment.clone());
                        inserted = true;
                    }
                    break;
                }

                if current_trimmed.starts_with(&format!("{key} "))
                    || current_trimmed.starts_with(&format!("{key}="))
                {
                    result.push(assignment.clone());
                    inserted = true;
                } else {
                    result.push(current.to_string());
                }
                i += 1;
            }

            continue;
        }

        result.push(line.to_string());
        i += 1;
    }

    if !found_section {
        if !result.is_empty() && !result.last().is_some_and(|line| line.trim().is_empty()) {
            result.push(String::new());
        }
        result.push(header);
        result.push(assignment);
    } else if !inserted {
        result.push(assignment);
    }

    result.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    mod roots {
        use super::*;
        use sha2::{Digest, Sha256};
        use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

        struct TempRoot(PathBuf);

        impl TempRoot {
            fn new(name: &str) -> Self {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos();
                let dir = std::env::temp_dir().join(format!(
                    "apollo-roots-{name}-{}-{nanos}",
                    std::process::id()
                ));
                std::fs::create_dir_all(&dir).unwrap();
                Self(dir)
            }
        }

        impl Drop for TempRoot {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        /// Temp app roots under `root`, with no session selected.
        fn app_env(root: &Path) -> [crate::config::TestEnv; 2] {
            [
                crate::config::TestEnv::app_roots(root),
                crate::config::TestEnv::set(&[(crate::session::SESSION_ENV_VAR, None)]),
            ]
        }

        fn mode(path: &Path) -> u32 {
            std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
        }

        /// SHA-256 of every file below `root`, with each entry's mode.
        fn hashes(root: &Path) -> Vec<(PathBuf, u32, String)> {
            let mut out = Vec::new();
            let mut stack = vec![root.to_path_buf()];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).unwrap() {
                    let path = entry.unwrap().path();
                    let meta = std::fs::symlink_metadata(&path).unwrap();
                    let digest = if meta.is_file() {
                        format!("{:x}", Sha256::digest(std::fs::read(&path).unwrap()))
                    } else {
                        if meta.is_dir() {
                            stack.push(path.clone());
                        }
                        String::new()
                    };
                    out.push((path, meta.mode(), digest));
                }
            }
            out.sort();
            out
        }

        fn seed_stock(stock: &Path) {
            std::fs::create_dir_all(stock.join("sessions/work")).unwrap();
            std::fs::write(stock.join("session.json"), b"{\"stock\":true}").unwrap();
            std::fs::write(stock.join("sessions/work/session.json"), b"{}").unwrap();
            std::fs::set_permissions(stock, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        #[test]
        fn apollo_root_aliasing_stock_root_is_refused() {
            let _guard = crate::config::test_config_env_lock()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let tmp = TempRoot::new("alias");
            let _env = app_env(&tmp.0);
            let config = tmp.0.join("config");
            let stock = config.join("herdr");
            seed_stock(&stock);
            let before = hashes(&stock);
            let own = config.join(app_dir_name());

            for target in [
                stock.clone(),
                stock.join("sessions/work"),
                config.join("missing"),
            ] {
                symlink(&target, &own).unwrap();
                let err = ensure_private_roots().unwrap_err();
                assert!(
                    err.to_string()
                        .contains("resolves to herdr's own directory"),
                    "{}: {err}",
                    target.display()
                );
                assert_eq!(mode(&stock), 0o755);
                assert_eq!(hashes(&stock), before);
                assert!(!config.join("missing").exists());
                assert!(!tmp.0.join("state").exists(), "no root is created first");
                std::fs::remove_file(&own).unwrap();
            }

            // A session dir that aliases a stock session dir.
            std::fs::create_dir_all(own.join("sessions")).unwrap();
            symlink(stock.join("sessions/work"), own.join("sessions/work")).unwrap();
            let session = crate::config::TestEnv::set(&[(
                crate::session::SESSION_ENV_VAR,
                Some("work".as_ref()),
            )]);
            let active = ensure_private_roots().unwrap_err();
            drop(session);
            assert!(
                active.to_string().contains("herdr's own directory"),
                "{active}"
            );
            for result in [
                crate::session::stop_session(Some("work")).map(|_| ()),
                crate::session::delete_session("work").map(|_| ()),
            ] {
                let err = result.unwrap_err();
                assert!(err.contains("herdr's own directory"), "{err}");
            }
            assert!(own.join("sessions/work").is_symlink());
            assert_eq!(mode(&stock), 0o755);
            assert_eq!(hashes(&stock), before);
        }

        #[test]
        fn dangling_stock_link_counts_as_stock_root() {
            let _guard = crate::config::test_config_env_lock()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let tmp = TempRoot::new("stock-link");
            let _env = app_env(&tmp.0);
            let config = tmp.0.join("config");
            std::fs::create_dir_all(&config).unwrap();
            // herdr's root points at apollo's, which does not exist yet.
            symlink(config.join(app_dir_name()), config.join("herdr")).unwrap();

            let err = ensure_private_roots().unwrap_err();

            assert!(err.to_string().contains("herdr's own directory"), "{err}");
            assert!(!config.join(app_dir_name()).exists());
            assert!(!tmp.0.join("state").exists());
        }

        #[test]
        fn stock_temp_fallbacks_are_stock_roots() {
            let _guard = crate::config::test_config_env_lock()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let tmp = TempRoot::new("temp-fallback");
            let temp = tmp.0.join("tmp");
            std::fs::create_dir_all(&temp).unwrap();
            let _env = crate::config::TestEnv::set(&[
                ("XDG_CONFIG_HOME", None),
                ("XDG_STATE_HOME", None),
                ("HOME", None),
                ("TMPDIR", Some(temp.as_os_str())),
            ]);
            let temp = std::env::temp_dir();

            let roots = stock_roots();
            for name in ["herdr", "herdr-dev", "herdr-state", "herdr-dev-state"] {
                assert!(roots.contains(&temp.join(name)), "{name}: {roots:?}");
            }

            let stock = temp.join("herdr-dev-state");
            std::fs::create_dir_all(&stock).unwrap();
            std::fs::set_permissions(&stock, std::fs::Permissions::from_mode(0o755)).unwrap();
            let own = temp.join(app_dir_name());
            symlink(&stock, &own).unwrap();
            let err = refuse_stock_alias(&own).unwrap_err();
            assert!(err.to_string().contains("herdr's own directory"), "{err}");
            assert_eq!(mode(&stock), 0o755);
        }

        #[test]
        fn stock_write_targets_are_refused() {
            let _guard = crate::config::test_config_env_lock()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let tmp = TempRoot::new("targets");
            let _env = app_env(&tmp.0);
            let config = tmp.0.join("config");
            let stock = config.join("herdr");
            seed_stock(&stock);
            let before = hashes(&stock);
            let own = config.join(app_dir_name());
            std::fs::create_dir_all(&own).unwrap();

            symlink(stock.join("session.json"), own.join("linked.json")).unwrap();
            symlink(stock.join("new.json"), own.join("dangling.json")).unwrap();
            symlink(&stock, own.join("linked-dir")).unwrap();
            for target in [
                own.join("linked.json"),
                own.join("dangling.json"),
                own.join("linked-dir/fresh.sock"),
            ] {
                let err = refuse_stock_target(&target).unwrap_err();
                assert!(
                    err.to_string().contains("herdr's own directory"),
                    "{}: {err}",
                    target.display()
                );
            }
            refuse_stock_target(&own.join("session.json")).unwrap();
            assert_eq!(hashes(&stock), before);
        }

        #[test]
        fn unreadable_parent_is_not_treated_as_missing() {
            // SAFETY: geteuid has no preconditions.
            if unsafe { libc::geteuid() } == 0 {
                return; // root ignores directory permissions
            }
            let tmp = TempRoot::new("noperm");
            let locked = tmp.0.join("locked");
            std::fs::create_dir(&locked).unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600)).unwrap();
            let resolved = real_path(&locked.join("sessions"));
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(
                resolved.is_none(),
                "a child of a dir without search permission was resolved as missing: {resolved:?}"
            );
        }

        #[test]
        fn private_dir_mode_is_exactly_0700() {
            let tmp = TempRoot::new("exact");
            // SAFETY: geteuid has no preconditions.
            let uid = unsafe { libc::geteuid() };
            for start in [0o500, 0o300, 0o710, 0o1700] {
                let dir = tmp.0.join(format!("root-{start:o}"));
                std::fs::create_dir(&dir).unwrap();
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(start)).unwrap();
                ensure_private_dir_for(&dir, uid).unwrap();
                assert_eq!(mode(&dir), 0o700, "{start:o}");
            }
        }

        #[test]
        fn private_roots_fresh_and_tightened() {
            let tmp = TempRoot::new("private");
            // SAFETY: geteuid has no preconditions.
            let uid = unsafe { libc::geteuid() };

            let fresh = tmp.0.join("fresh/apollo");
            ensure_private_dir_for(&fresh, uid).unwrap();
            assert_eq!(mode(&fresh), 0o700);

            let open = tmp.0.join("open");
            std::fs::create_dir(&open).unwrap();
            std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(ensure_private_dir_for(&open, uid + 1).is_err());
            assert_eq!(mode(&open), 0o755);
            ensure_private_dir_for(&open, uid).unwrap();
            assert_eq!(mode(&open), 0o700);

            let file = tmp.0.join("file");
            std::fs::write(&file, b"x").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(ensure_private_dir_for(&file, uid).is_err());
            assert_eq!(mode(&file), 0o644);
        }

        #[test]
        fn ensure_private_roots_creates_both_roots_private() {
            let _guard = crate::config::test_config_env_lock()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let tmp = TempRoot::new("both");
            let _env = app_env(&tmp.0);
            std::fs::create_dir_all(config_dir()).unwrap();
            std::fs::set_permissions(config_dir(), std::fs::Permissions::from_mode(0o755)).unwrap();

            ensure_private_roots().unwrap();

            assert_eq!(mode(&config_dir()), 0o700);
            assert_eq!(mode(&state_dir()), 0o700);
        }
    }

    #[test]
    fn upsert_top_level_bool_replaces_existing_value() {
        let content = "onboarding = true\n[keys]\nprefix = \"ctrl+b\"\n";
        let updated = upsert_top_level_bool(content, "onboarding", false);
        assert!(updated.contains("onboarding = false"));
        assert!(!updated.contains("onboarding = true"));
    }

    #[test]
    fn upsert_section_bool_adds_missing_section() {
        let updated = upsert_section_bool("", "ui.toast", "enabled", true);
        assert!(updated.contains("[ui.toast]"));
        assert!(updated.contains("enabled = true"));
    }

    #[test]
    fn remove_section_key_removes_matching_key_from_section() {
        let content =
            "[ui.toast]\nenabled = true\ndelivery = \"herdr\"\n[ui.sound]\nenabled = true\n";
        let updated = remove_section_key(content, "ui.toast", "enabled");
        assert!(!updated.contains("[ui.toast]\nenabled = true"));
        assert!(updated.contains("delivery = \"herdr\""));
        assert!(updated.contains("[ui.sound]\nenabled = true"));
    }

    #[test]
    fn config_diagnostic_summary_uses_compact_actionable_banner() {
        let diagnostics = vec![
            "one".to_string(),
            "two".to_string(),
            "three".to_string(),
            "four".to_string(),
            "five".to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml; apollo config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_reports_unknown_keys_compactly() {
        let diagnostics = vec![
            "unknown config key ui.mouse_captur; ignoring key".to_string(),
            "unknown config key keys.new_tabb; ignoring key".to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml has unknown keys; apollo config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_keeps_mixed_diagnostics_generic() {
        let diagnostics = vec![
            "invalid ui config: invalid type: string; keeping current ui settings".to_string(),
            "unknown config key keys.new_tabb; ignoring key".to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml; apollo config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_reports_default_fallback() {
        let diagnostics = vec![
            "config parse error: TOML parse error at line 33, column 8\n   |\n33 | type = \"popup\"\n   |        ^^^^^^^\nunknown variant `popup`; using defaults"
                .to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml invalid; using defaults; apollo config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_reports_unreadable_config_impact() {
        let startup = vec!["config read error: permission denied; using defaults".to_string()];
        assert_eq!(
            config_diagnostic_summary(&startup).as_deref(),
            Some("config.toml unreadable; using defaults; apollo config check")
        );

        let reload =
            vec!["config read error: permission denied; keeping current config".to_string()];
        assert_eq!(
            config_diagnostic_summary(&reload).as_deref(),
            Some("config.toml unreadable; keeping current config; apollo config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_reports_skipped_layer() {
        let skipped = vec![
            "config parse error: /x/herdr/config.toml: TOML parse error; skipping this file"
                .to_string(),
        ];
        assert_eq!(
            config_diagnostic_summary(&skipped).as_deref(),
            Some("config.toml invalid; skipping it; apollo config check")
        );
        let unreadable = vec![
            "config read error: /x/herdr/config.toml: permission denied; skipping this file"
                .to_string(),
        ];
        assert_eq!(
            config_diagnostic_summary(&unreadable).as_deref(),
            Some("config.toml unreadable; skipping it; apollo config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_reports_retained_live_config() {
        let diagnostics = vec![
            "config parse error: TOML parse error at line 7, column 4; keeping current config"
                .to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml invalid; keeping current config; apollo config check")
        );
    }

    #[test]
    fn config_loaders_report_unreadable_path() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path =
            std::env::temp_dir().join(format!("herdr-config-unreadable-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let startup = Config::load();
        assert!(startup
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("config read error")
                && diagnostic.contains("using defaults")));

        let reload = load_live_config().unwrap_err();
        assert!(reload.iter().any(|diagnostic| {
            diagnostic.contains("config read error")
                && diagnostic.contains("keeping current config")
        }));

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_dir_all(path);
    }

    #[test]
    fn load_live_config_parses_session_section() {
        let loaded = load_live_config_from_str(
            r#"
[session]
resume_agents_on_restore = true
"#,
        )
        .unwrap();

        assert!(loaded.config.session.resume_agents_on_restore);
        assert!(loaded.diagnostics.is_empty());
        assert!(loaded.invalid_sections.is_empty());
    }

    #[test]
    fn load_live_config_warns_about_unknown_theme_names() {
        let loaded = load_live_config_from_str(
            r#"
[theme]
name = "catppucin"
"#,
        )
        .unwrap();

        assert_eq!(loaded.diagnostics.len(), 1);
        assert!(loaded.diagnostics[0].contains("theme.name = \"catppucin\""));
    }

    #[test]
    fn load_live_config_warns_about_unknown_top_level_sections() {
        let loaded = load_live_config_from_str(
            r#"
[toast]
delivery = "system"

[ui.toast]
delivery = "herdr"
"#,
        )
        .unwrap();

        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config section [toast]; did you mean [ui.toast]? ignoring section"]
        );
        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(
            loaded.config.ui.toast.delivery,
            super::super::ToastDelivery::Herdr
        );
    }

    #[test]
    fn load_live_config_warns_about_unknown_keys_and_applies_known_siblings() {
        let loaded = load_live_config_from_str(
            r##"
plugin = []

[theme.custom]
accentt = "#ffffff"

[advanced]
scrollback_lines = 42

[keys]
fullscreen = "prefix+z"
new_tabb = "prefix+t"

[[keys.command]]
key = "prefix+g"
command = "git status"
descrption = "status"

[ui]
mouse_capture = false
mouse_captur = true
"foo.bar" = true
"foo.?.bar" = false

[ui.toast]
enabled = true
delivry = "system"

[ui.sidebar.agents.rows_by_agent]
claude = [["terminal_title"]]
"##,
        )
        .unwrap();

        assert_eq!(
            loaded.diagnostics,
            vec![
                "unknown config key plugin; ignoring key",
                "unknown config key theme.custom.accentt; ignoring key",
                "unknown config key keys.command.0.descrption; ignoring key",
                "unknown config key keys.new_tabb; ignoring key",
                "unknown config key ui.\"foo.?.bar\"; ignoring key",
                "unknown config key ui.\"foo.bar\"; ignoring key",
                "unknown config key ui.mouse_captur; ignoring key",
                "unknown config key ui.toast.delivry; ignoring key",
            ]
        );
        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(loaded.config.advanced.scrollback_limit_bytes, 42);
        assert!(!loaded.config.ui.mouse_capture);
        assert_eq!(
            loaded.config.ui.toast.delivery,
            super::super::ToastDelivery::Herdr
        );
        assert!(loaded
            .config
            .keybinds()
            .zoom
            .bindings
            .iter()
            .any(|binding| binding.label == "prefix+z"));
    }

    #[test]
    fn load_live_config_accepts_legacy_agent_panel_scope_without_warning() {
        let loaded = load_live_config_from_str(
            r#"
[ui]
agent_panel_scope = "current"
agent_panel_sort = "priority"
"#,
        )
        .unwrap();

        assert!(loaded.diagnostics.is_empty());
        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(
            loaded.config.ui.agent_panel_sort,
            super::super::AgentPanelSortConfig::Priority
        );
    }

    #[test]
    fn load_live_config_discards_ignored_keys_from_an_invalid_section() {
        let loaded = load_live_config_from_str(
            r#"
[ui]
mouse_capture = "yes"
mouse_captur = true
"#,
        )
        .unwrap();

        assert_eq!(loaded.diagnostics.len(), 1);
        assert!(loaded.diagnostics[0].contains("invalid ui config"));
        assert!(!loaded.diagnostics[0].starts_with("unknown config key"));
        assert_eq!(loaded.invalid_sections, vec!["ui"]);
    }

    #[test]
    fn startup_config_accepts_legacy_agent_panel_scope_without_warning() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "herdr-config-legacy-agent-panel-scope-{}.toml",
            std::process::id()
        ));
        std::fs::write(&path, "[ui]\nagent_panel_scope = \"all\"\n").unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let loaded = Config::load();

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);

        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    }

    #[test]
    fn startup_config_load_warns_about_unknown_top_level_sections() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "herdr-config-unknown-section-{}.toml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"
[[plugin]]
id = "example"

[ui.toast]
delivery = "system"
"#,
        )
        .unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let loaded = Config::load();

        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config section [[plugin]]; ignoring section"]
        );
        assert_eq!(
            loaded.config.ui.toast.delivery,
            super::super::ToastDelivery::System
        );

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn remove_keybinding_config_sections_removes_keys_tables_only() {
        let content = r#"onboarding = false

[theme]
name = "catppuccin"

[keys]
prefix = "ctrl+a"
new_tab = "c"

[[keys.command]]
key = "g"
command = "lazygit"

[keys.indexed]
tabs = "ctrl"

[ui]
mouse_capture = false
"#;

        let (updated, removed) = remove_keybinding_config_sections(content);

        assert!(removed);
        assert!(updated.contains("onboarding = false"));
        assert!(updated.contains("[theme]\nname = \"catppuccin\""));
        assert!(updated.contains("[ui]\nmouse_capture = false"));
        assert!(!updated.contains("[keys]"));
        assert!(!updated.contains("[[keys.command]]"));
        assert!(!updated.contains("[keys.indexed]"));
        assert!(toml::from_str::<toml::Value>(&updated).is_ok());
    }

    #[test]
    fn remove_keybinding_config_sections_reports_noop_without_keys() {
        let content = "[ui]\nmouse_capture = true\n";
        let (updated, removed) = remove_keybinding_config_sections(content);
        assert!(!removed);
        assert_eq!(updated, content);
    }

    #[test]
    fn normalize_utf8_bom_removes_a_leading_bom() {
        let content = "\u{feff}onboarding = false\n[terminal]\n";
        assert_eq!(
            normalize_utf8_bom(content),
            "onboarding = false\n[terminal]\n"
        );
    }

    #[test]
    fn normalize_utf8_bom_recovers_from_a_displaced_mid_file_bom() {
        let content = "onboarding = false\n\u{feff}[terminal]\ndefault_shell = \"pwsh.exe\"\n";
        let normalized = normalize_utf8_bom(content);
        assert_eq!(
            normalized,
            "onboarding = false\n[terminal]\ndefault_shell = \"pwsh.exe\"\n"
        );
        assert!(normalized.parse::<toml::Value>().is_ok());
    }

    #[test]
    fn normalize_utf8_bom_preserves_boms_in_multiline_basic_strings() {
        let content = "[theme]\nname = \"\"\"\nfirst\n\u{feff}second\n\"\"\"\n";
        assert!(content.parse::<toml::Value>().is_ok());
        assert_eq!(normalize_utf8_bom(content), content);
    }

    #[test]
    fn normalize_utf8_bom_preserves_boms_in_multiline_literal_strings() {
        let content = "[theme]\nname = '''\nfirst\n\u{feff}second\n'''\n";
        assert!(content.parse::<toml::Value>().is_ok());
        assert_eq!(normalize_utf8_bom(content), content);
    }

    #[test]
    fn normalize_utf8_bom_preserves_string_boms_despite_other_errors() {
        let content = "[theme]\nname = \"\"\"\nfirst\n\u{feff}second\n\"\"\"\nbroken = \n";
        assert!(content.parse::<toml::Value>().is_err());
        assert_eq!(normalize_utf8_bom(content), content);
    }

    #[test]
    fn config_load_recovers_from_a_mid_file_bom() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "herdr-config-mid-file-bom-{}.toml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            b"onboarding = false\n\xEF\xBB\xBF[terminal]\ndefault_shell = \"pwsh.exe\"\n",
        )
        .unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let loaded = Config::load();

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);

        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert_eq!(loaded.config.terminal.default_shell, "pwsh.exe");
    }
}
