//! One guard (spec-b5 "Trust model and one guard"): apollo never reads,
//! runs, writes, renames over, deletes, binds or connects to a herdr object.
// Later B5 tasks route every remote and SSH path through `refuse`; until then
// only the tests call it.
#![cfg_attr(any(not(test), not(unix)), allow(dead_code))]

use std::io;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

/// What apollo is about to do with a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Read,
    Execute,
    Write,
    RenameInto,
    Delete,
    Bind,
    Connect,
}

pub(crate) const ALL_OPS: [Op; 7] = [
    Op::Read,
    Op::Execute,
    Op::Write,
    Op::RenameInto,
    Op::Delete,
    Op::Bind,
    Op::Connect,
];

/// herdr's install locations outside PATH and HOME (Homebrew, /usr/local).
pub(crate) const KNOWN_EXES: &[&str] = &[
    "/opt/homebrew/bin/herdr",
    "/usr/local/bin/herdr",
    "/home/linuxbrew/.linuxbrew/bin/herdr",
];

/// Errors when `op` on `path` would reach a herdr object: herdr's roots (via
/// B1's rule: links, missing leaves, unresolvable paths), its executables, its
/// temp entries and sockets (by inode, so hard links count), or herdr's
/// config file for anything but `Read`. The one exception: `Connect` to the
/// user's own `SSH_AUTH_SOCK`, wherever it lives.
#[cfg(unix)]
pub(crate) fn refuse(path: &Path, op: Op) -> io::Result<()> {
    if op == Op::Connect && same_file(path, &agent_sock()) {
        return Ok(());
    }
    if same_file(path, &crate::config::base_config_path()) {
        return if op == Op::Read {
            Ok(())
        } else {
            Err(refused(path))
        };
    }
    crate::config::refuse_stock_target(path)?;
    let Some(id) = file_id(path) else {
        return Ok(());
    };
    if known_objects()
        .iter()
        .filter_map(|object| file_id(object))
        .any(|object| object == id)
    {
        return Err(refused(path));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn refuse(_path: &Path, _op: Op) -> io::Result<()> {
    Ok(())
}

/// The same object: equal dev and inode, or, when either is missing, equal
/// resolved paths. A failure (empty path, link loop) is never "the same".
#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    if a.as_os_str().is_empty() || b.as_os_str().is_empty() {
        return false;
    }
    if let (Some(a), Some(b)) = (file_id(a), file_id(b)) {
        return a == b;
    }
    match (
        crate::config::resolve_path(a, 0),
        crate::config::resolve_path(b, 0),
    ) {
        (Some((a, _)), Some((b, _))) => a == b,
        _ => false,
    }
}

#[cfg(unix)]
fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

#[cfg(unix)]
fn agent_sock() -> PathBuf {
    std::env::var_os("SSH_AUTH_SOCK")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Every place a herdr binary may be: each PATH dir, `~/.local/bin`, and the
/// known install locations.
#[cfg(unix)]
pub(crate) fn herdr_executables() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let brew = brew_root();
    std::env::split_paths(&path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join("herdr"))
        .chain(std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/bin/herdr")))
        .chain(
            KNOWN_EXES
                .iter()
                .map(|exe| brew.join(exe.trim_start_matches('/'))),
        )
        .collect()
}

#[cfg(unix)]
fn brew_root() -> PathBuf {
    // shortcut: debug-only test prefix, so tests can plant an off-PATH
    // Homebrew herdr without touching /opt; release builds always use `/`.
    #[cfg(debug_assertions)]
    if let Some(prefix) = std::env::var_os("APOLLO_TEST_BREW_PREFIX") {
        return PathBuf::from(prefix);
    }
    PathBuf::from("/")
}

/// herdr's executables, its `herdr-` temp entries, and every socket under
/// each stock root (full walk, dotfiles included, inner links not followed).
#[cfg(unix)]
fn known_objects() -> Vec<PathBuf> {
    let mut objects = herdr_executables();
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        objects.extend(
            entries
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("herdr-"))
                .map(|entry| entry.path()),
        );
    }
    // shortcut: no cache; every call walks herdr's roots in full.
    for root in crate::config::stock_roots() {
        sockets(&root, &mut objects);
    }
    objects
}

#[cfg(unix)]
fn sockets(dir: &Path, out: &mut Vec<PathBuf>) {
    use std::os::unix::fs::FileTypeExt;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_socket() {
            out.push(path);
        } else if meta.is_dir() {
            sockets(&path, out);
        }
    }
}

