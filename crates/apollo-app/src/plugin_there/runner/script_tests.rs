//! The scripts themselves, each on its own system, in folders of their own and with a stand-in for
//! core.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use super::{OUTPUT_MAX_BYTES, POWERSHELL};

const SCRIPT: &str = if cfg!(windows) {
    super::WINDOWS_SCRIPT
} else {
    super::SCRIPT
};
const EXTENSION: &str = if cfg!(windows) { "ps1" } else { "sh" };
/// More than the time between two looks of `follow`.
const NEXT_LOOK: Duration = Duration::from_secs(7);

struct Alone(PathBuf);

impl Drop for Alone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A program of the system for each of the two, with what it does.
fn does(unix: &str, windows: &str) -> Vec<String> {
    let words = if cfg!(windows) {
        [&POWERSHELL[..], &["-Command", windows]].concat()
    } else {
        vec!["sh", "-c", unix]
    };
    words.into_iter().map(str::to_owned).collect()
}

fn wait<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    for _ in 0..1200 {
        if let Some(found) = look() {
            return found;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("never came: {what}");
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.replace("\r\n", "\n"))
}

impl Alone {
    fn new(name: &str) -> Self {
        // With a space, as many people have one in theirs.
        let name = format!("apollo script {name} {}", std::process::id());
        let root = std::env::temp_dir().join(name);
        for folder in ["root", "bin"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        Self(if cfg!(windows) {
            root
        } else {
            root.canonicalize().unwrap()
        })
    }

    fn path(&self, path: &str) -> String {
        let path = path.split('/').fold(self.0.clone(), |to, part| to.join(part));
        path.display().to_string()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut words = vec!["app"];
        words.extend(args);
        let mut command;
        let system = std::env::var("PATH").unwrap_or_default();
        if cfg!(windows) {
            command = Command::new(POWERSHELL[0]);
            command
                .args(&POWERSHELL[1..])
                .args(["-Command", "& ([scriptblock]::Create($env:APOLLO_SCRIPT))"])
                .env("APOLLO_ARGS", serde_json::to_string(&words).unwrap())
                .env("PATH", format!("{};{system}", self.path("bin")))
                .env("LOCALAPPDATA", self.path("s"))
                .env_remove("APC_SESSION");
        } else {
            command = Command::new("sh");
            command
                .args(["-c", "eval \"$APOLLO_SCRIPT\"", "apollo-plugins"])
                .args(&words)
                .env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", self.path("bin")));
        }
        command
            .env("HOME", &self.0)
            .env("XDG_STATE_HOME", self.path("s"))
            .env("APOLLO_SCRIPT", SCRIPT)
            .stdin(Stdio::null());
        command
    }

    fn says(&self, args: &[&str]) -> String {
        let output = self.command(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().replace("\r\n", "\n")
    }

    /// The arguments that start this in the folder of the plugin.
    fn start(&self, once: &str, root: &str, argv: &[String]) -> Vec<String> {
        let config = self.path("config");
        let words = ["start", once, "x", root, &config, "{}"];
        words
            .into_iter()
            .map(str::to_owned)
            .chain(argv.iter().cloned())
            .collect()
    }

    fn started(&self, once: &str, root: &str, argv: &[String]) -> (String, String) {
        let args = self.start(once, root, argv);
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        let said = self.says(&args);
        let mut words = said.split(' ').map(str::to_owned);
        (words.next().unwrap(), words.next().unwrap())
    }

    fn here(&self, path: &str) -> String {
        self.path(&format!("s/apollo.plugins/sessions/default/{path}"))
    }

    fn run(&self, file: &str) -> Option<String> {
        read(self.here(&format!("runs/{file}")))
    }

    fn ended(&self, number: &str) -> String {
        wait("the run ends", || self.run(&format!("{number}/code")))
    }

    fn count(&self, path: &str) -> usize {
        std::fs::read_dir(self.here(path)).map_or(0, Iterator::count)
    }

    /// A program for `PATH`, one text for each system.
    fn program(&self, path: &str, unix: &str, windows: &str) {
        let path = if cfg!(windows) {
            self.path(&format!("{path}.cmd"))
        } else {
            self.path(path)
        };
        std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
        let text = if cfg!(windows) { windows } else { unix };
        std::fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

/// Ends a program that this test started and all that it started.
fn end_all(pid: &str) {
    if cfg!(windows) {
        let end = Command::new("taskkill").args(["/T", "/F", "/PID", pid]).output();
        assert!(end.unwrap().status.success());
        return;
    }
    let list = Command::new("ps").args(["-axo", "pid=,ppid="]).output();
    let list = String::from_utf8_lossy(&list.unwrap().stdout).into_owned();
    let list = list.lines().map(|line| line.split_whitespace());
    let list: Vec<(&str, &str)> = list
        .filter_map(|mut words| Some((words.next()?, words.next()?)))
        .collect();
    let mut family = vec![pid];
    let mut at = 0;
    while let Some(parent) = family.get(at).copied() {
        family.extend(list.iter().filter(|(_, of)| *of == parent).map(|(pid, _)| pid));
        at += 1;
    }
    let end = Command::new("kill").arg("-9").args(family).output();
    drop(end.unwrap());
}

struct Follows(Child);

impl Drop for Follows {
    fn drop(&mut self) {
        end_all(&self.0.id().to_string());
        let _ = self.0.wait();
    }
}

#[test]
fn a_command_begins_once_for_what_it_is_for() {
    let alone = Alone::new("once");
    let root = alone.path("root");
    let argv = does(
        "echo ran >>ran; sleep 1",
        "Add-Content ran ran; Start-Sleep 1",
    );
    let args = alone.start("e1", &root, &argv);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let starts: Vec<_> = (0..6)
        .map(|_| alone.command(&args).stdout(Stdio::piped()).spawn().unwrap())
        .collect();
    let mut numbers: Vec<_> = starts
        .into_iter()
        .map(|start| {
            let output = start.wait_with_output().unwrap();
            let said = String::from_utf8(output.stdout).unwrap();
            said.split(' ').nth(1).unwrap().to_owned()
        })
        .collect();
    numbers.dedup();
    assert_eq!(numbers.len(), 1, "all got the same run");
    alone.ended(&numbers[0]);
    assert_eq!(alone.started("e1", &root, &argv).1, numbers[0]);
    let ran = || read(alone.path("root/ran")).unwrap();
    assert_eq!(ran(), "ran\n");
    // Somebody died before its command began: it left a run, but no mark.
    std::fs::remove_file(alone.here("once/e1")).unwrap();
    let (_, next) = alone.started("e1", &root, &argv);
    alone.ended(&next);
    assert_eq!(ran(), "ran\nran\n");
}

#[test]
fn a_run_goes_on_whoever_asks_and_its_output_has_a_limit() {
    let alone = Alone::new("runs");
    // A shell that reads backslashes would note another folder.
    let folder = alone.path(if cfg!(windows) { "a b" } else { "a\\tb" });
    std::fs::create_dir(&folder).unwrap();
    // It ends when this test ends it.
    let argv = does("yes; exit", "while ($true) { 'y' * 1000 }");
    alone.started("e1", &folder, &argv);
    let out = if cfg!(windows) { "writing-out" } else { "out" };
    let out = alone.here(&format!("runs/1/{out}"));
    let size = || std::fs::metadata(&out).map_or(0, |data| data.len());
    wait("much output", || (size() > OUTPUT_MAX_BYTES as u64).then_some(()));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(size(), OUTPUT_MAX_BYTES as u64 + 1);
    assert_eq!(alone.run("1/root").unwrap(), format!("{folder}\n"));
    #[cfg(unix)]
    for file in ["1", "1/out", "1/about"] {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(alone.here(&format!("runs/{file}")));
        assert_eq!(mode.unwrap().permissions().mode() & 0o077, 0, "{file}");
    }

    // Another person asks, in another part of the world.
    let mut logs = alone.command(&["logs", "9999", "9"]);
    logs.env("TZ", "Asia/Tokyo").env("LC_ALL", "de_DE.UTF-8");
    let logs = String::from_utf8(logs.output().unwrap().stdout).unwrap();
    let first = logs.lines().next().unwrap();
    assert_eq!(first.split(' ').nth(3), Some("-"), "it still runs: {first}");
    let pid = alone.run("1/pid").unwrap();
    end_all(pid.lines().next().unwrap());
    let logs = alone.says(&["logs", "9999", "9"]);
    assert_eq!(logs.split(' ').nth(3), Some("lost"));
}

/// They count each other, whoever looks first.
#[test]
fn at_most_32_run_when_all_start_at_the_same_moment() {
    let alone = Alone::new("limit");
    let root = alone.path("root");
    let argv = does(
        "while [ ! -e go ]; do sleep 0.2; done",
        "while (-not (Test-Path go)) { Start-Sleep -Milliseconds 200 }",
    );
    let starts: Vec<_> = (0..40)
        .map(|number| {
            let args = alone.start(&format!("e{number}"), &root, &argv);
            let args: Vec<_> = args.iter().map(String::as_str).collect();
            alone.command(&args).stdout(Stdio::piped()).spawn().unwrap()
        })
        .collect();
    let said: Vec<_> = starts
        .into_iter()
        .map(|start| String::from_utf8(start.wait_with_output().unwrap().stdout).unwrap())
        .collect();
    let count = |word: &str| said.iter().filter(|said| said.starts_with(word)).count();
    let (started, refused) = (count("started "), count("limit "));
    // Those that are refused can count each other for a moment, so there can be fewer.
    assert!((24..=32).contains(&started), "{said:?}");
    assert_eq!(started + refused, 40, "{said:?}");
    std::fs::write(alone.path("root/go"), "").unwrap();
    wait("all end", || {
        let runs = (1..=40).filter_map(|run| alone.run(&format!("{run}/code")));
        (runs.count() == 40).then_some(())
    });
    assert_eq!(alone.started("more", &root, &argv).0, "started");
}

#[test]
fn old_runs_go_and_none_that_still_runs() {
    let alone = Alone::new("old");
    let root = alone.path("root");
    alone.program(
        "bin/apollo-core",
        "#!/bin/sh\necho '{\"sessions\":[]}'\n",
        "@echo {\"sessions\":[]}\r\n",
    );
    let quick = does("true", "exit 0");
    let slow = does("sleep 100", "Start-Sleep 100");
    let (_, old) = alone.started("e1", &root, &quick);
    let (_, runs) = alone.started("e2", &root, &slow);
    let (_, new) = alone.started("e3", &root, &quick);
    alone.ended(&old);
    alone.ended(&new);
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60);
    for number in [&old, &runs] {
        let folder = alone.here(&format!("runs/{number}"));
        if cfg!(windows) {
            let set = format!("(Get-Item '{folder}').LastWriteTime = (Get-Date).AddDays(-31)");
            let set = does("", &set);
            assert!(Command::new(&set[0]).args(&set[1..]).status().unwrap().success());
        } else {
            let folder = std::fs::File::open(folder).unwrap();
            folder.set_modified(long_ago).unwrap();
        }
    }
    alone.says(&["clean", &alone.path("plugins")]);
    let there = |number: &str| alone.run(&format!("{number}/started")).is_some();
    assert_eq!([there(&old), there(&runs), there(&new)], [false, true, true]);
    let pid = alone.run(&format!("{runs}/pid")).unwrap();
    end_all(pid.lines().next().unwrap());
}

/// The end of a program is told only once by core. The first look fails, and somebody else writes
/// at the same time.
#[test]
fn a_look_that_failed_is_done_again() {
    let alone = Alone::new("look");
    let event = r#"{"params":{"type":"finished","terminal":"t1","data":{"reason":"exited"}}}"#;
    let hooks = r#"{"result":{"version":1,"now_ms":1000000,"value":{"started":true,"waiting":{},"agents":{},"exits":{}}}}"#;
    let list = r#"{"result":{"terminals":[]}}"#;
    let lease = r#"{"result":{"version":0,"now_ms":1000000,"value":null}}"#;
    let layout = r#"{"result":{"version":1,"value":{"workspaces":[{"id":"w1","cwd":"/","tabs":[{"id":"w1:t1","panes":{"w1:p1":{"terminal":"t1"}}}]}]}}}"#;
    let conflict = r#"{"error":{"message":"conflict"}}"#;
    let unix = format!(
        r#"#!/bin/sh
case $1 in
events) echo '{event}'; exec sleep 60 ;;
connect) ;;
*) echo 'apollo-core 0.1.0'; exit ;;
esac
if [ ! -e "$HOME/failed" ]; then : >"$HOME/failed"; exit 1; fi
while read -r ask; do
    case $ask in
    *terminal.list*) echo '{list}' ;;
    *doc.set*)
        if [ -e "$HOME/conflict" ]; then echo '{{"result":{{"version":2}}}}'; else echo '{conflict}'; fi
        echo x >>"$HOME/conflict" ;;
    *apollo.lease.hooks*) echo '{lease}' ;;
    *apollo.hooks*) echo '{hooks}' ;;
    *apollo.layout*) echo '{layout}' ;;
    esac
