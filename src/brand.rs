//! Apollo brand identity: the name and version shown by `apollo --version`,
//! and non-executing file checks for Apollo companions and stock remote seeds.

mod companion;
pub(crate) use companion::sibling_server;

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

pub const IS_APOLLO_SERVER: bool = str_eq(env!("CARGO_BIN_NAME"), "apollo-server");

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
pub const APOLLO_VERSION: &str = "0.1.1";

/// The apollo marker, stored XOR-masked so the plain bytes are in no build;
/// only the two branded binaries carry them, in [`APOLLO_MARKER_IN_BINARY`].
const MASKED_MARKER: [u8; 40] = [
    0xc4, 0xd5, 0xca, 0xc9, 0xc9, 0xca, 0x88, 0xc6, 0xc9, 0xcc, 0xc0, 0xcb, 0xd1, 0x88, 0xc7, 0xcc,
    0xcb, 0xc4, 0xd7, 0xdc, 0x88, 0xc8, 0xc4, 0xd7, 0xce, 0xc0, 0xd7, 0x8a, 0x97, 0xc0, 0x9c, 0xc7,
    0x91, 0x94, 0xc6, 0x92, 0xc1, 0x95, 0x90, 0xc4,
];
const MARKER_MASK: u8 = 0xa5;

const fn unmask_marker(masked: [u8; 40]) -> [u8; 40] {
    let mut plain = masked;
    let mut index = 0;
    while index < plain.len() {
        plain[index] ^= MARKER_MASK;
        index += 1;
    }
    plain
}

/// The marker bytes in branded binaries; zeros in stock herdr.
#[used]
static APOLLO_MARKER_IN_BINARY: [u8; 40] = if IS_APOLLO || IS_APOLLO_SERVER {
    unmask_marker(MASKED_MARKER)
} else {
    [0; 40]
};

/// The marker bytes that identify an apollo build. Built at run time so the
/// plain bytes never appear in a binary that only scans for them.
pub fn apollo_marker() -> Vec<u8> {
    std::hint::black_box(MASKED_MARKER)
        .iter()
        .map(|byte| byte ^ MARKER_MASK)
        .collect()
}

const SCAN_CHUNK: usize = 64 * 1024;

/// Largest file apollo scans for its marker; a herdr build is far smaller.
/// A bigger file is refused as a seed or override instead of read to EOF.
pub const MAX_SCANNED_BINARY_BYTES: u64 = 512 * 1024 * 1024;

/// True when the file holds the apollo marker anywhere. Streams the file in
/// chunks, so a large binary is never loaded whole.
pub fn contains_apollo_marker(path: &Path) -> io::Result<bool> {
    scan_binary(path, &apollo_marker(), None)
}

/// Find `prefix` in bounded, overlapping windows. With an expected record,
/// require exactly one prefix, followed by the entire expected value and NUL.
fn scan_binary(path: &Path, prefix: &[u8], record: Option<&[u8]>) -> io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("larger than {MAX_SCANNED_BINARY_BYTES} bytes"),
        )
    };
    if file.metadata()?.len() > MAX_SCANNED_BINARY_BYTES {
        return Err(too_large());
    }
    let prefix = std::str::from_utf8(prefix).map_err(io::Error::other)?;
    let pattern = regex::bytes::Regex::new(&regex::escape(prefix)).map_err(io::Error::other)?;
    let overlap = record.map_or(prefix.len(), <[u8]>::len) - 1;
    let mut buffer = vec![0_u8; SCAN_CHUNK + overlap];
    let mut kept = 0;
    let mut total = 0;
    let mut found = false;
    loop {
        let read = file.read(&mut buffer[kept..])?;
        total += read as u64;
        if total > MAX_SCANNED_BINARY_BYTES {
            return Err(too_large());
        }
        let end = kept + read;
        let consume = if read == 0 {
            end
        } else {
            end.saturating_sub(overlap)
        };
        for hit in pattern
            .find_iter(&buffer[..end])
            .take_while(|hit| hit.start() < consume)
        {
            let Some(record) = record else {
                return Ok(true);
            };
            if found || !buffer[hit.start()..end].starts_with(record) {
                return Ok(false);
            }
            found = true;
        }
        if read == 0 {
            return Ok(found);
        }
        buffer.copy_within(consume..end, 0);
        kept = end - consume;
    }
}

