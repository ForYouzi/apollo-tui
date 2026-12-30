use std::path::{Path, PathBuf};

use super::{model::LoadedConfig, Config, CONFIG_PATH_ENV_VAR};

const KNOWN_TOP_LEVEL_CONFIG_KEYS: &[&str] = &[
    "advanced",
    "experimental",
    "keys",
    "log",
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
    user_config_root()
        .unwrap_or_else(std::env::temp_dir)
        .join(app_dir_name())
}

fn user_config_root() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(dir));
    }
    #[cfg(windows)]
    if let Some(dir) = windows_roaming_root(std::env::var("APPDATA").ok(), || {
        std::env::var("USERPROFILE").ok()
    }) {
        return Some(dir);
    }
    std::env::var("HOME")
        .ok()
        .map(|home| PathBuf::from(home).join(".config"))
}

#[cfg(any(windows, test))]
fn windows_roaming_root(
    appdata: Option<String>,
    profile: impl FnOnce() -> Option<String>,
) -> Option<PathBuf> {
    appdata
        .map(PathBuf::from)
        .or_else(|| profile().map(|p| PathBuf::from(p).join("AppData").join("Roaming")))
}

pub fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_STATE_HOME") {
        return PathBuf::from(dir).join(app_dir_name());
    }
    platform_state_dir()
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
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(format!(".local/state/{}", app_dir_name()))
    } else {
        std::env::temp_dir().join(format!("{}-state", app_dir_name()))
    }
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
    while let Err(error) = normalized.parse::<toml::Table>() {
        // The mistake is told at the mark or right behind it.
        const MARK: char = '\u{feff}';
        let Some((before, after)) =
            error.span().and_then(|span| normalized.split_at_checked(span.start))
        else {
            break;
        };
        let at = if after.starts_with(MARK) {
            before.len()
        } else if before.ends_with(MARK) {
            before.len() - MARK.len_utf8()
        } else {
            break;
        };
        normalized.remove(at);
    }
    normalized
}

