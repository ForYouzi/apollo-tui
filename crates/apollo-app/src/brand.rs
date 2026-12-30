//! Apollo brand identity: the name and version shown by `apollo --version`,
//! and non-executing file checks for the Apollo server companion.

mod companion;
pub(crate) use companion::sibling_server;

use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// True only in the `apollo` client binary; `apollo-server` is the runtime.
pub const IS_APOLLO: bool = str_eq(env!("CARGO_BIN_NAME"), "apollo");

/// The program that only serves. It goes when every window runs on apollo-core.
pub const IS_COMPANION: bool = str_eq(env!("CARGO_BIN_NAME"), "apollo-server");

/// Both programs hold Apollo's state.
pub const IS_APOLLO_SERVER: bool = true;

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

/// Apollo's version, from Cargo.toml.
pub const APOLLO_VERSION: &str = env!("CARGO_PKG_VERSION");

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

/// The marker bytes every Apollo binary carries.
#[used]
static APOLLO_MARKER_IN_BINARY: [u8; 40] = unmask_marker(MASKED_MARKER);

const SCAN_CHUNK: usize = 64 * 1024;

/// Largest file apollo scans for its marker; an Apollo build is far smaller.
/// A bigger file is refused as a seed or override instead of read to EOF.
pub const MAX_SCANNED_BINARY_BYTES: u64 = 512 * 1024 * 1024;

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

/// The exact `--version` line as one literal in the binary, framed as
/// `\0APOLLO_IDENTITY=<line>\0`, so a release check can read the identity of
/// a build it cannot run (a cross-built arm64 binary) and compare it whole.
#[used]
static APOLLO_IDENTITY: &str = concat!(
    "\0APOLLO_IDENTITY=",
    env!("CARGO_BIN_NAME"),
    " ",
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("APOLLO_BUILD_COMMIT"),
    ")\0"
);

/// `apollo <version> (<build commit>)`, or `apollo-server ...`.
pub fn version_line() -> String {
    // Live references keep the marker and identity through dead-stripping.
    std::hint::black_box(&APOLLO_MARKER_IN_BINARY);
    std::hint::black_box(&APOLLO_IDENTITY);
    format!(
        "{} {APOLLO_VERSION} ({})",
        env!("CARGO_BIN_NAME"),
        env!("APOLLO_BUILD_COMMIT")
    )
}

macro_rules! unix_install_command {
    () => {
        "curl -fsSL https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.sh | sh"
    };
}
macro_rules! windows_install_command {
    () => {
        "powershell -ExecutionPolicy Bypass -c \"irm https://raw.githubusercontent.com/ForYouzi/apollo-tui/master/install.ps1 | iex\""
    };
}
#[cfg(not(windows))]
macro_rules! install_command {
    () => {
        unix_install_command!()
    };
}
#[cfg(windows)]
macro_rules! install_command {
    () => {
        windows_install_command!()
    };
}

/// The one-line installers, for messages about another computer.
pub const UNIX_INSTALL_COMMAND: &str = unix_install_command!();
pub const WINDOWS_INSTALL_COMMAND: &str = windows_install_command!();

/// The installer of exactly this release, for a computer that must match this one.
/// The script comes from the same tag, so a later change cannot alter it.
pub fn pinned_install_command(windows: bool) -> String {
    let base = format!("https://raw.githubusercontent.com/ForYouzi/apollo-tui/v{APOLLO_VERSION}");
    if windows {
        format!(
            "powershell -ExecutionPolicy Bypass -c \"& ([scriptblock]::Create((irm {base}/install.ps1))) -Version {APOLLO_VERSION}\""
        )
    } else {
        format!("curl -fsSL {base}/install.sh | sh -s -- --version {APOLLO_VERSION}")
    }
}

/// This computer's one-line installer, shown wherever Apollo tells a user to
/// install it.
pub const INSTALL_COMMAND: &str = install_command!();

/// For an Intel Mac, instead of an installer. `install.sh` says the same there.
pub const LAST_FOR_INTEL_MACS: &str =
    "Apollo 0.5.8 is the last version for Intel Macs; there is no newer build for them.";

/// How to get a newer Apollo on a computer like this one.
pub const fn update_advice(os: &str, arch: &str) -> &'static str {
    if str_eq(os, "macos") && str_eq(arch, "x86_64") {
        LAST_FOR_INTEL_MACS
    } else {
        INSTALL_COMMAND
    }
}

/// Shown when apollo needs a server but no `apollo-server` sits next to it.
pub const NO_SERVER: &str = concat!(
    "apollo-server was not found next to apollo; reinstall Apollo with: ",
    install_command!()
);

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

/// The program that runs `<exe> server`: `apollo-server` runs itself; the
/// `apollo` client runs the validated `apollo-server` next to it, never itself.
pub fn server_exe_for_self(self_exe: PathBuf) -> io::Result<PathBuf> {
    if IS_COMPANION {
        return Ok(self_exe);
    }
    sibling_server(&self_exe)?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, NO_SERVER))
}

/// True for the error [`server_exe_for_self`] gives when no companion exists.
pub fn is_no_server(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound && error.to_string() == NO_SERVER
}

