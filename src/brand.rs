//! Apollo brand identity: the name and version shown by `apollo --version`,
//! and the rule that apollo is only a client of the herdr server on PATH.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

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

/// How long a `--version` probe may run before the candidate is rejected.
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// The first file named `herdr` on `path` that this user can execute, that
/// is not `self_exe`, and that reports itself as herdr. A link to apollo is
/// skipped by file identity; a separate copy of apollo is skipped because
/// its `--version` says apollo. Empty and relative PATH entries are skipped
/// so the current directory never supplies a server.
pub fn find_herdr_on_path(path: &OsStr, self_exe: &Path) -> Option<PathBuf> {
    let name = format!("herdr{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|candidate| {
            is_executable_file(candidate)
                && !is_same_file(candidate, self_exe)
                && reports_herdr_version(candidate)
        })
}

/// True when `<program> --version` prints a stock herdr version line.
pub fn reports_herdr_version(program: &Path) -> bool {
    version_line_of(program)
        .is_some_and(|line| line.starts_with("herdr ") && !line.starts_with("apollo "))
}

/// True when `<program> --version` prints an apollo version line. A program
/// that cannot run here, such as a binary for another platform, is not apollo.
pub fn reports_apollo_version(program: &Path) -> bool {
    version_line_of(program).is_some_and(|line| line.starts_with("apollo "))
}

/// The first `--version` line of `program`, cached per path and mtime.
fn version_line_of(program: &Path) -> Option<String> {
    type Cache = HashMap<(PathBuf, Option<SystemTime>), Option<String>>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let modified = std::fs::metadata(program)
        .and_then(|meta| meta.modified())
        .ok();
    let key = (program.to_path_buf(), modified);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(line) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return line.clone();
    }
    let line = probe_version_line(program);
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, line.clone());
    line
}

/// Runs `<program> --version` for at most [`VERSION_PROBE_TIMEOUT`]; a
/// program that hangs, or leaves a child holding its output open, is killed.
fn probe_version_line(program: &Path) -> Option<String> {
    let mut command = Command::new(program);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::platform::configure_background_command(&mut command);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::Builder::new()
        .name("herdr-version-probe".into())
        .spawn(move || {
            let mut output = Vec::new();
            let _ = (&mut stdout).take(4096).read_to_end(&mut output);
            let _ = sender.send(output);
        });
    let output = reader
        .ok()
        .and_then(|_| receiver.recv_timeout(VERSION_PROBE_TIMEOUT).ok());
    stop_probe(&mut child);
    let output = String::from_utf8(output?).ok()?;
    output.lines().next().map(str::to_string)
}

fn stop_probe(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        // SAFETY: the probe leads its own process group; this signals only it.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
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

/// True for the error [`server_exe`] gives when no herdr is on PATH.
pub fn is_no_herdr(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound && error.to_string() == NO_HERDR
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
        // Help and usage errors print stock output and run nothing; only a
        // form stock herdr would act on is refused.
        Some("live-handoff") if !crate::cli::live_handoff_would_run(&args[2..]) => None,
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

/// A regular file this user may execute: access(X_OK), not just any x bit.
#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: c_path is a valid NUL-terminated string for the call's duration.
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
        && unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0
}

/// Windows runs a file by its extension; apollo only looks for `herdr.exe`.
#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// Device and inode, so a hard link to apollo is recognized as apollo.
#[cfg(unix)]
fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

/// Windows std has no stable file identity; a hard link to apollo is caught
/// by its `--version` instead.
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
        script(path, "echo 'herdr 0.9.5'");
    }

    /// A shell script at `path` whose body runs for every invocation.
    fn script(path: &Path, body: &str) {
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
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
        assert!(super::is_no_herdr(&err));
        assert!(!super::is_no_herdr(&std::io::Error::other(super::NO_HERDR)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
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

    /// A separate copy of apollo named `herdr` passes the file identity check,
    /// so the candidate's own `--version` decides.
    #[cfg(unix)]
    #[test]
    fn apollo_copy_named_herdr_is_rejected() {
        let root = temp_root("copy");
        let self_exe = root.join("apollo");
        executable(&self_exe);
        let copy = bin_dir(&root, "copy");
        script(
            &copy.join("herdr"),
            "echo 'apollo 0.1.0 (herdr 0.9.5 abc1234)'",
        );
        let silent = bin_dir(&root, "silent");
        script(&silent.join("herdr"), "exit 0");
        let real = bin_dir(&root, "real");
        script(&real.join("herdr"), "echo 'herdr 0.9.5'");
        assert_eq!(
            super::find_herdr_on_path(&path_of(&[&copy, &silent]), &self_exe),
            None
        );
        assert_eq!(
            super::find_herdr_on_path(&path_of(&[&copy, &silent, &real]), &self_exe),
            Some(real.join("herdr"))
        );
        assert!(super::reports_apollo_version(&copy.join("herdr")));
        assert!(!super::reports_apollo_version(&real.join("herdr")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn hanging_herdr_is_rejected_within_the_version_timeout() {
        let root = temp_root("hang");
        let self_exe = root.join("apollo");
        executable(&self_exe);
        let bin = bin_dir(&root, "bin");
        script(&bin.join("herdr"), "exec /bin/sleep 30");
        let started = std::time::Instant::now();
        assert_eq!(
            super::find_herdr_on_path(&path_of(&[&bin]), &self_exe),
            None
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(root);
    }

    /// The version check runs once per path and mtime.
    #[cfg(unix)]
    #[test]
    fn version_check_is_cached_per_path_and_mtime() {
        let root = temp_root("cache");
        let herdr = bin_dir(&root, "bin").join("herdr");
        let runs = root.join("runs");
        script(
            &herdr,
            &format!("echo run >> '{}'\necho 'herdr 0.9.5'", runs.display()),
        );
        let run_count = || {
            std::fs::read_to_string(&runs)
                .unwrap_or_default()
                .lines()
                .count()
        };
        assert!(super::reports_herdr_version(&herdr));
        assert!(super::reports_herdr_version(&herdr));
        assert_eq!(run_count(), 1);
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&herdr)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(super::reports_herdr_version(&herdr));
        assert_eq!(run_count(), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    /// Executability follows access(X_OK): mode 0601 is executable only for
    /// others, so its owner cannot run it.
    #[cfg(unix)]
    #[test]
    fn herdr_the_user_cannot_execute_is_skipped() {
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return; // root passes access(X_OK) for any x bit
        }
        use std::os::unix::fs::PermissionsExt;
        let root = temp_root("mode0601");
        let self_exe = root.join("apollo");
        executable(&self_exe);
        let bin = bin_dir(&root, "bin");
        executable(&bin.join("herdr"));
        std::fs::set_permissions(bin.join("herdr"), std::fs::Permissions::from_mode(0o601))
            .unwrap();
        assert!(!super::is_executable_file(&bin.join("herdr")));
        assert!(super::is_executable_file(&self_exe));
        assert_eq!(
            super::find_herdr_on_path(&path_of(&[&bin]), &self_exe),
            None
        );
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
            // `-h` is the option's value here, so stock herdr would hand off.
            (
                "server live-handoff --expected-version -h",
                "apollo is a herdr client; run `herdr server live-handoff` instead",
            ),
            // No help in stock: herdr would run the import, so apollo refuses.
            (
                "server --handoff-import --help",
                "apollo is a herdr client; run `herdr server --handoff-import` instead",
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
            "server live-handoff --help",
            "server live-handoff -h",
            "server live-handoff help",
            "server live-handoff --expected-protocol 22 --help",
            "server live-handoff --bogus",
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
