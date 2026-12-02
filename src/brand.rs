//! Apollo brand identity: the name and version shown by `apollo --version`,
//! and the rule that apollo is only a client of the herdr server on PATH.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

/// True only in the `apollo` binary. Cargo features apply to the whole
/// package, so the brand follows the binary being compiled: the `herdr` bin
/// built next to apollo (`--features apollo --bins`) stays stock.
pub const IS_APOLLO: bool = str_eq(env!("CARGO_BIN_NAME"), "apollo");

const fn str_eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

/// Apollo's own version, separate from the herdr base it wraps.
pub const APOLLO_VERSION: &str = "0.1.0";

/// `apollo <version> (herdr <base version> <build commit>)`.
pub fn version_line() -> String {
    format!(
        "apollo {APOLLO_VERSION} (herdr {} {})",
        crate::build_info::version(),
        env!("APOLLO_BUILD_COMMIT")
    )
}

/// Shown when apollo needs a server but no herdr is on PATH.
pub const NO_HERDR: &str =
    "apollo is a herdr client; install herdr (https://herdr.dev) to start a server";

/// The first executable regular file named `herdr` on `path` that is not
/// `self_exe`. A copy of apollo renamed or linked to `herdr` is skipped: its
/// canonical path or its file identity matches `self_exe`. Empty and relative
/// PATH entries are skipped so the current directory never supplies a server.
pub fn find_herdr_on_path(path: &OsStr, self_exe: &Path) -> Option<PathBuf> {
    let name = format!("herdr{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|candidate| is_executable_file(candidate) && !is_same_file(candidate, self_exe))
}

/// True when `a` and `b` are one file: the same canonical path (symlinks) or
/// the same device and inode (hard links).
pub fn is_same_file(a: &Path, b: &Path) -> bool {
    let canonical = a.canonicalize().ok();
    if canonical.is_some() && canonical == b.canonicalize().ok() {
        return true;
    }
    let id = file_id(a);
    id.is_some() && id == file_id(b)
}

/// The program a client runs as `<exe> server`: stock herdr runs itself,
/// apollo runs the herdr on PATH and never itself.
pub fn server_exe(apollo: bool, self_exe: &Path, path: &OsStr) -> io::Result<PathBuf> {
    if !apollo {
        return Ok(self_exe.to_path_buf());
    }
    find_herdr_on_path(path, self_exe)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, NO_HERDR))
}

/// [`server_exe`] for this build, with `self_exe` and this process's PATH.
pub fn server_exe_for_self(self_exe: PathBuf) -> io::Result<PathBuf> {
    server_exe(
        IS_APOLLO,
        &self_exe,
        &std::env::var_os("PATH").unwrap_or_default(),
    )
}

/// Why apollo refuses `args` (argv without the program name): apollo never
/// runs, replaces or hands off a server. Server client commands such as
/// `server stop` pass through.
pub fn server_refusal(args: &[String]) -> Option<&'static str> {
    if args.first().map(String::as_str) != Some("server") {
        return None;
    }
    match args.get(1).map(String::as_str) {
        None => Some("apollo is a herdr client; run `herdr server` instead"),
        Some("live-handoff") => {
            Some("apollo is a herdr client; run `herdr server live-handoff` instead")
        }
        Some("--handoff-import") => {
            Some("apollo is a herdr client; run `herdr server --handoff-import` instead")
        }
        Some("--allow-unelevated-clients") if cfg!(windows) && args.len() == 2 => {
            Some("apollo is a herdr client; run `herdr server --allow-unelevated-clients` instead")
        }
        Some(_) => None,
    }
}

/// apollo never updates itself or its channel; `update` and `channel set`
/// print where updates come from instead.
pub fn update_notice(args: &[String]) -> Option<&'static str> {
    match (
        args.first().map(String::as_str),
        args.get(1).map(String::as_str),
    ) {
        (Some("update"), _) | (Some("channel"), Some("set")) => {
            Some("apollo updates come from GitHub Releases")
        }
        _ => None,
    }
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
}

/// Device and inode, so a hard link to apollo is recognized as apollo.
#[cfg(unix)]
fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