/// Why apollo refuses `args` (argv without the program name): apollo never
/// runs, replaces or hands off a server. Server client commands such as
/// `server stop` pass through. On core, `server` starts that.
pub fn server_refusal(args: &[String]) -> Option<&'static str> {
    refusal(args, crate::core::in_use())
}

fn refusal(args: &[String], on_core: bool) -> Option<&'static str> {
    if args.first().map(String::as_str) != Some("server") {
        return None;
    }
    if on_core {
        return match args.get(1).map(String::as_str) {
            Some("live-handoff" | "--handoff-import") => Some(
                "apollo has no server to hand off; programs run on in apollo-core, also over `apc server restart` and `apc update`",
            ),
            _ => None,
        };
    }
    match args.get(1).map(String::as_str) {
        None => Some("apollo starts apollo-server for you; run `apollo-server server` to start one by hand"),
        // Help and usage errors print usage and run nothing; only a form
        // that would start or replace a server is refused.
        Some("live-handoff") if !crate::cli::live_handoff_would_run(&args[2..]) => None,
        Some("live-handoff") => {
            Some("apollo does not hand off a server; run `apollo-server server` after stopping the old one")
        }
        Some("--handoff-import") => {
            Some("apollo does not import a server; only apollo-server does")
        }
        Some("--allow-unelevated-clients") if cfg!(windows) && args.len() == 2 => {
            Some("apollo does not run a server; run `apollo-server server --allow-unelevated-clients`")
        }
        Some(_) => None,
    }
}

/// apollo never updates itself; `update` and `channel set` print the installer,
/// or that this computer gets no newer version.
pub fn update_notice(args: &[String]) -> Option<&'static str> {
    match (
        args.first().map(String::as_str),
        args.get(1).map(String::as_str),
    ) {
        (Some("update"), _) | (Some("channel"), Some("set")) => {
            Some(update_advice(std::env::consts::OS, std::env::consts::ARCH))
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

/// Windows runs a file by its extension; only `.exe` files are executable here.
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
        let identity = super::APOLLO_IDENTITY;
        let line = identity
            .strip_prefix("\0APOLLO_IDENTITY=")
            .and_then(|rest| rest.strip_suffix('\0'))
            .expect("framed identity");
        // Every channel: the identity is the line `--version` prints.
        assert_eq!(line, super::version_line());
        assert_eq!(
            line,
            format!(
                "{} {} ({})",
                env!("CARGO_BIN_NAME"),
                super::APOLLO_VERSION,
                env!("APOLLO_BUILD_COMMIT")
            )
        );
        assert_eq!(super::APOLLO_VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[cfg(unix)]
    use std::path::{Path, PathBuf};

    /// A fresh temp dir holding a fake apollo (`self_exe`) for PATH lookups.
    #[cfg(unix)]
    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("apollo-brand-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// A shell script at `path` whose body runs for every invocation.
    #[cfg(unix)]
    fn script(path: &Path, body: &str) {
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    fn bin_dir(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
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

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn server_refusal_table() {
        let refused = [
            (
                "server",
                "apollo starts apollo-server for you; run `apollo-server server` to start one by hand",
            ),
            (
                "server live-handoff",
                "apollo does not hand off a server; run `apollo-server server` after stopping the old one",
            ),
            (
                "server live-handoff --expected-protocol 22",
                "apollo does not hand off a server; run `apollo-server server` after stopping the old one",
            ),
            // `-h` is the option's value here, so the form would hand off.
            (
                "server live-handoff --expected-version -h",
                "apollo does not hand off a server; run `apollo-server server` after stopping the old one",
            ),
            // No help for the import: it would run, so apollo refuses.
            (
                "server --handoff-import --help",
                "apollo does not import a server; only apollo-server does",
            ),
            (
                "server --handoff-import sock token",
                "apollo does not import a server; only apollo-server does",
            ),
        ];
        for (line, message) in refused {
            assert_eq!(super::refusal(&args(line), false), Some(message), "{line}");
        }
        assert_eq!(
            super::refusal(&args("server --allow-unelevated-clients"), false),
            cfg!(windows).then_some(
                "apollo does not run a server; run `apollo-server server --allow-unelevated-clients`"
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
            assert_eq!(super::refusal(&args(line), false), None, "{line}");
        }
    }

    #[test]
    fn on_core_only_a_handoff_is_refused() {
        for line in [
            "server",
            "server stop --all",
            "server help",
            "server --allow-unelevated-clients",
            "status",
        ] {
            assert_eq!(super::refusal(&args(line), true), None, "{line}");
        }
        for line in ["server live-handoff", "server --handoff-import sock token"] {
            assert!(super::refusal(&args(line), true).is_some(), "{line}");
        }
    }

    #[test]
    fn an_intel_mac_hears_that_there_is_no_newer_version() {
        assert_eq!(super::update_advice("macos", "x86_64"), super::LAST_FOR_INTEL_MACS);
        for (os, arch) in [("macos", "aarch64"), ("linux", "x86_64"), ("windows", "x86_64")] {
            assert_eq!(super::update_advice(os, arch), super::INSTALL_COMMAND, "{os} {arch}");
        }
        // The installer runs without Apollo, so it has the sentence of its own.
        let installer = include_str!("../../../install.sh").replace("{last}", "0.5.8");
        assert!(installer.contains(super::LAST_FOR_INTEL_MACS));
    }
}