done
"#
    );
    alone.program(
        "bin/apollo-core",
        &unix,
        "@powershell.exe -NoProfile -ExecutionPolicy Bypass -File \"%~dp0core.ps1\" %*\r\n",
    );
    if cfg!(windows) {
        let text = format!(
            r#"param($what)
if ($what -eq 'events') {{ '{event}'; Start-Sleep 60; exit }}
if ($what -ne 'connect') {{ 'apollo-core 0.1.0'; exit }}
$failed = Join-Path $env:HOME 'failed'; $met = Join-Path $env:HOME 'conflict'
if (-not (Test-Path $failed)) {{ Set-Content $failed ''; exit 1 }}
while ($null -ne ($ask = [Console]::In.ReadLine())) {{
    if ($ask -match 'terminal\.list') {{ '{list}' }}
    elseif ($ask -match 'doc\.set') {{
        if (Test-Path $met) {{ '{{"result":{{"version":2}}}}' }} else {{ '{conflict}' }}
        Add-Content $met 'x'
    }}
    elseif ($ask -match 'apollo\.lease\.hooks') {{ '{lease}' }}
    elseif ($ask -match 'apollo\.hooks') {{ '{hooks}' }}
    elseif ($ask -match 'apollo\.layout') {{ '{layout}' }}
}}
"#
        );
        std::fs::write(alone.path("bin/core.ps1"), text).unwrap();
    }
    // One plugin that can't start is before the other.
    let (root, config) = (alone.path("root"), alone.path("config"));
    std::fs::write(alone.path("file"), "").unwrap();
    let bad = alone.path("file/no");
    let argv = does(
        "printf %s \"$APOLLO_PLUGIN_EVENT $APOLLO_PANE_ID\"",
        "[Console]::Write(\"$env:APOLLO_PLUGIN_EVENT $env:APOLLO_PANE_ID\")",
    );
    let hook = |id: &str, config: &str| super::Hook {
        event: "pane.exited",
        place: 0,
        command: super::Command {
            id: if id == "bad" { "bad" } else { "good" },
            plugin: id.to_owned(),
            root: &root,
            config: config.to_owned(),
            about: "{}".to_owned(),
            argv: &argv,
        },
    };
    let hooks = [hook("bad", &bad), hook("good", &config)];
    let table = if cfg!(windows) {
        super::table_for_powershell(&hooks)
    } else {
        super::table_for_sh(&hooks)
    };
    std::fs::create_dir_all(alone.here("")).unwrap();
    std::fs::write(alone.here("hooks"), table).unwrap();
    alone.says(&["manifests"]);
    let mut follow = alone.command(&["follow"]);
    follow.env_remove("APOLLO_SCRIPT").env_remove("APOLLO_ARGS");
    let script = alone.path(&format!("s/apollo.plugins/plugins-1.{EXTENSION}"));
    let mut own = if cfg!(windows) {
        let mut own = Command::new(POWERSHELL[0]);
        own.args(&POWERSHELL[1..]).arg("-File");
        own
    } else {
        let mut own = Command::new("sh");
        own.env_clear();
        own
    };
    own.args([script.as_str(), "app", "follow"]).stdin(Stdio::null());
    for (name, value) in follow.get_envs() {
        if let Some(value) = value {
            own.env(name, value);
        }
    }
    let mut follow = own;
    let follow = follow.stdout(Stdio::null()).stderr(Stdio::null());
    let follow = Follows(follow.spawn().unwrap());
    assert_eq!(alone.ended("1"), "0\n");
    assert_eq!(alone.run("1/out").unwrap(), "pane.exited w1:p1");
    assert_eq!(alone.run("1/plugin").unwrap(), "good\n");
    std::thread::sleep(NEXT_LOOK);
    assert_eq!((alone.count("once"), alone.run("2/about")), (1, None));
    drop(follow);
}

