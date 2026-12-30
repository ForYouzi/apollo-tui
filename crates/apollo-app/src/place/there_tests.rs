//! Work on another machine: a real core with a home of its own, whose git also knows a repository
//! that isn't on this computer.

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use super::*;

/// A folder that only the git of the other machine knows.
const ONLY_THERE: &str = "/only/there/app";

const PROFILE: &str =
    "PATH=\"$HOME/bin:$PATH\"\nexport CLAUDE_CONFIG_DIR='/moved = there'\n";

pub(crate) struct Machine {
    pub(crate) root: PathBuf,
    program: PathBuf,
}

impl Machine {
    /// Makes it the place of this process. `None` without a core to test with.
    pub(crate) fn work_there(name: &str) -> Option<Self> {
        Self::work_on_system(name, std::env::consts::OS)
    }

    /// The same, where the other machine says that it has this system.
    fn work_on_system(name: &str, os: &str) -> Option<Self> {
        let folder = std::env::var_os("APOLLO_TEST_CORE")?;
        // The path of a socket has to be short.
        let root = PathBuf::from(format!("/var/tmp/ap-{name}-{}", std::process::id()));
        for folder in ["h/bin", "c", "s", "r"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let root = root.canonicalize().unwrap();
        std::fs::set_permissions(root.join("r"), PermissionsExt::from_mode(0o700)).unwrap();
        let machine = Self {
            root,
            program: PathBuf::from(folder).join("apollo-core"),
        };
        machine.write_git();
        let core = Core::connect(machine.command(&["connect"])).unwrap();
        let facts = Facts {
            os: os.into(),
            home: machine.root.join("h"),
            shell: "/opt/there/fish".into(),
            ..Facts::default()
        };
        work_at(Place::There { core, facts }).unwrap();
        Some(machine)
    }

    /// The git of the other machine.
    fn write_git(&self) {
        let git = self.root.join("h/bin/git");
        let script = format!(
            "#!/bin/sh\ncase \" $* \" in *{ONLY_THERE}*)\n\
             printf 'folder\\ntop {ONLY_THERE}\\nown {ONLY_THERE}/.git\\n'\n\
             printf 'common {ONLY_THERE}/.git\\nbranch topic\\ncounts 2\\t1\\n'\nexit ;;\nesac\n\
             PATH=/usr/bin:/bin exec git \"$@\"\n"
        );
        std::fs::write(&git, script).unwrap();
        std::fs::set_permissions(&git, PermissionsExt::from_mode(0o755)).unwrap();
        // Core gives programs the variables of a login shell.
        std::fs::write(self.root.join("h/.profile"), PROFILE).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let path = |name: &str| self.root.join(name);
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .env_clear()
            .envs([
                ("HOME", path("h")),
                ("XDG_CONFIG_HOME", path("c")),
                ("XDG_STATE_HOME", path("s")),
                ("XDG_RUNTIME_DIR", path("r")),
            ])
            .env("PATH", format!("{}:/usr/bin:/bin", path("h/bin").display()))
            .env("SHELL", "/bin/sh")
            .env("APC_SESSION", "acc-there");
        command
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.command(&["server", "stop"]).output();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn git(folder: &Path, args: &[&str]) {
    let done = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-C"])
        .arg(folder)
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
}

#[test]
fn files_and_programs_of_another_machine_are_used_through_its_core() {
    let Some(machine) = Machine::work_there("files") else {
        return;
    };
    let home = machine.root.join("h");
    let folder = place().expand_home("~/a b/c");
    assert_eq!(folder, home.join("a b/c"));
    place().make_folder(&folder).unwrap();
    place().make_folder(&folder).unwrap();
    assert_eq!(place().stat(&folder).unwrap(), Some(Kind::Folder));
    let file = folder.join("it's");
    assert_eq!(place().stat(&file).unwrap(), None);
    std::fs::write(&file, "text\n").unwrap();
    assert_eq!(place().stat(&file).unwrap(), Some(Kind::File));
    assert_eq!(place().read_text(&file).unwrap(), "text\n");

    let ended = place()
        .run(&Run {
            argv: &["sh", "-c", "pwd; echo \"$WHO $HOME\"; cat; exit 3"],
            env: &[("WHO", "me")],
            input: Some(b"in"),
            limit: Duration::from_secs(20),
            ..Run::default()
        })
        .unwrap();
    let home = home.display();
    assert_eq!(ended.text(), format!("{home}\nme {home}\nin"));
    assert_eq!((ended.code, ended.timed_out), (Some(3), false));
    let slow = Run {
        argv: &["sleep", "30"],
        limit: Duration::from_secs(1),
        ..Run::default()
    };
    assert!(place().run(&slow).unwrap().timed_out);
}

/// The same calls do the same here and there.
#[test]
fn files_are_found_written_and_removed_the_same_way() {
    let Some(machine) = Machine::work_there("write") else {
        return;
    };
    let here = Place::here();
    for (name, place) in [("here", &here), ("there", place())] {
        let root = machine.root.join(name);
        let file = root.join("new/a file");
        let link = root.join("link");
        place.write(&file, "é\n".as_bytes()).unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        place.write(&link, b"two").unwrap();
        let mode = || std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(), 0o600, "{name}");
        place.make_executable(&file).unwrap();
        assert_eq!(mode(), 0o755, "{name}");
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());

        let paths = [link.clone(), root.join("new"), root.join("nothing"), file.join("below")];
        let found: Vec<_> = place.look_at(&paths).into_iter().map(Result::unwrap).collect();
        let two = Found::File(b"two".to_vec());
        assert_eq!(found, [two, Found::Folder, Found::Nothing, Found::Nothing], "{name}");

        let folder = root.join("new");
        place.remove_empty_folder(&folder);
        assert!(file.exists(), "{name}");
        place.remove_file(&folder).unwrap_err();
        place.remove_file(&file).unwrap();
        place.remove_file(&file).unwrap();
        place.remove_empty_folder(&folder);
        assert!(!folder.exists(), "{name}");
    }
}

#[test]
fn variables_are_those_of_programs_there() {
    let Some(machine) = Machine::work_there("env") else {
        return;
    };
    // A test has a process of its own.
    std::env::set_var("CLAUDE_CONFIG_DIR", "/of/this/computer");
    let profile = machine.root.join("h/.profile");
    let told = place().variables(&["CLAUDE_CONFIG_DIR", "HOME", "NOT_SET"]).unwrap();
    let home = machine.root.join("h").display().to_string();
    let expected = [("CLAUDE_CONFIG_DIR", "/moved = there"), ("HOME", home.as_str())];
    let expected = expected.map(|(name, value)| (name.to_owned(), value.to_owned()));
    assert_eq!(told, expected.into(), "{profile:?}");
    let mine = std::process::id();
    let path = std::env::var("PATH").unwrap();
    let argv: Vec<String> = std::env::args().collect();
    let variable = |name| place().process_variable(mine, name, &argv);
    assert_eq!(variable("PATH"), Some(path));
    assert_eq!(variable("NOT_SET"), Some(String::new()));
    if cfg!(target_os = "macos") {
        // The system hides the variables of its own programs.
        let mut hidden = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let argv = ["/bin/sleep", "60"].map(str::to_owned);
        let found = place().process_variable(hidden.id(), "PATH", &argv);
        hidden.kill().unwrap();
        hidden.wait().unwrap();
        assert_eq!(found, None);
    }
    let here = Place::here().variables(&["CLAUDE_CONFIG_DIR", "NOT_SET"]).unwrap();
    assert_eq!(here.into_values().collect::<Vec<_>>(), ["/of/this/computer"]);
}

#[test]
fn a_repository_that_is_only_on_another_machine_is_known_by_its_git() {
    let Some(_machine) = Machine::work_there("only") else {
        return;
    };
    let folder = PathBuf::from(ONLY_THERE).join("src");
    assert!(crate::workspace::is_git_unknown(&folder));
    assert_eq!(crate::workspace::git_space_metadata(&folder), None);
    let limit = Duration::from_secs(20);
    crate::workspace::ask_git(std::slice::from_ref(&folder), limit).unwrap();
    assert!(!crate::workspace::is_git_unknown(&folder));
    let space = crate::workspace::git_space_metadata(&folder).unwrap();
    assert_eq!(space.repo_root, Path::new(ONLY_THERE));
    assert_eq!((space.repo_name.as_str(), space.is_linked_worktree), ("app", false));
    assert_eq!(crate::workspace::git_branch(&folder).as_deref(), Some("topic"));
    let (status, _) = crate::workspace::git_status_snapshot_for_cwd_with_demand(
        Path::new(ONLY_THERE),
        None,
        crate::workspace::GitStatusRefreshDemand::ALL,
    );
    assert_eq!((status.auto_label.as_str(), status.ahead_behind), ("app", Some((2, 1))));
}

#[test]
fn worktrees_of_another_machine_come_and_go_through_git() {
    let Some(machine) = Machine::work_there("trees") else {
        return;
    };
    let main = machine.root.join("h/app");
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "--quiet", "--initial-branch=main"]);
    git(&main, &["commit", "--quiet", "--allow-empty", "-m", "one"]);

    let root = crate::worktree::expand_tilde_absolute_path("~/trees");
    let checkout = crate::worktree::default_checkout_path(&root, "app", "feat/x");
    assert_eq!(checkout, machine.root.join("h/trees/app/feat-x"));
    place().make_folder(&place().parent(&checkout).unwrap()).unwrap();
    crate::worktree::run_worktree_add_command(&main, &checkout, "feat/x", "HEAD", false).unwrap();
    let listed = crate::worktree::list_existing_worktrees(&main, false).unwrap();
    let listed: Vec<_> = listed.iter().map(|one| one.path.clone()).collect();
    assert_eq!(listed, [main.clone(), checkout.clone()]);
    crate::workspace::ask_git(std::slice::from_ref(&checkout), Duration::from_secs(20)).unwrap();
    let space = crate::workspace::git_space_metadata(&checkout).unwrap();
    assert!(space.is_linked_worktree);
    assert_eq!(space.repo_name, "app");

    let remove = |force| {
        let command =
            crate::worktree::build_worktree_remove_command(&main, &checkout, force, false);
        crate::worktree::run_worktree_remove_command_with_recovery(
            &command, &main, &checkout, force, false,
        )
    };
    remove(false).unwrap();
    assert!(!checkout.exists());
    // What git doesn't know any more goes by force, if it is what is left of a worktree of this
    // repository.
    std::fs::create_dir(&checkout).unwrap();
    let leaves = |of: &std::path::Path| {
        let gone = of.join(".git/worktrees/feat-x");
        std::fs::write(checkout.join(".git"), format!("gitdir: {}\n", gone.display())).unwrap();
    };
    leaves(&machine.root.join("h/other"));
    remove(true).unwrap_err();
    assert!(checkout.exists());
    leaves(&main);
    remove(false).unwrap_err();
    assert!(checkout.exists());
    remove(true).unwrap();
    assert!(!checkout.exists());
}

