//! Runs of plugin commands. Each has a process of its own around it, so that it goes on when the
//! window or command that started it ends, and a file that says what became of it.
//!
//! `plugin-logs/<plugin>/<n>.json` is a finished run, `<n>.run` one that goes on. `n` counts the
//! runs of all plugins.

use crate::start_program::StartProgram as _;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::api::schema::{InstalledPluginInfo, PluginCommandLogInfo, PluginCommandStatus};
use crate::app::current_unix_ms;

/// The hidden command of the process around a run.
pub(crate) const COMMAND: &str = "plugin-run";
pub(crate) const MAX_IN_FLIGHT: usize = 32;
const OUTPUT_MAX_BYTES: usize = 64 * 1024;
pub(crate) const KEPT: usize = 200;
/// Time for the process around a run to start.
const START_TIME: Duration = Duration::from_secs(10);
/// How long the output of a command that ended is read. A program that it left behind can keep it
/// open for ever.
const LAST_OUTPUT: Duration = Duration::from_secs(1);

/// The folder of the marks of [`Command::once`].
const MARKS: &str = ".once";
/// So long can somebody want to start a command again, once nobody waits for it.
const MARK_STAYS: Duration = Duration::from_secs(60 * 60);

/// The runs of one session.
#[derive(Clone)]
pub(crate) struct Runs {
    folder: PathBuf,
    _private: Option<Arc<Private>>,
}

/// A folder that goes with the last one who uses it.
struct Private(PathBuf);

impl Drop for Private {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A command to run.
pub(crate) struct Command<'a> {
    pub plugin: &'a InstalledPluginInfo,
    pub action_id: Option<String>,
    pub event: Option<String>,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    /// What it is for, if it must not start twice for that. The same words as in the script on
    /// another machine; they can be in a file name.
    pub once: Option<String>,
}

/// What the process around a run has to know.
#[derive(Serialize, Deserialize)]
struct Run {
    /// The file that says that it goes on.
    file: PathBuf,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    /// Keeps the files of the plugin while the command runs.
    installation: Option<PathBuf>,
    /// The file that whoever runs the command makes first.
    #[serde(default)]
    mark: Option<PathBuf>,
    log: PluginCommandLogInfo,
}

impl Runs {
    /// The runs of the session of this process.
    pub(crate) fn of_session() -> Self {
        Self::of(crate::session::active_name().as_deref())
    }

    /// The runs of a session; `None` is the default one.
    pub(crate) fn of(session: Option<&str>) -> Self {
        let state = crate::config::state_dir();
        let state = match session {
            Some(name) => state.join("sessions").join(name),
            None => state,
        };
        Self::in_folder(state.join("plugin-logs"))
    }

    fn in_folder(folder: PathBuf) -> Self {
        Self {
            folder,
            _private: None,
        }
    }

