use std::collections::HashSet;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::CommandBuilder;

pub mod own_folders;

static PID_REGISTRY: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
static RUNTIME_DIR_REGISTRY: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
static INIT: Once = Once::new();
const WATCHDOG_SCAN_INTERVAL: Duration = Duration::from_secs(1);
const RUNTIME_OWNER_MARKER: &str = ".apollo-test-owner-pid";

pub fn isolate_apollo_test_process(command: &mut CommandBuilder) {
    command.env_remove("APOLLO_STARTUP_CWD");
    command.env_remove("APOLLO_SESSION");
}

pub fn register_spawned_apollo_pid(pid: Option<u32>) {
    let Some(pid) = pid else {
        return;
    };

    ensure_cleanup_hooks();
    let mut registry = pid_registry_lock();
    registry.insert(pid);
}

/// Asks a spawned apollo process to exit. portable-pty's `kill` sends SIGHUP,
/// which the server deliberately ignores.
pub fn stop_spawned_apollo(child: &mut (dyn portable_pty::Child + Send + Sync)) {
    match child.process_id() {
        Some(pid) => unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        },
        None => {
            let _ = child.kill();
        }
    }
}

pub fn unregister_spawned_apollo_pid(pid: Option<u32>) {
    let Some(pid) = pid else {
        return;
    };

    if let Some(registry) = PID_REGISTRY.get() {
        let mut guard = registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(&pid);
    }
}

pub fn register_runtime_dir(path: &Path) {
    ensure_cleanup_hooks();

    // A client can register the server's runtime again. Rewriting its marker
    // truncates it briefly, which lets the Linux watchdog mistake a live owner
    // for a dead one. Serialize first registration and never rewrite it.
    let mut runtime_dirs = runtime_dir_registry_lock();
    if runtime_dirs.contains(path) {
        return;
    }
    let result = fs::create_dir_all(path).and_then(|()| {
        fs::write(
            path.join(RUNTIME_OWNER_MARKER),
            std::process::id().to_string(),
        )
    });
    if result.is_ok() {
        runtime_dirs.insert(path.to_path_buf());
    }
    // The panic hook also locks the registry during cleanup.
    drop(runtime_dirs);
    result.expect("write test runtime owner before exposing it to the watchdog");
}

pub fn unregister_runtime_dir(path: &Path) {
    if let Some(registry) = RUNTIME_DIR_REGISTRY.get() {
        let mut guard = registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(path);
    }
}

pub fn cleanup_test_base(base: &Path) {
    let mut runtime_dirs: HashSet<PathBuf> = registered_runtime_dirs_snapshot()
        .into_iter()
        .filter(|dir| dir.starts_with(base))
        .collect();
    runtime_dirs.insert(base.join("runtime"));

    terminate_servers_for_runtime_dirs(&runtime_dirs);
    for runtime_dir in &runtime_dirs {
        own_folders::stop_cores(runtime_dir);
        unregister_runtime_dir(runtime_dir);
    }
    let _ = fs::remove_dir_all(base);
}

pub fn wait_for_socket(path: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.exists() && UnixStream::connect(path).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("socket did not appear at {}", path.display());
}

pub fn wait_until<F>(timeout: Duration, interval: Duration, mut predicate: F) -> bool
where
    F: FnMut() -> bool,
{
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        thread::sleep(interval);
    }
    predicate()
}

pub fn cleanup_registered_apollo_pids() {
    let pids: Vec<u32> = {
        let mut registry = pid_registry_lock();
        registry.drain().collect()
    };

    for pid in pids {
        terminate_pid(pid);
    }

    let runtime_dirs: HashSet<PathBuf> = {
        let mut runtime_dirs = runtime_dir_registry_lock();
        runtime_dirs.drain().collect()
    };

    terminate_servers_for_runtime_dirs(&runtime_dirs);
    for runtime_dir in &runtime_dirs {
        own_folders::stop_cores(runtime_dir);
    }
    let _ = cleanup_servers_with_missing_runtime_dir();
}

fn ensure_cleanup_hooks() {
    INIT.call_once(|| {
        let _ = cleanup_servers_with_missing_runtime_dir();
        start_global_watchdog();

        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic_info| {
            cleanup_registered_apollo_pids();
            previous_hook(panic_info);
        }));

        let _ = ctrlc::set_handler(|| {
            cleanup_registered_apollo_pids();
            std::process::exit(130);
        });

        unsafe {
            libc::atexit(run_atexit_cleanup);
        }
    });
}