#[cfg(unix)]
fn refused(path: &Path) -> io::Error {
    io::Error::other(format!("{} is a herdr object; refusing", path.display()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::config::TestEnv;
    use sha2::{Digest, Sha256};
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::fs::{symlink, FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::UnixListener;

    /// A fake HOME holding herdr's objects, under a root this test created
    /// exclusively. Env restored, listeners closed and the root removed on drop.
    struct Fixture {
        root: PathBuf,
        home: PathBuf,
        tmp: PathBuf,
        brew_herdr: PathBuf,
        listeners: Vec<(PathBuf, UnixListener)>,
        _env: TestEnv,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl Fixture {
        fn new() -> Self {
            use std::hash::{BuildHasher, Hasher};
            let lock = crate::config::test_config_env_lock()
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let suffix = std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish();
            // /tmp keeps socket paths short.
            let root = PathBuf::from(format!("/tmp/fgd-{}-{suffix:016x}", std::process::id()));
            fs::create_dir(&root).expect("fresh fixture root");
            let home = root.join("home");
            let tmp = root.join("tmp");
            let brew = root.join("brew");
            let env = TestEnv::set(&[
                ("HOME", Some(home.as_os_str())),
                ("XDG_CONFIG_HOME", None),
                ("XDG_STATE_HOME", None),
                ("TMPDIR", Some(tmp.as_os_str())),
                ("APOLLO_TEST_BREW_PREFIX", Some(brew.as_os_str())),
                ("PATH", Some(OsStr::new("/usr/bin:/bin"))),
                (crate::config::BASE_CONFIG_PATH_ENV_VAR, None),
                (crate::config::CONFIG_PATH_ENV_VAR, None),
                ("SSH_AUTH_SOCK", None),
            ]);
            let mut fixture = Self {
                brew_herdr: brew.join("opt/homebrew/bin/herdr"),
                root,
                home,
                tmp,
                listeners: Vec::new(),
                _env: env,
                _lock: lock,
            };
            let config = fixture.home.join(".config/herdr");
            fs::create_dir_all(&config).unwrap();
            fs::write(config.join("config.toml"), "theme = \"herdr\"\n").unwrap();
            fs::write(config.join("endpoints.json"), "{}\n").unwrap();
            fs::create_dir_all(fixture.home.join(".local/state/herdr/sessions/w")).unwrap();
            fs::create_dir_all(&fixture.tmp).unwrap();
            fs::create_dir_all(fixture.root.join("a")).unwrap();
            fixture.listen(config.join("herdr.sock"));
            fixture.listen(fixture.home.join(".local/state/herdr/sessions/w/s.sock"));
            fixture.listen(fixture.tmp.join("herdr-r-1-x.sock"));
            let local_herdr = fixture.home.join(".local/bin/herdr");
            fixture.recording_herdr(&local_herdr);
            let brew_herdr = fixture.brew_herdr.clone();
            fixture.recording_herdr(&brew_herdr);
            fixture
        }

        fn listen(&mut self, path: PathBuf) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let listener = UnixListener::bind(&path).unwrap();
            listener.set_nonblocking(true).unwrap();
            self.listeners.push((path, listener));
        }

        fn recording_herdr(&self, path: &Path) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let calls = self.root.join("herdr-calls");
            fs::write(
                path,
                format!("#!/bin/sh\necho \"$@\" >> '{}'\n", calls.display()),
            )
            .unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn local_herdr(&self) -> PathBuf {
            self.home.join(".local/bin/herdr")
        }

        fn t(&self, rel: &str) -> PathBuf {
            self.root.join(rel)
        }

        /// Every path, type, inode, mode, size and content hash in herdr's tree.
        fn snapshot(&self) -> Vec<(PathBuf, u32, u64, String)> {
            let mut out = Vec::new();
            let mut stack = vec![
                self.home.join(".config/herdr"),
                self.home.join(".local/state/herdr"),
                self.home.join(".local/bin"),
                self.brew_herdr.parent().unwrap().to_path_buf(),
            ];
            for entry in fs::read_dir(&self.tmp).unwrap() {
                let path = entry.unwrap().path();
                if path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("herdr")
                {
                    stack.push(path);
                }
            }
            while let Some(path) = stack.pop() {
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                let digest = if meta.is_file() {
                    format!("{:x}", Sha256::digest(fs::read(&path).unwrap()))
                } else {
                    if meta.is_dir() {
                        for entry in fs::read_dir(&path).unwrap() {
                            stack.push(entry.unwrap().path());
                        }
                    }
                    String::new()
                };
                out.push((path, meta.mode(), meta.ino(), digest));
            }
            out.sort();
            out
        }

        fn assert_untouched(&self, before: &[(PathBuf, u32, u64, String)]) {
            assert_eq!(self.snapshot(), before, "herdr's tree changed");
            let calls = fs::read_to_string(self.root.join("herdr-calls")).unwrap_or_default();
            assert!(calls.is_empty(), "herdr ran: {calls}");
            for (path, listener) in &self.listeners {
                let accepted = listener.accept();
                assert!(
                    matches!(&accepted, Err(err) if err.kind() == io::ErrorKind::WouldBlock),
                    "{} saw a connection: {accepted:?}",
                    path.display()
                );
            }
        }

        fn assert_refused(&self, path: &Path) {
            let before = self.snapshot();
            for op in ALL_OPS {
                let err = refuse(path, op).expect_err(&format!("{op:?} {}", path.display()));
                assert!(err.to_string().contains("refusing"), "{op:?}: {err}");
            }
            self.assert_untouched(&before);
        }

        fn assert_allowed(&self, path: &Path, ops: &[Op]) {
            for op in ops {
                refuse(path, *op).unwrap_or_else(|err| panic!("{op:?} {}: {err}", path.display()));
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.listeners.clear();
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn set_base(path: &Path) -> TestEnv {
        TestEnv::set(&[(
            crate::config::BASE_CONFIG_PATH_ENV_VAR,
            Some(path.as_os_str()),
        )])
    }

    #[test]
    fn symlink_to_herdr_exe() {
        let fx = Fixture::new();
        let link = fx.t("a/apollo");
        symlink(fx.local_herdr(), &link).unwrap();
        fx.assert_refused(&link);
    }

    #[test]
    fn hard_link_to_herdr_exe() {
        let fx = Fixture::new();
        let link = fx.t("a/apollo");
        fs::hard_link(fx.local_herdr(), &link).unwrap();
        fx.assert_refused(&link);
    }

    #[test]
    fn off_path_homebrew_hard_link() {
        let fx = Fixture::new();
        let link = fx.t("a/apollo");
        fs::hard_link(&fx.brew_herdr, &link).unwrap();
        fx.assert_refused(&link);
    }

    #[test]
    fn linked_ancestor() {
        let fx = Fixture::new();
        symlink(fx.home.join(".config/herdr"), fx.home.join("x")).unwrap();
        fx.assert_refused(&fx.home.join("x/endpoints.json"));
    }

    #[test]
    fn missing_leaf_under_linked_ancestor() {
        let fx = Fixture::new();
        symlink(fx.home.join(".config/herdr"), fx.home.join("x")).unwrap();
        fx.assert_refused(&fx.home.join("x/new/leaf"));
    }

    #[test]
    fn linked_ssh_metadata() {
        let fx = Fixture::new();
        let herdr = fx.home.join(".local/state/herdr/client/ssh-metadata");
        fs::create_dir_all(&herdr).unwrap();
        fs::write(herdr.join("p.json"), "{}\n").unwrap();
        let own = crate::config::state_dir().join("client/ssh-metadata");
        assert!(own.starts_with(&fx.home), "{}", own.display());
        fs::create_dir_all(own.parent().unwrap()).unwrap();
        symlink(&herdr, &own).unwrap();
        fx.assert_refused(&own);
        fx.assert_refused(&own.join("p.json"));
        fx.assert_refused(&own.join("new.json"));
    }

    #[test]
    fn hard_linked_herdr_bridge() {
        let fx = Fixture::new();
        let link = fx.t("a/b.sock");
        fs::hard_link(fx.tmp.join("herdr-r-1-x.sock"), &link).unwrap();
        fx.assert_refused(&link);
    }

    #[test]
    fn hard_linked_stock_socket_other_name() {
        let fx = Fixture::new();
        let link = fx.t("a/zzz.sock");
        fs::hard_link(fx.home.join(".local/state/herdr/sessions/w/s.sock"), &link).unwrap();
        let before = fx.snapshot();
        assert!(refuse(&link, Op::Connect).is_err());
        fx.assert_untouched(&before);
        fx.assert_refused(&link);
    }

    #[test]
    fn herdr_owned_local_bin() {
        let fx = Fixture::new();
        let local_bin = fx.home.join(".local/bin");
        let herdr_bin = fx.home.join(".local/state/herdr/bin");
        fs::rename(&local_bin, &herdr_bin).unwrap();
        symlink(&herdr_bin, &local_bin).unwrap();
        fx.assert_refused(&local_bin.join("apollo"));
    }

    #[test]
    fn allows_plain_apollo_path() {
        let fx = Fixture::new();
        let apollo = fx.home.join(".local/bin/apollo");
        fs::write(&apollo, "#!/bin/sh\n").unwrap();
        fx.assert_allowed(&apollo, &ALL_OPS);
    }

    #[test]
    fn external_base_read_only() {
        let fx = Fixture::new();
        let base = fx.t("ext/base.toml");
        fs::create_dir(fx.t("ext")).unwrap();
        fs::write(&base, "theme = \"x\"\n").unwrap();
        let _base = set_base(&base);
        assert_eq!(crate::config::base_config_path(), base);
        let soft = fx.t("a/soft.toml");
        let hard = fx.t("a/hard.toml");
        symlink(&base, &soft).unwrap();
        fs::hard_link(&base, &hard).unwrap();

        for path in [&base, &soft, &hard] {
            fx.assert_allowed(path, &[Op::Read]);
            for op in [Op::Write, Op::RenameInto, Op::Delete] {
                let err = refuse(path, op).expect_err(&format!("{op:?} {}", path.display()));
                assert!(err.to_string().contains("refusing"), "{err}");
            }
        }
    }

    #[test]
    fn missing_base_write_refused() {
        let fx = Fixture::new();
        fs::create_dir(fx.t("ext")).unwrap();
        let base = fx.t("ext/missing.toml");
        let _base = set_base(&base);
        symlink(fx.t("ext"), fx.t("alias")).unwrap();

        for path in [base.clone(), fx.t("alias/missing.toml")] {
            assert!(refuse(&path, Op::Write).is_err(), "{}", path.display());
        }
        fx.assert_allowed(&fx.t("ext/other.toml"), &[Op::Write]);
    }

    #[test]
    fn failed_resolution_never_same() {
        let fx = Fixture::new();
        let base = fx.t("nodir/sub/base.toml");
        let _base = set_base(&base);
        fx.assert_allowed(&fx.t("a/p.toml"), &[Op::Write]);

        let looped = fx.t("a/loop");
        symlink(&looped, &looped).unwrap();
        let err = refuse(&looped, Op::Write).unwrap_err();
        assert!(err.to_string().contains("herdr's own directory"), "{err}");

        // A base that cannot be resolved either is still not "the same".
        let base_loop = fx.t("a/base-loop");
        symlink(&base_loop, &base_loop).unwrap();
        let _base = set_base(&base_loop);
        let err = refuse(&looped, Op::Read).unwrap_err();
        assert!(err.to_string().contains("herdr's own directory"), "{err}");
    }

    #[test]
    fn agent_exception() {
        let mut fx = Fixture::new();
        let agent = fx.home.join(".config/herdr/agent.sock");
        fx.listen(agent.clone());
        let _agent = TestEnv::set(&[("SSH_AUTH_SOCK", Some(agent.as_os_str()))]);
        let before = fx.snapshot();

        fx.assert_allowed(&agent, &[Op::Connect]);
        assert!(refuse(&agent, Op::Bind).is_err());
        assert!(refuse(&fx.home.join(".config/herdr/herdr.sock"), Op::Connect).is_err());
        fx.assert_untouched(&before);
    }

    #[test]
    fn control_dir_ok() {
        let fx = Fixture::new();
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        fx.assert_allowed(&PathBuf::from(format!("/tmp/assh-{uid}/h")), &[Op::Connect]);
    }

    #[test]
    fn deep_hidden_socket_alias() {
        let mut fx = Fixture::new();
        let deep = fx.home.join(".local/state/herdr/.a/b/c/d/e/s.sock");
        fx.listen(deep.clone());
        assert!(fs::symlink_metadata(&deep).unwrap().file_type().is_socket());
        let alias = fx.t("q.sock");
        fs::hard_link(&deep, &alias).unwrap();
        let before = fx.snapshot();
        assert!(refuse(&alias, Op::Connect).is_err());
        fx.assert_untouched(&before);
    }
}