    /// Runs that nobody else sees.
    pub(crate) fn private() -> Self {
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!(
            "apollo-plugin-logs-{}-{count}-{}",
            std::process::id(),
            current_unix_ms()
        ));
        Self {
            _private: Some(Arc::new(Private(folder.clone()))),
            folder,
        }
    }

    /// As many runs that go on as there can be.
    #[cfg(test)]
    pub(crate) fn fill_for_test(&self) {
        let folder = self.folder.join("busy");
        std::fs::create_dir_all(&folder).unwrap();
        for number in 0..MAX_IN_FLIGHT {
            std::fs::write(folder.join(format!("{number}.run")), "{}").unwrap();
        }
    }

    /// Forgets all runs.
    pub(crate) fn delete(&self) -> io::Result<()> {
        match std::fs::remove_dir_all(&self.folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Starts a command and gives the log that says that it runs, or why it can't.
    pub(crate) fn start(
        &self,
        command: Command,
    ) -> Result<PluginCommandLogInfo, (&'static str, String)> {
        if let Some(there) = crate::plugin_there::there() {
            let Command {
                plugin,
                action_id,
                event,
                argv,
                env,
                once,
            } = command;
            let once = once.unwrap_or_else(|| format!("{}-only", crate::engine::name(&nanos())));
            let log = crate::plugin_there::log_of(&plugin.plugin_id, action_id, event, argv);
            return there.start(crate::plugin_there::Start {
                plugin,
                log,
                env,
                once,
            });
        }
        let unwritable = |error: io::Error| ("plugin_log_unwritable", error.to_string());
        let plugin = command.plugin;
        let folder = self.folder.join(crate::plugin_paths::plugin_path_component(
            &plugin.plugin_id,
        ));
        std::fs::create_dir_all(&folder).map_err(unwritable)?;
        // One at a time, so that a number is used once and the limit holds.
        let mut counter = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.folder.join(".next"))
            .map_err(unwritable)?;
        counter.lock().map_err(unwritable)?;
        let mark = command.once.map(|once| self.folder.join(MARKS).join(once));
        if let Some(mark) = &mark {
            std::fs::create_dir_all(self.folder.join(MARKS)).map_err(unwritable)?;
            if let Ok(log) = std::fs::read(mark) {
                return serde_json::from_slice(&log).map_err(|error| unwritable(error.into()));
            }
        }
        let number = self.take_number(&mut counter).map_err(unwritable)?;
        let mut log = PluginCommandLogInfo {
            log_id: format!("plugin-log-{number}"),
            plugin_id: plugin.plugin_id.clone(),
            action_id: command.action_id,
            event: command.event,
            command: command.argv,
            status: PluginCommandStatus::Running,
            started_unix_ms: current_unix_ms(),
            finished_unix_ms: None,
            exit_code: None,
            stdout: None,
            stderr: None,
            error: None,
        };
        prune(&folder).map_err(unwritable)?;
        let finished = folder.join(format!("{number}.json"));
        if self.in_flight() >= MAX_IN_FLIGHT {
            let message = format!("maximum concurrent plugin commands reached ({MAX_IN_FLIGHT})");
            fail(&mut log, message.clone());
            write(&finished, &log).map_err(unwritable)?;
            return Err(("plugin_command_limit_reached", message));
        }
        let file = folder.join(format!("{number}.run"));
        write(&file, &log).map_err(unwritable)?;
        let run = Run {
            file: file.clone(),
            cwd: PathBuf::from(&plugin.plugin_root),
            env: command.env,
            installation: crate::plugin_installations::lease_file(plugin),
            mark,
            log: log.clone(),
        };
        if let Err(error) = launch(run) {
            tracing::info!(
                "a plugin command did not start: {}",
                crate::logging::known(&error)
            );
            fail(&mut log, format!("could not start plugin command: {error}"));
            write(&finished, &log).map_err(unwritable)?;
            let _ = std::fs::remove_file(&file);
        }
        Ok(log)
    }

    /// Forgets the marks of commands that nobody starts again.
    pub(crate) fn forget_marks(&self) {
        let marks = std::fs::read_dir(self.folder.join(MARKS));
        for mark in marks.into_iter().flatten().flatten() {
            let made = mark.metadata().and_then(|data| data.modified());
            if made.is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= MARK_STAYS)) {
                let _ = std::fs::remove_file(mark.path());
            }
        }
    }

    fn take_number(&self, counter: &mut File) -> io::Result<u64> {
        let mut text = String::new();
        counter.read_to_string(&mut text)?;
        let after_files = || self.files().iter().map(|file| file.number + 1).max();
        let number = text.trim().parse().ok().or_else(after_files).unwrap_or(1);
        counter.set_len(0)?;
        io::Seek::rewind(counter)?;
        write!(counter, "{}", number + 1)?;
        Ok(number)
    }

    /// The last runs, or those of one plugin, the oldest first.
    pub(crate) fn list(&self, plugin_id: Option<&str>, limit: usize) -> Vec<PluginCommandLogInfo> {
        if let Some(there) = crate::plugin_there::there() {
            return there.logs(plugin_id, limit).unwrap_or_else(|error| {
                tracing::error!(
                    "cannot read what plugins ran: {}",
                    crate::logging::known(&error)
                );
                Vec::new()
            });
        }
        let mut files = match plugin_id {
            Some(id) => files_in(
                &self
                    .folder
                    .join(crate::plugin_paths::plugin_path_component(id)),
            ),
            None => self.files(),
        };
        files.sort_by_key(|file| std::cmp::Reverse(file.number));
        let mut logs: Vec<_> = files
            .into_iter()
            .filter_map(|file| file.read())
            .take(limit)
            .collect();
        logs.reverse();
        logs
    }

    fn in_flight(&self) -> usize {
        self.files()
            .iter()
            .filter(|file| !file.finished && is_running(&file.path))
            .count()
    }

    fn files(&self) -> Vec<RunFile> {
        let folders = std::fs::read_dir(&self.folder);
        folders
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|folder| files_in(&folder.path()))
            .collect()
    }
}

