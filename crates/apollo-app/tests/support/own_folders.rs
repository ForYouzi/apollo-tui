//! Folders and a session of its own for every program that a test starts.
//!
//! This runs before `main` of a test program and changes its environment, which all its programs
//! inherit. So a test that sets nothing, or not enough, still never reaches the settings or the
//! core of the person who runs it, nor its clipboard, sounds, notifications, browser and launchd:
//! stand-ins take their place. At the end it stops the cores that were started here.
#![allow(dead_code)] // Each test file uses a part of it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

/// The variables that name a folder of a person, and what is there in a test.
const FOLDERS: [(&str, &str); 12] = [
    ("HOME", "h"),
    ("USERPROFILE", "h"),
    ("APPDATA", "c"),
    ("LOCALAPPDATA", "s"),
    ("XDG_CONFIG_HOME", "c"),
    ("XDG_STATE_HOME", "s"),
    ("XDG_DATA_HOME", "d"),
    ("XDG_CACHE_HOME", "k"),
    ("XDG_RUNTIME_DIR", "r"),
    ("TMPDIR", "t"),
    ("TMP", "t"),
    ("TEMP", "t"),
];
/// What a test must not take over from a pane or a session around it.
const LEFT_OUT: [&str; 3] = ["APC_", "HC_", "APOLLO_"];
/// The programs of a desktop. Apollo finds them by `APOLLO_TEST_DESKTOP`, and a shell by `PATH`.
const DESKTOP: [&str; 19] = [
    "afplay",
    "ffplay",
    "launchctl",
    "mdfind",
    "mpg123",
    "mpv",
    "notify-send",
    "open",
    "osascript",
    "paplay",
    "pbcopy",
    "pbpaste",
    "pw-play",
    "terminal-notifier",
    "wl-copy",
    "wl-paste",
    "xclip",
    "xdg-open",
    "xsel",
];
/// The folder with the core to test with.
const TEST_CORE: &str = "APOLLO_TEST_CORE";
/// The test program of the Apollo app, for `core_joint.rs`.
const TEST_APP: &str = "APOLLO_APP_TEST_PROGRAM";

static ROOT: OnceLock<PathBuf> = OnceLock::new();
/// Where else a test put the sockets of a core.
static MORE_SOCKETS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[used]
#[cfg_attr(target_os = "macos", link_section = "__DATA,__mod_init_func")]
#[cfg_attr(target_os = "linux", link_section = ".init_array")]
#[cfg_attr(windows, link_section = ".CRT$XCU")]
static BEFORE_MAIN: extern "C" fn() = {
    extern "C" fn move_in() {
        // A test program that a test starts again keeps the folders it was given.
        if std::env::var_os(OWNER).is_none() {
            move_to_own_folders();
        }
    }
    move_in
};

/// Says that the folders are those of a test, and of which process.
const OWNER: &str = "APOLLO_TEST_PROCESS";

const ROOT_NAME: &str = "apt-";
/// Set by a person who wants to look at the folders of a test that failed.
const KEEP: &str = "APOLLO_KEEP_TESTS";

/// A test program that was killed could not clean up. The next one does it.
fn remove_left_folders(base: &Path) {
    for folder in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = folder.file_name();
        let process: Option<u32> = name
            .to_str()
            .and_then(|name| name.strip_prefix(ROOT_NAME)?.parse().ok());
        if process.is_some_and(is_gone) {
            remove(&folder.path());
        }
    }
}

#[cfg(unix)]
fn is_gone(process: u32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    let there = unsafe { libc::kill(process as i32, 0) } == 0;
    !there && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// The machines of CI are new each time.
#[cfg(windows)]
fn is_gone(_process: u32) -> bool {
    false
}

/// Stops the cores of a test and removes its folder. What still ends can write meanwhile.
fn remove(root: &Path) {
    let worlds = std::fs::read_dir(root).into_iter().flatten().flatten();
    let places = worlds.flat_map(|world| {
        let world = world.path();
        ["r", "here/r", "there/r"].map(|place| world.join(place))
    });
    for sockets in std::iter::once(root.join("r")).chain(places) {
        stop_cores(&sockets);
    }
    for _ in 0..20 {
        let _ = std::fs::remove_dir_all(root);
        std::thread::sleep(std::time::Duration::from_millis(10));
        if !root.exists() {
            return;
        }
    }
}

/// A short folder for one test, below that of this test program.
pub fn world(name: &str) -> PathBuf {
    root().join(name)
}

/// Removes the folder of one test, also after it failed.
pub fn remove_world(root: &Path) {
    if std::env::var_os(KEEP).is_none() {
        remove(root);
    }
}

fn move_to_own_folders() {
    // Short: the path of a socket has at most 104 bytes on macOS.
    let base = if cfg!(windows) {
        std::env::temp_dir()
    } else {
        // Where it really is on macOS, as the programs say it.
        std::fs::canonicalize("/tmp").expect("a folder for tests")
    };
    remove_left_folders(&base);
    let process = std::process::id();
    let root = base.join(format!("{ROOT_NAME}{process}"));
    for (variable, folder) in FOLDERS {
        let folder = root.join(folder);
        std::fs::create_dir_all(&folder).expect("make the folders of a test");
        std::env::set_var(variable, folder);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.join("r"), std::fs::Permissions::from_mode(0o700))
            .expect("close the folder of the sockets");
    }
    let _ = ROOT.set(root);
    make_stand_ins();
    let path = clean_path();
    for (name, _) in std::env::vars_os() {
        let known = name.to_str().unwrap_or_default();
        if ![TEST_CORE, TEST_APP, KEEP].contains(&known)
            && LEFT_OUT.iter().any(|start| known.starts_with(start))
        {
            std::env::remove_var(&name);
        }
    }
    std::env::set_var("PATH", path);
    std::env::set_var("APC_SESSION", session());
    std::env::set_var(OWNER, process.to_string());
    for (name, value) in desktop() {
        std::env::set_var(name, value);
    }
    // SAFETY: the handler ends what this process started, and removes its folder.
    unsafe {
        libc::atexit(move_out);
    }
}