#[cfg(test)]
thread_local! {
    /// Config-file reads on this thread, so tests can prove one reload reads once.
    pub(crate) static CONFIG_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn read_optional_config(path: &Path) -> std::io::Result<Option<String>> {
    #[cfg(test)]
    CONFIG_READS.with(|reads| reads.set(reads.get() + 1));
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(Some(normalize_utf8_bom(&content))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// The settings as they are written. `None` without a file.
pub(crate) fn text() -> std::io::Result<Option<String>> {
    read_optional_config(&config_path())
}

/// The setting `log`, for a process that needs nothing else yet.
pub(crate) fn log_setting() -> Option<String> {
    let content = read_optional_config(&config_path()).ok()??;
    let table = content.parse::<toml::Table>().ok()?;
    Some(table.get("log")?.as_str().unwrap_or_default().to_owned())
}

impl Config {
    pub fn load() -> LoadedConfig {
        load_with_content().0
    }
}

/// What the settings of the machine decide on which a window works. The looks are those of the
/// computer of the window.
const OF_THE_MACHINE: [&str; 5] = ["keys", "terminal", "session", "worktrees", "advanced"];

/// The settings of this computer for a window on another machine, whose own settings are `there`.
/// Without any (`Ok("")`) it has the defaults, such as its login shell. A window keeps what it has
/// of a section that has a mistake, or of all when nobody could read them, and starts no agent that
/// they may forbid. The rest of that file is about windows on that machine, so nothing is said of it.
pub(crate) fn for_machine(
    here: LoadedConfig,
    machine: &str,
    there: Result<&str, String>,
) -> LoadedConfig {
    let there = match there {
        Ok(there) => there
            .parse::<toml::Table>()
            .map_err(|error| format!("config parse error: {error}")),
        Err(why) => Err(format!("the settings there can't be read: {why}")),
    };
    let mut there = match there {
        Ok(mut table) => {
            table.retain(|section, _| OF_THE_MACHINE.contains(&section));
            let mut read = load_live_config_from_table(&table);
            for told in &mut read.diagnostics {
                // A window that opens has nothing to keep.
                let end = told.rfind("; keeping current ").unwrap_or(told.len());
                told.truncate(end);
            }
            read.diagnostics.extend(read.config.collect_diagnostics());
            read
        }
        Err(why) => LoadedConfig {
            config: Config::default(),
            diagnostics: vec![why],
            invalid_sections: OF_THE_MACHINE.map(str::to_owned).to_vec(),
        },
    };
    if there.invalid_sections.iter().any(|section| section == "session") {
        there.config.session.resume_agents_on_restore = false;
    }
    let ours = |section: &String| !OF_THE_MACHINE.contains(&section.as_str());
    let told = there.diagnostics.into_iter();
    LoadedConfig {
        config: Config {
            keys: there.config.keys,
            terminal: super::model::TerminalConfig {
                // The terminal around the window is here.
                kitty_graphics: here.config.terminal.kitty_graphics,
                ..there.config.terminal
            },
            session: there.config.session,
            worktrees: there.config.worktrees,
            advanced: there.config.advanced,
            ..here.config
        },
        diagnostics: here
            .diagnostics
            .into_iter()
            .chain(told.map(|diagnostic| format!("{machine}: {diagnostic}")))
            .collect(),
        invalid_sections: here
            .invalid_sections
            .into_iter()
            .filter(ours)
            .chain(there.invalid_sections.into_iter().filter(|section| !ours(section)))
            .collect(),
    }
}

/// The startup load plus the exact text it parsed (`None` when no file was
/// read), so callers never read the file a second time.
fn load_with_content() -> (LoadedConfig, Option<String>) {
    let path = config_path();
    let content = match read_optional_config(&path) {
        Ok(Some(content)) => content,
        Ok(None) => {
            return (
                LoadedConfig {
                    config: Config::default(),
                    diagnostics: Vec::new(),
                    invalid_sections: Vec::new(),
                },
                None,
            );
        }
        Err(err) => {
            log_mistake(&format!("cannot be read ({})", crate::logging::known(&err)));
            return (
                LoadedConfig {
                    config: Config::default(),
                    diagnostics: vec![format!("config read error: {err}; using defaults")],
                    invalid_sections: Vec::new(),
                },
                None,
            );
        }
    };

    let loaded = load_from_str(&content);
    let loaded = if crate::brand::IS_APOLLO {
        apollo_startup(loaded, &content)
    } else {
        loaded
    };
    log_mistakes(&content, &loaded.diagnostics);
    (loaded, Some(content))
}

const MISTAKES: &str = "settings";

/// Says once what is wrong with the settings, without a word of them. Only a process that stays
/// does it: commands come one after the other, and read the same file.
fn log_mistake(what: &str) {
    if crate::logging::is_command() {
        tracing::debug!("config.toml {what}");
    } else {
        crate::logging::failing!(MISTAKES, "config.toml {what}");
    }
}

fn log_mistakes(content: &str, diagnostics: &[String]) {
    if diagnostics.is_empty() {
        if crate::logging::over(MISTAKES) {
            tracing::info!("config.toml has no mistakes any more");
        }
        return;
    }
    let broken_at = content
        .parse::<toml::Table>()
        .err()
        .and_then(|error| Some(1 + content.get(..error.span()?.start)?.matches('\n').count()));
    match (broken_at, diagnostics.len()) {
        (Some(line), _) => log_mistake(&format!("isn't valid at line {line}")),
        (None, 1) => log_mistake("has a mistake: see `apollo config check`"),
        (None, count) => log_mistake(&format!("has {count} mistakes: see `apollo config check`")),
    }
}

/// Stock apollo's one-pass startup parse (upstream `Config::load`, unchanged).
fn load_from_str(content: &str) -> LoadedConfig {
    match toml_with_ignored::<Config>(content) {
        Ok((config, ignored_keys)) => {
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
            if let Ok(table) = content.parse::<toml::Table>() {
                suggest_toast_tables(&mut diagnostics, &table);
                name_what_replaced_a_setting(&mut diagnostics);
            }
            diagnostics.extend(config.collect_diagnostics());
            LoadedConfig {
                config,
                diagnostics,
                invalid_sections: Vec::new(),
            }
        }
        Err(err) => {
            LoadedConfig {
                config: Config::default(),
                diagnostics: vec![format!("config parse error: {err}; using defaults")],
                invalid_sections: Vec::new(),
            }
        }
    }
}

pub(super) fn resolve_config_relative_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }

    config_path()
        .parent()
        .unwrap_or_else(|| Path::new("."))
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
    if let Some(there) = crate::core::machines::elsewhere()
        .and_then(|machine| summary_of_a_machine(diagnostics, &machine.name))
    {
        return Some(there);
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
        .all(|diagnostic| diagnostic.starts_with("unknown config key "))
    {
        " has unknown keys"
    } else {
        ""
    };

    Some(format!("{target}{impact}; apollo config check"))
}

/// The first mistake in the settings of another machine, when those here have none: a check of the
/// file here would not find it.
fn summary_of_a_machine(diagnostics: &[String], machine: &str) -> Option<String> {
    let there = format!("{machine}: ");
    if !diagnostics.iter().all(|one| one.starts_with(&there)) {
        return None;
    }
    let first = diagnostics.first()?.lines().next()?;
    Some(match diagnostics.len() - 1 {
        0 => first.to_owned(),
        more => format!("{first} (and {more} more)"),
    })
}

pub fn load_live_config() -> Result<LoadedConfig, Vec<String>> {
    load_live_config_with_content().0
}

/// The live-reload load plus the exact text it parsed (`None` when no file
/// was read), so callers never read the file a second time.
fn load_live_config_with_content() -> (Result<LoadedConfig, Vec<String>>, Option<String>) {
    let path = config_path();
    let content = match read_optional_config(&path) {
        Ok(Some(content)) => content,
        Ok(None) => {
            return (
                Ok(LoadedConfig {
                    config: Config::default(),
                    diagnostics: Vec::new(),
                    invalid_sections: Vec::new(),
                }),
                None,
            );
        }
        Err(err) => {
            log_mistake(&format!("cannot be read ({})", crate::logging::known(&err)));
            return (
                Err(vec![format!(
                    "config read error: {err}; keeping current config"
                )]),
                None,
            );
        }
    };
    let loaded = load_live_config_from_str(&content);
    let loaded = if crate::brand::IS_APOLLO {
        apollo_live(loaded, &content)
    } else {
        loaded
    };
    log_mistakes(
        &content,
        match &loaded {
            Ok(loaded) => &loaded.diagnostics,
            Err(diagnostics) => diagnostics,
        },
    );
    (loaded, Some(content))
}

fn load_live_config_from_str(content: &str) -> Result<LoadedConfig, Vec<String>> {
    let table = content
        .parse::<toml::Table>()
        .map_err(|err| vec![format!("config parse error: {err}; keeping current config")])?;
    Ok(load_live_config_from_table(&table))
}

fn load_live_config_from_table(table: &toml::Table) -> LoadedConfig {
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

    if let Some(value) = table.get("log") {
        config.log = value.as_str().unwrap_or_default().to_owned();
        diagnostics.extend(config.log_diagnostic());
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

    suggest_toast_tables(&mut diagnostics, table);
    name_what_replaced_a_setting(&mut diagnostics);
    diagnostics.extend(config.theme.diagnostics());

    LoadedConfig {
        config,
        diagnostics,
        invalid_sections,
    }
}

fn unknown_top_level_sections_from_str(content: &str) -> (Vec<String>, Vec<String>) {
    let Ok(table) = content.parse::<toml::Table>() else {
        return (Vec::new(), Vec::new());
    };

    let mut keys = Vec::new();
    let mut diagnostics = Vec::new();
    for (key, value) in &table {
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

/// What replaced a setting that v0.5.8 had.
fn name_what_replaced_a_setting(diagnostics: &mut [String]) {
    let gone = "unknown config key server.allow_unelevated_clients; ";
    for diagnostic in diagnostics.iter_mut().filter(|text| text.starts_with(gone)) {
        *diagnostic = format!(
            "{gone}start core with `apollo server --allow-unelevated-clients` instead; ignoring key"
        );
    }
}

/// Names the tables of `[ui.toast]` where a config has another one in it.
fn suggest_toast_tables(diagnostics: &mut [String], config: &toml::Table) {
    let toast = config.get("ui").and_then(|ui| ui.get("toast"));
    for (key, value) in toast.and_then(toml::Value::as_table).into_iter().flatten() {
        let path = ["ui", "toast", key].map(|key| ConfigKeyPathSegment::Key(key.to_string()));
        let unknown = format!("unknown config key {}; ", format_config_key_path(&path));
        for diagnostic in diagnostics.iter_mut() {
            if value.is_table() && diagnostic.starts_with(&unknown) {
                *diagnostic = format!(
                    "{unknown}did you mean [ui.toast.apollo] or [ui.toast.clipboard]? ignoring key"
                );
            }
        }
    }
}

fn toml_with_ignored<'de, T: serde::Deserialize<'de>>(
    content: &'de str,
) -> Result<(T, Vec<Vec<ConfigKeyPathSegment>>), toml::de::Error> {
    deserialize_with_ignored(toml::Deserializer::parse(content)?)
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

/// A table header line without its comment; any other line as is.
fn without_header_comment(line: &str) -> &str {
    let line = line.trim();
    match line.split_once('#') {
        Some((header, _)) if line.starts_with('[') => header.trim_end(),
        _ => line,
    }
}

pub fn remove_section_key(content: &str, section: &str, key: &str) -> String {
    let header = format!("[{section}]");
    let lines: Vec<&str> = content.lines().collect();
    let mut result = Vec::new();
    let mut i = 0;
    let mut in_section = false;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = without_header_comment(line);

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
        let trimmed = without_header_comment(line);

        if trimmed == header {
            found_section = true;
            result.push(line.to_string());
            i += 1;

            while i < lines.len() {
                let current = lines[i];
                let current_trimmed = without_header_comment(current);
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

// ---------------------------------------------------------------------------
// apollo: the apollo bin's own read of `[apollo]`, layered on stock's result.
// The apollo bin never runs this; its parse paths above are stock's.
// ---------------------------------------------------------------------------

const STOCK_APOLLO_SECTION_DIAGNOSTIC: &str = "unknown config section [apollo]; ignoring section";
const STOCK_APOLLO_KEY_DIAGNOSTIC: &str = "unknown config key apollo; ignoring key";
const APOLLO_SYNTAX_ERROR_DIAGNOSTIC: &str =
    "the TOML syntax error also stops stock apollo from reading this file";

/// Just `[apollo]`, deserialized from the whole file so its errors keep
/// stock's `TOML parse error at line N, column M` position.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct ApolloRoot {
    apollo: super::ApolloConfig,
}

/// apollo's startup read: stock's result, then `[apollo]` on its own. A
/// stock parse failure stands as is (whole file to defaults, like stock),
/// plus a note when it is a TOML syntax error, which stock hits too.
fn apollo_startup(mut loaded: LoadedConfig, content: &str) -> LoadedConfig {
    if matches!(loaded.diagnostics.as_slice(), [only] if only.starts_with("config parse error:")) {
        if is_toml_syntax_error(content) {
            loaded
                .diagnostics
                .push(APOLLO_SYNTAX_ERROR_DIAGNOSTIC.to_string());
        }
        return loaded;
    }
    apply_apollo_section(&mut loaded, content, "using default apollo settings");
    loaded
}

/// apollo's live-reload read: stock's result, then `[apollo]` on its own.
fn apollo_live(
    loaded: Result<LoadedConfig, Vec<String>>,
    content: &str,
) -> Result<LoadedConfig, Vec<String>> {
    match loaded {
        Ok(mut loaded) => {
            apply_apollo_section(&mut loaded, content, "keeping current apollo settings");
            Ok(loaded)
        }
        Err(mut diagnostics) => {
            if is_toml_syntax_error(content) {
                diagnostics.push(APOLLO_SYNTAX_ERROR_DIAGNOSTIC.to_string());
            }
            Err(diagnostics)
        }
    }
}

/// Swap stock's "unknown `[apollo]`" line for apollo's own read of it. A bad
/// `[apollo]` value falls back alone; every stock setting is kept.
/// Test helper: what a window says about `content`.
#[cfg(test)]
pub(crate) fn mistakes_for_test(content: &str) -> Vec<String> {
    apollo_startup(load_from_str(content), content).diagnostics
}

/// Test helper: `content` parsed as the apollo bin parses it (stock
/// sections, then `[apollo]` on its own), whatever bin the test runs in.
#[cfg(test)]
pub(crate) fn config_with_apollo_for_test(content: &str) -> Config {
    let mut config: Config = toml::from_str(content).expect("stock sections parse");
    let mut root: ApolloRoot = toml::from_str(content).expect("[apollo] parses");
    if check_apollo_shapes(content).expect("[apollo] has valid shapes") {
        root.apollo.ui.tab_bar_right = None;
    }
    config.apollo = root.apollo;
    config
}

fn apply_apollo_section(loaded: &mut LoadedConfig, content: &str, fallback: &str) {
    loaded.diagnostics.retain(|diagnostic| {
        diagnostic != STOCK_APOLLO_SECTION_DIAGNOSTIC && diagnostic != STOCK_APOLLO_KEY_DIAGNOSTIC
    });
    let inherit_stock_right = match check_apollo_shapes(content) {
        Ok(inherit) => {
            inherit
                && !loaded
                    .invalid_sections
                    .iter()
                    .any(|section| section == "ui")
        }
        Err(err) => {
            loaded
                .diagnostics
                .push(format!("invalid apollo config: {err}; {fallback}"));
            loaded.invalid_sections.push("apollo".to_string());
            return;
        }
    };
    match toml_with_ignored::<ApolloRoot>(content) {
        Ok((mut root, ignored_keys)) => {
            if inherit_stock_right {
                root.apollo.ui.tab_bar_right = None;
            }
            loaded.diagnostics.extend(unknown_config_key_diagnostics(
                ignored_keys
                    .into_iter()
                    .filter(|path| {
                        matches!(path.first(), Some(ConfigKeyPathSegment::Key(key)) if key == "apollo")
                    })
                    .collect(),
                None,
            ));
            loaded.diagnostics.extend(root.apollo.ui.diagnostics());
            loaded.config.apollo = root.apollo;
        }
        Err(err) => {
            loaded
                .diagnostics
                .push(format!("invalid apollo config: {err}; {fallback}"));
            loaded.invalid_sections.push("apollo".to_string());
        }
    }
}

/// The banner summary a stock apollo server shows for `content` when its only
/// complaint is the `[apollo]` section and apollo's own read is clean;
/// `None` otherwise.
pub fn stock_sees_only_apollo(content: &str) -> Option<String> {
    let stock = load_from_str(content);
    if stock.diagnostics != [STOCK_APOLLO_SECTION_DIAGNOSTIC] {
        return None;
    }
    let summary = config_diagnostic_summary(&stock.diagnostics);
    apollo_startup(stock, content)
        .diagnostics
        .is_empty()
        .then_some(summary)
        .flatten()
}

/// [`Config::load`] plus, in the apollo bin, the [`stock_sees_only_apollo`]
/// summary of the same text it parsed.
pub fn load_with_apollo_banner() -> (LoadedConfig, Option<String>) {
    let (loaded, content) = load_with_content();
    (loaded, apollo_banner(content.as_deref()))
}

/// [`load_live_config`] plus, in the apollo bin, the
/// [`stock_sees_only_apollo`] summary of the same text it parsed.
pub fn load_live_config_with_apollo_banner() -> (Result<LoadedConfig, Vec<String>>, Option<String>)
{
    let (loaded, content) = load_live_config_with_content();
    (loaded, apollo_banner(content.as_deref()))
}

fn apollo_banner(content: Option<&str>) -> Option<String> {
    content
        .filter(|_| crate::brand::IS_APOLLO)
        .and_then(stock_sees_only_apollo)
}

/// True only for a real TOML syntax error. `toml_edit` parses the document
/// without serde, so valid TOML that serde rejects (a type error, or toml's
/// reserved `$__toml_private_datetime` key) is not a syntax error.
fn is_toml_syntax_error(content: &str) -> bool {
    content.parse::<toml_edit::DocumentMut>().is_err()
}

/// Reject a wrong-shaped `[apollo]` value before serde sees it: serde would
/// otherwise fill a struct from a sequence by position. Also report whether an
/// explicit stock right bar should replace the default client pills.
fn check_apollo_shapes(content: &str) -> Result<bool, String> {
    let Ok(document) = content.parse::<toml_edit::DocumentMut>() else {
        return Ok(false);
    };
    let stock_right_is_explicit = document
        .get("ui")
        .and_then(toml_edit::Item::as_table_like)
        .is_some_and(|ui| ui.get("tab_bar_right").is_some());
    let Some(apollo) = document.get("apollo") else {
        return Ok(stock_right_is_explicit);
    };
    let apollo = expect_table(apollo, "apollo")?;
    let Some(ui) = apollo.get("ui") else {
        return Ok(stock_right_is_explicit);
    };
    let ui = expect_table(ui, "apollo.ui")?;
    for key in ["tab_icons", "sidebar_icons"] {
        if let Some(icons) = ui.get(key) {
            expect_table(icons, &format!("apollo.ui.{key}"))?;
        }
    }
    if let Some(styles) = ui.get("tab_style") {
        let styles = expect_table(styles, "apollo.ui.tab_style")?;
        for name in ["active", "inactive", "activity", "bell"] {
            if let Some(style) = styles.get(name) {
                expect_table(style, &format!("apollo.ui.tab_style.{name}"))?;
            }
        }
    }
    for side in ["tab_bar_left", "tab_bar_right"] {
        if let Some(pills) = ui.get(side) {
            expect_array_of_tables(pills, &format!("apollo.ui.{side}"))?;
        }
    }
    Ok(stock_right_is_explicit && ui.get("tab_bar_right").is_none())
}

fn expect_table<'a>(
    item: &'a toml_edit::Item,
    path: &str,
) -> Result<&'a dyn toml_edit::TableLike, String> {
    item.as_table_like()
        .ok_or_else(|| format!("{path} must be a table"))
}

fn expect_array_of_tables(item: &toml_edit::Item, path: &str) -> Result<(), String> {
    match item {
        toml_edit::Item::ArrayOfTables(_) => Ok(()),
        toml_edit::Item::Value(toml_edit::Value::Array(array)) => array
            .iter()
            .position(|value| !value.is_inline_table())
            .map_or(Ok(()), |index| {
                Err(format!("{path}[{index}] must be a table"))
            }),
        _ => Err(format!("{path} must be an array of tables")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_has_its_own_settings_and_none_that_nobody_read() {
        let here = || {
            super::load_from_str(
                "[terminal]\ndefault_shell = \"fish\"\n[keys]\nnew_tab = \"prefix+m\"\n[theme]\nname = \"nord\"\n",
            )
        };
        let looks = here().config.theme.name;
        let shell = |loaded: &super::LoadedConfig| loaded.config.terminal.default_shell.clone();
        let resumes = |loaded: &super::LoadedConfig| loaded.config.session.resume_agents_on_restore;

        let none = super::for_machine(here(), "box", Ok(""));
        assert_eq!((shell(&none), resumes(&none)), (String::new(), true));
        assert_eq!(none.config.theme.name, looks);
        assert!(none.invalid_sections.is_empty() && none.diagnostics.is_empty());

        let own =
            "[terminal]\ndefault_shell = \"nu\"\n[session]\nresume_agents_on_restore = false\n";
        let own = super::for_machine(here(), "box", Ok(own));
        assert_eq!((shell(&own), resumes(&own)), ("nu".to_owned(), false));

        let unread = super::for_machine(here(), "box", Err("denied".into()));
        assert_eq!((shell(&unread), resumes(&unread)), (String::new(), false));
        assert_eq!(unread.config.theme.name, looks);
        assert_eq!(
            unread.diagnostics,
            ["box: the settings there can't be read: denied"]
        );
        let shown = |all: &[String]| super::summary_of_a_machine(all, "box");
        assert_eq!(
            shown(&unread.diagnostics),
            unread.diagnostics.first().cloned()
        );
        let two = ["box: one\nmore of it".to_owned(), "box: two".to_owned()];
        assert_eq!(shown(&two).as_deref(), Some("box: one (and 1 more)"));
        assert_eq!(shown(&["one here".to_owned(), "box: two".to_owned()]), None);
        // One mistake in the file costs nothing else, and what is not about the machine is not told.
        let read = |there: &str| super::for_machine(here(), "box", Ok(there));
        let shut = "[session]\nresume_agents_on_restore = false\n";
        for more in [
            "[apollo.ui]\ntab_zoom_text = \"Z\"\n",
            "[ui]\nsidebar_width = \"wide\"\n",
            "[ui.sound]\npath = \"not/here.mp3\"\n",
        ] {
            let loaded = read(&format!("{shut}{more}"));
            assert_eq!((resumes(&loaded), loaded.diagnostics), (false, Vec::new()), "{more}");
        }
        let one = read(&format!("{shut}[terminal]\ndefault_shell = 7\n"));
        assert_eq!((resumes(&one), &one.invalid_sections[..]), (false, &["terminal".to_owned()][..]));
        assert!(one.diagnostics[0].starts_with("box: invalid terminal config: "));
        assert!(!one.diagnostics[0].contains("keeping"), "{:?}", one.diagnostics);
        let no_word = read("[session]\nresume_agents_on_restore = \"no\"\n");
        assert!(!resumes(&no_word), "a window that opens starts no agent");
        let broken = read(&format!("{shut}[terminal\n"));
        assert!(!resumes(&broken));
        assert_eq!(broken.invalid_sections, super::OF_THE_MACHINE);
        assert!(broken.diagnostics[0].starts_with("box: config parse error: "));

        // A window that reads them again keeps what it has.
        assert!(unread.invalid_sections.contains(&"terminal".to_owned()));
    }

    #[test]
    fn the_windows_config_directory_is_the_roaming_one() {
        assert_eq!(
            super::windows_roaming_root(Some("roaming".into()), || panic!("APPDATA wins")),
            Some(PathBuf::from("roaming"))
        );
        assert_eq!(
            super::windows_roaming_root(None, || Some("profile".into())),
            Some(PathBuf::from("profile").join("AppData").join("Roaming"))
        );
        assert_eq!(super::windows_roaming_root(None, || None), None);
    }

    #[test]
    fn the_old_setting_for_programs_without_elevation_names_the_command() {
        let content = "[server]\nallow_unelevated_clients = true\n";
        let live = super::load_live_config_from_str(content).unwrap();
        for diagnostics in [super::load_from_str(content).diagnostics, live.diagnostics] {
            let [told] = &diagnostics[..] else {
                panic!("{diagnostics:?}");
            };
            assert!(
                told.starts_with("unknown config key server.allow_unelevated_clients; "),
                "{told}"
            );
            assert!(
                told.contains("`apollo server --allow-unelevated-clients`"),
                "{told}"
            );
        }
    }

    #[test]
    fn unknown_toast_and_theme_names_are_answered_with_the_right_ones() {
        let toast = "[ui.toast]\ndelivery = \"other\"\n";
        let live = super::load_live_config_from_str(toast).unwrap();
        for diagnostics in [super::load_from_str(toast).diagnostics, live.diagnostics] {
            assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
            assert!(
                diagnostics[0].contains(
                    "unknown variant `other`, expected one of `off`, `apollo`, `terminal`, `system`"
                ),
                "{diagnostics:?}"
            );
        }

        let content =
            "[theme]\nname = \"other\"\n[ui.toast]\ndelivry = 1\n[ui.toast.other]\nposition = \"top-left\"\n";
        let live = super::load_live_config_from_str(content).unwrap();
        for diagnostics in [super::load_from_str(content).diagnostics, live.diagnostics] {
            assert!(
                diagnostics.contains(
                    &"unknown config key ui.toast.other; did you mean [ui.toast.apollo] or [ui.toast.clipboard]? ignoring key".to_string()
                ),
                "{diagnostics:?}"
            );
            assert!(
                diagnostics
                    .contains(&"unknown config key ui.toast.delivry; ignoring key".to_string()),
                "{diagnostics:?}"
            );
            assert!(
                diagnostics.iter().any(|line| line.starts_with(
                    "unknown theme name theme.name = \"other\"; using \"catppuccin\"; valid themes: "
                )),
                "{diagnostics:?}"
            );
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
    fn section_edits_find_a_header_with_a_comment() {
        for header in ["[ui.toast] # popups", "[ui.toast]# popups", "  [ui.toast]"] {
            let content = format!("{header}\nenabled = true\n\n[ui.sound] # beeps\nenabled = true\n");
            let updated = upsert_section_bool(&content, "ui.toast", "enabled", false);
            assert_eq!(updated, content.replacen("true", "false", 1), "{header}");
            let removed = remove_section_key(&content, "ui.toast", "enabled");
            assert_eq!(removed, content.replacen("enabled = true\n", "", 1), "{header}");
        }
    }

    #[test]
    fn remove_section_key_removes_matching_key_from_section() {
        let content =
            "[ui.toast]\nenabled = true\ndelivery = \"apollo\"\n[ui.sound]\nenabled = true\n";
        let updated = remove_section_key(content, "ui.toast", "enabled");
        assert!(!updated.contains("[ui.toast]\nenabled = true"));
        assert!(updated.contains("delivery = \"apollo\""));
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
            std::env::temp_dir().join(format!("apollo-config-unreadable-{}", std::process::id()));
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
delivery = "apollo"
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
            super::super::ToastDelivery::Apollo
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
            super::super::ToastDelivery::Apollo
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
            "apollo-config-legacy-agent-panel-scope-{}.toml",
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
            "apollo-config-unknown-section-{}.toml",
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
        assert!(normalized.parse::<toml::Table>().is_ok());
    }

    #[test]
    fn normalize_utf8_bom_preserves_boms_in_multiline_basic_strings() {
        let content = "[theme]\nname = \"\"\"\nfirst\n\u{feff}second\n\"\"\"\n";
        assert!(content.parse::<toml::Table>().is_ok());
        assert_eq!(normalize_utf8_bom(content), content);
    }

    #[test]
    fn normalize_utf8_bom_preserves_boms_in_multiline_literal_strings() {
        let content = "[theme]\nname = '''\nfirst\n\u{feff}second\n'''\n";
        assert!(content.parse::<toml::Table>().is_ok());
        assert_eq!(normalize_utf8_bom(content), content);
    }

    #[test]
    fn normalize_utf8_bom_preserves_string_boms_despite_other_errors() {
        let content = "[theme]\nname = \"\"\"\nfirst\n\u{feff}second\n\"\"\"\nbroken = \n";
        assert!(content.parse::<toml::Table>().is_err());
        assert_eq!(normalize_utf8_bom(content), content);
    }

    #[test]
    fn config_load_recovers_from_a_mid_file_bom() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "apollo-config-mid-file-bom-{}.toml",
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

    #[test]
    fn apollo_table_is_known_and_parsed() {
        let loaded = live_apollo(
            "[ui]\nconfirm_close=false\n[apollo.ui]\nlink_detect=\"urls\"\n[apollo.ui.tab_style.active]\nbold=true\n",
        )
        .unwrap();

        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(
            loaded.config.apollo.ui.link_detect,
            super::super::apollo::LinkDetectConfig::Urls
        );
        assert_eq!(loaded.config.apollo.ui.tab_style.active.bold, Some(true));
        assert!(!loaded.config.ui.confirm_close);
    }

    const APOLLO_LINK_DETECT: &str = "[apollo.ui]\nlink_detect = \"urls\"\n";

    #[test]
    fn apollo_table_is_known_at_startup() {
        let loaded = startup_load(APOLLO_LINK_DETECT);

        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert_eq!(
            loaded.config.apollo.ui.link_detect,
            super::super::apollo::LinkDetectConfig::Urls
        );
    }

    /// Only the apollo bin knows `[apollo]`; the apollo bin built next to it
    /// reads the shared config exactly like stock apollo.
    #[test]
    fn startup_knows_apollo_only_in_the_apollo_bin() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "apollo-config-apollo-bin-startup-{}-{}.toml",
            env!("CARGO_BIN_NAME"),
            std::process::id()
        ));
        std::fs::write(&path, APOLLO_LINK_DETECT).unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);
        let loaded = Config::load();
        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);

        assert_known_only_in_apollo(&loaded);
    }

    #[test]
    fn live_reload_knows_apollo_only_in_the_apollo_bin() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "apollo-config-apollo-bin-live-{}-{}.toml",
            env!("CARGO_BIN_NAME"),
            std::process::id()
        ));
        std::fs::write(&path, APOLLO_LINK_DETECT).unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);
        let loaded = load_live_config();
        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);

        assert_known_only_in_apollo(&loaded.unwrap());
    }

    fn assert_known_only_in_apollo(loaded: &super::super::model::LoadedConfig) {
        use super::super::apollo::LinkDetectConfig;
        if crate::brand::IS_APOLLO {
            assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
            assert_eq!(loaded.config.apollo.ui.link_detect, LinkDetectConfig::Urls);
        } else {
            assert_eq!(
                loaded.diagnostics,
                vec!["unknown config section [apollo]; ignoring section"]
            );
            assert_eq!(loaded.config.apollo.ui.link_detect, LinkDetectConfig::Off);
        }
    }

    /// The apollo bin never validates `[apollo]`: no value warnings and no
    /// section errors, just stock's one unknown-section line.
    #[test]
    fn stock_known_parse_reports_no_apollo_value_or_section_errors() {
        for content in [
            APOLLO_VALUE_WARNINGS,
            "[apollo.ui]\nlink_detect = \"everything\"\n",
            "[apollo.ui]\nlink_detectt = \"urls\"\n",
        ] {
            let startup = load_from_str(content);
            let live = load_live_config_from_str(content).unwrap();
            for loaded in [startup, live] {
                assert_eq!(
                    loaded.diagnostics,
                    vec!["unknown config section [apollo]; ignoring section"],
                    "{content}"
                );
                assert!(loaded.invalid_sections.is_empty(), "{content}");
            }
        }
    }

    const MALFORMED_APOLLO: &str = "[ui]\nconfirm_close = false\n\n[apollo.ui]\nlink_detect = \"urls\"\ntab_label = \" {icon} {name}\n";

    /// A TOML syntax error anywhere fails the whole file exactly like stock;
    /// the apollo bin adds one line saying stock is stopped too.
    #[test]
    fn malformed_apollo_toml_at_startup_matches_stock_plus_one_line() {
        let stock = load_from_str(MALFORMED_APOLLO);
        let loaded = startup_load(MALFORMED_APOLLO);

        assert!(loaded.config.ui.confirm_close);
        assert_eq!(loaded.invalid_sections, stock.invalid_sections);
        assert_eq!(stock.diagnostics.len(), 1, "{:?}", stock.diagnostics);
        assert!(stock.diagnostics[0].starts_with("config parse error: TOML parse error at line 6"));
        assert_eq!(
            loaded.diagnostics,
            vec![
                stock.diagnostics[0].clone(),
                "the TOML syntax error also stops stock apollo from reading this file".to_string(),
            ]
        );
    }

    #[test]
    fn malformed_apollo_toml_on_live_reload_keeps_current_config_like_stock() {
        let stock = load_live_config_from_str(MALFORMED_APOLLO).unwrap_err();
        let loaded = live_apollo(MALFORMED_APOLLO).unwrap_err();

        assert!(stock[0].ends_with("; keeping current config"), "{stock:?}");
        assert_eq!(
            loaded,
            vec![
                stock[0].clone(),
                "the TOML syntax error also stops stock apollo from reading this file".to_string(),
            ]
        );
    }

    /// The review case: an apollo multi-line string holding stock-looking
    /// text. No text stripping happens; the file is parsed as TOML, so the
    /// string stays apollo's and stock's `[ui]` is untouched.
    #[test]
    fn apollo_multiline_string_with_stock_looking_text_stays_a_string() {
        let content = "[ui]\nconfirm_close = false\n[apollo.ui]\ntab_label = \"\"\"\n[ui]\nconfirm_close = 1\n\"\"\"\n";
        let loaded = startup_load(content);

        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert!(!loaded.config.ui.confirm_close);
        assert_eq!(
            loaded.config.apollo.ui.tab_label.as_deref(),
            Some("[ui]\nconfirm_close = 1\n")
        );
    }

    /// A stock multi-line string that holds an `[apollo...]` header, then a
    /// syntax error: stock's whole-file error stands, nothing is salvaged.
    #[test]
    fn stock_multiline_string_with_an_apollo_header_then_a_syntax_error_is_stock() {
        let content = "[ui]\nnote = \"\"\"\n[apollo.ui]\n\"\"\"\nconfirm_close = \n";
        let stock = load_from_str(content);
        let loaded = startup_load(content);

        assert!(loaded.config.ui.confirm_close);
        assert_eq!(loaded.diagnostics[0], stock.diagnostics[0]);
        assert_eq!(loaded.diagnostics.len(), 2, "{:?}", loaded.diagnostics);
    }

    #[test]
    fn malformed_stock_toml_still_uses_defaults() {
        let loaded = startup_load("[ui]\nconfirm_close = false\ntab_label = \"open\n[apollo.ui]\nlink_detect = \"urls\"\n",
        );

        assert!(loaded.config.ui.confirm_close);
        assert!(
            loaded.diagnostics[0].starts_with("config parse error:")
                && loaded.diagnostics[0].ends_with("; using defaults"),
            "{:?}",
            loaded.diagnostics
        );
    }

    /// A stock type error is not a syntax error: the whole file still falls
    /// back like stock, with no extra line.
    #[test]
    fn stock_type_error_at_startup_matches_stock_exactly() {
        let content = "[ui]\nconfirm_close = 1\n[apollo.ui]\nlink_detect = \"urls\"\n";
        let stock = load_from_str(content);
        let loaded = startup_load(content);

        assert_eq!(loaded.diagnostics, stock.diagnostics);
        assert!(
            stock.diagnostics[0]
                .starts_with("config parse error: TOML parse error at line 2, column 17"),
            "{:?}",
            stock.diagnostics
        );
        assert_eq!(
            loaded.config.apollo.ui,
            super::super::apollo::ApolloUiConfig::default()
        );
    }

    const APOLLO_UI_ARRAY: &str =
        "[ui]\nconfirm_close = false\n[apollo]\nui = [\"always\", \"urls\"]\n";

    /// A sequence must not deserialize into a table by position.
    #[test]
    fn apollo_ui_array_is_a_broken_section_at_startup() {
        let loaded = startup_load(APOLLO_UI_ARRAY);

        assert!(!loaded.config.ui.confirm_close);
        assert_eq!(loaded.invalid_sections, vec!["apollo"]);
        assert_eq!(
            loaded.diagnostics,
            vec!["invalid apollo config: apollo.ui must be a table; using default apollo settings"]
        );
        assert_eq!(
            loaded.config.apollo.ui,
            super::super::apollo::ApolloUiConfig::default()
        );
    }

    #[test]
    fn apollo_ui_array_is_a_broken_section_on_live_reload() {
        let loaded = live_apollo(APOLLO_UI_ARRAY).unwrap();

        assert!(!loaded.config.ui.confirm_close);
        assert_eq!(loaded.invalid_sections, vec!["apollo"]);
        assert_eq!(
            loaded.diagnostics,
            vec![
                "invalid apollo config: apollo.ui must be a table; keeping current apollo settings"
            ]
        );
    }

    #[test]
    fn tab_icons_overlay_built_in_defaults_at_startup_and_live_reload() {
        let defaults = super::super::apollo::ApolloUiConfig::default().tab_icons;
        for loaded in [startup_load(""), live_apollo("").unwrap()] {
            assert_eq!(
                loaded.config.apollo.ui.tab_icons, defaults,
                "no table keeps every default"
            );
        }
        let content = "[apollo.ui.tab_icons]\ncodex = \"C\"\ndefault = \"\"\n";
        let mut expected = defaults.clone();
        expected.insert("codex".into(), "C".into());
        expected.insert("default".into(), String::new());
        for loaded in [startup_load(content), live_apollo(content).unwrap()] {
            assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
            assert_eq!(
                loaded.config.apollo.ui.tab_icons, expected,
                "supplied keys override, omitted keys keep built-ins, empty hides"
            );
        }
    }

    #[test]
    fn sidebar_icons_partial_table_loads_the_same_at_startup_and_live_reload() {
        let content = "[apollo.ui.sidebar_icons]\nfolder_closed = \"[+]\"\nterminal = \"\"\n";
        for loaded in [startup_load(content), live_apollo(content).unwrap()] {
            assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
            let icons = &loaded.config.apollo.ui.sidebar_icons;
            assert_eq!(icons.folder_closed.as_deref(), Some("[+]"));
            assert_eq!(
                icons.terminal.as_deref(),
                Some(""),
                "an explicit empty icon stays empty"
            );
            assert_eq!(icons.folder_open, None, "an omitted key stays unset");
        }
    }

    #[test]
    fn apollo_tables_reject_every_wrong_shape_with_its_key_path() {
        for (content, path) in [
            ("apollo = [\"x\"]\n", "apollo must be a table"),
            (
                "[apollo.ui]\ntab_icons = [\"a\"]\n",
                "apollo.ui.tab_icons must be a table",
            ),
            (
                "[apollo.ui]\nsidebar_icons = [\"a\"]\n",
                "apollo.ui.sidebar_icons must be a table",
            ),
            (
                "[apollo.ui]\ntab_style = [\"a\"]\n",
                "apollo.ui.tab_style must be a table",
            ),
            (
                "[apollo.ui.tab_style]\nactive = [\"#fff\", \"#000\", true]\n",
                "apollo.ui.tab_style.active must be a table",
            ),
            (
                "[apollo.ui.tab_style]\nbell = [\"#fff\"]\n",
                "apollo.ui.tab_style.bell must be a table",
            ),
            (
                "[apollo.ui]\ntab_bar_left = { type = \"session\" }\n",
                "apollo.ui.tab_bar_left must be an array of tables",
            ),
            (
                "[apollo.ui]\ntab_bar_right = [[\"text\", \"x\"]]\n",
                "apollo.ui.tab_bar_right[0] must be a table",
            ),
        ] {
            let loaded = startup_load(content);
            assert_eq!(
                loaded.diagnostics,
                vec![format!(
                    "invalid apollo config: {path}; using default apollo settings"
                )],
                "{content}"
            );
            assert_eq!(loaded.invalid_sections, vec!["apollo"], "{content}");
        }
    }

    /// toml's serde layer rejects this reserved key name inside a stock type
    /// error file, but the TOML itself is valid: stock's type error stands
    /// and there is no syntax note.
    const STOCK_TYPE_ERROR_WITH_MAGIC_KEY: &str =
        "[ui]\nconfirm_close = 1\n[x]\n\"$__toml_private_datetime\" = 1\n";

    #[test]
    fn stock_type_error_beside_a_magic_datetime_key_has_no_syntax_note() {
        let stock = load_from_str(STOCK_TYPE_ERROR_WITH_MAGIC_KEY);
        let loaded = startup_load(STOCK_TYPE_ERROR_WITH_MAGIC_KEY);

        assert!(stock.diagnostics[0].starts_with("config parse error:"));
        assert_eq!(loaded.diagnostics, stock.diagnostics);
    }

    #[test]
    fn magic_datetime_key_alone_matches_stock() {
        let content = "\"$__toml_private_datetime\" = 1\n";
        assert_eq!(
            startup_load(content).diagnostics,
            load_from_str(content).diagnostics
        );
    }

    #[test]
    fn live_reload_failure_on_valid_toml_has_no_syntax_note() {
        let content = "[ui]\nconfirm_close = false\n\"$__toml_private_datetime\" = 1\n";
        let stock = load_live_config_from_str(content);
        let loaded = live_apollo(content);

        match (stock, loaded) {
            (Err(stock), Err(loaded)) => assert_eq!(loaded, stock),
            (Ok(stock), Ok(loaded)) => assert_eq!(loaded.diagnostics, stock.diagnostics),
            (stock, loaded) => panic!("stock {stock:?} vs apollo {loaded:?}"),
        }
    }

    #[test]
    fn syntax_note_comes_only_from_a_toml_syntax_error() {
        assert!(is_toml_syntax_error("[ui]\nconfirm_close = \n"));
        assert!(is_toml_syntax_error("a = 1\na = 2\n"));
        assert!(!is_toml_syntax_error(STOCK_TYPE_ERROR_WITH_MAGIC_KEY));
        assert!(!is_toml_syntax_error("[ui]\nconfirm_close = 1\n"));
    }

    /// The banner's expected summary comes from the same buffer the load
    /// parsed, never from a second read of the file.
    #[test]
    fn load_with_apollo_banner_reads_the_file_once() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "apollo-config-apollo-banner-once-{}-{}.toml",
            env!("CARGO_BIN_NAME"),
            std::process::id()
        ));
        std::fs::write(
            &path,
            "[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detect = \"urls\"\n",
        )
        .unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);
        let (startup, startup_banner) = load_with_apollo_banner();
        let (live, live_banner) = load_live_config_with_apollo_banner();
        // The summary names the file, so build it while the temp path is set.
        let expected = crate::brand::IS_APOLLO
            .then(|| config_diagnostic_summary(&[STOCK_APOLLO_SECTION_DIAGNOSTIC.to_string()]))
            .flatten();
        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);

        assert_eq!(startup_banner, expected);
        assert_eq!(live_banner, expected);
        assert!(!startup.config.ui.confirm_close);
        assert!(!live.unwrap().config.ui.confirm_close);
    }

    #[test]
    fn invalid_apollo_value_keeps_a_positioned_error() {
        let loaded = startup_load(
            "[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detect = \"everything\"\n",
        );

        assert!(!loaded.config.ui.confirm_close);
        assert_eq!(loaded.invalid_sections, vec!["apollo"]);
        assert!(
            loaded.diagnostics[0]
                .starts_with("invalid apollo config: TOML parse error at line 4, column 15"),
            "{:?}",
            loaded.diagnostics
        );
    }

    #[test]
    fn non_ascii_apollo_colour_is_a_warning_at_startup() {
        let loaded = startup_load("[apollo.ui.tab_style.active]\nfg = \"#一二\"\n");
        assert_eq!(
            loaded.diagnostics,
            vec!["apollo.ui.tab_style.active.fg \"#一二\" is not a colour; using stock"]
        );
    }

    #[test]
    fn broken_apollo_section_is_reported_and_keeps_the_rest() {
        let loaded = live_apollo(
            r##"
[ui]
confirm_close = false

[apollo.ui]
link_detect = "everything"
tab_bar_left = [{ type = "session", colour = "#fff" }]
"##,
        )
        .unwrap();

        assert_eq!(loaded.invalid_sections, vec!["apollo"]);
        assert_eq!(loaded.diagnostics.len(), 1, "{:?}", loaded.diagnostics);
        assert!(
            loaded.diagnostics[0].starts_with("invalid apollo config:"),
            "{:?}",
            loaded.diagnostics
        );
        assert!(!loaded.config.ui.confirm_close);
        assert_eq!(
            loaded.config.apollo.ui,
            super::super::apollo::ApolloUiConfig::default()
        );
    }

    #[test]
    fn apollo_pill_unknown_field_is_ignored_with_key_path() {
        let loaded = live_apollo(
            "[apollo.ui]\ntab_bar_left = [{ type = \"session\", colour = \"#fff\" }]\n",
        )
        .unwrap();

        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config key apollo.ui.tab_bar_left.0.colour; ignoring key"]
        );
        assert_eq!(
            loaded.config.apollo.ui.tab_bar_left[0].kind,
            super::super::apollo::ApolloPillKind::Session
        );
    }

    const APOLLO_UNKNOWN_FIELDS_WITH_SIBLING: &str = r##"
