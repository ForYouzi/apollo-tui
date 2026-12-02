#[derive(Clone, Copy)]
pub(crate) enum ConfigEdit<'a> {
    Theme(&'a str),
    StatusIndicators(super::StatusIndicatorStyle),
    Sound(bool),
    ToastDelivery(super::ToastDelivery),
}

impl ConfigEdit<'_> {
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Theme(_) => "theme",
            Self::StatusIndicators(_) => "status indicators",
            Self::Sound(_) => "sound setting",
            Self::ToastDelivery(_) => "toast setting",
        }
    }

    pub(crate) fn apply(self, content: &str) -> String {
        match self {
            Self::Theme(name) => {
                let content =
                    super::upsert_section_value(content, "theme", "name", &format!("\"{name}\""));
                super::upsert_section_bool(&content, "theme", "auto_switch", false)
            }
            Self::StatusIndicators(style) => super::upsert_section_value(
                content,
                "ui",
                "status_indicators",
                &format!("\"{}\"", style.as_str()),
            ),
            Self::Sound(enabled) => {
                super::upsert_section_bool(content, "ui.sound", "enabled", enabled)
            }
            Self::ToastDelivery(delivery) => {
                let value = match delivery {
                    super::ToastDelivery::Off => "\"off\"",
                    super::ToastDelivery::Herdr => "\"herdr\"",
                    super::ToastDelivery::Terminal => "\"terminal\"",
                    super::ToastDelivery::System => "\"system\"",
                };
                let content = super::upsert_section_value(content, "ui.toast", "delivery", value);
                super::remove_section_key(&content, "ui.toast", "enabled")
            }
        }
    }
}

/// Updates apollo's overlay config at `path`. The symlink chain is resolved
/// first and the guard runs on every hop and on its end, so no write reaches
/// herdr's base or roots. The new text is staged beside the real file, then
/// renamed over it, so a link at `path` stays a link.
pub(crate) fn update_file_at(
    path: &std::path::Path,
    description: &str,
    update: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    let target = super::layers::overlay_write_target(path)?;
    refuse_read_only(&target, description)?;
    let content = match super::io::read_optional_config(&target) {
        Ok(Some(content)) => content,
        Ok(None) => String::new(),
        Err(error) => {
            return Err(format!(
                "failed to read config before saving {description}: {error}"
            ));
        }
    };
    let updated = update(&content)?;
    replace_contents(&target, updated.as_bytes())
        .map_err(|error| format!("failed to save {description}: {error}"))
}

/// A rename in a writable dir would replace a write-protected file, so an
/// existing target must be writable by us. Opening it to write changes
/// nothing.
fn refuse_read_only(target: &std::path::Path, description: &str) -> Result<(), String> {
    match std::fs::OpenOptions::new().write(true).open(target) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Err(format!(
            "refusing to save {description}: {} is read-only",
            target.display()
        )),
        Err(error) => Err(format!("failed to save {description}: {error}")),
    }
}

/// Test seam: makes `replace_contents` fail after its staging file exists.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// The tests that inject faults are unix-only.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) enum ReplaceFault {
    None,
    FailReplace,
    FailReplaceAndCleanup,
}

#[cfg(test)]
thread_local! {
    pub(super) static REPLACE_FAULT: std::cell::Cell<ReplaceFault> =
        const { std::cell::Cell::new(ReplaceFault::None) };
}

/// Fails the replace when a test asks. For `FailReplaceAndCleanup` the
/// staging file is swapped for a dir, so removing it fails too.
#[cfg(test)]
fn injected_replace_fault(temporary: &std::path::Path) -> std::io::Result<()> {
    match REPLACE_FAULT.with(std::cell::Cell::get) {
        ReplaceFault::None => Ok(()),
        ReplaceFault::FailReplace => Err(std::io::Error::other("injected replace failure")),
        ReplaceFault::FailReplaceAndCleanup => {
            std::fs::remove_file(temporary)?;
            std::fs::create_dir(temporary)?;
            Err(std::io::Error::other("injected replace failure"))
        }
    }
}

static NEXT_TEMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Writes a temp file in `target`'s dir, then replaces `target` with it. On
/// failure the temp file is removed; a failed removal is reported too.
fn replace_contents(target: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.toml".into());
    let existing = std::fs::metadata(target).ok();
    for _ in 0..128 {
        let sequence = NEXT_TEMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temporary = parent.join(format!(".{name}.{}-{sequence}.tmp", std::process::id()));
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let written = (|| {
            if let Some(existing) = &existing {
                file.set_permissions(existing.permissions())?;
            }
            file.write_all(contents)?;
            file.sync_all()?;
            drop(file);
            #[cfg(test)]
            injected_replace_fault(&temporary)?;
            crate::platform::replace_file(&temporary, target)
        })();
        return written.map_err(|error| match std::fs::remove_file(&temporary) {
            Ok(()) => error,
            Err(cleanup) if cleanup.kind() == std::io::ErrorKind::NotFound => error,
            Err(cleanup) => std::io::Error::new(
                error.kind(),
                format!(
                    "{error}; also failed to remove {}: {cleanup}",
                    temporary.display()
                ),
            ),
        });
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a unique config temporary file",
    ))
}

/// Creates a new backup file at `path`, or at `path.N` when that name is
/// taken. The file is created exclusively, so a link pre-placed at a name is
/// never followed, and every name is guarded like an overlay write.
pub(crate) fn write_new_backup(
    path: &std::path::Path,
    contents: &[u8],
) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    let name = path
        .file_name()
        .ok_or_else(|| format!("backup path {} has no file name", path.display()))?
        .to_string_lossy()
        .into_owned();
    for attempt in 0..100 {
        let candidate = if attempt == 0 {
            path.to_path_buf()
        } else {
            path.with_file_name(format!("{name}.{attempt}"))
        };
        super::layers::refuse_backup_location(&candidate)?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(mut file) => {
                file.write_all(contents)
                    .and_then(|()| file.sync_all())
                    .map_err(|error| {
                        format!("failed to write backup {}: {error}", candidate.display())
                    })?;
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "failed to create backup {}: {error}",
                    candidate.display()
                ))
            }
        }
    }
    Err(format!(
        "could not find a free backup name next to {}",
        path.display()
    ))
}

pub(crate) fn write_edit(edit: ConfigEdit<'_>) -> Result<(), String> {
    update_file_at(&super::config_path(), edit.description(), |content| {
        Ok(edit.apply(content))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_file_at_does_not_move_a_leading_bom_into_the_file() {
        let dir = std::env::temp_dir().join(format!("herdr-config-bom-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            b"\xEF\xBB\xBF[terminal]\ndefault_shell = \"pwsh.exe\"\n",
        )
        .unwrap();

        update_file_at(&path, "onboarding setting", |content| {
            Ok(crate::config::upsert_top_level_bool(
                content,
                "onboarding",
                false,
            ))
        })
        .unwrap();

        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(dir);

        assert!(
            !written.contains('\u{feff}'),
            "unexpected BOM in {written:?}"
        );
        assert!(
            toml::from_str::<toml::Value>(&written).is_ok(),
            "written config is not valid TOML: {written:?}"
        );
    }
}