/// The folder that holds all the others.
pub fn root() -> &'static Path {
    ROOT.get().expect("made before main")
}

/// The session of core that every program uses unless it is told another one.
pub fn session() -> String {
    format!("test-{}", std::process::id())
}

fn stand_ins() -> PathBuf {
    root().join("desktop")
}

fn make_stand_ins() {
    let folder = stand_ins();
    std::fs::create_dir_all(&folder).expect("make the folder of the stand-ins");
    #[cfg(unix)]
    for name in DESKTOP {
        use std::os::unix::fs::PermissionsExt;
        let program = folder.join(name);
        std::fs::write(&program, include_str!("stand-in.sh")).expect("write a stand-in");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))
            .expect("make a stand-in a program");
    }
}

/// The variables that keep a program off the desktop of the person who runs the tests. Every
/// program has them, unless a test clears its environment: then the test has to add them.
pub fn desktop() -> Vec<(&'static str, String)> {
    let nowhere = root().join("no-bus").display().to_string();
    vec![
        ("APOLLO_TEST_DESKTOP", stand_ins().display().to_string()),
        // As in a login from elsewhere: then core stays out of launchd.
        ("SSH_CONNECTION", "10.0.0.1 1 10.0.0.2 22".into()),
        ("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={nowhere}")),
        ("DBUS_SYSTEM_BUS_ADDRESS", format!("unix:path={nowhere}")),
        // A desktop seems to be there, but only the stand-ins can use it.
        ("DISPLAY", "stand-in".into()),
        ("WAYLAND_DISPLAY", "stand-in".into()),
    ]
}

/// `PATH` for a test that clears the environment: the stand-ins, core, and the system.
pub fn path_with(core: &Path) -> String {
    format!("{}:{}:/usr/bin:/bin", stand_ins().display(), core.display())
}

/// What the stand-ins were asked for, one line each.
pub fn asked_of_the_desktop() -> Vec<String> {
    let log = std::fs::read_to_string(stand_ins().join("log")).unwrap_or_default();
    log.lines().map(str::to_owned).collect()
}

extern "C" fn move_out() {
    if let Some(root) = ROOT.get() {
        for sockets in MORE_SOCKETS.lock().iter().flat_map(|more| more.iter()) {
            stop_cores(sockets);
        }
        remove_world(root);
    }
}

/// Stops the cores in another `XDG_RUNTIME_DIR` at the end too, also when the test fails.
pub fn stop_at_the_end(sockets: &Path) {
    MORE_SOCKETS.lock().unwrap().push(sockets.to_path_buf());
}

/// The folder with `apollo-core`: the one for tests, else the first in `PATH`.
pub fn core_folder() -> Option<PathBuf> {
    std::env::var_os(TEST_CORE).map(PathBuf::from).or_else(|| {
        std::env::split_paths(&std::env::var_os("PATH")?)
            .find(|folder| folder.join(core_file()).is_file())
    })
}

fn core_file() -> String {
    format!("apollo-core{}", std::env::consts::EXE_SUFFIX)
}

/// Core and the programs of the system, and nothing that a person installed.
fn clean_path() -> std::ffi::OsString {
    let core = core_folder();
    if cfg!(windows) {
        let all = std::env::var_os("PATH").unwrap_or_default();
        let folders = core.into_iter().chain(std::env::split_paths(&all));
        return std::env::join_paths(folders).unwrap_or(all);
    }
    let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from);
    let folders = std::iter::once(stand_ins()).chain(core).chain(system);
    std::env::join_paths(folders).expect("no : in the folder of core")
}

/// Stops every core that listens in `sockets`, a folder that was the `XDG_RUNTIME_DIR` of a test.
pub fn stop_cores(sockets: &Path) {
    let Ok(entries) = std::fs::read_dir(sockets.join("apollo-core")) else {
        return;
    };
    let Some(core) = core_folder() else {
        return;
    };
    for socket in entries.flatten().map(|entry| entry.path()) {
        if socket.extension().is_none_or(|kind| kind != "sock") {
            continue;
        }
        let Some(session) = socket.file_stem() else {
            continue;
        };
        let _ = Command::new(core.join(core_file()))
            .args(["server", "stop"])
            .env("XDG_RUNTIME_DIR", sockets)
            .env("APC_SESSION", session)
            .env_remove("APC_SOCKET")
            .output();
    }
}