struct RunFile {
    number: u64,
    finished: bool,
    path: PathBuf,
}

fn files_in(folder: &Path) -> Vec<RunFile> {
    let files = std::fs::read_dir(folder);
    files
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let finished = match path.extension()?.to_str()? {
                "json" => true,
                "run" => false,
                _ => return None,
            };
            Some(RunFile {
                number: path.file_stem()?.to_str()?.parse().ok()?,
                finished,
                path,
            })
        })
        .collect()
}

impl RunFile {
    fn read(&self) -> Option<PluginCommandLogInfo> {
        let read = |path: &Path| serde_json::from_slice(&std::fs::read(path).ok()?).ok();
        if self.finished {
            return read(&self.path);
        }
        let running = is_running(&self.path);
        // It can end at any time.
        read(&self.path.with_extension("json")).or_else(|| {
            let mut log: PluginCommandLogInfo = read(&self.path)?;
            if !running {
                fail(&mut log, "the plugin command was interrupted".to_owned());
            }
            Some(log)
        })
    }
}

/// Whether the process around a run is there: it holds a lock on the file.
fn is_running(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let young = file
        .metadata()
        .and_then(|data| data.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < START_TIME));
    young || matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

fn fail(log: &mut PluginCommandLogInfo, why: String) {
    log.status = PluginCommandStatus::Failed;
    log.finished_unix_ms = Some(log.finished_unix_ms.unwrap_or_else(current_unix_ms));
    log.stdout.get_or_insert_default();
    log.stderr.get_or_insert_default();
    log.error = Some(why);
}

/// Leaves the last runs of a plugin, one of them still to come.
fn prune(folder: &Path) -> io::Result<()> {
    let mut files = files_in(folder);
    files.retain(|file| file.finished || !is_running(&file.path));
    files.sort_by_key(|file| std::cmp::Reverse(file.number));
    for file in files.iter().skip(KEPT - 1) {
        std::fs::remove_file(&file.path)?;
    }
    Ok(())
}

/// Readers see the whole file or none.
fn write(path: &Path, log: &PluginCommandLogInfo) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    // What a command prints is for its person only.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&new)?.write_all(&serde_json::to_vec(log)?)?;
    crate::platform::replace_file(&new, path)
}

/// Starts the process around a run.
#[cfg(not(test))]
fn launch(run: Run) -> io::Result<()> {
    let mut command = std::process::Command::new(crate::platform::launch_executable()?);
    command
        .arg(COMMAND)
        .current_dir(&run.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::platform::detach_command(&mut command);
    let mut child = command.start()?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(&serde_json::to_vec(&run)?)?;
    }
    // Collects the process when it ends while this one still runs.
    let _ = crate::thread_spawn::spawn_named("apollo-plugin-run", move || child.wait());
    Ok(())
}

#[cfg(test)]
fn launch(run: Run) -> io::Result<()> {
    crate::thread_spawn::spawn_named("apollo-plugin-run", move || carry_out(run)).map(drop)
}

