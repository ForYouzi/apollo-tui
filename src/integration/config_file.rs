//! Protected writes for user-owned integration configuration, not managed assets.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
mod tests;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Check before changing assets as well as immediately before replacing a config.
/// This is deliberately not config parsing or a transaction across multiple files.
pub(super) fn check_config_targets(dir: &Path, names: &[&str]) -> io::Result<()> {
    for name in names {
        check_config_target(&dir.join(name))?;
    }
    Ok(())
}

pub(super) fn check_config_target(path: &Path) -> io::Result<()> {
    reject_hard_links(path)?;
    crate::platform::check_config_write_target(&resolve_target(path)?)
}

fn reject_hard_links(path: &Path) -> io::Result<()> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if metadata.is_file() && crate::platform::config_file_link_count(path)? > 1 {
        return Err(io::Error::other(format!(
            "cannot update {}: config has multiple hard links; use a separate file or a symlink before retrying",
            path.display()
        )));
    }
    Ok(())
}

// Unlike canonicalize, this also follows dangling symlinks on a first install.
pub(crate) fn resolve_target(path: &Path) -> io::Result<PathBuf> {
    let mut chain = resolve_target_chain(path)?;
    Ok(chain.pop().unwrap_or_else(|| path.to_path_buf()))
}

/// Every path a write at `path` passes through: `path` as given, each
/// symlink met in ANY component (a directory link too), hop by hop, and last
/// the real file the write reaches.
pub(crate) fn resolve_target_chain(path: &Path) -> io::Result<Vec<PathBuf>> {
    let walk = walk_path(path)?;
    match fs::symlink_metadata(&walk.real) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(io::Error::other(format!(
                "cannot update {}: config is not a regular file",
                path.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut chain = vec![path.to_path_buf()];
    chain.extend(walk.hops);
    chain.push(walk.real);
    Ok(chain)
}

/// Where a path really leads, and every link on the way.
pub(crate) struct PathWalk {
    /// Each symlink met, as the real location of the link itself.
    pub(crate) hops: Vec<PathBuf>,
    /// The real absolute path: every link followed, `.` and `..` applied,
    /// existing parts in their stored spelling, a missing tail kept as given.
    pub(crate) real: PathBuf,
}

/// One piece of a path still to walk.
enum Part {
    Root(PathBuf),
    Current,
    Parent,
    Name(std::ffi::OsString),
}

fn parts_of(path: &Path) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut root = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Prefix(prefix) => root.push(prefix.as_os_str()),
            std::path::Component::RootDir => {
                root.push(component.as_os_str());
                parts.push(Part::Root(std::mem::take(&mut root)));
            }
            std::path::Component::CurDir => parts.push(Part::Current),
            std::path::Component::ParentDir => parts.push(Part::Parent),
            std::path::Component::Normal(name) => parts.push(Part::Name(name.to_owned())),
        }
    }
    if !root.as_os_str().is_empty() {
        parts.insert(0, Part::Root(root)); // a prefix with no root dir
    }
    parts
}

/// Walks `path` component by component the way the kernel does: every
/// symlink (in any component, at most 40, each relative to the link's own
/// dir) is followed, and `..` after an existing dir means that real dir's
/// parent. An empty path is the current dir. A missing component starts a
/// missing tail of plain names (a first save creates them); a `.` or `..`
/// after a missing component is an error with kind `NotFound`
/// (`path does not exist`), as the kernel's ENOENT. Reader and writer both
/// resolve through this one function.
pub(crate) fn walk_path(path: &Path) -> io::Result<PathWalk> {
    let start = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    let absolute = std::path::absolute(start)?;
    let mut pending: std::collections::VecDeque<Part> = parts_of(&absolute).into();
    let mut real = PathBuf::new();
    let mut hops = Vec::new();
    let mut links = 0;
    let mut missing = false;
    let does_not_exist = || {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("path does not exist: {}", path.display()),
        )
    };
    while let Some(part) = pending.pop_front() {
        match part {
            Part::Root(root) => real = root,
            // The kernel cannot step through a missing dir, not even by `.`.
            Part::Current | Part::Parent if missing => return Err(does_not_exist()),
            Part::Current => {}
            Part::Parent => {
                real.pop();
            }
            Part::Name(name) if missing => real.push(name),
            Part::Name(name) => {
                let next = real.join(&name);
                match fs::symlink_metadata(&next) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        links += 1;
                        if links > 40 {
                            return Err(io::Error::other(format!(
                                "cannot update {}: too many symbolic links",
                                path.display()
                            )));
                        }
                        let mut target = fs::read_link(&next)?;
                        if target.has_root() && !target.is_absolute() {
                            // Windows `\dir`: rooted on the link's own drive.
                            if let Some(std::path::Component::Prefix(prefix)) =
                                real.components().next()
                            {
                                target = Path::new(prefix.as_os_str()).join(target);
                            }
                        }
                        hops.push(next);
                        for part in parts_of(&target).into_iter().rev() {
                            pending.push_front(part);
                        }
                    }
                    Ok(_) => real = next,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        missing = true;
                        real = next;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(PathWalk {
        hops,
        real: stored_spelling(real),
    })
}

/// `real` with its longest existing part in the spelling the filesystem
/// stores (case and Unicode form on APFS and NTFS). All links are already
/// followed, so this only changes spelling.
fn stored_spelling(real: PathBuf) -> PathBuf {
    let mut tail = Vec::new();
    let mut current = real.as_path();
    loop {
        if let Ok(mut stored) = fs::canonicalize(current) {
            stored.extend(tail.iter().rev());
            return stored;
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_owned());
                current = parent;
            }
            _ => return real,
        }
    }
}

pub(super) fn write_config(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    check_config_target(path)?;
    let target = resolve_target(path)?;
    if crate::platform::write_existing_config(&target, contents.as_ref())? {
        return Ok(());
    }
    let replacement = Replacement::prepare(&target, contents.as_ref())?;
    replacement.commit()
}

struct Replacement {
    target: PathBuf,
    temporary: PathBuf,
}

impl Replacement {
    fn prepare(path: &Path, contents: &[u8]) -> io::Result<Self> {
        reject_hard_links(path)?;
        let target = resolve_target(path)?;
        let existing = match fs::metadata(&target) {
            Ok(_) => {
                // A writable parent must not let rename bypass file write permissions.
                OpenOptions::new().read(true).write(true).open(&target)?;
                Some(target.as_path())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let parent = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        for _ in 0..128 {
            let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let temporary = parent.join(format!(
                ".herdr-config-{}-{sequence}.tmp",
                std::process::id()
            ));
            // Existing configs can contain secrets. Start their staging file private;
            // the platform writer preserves the original permissions before publication.
            // New configs retain ordinary create/umask/inherited-ACL defaults.
            let created = crate::platform::create_config_temporary(&temporary, existing.is_some());
            match created {
                Ok(file) => drop(file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
            let replacement = Self {
                target: target.clone(),
                temporary,
            };
            crate::platform::write_config_temporary(existing, &replacement.temporary, contents)?;
            return Ok(replacement);
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique config temporary file",
        ))
    }

    fn commit(self) -> io::Result<()> {
        reject_hard_links(&self.target)?;
        crate::platform::replace_file(&self.temporary, &self.target)
    }
}

impl Drop for Replacement {
    fn drop(&mut self) {
        // After publication the temporary name is absent. Never remove the target.
        if let Err(error) = fs::remove_file(&self.temporary) {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(path = %self.temporary.display(), %error, "failed to remove integration config temporary file");
            }
        }
    }
}