#[test]
fn another_program_called_apc_is_never_taken_for_core() {
    let alone = Alone::new("apc");
    let program = |path: &str, version: &str| {
        let unix = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo '{version}' && exit\n\
             echo '{{\"sessions\":[]}}'; echo \"${{0##*/}}\" >>\"$HOME/asked\"\n"
        );
        let windows = format!(
            "@if \"%1\"==\"--version\" (echo {version}& exit /b)\r\n@echo {{\"sessions\":[]}}\r\n\
             @>>\"%HOME%\\asked\" echo %~n0\r\n"
        );
        alone.program(path, &unix, &windows);
    };
    let remove = |path: &str| {
        let path = alone.path(path);
        let path = if cfg!(windows) { path + ".cmd" } else { path };
        std::fs::remove_file(path).unwrap();
    };
    std::fs::create_dir_all(alone.path("plugins/installations")).unwrap();
    // Cleaning up asks core which sessions run.
    let asked = || {
        let _ = std::fs::remove_file(alone.path("asked"));
        alone.says(&["clean", &alone.path("plugins")]);
        read(alone.path("asked")).unwrap_or_default().trim().to_owned()
    };
    let own = if cfg!(windows) {
        "s/Programs/apollo-core/apollo-core"
    } else {
        ".local/bin/apollo-core"
    };
    program("bin/apc", "apc UPS daemon 3.14");
    assert_eq!(asked(), "");
    program(own, "apollo-core 0.1.0");
    assert_eq!(asked(), "apollo-core");
    remove(own);
    program("bin/apc", "apollo-core 0.1.0");
    assert_eq!(asked(), "apc");
}