/// The process around one run, which it reads from its input.
pub(crate) fn run_from_input() -> io::Result<()> {
    let mut run = Vec::new();
    io::stdin().read_to_end(&mut run)?;
    carry_out(serde_json::from_slice(&run)?)
}

fn carry_out(run: Run) -> io::Result<()> {
    let Run {
        file,
        cwd,
        env,
        installation,
        mark,
        mut log,
    } = run;
    let going_on = File::open(&file)?;
    going_on.lock_shared()?;
    // Whoever makes the file runs the command. If this process dies before, somebody else does; if
    // it dies after, the command has begun.
    if let Some(mark) = mark {
        if let Err(error) = make_mark(&mark, &log) {
            drop(going_on);
            std::fs::remove_file(&file)?;
            return if error.kind() == io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(error)
            };
        }
    }
    let _installation = installation.and_then(|path| {
        let lease = File::open(path).ok()?;
        lease.lock_shared().ok()?;
        Some(lease)
    });
    let outputs = match spawn(&log.command, &cwd, env) {
        Ok(child) => finish(&mut log, child),
        Err(error) => {
            fail(&mut log, error.to_string());
            Vec::new()
        }
    };
    let written = write(&file.with_extension("json"), &log);
    drop(going_on);
    let written = written.and_then(|()| std::fs::remove_file(&file));
    // What the command left behind can still write, and uses the files of the plugin.
    for output in outputs {
        let _ = output.reader.join();
    }
    written
}

/// Makes the file with the log in it in one step, or fails when it is there.
fn make_mark(mark: &Path, log: &PluginCommandLogInfo) -> io::Result<()> {
    let new = mark.with_file_name(format!("{}.new", log.log_id));
    write(&new, log)?;
    let made = std::fs::hard_link(&new, mark).or_else(|error| {
        // Not every file system has such links.
        if error.kind() == io::ErrorKind::AlreadyExists {
            return Err(error);
        }
        let mut file = OpenOptions::new().create_new(true).write(true).open(mark)?;
        file.write_all(&serde_json::to_vec(log)?)
    });
    let _ = std::fs::remove_file(&new);
    made
}

fn nanos() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.unwrap_or_default().as_nanos().to_string()
}

fn spawn(argv: &[String], cwd: &Path, env: Vec<(String, String)>) -> io::Result<Child> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::other("command must not be empty"))?;
    crate::plugin_command::command_for_argv_in_dir(program, args, cwd)
        .env_remove(crate::api::SOCKET_PATH_ENV_VAR)
        .env_remove(TERMINAL_VARIABLE)
        .envs(env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .start()
}

/// Core tells a program with it in which terminal it runs.
pub(crate) const TERMINAL_VARIABLE: &str = "APC_TERMINAL_ID";

/// What a command prints, as far as it is read.
struct Output {
    kept: Arc<Mutex<Kept>>,
    reader: std::thread::JoinHandle<()>,
    /// Closes when all is read.
    open: Receiver<()>,
}

#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    truncated: bool,
}

impl Kept {
    fn add(&mut self, bytes: &[u8], cap: usize) {
        let room = cap.saturating_sub(self.bytes.len()).min(bytes.len());
        self.bytes.extend_from_slice(&bytes[..room]);
        self.truncated |= room < bytes.len();
    }

    fn text(&self, cap: usize) -> String {
        let mut text = String::from_utf8_lossy(&self.bytes).into_owned();
        if self.truncated {
            text.push_str(&format!(
                "\n[apollo truncated plugin output after {cap} bytes]"
            ));
        }
        text
    }
}