#[test]
fn a_shell_of_another_machine_is_not_looked_for_here() {
    let Some(machine) = Machine::work_there("shell") else {
        return;
    };
    let argv = |default: &str, mode| {
        let config = crate::pane::PaneShellConfig::new(default, mode);
        crate::pane::shell_argv(config).unwrap()
    };
    use crate::config::ShellModeConfig::{Login, NonLogin};
    assert_eq!(argv("", Login), None, "core knows the login shell");
    assert_eq!(argv("", NonLogin).unwrap(), ["/opt/there/fish"]);
    assert_eq!(argv("nu-there", Login).unwrap(), ["nu-there"]);
    assert_eq!(argv("/opt/there/zsh", Login).unwrap(), ["/opt/there/zsh", "-l"]);
    let home = machine.root.join("h");
    assert_eq!(crate::workspace::fallback_label_from_cwd(&home), "~");
    assert_eq!(place().home().as_ref(), Some(&home));
    assert_eq!(place().start_folder(), home);
}

#[tokio::test]
async fn what_goes_to_a_program_on_windows_is_for_windows() {
    let Some(_machine) = Machine::work_on_system("win", "windows") else {
        return;
    };
    let (runtime, mut typed) = crate::pane::PaneRuntime::test_with_channel(80, 24);
    runtime.try_send_paste("one\ntwo".into()).unwrap();
    assert_eq!(typed.try_recv().unwrap(), "one\r\ntwo");
}

