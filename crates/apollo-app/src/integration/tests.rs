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
        let states = hook_states();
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
        let all = integration_recommendations();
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
    assert_eq!(claude(NotInstalled), (cfg!(unix), cfg!(unix)));

    let settings = home.write(".claude/settings.json", "{\"theme\": \"dark\"}\n");
    let told = install_target(IntegrationTarget::Claude).unwrap();
    let hook = home.folder.join(".claude/hooks");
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
    assert!(is_program(&hook));
    assert!(fs::read_to_string(&settings)
        .unwrap()
        .contains("apollo-agent-state"));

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
        "{\"theme\": \"dark\",\"hooks\": {}}\n"
    );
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
    let plan = Plan {
        steps: vec![Step::Change {
            path: home.write("mine", "new").to_string_lossy().into_owned(),
            before: Some(b"old".to_vec()),
            after: b"ours".to_vec(),
        }],
        ..Plan::default()
    };
    let error = carry_out(plan).unwrap_err().to_string();
    assert!(error.contains("changed meanwhile"), "{error}");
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
        assert!(!commands_of(agent_of(target)).is_empty());
    }
    assert_eq!(agent_with_hook("antigravity_cli"), Some(Agent::Antigravity));
    assert_eq!(agent_with_hook("letta"), Some(Agent::Letta));
    assert_eq!(agent_with_hook("gemini"), None);
}