impl Output {
    fn read(name: &str, mut from: impl Read + Send + 'static) -> io::Result<Self> {
        let kept = Arc::<Mutex<Kept>>::default();
        let (reading, open) = channel();
        let into = kept.clone();
        let reader = crate::thread_spawn::spawn_named(name, move || {
            let _reading = reading;
            let mut buffer = [0u8; 8192];
            loop {
                match from.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => into
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .add(&buffer[..read], OUTPUT_MAX_BYTES),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        })?;
        Ok(Self { kept, reader, open })
    }

    /// What was printed until all is read, or until then.
    fn text(&self, until: Instant) -> String {
        let _ = self
            .open
            .recv_timeout(until.saturating_duration_since(Instant::now()));
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.text(OUTPUT_MAX_BYTES)
    }
}

/// Waits for the command. Gives its outputs, which can still be open.
fn finish(log: &mut PluginCommandLogInfo, mut child: Child) -> Vec<Output> {
    let outputs = match read_output(&mut child) {
        Ok(outputs) => outputs,
        Err(error) => {
            // A missing reader would leave the plugin writing into a closed pipe, so stop it
            // rather than report a misleading result.
            let _ = child.kill();
            let _ = child.wait();
            fail(log, format!("could not start output reader: {error}"));
            return Vec::new();
        }
    };
    let ended = child.wait();
    log.finished_unix_ms = Some(current_unix_ms());
    let until = Instant::now() + LAST_OUTPUT;
    let mut texts = outputs.iter().map(|output| output.text(until));
    log.stdout = Some(texts.next().unwrap_or_default());
    log.stderr = Some(texts.next().unwrap_or_default());
    match ended {
        Ok(status) => {
            log.exit_code = status.code();
            log.status = if status.success() {
                PluginCommandStatus::Succeeded
            } else {
                PluginCommandStatus::Failed
            };
        }
        Err(error) => fail(log, error.to_string()),
    }
    outputs
}

/// What the command prints to stdout and to stderr.
fn read_output(child: &mut Child) -> io::Result<Vec<Output>> {
    let closed = || io::Error::other("the command has no output");
    let stdout = child.stdout.take().ok_or_else(closed)?;
    let stderr = child.stderr.take().ok_or_else(closed)?;
    Ok(vec![
        Output::read("apollo-plugin-stdout", stdout)?,
        Output::read("apollo-plugin-stderr", stderr)?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log() -> PluginCommandLogInfo {
        PluginCommandLogInfo {
            log_id: "plugin-log-1".into(),
            plugin_id: "example.run".into(),
            action_id: None,
            event: None,
            command: vec!["sh".into()],
            status: PluginCommandStatus::Running,
            started_unix_ms: 1,
            finished_unix_ms: None,
            exit_code: None,
            stdout: None,
            stderr: None,
            error: None,
        }
    }

    #[test]
    fn output_is_capped_and_says_so() {
        let mut kept = Kept::default();
        kept.add(b"ab", 3);
        assert_eq!(kept.text(3), "ab");
        kept.add(b"cdef", 3);
        assert_eq!(
            kept.text(3),
            "abc\n[apollo truncated plugin output after 3 bytes]"
        );
    }

    #[test]
    fn a_run_whose_process_is_gone_was_interrupted_and_the_last_ones_are_kept() {
        let runs = Runs::private();
        let folder = runs.folder.join("example.run");
        std::fs::create_dir_all(&folder).unwrap();
        let old = std::time::SystemTime::now() - START_TIME;
        for number in 1..=KEPT as u64 {
            let path = folder.join(format!("{number}.run"));
            let log = PluginCommandLogInfo {
                log_id: format!("plugin-log-{number}"),
                ..log()
            };
            write(&path, &log).unwrap();
            let file = OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(old).unwrap();
        }
        let newest = folder.join(format!("{KEPT}.run"));
        let alive = File::open(&newest).unwrap();
        alive.lock_shared().unwrap();

        assert_eq!(runs.in_flight(), 1);
        let logs = runs.list(Some("example.run"), 2);
        assert_eq!(logs[0].status, PluginCommandStatus::Failed);
        assert_eq!(
            logs[0].error.as_deref(),
            Some("the plugin command was interrupted")
        );
        assert_eq!(logs[1].status, PluginCommandStatus::Running);
        assert_eq!(runs.list(Some("example.other"), 2), []);

        std::fs::write(folder.join(format!("{}.json", KEPT + 1)), "{}").unwrap();
        prune(&folder).unwrap();
        let mut left: Vec<_> = files_in(&folder).iter().map(|file| file.number).collect();
        left.sort_unstable();
        // The one that runs, and room for the next one.
        assert_eq!(left.len(), KEPT);
        assert_eq!((left[0], left[KEPT - 1]), (2, KEPT as u64 + 1));
        drop(runs);
        assert!(!folder.exists());
    }

    #[test]
    fn a_mark_is_made_once() {
        let runs = Runs::private();
        let marks = runs.folder.join(MARKS);
        std::fs::create_dir_all(&marks).unwrap();
        let log = |number: u32| {
            let mut log = crate::plugin_there::log_of("a.b", None, None, vec!["x".to_owned()]);
            log.log_id = format!("plugin-log-{number}");
            log
        };
        let mark = marks.join("e1-a.b-0");
        make_mark(&mark, &log(1)).unwrap();
        let again = make_mark(&mark, &log(2)).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        let kept: PluginCommandLogInfo =
            serde_json::from_slice(&std::fs::read(&mark).unwrap()).unwrap();
        assert_eq!(kept.log_id, "plugin-log-1");
        assert_eq!(std::fs::read_dir(&marks).unwrap().count(), 1);
        assert!(runs.list(None, 9).is_empty(), "a mark is no run");
        runs.forget_marks();
        assert!(mark.exists(), "somebody can still ask");
    }

    #[cfg(unix)]
    fn sh(script: &str, stdin: Stdio) -> Child {
        std::process::Command::new("sh")
            .args(["-c", script])
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_command_whose_output_nobody_can_read_is_stopped() {
        for readers in [0, 1] {
            let child = sh("sleep 30", Stdio::null());
            let started = std::time::Instant::now();
            crate::thread_spawn::test_hook::fail_spawns_after(readers, 1);
            let mut log = log();
            finish(&mut log, child);

            assert_eq!(log.exit_code, None);
            assert_eq!(log.status, PluginCommandStatus::Failed);
            let why = log.error.unwrap();
            assert!(why.starts_with("could not start output reader"), "{why}");
            assert!(started.elapsed() < Duration::from_secs(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_leaves_a_program_behind_keeps_no_place() {
        // The program keeps the output open for ever. `dash` gives what runs behind it another
        // input, so that it needs one with a number of its own.
        let mut child = sh("echo said; exec 3<&0; cat <&3 >&2 &", Stdio::piped());
        let stdin = child.stdin.take().unwrap();
        let mut log = log();
        let outputs = finish(&mut log, child);
        assert_eq!(log.status, PluginCommandStatus::Succeeded);
        assert_eq!(log.stdout.as_deref(), Some("said\n"));

        // It can still write, and somebody reads that.
        let mut stdin = stdin;
        stdin.write_all(&[b'.'; 200_000]).unwrap();
        drop(stdin);
        for output in outputs {
            output.reader.join().unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_run_ends_when_its_command_does() {
        // The background `cat` keeps both output pipes open after `sh` exits,
        // until the test closes its stdin.
        let mut child = sh("exec 3<&0; cat <&3 >/dev/null &", Stdio::piped());
        let stdin = child.stdin.take().unwrap();
        let pid = child.id().to_string();
        let releaser = std::thread::spawn(move || {
            // Hold the pipes until `sh` has exited and been reaped.
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline
                && std::process::Command::new("ps")
                    .args(["-p", &pid])
                    .stdout(Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(200));
            let released_unix_ms = current_unix_ms();
            drop(stdin);
            released_unix_ms
        });

        let mut log = log();
        finish(&mut log, child);
        let released_unix_ms = releaser.join().unwrap();

        assert_eq!(log.exit_code, Some(0));
        assert_eq!(log.status, PluginCommandStatus::Succeeded);
        assert!(log.finished_unix_ms.unwrap() <= released_unix_ms);
    }
}