/// True when both files hold the same bytes, compared in chunks.
pub fn files_have_equal_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    if std::fs::metadata(a)?.len() != std::fs::metadata(b)?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    let (mut chunk_a, mut chunk_b) = (vec![0_u8; SCAN_CHUNK], vec![0_u8; SCAN_CHUNK]);
    loop {
        let read_a = read_full(&mut a, &mut chunk_a)?;
        let read_b = read_full(&mut b, &mut chunk_b)?;
        if read_a != read_b || chunk_a[..read_a] != chunk_b[..read_b] {
            return Ok(false);
        }
        if read_a == 0 {
            return Ok(true);
        }
    }
}

fn read_full(file: &mut std::fs::File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

/// The exact `--version` line as one literal in the apollo binary, framed
/// as `\0APOLLO_IDENTITY=<line>\0`, so a release check can read the identity
/// of a build it cannot run (a cross-built arm64 binary) and compare it whole.
/// build.rs forms the herdr part from the same channel and build id as
/// `build_info::version()`, preview builds included.
#[used]
static APOLLO_IDENTITY: &str = if IS_APOLLO || IS_APOLLO_SERVER {
    concat!(
        "\0APOLLO_IDENTITY=",
        env!("CARGO_BIN_NAME"),
        " ",
        "0.1.1",
        " (herdr ",
        env!("APOLLO_IDENTITY_HERDR"),
        " ",
        env!("APOLLO_BUILD_COMMIT"),
        ")\0"
    )
} else {
    // The herdr bin carries no apollo identity.
    ""
};

/// `apollo <version> (herdr <base version> <build commit>)`.
pub fn version_line() -> String {
    // Live references keep the marker and identity through dead-stripping.
    std::hint::black_box(&APOLLO_MARKER_IN_BINARY);
    std::hint::black_box(&APOLLO_IDENTITY);
    format!(
        "{} {APOLLO_VERSION} (herdr {} {})",
        env!("CARGO_BIN_NAME"),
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
    version_line_of(program)
        .is_some_and(|line| line.starts_with("apollo ") || line.starts_with("apollo-server "))
}

/// The first line `<program> --version` prints, if it runs.
pub fn reported_version_line(program: &Path) -> Option<String> {
    version_line_of(program)
}

/// What a cached `--version` answer belongs to: the file behind the path
/// (canonical path, device and inode on unix), its size and its mtime.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ProbeKey {
    path: PathBuf,
    id: Option<(u64, u64)>,
    len: Option<u64>,
    modified: Option<SystemTime>,
}

fn probe_key(program: &Path) -> ProbeKey {
    let path = program
        .canonicalize()
        .unwrap_or_else(|_| program.to_path_buf());
    let metadata = std::fs::metadata(&path).ok();
    ProbeKey {
        id: file_id(&path),
        len: metadata.as_ref().map(std::fs::Metadata::len),
        modified: metadata.and_then(|meta| meta.modified().ok()),
        path,
    }
}

/// The first `--version` line of `program`, cached per [`ProbeKey`].
fn version_line_of(program: &Path) -> Option<String> {
    type Cache = HashMap<ProbeKey, Option<String>>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let key = probe_key(program);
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
    let started = std::time::Instant::now();
    let output = reader
        .ok()
        .and_then(|_| receiver.recv_timeout(VERSION_PROBE_TIMEOUT).ok());
    // Its exit status, if it exits by itself within the probe timeout (its
    // stdout can close a moment before it exits).
    let mut exited_ok = false;
    while output.is_some() && started.elapsed() < VERSION_PROBE_TIMEOUT {
        match child.try_wait() {
            Ok(Some(status)) => {
                exited_ok = status.success();
                break;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(5)),
            Err(_) => break,
        }
    }
    stop_probe(&mut child);
    let output = String::from_utf8(output?).ok()?;
    // A real herdr prints exactly one line and exits 0; anything else is no
    // version answer at all.
    let mut lines = output.lines();
    let line = lines.next()?.to_string();
    (exited_ok && lines.next().is_none()).then_some(line)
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
    /// The embedded identity is exactly the stable `--version` line, so a
    /// cross-built binary's identity can be checked without running it; and
    /// its version literal must follow APOLLO_VERSION.
    #[test]
    fn embedded_identity_is_the_version_line() {
        if !(super::IS_APOLLO || super::IS_APOLLO_SERVER) {
            assert_eq!(super::APOLLO_IDENTITY, "");
            return;
        }
        let identity = super::APOLLO_IDENTITY;
        let line = identity
            .strip_prefix("\0APOLLO_IDENTITY=")
            .and_then(|rest| rest.strip_suffix('\0'))
            .expect("framed identity");
        // Every channel: the identity is the line `--version` prints.
        assert_eq!(line, super::version_line());
        assert!(line.starts_with(&format!(
            "{} {} (herdr ",
            env!("CARGO_BIN_NAME"),
            super::APOLLO_VERSION
        )));
    }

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

    /// Only a sole `herdr <version>` line with exit 0 is a herdr answer.
    #[cfg(unix)]
    #[test]
    fn version_answer_must_be_one_line_and_exit_zero() {
        let root = temp_root("strict");
        for (name, body, herdr) in [
            ("ok", "echo 'herdr 0.9.5'", true),
            ("extra", "echo 'herdr 0.9.5'; echo more", false),
            ("fails", "echo 'herdr 0.9.5'; exit 3", false),
        ] {
            let program = bin_dir(&root, name).join("herdr");
            script(&program, body);
            assert_eq!(super::reports_herdr_version(&program), herdr, "{name}");
        }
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

    /// The cache follows the file, not the name: a PATH symlink moved to a
    /// different file with the same mtime is probed again.
    #[cfg(unix)]
    #[test]
    fn version_cache_reprobes_a_retargeted_symlink_with_the_same_mtime() {
        let root = temp_root("retarget");
        // Same size and mtime, so only the file identity tells them apart.
        let apollo_body = "echo 'apollo 0.1.0 (herdr 0.9.5 abc1234)'";
        let herdr_body = format!(
            "{:<width$}",
            "echo 'herdr 0.9.5'",
            width = apollo_body.len()
        );
        let herdr = root.join("herdr-real");
        script(&herdr, &herdr_body);
        let apollo = root.join("apollo-copy");
        script(&apollo, apollo_body);
        assert_eq!(
            std::fs::metadata(&herdr).unwrap().len(),
            std::fs::metadata(&apollo).unwrap().len()
        );
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for file in [&herdr, &apollo] {
            std::fs::File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
        let link = bin_dir(&root, "bin").join("herdr");
        std::os::unix::fs::symlink(&herdr, &link).unwrap();
        assert!(super::reports_herdr_version(&link));
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&apollo, &link).unwrap();
        assert!(!super::reports_herdr_version(&link));
        assert!(super::reports_apollo_version(&link));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn companion_selection_validates_file_data_not_invocation() {
        if !super::IS_APOLLO {
            return;
        }
        use std::io::Read;
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = temp_root("companion-selection");
        let real_dir = bin_dir(&root, "real");
        let client = real_dir.join("apollo");
        let sibling = real_dir.join("apollo-server");
        let alias = root.join("launcher");
        script(&client, "exit 1");
        symlink(&client, &alias).unwrap();
        script(&root.join("apollo-server"), "exit 1");
        assert_eq!(super::sibling_server(&alias).unwrap(), None);
        let mut header = vec![0; 4096];
        std::fs::File::open(std::env::current_exe().unwrap())
            .unwrap()
            .read_exact(&mut header)
            .unwrap();
        let record = super::APOLLO_IDENTITY.replacen("=apollo ", "=apollo-server ", 1);
        let mut body = header.clone();
        body.resize(super::SCAN_CHUNK - 3, 0x7f);
        body.extend_from_slice(record.as_bytes());
        std::fs::write(&sibling, &body).unwrap();
        std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            super::sibling_server(&alias).unwrap(),
            Some(sibling.canonicalize().unwrap())
        );
        std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o644)).unwrap();
        let rejected = || {
            let err = super::sibling_server(&alias).unwrap_err();
            assert!(
                err.to_string().contains("invalid apollo-server companion"),
                "{err}"
            );
        };
        rejected();
        std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o755)).unwrap();
        for invalid in [
            super::APOLLO_IDENTITY.to_string(),
            record.replacen(super::APOLLO_VERSION, "9.9.9", 1),
            record.replacen(env!("APOLLO_BUILD_COMMIT"), "other-build", 1),
            record.trim_end_matches('\0').to_string(),
            format!("{record}{record}"),
            format!("{record}\0APOLLO_IDENTITY=truncated"),
        ] {
            std::fs::write(&sibling, [header.as_slice(), invalid.as_bytes()].concat()).unwrap();
            let error = super::sibling_server(&alias).unwrap_err().to_string();
            let expected = super::version_line().replacen("apollo ", "apollo-server ", 1);
            assert!(error.contains(&expected), "{error}");
            assert!(!error.contains('\0'), "{error:?}");
        }
        // Valid Mach-O magic with an unsupported CPU cannot match any local target.
        std::fs::write(
            &sibling,
            [&b"\xcf\xfa\xed\xfe\0\0\0\0"[..], record.as_bytes()].concat(),
        )
        .unwrap();
        rejected();
        let file = std::fs::File::create(&sibling).unwrap();
        use std::io::Write;
        (&file).write_all(&body).unwrap();
        file.set_len(super::MAX_SCANNED_BINARY_BYTES + 1).unwrap();
        drop(file);
        rejected();
        std::fs::remove_file(&sibling).unwrap();
        for target in [&client, &root.join("dangling")] {
            symlink(target, &sibling).unwrap();
            rejected();
            std::fs::remove_file(&sibling).unwrap();
        }
        std::fs::hard_link(&client, &sibling).unwrap();
        rejected();
        std::fs::remove_file(&sibling).unwrap();
        std::fs::copy(&client, &sibling).unwrap();
        rejected();
        std::fs::remove_file(&sibling).unwrap();
        std::fs::create_dir(&sibling).unwrap();
        rejected();
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The marker is found by a streaming scan, also across chunk edges.
    #[test]
    fn apollo_marker_is_found_by_streaming_scan() {
        let root = temp_root("marker");
        let marker = super::apollo_marker();
        assert!(marker.len() >= 16);
        for offset in [0, 65_536 - marker.len() / 2, 65_536, 200_000] {
            let mut bytes = vec![b'x'; offset];
            bytes.extend_from_slice(&marker);
            bytes.extend_from_slice(&[b'y'; 1000]);
            std::fs::write(root.join("with"), &bytes).unwrap();
            assert!(
                super::contains_apollo_marker(&root.join("with")).unwrap(),
                "{offset}"
            );
        }
        let mut cut = vec![b'x'; 70_000];
        cut.extend_from_slice(&marker[..marker.len() - 1]);
        std::fs::write(root.join("cut"), &cut).unwrap();
        assert!(!super::contains_apollo_marker(&root.join("cut")).unwrap());
        assert!(super::contains_apollo_marker(&root.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Both branded roles are ineligible remote overrides, even when renamed.
    #[test]
    fn only_branded_binaries_carry_the_marker() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(
            super::contains_apollo_marker(&exe).unwrap(),
            super::IS_APOLLO || super::IS_APOLLO_SERVER
        );
    }

    #[test]
    fn files_with_equal_bytes() {
        let root = temp_root("equal");
        let big: Vec<u8> = (0..200_000_u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(root.join("a"), &big).unwrap();
        std::fs::write(root.join("b"), &big).unwrap();
        let mut changed = big.clone();
        changed[150_000] ^= 1;
        std::fs::write(root.join("c"), &changed).unwrap();
        std::fs::write(root.join("d"), &big[..1000]).unwrap();
        assert!(super::files_have_equal_bytes(&root.join("a"), &root.join("b")).unwrap());
        assert!(!super::files_have_equal_bytes(&root.join("a"), &root.join("c")).unwrap());
        assert!(!super::files_have_equal_bytes(&root.join("a"), &root.join("d")).unwrap());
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
            "{} {} (herdr {} ",
            env!("CARGO_BIN_NAME"),
            super::APOLLO_VERSION,
            crate::build_info::version()
        );
        assert!(line.starts_with(&base), "{line}");
        let commit = line[base.len()..].strip_suffix(')').expect("closing paren");
        assert_eq!(commit, env!("APOLLO_BUILD_COMMIT"));
    }
}