[apollo.ui]
link_detect = "urls"
tab_bar_left = [{ type = "session", colour = "red" }]
[apollo.ui.tab_style.active]
bolt = true
"##;

    #[test]
    fn apollo_unknown_fields_keep_valid_siblings_on_live_reload() {
        let loaded = live_apollo(APOLLO_UNKNOWN_FIELDS_WITH_SIBLING).unwrap();

        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(
            loaded.diagnostics,
            vec![
                "unknown config key apollo.ui.tab_bar_left.0.colour; ignoring key",
                "unknown config key apollo.ui.tab_style.active.bolt; ignoring key",
            ]
        );
        assert_eq!(
            loaded.config.apollo.ui.link_detect,
            super::super::apollo::LinkDetectConfig::Urls
        );
    }

    #[test]
    fn apollo_unknown_fields_keep_valid_siblings_at_startup() {
        let loaded = startup_load(APOLLO_UNKNOWN_FIELDS_WITH_SIBLING);

        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(
            loaded.diagnostics,
            vec![
                "unknown config key apollo.ui.tab_bar_left.0.colour; ignoring key",
                "unknown config key apollo.ui.tab_style.active.bolt; ignoring key",
            ]
        );
        assert_eq!(
            loaded.config.apollo.ui.link_detect,
            super::super::apollo::LinkDetectConfig::Urls
        );
    }

    #[test]
    fn invalid_sidebar_side_warns_without_discarding_other_apollo_values() {
        for invalid in ["'top'", "true", "[1]"] {
            let source = format!(
                "[ui]\nsidebar_width=31\n[apollo.ui]\nsidebar_side={invalid}\ntab_separator=' :: '"
            );
            for loaded in [startup_load(&source), live_apollo(&source).unwrap()] {
                assert_eq!(
                    loaded.config.apollo.ui.tab_separator, " :: ",
                    "invalid side {invalid} lost sibling settings"
                );
                assert_eq!(loaded.config.ui.sidebar_width, 31);
                assert!(loaded.invalid_sections.is_empty());
                assert_eq!(loaded.diagnostics.len(), 1);
                assert!(
                    loaded.diagnostics[0].contains("apollo.ui.sidebar_side")
                        && loaded.diagnostics[0].contains("right"),
                    "incorrect side diagnostic: {:?}",
                    loaded.diagnostics
                );
            }
        }
    }

    /// apollo's startup read of `content`: stock's parse, then `[apollo]`.
    fn startup_load(content: &str) -> super::super::model::LoadedConfig {
        apollo_startup(load_from_str(content), content)
    }

    /// apollo's live-reload read of `content`: stock's parse, then `[apollo]`.
    fn live_apollo(content: &str) -> Result<super::super::model::LoadedConfig, Vec<String>> {
        apollo_live(load_live_config_from_str(content), content)
    }

    const BROKEN_APOLLO_WITH_STOCK: &str = r##"