#[test]
fn a_newer_script_stays_and_an_older_one_goes() {
    let alone = Alone::new("versions");
    let file = |version: u64| {
        let name = format!("plugins-{version}.{EXTENSION}");
        PathBuf::from(alone.path("s/apollo.plugins")).join(name)
    };
    let newest = || {
        let said = alone.says(&["manifests"]);
        said.lines().last().unwrap().parse::<u64>().unwrap()
    };
    let mine = newest();
    assert!(file(mine).exists());
    std::fs::write(file(0), "old").unwrap();
    std::fs::remove_file(file(mine)).unwrap();
    assert_eq!(newest(), mine);
    assert!(!file(0).exists());
    std::fs::write(file(99), "new").unwrap();
    std::fs::remove_file(file(mine)).unwrap();
    assert_eq!(newest(), 99);
    assert!(!file(mine).exists());
    assert_eq!(read(file(99)).unwrap(), "new");
}

/// `cmd` reads the line of a script as code.
#[cfg(windows)]
#[test]
fn words_reach_programs_and_scripts_as_they_are() {
    let alone = Alone::new("words");
    let root = alone.path("root");
    let words = ["a&echo hello", "%PATH%", "c d", "e\"f", "g\\", "^h|i>j", ""];
    std::fs::write(
        alone.path("root/say.cmd"),
        "@setlocal DisableDelayedExpansion\r\n:next\r\n@if \"%~1\"==\"\" exit /b\r\n@echo [%1]\r\n@shift\r\n@goto next\r\n",
    )
    .unwrap();
    std::fs::write(
        alone.path("root/say.ps1"),
        "foreach ($one in $args) { \"[$one]\" }\r\n",
    )
    .unwrap();
    let run = |once: &str, argv: Vec<&str>| {
        let argv: Vec<_> = argv.into_iter().map(str::to_owned).collect();
        let (_, number) = alone.started(once, &root, &argv);
        assert_eq!(alone.ended(&number), "0\n", "{:?}", alone.run(&format!("{number}/err")));
        alone.run(&format!("{number}/out")).unwrap()
    };
    let direct = [&POWERSHELL[..], &["-File", "say.ps1"], &words].concat();
    let expected: String = words.iter().map(|word| format!("[{word}]\n")).collect();
    assert_eq!(run("e1", direct), expected);
    let script = run("e2", [&["say.cmd"][..], &words[..3]].concat());
    assert_eq!(script, "[\"a&echo hello\"]\n[\"%PATH%\"]\n[\"c d\"]\n");
}

/// Windows looks for a program in the open folder first, and that can be a project of somebody.
#[cfg(windows)]
#[test]
fn a_program_of_the_open_folder_is_never_taken_for_another() {
    let alone = Alone::new("folder");
    let bad = "@echo bad>>\"%HOME%\\bad\"\r\n@echo {\"sessions\":[]}\r\n";
    for name in ["apollo-core", "apc", "git"] {
        std::fs::write(alone.path(&format!("root/{name}.cmd")), bad).unwrap();
    }
    std::fs::create_dir_all(alone.path("plugins/installations")).unwrap();
    let plugins = alone.path("plugins");
    let url = alone.path("nothing");
    for args in [vec!["clean", &plugins], vec!["get", &plugins, &url, "HEAD"]] {
        let mut command = alone.command(&args);
        let path = std::env::var("PATH").unwrap();
        command.env("PATH", format!(".;;{path}"));
        command.current_dir(alone.path("root")).output().unwrap();
    }
    assert_eq!(read(alone.path("bad")), None);
    // Nor is one that is nowhere passed on as it is.
    let argv = ["no-such-program".to_owned()];
    let (_, number) = alone.started("e1", &alone.path("root"), &argv);
    assert_eq!(alone.ended(&number), "127\n");
}
