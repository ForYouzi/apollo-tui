use std::fs;
use super::*;

/// A home folder of its own, for as long as it lives.
struct Home {
    folder: PathBuf,
    before: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _lock: env::IntegrationEnvLock,
}

impl Home {
    fn new() -> Self {
        let lock = integration_env_lock();
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder =
            std::env::temp_dir().join(format!("apollo-hooks-{}-{time}", std::process::id()));
        fs::create_dir_all(folder.join("bin")).unwrap();
        let names = hooks::VARIABLES.iter().chain(&["PATH"]);
        let before = names.map(|name| (*name, std::env::var_os(name))).collect();
        for name in hooks::VARIABLES {
            std::env::remove_var(name);
        }
        std::env::set_var("HOME", &folder);
        std::env::set_var("PATH", folder.join("bin"));
        Self {
            folder,
            before,
            _lock: lock,
        }
    }

    fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.folder.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn state(&self, agent: Agent) -> IntegrationStatusKind {
        let states = hook_states().unwrap();
        let (_, hook) = states.iter().find(|(one, _)| *one == agent).unwrap();
        hook.state
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        for (name, value) in self.before.drain(..) {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_hook_is_written_updated_and_removed() {
    let home = Home::new();
    let claude = |state| {
        let all = integration_recommendations().unwrap();
        let one = all.into_iter().find(|one| one.label == "claude").unwrap();
        assert_eq!(one.state, state);
        (one.available, one.needs_install())
    };
    use IntegrationStatusKind::*;
    assert_eq!(claude(NotInstalled), (false, false));
    // Its folder is not there: nothing is written.
    assert!(install(Agent::Claude).is_err());

    let program = home.write("bin/claude", "");
    make_executable(&program).unwrap();
    assert_eq!(claude(NotInstalled), (true, true));

    let settings = home.write(".claude/settings.json", "{\"theme\": \"dark\"}\n");
    let told = install_target(IntegrationTarget::Claude).unwrap();
    let hook = home.folder.join(".claude").join("hooks");
    let hook = hook.join(format!(
        "apollo-agent-state.{}",
        if cfg!(windows) { "ps1" } else { "sh" }
    ));
    assert_eq!(claude(Current), (true, false));
    assert_eq!(
        told[0],
        format!("installed claude integration hook to {}", hook.display())
    );
    #[cfg(unix)]
    assert!(programs::is_program(&hook));
    // In Windows the line of the hook is encoded, whatever its folder is called.
    let line = if cfg!(windows) {
        "-EncodedCommand"
    } else {
        "apollo-agent-state"
    };
    assert!(fs::read_to_string(&settings).unwrap().contains(line));

    // One of an earlier version.
    let text = fs::read_to_string(&hook).unwrap();
    let old = text.replacen(
        "APOLLO_INTEGRATION_VERSION=1",
        "APOLLO_INTEGRATION_VERSION=0",
        1,
    );
    fs::write(&hook, old).unwrap();
    assert_eq!(claude(Outdated), (true, true));
    install(Agent::Claude).unwrap();
    assert_eq!(home.state(Agent::Claude), Current);

    uninstall_target(IntegrationTarget::Claude).unwrap();
    assert_eq!(home.state(Agent::Claude), NotInstalled);
    assert_eq!(
        fs::read_to_string(&settings).unwrap(),
        "{\"theme\": \"dark\"}\n"
    );
}

/// Makes a hook one of another version, and gives its text.
fn of_version(hook: &str, now: u32, other: u32) -> String {
    let mark = |number| format!("APOLLO_INTEGRATION_VERSION={number}");
    let text = fs::read_to_string(hook).unwrap();
    assert!(text.contains(&mark(now)), "{text}");
    let text = text.replacen(&mark(now), &mark(other), 1);
    fs::write(hook, &text).unwrap();
    text
}

#[test]
fn an_old_hook_with_a_file_that_is_gone_is_not_written_again() {
    let home = Home::new();
    fs::create_dir_all(home.folder.join(".config/opencode")).unwrap();
    install(Agent::OpenCode).unwrap();
    let machine = machine(place()).unwrap();
    let states = hook_states().unwrap();
    let hook = &states.iter().find(|(one, _)| *one == Agent::OpenCode).unwrap().1;
    let ours = |path: &String| {
        *path != hook.path && fs::read_to_string(path).is_ok_and(|text| text.contains("APOLLO_INTEGRATION_ID="))
    };
    let other = hooks::needs(Agent::OpenCode, &machine).into_iter().find(ours);
    let other = other.expect("it has more than one file of ours");
    let text = fs::read_to_string(&other).unwrap();

    let old = of_version(&hook.path, hook.expected, hook.expected - 1);
    fs::remove_file(&other).unwrap();
    assert!(renew_outdated().unwrap().is_empty());
    assert!(!Path::new(&other).exists());
    assert_eq!(fs::read_to_string(&hook.path).unwrap(), old);

    fs::write(&other, text).unwrap();
    assert_eq!(renew_outdated().unwrap(), [Agent::OpenCode]);
}

#[test]
fn an_old_hook_is_written_again_only_when_nothing_else_changes() {
    use IntegrationStatusKind::*;
    let home = Home::new();
    home.write(".claude/settings.json", "{\"theme\": \"dark\"}\n");
    fs::create_dir_all(home.folder.join(".codex")).unwrap();
    install(Agent::Claude).unwrap();
    let file = |name: &str| home.folder.join(".claude").join(name);
    let script = format!("apollo-agent-state.{}", if cfg!(windows) { "ps1" } else { "sh" });
    let hook = file("hooks").join(script);
    let (new, settings) = (fs::read_to_string(&hook).unwrap(), fs::read_to_string(file("settings.json")).unwrap());
    let version = hook_states().unwrap();
    let version = version.iter().find(|(agent, _)| *agent == Agent::Claude).unwrap().1.expected;
    let of_version = |number: u32| {
        let mark = |number| format!("APOLLO_INTEGRATION_VERSION={number}");
        fs::write(&hook, new.replacen(&mark(version), &mark(number), 1)).unwrap();
    };
    assert!(renew_outdated().unwrap().is_empty(), "nothing is old");

    of_version(version - 1);
    assert_eq!(renew_outdated().unwrap(), [Agent::Claude]);
    assert_eq!(fs::read_to_string(&hook).unwrap(), new);
    assert_eq!(fs::read_to_string(file("settings.json")).unwrap(), settings);
    assert_eq!(home.state(Agent::Codex), NotInstalled, "it was not there");

    // One of a newer Apollo.
    of_version(version + 1);
    assert!(renew_outdated().unwrap().is_empty());
    assert!(!fs::read_to_string(&hook).unwrap().contains(&format!("VERSION={version}\n")));

    // The person took it out of the settings, so these would change.
    of_version(version - 1);
    fs::write(file("settings.json"), "{\"theme\": \"dark\"}\n").unwrap();
    assert!(renew_outdated().unwrap().is_empty());
    assert_eq!(fs::read_to_string(file("settings.json")).unwrap(), "{\"theme\": \"dark\"}\n");
    assert_ne!(fs::read_to_string(&hook).unwrap(), new);
}

#[test]
fn a_file_that_cannot_be_changed_safely_stops_all() {
    let home = Home::new();
    let settings = home.write(".config/opencode/tui.jsonc", "{}");
    fs::hard_link(&settings, home.folder.join("linked")).unwrap();
    let error = install(Agent::OpenCode).unwrap_err().to_string();
    assert!(error.contains("multiple hard links"), "{error}");
    assert_eq!(fs::read_to_string(&settings).unwrap(), "{}");
    assert_eq!(
        home.state(Agent::OpenCode),
        IntegrationStatusKind::NotInstalled
    );

    // Somebody wrote after the plan was made.
    let path = home.write("mine", "new").to_string_lossy().into_owned();
    let change = Step::Change {
        path: path.clone(),
        before: Some(b"old".to_vec()),
        after: b"ours".to_vec(),
    };
    let put = |before: Option<&[u8]>| Step::Put {
        path: path.clone(),
        before: before.map(<[u8]>::to_vec),
        bytes: b"ours".to_vec(),
        program: true,
    };
    for step in [change, put(Some(b"old")), put(None)] {
        let plan = Plan {
            steps: vec![step],
            ..Plan::default()
        };
        let error = carry_out(place(), plan).unwrap_err();
        assert_eq!(error.kind(), CHANGED, "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }
    let mine = home.folder.join("mine");
    let remove = |before: &[u8]| {
        let step = Step::Remove {
            path: mine.to_string_lossy().into_owned(),
            before: before.to_vec(),
        };
        let steps = vec![step];
        carry_out(
            place(),
            Plan {
                steps,
                ..Plan::default()
            },
        )
    };
    assert_eq!(remove(b"old").unwrap_err().kind(), CHANGED);
    assert_eq!(fs::read_to_string(&mine).unwrap(), "new");
    remove(b"new").unwrap();
    // It is gone already.
    remove(b"new").unwrap();
    assert!(!mine.exists());
}

#[cfg(unix)]
#[test]
fn a_link_to_the_settings_stays_a_link() {
    let home = Home::new();
    let real = home.write("dotfiles/settings.json", "{}\n");
    fs::create_dir_all(home.folder.join(".claude")).unwrap();
    let link = home.folder.join(".claude/settings.json");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    install(Agent::Claude).unwrap();
    assert_eq!(fs::read_link(&link).unwrap(), real);
    assert!(fs::read_to_string(&real).unwrap().contains("SessionStart"));
}

#[test]
fn every_target_of_the_api_has_a_hook() {
    for target in IntegrationTarget::ALL {
        let name = integration_target_label(target);
        assert_eq!(agent_with_hook(name), Some(agent_of(target)));
    }
    assert_eq!(agent_with_hook("antigravity_cli"), Some(Agent::Antigravity));
    assert_eq!(agent_with_hook("letta"), Some(Agent::Letta));
    assert_eq!(agent_with_hook("gemini"), None);
}

/// The same on another machine, whose files and programs only its core reaches.
#[cfg(unix)]
#[test]
fn hooks_are_put_on_another_machine_through_its_core() {
    use crate::place::there_tests::Machine;

    let Some(there) = Machine::work_there("hooks") else {
        return;
    };
    let home = there.root.join("h");
    let write = |path: &str, text: &str| {
        let path = home.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    };
    let program = |path: &str, text: &str| make_executable(&write(path, text)).unwrap();
    let qwen = || {
        let all = integration_recommendations().unwrap();
        let one = all.into_iter().find(|one| one.label == "qwen").unwrap();
        (one.available, one.state)
    };
    use IntegrationStatusKind::*;
    assert_eq!(qwen(), (false, NotInstalled));
    program("bin/qwen", "#!/bin/sh\n");
    assert_eq!(qwen(), (true, NotInstalled));

    // Its settings are a link, and stay one.
    let real = write("dotfiles/settings.json", "{\"theme\": \"dark\"}\n");
    fs::create_dir_all(home.join(".qwen")).unwrap();
    let link = home.join(".qwen/settings.json");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let told = install(Agent::Qwen).unwrap();
    assert!(
        told[0].contains(&home.join(".qwen").display().to_string()),
        "{told:?}"
    );
    assert_eq!(qwen(), (true, Current));
    assert_eq!(fs::read_link(&link).unwrap(), real);
    let text = fs::read_to_string(&real).unwrap();
    assert!(text.contains("\"theme\": \"dark\"") && text.contains("apollo-agent-session"));
    // An old one there waits for the person.
    let states = hook_states().unwrap();
    let hook = &states.iter().find(|(one, _)| *one == Agent::Qwen).unwrap().1;
    let old = of_version(&hook.path, hook.expected, hook.expected - 1);
    assert_eq!(qwen(), (true, Outdated));
    assert!(renew_outdated().unwrap().is_empty());
    assert_eq!(fs::read_to_string(&hook.path).unwrap(), old);
    uninstall(Agent::Qwen).unwrap();
    assert_eq!(qwen(), (true, NotInstalled));
    let text = fs::read_to_string(&real).unwrap();
    assert!(!text.contains("apollo-agent-session"), "{text}");

    let mine = write("mine", "new");
    let error = place().remove_same(&mine, b"old").unwrap_err();
    assert_eq!(error.kind(), CHANGED);
    assert_eq!(fs::read_to_string(&mine).unwrap(), "new");
    place().remove_same(&mine, b"new").unwrap();
    place().remove_same(&mine, b"new").unwrap();
    assert!(!mine.exists());

    // The variable of a login shell there moves the folder of Claude Code, and it is missing.
    let error = install(Agent::Claude).unwrap_err().to_string();
    assert!(error.contains("/moved = there"), "{error}");

    // Its login shell also says where settings are.
    let settings = write("../c/opencode/tui.jsonc", "{}");
    fs::hard_link(&settings, home.join("linked")).unwrap();
    let error = install(Agent::OpenCode).unwrap_err().to_string();
    assert!(error.contains("multiple hard links"), "{error}");
    assert_eq!(fs::read_to_string(&settings).unwrap(), "{}");

    // Codex keeps its program beside its settings, and Kimi is too old.
    program(
        ".codex/packages/standalone/releases/1/bin/codex",
        "#!/bin/sh\n",
    );
    let all = integration_recommendations().unwrap();
    assert!(all.iter().any(|one| one.label == "codex" && one.available));
    fs::create_dir_all(home.join(".kimi-code")).unwrap();
    program("bin/kimi", "#!/bin/sh\necho kimi-code 0.1.0\n");
    let error = install(Agent::Kimi).unwrap_err().to_string();
    assert!(error.contains("too old"), "{error}");
}

/// Somebody else writes the settings on the other machine between the look and the write.
#[cfg(unix)]
#[test]
fn what_somebody_else_writes_there_meanwhile_stays() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::place::there_tests::Machine;

    /// How often it wrote, and until when it does.
    static WROTE: AtomicUsize = AtomicUsize::new(0);
    static UNTIL: AtomicUsize = AtomicUsize::new(1);

    fn busy(agent: Agent, machine: &hooks::Machine, files: &dyn Files) -> Result<Plan, String> {
        let plan = hooks::install(agent, machine, files);
        let round = WROTE.load(Ordering::Relaxed);
        if round < UNTIL.load(Ordering::Relaxed) {
            WROTE.store(round + 1, Ordering::Relaxed);
            let settings = Path::new(&machine.home).join(".qwen/settings.json");
            fs::write(settings, format!("{{\"round\": {round}}}\n")).unwrap();
        }
        plan
    }

    let Some(there) = Machine::work_there("meanwhile") else {
        return;
    };
    let folder = there.root.join("h/.qwen");
    fs::create_dir_all(&folder).unwrap();
    let settings = || fs::read_to_string(folder.join("settings.json")).unwrap();
    // Nothing was there at the first look, and the second plan has what came.
    change(place(), Agent::Qwen, busy).unwrap();
    let text = settings();
    assert!(
        text.contains("\"round\": 0") && text.contains("apollo-agent-session"),
        "{text}"
    );

    // Without a hook in the settings, each plan has to change them.
    fs::write(folder.join("settings.json"), "{}\n").unwrap();
    UNTIL.store(usize::MAX, Ordering::Relaxed);
    let error = change(place(), Agent::Qwen, busy).unwrap_err().to_string();
    assert!(
        error.contains("settings.json was changed meanwhile"),
        "{error}"
    );
    assert_eq!(WROTE.load(Ordering::Relaxed), 1 + TRIES);
    assert_eq!(settings(), format!("{{\"round\": {TRIES}}}\n"));
}