[ui]
confirm_close = false

[keys]
prefix = "ctrl+a"

[apollo.ui]
link_detect = "everything"
"##;

    #[test]
    fn broken_apollo_section_at_startup_keeps_ui_and_keys() {
        let loaded = startup_load(BROKEN_APOLLO_WITH_STOCK);

        assert_eq!(loaded.invalid_sections, vec!["apollo"]);
        assert_eq!(loaded.diagnostics.len(), 1, "{:?}", loaded.diagnostics);
        assert!(
            loaded.diagnostics[0].starts_with("invalid apollo config:")
                && loaded.diagnostics[0].ends_with("; using default apollo settings"),
            "{:?}",
            loaded.diagnostics
        );
        assert!(!loaded.config.ui.confirm_close);
        assert_eq!(
            loaded.config.prefix_keys(),
            vec![(
                crossterm::event::KeyCode::Char('a'),
                crossterm::event::KeyModifiers::CONTROL
            )]
        );
        assert_eq!(
            loaded.config.apollo.ui,
            super::super::apollo::ApolloUiConfig::default()
        );
    }

    #[test]
    fn broken_stock_section_at_startup_still_uses_defaults() {
        let loaded =
            startup_load("[ui]\nconfirm_close = \"no\"\n[apollo.ui]\nlink_detect = \"urls\"\n");

        assert_eq!(loaded.diagnostics.len(), 1, "{:?}", loaded.diagnostics);
        assert!(
            loaded.diagnostics[0].starts_with("config parse error: TOML parse error at line 2")
                && loaded.diagnostics[0].ends_with("; using defaults"),
            "{:?}",
            loaded.diagnostics
        );
        assert!(loaded.config.ui.confirm_close);
    }

    const APOLLO_VALUE_WARNINGS: &str = r##"