#[test]
fn core_runs_a_line_as_it_is_written() {
    let Some(machine) = Machine::work_there("line") else {
        return;
    };
    let Place::There { core, .. } = place() else {
        panic!("it works here");
    };
    let mut command = portable_pty::CommandBuilder::new_default_prog();
    command.cwd(machine.root.join("h"));
    let launch = crate::core::Launch {
        command: &command,
        line: Some(r#"echo "a  b" 'c'; echo "a  b" 'c' >line.new; mv line.new line"#),
        unset: &[],
        scrollback_bytes: 1_000_000,
        labels: BTreeMap::new(),
        temporary: true,
    };
    let view = crate::core::Attach {
        cols: 80,
        rows: 24,
        cell: (0, 0),
        theme: Default::default(),
        appearance: None,
    };
    crate::core::run(core, &launch, &view).unwrap();
    let file = machine.root.join("h/line");
    let end = Instant::now() + Duration::from_secs(20);
    while !file.exists() {
        assert!(Instant::now() < end, "the line did not run");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(std::fs::read_to_string(file).unwrap(), "a  b c\n");
}

#[test]
fn a_plugin_pane_there_does_not_look_for_its_program_here() {
    let Some(machine) = Machine::work_on_system("prog", "windows") else {
        return;
    };
    let root = machine.root.join("plugin");
    let program = |program: &str| place().program(program, &root).display().to_string();
    assert_eq!(program("node"), "node");
    assert_eq!(program(r"C:\tools\a.exe"), r"C:\tools\a.exe");
    for relative in [r".\bin\tool.exe", r"bin\tool.exe"] {
        let found = program(relative);
        assert!(found.starts_with(root.to_str().unwrap()), "{found}");
        assert!(found.ends_with(r"bin\tool.exe") && !found.contains(r".\"), "{found}");
    }
}