fn pid_registry_lock() -> std::sync::MutexGuard<'static, HashSet<u32>> {
    PID_REGISTRY
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn runtime_dir_registry_lock() -> std::sync::MutexGuard<'static, HashSet<PathBuf>> {
    RUNTIME_DIR_REGISTRY
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn registered_runtime_dirs_snapshot() -> HashSet<PathBuf> {
    if let Some(runtime_dirs) = RUNTIME_DIR_REGISTRY.get() {
        runtime_dirs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    } else {
        HashSet::new()
    }
}

fn should_terminate_runtime_dir(
    runtime_dir: &Path,
    registered_runtime_dirs: &HashSet<PathBuf>,
) -> bool {
    if !registered_runtime_dirs.contains(runtime_dir) {
        return false;
    }

    if !runtime_dir.exists() {
        return true;
    }

    !runtime_dir_owner_alive(runtime_dir)
}

fn start_global_watchdog() {
    thread::spawn(|| loop {
        thread::sleep(WATCHDOG_SCAN_INTERVAL);

        if let Err(err) = cleanup_servers_with_missing_runtime_dir() {
            eprintln!("apollo test cleanup watchdog error: {err}");
        }
    });
}

fn cleanup_servers_with_missing_runtime_dir() -> std::io::Result<()> {
    let registered_runtime_dirs = registered_runtime_dirs_snapshot();
    if registered_runtime_dirs.is_empty() {
        return Ok(());
    }

    for pid in iter_worktree_server_pids()? {
        let Some(runtime_dir) = process_runtime_dir(pid)? else {
            continue;
        };

        if should_terminate_runtime_dir(&runtime_dir, &registered_runtime_dirs) {
            terminate_pid(pid);
        }
    }

    Ok(())
}

fn terminate_servers_for_runtime_dirs(runtime_dirs: &HashSet<PathBuf>) {
    if runtime_dirs.is_empty() {
        return;
    }

    let Ok(pids) = iter_worktree_server_pids() else {
        return;
    };

    for pid in pids {
        let Ok(runtime_dir) = process_runtime_dir(pid) else {
            continue;
        };

        let Some(runtime_dir) = runtime_dir else {
            continue;
        };

        if runtime_dirs.contains(&runtime_dir) {
            terminate_pid(pid);
        }
    }
}

fn iter_worktree_server_pids() -> std::io::Result<Vec<u32>> {
    let own_pid = std::process::id();
    Ok(all_pids()?
        .into_iter()
        .filter(|pid| *pid != own_pid && is_test_apollo_server_process(*pid))
        .collect())
}

#[cfg(not(target_os = "macos"))]
fn all_pids() -> std::io::Result<Vec<u32>> {
    let proc_entries = match fs::read_dir("/proc") {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut pids = Vec::new();
    for entry in proc_entries {
        let entry = entry?;
        if let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        {
            pids.push(pid);
        }
    }
    Ok(pids)
}

/// macOS has no /proc; without this, servers a test did not spawn itself (for
/// example ones an SSH bridge started) outlived the test process.
#[cfg(target_os = "macos")]
fn all_pids() -> std::io::Result<Vec<u32>> {
    let mut pids = vec![0 as libc::pid_t; 4096];
    loop {
        let capacity = libc::c_int::try_from(pids.len() * std::mem::size_of::<libc::pid_t>())
            .map_err(|_| std::io::Error::other("too many processes"))?;
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), capacity) };
        if count < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let count = count as usize;
        if count < pids.len() {
            pids.truncate(count);
            return Ok(pids
                .into_iter()
                .filter(|pid| *pid > 0)
                .map(|pid| pid as u32)
                .collect());
        }
        pids.resize(pids.len() * 2, 0);
    }
}

fn is_test_apollo_server_process(pid: u32) -> bool {
    let Some(exe_path) = process_exe(pid) else {
        return false;
    };

    if !is_test_apollo_binary(&exe_path) {
        return false;
    }

    let Ok(cmdline) = read_cmdline(pid) else {
        return false;
    };

    cmdline.iter().any(|arg| arg == "server")
}

#[cfg(not(target_os = "macos"))]
fn process_exe(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/exe")).ok()
}

#[cfg(target_os = "macos")]
fn process_exe(pid: u32) -> Option<PathBuf> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len = unsafe {
        libc::proc_pidpath(
            pid as libc::c_int,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
        )
    };
    (len > 0).then(|| {
        buffer.truncate(len as usize);
        PathBuf::from(String::from_utf8_lossy(&buffer).into_owned())
    })
}

/// Entries of a NUL-terminated list; empty entries (such as `""` arguments) stay.
#[cfg(not(target_os = "macos"))]
fn nul_separated(bytes: &[u8]) -> Vec<String> {
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes
        .split(|byte| *byte == 0)
        .map(|chunk| String::from_utf8_lossy(chunk).to_string())
        .collect()
}

#[cfg(not(target_os = "macos"))]
pub fn read_cmdline(pid: u32) -> std::io::Result<Vec<String>> {
    Ok(nul_separated(&fs::read(format!("/proc/{pid}/cmdline"))?))
}