[apollo.ui]
tab_bar_left = [{ type = "session", pad = 20 }]
[apollo.ui.tab_style.active]
fg = "nope"
"##;

    #[test]
    fn malformed_rename_agent_key_falls_back_without_reverting_other_apollo_settings() {
        let content = "[apollo.ui]\nrename_agent_key = 1\ncommand_palette_key='prefix+f12'";
        for loaded in [startup_load(content), live_apollo(content).unwrap()] {
            assert!(loaded.invalid_sections.is_empty());
            assert_eq!(loaded.config.apollo.ui.command_palette_key, "prefix+f12");
            assert_eq!(
                loaded.config.apollo.ui.effective_rename_combo(),
                super::super::apollo_prefix_combo("prefix+a")
            );
            assert!(loaded
                .diagnostics
                .iter()
                .any(|d| d.contains("rename_agent_key")));
        }
    }

    #[test]
    fn apollo_value_warnings_reach_startup_diagnostics() {
        let loaded = startup_load(APOLLO_VALUE_WARNINGS);
        assert_eq!(
            loaded.diagnostics,
            vec![
                "apollo.ui.tab_style.active.fg \"nope\" is not a colour; using stock",
                "apollo.ui.tab_bar_left[0].pad 20 is above 16; clamped to 16",
            ]
        );
    }

    #[test]
    fn apollo_value_warnings_reach_live_reload_diagnostics() {
        let loaded = live_apollo(APOLLO_VALUE_WARNINGS).unwrap();
        assert_eq!(
            loaded.diagnostics,
            vec![
                "apollo.ui.tab_style.active.fg \"nope\" is not a colour; using stock",
                "apollo.ui.tab_bar_left[0].pad 20 is above 16; clamped to 16",
            ]
        );
    }

    #[test]
    fn apollo_unknown_ui_key_is_named_with_its_path() {
        let loaded = live_apollo("[apollo.ui]\nlink_detectt = \"urls\"\n").unwrap();

        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config key apollo.ui.link_detectt; ignoring key"]
        );
    }

    #[test]
    fn apollo_pill_pad_parses_wide() {
        let loaded = live_apollo(
            "[apollo.ui]\ntab_bar_left = [{ type = \"text\", text = \"x\", pad = 65536 }]\n",
        )
        .unwrap();

        assert!(
            loaded.invalid_sections.is_empty(),
            "{:?}",
            loaded.diagnostics
        );
        assert_eq!(loaded.config.apollo.ui.tab_bar_left[0].pad, 65536);
    }

    const MANAGED_DEFAULTS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/dot_configs_apollo.toml"
    ));

    fn assert_managed_defaults(config: &Config, expected: &Config) {
        assert_eq!(config.onboarding, expected.onboarding);
        assert_eq!(config.prefix_keys(), expected.prefix_keys());
        assert_eq!(
            format!("{:?}", config.keybinds()),
            format!("{:?}", expected.keybinds())
        );
        assert_eq!(
            format!("{:?}", config.theme),
            format!("{:?}", expected.theme)
        );
        assert_eq!(format!("{:?}", config.ui), format!("{:?}", expected.ui));
        if crate::brand::IS_APOLLO {
            assert_eq!(config.apollo.ui, expected.apollo.ui);
        }
        assert!(config.collect_diagnostics().is_empty());
        assert!(config.apollo.ui.diagnostics().is_empty());
    }

    #[test]
    fn shipped_defaults_match_managed_config_at_startup_and_reload() {
        let expected = startup_load(MANAGED_DEFAULTS);
        assert!(
            expected.diagnostics.is_empty(),
            "{:?}",
            expected.diagnostics
        );
        assert!(expected.invalid_sections.is_empty());
        assert_managed_defaults(&Config::default(), &expected.config);
        for content in ["", "[ui]\n[keys]\n[theme]\n[apollo.ui]\n"] {
            for loaded in [startup_load(content), live_apollo(content).unwrap()] {
                assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
                assert!(loaded.invalid_sections.is_empty());
                assert_managed_defaults(&loaded.config, &expected.config);
            }
        }
    }

    #[test]
    fn sidebar_width_default_and_explicit_values_survive_startup_and_reload() {
        let default = if crate::brand::IS_APOLLO { 40 } else { 26 };
        for (content, width) in [("", default), ("[ui]\nsidebar_width=56\n", 56), ("[ui]\nsidebar_width=40\n", 40)] {
            for loaded in [startup_load(content), live_apollo(content).unwrap()] {
                assert_eq!(loaded.config.ui.sidebar_width, width);
            }
        }
    }

    #[test]
    fn shipped_defaults_keep_partial_overrides_at_startup_and_reload() {
        let content = r##"
onboarding = true
[ui]
sidebar_start_collapsed = false
pane_outer_borders = true
pane_gaps = true
prompt_new_tab_name = true
[keys]
prefix = "ctrl+a"
previous_tab = "prefix+p"
next_agent = []
[theme.custom]
accent = "#123456"
[apollo.ui]
command_palette_key = ""
rename_agent_key = "prefix+f12"
host_cwd = "off"
host_hyperlinks = "without_mouse_capture"
link_detect = "off"
tab_bar_left = []
tab_bar_right = []
tab_bar_new_tab_button = true
[apollo.ui.tab_style.active]
fg = "#abcdef"
bold = false
"##;
        for loaded in [startup_load(content), live_apollo(content).unwrap()] {
            assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
            assert!(loaded.invalid_sections.is_empty());
            let config = loaded.config;
            assert!(config.should_show_onboarding());
            assert!(!config.ui.sidebar_start_collapsed);
            assert!(config.ui.pane_outer_borders);
            assert!(config.ui.pane_gaps);
            assert!(config.ui.prompt_new_tab_name);
            assert_eq!(
                config.prefix_keys(),
                vec![super::super::parse_key_combo("ctrl+a").unwrap()]
            );
            assert_eq!(config.keybinds().previous_tab.labels(), ["prefix+p"]);
            assert!(config.keybinds().next_agent.bindings.is_empty());
            assert!(config.keys.key_field_is_user_configured("previous_tab"));
            assert!(!config.keys.key_field_is_user_configured("reload_config"));
            assert_eq!(
                config.theme.custom.as_ref().unwrap().accent.as_deref(),
                Some("#123456")
            );
            let ui = &config.apollo.ui;
            assert_eq!(ui.effective_palette_combo(), None);
            assert_eq!(
                ui.effective_rename_combo(),
                super::super::apollo_prefix_combo("prefix+f12")
            );
            assert_eq!(ui.host_cwd, super::super::HostCwdConfig::Off);
            assert_eq!(
                ui.host_hyperlinks,
                super::super::HostHyperlinksConfig::WithoutMouseCapture
            );
            assert_eq!(ui.link_detect, super::super::LinkDetectConfig::Off);
            assert!(ui.tab_bar_left.is_empty());
            assert_eq!(ui.tab_bar_right, Some(Vec::new()));
            assert!(ui.tab_bar_new_tab_button);
            assert_eq!(ui.tab_style.active.fg.as_deref(), Some("#abcdef"));
            assert_eq!(ui.tab_style.active.bold, Some(false));
            // Missing siblings still use the shipped defaults, not the old profile.
            assert_eq!(config.theme.name.as_deref(), Some("gruvbox"));
            assert_eq!(
                config.ui.tab_bar_position,
                super::super::TabBarPositionConfig::Bottom
            );
            assert_eq!(
                config.ui.sidebar_collapsed_mode,
                super::super::SidebarCollapsedModeConfig::Hidden
            );
            assert_eq!(config.keybinds().reload_config.labels(), ["prefix+r"]);
            assert_eq!(config.keybinds().next_tab.labels(), ["prefix+right"]);
            if crate::brand::IS_APOLLO {
                assert_eq!(ui.tab_label.as_deref(), Some(" {icon} {name}{zoom} "));
                assert_eq!(ui.tab_style.inactive.fg.as_deref(), Some("#d5c4a1"));
            }
        }
    }

    #[test]
    fn shipped_defaults_preserve_explicit_theme_and_client_overrides() {
        let content = r##"
[theme]
name = "terminal"
auto_switch = true
dark_name = "nord"
light_name = "gruvbox-light"
[theme.custom]
text = "#abcdef"
[ui]
tab_bar_position = "top"
sidebar_collapsed_mode = "compact"
tab_bar_right = []
[apollo.ui]
tab_label = "{name}"
tab_caps = ["", ""]
tab_separator = "|"
tab_zoom_text = "!"
[apollo.ui.tab_icons]
default = "T"
"##;
        for loaded in [startup_load(content), live_apollo(content).unwrap()] {
            assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
            let config = loaded.config;
            assert_eq!(config.theme.name.as_deref(), Some("terminal"));
            assert!(config.theme.auto_switch);
            assert_eq!(config.theme.dark_name.as_deref(), Some("nord"));
            assert_eq!(config.theme.light_name.as_deref(), Some("gruvbox-light"));
            assert_eq!(
                config.theme.custom.as_ref().unwrap().text.as_deref(),
                Some("#abcdef")
            );
            assert_eq!(
                config.ui.tab_bar_position,
                super::super::TabBarPositionConfig::Top
            );
            assert_eq!(
                config.ui.sidebar_collapsed_mode,
                super::super::SidebarCollapsedModeConfig::Compact
            );
            assert!(config.ui.tab_bar_right.is_empty());
            assert_eq!(config.apollo.ui.tab_label.as_deref(), Some("{name}"));
            assert_eq!(
                config.apollo.ui.tab_caps,
                Some([String::new(), String::new()])
            );
            assert_eq!(config.apollo.ui.tab_separator, "|");
            assert_eq!(config.apollo.ui.tab_zoom_text, "!");
            assert_eq!(config.apollo.ui.tab_icons["default"], "T");
            assert_eq!(
                config.prefix_keys(),
                vec![super::super::parse_key_combo("ctrl+q").unwrap()]
            );
        }
    }

    #[test]
    fn shipped_defaults_partial_theme_colors_keep_unspecified_tokens() {
        for (content, accent, panel_bg) in [
            ("[theme.custom]\naccent = '#123456'\n", "#123456", "#141617"),
            ("[theme.custom]\n", "#fabd2f", "#141617"),
            ("[theme.custom]\npanel_bg = 'reset'\n", "#fabd2f", "reset"),
        ] {
            let mut expected = Config::default().theme.custom.unwrap();
            expected.accent = Some(accent.into());
            expected.panel_bg = Some(panel_bg.into());
            for loaded in [startup_load(content), live_apollo(content).unwrap()] {
                assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
                assert_eq!(
                    format!("{:?}", loaded.config.theme.custom.unwrap()),
                    format!("{expected:?}")
                );
            }
        }
    }

    #[test]
    fn shipped_defaults_auto_switch_without_name_keeps_builtin_colors() {
        for loaded in [
            startup_load("[theme]\nauto_switch = true\n"),
            live_apollo("[theme]\nauto_switch = true\n").unwrap(),
        ] {
            assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
            assert!(loaded.config.theme.auto_switch);
            assert_eq!(loaded.config.theme.name.as_deref(), Some("gruvbox"));
            assert!(
                loaded.config.theme.custom.is_none(),
                "shipped dark colors must not override the light sibling"
            );
        }
        let content = "[theme]\nauto_switch = true\n[theme.custom]\naccent = '#123456'\n[theme.custom.light]\ntext = '#654321'\n";
        for loaded in [startup_load(content), live_apollo(content).unwrap()] {
            assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
            let custom = loaded.config.theme.custom.unwrap();
            assert_eq!(custom.accent.as_deref(), Some("#123456"));
            assert!(custom.panel_bg.is_none());
            assert_eq!(custom.light.unwrap().text.as_deref(), Some("#654321"));
        }
    }

    #[test]
    fn shipped_defaults_partial_tab_styles_keep_unspecified_fields() {
        if !crate::brand::IS_APOLLO {
            return;
        }
        let content = "[apollo.ui.tab_style.active]\nfg = '#123456'\n[apollo.ui.tab_style.inactive]\n[apollo.ui.tab_style.activity]\nbold = false\n[apollo.ui.tab_style.bell]\nbg = 'reset'\n";
        let mut expected = Config::default().apollo.ui.tab_style;
        expected.active.fg = Some("#123456".into());
        expected.activity.bold = Some(false);
        expected.bell.bg = Some("reset".into());
        for loaded in [startup_load(content), live_apollo(content).unwrap()] {
            assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
            assert_eq!(loaded.config.apollo.ui.tab_style, expected);
        }
    }

    #[test]
    fn shipped_defaults_explicit_stock_right_entries_override_only_default_pills() {
        if !crate::brand::IS_APOLLO {
            return;
        }
        for entries in ["[]", "[{ type = 'text', text = 'custom status' }]"] {
            for apollo_section in ["", "[apollo.ui]\ntab_separator = ' | '\n"] {
                let content = format!("[ui]\ntab_bar_right = {entries}\n{apollo_section}");
                let expected: Config = toml::from_str(&content).unwrap();
                for loaded in [startup_load(&content), live_apollo(&content).unwrap()] {
                    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
                    assert_eq!(loaded.config.ui.tab_bar_right, expected.ui.tab_bar_right);
                    assert_eq!(
                        loaded.config.apollo.ui.tab_bar_right, None,
                        "explicit stock entries must not be hidden by default client pills"
                    );
                }
            }
            for pills in ["[]", "[{ type = 'text', text = 'client status' }]"] {
                let content = format!(
                    "[ui]\ntab_bar_right = {entries}\n[apollo.ui]\ntab_bar_right = {pills}\n"
                );
                let expected = config_with_apollo_for_test(&content);
                for loaded in [startup_load(&content), live_apollo(&content).unwrap()] {
                    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
                    assert_eq!(
                        loaded.config.apollo.ui.tab_bar_right,
                        expected.apollo.ui.tab_bar_right
                    );
                    assert!(loaded.config.apollo.ui.tab_bar_right.is_some());
                }
            }
        }
        for content in ["", "[ui]\n[apollo.ui]\n"] {
            for loaded in [startup_load(content), live_apollo(content).unwrap()] {
                assert_eq!(
                    loaded.config.apollo.ui.tab_bar_right,
                    Config::default().apollo.ui.tab_bar_right
                );
            }
        }
    }

    #[test]
    fn shipped_defaults_explicit_light_theme_without_auto_switch_keeps_its_palette() {
        for (name, base) in [
            ("gruvbox-light", crate::app::state::Palette::gruvbox_light()),
            (
                "catppuccin-latte",
                crate::app::state::Palette::catppuccin_latte(),
            ),
        ] {
            for custom in [false, true] {
                let mut content = format!("[theme]\nname = '{name}'\n");
                let mut expected = base.clone();
                if custom {
                    content.push_str("[theme.custom]\naccent = '#123456'\n");
                    expected = expected.with_overrides(&super::super::CustomThemeColors {
                        accent: Some("#123456".into()),
                        ..Default::default()
                    });
                }
                for loaded in [startup_load(&content), live_apollo(&content).unwrap()] {
                    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
                    assert!(loaded.invalid_sections.is_empty());
                    assert_eq!(loaded.config.theme.name.as_deref(), Some(name));
                    assert!(!loaded.config.theme.auto_switch);
                    if custom {
                        let colors = loaded.config.theme.custom.as_ref().unwrap();
                        assert_eq!(colors.accent.as_deref(), Some("#123456"));
                        assert!(
                            colors.panel_bg.is_none(),
                            "partial override must not inject the shipped dark background"
                        );
                    } else {
                        assert!(loaded.config.theme.custom.is_none());
                    }
                    assert_eq!(
                        crate::app::client_palette_from_config(&loaded.config),
                        expected,
                        "name={name}, custom={custom}"
                    );
                }
            }
        }
    }

    #[test]
    fn shipped_defaults_do_not_recolor_an_explicit_named_theme() {
        for content in [
            "[theme]\nname = 'terminal'\n",
            "[theme]\nname = 'nord'\nauto_switch = true\n",
        ] {
            for loaded in [startup_load(content), live_apollo(content).unwrap()] {
                assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
                assert!(
                    loaded.config.theme.custom.is_none(),
                    "explicit built-in theme must keep its own colors"
                );
                assert_eq!(
                    loaded.config.keybinds().reload_config.labels(),
                    ["prefix+r"]
                );
            }
        }
    }

    #[test]
    fn shipped_defaults_keep_managed_keybindings_without_palette_conflicts() {
        let config = Config::default();
        assert!(config.collect_diagnostics().is_empty());
        let keys = config.keybinds();
        for (binding, expected) in [
            (&keys.previous_tab, vec!["prefix+left"]),
            (&keys.next_tab, vec!["prefix+right"]),
            (&keys.previous_agent, vec!["prefix+up"]),
            (&keys.next_agent, vec!["prefix+down"]),
            (&keys.copy_mode, vec!["prefix+v", "prefix+["]),
            (&keys.split_vertical, vec!["prefix+|"]),
            (&keys.split_horizontal, vec!["prefix+minus"]),
            (&keys.rename_tab, vec!["prefix+n", "prefix+,"]),
            (&keys.last_pane, vec!["prefix+tab", "prefix+;"]),
            (&keys.cycle_pane_next, vec!["prefix+o"]),
            (&keys.open_notification_target, vec!["prefix+shift+o"]),
            (&keys.reload_config, vec!["prefix+r"]),
            (&keys.resize_mode, vec!["prefix+shift+r"]),
            (&keys.resize_pane_left, vec!["prefix+H"]),
            (&keys.resize_pane_down, vec!["prefix+J"]),
            (&keys.resize_pane_up, vec!["prefix+K"]),
            (&keys.resize_pane_right, vec!["prefix+L"]),
            (&keys.swap_pane_left, vec!["prefix+alt+h"]),
            (&keys.swap_pane_down, vec!["prefix+alt+j"]),
            (&keys.swap_pane_up, vec!["prefix+alt+k"]),
            (&keys.swap_pane_right, vec!["prefix+alt+l"]),
            (&keys.detach, vec!["prefix+d"]),
            (&keys.close_tab, vec!["prefix+&", "prefix+shift+x"]),
            (&keys.rename_workspace, vec!["prefix+$", "prefix+shift+w"]),
            (&keys.workspace_picker, vec!["prefix+w", "prefix+s"]),
            (&keys.settings, vec!["prefix+shift+s"]),
        ] {
            let expected = expected.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(
                binding,
                &super::super::ActionKeybinds::from_labels(&expected).unwrap()
            );
            for reserved in ["prefix+p", "prefix+a"] {
                let combo = super::super::apollo_prefix_combo(reserved).unwrap();
                assert!(!binding.matches_prefix(&crossterm::event::KeyEvent::new(combo.0, combo.1)));
            }
        }
        assert_eq!(
            config.apollo.ui.effective_palette_combo(),
            super::super::apollo_prefix_combo("prefix+p")
        );
        assert_eq!(
            config.apollo.ui.effective_rename_combo(),
            super::super::apollo_prefix_combo("prefix+a")
        );
    }

    #[test]
    fn dot_configs_sample_parses() {
        let loaded = live_apollo(
            r##"
[apollo.ui]
host_hyperlinks = "always"
link_detect = "urls_and_paths"
tab_label = " {icon} {name}{zoom} "
tab_zoom_text = " ZOOM"
tab_caps = ["", ""]
tab_separator = ""
tab_bar_new_tab_button = false
tab_bar_left = [{ type = "session", pad = 1, fg = "#141617", bg = "#fabd2f", bold = true }]
tab_bar_right = [{ type = "datetime", format = "%H:%M", pad = 1, fg = "#d5c4a1", bg = "#141617" }]
[apollo.ui.tab_icons]
claude = ""
copilot = ""
default = ""
[apollo.ui.tab_style.active]
fg = "#141617"
bg = "#83a598"
bold = true
[apollo.ui.tab_style.inactive]
fg = "#d5c4a1"
bg = "#504945"
[apollo.ui.tab_style.activity]
fg = "#ffa598"
bg = "#504945"
bold = true
[apollo.ui.tab_style.bell]
fg = "#141617"
bg = "#fb4934"
bold = true
"##,
        )
        .unwrap();

        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert!(loaded.invalid_sections.is_empty());
        let ui = &loaded.config.apollo.ui;
        assert_eq!(
            ui.host_hyperlinks,
            super::super::apollo::HostHyperlinksConfig::Always
        );
        assert_eq!(
            ui.link_detect,
            super::super::apollo::LinkDetectConfig::UrlsAndPaths
        );
        assert_eq!(ui.tab_label.as_deref(), Some(" {icon} {name}{zoom} "));
        assert_eq!(ui.tab_caps, Some([String::new(), String::new()]));
        assert!(!ui.tab_bar_new_tab_button);
        assert_eq!(ui.tab_bar_left.len(), 1);
        assert_eq!(
            ui.tab_bar_left[0].kind,
            super::super::apollo::ApolloPillKind::Session
        );
        let right = ui
            .tab_bar_right
            .as_ref()
            .expect("right pills replace server");
        assert_eq!(right[0].format.as_deref(), Some("%H:%M"));
        assert_eq!(
            ui.tab_icons.keys().collect::<Vec<_>>(),
            ["claude", "copilot", "default"]
        );
        assert_eq!(ui.tab_style.bell.bg.as_deref(), Some("#fb4934"));
        assert_eq!(ui.tab_style.inactive.bold, None);
    }

    /// Run `stock_sees_only_apollo` and the summary it must match under one
    /// env lock, so a parallel test cannot change `config_path()` in between.
    fn stock_only_apollo(content: &str) -> (Option<String>, Option<String>) {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        (
            stock_sees_only_apollo(content),
            config_diagnostic_summary(
                &["unknown config section [apollo]; ignoring section".into()],
            ),
        )
    }

    #[test]
    fn stock_sees_only_apollo_for_an_apollo_ui_table() {
        let (seen, expected) =
            stock_only_apollo("[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detect = \"urls\"\n");
        assert!(seen.is_some());
        assert_eq!(seen, expected);
    }

    #[test]
    fn stock_sees_more_than_apollo_with_a_stock_typo() {
        let (seen, _) = stock_only_apollo("[ui]\ntpyo = 1\n[apollo.ui]\nlink_detect = \"urls\"\n");
        assert_eq!(seen, None);
    }

    #[test]
    fn stock_sees_nothing_without_apollo() {
        assert_eq!(stock_only_apollo("[ui]\nconfirm_close = false\n").0, None);
        assert_eq!(stock_only_apollo("").0, None);
    }

    #[test]
    fn stock_sees_only_apollo_needs_a_clean_apollo_parse() {
        for content in [
            "[apollo.ui]\nlink_detect = \"everything\"\n",
            "[apollo.ui]\nlink_detectt = \"urls\"\n",
            "[apollo.ui]\ntab_bar_left = [{ type = \"session\", pad = 20 }]\n",
        ] {
            assert_eq!(stock_only_apollo(content).0, None, "{content}");
        }
    }

    #[test]
    fn stock_known_parse_ignores_a_broken_apollo_like_stock_does() {
        let loaded = load_from_str(
            "[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detect = \"everything\"\nbogus = 1\n",
        );
        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config section [apollo]; ignoring section"]
        );
        assert!(!loaded.config.ui.confirm_close);
        assert_eq!(
            loaded.config.apollo.ui,
            super::super::apollo::ApolloUiConfig::default()
        );
    }

    #[test]
    fn stock_known_parse_keeps_stock_errors() {
        let loaded =
            load_from_str("[ui]\nconfirm_close = \"no\"\n[apollo.ui]\nlink_detect = \"urls\"\n");
        // Stock's one-pass parse fails the whole file and reports only that.
        assert_eq!(loaded.diagnostics.len(), 1, "{:?}", loaded.diagnostics);
        assert!(
            loaded.diagnostics[0].starts_with("config parse error:")
                && loaded.diagnostics[0].ends_with("; using defaults"),
            "{:?}",
            loaded.diagnostics
        );
    }

    #[test]
    fn stock_ui_parsing_unchanged() {
        // The stock fixture from remove_keybinding_config_sections_removes_keys_tables_only.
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
        let loaded = load_live_config_from_str(content).unwrap();

        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert!(loaded.invalid_sections.is_empty());
        assert!(!loaded.config.ui.mouse_capture);
        assert_eq!(loaded.config.onboarding, Some(false));
        assert_eq!(
            loaded.config.apollo.ui,
            super::super::apollo::ApolloUiConfig::default()
        );
        let stock_ui: super::super::model::UiConfig =
            toml::from_str("mouse_capture = false\n").unwrap();
        assert_eq!(format!("{:?}", loaded.config.ui), format!("{stock_ui:?}"));
    }
}
