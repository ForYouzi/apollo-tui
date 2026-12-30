//! What belongs to the desktop of a person: its clipboard, sounds, notifications, browser and
//! launchd. In a test, stand-ins take their place. This is the only code that looks for them.

use std::path::Path;
#[cfg(any(unix, test))]
use std::path::PathBuf;

/// Names the folder of the stand-ins. Only tests set it.
const STAND_INS: &str = "APOLLO_TEST_DESKTOP";

#[cfg(any(unix, test))]
const PROGRAMS: [&str; 20] = [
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
    "powershell.exe",
    "pw-play",
    "terminal-notifier",
    "wl-copy",
    "wl-paste",
    "xclip",
    "xdg-open",
    "xsel",
];

/// What to run for `program`, a name or a path. Every program of the desktop goes through here.
/// Windows does it with native calls, which ask [`noted`].
#[cfg(any(unix, test))]
pub(crate) fn program(program: &str) -> PathBuf {
    let name = Path::new(program).file_name().unwrap_or_default();
    if !PROGRAMS.iter().any(|known| name == *known) {
        return program.into();
    }
    if let Some(folder) = std::env::var_os(STAND_INS) {
        return Path::new(&folder).join(name);
    }
    #[cfg(test)]
    return made_by_a_test(Path::new(name));
    #[cfg(not(test))]
    program.into()
}

/// A unit test finds only a program that it made in a temporary folder, never a real one.
#[cfg(test)]
fn made_by_a_test(name: &Path) -> PathBuf {
    let temporary = std::env::temp_dir();
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|folder| folder.starts_with(&temporary))
        .map(|folder| folder.join(name))
        .find(|program| program.is_file())
        .unwrap_or_else(|| Path::new("/no-desktop").join(name))
}

/// Whether this is a test, which then must not make a native call that reaches the desktop. The
/// folder of the stand-ins gets a note of it.
#[cfg(windows)]
pub(crate) fn noted(what: &str, detail: &[u8]) -> bool {
    use std::io::Write;

    let Some(folder) = std::env::var_os(STAND_INS) else {
        return cfg!(test);
    };
    let detail = String::from_utf8_lossy(detail).replace(['\r', '\n'], " ");
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(Path::new(&folder).join("log"))
        .and_then(|mut log| writeln!(log, "{what} {detail}"));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The folder with the stand-ins, removed after the test.
    struct StandIns(PathBuf);

    impl StandIns {
        fn new() -> Self {
            let folder =
                std::env::temp_dir().join(format!("apollo-stand-ins-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            #[cfg(unix)]
            for name in PROGRAMS {
                use std::os::unix::fs::PermissionsExt;
                let program = folder.join(name);
                std::fs::write(&program, include_str!("../../tests/support/stand-in.sh")).unwrap();
                std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            std::env::set_var(STAND_INS, &folder);
            // A desktop that nobody has: what goes around the stand-ins fails.
            std::env::set_var("DISPLAY", "stand-in");
            std::env::set_var("WAYLAND_DISPLAY", "stand-in");
            Self(folder)
        }

        fn wait_for(&self, asked: &str) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let log = || std::fs::read_to_string(self.0.join("log")).unwrap_or_default();
            while !log().lines().any(|line| line.starts_with(asked)) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "no {asked:?} in {}",
                    log()
                );
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    impl Drop for StandIns {
        fn drop(&mut self) {
            std::env::remove_var(STAND_INS);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn all_that_reaches_the_desktop_goes_to_the_stand_ins() {
        let _lock = crate::integration::integration_env_lock();
        let stand_ins = StandIns::new();
        let [copy, open, notify, sound] = if cfg!(windows) {
            ["clipboard", "open", "notification", "sound"]
        } else if cfg!(target_os = "macos") {
            ["pbcopy", "open", "terminal-notifier", "afplay"]
        } else {
            ["wl-copy", "xdg-open", "notify-send", "paplay"]
        };

        assert!(crate::platform::write_clipboard(b"copied text"));
        stand_ins.wait_for(copy);
        #[cfg(unix)]
        assert_eq!(
            crate::platform::read_clipboard_text().as_deref(),
            Some("copied text")
        );
        assert!(crate::platform::read_clipboard_image().is_none());
        assert_eq!(crate::platform::clipboard_text_matches(b"copied text"), None);

        let browser = crate::platform::open_url("https://example.invalid/page").unwrap();
        if let Some(mut browser) = browser {
            browser.wait().unwrap();
        }
        stand_ins.wait_for(&format!("{open} https://example.invalid/page"));

        assert!(crate::platform::show_desktop_notification("title", Some("body")).unwrap());
        stand_ins.wait_for(notify);

        crate::sound::play(crate::sound::Sound::Done, &Default::default());
        stand_ins.wait_for(sound);

        #[cfg(target_os = "macos")]
        {
            std::env::remove_var("SSH_CONNECTION");
            let job = std::process::Command::new("/usr/bin/true");
            assert!(crate::platform::macos::spawn_launchd_job(&job).is_err());
            stand_ins.wait_for("launchctl bootstrap");
            // The one with an absolute path, when the other is not installed.
            std::fs::remove_file(stand_ins.0.join("terminal-notifier")).unwrap();
            assert!(crate::platform::show_desktop_notification("title", None).unwrap());
            stand_ins.wait_for("osascript -e on run argv");
        }
    }

    #[test]
    fn a_unit_test_reaches_no_real_program_of_the_desktop() {
        let _lock = crate::integration::integration_env_lock();
        for name in PROGRAMS {
            for asked in [name.to_owned(), format!("/usr/bin/{name}")] {
                let found = program(&asked);
                assert!(
                    found.starts_with("/no-desktop") || found.starts_with(std::env::temp_dir()),
                    "{asked}: {found:?}"
                );
            }
        }
        assert_eq!(program("git"), Path::new("git"));
    }

    #[test]
    fn no_code_starts_a_program_of_the_desktop_itself() {
        let mut around = Vec::new();
        let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                // Tests in a file come last, and make programs of their own.
                let code = text.split("\n#[cfg(test)]\nmod tests").next().unwrap();
                // PowerShell has other uses too.
                for name in PROGRAMS.iter().filter(|name| **name != "powershell.exe") {
                    let direct = format!("Command::new(\"{name}\")");
                    let absolute = format!("/{name}\")");
                    for (number, line) in code.lines().enumerate() {
                        let goes_around = line.contains(&direct)
                            || (line.contains(&absolute) && line.contains("Command::new"));
                        if goes_around {
                            around.push(format!("{}:{}", path.display(), number + 1));
                        }
                    }
                }
            }
        }
        assert!(
            around.is_empty(),
            "ask platform::desktop::program first: {around:?}"
        );
    }
}