#[cfg(not(target_os = "macos"))]
pub fn read_environ(pid: u32) -> std::io::Result<Vec<String>> {
    Ok(nul_separated(&fs::read(format!("/proc/{pid}/environ"))?))
}

/// `KERN_PROCARGS2` holds argc, the executable path, argv, then the environment.
#[cfg(target_os = "macos")]
fn process_args_and_environ(pid: u32) -> std::io::Result<(Vec<String>, Vec<String>)> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut size: libc::size_t = 0;
    let mut query = |buffer: *mut libc::c_void, size: &mut libc::size_t| unsafe {
        libc::sysctl(mib.as_mut_ptr(), 3, buffer, size, std::ptr::null_mut(), 0)
    };
    if query(std::ptr::null_mut(), &mut size) != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut buffer = vec![0u8; size];
    if query(buffer.as_mut_ptr().cast(), &mut size) != 0 {
        return Err(std::io::Error::last_os_error());
    }
    buffer.truncate(size);
    Ok(parse_procargs2(&buffer).unwrap_or_default())
}

/// Layout: argc, the executable path, NUL padding, `argc` arguments (which may
/// be empty), the environment, an empty entry, then kernel `applev` strings.
#[cfg(target_os = "macos")]
fn parse_procargs2(buffer: &[u8]) -> Option<(Vec<String>, Vec<String>)> {
    let argc_len = std::mem::size_of::<libc::c_int>();
    let argc = libc::c_int::from_ne_bytes(buffer.get(..argc_len)?.try_into().ok()?);
    let argc = usize::try_from(argc).ok()?;
    let rest = &buffer[argc_len..];
    let exec_end = rest.iter().position(|byte| *byte == 0)?;
    let first_arg = exec_end + rest[exec_end..].iter().position(|byte| *byte != 0)?;
    let mut entries = rest[first_arg..]
        .split(|byte| *byte == 0)
        .map(|entry| String::from_utf8_lossy(entry).into_owned());
    let args: Vec<String> = entries.by_ref().take(argc).collect();
    let environ = entries.take_while(|entry| !entry.is_empty()).collect();
    Some((args, environ))
}

#[cfg(target_os = "macos")]
pub fn read_cmdline(pid: u32) -> std::io::Result<Vec<String>> {
    Ok(process_args_and_environ(pid)?.0)
}

#[cfg(target_os = "macos")]
pub fn read_environ(pid: u32) -> std::io::Result<Vec<String>> {
    Ok(process_args_and_environ(pid)?.1)
}

fn process_runtime_dir(pid: u32) -> std::io::Result<Option<PathBuf>> {
    let mut socket_path: Option<PathBuf> = None;

    for kv in read_environ(pid)? {
        if let Some(value) = kv.strip_prefix("XDG_RUNTIME_DIR=") {
            return Ok(Some(PathBuf::from(value)));
        }

        if let Some(value) = kv.strip_prefix("APOLLO_SOCKET_PATH=") {
            socket_path = Some(PathBuf::from(value));
        }
    }

    Ok(socket_path.and_then(|path| path.parent().map(Path::to_path_buf)))
}

fn runtime_dir_owner_alive(runtime_dir: &Path) -> bool {
    let marker = runtime_dir.join(RUNTIME_OWNER_MARKER);
    let Ok(contents) = fs::read_to_string(marker) else {
        return false;
    };

    let Ok(owner_pid) = contents.trim().parse::<libc::pid_t>() else {
        return false;
    };

    process_exists(owner_pid)
}

fn is_test_apollo_binary(path: &Path) -> bool {
    // /proc resolves executable symlinks. Match only this Cargo build, including
    // custom target directories; binary identity alone never grants ownership.
    static TEST_BINARIES: OnceLock<Vec<PathBuf>> = OnceLock::new();
    TEST_BINARIES
        .get_or_init(|| {
            [
                env!("CARGO_BIN_EXE_apollo"),
                env!("CARGO_BIN_EXE_apollo-server"),
            ]
            .into_iter()
            .filter_map(|bin| fs::canonicalize(bin).ok())
            .collect()
        })
        .iter()
        .any(|binary| path == binary)
}

extern "C" fn run_atexit_cleanup() {
    cleanup_registered_apollo_pids();
}

fn terminate_pid(pid: u32) {
    let pid_t = pid as libc::pid_t;

    if process_exists(pid_t) {
        unsafe {
            libc::kill(pid_t, libc::SIGTERM);
        }
    }

    if wait_for_pid_exit(pid_t, Duration::from_millis(400)) {
        return;
    }

    if process_exists(pid_t) {
        unsafe {
            libc::kill(pid_t, libc::SIGKILL);
        }
    }

    let _ = wait_for_pid_exit(pid_t, Duration::from_secs(2));
}