// shortcut: Windows std has no stable file identity, so only the canonical
// path check runs there and a hard link to apollo is not detected; upgrade to
// GetFileInformationByHandle if Windows apollo installs ship hard links.
#[cfg(not(unix))]
fn file_id(_path: &Path) -> Option<(u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    /// A fresh temp dir holding a fake apollo (`self_exe`) for PATH lookups.
    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("apollo-brand-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn executable(path: &Path) {
        std::fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn bin_dir(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn herdr_name() -> String {
        format!("herdr{}", std::env::consts::EXE_SUFFIX)
    }

    fn path_of(dirs: &[&Path]) -> OsString {
        std::env::join_paths(dirs).unwrap()
    }

    #[test]
    fn empty_path_has_no_herdr() {
        let root = temp_root("empty");
        let self_exe = root.join("apollo");
        executable(&self_exe);
        assert_eq!(super::find_herdr_on_path(&OsString::new(), &self_exe), None);
        let err = super::server_exe(true, &self_exe, &OsString::new()).unwrap_err();
        assert_eq!(err.to_string(), super::NO_HERDR);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn real_herdr_on_path_is_found() {
        let root = temp_root("real");
        let self_exe = root.join("apollo");
        executable(&self_exe);
        let empty = bin_dir(&root, "empty");
        let bin = bin_dir(&root, "bin");
        let herdr = bin.join(herdr_name());
        executable(&herdr);
        let path = path_of(&[&empty, &bin]);
        assert_eq!(
            super::find_herdr_on_path(&path, &self_exe),
            Some(herdr.clone())
        );
        assert_eq!(super::server_exe(true, &self_exe, &path).unwrap(), herdr);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn non_executable_herdr_is_skipped() {
        let root = temp_root("noexec");
        let self_exe = root.join("apollo");
        executable(&self_exe);
        let bin = bin_dir(&root, "bin");
        std::fs::write(bin.join("herdr"), "not a program").unwrap();
        std::fs::create_dir_all(bin_dir(&root, "dir").join("herdr")).unwrap();
        let path = path_of(&[&bin, &root.join("dir")]);
        assert_eq!(super::find_herdr_on_path(&path, &self_exe), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_self_is_skipped() {
        let root = temp_root("symlink");
        let self_exe = root.join("apollo");
        executable(&self_exe);
        let linked = bin_dir(&root, "linked");
        std::os::unix::fs::symlink(&self_exe, linked.join("herdr")).unwrap();
        let real = bin_dir(&root, "real");
        executable(&real.join("herdr"));
        assert_eq!(
            super::find_herdr_on_path(&path_of(&[&linked]), &self_exe),
            None
        );
        assert_eq!(
            super::find_herdr_on_path(&path_of(&[&linked, &real]), &self_exe),
            Some(real.join("herdr"))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn hard_link_to_self_is_skipped() {
        let root = temp_root("hardlink");
        let self_exe = root.join("apollo");
        executable(&self_exe);
        let linked = bin_dir(&root, "linked");
        std::fs::hard_link(&self_exe, linked.join("herdr")).unwrap();
        let path = path_of(&[&linked]);
        assert_eq!(super::find_herdr_on_path(&path, &self_exe), None);
        let err = super::server_exe(true, &self_exe, &path).unwrap_err();
        assert_eq!(err.to_string(), super::NO_HERDR);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn stock_server_exe_is_self() {
        let root = temp_root("stock");
        let self_exe = root.join("herdr");
        let bin = bin_dir(&root, "bin");
        executable(&bin.join(herdr_name()));
        assert_eq!(
            super::server_exe(false, &self_exe, &path_of(&[&bin])).unwrap(),
            self_exe
        );
        assert_eq!(
            super::server_exe(false, &self_exe, &OsString::new()).unwrap(),
            self_exe
        );
        let _ = std::fs::remove_dir_all(root);
    }

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn server_refusal_table() {
        let refused = [
            (
                "server",
                "apollo is a herdr client; run `herdr server` instead",
            ),
            (
                "server live-handoff",
                "apollo is a herdr client; run `herdr server live-handoff` instead",
            ),
            (
                "server live-handoff --expected-protocol 22",
                "apollo is a herdr client; run `herdr server live-handoff` instead",
            ),
            (
                "server --handoff-import sock token",
                "apollo is a herdr client; run `herdr server --handoff-import` instead",
            ),
        ];
        for (line, message) in refused {
            assert_eq!(super::server_refusal(&args(line)), Some(message), "{line}");
        }
        assert_eq!(
            super::server_refusal(&args("server --allow-unelevated-clients")),
            cfg!(windows).then_some(
                "apollo is a herdr client; run `herdr server --allow-unelevated-clients` instead"
            )
        );
        for line in [
            "",
            "server stop",
            "server reload-config",
            "server agent-manifests",
            "server agent-manifests --json",
            "server update-agent-manifests",
            "server reload-agent-manifests",
            "server help",
            "server --help",
            "server -h",
            "status",
            "status server",
            "client",
            "integration status",
        ] {
            assert_eq!(super::server_refusal(&args(line)), None, "{line}");
        }
    }

    #[test]
    fn update_notice_table() {
        for line in [
            "update",
            "update --handoff",
            "update --help",
            "channel set preview",
            "channel set stable",
            "channel set",
        ] {
            assert_eq!(
                super::update_notice(&args(line)),
                Some("apollo updates come from GitHub Releases"),
                "{line}"
            );
        }
        for line in [
            "",
            "channel",
            "channel show",
            "channel help",
            "server",
            "status",
        ] {
            assert_eq!(super::update_notice(&args(line)), None, "{line}");
        }
    }

    #[test]
    fn is_apollo_follows_the_binary_name() {
        assert_eq!(super::IS_APOLLO, env!("CARGO_BIN_NAME") == "apollo");
    }

    #[test]
    fn version_line_names_herdr_base() {
        let line = super::version_line();
        let base = format!(
            "apollo {} (herdr {} ",
            super::APOLLO_VERSION,
            crate::build_info::version()
        );
        assert!(line.starts_with(&base), "{line}");
        let commit = line[base.len()..].strip_suffix(')').expect("closing paren");
        assert_eq!(commit, env!("APOLLO_BUILD_COMMIT"));
    }
}