fn wait_for_pid_exit(pid: libc::pid_t, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;

    while Instant::now() < deadline {
        if !process_exists(pid) {
            return true;
        }

        let mut status = 0;
        let result = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if result == pid {
            return true;
        }

        if result == -1 {
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ECHILD) => {
                    // Not our child (or already reaped elsewhere). Poll /proc existence
                    // until the process is truly gone.
                    if !process_exists(pid) {
                        return true;
                    }
                }
                Some(libc::ESRCH) => return true,
                _ => {
                    if !process_exists(pid) {
                        return true;
                    }
                }
            }
        }

        thread::sleep(Duration::from_millis(20));
    }

    !process_exists(pid)
}

fn process_exists(pid: libc::pid_t) -> bool {
    let result = unsafe { libc::kill(pid, 0) };
    if result == 0 {
        true
    } else {
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_missing_runtime_dir(label: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "apollo-watchdog-scoping-{label}-{}-{unique}",
            std::process::id()
        ))
    }

    #[test]
    fn watchdog_scoping_does_not_terminate_missing_unregistered_runtime_dir() {
        let runtime_dir = unique_missing_runtime_dir("unregistered");
        let registered_runtime_dirs = HashSet::new();

        assert!(
            !should_terminate_runtime_dir(&runtime_dir, &registered_runtime_dirs),
            "missing runtime dirs must not be killable until they are proven session-owned"
        );
    }

    #[test]
    fn watchdog_scoping_terminates_missing_registered_runtime_dir() {
        let runtime_dir = unique_missing_runtime_dir("registered");
        let mut registered_runtime_dirs = HashSet::new();
        registered_runtime_dirs.insert(runtime_dir.clone());

        assert!(
            should_terminate_runtime_dir(&runtime_dir, &registered_runtime_dirs),
            "missing runtime dirs that are session-owned should be considered killable"
        );
    }

    #[test]
    fn watchdog_scoping_preserves_registered_live_owner() {
        let runtime_dir = unique_missing_runtime_dir("live-owner");
        fs::create_dir_all(&runtime_dir).unwrap();
        fs::write(
            runtime_dir.join(RUNTIME_OWNER_MARKER),
            std::process::id().to_string(),
        )
        .unwrap();
        let registered_runtime_dirs = HashSet::from([runtime_dir.clone()]);
        let should_terminate = should_terminate_runtime_dir(&runtime_dir, &registered_runtime_dirs);
        fs::remove_dir_all(runtime_dir).unwrap();
        assert!(!should_terminate, "a live test owner must remain protected");
    }

    #[test]
    fn repeated_runtime_registration_keeps_live_owner_marker_untouched() {
        let runtime_dir = unique_missing_runtime_dir("repeat-register");
        register_runtime_dir(&runtime_dir);
        let marker = runtime_dir.join(RUNTIME_OWNER_MARKER);
        let before = fs::metadata(&marker).unwrap().modified().unwrap();
        thread::sleep(Duration::from_millis(50));
        register_runtime_dir(&runtime_dir);
        let after = fs::metadata(&marker).unwrap().modified().unwrap();
        let alive = runtime_dir_owner_alive(&runtime_dir);
        unregister_runtime_dir(&runtime_dir);
        fs::remove_dir_all(&runtime_dir).unwrap();
        assert_eq!(
            before, after,
            "repeat registration must not truncate/rewrite a live marker"
        );
        assert!(alive);
    }

    #[test]
    fn test_binary_matcher_accepts_cargo_test_binary() {
        for raw in [
            env!("CARGO_BIN_EXE_apollo"),
            env!("CARGO_BIN_EXE_apollo-server"),
        ] {
            let binary = std::fs::canonicalize(raw).expect("Cargo-built binary must exist");
            assert!(
                is_test_apollo_binary(&binary),
                "Cargo-built binary should be considered test-owned regardless of target directory: {}",
                binary.display()
            );
        }
    }

    #[test]
    fn test_binary_matcher_rejects_other_binaries() {
        let nested_build = Path::new(env!("CARGO_MANIFEST_DIR")).join("other/target/debug/apollo");
        let sibling_build = Path::new(env!("CARGO_BIN_EXE_apollo"))
            .parent()
            .unwrap()
            .join("other-build/apollo");
        for binary in [
            Path::new("/home/can/.local/bin/apollo"),
            Path::new("/tmp/other-checkout/target/debug/apollo"),
            nested_build.as_path(),
            sibling_build.as_path(),
        ] {
            assert!(
                !is_test_apollo_binary(binary),
                "other binaries must not be considered test-owned: {}",
                binary.display()
            );
        }
    }
}
