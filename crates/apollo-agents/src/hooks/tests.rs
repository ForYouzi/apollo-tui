//! The hooks on a disk: the plans are carried out as a client does it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::agents::{hook_path, settings_paths};
use super::config_edit::*;
use super::scripts::*;
use super::*;

thread_local! {
    /// The variables on the machine of this test.
    static ENV: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
}

fn set_var(name: &str, value: impl AsRef<std::ffi::OsStr>) {
    let value = value.as_ref().to_str().unwrap().to_owned();
    ENV.with_borrow_mut(|env| env.insert(name.to_owned(), value));
}

fn remove_var(name: &str) {
    ENV.with_borrow_mut(|env| env.remove(name));
}

fn var_os(name: &str) -> Option<std::ffi::OsString> {
    ENV.with_borrow(|env| env.get(name).map(Into::into))
}

fn clear() {
    ENV.with_borrow_mut(BTreeMap::clear);
}

fn unique_base() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("apollo-agents-{}-{number}", std::process::id()))
}

fn machine() -> Machine {
    let env = ENV.with_borrow(Clone::clone);
    Machine {
        os: Os::HERE,
        home: env.get("HOME").cloned().unwrap_or("/nowhere".into()),
        env,
    }
}

struct Disk;

impl Files for Disk {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn is_folder(&self, path: &str) -> Result<bool, String> {
        Ok(Path::new(path).is_dir())
    }
}

/// Does what a plan says, as a client does it.
fn carry_out(plan: &Plan) {
    for step in &plan.steps {
        match step {
            Step::Put { path, bytes, .. } => {
                fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
                fs::write(path, bytes).unwrap();
            }
            Step::Change {
                path,
                before,
                after,
            } => {
                assert_eq!(fs::read(path).ok(), *before);
                fs::write(path, after).unwrap();
            }
            Step::Remove { path } => fs::remove_file(path).unwrap(),
            Step::RemoveFolder { path } => {
                let _ = fs::remove_dir(path);
            }
        }
    }
}

/// What is asked for has to be in `needs`: a client on a network gets it at once.
struct Asked<'a>(&'a [String]);

impl Files for Asked<'_> {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        assert!(self.0.iter().any(|known| known == path), "{path}");
        Disk.read(path)
    }

    fn is_folder(&self, path: &str) -> Result<bool, String> {
        Disk.is_folder(path)
    }
}

#[derive(Debug)]
struct Done {
    hook_path: PathBuf,
    extension_path: PathBuf,
    plugin_path: PathBuf,
    plugin_dir: PathBuf,
    settings_path: PathBuf,
    hooks_path: PathBuf,
    config_path: PathBuf,
    tui_plugin_path: PathBuf,
    tui_config_path: PathBuf,
    cli_config_path: Option<PathBuf>,
    updated_tui_configs: Vec<PathBuf>,
    removed_hook_file: bool,
    removed_extension: bool,
    removed_plugin: bool,
    removed_plugin_dir: bool,
    removed_tui_plugin: bool,
    removed_config_file: bool,
    updated_settings: bool,
    updated_hooks: bool,
    updated_config: bool,
}

fn run(
    agent: Agent,
    plan: fn(Agent, &Machine, &dyn Files) -> Result<Plan, String>,
) -> io::Result<Done> {
    let machine = machine();
    let needs = needs(agent, &machine);
    let plan = plan(agent, &machine, &Asked(&needs)).map_err(io::Error::other)?;
    carry_out(&plan);
    if !plan.trouble.is_empty() {
        return Err(io::Error::other(plan.trouble.join("; ")));
    }
    let say = plan.say;
    let hook = PathBuf::from(hook_path(agent, &machine));
    let settings = settings_paths(agent, &machine);
    let setting = |at: usize| PathBuf::from(settings.get(at).cloned().unwrap_or_default());
    let removed = |path: &Path| {
        let ends = [
            format!(" at {}", path.display()),
            format!(" from {}", path.display()),
            format!(" in {}", path.display()),
        ];
        say.iter().any(|line| {
            (line.starts_with("removed") || line.starts_with("disabled"))
                && ends.iter().any(|end| line.ends_with(end))
        })
    };
    let told = |start: &str| -> Vec<PathBuf> {
        say.iter()
            .filter_map(|line| line.strip_prefix(start))
            .map(PathBuf::from)
            .collect()
    };
    let folder = PathBuf::from(machine.folder(agent));
    let hooks = setting(0);
    let config = setting(usize::from(agent == Agent::Codex));
    let tui = folder.join("apollo-tui-session.js");
    let plugin_dir = hook.parent().unwrap().to_owned();
    Ok(Done {
        removed_hook_file: removed(&hook),
        removed_extension: removed(&hook),
        removed_plugin: removed(&hook),
        removed_plugin_dir: removed(&plugin_dir),
        removed_tui_plugin: removed(&tui),
        removed_config_file: removed(&config),
        updated_settings: removed(&setting(0)),
        updated_hooks: removed(&hooks),
        updated_config: removed(&config),
        tui_config_path: told("ensured opencode tui plugin config at ")
            .pop()
            .unwrap_or_default(),
        updated_tui_configs: told("removed apollo opencode plugin entry from "),
        cli_config_path: (!say.iter().any(|line| line.contains("OpenCode V2")))
            .then(|| folder.join("cli.json")),
        settings_path: setting(0),
        hooks_path: hooks,
        config_path: config,
        tui_plugin_path: tui,
        plugin_dir,
        extension_path: hook.clone(),
        plugin_path: hook.clone(),
        hook_path: hook,
    })
}

fn status(agent: Agent) -> Hook {
    check(agent, &machine(), &Disk).unwrap().unwrap()
}

fn hook_command(path: &Path, action: Option<&str>) -> String {
    command::hook_command(Os::HERE, path.to_str().unwrap(), action)
}

/// The events that the hook of an agent has.
fn events(agent: Agent) -> Vec<(&'static str, &'static str)> {
    if agent == Agent::Antigravity {
        return vec![("PreInvocation", "session")];
    }
    let commands = agents::commands(agent).unwrap();
    commands
        .events
        .iter()
        .map(|(event, action)| (*event, action.unwrap_or_default()))
        .collect()
}

fn encoded(path: &Path, action: &str) -> String {
    command::encoded_hook_command(Os::HERE, path.to_str().unwrap(), action)
}

fn grok_config(path: &Path) -> Value {
    agents::grok_settings(Os::HERE, path.to_str().unwrap())
}

/// Takes the plugins out as a person would.
fn forget_plugin(path: &Path, key: &str) {
    let mut settings: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let plugins = settings[key].as_array_mut().unwrap();
    plugins.retain(|plugin| !plugin.to_string().contains("apollo"));
    fs::write(path, settings.to_string()).unwrap();
}

fn folder(agent: Agent) -> PathBuf {
    machine().folder(agent).into()
}

struct Status {
    target: Agent,
    path: PathBuf,
    state: HookState,
}

fn statuses() -> Vec<Status> {
    AGENTS
        .into_iter()
        .map(|target| (target, status(target)))
        .map(|(target, hook)| Status {
            target,
            path: hook.path.into(),
            state: hook.state,
        })
        .collect()
}

fn kimi_hook_command(hook_path: &Path, action: &str) -> String {
    hook_command(hook_path, Some(action))
}

fn kimi_config_hooks(config: &str) -> Vec<toml::Value> {
    let parsed: toml::Value = toml::from_str(config).unwrap();
    parsed
        .get("hooks")
        .and_then(toml::Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn assert_kimi_hook(
    config: &str,
    hook_path: &Path,
    event: &str,
    matcher: Option<&str>,
    action: &str,
) {
    let command = kimi_hook_command(hook_path, action);
    let hooks = kimi_config_hooks(config);
    assert!(
        hooks.iter().any(|hook| {
            hook.get("event").and_then(toml::Value::as_str) == Some(event)
                && hook.get("matcher").and_then(toml::Value::as_str) == matcher
                && hook.get("command").and_then(toml::Value::as_str) == Some(command.as_str())
                && hook.get("timeout").and_then(toml::Value::as_integer) == Some(10)
        }),
        "missing kimi hook for {event} ({matcher:?}) -> {action}"
    );
}

#[test]
fn install_pi_writes_embedded_asset_to_pi_extensions_dir() {
    let base = unique_base();
    let home = base.join("home");
    let ext_dir = home.join(".pi/agent/extensions");
    fs::create_dir_all(&ext_dir).unwrap();
    set_var("HOME", &home);

    let path = run(Agent::Pi, install).unwrap().hook_path;
    let content = fs::read_to_string(&path).unwrap();

    assert_eq!(path, ext_dir.join("apollo-agent-state.ts"));
    assert_eq!(content, plugin(Plugin::Pi));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_pi_creates_extensions_dir_when_agent_dir_exists() {
    let base = unique_base();
    let home = base.join("home");
    let agent_dir = home.join(".pi/agent");
    fs::create_dir_all(&agent_dir).unwrap();
    set_var("HOME", &home);

    let path = run(Agent::Pi, install).unwrap().hook_path;

    assert_eq!(
        path,
        agent_dir.join("extensions").join("apollo-agent-state.ts")
    );
    assert!(path.is_file());

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_pi_uses_pi_coding_agent_dir_env() {
    let base = unique_base();
    let agent_dir = base.join("custom-pi-agent");
    let ext_dir = agent_dir.join("extensions");
    fs::create_dir_all(&ext_dir).unwrap();
    set_var("PI_CODING_AGENT_DIR", &agent_dir);

    let path = run(Agent::Pi, install).unwrap().hook_path;

    assert_eq!(path, ext_dir.join("apollo-agent-state.ts"));

    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_pi_expands_tilde_in_pi_coding_agent_dir_env() {
    let base = unique_base();
    let home = base.join("home");
    let ext_dir = home.join("custom-pi-agent/extensions");
    fs::create_dir_all(&ext_dir).unwrap();
    set_var("HOME", &home);
    set_var("PI_CODING_AGENT_DIR", "~/custom-pi-agent");

    let path = run(Agent::Pi, install).unwrap().hook_path;

    assert_eq!(path, ext_dir.join("apollo-agent-state.ts"));

    remove_var("HOME");
    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_omp_writes_embedded_asset_to_omp_extensions_dir() {
    let base = unique_base();
    let home = base.join("home");
    let ext_dir = home.join(".omp/agent/extensions");
    fs::create_dir_all(&ext_dir).unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::Omp, install).unwrap();
    let content = fs::read_to_string(&installed.extension_path).unwrap();

    assert_eq!(
        installed.extension_path,
        ext_dir.join("apollo-omp-agent-state.ts")
    );
    assert_eq!(content, plugin(Plugin::Omp));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_omp_uses_pi_config_dir_env() {
    let base = unique_base();
    let home = base.join("home");
    let ext_dir = home.join("custom-omp/agent/extensions");
    fs::create_dir_all(&ext_dir).unwrap();
    set_var("HOME", &home);
    set_var("PI_CONFIG_DIR", "custom-omp");

    let installed = run(Agent::Omp, install).unwrap();

    assert_eq!(
        installed.extension_path,
        ext_dir.join("apollo-omp-agent-state.ts")
    );

    remove_var("HOME");
    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_omp_refuses_shared_pi_extension_directory() {
    let base = unique_base();
    let agent_dir = base.join("shared-agent");
    let ext_dir = agent_dir.join("extensions");
    let pi_extension = ext_dir.join("apollo-agent-state.ts");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::write(&pi_extension, plugin(Plugin::Pi)).unwrap();
    set_var("PI_CODING_AGENT_DIR", &agent_dir);
    set_var("PI_CONFIG_DIR", "ignored-omp-config");

    let err = run(Agent::Omp, install).unwrap_err().to_string();

    assert!(err.contains("Pi and OMP resolve to the same extension directory"));
    assert!(err.contains(&ext_dir.display().to_string()));
    assert!(pi_extension.is_file());
    assert!(!ext_dir.join("apollo-omp-agent-state.ts").exists());

    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_omp_creates_extensions_dir_when_agent_dir_exists() {
    let base = unique_base();
    let home = base.join("home");
    let agent_dir = home.join(".omp/agent");
    let ext_dir = agent_dir.join("extensions");
    fs::create_dir_all(&agent_dir).unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::Omp, install).unwrap();

    assert_eq!(
        installed.extension_path,
        ext_dir.join("apollo-omp-agent-state.ts")
    );
    assert!(ext_dir.is_dir());

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_omp_removes_embedded_extension_when_present() {
    let base = unique_base();
    let home = base.join("home");
    let ext_dir = home.join(".omp/agent/extensions");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::write(
        ext_dir.join("apollo-omp-agent-state.ts"),
        plugin(Plugin::Omp),
    )
    .unwrap();
    set_var("HOME", &home);

    let result = run(Agent::Omp, remove).unwrap();

    assert_eq!(
        result.extension_path,
        ext_dir.join("apollo-omp-agent-state.ts")
    );
    assert!(result.removed_extension);
    assert!(!result.extension_path.exists());

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_omp_errors_when_extension_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::Omp, install).unwrap_err().to_string();

    assert!(err.contains("omp extension directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_pi_removes_embedded_extension_when_present() {
    let base = unique_base();
    let home = base.join("home");
    let ext_dir = home.join(".pi/agent/extensions");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::write(ext_dir.join("apollo-agent-state.ts"), plugin(Plugin::Pi)).unwrap();
    set_var("HOME", &home);

    let result = run(Agent::Pi, remove).unwrap();

    assert_eq!(result.extension_path, ext_dir.join("apollo-agent-state.ts"));
    assert!(result.removed_extension);
    assert!(!result.extension_path.exists());

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_pi_errors_when_extension_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::Pi, install).unwrap_err().to_string();

    assert!(err.contains("pi extension directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_claude_writes_hook_and_updates_settings() {
    let base = unique_base();
    let home = base.join("home");
    let claude_dir = home.join(".claude");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::write(
        claude_dir.join("settings.json"),
        r#"{"permissions":{"allow":["Read"]},"hooks":{}}"#,
    )
    .unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::Claude, install).unwrap();
    let hook_content = fs::read_to_string(&installed.hook_path).unwrap();
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(&installed.settings_path).unwrap()).unwrap();

    assert_eq!(
        installed.hook_path,
        claude_dir
            .join("hooks")
            .join(script_name(Agent::Claude, Os::HERE))
    );
    assert_eq!(hook_content, script(Agent::Claude, Os::HERE));
    assert!(settings["permissions"]["allow"].is_array());
    assert_eq!(
        settings["hooks"]["SessionStart"][0]["matcher"],
        "^(startup|resume|clear|compact|fork)$"
    );
    assert!(
        settings["hooks"]["SessionStart"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains(" session")
    );
    assert!(settings["hooks"].get("UserPromptSubmit").is_none());
    assert!(settings["hooks"].get("PreToolUse").is_none());
    assert!(settings["hooks"].get("PermissionRequest").is_none());
    assert!(settings["hooks"].get("PostToolUse").is_none());
    assert!(settings["hooks"].get("PostToolUseFailure").is_none());
    assert!(settings["hooks"].get("SubagentStop").is_none());
    assert!(settings["hooks"].get("Stop").is_none());
    assert!(settings["hooks"].get("SessionEnd").is_none());

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_claude_uses_claude_config_dir_env() {
    let base = unique_base();
    let claude_dir = base.join("custom-claude");
    fs::create_dir_all(&claude_dir).unwrap();
    set_var("CLAUDE_CONFIG_DIR", &claude_dir);

    let installed = run(Agent::Claude, install).unwrap();

    assert_eq!(installed.settings_path, claude_dir.join("settings.json"));
    assert_eq!(
        installed.hook_path,
        claude_dir
            .join("hooks")
            .join(script_name(Agent::Claude, Os::HERE))
    );

    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn integration_reinstall_and_uninstall_preserve_existing_agent_hooks() {
    let root = unique_base();
    let previous = var_os("CLAUDE_CONFIG_DIR");
    let config = root.join(".claude");
    let hooks = config.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let existing = hooks.join(script_name(Agent::Claude, Os::HERE).replace("apollo-", "other-"));
    let managed = hooks.join(script_name(Agent::Claude, Os::HERE));
    let bytes = b"# existing integration, never executed in this test\n";
    std::fs::write(&existing, bytes).unwrap();
    let entry = serde_json::json!({
        "matcher": "^(startup|resume|clear|compact|fork)$",
        "hooks": [{"type":"command", "command":hook_command(&existing, Some("session")), "timeout":10}]
    });
    let settings = config.join("settings.json");
    let original =
        serde_json::json!({"permissions":{"allow":["Read"]}, "hooks":{"SessionStart":[&entry]}});
    std::fs::write(&settings, original.to_string()).unwrap();
    let read_settings =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&settings).unwrap()).unwrap();

    set_var("CLAUDE_CONFIG_DIR", &config);
    for installing in [true, true, false] {
        if installing {
            run(Agent::Claude, install).unwrap();
        } else {
            run(Agent::Claude, remove).unwrap();
        }
        assert_eq!(std::fs::read(&existing).unwrap(), bytes);
        assert_eq!(managed.is_file(), installing);
        let parsed = read_settings();
        if installing {
            let entries = parsed["hooks"]["SessionStart"].as_array().unwrap();
            assert_eq!(entries.len(), 2);
            assert_eq!(entries.iter().filter(|v| **v == entry).count(), 1);
        } else {
            assert_eq!(parsed, original);
        }
    }
    match previous {
        Some(value) => set_var("CLAUDE_CONFIG_DIR", value),
        None => remove_var("CLAUDE_CONFIG_DIR"),
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn install_claude_is_idempotent_for_hook_entries() {
    let base = unique_base();
    let home = base.join("home");
    let claude_dir = home.join(".claude");
    fs::create_dir_all(&claude_dir).unwrap();
    set_var("HOME", &home);

    run(Agent::Claude, install).unwrap();
    run(Agent::Claude, install).unwrap();

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(claude_dir.join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(
        settings["hooks"]["SessionStart"].as_array().unwrap().len(),
        1
    );
    assert!(settings["hooks"].get("UserPromptSubmit").is_none());
    assert!(settings["hooks"].get("PreToolUse").is_none());
    assert!(settings["hooks"].get("PermissionRequest").is_none());
    assert!(settings["hooks"].get("PostToolUse").is_none());
    assert!(settings["hooks"].get("PostToolUseFailure").is_none());
    assert!(settings["hooks"].get("SubagentStop").is_none());
    assert!(settings["hooks"].get("Stop").is_none());
    assert!(settings["hooks"].get("SessionEnd").is_none());

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_claude_errors_when_claude_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::Claude, install).unwrap_err().to_string();

    assert!(err.contains("claude directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_codex_writes_hook_and_updates_hooks_and_config() {
    let base = unique_base();
    let home = base.join("home");
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).unwrap();
    fs::write(codex_dir.join("config.toml"), "model = \"gpt-5.4\"\n").unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::Codex, install).unwrap();
    let hook_content = fs::read_to_string(&installed.hook_path).unwrap();
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(&installed.hooks_path).unwrap()).unwrap();
    let config = fs::read_to_string(&installed.config_path).unwrap();

    assert_eq!(
        installed.hook_path,
        codex_dir.join(script_name(Agent::Codex, Os::HERE))
    );
    assert_eq!(installed.hooks_path, codex_dir.join("hooks.json"));
    assert_eq!(installed.config_path, codex_dir.join("config.toml"));
    assert_eq!(hook_content, script(Agent::Codex, Os::HERE));
    assert!(
        hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains(" session")
    );
    assert!(hooks["hooks"].get("UserPromptSubmit").is_none());
    assert!(hooks["hooks"].get("PreToolUse").is_none());
    assert!(hooks["hooks"].get("PermissionRequest").is_none());
    assert!(hooks["hooks"].get("Stop").is_none());
    assert!(hooks["hooks"].get("Interrupt").is_none());
    assert!(config.contains("model = \"gpt-5.4\""));
    assert!(config.contains("[features]"));
    assert!(config.contains("hooks = true"));
    assert!(!config.contains("codex_hooks"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_codex_uses_codex_home_env() {
    let base = unique_base();
    let codex_dir = base.join("custom-codex");
    fs::create_dir_all(&codex_dir).unwrap();
    fs::write(codex_dir.join("config.toml"), "model = \"gpt-5.4\"\n").unwrap();
    set_var("CODEX_HOME", &codex_dir);

    let installed = run(Agent::Codex, install).unwrap();

    assert_eq!(
        installed.hook_path,
        codex_dir.join(script_name(Agent::Codex, Os::HERE))
    );
    assert_eq!(installed.hooks_path, codex_dir.join("hooks.json"));
    assert_eq!(installed.config_path, codex_dir.join("config.toml"));

    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_codex_is_idempotent_for_hook_entries_and_feature_flag() {
    let base = unique_base();
    let home = base.join("home");
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).unwrap();
    fs::write(
        codex_dir.join("config.toml"),
        "[features]\ncodex_hooks = false\nother = true\n",
    )
    .unwrap();
    set_var("HOME", &home);

    run(Agent::Codex, install).unwrap();
    run(Agent::Codex, install).unwrap();

    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(codex_dir.join("hooks.json")).unwrap()).unwrap();
    let config = fs::read_to_string(codex_dir.join("config.toml")).unwrap();

    assert_eq!(hooks["hooks"]["SessionStart"].as_array().unwrap().len(), 1);
    assert!(hooks["hooks"].get("UserPromptSubmit").is_none());
    assert!(hooks["hooks"].get("PreToolUse").is_none());
    assert!(hooks["hooks"].get("PermissionRequest").is_none());
    assert!(hooks["hooks"].get("Stop").is_none());
    assert!(hooks["hooks"].get("Interrupt").is_none());
    assert_eq!(config.matches("hooks = true").count(), 1);
    assert!(!config.contains("codex_hooks"));
    assert!(config.contains("other = true"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_codex_only_migrates_top_level_feature_flags() {
    let base = unique_base();
    let home = base.join("home");
    let codex_dir = home.join(".codex");
    fs::create_dir_all(&codex_dir).unwrap();
    fs::write(
            codex_dir.join("config.toml"),
            "profile = \"work\"\n\n[profiles.work.features]\nhooks = false\ncodex_hooks = false\n\n[features]\ncodex_hooks = true\nother = true\n",
        )
        .unwrap();
    set_var("HOME", &home);

    run(Agent::Codex, install).unwrap();

    let config = fs::read_to_string(codex_dir.join("config.toml")).unwrap();

    assert!(config.contains("[profiles.work.features]\nhooks = false\ncodex_hooks = false"));
    assert!(config.contains("[features]\nhooks = true\nother = true"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_codex_errors_when_config_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::Codex, install).unwrap_err().to_string();

    assert!(err.contains("codex config directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_kimi_writes_hook_and_updates_config() {
    let base = unique_base();
    let home = base.join("home");
    let kimi_dir = home.join(".kimi-code");
    fs::create_dir_all(&kimi_dir).unwrap();
    fs::write(
            kimi_dir.join("config.toml"),
            "default_model = \"moonshot\"\n\n[[hooks]]\nevent = \"Notification\"\nmatcher = \"task.completed\"\ncommand = \"echo keep\"\ntimeout = 3\n",
        )
        .unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::Kimi, install).unwrap();
    let hook_content = fs::read_to_string(&installed.hook_path).unwrap();
    let config = fs::read_to_string(&installed.config_path).unwrap();
    let hooks = kimi_config_hooks(&config);

    assert_eq!(
        installed.hook_path,
        kimi_dir
            .join("hooks")
            .join(script_name(Agent::Kimi, Os::HERE))
    );
    assert_eq!(installed.config_path, kimi_dir.join("config.toml"));
    assert_eq!(hook_content, script(Agent::Kimi, Os::HERE));
    assert_eq!(hooks.len(), KIMI_HOOK_EVENTS.len() + 1);
    assert!(config.contains("default_model = \"moonshot\""));
    assert!(config.contains("command = \"echo keep\""));
    assert!(config.contains(KIMI_CONFIG_BLOCK_BEGIN));
    assert!(config.contains(KIMI_CONFIG_BLOCK_END));
    for (event, matcher, action) in KIMI_HOOK_EVENTS {
        assert_kimi_hook(&config, &installed.hook_path, event, matcher, action);
    }

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn kimi_question_hooks_report_blocked_until_the_question_finishes() {
    assert!(KIMI_HOOK_EVENTS.contains(&("PreToolUse", Some("^AskUserQuestion$"), "blocked",)));
    assert!(KIMI_HOOK_EVENTS.contains(&("PostToolUse", Some("^AskUserQuestion$"), "working",)));
    assert!(KIMI_HOOK_EVENTS.contains(&(
        "PostToolUseFailure",
        Some("^AskUserQuestion$"),
        "working",
    )));
    assert!(KIMI_HOOK_EVENTS.contains(&(
        "PreToolUse",
        Some("^(?!AskUserQuestion$).*$"),
        "working",
    )));
}

#[test]
fn install_kimi_uses_kimi_code_home_env() {
    let base = unique_base();
    let kimi_dir = base.join("custom-kimi");
    fs::create_dir_all(&kimi_dir).unwrap();
    set_var("KIMI_CODE_HOME", &kimi_dir);

    let installed = run(Agent::Kimi, install).unwrap();

    assert_eq!(
        installed.hook_path,
        kimi_dir
            .join("hooks")
            .join(script_name(Agent::Kimi, Os::HERE))
    );
    assert_eq!(installed.config_path, kimi_dir.join("config.toml"));

    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_kimi_is_idempotent_for_config_block() {
    let base = unique_base();
    let home = base.join("home");
    let kimi_dir = home.join(".kimi-code");
    fs::create_dir_all(&kimi_dir).unwrap();
    set_var("HOME", &home);

    run(Agent::Kimi, install).unwrap();
    run(Agent::Kimi, install).unwrap();

    let config = fs::read_to_string(kimi_dir.join("config.toml")).unwrap();
    let hooks = kimi_config_hooks(&config);

    assert_eq!(config.matches(KIMI_CONFIG_BLOCK_BEGIN).count(), 1);
    assert_eq!(config.matches(KIMI_CONFIG_BLOCK_END).count(), 1);
    assert_eq!(hooks.len(), KIMI_HOOK_EVENTS.len());

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_kimi_removes_hook_and_config_block_preserves_other_hooks() {
    let base = unique_base();
    let home = base.join("home");
    let kimi_dir = home.join(".kimi-code");
    fs::create_dir_all(&kimi_dir).unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::Kimi, install).unwrap();
    fs::write(
            &installed.config_path,
            format!(
                "default_model = \"moonshot\"\n\n[[hooks]]\nevent = \"Notification\"\ncommand = \"echo keep\"\n\n{}",
                fs::read_to_string(&installed.config_path).unwrap()
            ),
        )
        .unwrap();

    let result = run(Agent::Kimi, remove).unwrap();
    let config = fs::read_to_string(kimi_dir.join("config.toml")).unwrap();
    let hooks = kimi_config_hooks(&config);

    assert!(result.removed_hook_file);
    assert!(result.updated_config);
    assert!(!result.hook_path.exists());
    assert!(config.contains("default_model = \"moonshot\""));
    assert!(config.contains("command = \"echo keep\""));
    assert!(!config.contains(KIMI_CONFIG_BLOCK_BEGIN));
    assert!(!config.contains(KIMI_CONFIG_BLOCK_END));
    assert_eq!(hooks.len(), 1);
    assert_eq!(
        hooks[0].get("event").and_then(toml::Value::as_str),
        Some("Notification")
    );

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_kimi_errors_when_config_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::Kimi, install).unwrap_err().to_string();

    assert!(err.contains("kimi code config directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_copilot_writes_hook_and_updates_settings() {
    let base = unique_base();
    let home = base.join("home");
    let copilot_dir = home.join(".copilot");
    fs::create_dir_all(&copilot_dir).unwrap();
    fs::write(
        copilot_dir.join("settings.json"),
        r#"{"theme":"dark","hooks":{"PreToolUse":[{"type":"command","command":"echo keep","timeoutSec":10}]}}"#,
    )
    .unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::GithubCopilot, install).unwrap();
    let hook_content = fs::read_to_string(&installed.hook_path).unwrap();
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(&installed.settings_path).unwrap()).unwrap();

    assert_eq!(
        installed.hook_path,
        copilot_dir
            .join("hooks")
            .join(script_name(Agent::GithubCopilot, Os::HERE))
    );
    assert_eq!(installed.settings_path, copilot_dir.join("settings.json"));
    assert_eq!(hook_content, script(Agent::GithubCopilot, Os::HERE));
    assert_eq!(settings["theme"], "dark");
    assert_eq!(settings["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert_eq!(settings["hooks"]["PreToolUse"][0]["command"], "echo keep");
    assert!(
        settings["hooks"]["SessionStart"][0][if cfg!(windows) { "powershell" } else { "bash" }]
            .as_str()
            .unwrap()
            .contains(script_name(Agent::GithubCopilot, Os::HERE))
    );

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_copilot_uses_copilot_home_env_and_is_idempotent() {
    let base = unique_base();
    let copilot_dir = base.join("custom-copilot");
    fs::create_dir_all(&copilot_dir).unwrap();
    set_var("COPILOT_HOME", &copilot_dir);

    let installed = run(Agent::GithubCopilot, install).unwrap();
    run(Agent::GithubCopilot, install).unwrap();

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(copilot_dir.join("settings.json")).unwrap())
            .unwrap();

    assert_eq!(
        installed.hook_path,
        copilot_dir
            .join("hooks")
            .join(script_name(Agent::GithubCopilot, Os::HERE))
    );
    assert_eq!(
        settings["hooks"]["SessionStart"].as_array().unwrap().len(),
        1
    );

    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_copilot_errors_when_config_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::GithubCopilot, install).unwrap_err().to_string();

    assert!(err.contains("copilot config directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_devin_writes_hook_and_updates_settings() {
    let base = unique_base();
    let xdg_config = base.join("xdg");
    let devin_dir = xdg_config.join("devin");
    fs::create_dir_all(&devin_dir).unwrap();
    fs::write(
        devin_dir.join("config.json"),
        r#"{"theme_mode":"dark","hooks":{}}"#,
    )
    .unwrap();
    set_var("XDG_CONFIG_HOME", &xdg_config);
    set_var("HOME", base.join("home"));

    let installed = run(Agent::Devin, install).unwrap();
    let hook_content = fs::read_to_string(&installed.hook_path).unwrap();
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(&installed.settings_path).unwrap()).unwrap();

    assert_eq!(
        installed.hook_path,
        devin_dir.join(script_name(Agent::Devin, Os::HERE))
    );
    assert_eq!(installed.settings_path, devin_dir.join("config.json"));
    assert_eq!(hook_content, script(Agent::Devin, Os::HERE));
    assert_eq!(settings["theme_mode"], "dark");
    for (event, action) in events(Agent::Devin) {
        let command = settings["hooks"][event][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(
            command.contains(script_name(Agent::Devin, Os::HERE)) && command.ends_with(action),
            "expected devin {event} hook command to end with {action}, got {command}"
        );
    }

    clear();
    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_devin_is_idempotent_for_hook_entries() {
    let base = unique_base();
    let xdg_config = base.join("xdg");
    let devin_dir = xdg_config.join("devin");
    fs::create_dir_all(&devin_dir).unwrap();
    set_var("XDG_CONFIG_HOME", &xdg_config);
    set_var("HOME", base.join("home"));

    run(Agent::Devin, install).unwrap();
    run(Agent::Devin, install).unwrap();

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(devin_dir.join("config.json")).unwrap()).unwrap();
    for (event, _) in events(Agent::Devin) {
        assert_eq!(
            settings["hooks"][event].as_array().unwrap().len(),
            1,
            "expected hooks.{event} to be idempotent"
        );
    }

    clear();
    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_devin_removes_apollo_hooks_and_preserves_others() {
    let base = unique_base();
    let xdg_config = base.join("xdg");
    let devin_dir = xdg_config.join("devin");
    fs::create_dir_all(&devin_dir).unwrap();
    set_var("XDG_CONFIG_HOME", &xdg_config);
    set_var("HOME", base.join("home"));

    run(Agent::Devin, install).unwrap();

    let hook_path = devin_dir.join(script_name(Agent::Devin, Os::HERE));
    let mut settings: Value =
        serde_json::from_str(&fs::read_to_string(devin_dir.join("config.json")).unwrap()).unwrap();
    settings["hooks"]["UserPromptSubmit"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "matcher": "*",
            "hooks": [{
                "type": "command",
                "command": "echo keep",
                "timeout": 10
            }]
        }));
    fs::write(
        devin_dir.join("config.json"),
        serde_json::to_string_pretty(&settings).unwrap(),
    )
    .unwrap();

    let result = run(Agent::Devin, remove).unwrap();
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(devin_dir.join("config.json")).unwrap()).unwrap();

    assert!(result.removed_hook_file);
    assert!(result.updated_settings);
    assert!(!hook_path.exists());
    assert_eq!(
        settings["hooks"]["UserPromptSubmit"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        settings["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"],
        "echo keep"
    );
    assert!(settings["hooks"].get("SessionStart").is_none());
    assert!(settings["hooks"].get("PreToolUse").is_none());
    assert!(settings["hooks"].get("PermissionRequest").is_none());
    assert!(settings["hooks"].get("Stop").is_none());
    assert!(settings["hooks"].get("SessionEnd").is_none());

    clear();
    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_devin_errors_when_config_dir_missing() {
    let base = unique_base();
    let xdg_config = base.join("xdg");
    fs::create_dir_all(&xdg_config).unwrap();
    set_var("XDG_CONFIG_HOME", &xdg_config);
    set_var("HOME", base.join("home"));

    let err = run(Agent::Devin, install).unwrap_err().to_string();
    assert!(err.contains("devin config directory not found"));

    clear();
    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_droid_writes_hook_to_settings() {
    let base = unique_base();
    let home = base.join("home");
    let droid_dir = home.join(".factory");
    fs::create_dir_all(&droid_dir).unwrap();
    fs::write(
        droid_dir.join("settings.json"),
        r#"{"theme":"factory-dark"}"#,
    )
    .unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::Droid, install).unwrap();
    let hook_content = fs::read_to_string(&installed.hook_path).unwrap();
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(&installed.settings_path).unwrap()).unwrap();

    assert_eq!(
        installed.hook_path,
        droid_dir
            .join("hooks")
            .join(script_name(Agent::Droid, Os::HERE))
    );
    assert_eq!(installed.settings_path, droid_dir.join("settings.json"));
    assert_eq!(hook_content, script(Agent::Droid, Os::HERE));
    assert_eq!(settings["theme"], "factory-dark");
    assert!(
        settings["hooks"]["SessionStart"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains(script_name(Agent::Droid, Os::HERE))
    );
    assert!(
        settings["hooks"]["SessionStart"][0]
            .get("matcher")
            .is_none()
    );
    for (event, action) in events(Agent::Droid) {
        let command = settings["hooks"][event][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(
            command.contains(script_name(Agent::Droid, Os::HERE)) && command.ends_with(action),
            "expected droid {event} hook command to end with {action}, got {command}"
        );
    }

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_droid_is_idempotent_for_hook_entries() {
    let base = unique_base();
    let home = base.join("home");
    let droid_dir = home.join(".factory");
    fs::create_dir_all(&droid_dir).unwrap();
    set_var("HOME", &home);

    run(Agent::Droid, install).unwrap();
    run(Agent::Droid, install).unwrap();

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(droid_dir.join("settings.json")).unwrap())
            .unwrap();
    for (event, _) in events(Agent::Droid) {
        assert_eq!(
            settings["hooks"][event].as_array().unwrap().len(),
            1,
            "expected hooks.{event} to be idempotent"
        );
    }

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_droid_errors_when_config_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::Droid, install).unwrap_err().to_string();

    assert!(err.contains("droid config directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

struct ConfigPathEnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl ConfigPathEnvGuard {
    fn new() -> Self {
        Self(
            [
                "HOME",
                "OPENCODE_CONFIG_DIR",
                "XDG_CONFIG_HOME",
                "XDG_STATE_HOME",
            ]
            .into_iter()
            .map(|key| (key, var_os(key)))
            .collect(),
        )
    }
}

impl Drop for ConfigPathEnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.0 {
            match value {
                Some(value) => set_var(key, value),
                None => remove_var(key),
            }
        }
    }
}

#[test]
fn config_dirs_follow_xdg_and_opencode_override_precedence() {
    let _env = ConfigPathEnvGuard::new();
    let base = unique_base();
    remove_var("OPENCODE_CONFIG_DIR");
    remove_var("XDG_CONFIG_HOME");
    let home = base.join("home");
    let xdg = base.join("xdg");
    let custom = base.join("custom");
    set_var("HOME", &home);

    assert_eq!(folder(Agent::OpenCode), home.join(".config/opencode"));
    assert_eq!(folder(Agent::Kilo), home.join(".config/kilo"));

    set_var("XDG_CONFIG_HOME", "");
    set_var("OPENCODE_CONFIG_DIR", "");
    assert_eq!(folder(Agent::OpenCode), home.join(".config/opencode"));
    assert_eq!(folder(Agent::Kilo), home.join(".config/kilo"));

    set_var("XDG_CONFIG_HOME", &xdg);
    assert_eq!(folder(Agent::OpenCode), xdg.join("opencode"));
    assert_eq!(folder(Agent::Kilo), xdg.join("kilo"));

    set_var("OPENCODE_CONFIG_DIR", &custom);
    assert_eq!(folder(Agent::OpenCode), custom);
    assert_eq!(folder(Agent::Kilo), xdg.join("kilo"));

    remove_var("XDG_CONFIG_HOME");
    assert_eq!(folder(Agent::OpenCode), custom);

    set_var("OPENCODE_CONFIG_DIR", "~/literal-opencode");
    assert_eq!(folder(Agent::OpenCode), PathBuf::from("~/literal-opencode"));

    remove_var("OPENCODE_CONFIG_DIR");
    set_var("XDG_CONFIG_HOME", "~/literal-xdg");
    assert_eq!(
        folder(Agent::OpenCode),
        PathBuf::from("~/literal-xdg/opencode")
    );
    assert_eq!(folder(Agent::Kilo), PathBuf::from("~/literal-xdg/kilo"));
}

#[test]
fn install_opencode_and_kilo_use_xdg_config_home() {
    let _env = ConfigPathEnvGuard::new();
    let base = unique_base();
    remove_var("OPENCODE_CONFIG_DIR");
    let home = base.join("home");
    let xdg = base.join("xdg");
    fs::create_dir_all(xdg.join("opencode")).unwrap();
    fs::create_dir_all(xdg.join("kilo")).unwrap();
    set_var("HOME", &home);
    set_var("XDG_CONFIG_HOME", &xdg);
    set_var("XDG_STATE_HOME", base.join("state"));

    let opencode = run(Agent::OpenCode, install).unwrap();
    let kilo = run(Agent::Kilo, install).unwrap();
    assert_eq!(
        opencode.plugin_path,
        xdg.join("opencode/plugins").join("apollo-agent-state.js")
    );
    assert_eq!(
        kilo.plugin_path,
        xdg.join("kilo/plugin").join("apollo-agent-state.js")
    );
    assert!(opencode.plugin_path.is_file());
    assert!(opencode.tui_plugin_path.is_file());
    assert!(kilo.plugin_path.is_file());
    assert!(!home.join(".config").exists());

    let statuses = statuses();
    for (target, path) in [
        (Agent::OpenCode, &opencode.plugin_path),
        (Agent::Kilo, &kilo.plugin_path),
    ] {
        let status = statuses
            .iter()
            .find(|status| status.target == target)
            .unwrap();
        assert_eq!(&status.path, path);
        assert_eq!(status.state, HookState::Current);
    }

    let removed_opencode = run(Agent::OpenCode, remove).unwrap();
    let removed_kilo = run(Agent::Kilo, remove).unwrap();
    assert_eq!(removed_opencode.plugin_path, opencode.plugin_path);
    assert_eq!(removed_kilo.plugin_path, kilo.plugin_path);
    assert!(removed_opencode.removed_plugin);
    assert!(removed_kilo.removed_plugin);

    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_opencode_writes_server_and_tui_plugins() {
    let base = unique_base();
    let home = base.join("home");
    let opencode_dir = home.join(".config/opencode");
    fs::create_dir_all(&opencode_dir).unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::OpenCode, install).unwrap();

    assert_eq!(
        installed.plugin_path,
        opencode_dir.join("plugins").join("apollo-agent-state.js")
    );
    assert_eq!(
        fs::read_to_string(&installed.plugin_path).unwrap(),
        plugin(Plugin::OpenCode)
    );
    assert_eq!(
        installed.tui_plugin_path,
        opencode_dir.join("apollo-tui-session.js")
    );
    assert_eq!(
        fs::read_to_string(&installed.tui_plugin_path).unwrap(),
        plugin(Plugin::OpenCodeTui)
    );
    assert_eq!(installed.tui_config_path, opencode_dir.join("tui.jsonc"));
    let tui_config: Value =
        serde_json::from_str(&fs::read_to_string(&installed.tui_config_path).unwrap()).unwrap();
    assert_eq!(tui_config["plugin"], json!(["./apollo-tui-session.js"]));
    let cli_config_path = installed
        .cli_config_path
        .expect("cli.json should be created when OpenCode has nothing to migrate");
    assert_eq!(cli_config_path, opencode_dir.join("cli.json"));
    let cli_config: Value =
        serde_json::from_str(&fs::read_to_string(&cli_config_path).unwrap()).unwrap();
    assert_eq!(cli_config["plugins"], json!(["./apollo-opencode"]));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn opencode_reuses_json_registration_in_symlinked_config_directory() {
    let base = unique_base();
    let home = base.join("home");
    let dotfiles = base.join("dotfiles");
    let dir = home.join(".config/opencode");
    fs::create_dir_all(home.join(".config")).unwrap();
    fs::create_dir_all(&dotfiles).unwrap();
    std::os::unix::fs::symlink(&dotfiles, &dir).unwrap();
    set_var("HOME", &home);
    let json_path = dir.join("tui.json");
    let original = "{\n  // User preferences\n  \"theme\":\"system\",\n  \"plugin\":[\"other\",[\"./apollo-tui-session.js\",{\"enabled\":true}]]\n}\n";
    fs::write(&json_path, original).unwrap();

    for _ in 0..2 {
        let installed = run(Agent::OpenCode, install).unwrap();
        assert_eq!(installed.tui_config_path, json_path);
        assert!(installed.cli_config_path.is_none());
        assert!(!dir.join("tui.jsonc").exists());
        assert_eq!(fs::read_to_string(&json_path).unwrap(), original);
        assert_eq!(status(Agent::OpenCode).state, HookState::Current);
    }

    // Older installs may have registered the same plugin in both files.
    let jsonc_path = dir.join("tui.jsonc");
    fs::write(
        &jsonc_path,
        r#"{"plugin":["./apollo-tui-session.js","another"]}"#,
    )
    .unwrap();
    assert_eq!(
        run(Agent::OpenCode, install).unwrap().tui_config_path,
        jsonc_path
    );
    let result = run(Agent::OpenCode, remove).unwrap();
    assert_eq!(
        result.updated_tui_configs,
        vec![jsonc_path.clone(), json_path.clone()]
    );
    let json = fs::read_to_string(&json_path).unwrap();
    assert!(json.contains("// User preferences"));
    assert!(!json.contains("apollo-tui-session.js"));
    assert!(json.contains("\"other\""));
    assert!(json.contains("\"system\""));
    assert_eq!(
        serde_json::from_str::<Value>(&fs::read_to_string(jsonc_path).unwrap()).unwrap(),
        json!({"plugin":["another"]})
    );
    assert!(
        run(Agent::OpenCode, remove)
            .unwrap()
            .updated_tui_configs
            .is_empty()
    );
    assert_eq!(fs::read_link(&dir).unwrap(), dotfiles);
    assert!(!result.plugin_path.exists());
    assert!(!result.tui_plugin_path.exists());
    remove_var("HOME");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn opencode_install_defers_v2_registration_while_migration_pending() {
    let base = unique_base();
    let home = base.join("home");
    let opencode_dir = home.join(".config/opencode");
    fs::create_dir_all(&opencode_dir).unwrap();
    fs::write(opencode_dir.join("tui.json"), "{}").unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::OpenCode, install).unwrap();

    assert!(installed.cli_config_path.is_none());
    assert!(!opencode_dir.join("cli.json").exists());
    assert!(
        opencode_dir
            .join("apollo-opencode")
            .join("tui.js")
            .is_file()
    );

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn opencode_v2_install_status_and_uninstall_preserve_cli_preferences() {
    let base = unique_base();
    let home = base.join("home");
    let dir = home.join(".config/opencode");
    fs::create_dir_all(&dir).unwrap();
    set_var("HOME", &home);
    let cli = dir.join("cli.json");
    fs::write(
        &cli,
        r#"{"theme":{"name":"catppuccin"},"plugins":["other"]}"#,
    )
    .unwrap();
    let installed = run(Agent::OpenCode, install).unwrap();
    assert_eq!(installed.cli_config_path, Some(cli.clone()));
    let status = || status(Agent::OpenCode).state;
    assert_eq!(status(), HookState::Current);
    let entry = dir.join("apollo-opencode").join("tui.js");
    assert_eq!(
        fs::read_to_string(&entry).unwrap(),
        plugin(Plugin::OpenCodeTui2)
    );
    fs::remove_file(&entry).unwrap();
    assert_eq!(status(), HookState::Outdated);
    run(Agent::OpenCode, install).unwrap();
    forget_plugin(&dir.join("cli.json"), "plugins");
    assert_eq!(status(), HookState::Outdated);
    run(Agent::OpenCode, install).unwrap();
    run(Agent::OpenCode, remove).unwrap();
    assert!(!entry.exists());
    assert_eq!(
        serde_json::from_str::<Value>(&fs::read_to_string(cli).unwrap()).unwrap(),
        json!({"theme":{"name":"catppuccin"},"plugins":["other"]})
    );
    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn opencode_json_config_validation_precedes_asset_changes() {
    let base = unique_base();
    let home = base.join("home");
    let dir = home.join(".config/opencode");
    fs::create_dir_all(dir.join("plugins")).unwrap();
    set_var("HOME", &home);
    let plugin = dir.join("plugins").join("apollo-agent-state.js");
    fs::write(&plugin, "previous integration").unwrap();
    let config = dir.join("tui.json");
    fs::write(&config, r#"{"plugin":{}}"#).unwrap();
    assert!(
        run(Agent::OpenCode, install)
            .unwrap_err()
            .to_string()
            .contains("plugin list")
    );
    assert_eq!(fs::read_to_string(&plugin).unwrap(), "previous integration");
    assert!(!dir.join("tui.jsonc").exists());
    assert!(!dir.join("apollo-tui-session.js").exists());
    remove_var("HOME");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn opencode_invalid_cli_config_does_not_overwrite_existing_plugins() {
    let base = unique_base();
    let home = base.join("home");
    let dir = home.join(".config/opencode");
    fs::create_dir_all(dir.join("plugins")).unwrap();
    set_var("HOME", &home);
    let plugin = dir.join("plugins").join("apollo-agent-state.js");
    fs::write(&plugin, "previous integration").unwrap();
    fs::write(dir.join("cli.json"), r#"{"plugins":{}}"#).unwrap();
    assert!(run(Agent::OpenCode, install).is_err());
    assert_eq!(fs::read_to_string(plugin).unwrap(), "previous integration");
    assert!(!dir.join("tui.jsonc").exists());
    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn opencode_status_requires_the_tui_plugin_and_config_entry() {
    let base = unique_base();
    let home = base.join("home");
    let opencode_dir = home.join(".config/opencode");
    fs::create_dir_all(&opencode_dir).unwrap();
    set_var("HOME", &home);
    let installed = run(Agent::OpenCode, install).unwrap();
    let status = || status(Agent::OpenCode).state;

    assert_eq!(status(), HookState::Current);
    fs::remove_file(&installed.tui_plugin_path).unwrap();
    assert_eq!(status(), HookState::Outdated);
    fs::write(&installed.tui_plugin_path, plugin(Plugin::OpenCodeTui)).unwrap();
    forget_plugin(&opencode_dir.join("tui.jsonc"), "plugin");
    assert_eq!(status(), HookState::Outdated);

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_opencode_removes_plugins_and_managed_tui_config_entry() {
    let base = unique_base();
    let home = base.join("home");
    let opencode_dir = home.join(".config/opencode");
    fs::create_dir_all(&opencode_dir).unwrap();
    set_var("HOME", &home);
    let installed = run(Agent::OpenCode, install).unwrap();

    let result = run(Agent::OpenCode, remove).unwrap();

    assert!(result.removed_plugin);
    assert!(result.removed_tui_plugin);
    assert_eq!(
        result.updated_tui_configs,
        vec![installed.tui_config_path.clone()]
    );
    assert!(!result.plugin_path.exists());
    assert!(!result.tui_plugin_path.exists());
    assert!(installed.tui_config_path.exists());
    let tui_config: Value =
        serde_json::from_str(&fs::read_to_string(&installed.tui_config_path).unwrap()).unwrap();
    assert_eq!(tui_config, json!({}));
    assert_eq!(installed.plugin_path, result.plugin_path);

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_opencode_invalid_tui_config_does_not_write_plugins() {
    let base = unique_base();
    let home = base.join("home");
    let opencode_dir = home.join(".config/opencode");
    fs::create_dir_all(&opencode_dir).unwrap();
    fs::write(opencode_dir.join("tui.jsonc"), r#"{"plugin":{}}"#).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::OpenCode, install).unwrap_err().to_string();

    assert!(err.contains("plugin list"));
    assert!(
        !opencode_dir
            .join("plugins")
            .join("apollo-agent-state.js")
            .exists()
    );
    assert!(!opencode_dir.join("apollo-tui-session.js").exists());

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_opencode_removes_plugins_when_tui_config_is_invalid() {
    let base = unique_base();
    let home = base.join("home");
    let opencode_dir = home.join(".config/opencode");
    let plugins_dir = opencode_dir.join("plugins");
    fs::create_dir_all(&plugins_dir).unwrap();
    let plugin_path = plugins_dir.join("apollo-agent-state.js");
    let tui_plugin_path = opencode_dir.join("apollo-tui-session.js");
    fs::write(&plugin_path, plugin(Plugin::OpenCode)).unwrap();
    fs::write(&tui_plugin_path, plugin(Plugin::OpenCodeTui)).unwrap();
    fs::write(opencode_dir.join("tui.jsonc"), "{\"plugin\":").unwrap();
    let json_path = opencode_dir.join("tui.json");
    fs::write(
        &json_path,
        r#"{"plugin":["./apollo-tui-session.js","other"]}"#,
    )
    .unwrap();
    set_var("HOME", &home);

    let err = run(Agent::OpenCode, remove).unwrap_err().to_string();

    assert!(err.contains("failed to parse OpenCode TUI config"));
    assert!(!plugin_path.exists());
    assert!(!tui_plugin_path.exists());
    assert_eq!(
        serde_json::from_str::<Value>(&fs::read_to_string(json_path).unwrap()).unwrap(),
        json!({"plugin":["other"]})
    );

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_opencode_errors_when_config_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::OpenCode, install).unwrap_err().to_string();

    assert!(err.contains("opencode config directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_kilo_writes_plugin_to_plugin_dir() {
    let base = unique_base();
    let home = base.join("home");
    let kilo_dir = home.join(".config/kilo");
    fs::create_dir_all(&kilo_dir).unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::Kilo, install).unwrap();
    let plugin_content = fs::read_to_string(&installed.plugin_path).unwrap();

    assert_eq!(
        installed.plugin_path,
        kilo_dir.join("plugin").join("apollo-agent-state.js")
    );
    assert_eq!(plugin_content, plugin(Plugin::Kilo));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_kilo_removes_plugin_when_present() {
    let base = unique_base();
    let home = base.join("home");
    let kilo_plugin_dir = home.join(".config/kilo/plugin");
    fs::create_dir_all(&kilo_plugin_dir).unwrap();
    fs::write(
        kilo_plugin_dir.join("apollo-agent-state.js"),
        plugin(Plugin::Kilo),
    )
    .unwrap();
    set_var("HOME", &home);

    let result = run(Agent::Kilo, remove).unwrap();

    assert!(result.removed_plugin);
    assert!(!result.plugin_path.exists());

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_kilo_errors_when_config_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::Kilo, install).unwrap_err().to_string();

    assert!(err.contains("kilo config directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_hermes_writes_plugin_and_enables_it() {
    let base = unique_base();
    let home = base.join("home");
    let hermes_dir = home.join(".hermes");
    fs::create_dir_all(&hermes_dir).unwrap();
    fs::write(hermes_dir.join("config.yaml"), "model:\n  provider: auto\n").unwrap();
    set_var("HOME", &home);

    let installed = run(Agent::Hermes, install).unwrap();
    let manifest = fs::read_to_string(installed.plugin_dir.join("plugin.yaml")).unwrap();
    let init = fs::read_to_string(installed.plugin_dir.join("__init__.py")).unwrap();
    let config = fs::read_to_string(&installed.config_path).unwrap();

    assert_eq!(
        installed.plugin_dir,
        hermes_dir.join("plugins").join("apollo-agent-state")
    );
    assert_eq!(manifest, HERMES_MANIFEST);
    assert_eq!(init, plugin(Plugin::Hermes));
    assert!(config.contains("plugins:\n  enabled:\n    - apollo-agent-state"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_hermes_is_idempotent_for_enabled_entry() {
    let base = unique_base();
    let home = base.join("home");
    let hermes_dir = home.join(".hermes");
    fs::create_dir_all(&hermes_dir).unwrap();
    fs::write(
        hermes_dir.join("config.yaml"),
        "plugins:\n  enabled:\n    - apollo-agent-state\n",
    )
    .unwrap();
    set_var("HOME", &home);

    run(Agent::Hermes, install).unwrap();
    run(Agent::Hermes, install).unwrap();

    let config = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();
    assert_eq!(config.matches("apollo-agent-state").count(), 1);

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_hermes_preserves_flat_plugin_list() {
    let base = unique_base();
    let home = base.join("home");
    let hermes_dir = home.join(".hermes");
    fs::create_dir_all(&hermes_dir).unwrap();
    fs::write(
        hermes_dir.join("config.yaml"),
        "plugins:\n  - platforms/discord\n",
    )
    .unwrap();
    set_var("HOME", &home);

    run(Agent::Hermes, install).unwrap();

    let config = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();
    assert_eq!(
        config,
        "plugins:\n  - apollo-agent-state\n  - platforms/discord\n"
    );

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_hermes_converts_flow_plugin_list_to_block_list() {
    let base = unique_base();
    let home = base.join("home");
    let hermes_dir = home.join(".hermes");
    fs::create_dir_all(&hermes_dir).unwrap();
    fs::write(
        hermes_dir.join("config.yaml"),
        "plugins: [platforms/discord]\n",
    )
    .unwrap();
    set_var("HOME", &home);

    run(Agent::Hermes, install).unwrap();

    let config = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();
    assert_eq!(
        config,
        "plugins:\n  - apollo-agent-state\n  - platforms/discord\n"
    );

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_hermes_converts_inline_enabled_list_to_block_list() {
    let config = update_hermes_enabled_plugin("plugins:\n  enabled: [example-plugin]\n", true);
    assert_eq!(
        config,
        "plugins:\n  enabled:\n    - apollo-agent-state\n    - example-plugin\n"
    );
}

#[test]
fn install_hermes_preserves_indentless_enabled_list() {
    let input = "plugins:\n  enabled:\n  - example-plugin\n  disabled:\n  - other-plugin\n";
    let actual = update_hermes_enabled_plugin(input, true);
    assert_eq!(
        actual,
        "plugins:\n  enabled:\n  - apollo-agent-state\n  - example-plugin\n  disabled:\n  - other-plugin\n",
        "new plugin must share the existing sequence indentation"
    );
}

#[test]
fn hermes_block_sequences_preserve_indentation_comments_and_siblings() {
    for key_indent in [2, 4] {
        for item_indent in [key_indent, key_indent + 2, key_indent + 4] {
            let key_padding = " ".repeat(key_indent);
            let item_padding = " ".repeat(item_indent);
            let header = format!("plugins:\n{key_padding}enabled: # selected plugins\n");
            let tail = format!(
                "{item_padding}# existing plugin\n{item_padding}- 'example-plugin' # keep\n\n{key_padding}disabled:\n{key_padding}- apollo-agent-state\nmodel: example"
            );
            let input = format!("{header}{tail}");
            let expected = format!("{header}{item_padding}- apollo-agent-state\n{tail}");
            let installed = update_hermes_enabled_plugin(&input, true);
            assert_eq!(installed, expected);
            assert_eq!(update_hermes_enabled_plugin(&installed, true), installed);
            assert_eq!(update_hermes_enabled_plugin(&installed, false), input);
            assert_eq!(update_hermes_enabled_plugin(&input, false), input);
        }
    }
    for indent in [0, 2, 4] {
        let padding = " ".repeat(indent);
        let input = format!(
            "plugins: # selected\n# keep comment\n{padding}- other-plugin\nmodel: example\n"
        );
        let installed = update_hermes_enabled_plugin(&input, true);
        assert_eq!(
            installed,
            format!(
                "plugins: # selected\n{padding}- apollo-agent-state\n# keep comment\n{padding}- other-plugin\nmodel: example\n"
            )
        );
        assert_eq!(update_hermes_enabled_plugin(&installed, true), installed);
        assert_eq!(update_hermes_enabled_plugin(&installed, false), input);
    }
}

#[test]
fn hermes_sequence_membership_is_scoped_to_direct_enabled_items() {
    for input in [
        "plugins:\n  disabled:\n  - apollo-agent-state\n  enabled:\n  - other\n",
        "plugins:\n  enabled:\n    - options:\n        - apollo-agent-state\n",
    ] {
        let expected = input.replacen(
            "  enabled:\n",
            if input.contains("options:") {
                "  enabled:\n    - apollo-agent-state\n"
            } else {
                "  enabled:\n  - apollo-agent-state\n"
            },
            1,
        );
        let installed = update_hermes_enabled_plugin(input, true);
        assert_eq!(installed, expected);
        assert_eq!(update_hermes_enabled_plugin(&installed, false), input);
        assert_eq!(update_hermes_enabled_plugin(input, false), input);
    }
}

#[test]
fn install_hermes_does_not_treat_disabled_as_a_flat_plugin_list() {
    let input = "plugins:\n    disabled:\n    - apollo-agent-state\nmodel: example\n";
    let installed = update_hermes_enabled_plugin(input, true);
    assert_eq!(
        installed,
        "plugins:\n    enabled:\n      - apollo-agent-state\n    disabled:\n    - apollo-agent-state\nmodel: example\n"
    );
    assert_eq!(update_hermes_enabled_plugin(&installed, true), installed);
    let uninstalled = update_hermes_enabled_plugin(&installed, false);
    assert_eq!(
        uninstalled,
        "plugins:\n    enabled: []\n    disabled:\n    - apollo-agent-state\nmodel: example\n"
    );
    assert_eq!(
        update_hermes_enabled_plugin(&uninstalled, false),
        uninstalled
    );
}

#[test]
fn uninstall_hermes_keeps_empty_sequences_and_removes_duplicate_direct_items() {
    for (input, expected) in [
        (
            "plugins:\n  enabled: # keep\n  - 'apollo-agent-state'\n  - apollo-agent-state # duplicate\n  disabled: []\n",
            "plugins:\n  enabled: [] # keep\n  disabled: []\n",
        ),
        (
            "plugins: # keep\n- apollo-agent-state\n",
            "plugins: [] # keep\n",
        ),
        (
            "plugins:\n    enabled: [apollo-agent-state, apollo-agent-state] # keep\n",
            "plugins:\n    enabled: [] # keep\n",
        ),
    ] {
        let uninstalled = update_hermes_enabled_plugin(input, false);
        assert_eq!(uninstalled, expected);
        assert_eq!(
            update_hermes_enabled_plugin(&uninstalled, false),
            uninstalled
        );
    }
}

#[test]
fn uninstall_hermes_preserves_bare_sequence_items() {
    for (header, indent) in [
        ("plugins:\n", ""),
        ("plugins:\n", "  "),
        ("plugins:\n  enabled:\n", "  "),
        ("plugins:\n  enabled:\n", "    "),
    ] {
        for indicator in ["-", "-   ", "- # keep"] {
            let remaining = format!("{indent}{indicator}\n{indent}  other-plugin\n");
            for plugin_first in [true, false] {
                let plugin = format!("{indent}- apollo-agent-state\n");
                let input = if plugin_first {
                    format!("{header}{plugin}{remaining}model: example\n")
                } else {
                    format!("{header}{remaining}{plugin}model: example\n")
                };
                let expected = format!("{header}{remaining}model: example\n");
                let uninstalled = update_hermes_enabled_plugin(&input, false);
                assert_eq!(uninstalled, expected, "input: {input}");
                assert_eq!(update_hermes_enabled_plugin(&uninstalled, false), expected);
                let installed = update_hermes_enabled_plugin(&uninstalled, true);
                assert_eq!(
                    installed,
                    format!("{header}{plugin}{remaining}model: example\n")
                );
            }
        }
    }
}

#[test]
fn uninstall_hermes_preserves_bare_item_in_config_file() {
    let base = unique_base();
    fs::create_dir_all(&base).unwrap();
    set_var("HERMES_HOME", &base);
    let config_path = base.join("config.yaml");
    let remaining =
        "plugins:\n  enabled:\n  -\n    other-plugin\n  disabled:\n  - disabled-plugin\n";
    fs::write(&config_path, remaining).unwrap();
    run(Agent::Hermes, install).unwrap();

    let result = run(Agent::Hermes, remove).unwrap();
    assert!(result.removed_plugin_dir);
    assert!(result.updated_config);
    assert_eq!(fs::read_to_string(&config_path).unwrap(), remaining);
    assert!(!run(Agent::Hermes, remove).unwrap().updated_config);

    remove_var("HERMES_HOME");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn uninstall_hermes_preserves_empty_sequence_node_properties() {
    for properties in [
        "&selected",
        "!!seq &selected",
        "&selected !!seq",
        "!<tag:yaml.org,2002:seq> &selected",
    ] {
        for (header, indent, alias) in [
            ("plugins:", "  ", "other: *selected\n"),
            ("plugins:\n  enabled:", "    ", "  disabled: *selected\n"),
        ] {
            let input =
                format!("{header} {properties} # keep\n{indent}- apollo-agent-state\n{alias}");
            let expected = format!("{header} {properties} [] # keep\n{alias}");
            let uninstalled = update_hermes_enabled_plugin(&input, false);
            assert_eq!(uninstalled, expected);
            assert_eq!(update_hermes_enabled_plugin(&uninstalled, false), expected);
            assert_eq!(update_hermes_enabled_plugin(&uninstalled, true), input);

            let flow =
                format!("{header} {properties} [apollo-agent-state, other-plugin] # keep\n{alias}");
            assert_eq!(
                update_hermes_enabled_plugin(&flow, false),
                format!("{header} {properties} # keep\n{indent}- other-plugin\n{alias}")
            );
        }
    }
}

#[test]
fn hermes_bare_plugin_items_use_the_continued_scalar() {
    for (header, indent) in [
        ("plugins:\n", ""),
        ("plugins:\n", "  "),
        ("plugins:\n  enabled:\n", "  "),
        ("plugins:\n  enabled:\n", "    "),
    ] {
        for indicator in ["-", "-   ", "- # plugin"] {
            for value in [
                "apollo-agent-state",
                "'apollo-agent-state'",
                "\"apollo-agent-state\" # installed",
            ] {
                let plugin = format!("{indent}{indicator}\n{indent}  {value}\n");
                let other = format!("{indent}-\n{indent}  other-plugin\n");
                for plugin_first in [true, false] {
                    let items = if plugin_first {
                        format!("{plugin}{other}")
                    } else {
                        format!("{other}{plugin}")
                    };
                    let input = format!("{header}{items}model: example\n");
                    assert_eq!(update_hermes_enabled_plugin(&input, true), input);
                    let expected = format!("{header}{other}model: example\n");
                    assert_eq!(update_hermes_enabled_plugin(&input, false), expected);
                    assert_eq!(update_hermes_enabled_plugin(&expected, false), expected);
                }
            }
        }
    }
    let input = "plugins:\n  enabled:\n  - # plugin\n    # keep comment\n\n    apollo-agent-state\n  - apollo-agent-state # duplicate\n  # keep trailing comment\n  disabled: []\n";
    assert_eq!(
        update_hermes_enabled_plugin(input, false),
        "plugins:\n  enabled: []\n    # keep comment\n\n  # keep trailing comment\n  disabled: []\n"
    );
}

#[test]
fn hermes_does_not_match_scalar_prefixes_or_nested_continuations() {
    for item in [
        "  - apollo-agent-state\n    other\n",
        "  -\n    apollo-agent-state\n    other\n",
        "  -\n    - apollo-agent-state\n",
    ] {
        let input = format!("plugins:\n  enabled:\n{item}  disabled: []\n");
        assert_eq!(update_hermes_enabled_plugin(&input, false), input);
        let installed = update_hermes_enabled_plugin(&input, true);
        assert_eq!(
            installed,
            format!("plugins:\n  enabled:\n  - apollo-agent-state\n{item}  disabled: []\n")
        );
        assert_eq!(update_hermes_enabled_plugin(&installed, false), input);
    }
}

#[test]
fn hermes_flow_sequence_edits_keep_following_comments() {
    for (input, expected) in [
        (
            "plugins: [other] # selected\n# keep following comment\nmodel: example\n",
            "plugins: # selected\n  - apollo-agent-state\n  - other\n# keep following comment\nmodel: example\n",
        ),
        (
            "plugins:\n    enabled: [other] # selected\n    # keep following comment\n    disabled: []\n",
            "plugins:\n    enabled: # selected\n      - apollo-agent-state\n      - other\n    # keep following comment\n    disabled: []\n",
        ),
    ] {
        assert_eq!(update_hermes_enabled_plugin(input, true), expected);
        assert_eq!(update_hermes_enabled_plugin(expected, true), expected);
    }
}

#[test]
fn hermes_install_and_uninstall_are_idempotent_with_indentless_config() {
    let base = unique_base();
    fs::create_dir_all(&base).unwrap();
    set_var("HERMES_HOME", &base);
    let input = "plugins:\n  enabled:\n  - example-plugin\n  disabled:\n  - other-plugin\n";
    let config_path = base.join("config.yaml");
    fs::write(&config_path, input).unwrap();

    let installed = run(Agent::Hermes, install).unwrap();
    let first = fs::read_to_string(&config_path).unwrap();
    assert_eq!(
        first,
        "plugins:\n  enabled:\n  - apollo-agent-state\n  - example-plugin\n  disabled:\n  - other-plugin\n"
    );
    assert!(installed.plugin_dir.join("__init__.py").is_file());
    run(Agent::Hermes, install).unwrap();
    assert_eq!(fs::read_to_string(&config_path).unwrap(), first);

    let uninstalled = run(Agent::Hermes, remove).unwrap();
    assert!(uninstalled.removed_plugin_dir);
    assert!(uninstalled.updated_config);
    assert_eq!(fs::read_to_string(&config_path).unwrap(), input);
    let again = run(Agent::Hermes, remove).unwrap();
    assert!(!again.removed_plugin_dir);
    assert!(!again.updated_config);
    assert_eq!(fs::read_to_string(&config_path).unwrap(), input);

    remove_var("HERMES_HOME");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn install_hermes_preserves_quoted_inline_enabled_items() {
    let config =
        update_hermes_enabled_plugin("plugins:\n  enabled: [\"null\", 'foo: bar']\n", true);
    assert_eq!(
        config,
        "plugins:\n  enabled:\n    - apollo-agent-state\n    - \"null\"\n    - 'foo: bar'\n"
    );
}

#[test]
fn install_hermes_preserves_inline_enabled_comment() {
    let config = update_hermes_enabled_plugin(
        "plugins:\n  enabled: [example-plugin] # managed locally\n",
        true,
    );
    assert_eq!(
        config,
        "plugins:\n  enabled: # managed locally\n    - apollo-agent-state\n    - example-plugin\n"
    );
}

#[test]
fn install_hermes_preserves_inline_plugins_comment() {
    let config =
        update_hermes_enabled_plugin("plugins: [platforms/discord] # managed locally\n", true);
    assert_eq!(
        config,
        "plugins: # managed locally\n  - apollo-agent-state\n  - platforms/discord\n"
    );
}

#[test]
fn install_hermes_is_idempotent_for_inline_enabled_list_entry() {
    let config = update_hermes_enabled_plugin(
        "plugins:\n  enabled: [apollo-agent-state, example-plugin]\n",
        true,
    );
    assert_eq!(
        config,
        "plugins:\n  enabled: [apollo-agent-state, example-plugin]\n"
    );
}

#[test]
fn install_hermes_is_idempotent_for_quoted_flat_plugin_entry() {
    let base = unique_base();
    let home = base.join("home");
    let hermes_dir = home.join(".hermes");
    fs::create_dir_all(&hermes_dir).unwrap();
    fs::write(
        hermes_dir.join("config.yaml"),
        "plugins:\n  - \"apollo-agent-state\" # installed by apollo\n",
    )
    .unwrap();
    set_var("HOME", &home);

    run(Agent::Hermes, install).unwrap();

    let config = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();
    assert_eq!(
        config,
        "plugins:\n  - \"apollo-agent-state\" # installed by apollo\n"
    );

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_hermes_removes_plugin_and_enabled_entry() {
    let base = unique_base();
    let home = base.join("home");
    let hermes_dir = home.join(".hermes");
    let plugin_dir = hermes_dir.join("plugins").join("apollo-agent-state");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(plugin_dir.join("__init__.py"), plugin(Plugin::Hermes)).unwrap();
    fs::write(
        hermes_dir.join("config.yaml"),
        "plugins:\n  enabled:\n    - other-plugin\n    - apollo-agent-state\n",
    )
    .unwrap();
    set_var("HOME", &home);

    let result = run(Agent::Hermes, remove).unwrap();
    let config = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();

    assert!(result.removed_plugin_dir);
    assert!(result.updated_config);
    assert!(!plugin_dir.exists());
    assert!(config.contains("    - other-plugin"));
    assert!(!config.contains("apollo-agent-state"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_hermes_preserves_flat_plugin_list() {
    let base = unique_base();
    let home = base.join("home");
    let hermes_dir = home.join(".hermes");
    let plugin_dir = hermes_dir.join("plugins").join("apollo-agent-state");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(plugin_dir.join("__init__.py"), plugin(Plugin::Hermes)).unwrap();
    fs::write(
        hermes_dir.join("config.yaml"),
        "plugins:\n  - other-plugin\n  - apollo-agent-state\n",
    )
    .unwrap();
    set_var("HOME", &home);

    let result = run(Agent::Hermes, remove).unwrap();
    let config = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();

    assert!(result.removed_plugin_dir);
    assert!(result.updated_config);
    assert_eq!(config, "plugins:\n  - other-plugin\n");

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_hermes_removes_flow_plugin_list_entry() {
    let base = unique_base();
    let home = base.join("home");
    let hermes_dir = home.join(".hermes");
    let plugin_dir = hermes_dir.join("plugins").join("apollo-agent-state");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(plugin_dir.join("__init__.py"), plugin(Plugin::Hermes)).unwrap();
    fs::write(
        hermes_dir.join("config.yaml"),
        "plugins: [other-plugin, apollo-agent-state]\n",
    )
    .unwrap();
    set_var("HOME", &home);

    let result = run(Agent::Hermes, remove).unwrap();
    let config = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();

    assert!(result.removed_plugin_dir);
    assert!(result.updated_config);
    assert_eq!(config, "plugins:\n  - other-plugin\n");

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_hermes_removes_inline_enabled_list_entry() {
    let config = update_hermes_enabled_plugin(
        "plugins:\n  enabled: [example-plugin, apollo-agent-state]\n",
        false,
    );
    assert_eq!(config, "plugins:\n  enabled:\n    - example-plugin\n");
}

#[test]
fn uninstall_hermes_preserves_quoted_inline_enabled_items() {
    let config = update_hermes_enabled_plugin(
        "plugins:\n  enabled: ['foo: bar', apollo-agent-state]\n",
        false,
    );
    assert_eq!(config, "plugins:\n  enabled:\n    - 'foo: bar'\n");
}

#[test]
fn uninstall_hermes_converts_single_inline_enabled_entry_to_empty_list() {
    let config = update_hermes_enabled_plugin("plugins:\n  enabled: [apollo-agent-state]\n", false);
    assert_eq!(config, "plugins:\n  enabled: []\n");
}

#[test]
fn uninstall_hermes_removes_commented_flat_plugin_entry() {
    let base = unique_base();
    let home = base.join("home");
    let hermes_dir = home.join(".hermes");
    let plugin_dir = hermes_dir.join("plugins").join("apollo-agent-state");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(plugin_dir.join("__init__.py"), plugin(Plugin::Hermes)).unwrap();
    fs::write(
        hermes_dir.join("config.yaml"),
        "plugins:\n  - other-plugin\n  - apollo-agent-state # installed by apollo\n",
    )
    .unwrap();
    set_var("HOME", &home);

    let result = run(Agent::Hermes, remove).unwrap();
    let config = fs::read_to_string(hermes_dir.join("config.yaml")).unwrap();

    assert!(result.removed_plugin_dir);
    assert!(result.updated_config);
    assert_eq!(config, "plugins:\n  - other-plugin\n");

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_hermes_errors_when_config_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    set_var("HOME", &home);

    let err = run(Agent::Hermes, install).unwrap_err().to_string();

    assert!(err.contains("hermes config directory not found"));

    remove_var("HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_qodercli_writes_hook_and_updates_settings() {
    let base = unique_base();
    let qoder_dir = base.join(".qoder");
    fs::create_dir_all(&qoder_dir).unwrap();
    fs::write(
        qoder_dir.join("settings.json"),
        r#"{"permissions":{"allow":["Read"]},"hooks":{}}"#,
    )
    .unwrap();
    set_var("QODER_CONFIG_DIR", &qoder_dir);

    let installed = run(Agent::Qodercli, install).unwrap();

    assert_eq!(
        installed.hook_path,
        qoder_dir
            .join("hooks")
            .join(script_name(Agent::Qodercli, Os::HERE))
    );
    assert_eq!(installed.settings_path, qoder_dir.join("settings.json"));
    assert!(installed.hook_path.is_file());

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(&installed.settings_path).unwrap()).unwrap();
    let hooks = settings
        .get("hooks")
        .and_then(Value::as_object)
        .expect("hooks should be present");
    for (event, action) in events(Agent::Qodercli) {
        assert!(
            hooks.contains_key(event),
            "expected hooks.{event} to be registered"
        );
        let command = hooks[event][0]["hooks"][0]["command"].as_str().unwrap();
        assert!(
            command.contains(script_name(Agent::Qodercli, Os::HERE)) && command.ends_with(action),
            "expected qodercli {event} hook command to end with {action}, got {command}"
        );
    }
    // Pre-existing settings keys must be preserved.
    assert!(settings.get("permissions").is_some());

    remove_var("QODER_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_qodercli_is_idempotent_for_hook_entries() {
    let base = unique_base();
    let qoder_dir = base.join(".qoder");
    fs::create_dir_all(&qoder_dir).unwrap();
    set_var("QODER_CONFIG_DIR", &qoder_dir);

    run(Agent::Qodercli, install).unwrap();
    run(Agent::Qodercli, install).unwrap();

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(qoder_dir.join("settings.json")).unwrap())
            .unwrap();
    let hooks = settings.get("hooks").and_then(Value::as_object).unwrap();
    for (event, _) in events(Agent::Qodercli) {
        let entries = hooks.get(event).and_then(Value::as_array).unwrap();
        assert_eq!(
            entries.len(),
            1,
            "expected hooks.{event} to contain exactly one entry, got {entries:?}"
        );
    }

    remove_var("QODER_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_qodercli_removes_apollo_hooks_and_preserves_others() {
    let base = unique_base();
    let qoder_dir = base.join(".qoder");
    fs::create_dir_all(&qoder_dir).unwrap();
    set_var("QODER_CONFIG_DIR", &qoder_dir);

    run(Agent::Qodercli, install).unwrap();
    // Inject a foreign hook entry the user might have configured by hand.
    let mut settings: Value =
        serde_json::from_str(&fs::read_to_string(qoder_dir.join("settings.json")).unwrap())
            .unwrap();
    settings["hooks"]["SessionStart"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "matcher": "*",
            "hooks": [{"type": "command", "command": "echo user-defined"}],
        }));
    fs::write(
        qoder_dir.join("settings.json"),
        serde_json::to_string_pretty(&settings).unwrap(),
    )
    .unwrap();

    let result = run(Agent::Qodercli, remove).unwrap();
    assert!(result.removed_hook_file);
    assert!(result.updated_settings);

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(qoder_dir.join("settings.json")).unwrap())
            .unwrap();
    let hooks = settings.get("hooks").and_then(Value::as_object).unwrap();
    let remaining = hooks.get("SessionStart").and_then(Value::as_array).unwrap();
    assert_eq!(remaining.len(), 1);
    let cmd = remaining[0]["hooks"][0]["command"].as_str().unwrap();
    assert_eq!(cmd, "echo user-defined");

    remove_var("QODER_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_qodercli_errors_when_config_dir_missing() {
    let base = unique_base();
    let missing = base.join(".qoder");
    set_var("QODER_CONFIG_DIR", &missing);

    let err = run(Agent::Qodercli, install).unwrap_err().to_string();
    assert!(
        err.contains("qodercli config directory not found"),
        "unexpected error: {err}"
    );

    remove_var("QODER_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_qwen_writes_session_hook_and_preserves_settings() {
    let base = unique_base();
    let qwen_dir = base.join(".qwen");
    fs::create_dir_all(&qwen_dir).unwrap();
    fs::write(
        qwen_dir.join("settings.json"),
        r#"{"permissions":{"allow":["Read"]},"hooks":{}}"#,
    )
    .unwrap();
    set_var("QWEN_HOME", &qwen_dir);

    let installed = run(Agent::Qwen, install).unwrap();

    assert_eq!(
        installed.hook_path,
        qwen_dir
            .join("hooks")
            .join(script_name(Agent::Qwen, Os::HERE))
    );
    assert_eq!(installed.settings_path, qwen_dir.join("settings.json"));
    assert!(installed.hook_path.is_file());

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(&installed.settings_path).unwrap()).unwrap();
    let entries = settings["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["matcher"], "*");
    assert_eq!(entries[0]["hooks"][0]["timeout"], 10_000);
    let command = entries[0]["hooks"][0]["command"].as_str().unwrap();
    assert!(command.contains(script_name(Agent::Qwen, Os::HERE)));
    assert!(command.ends_with("session"));
    assert!(settings.get("permissions").is_some());
    let hook_asset = fs::read_to_string(&installed.hook_path).unwrap();
    assert!(hook_asset.contains("APOLLO_INTEGRATION_ID=qwen"));
    assert_eq!(version_in(&hook_asset), Some(version(Agent::Qwen)));
    assert!(hook_asset.contains("agent=qwen"));

    run(Agent::Qwen, install).unwrap();
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(&installed.settings_path).unwrap()).unwrap();
    assert_eq!(
        settings["hooks"]["SessionStart"].as_array().unwrap().len(),
        1
    );

    remove_var("QWEN_HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_qwen_removes_only_apollo_hook() {
    let base = unique_base();
    let qwen_dir = base.join(".qwen");
    fs::create_dir_all(&qwen_dir).unwrap();
    set_var("QWEN_HOME", &qwen_dir);

    run(Agent::Qwen, install).unwrap();
    let settings_path = qwen_dir.join("settings.json");
    let mut settings: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
    settings["hooks"]["SessionStart"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "matcher": "resume",
            "hooks": [{"type": "command", "command": "echo user-defined"}],
        }));
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&settings).unwrap(),
    )
    .unwrap();

    let result = run(Agent::Qwen, remove).unwrap();
    assert!(result.removed_hook_file);
    assert!(result.updated_settings);

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
    let remaining = settings["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["hooks"][0]["command"], "echo user-defined");

    remove_var("QWEN_HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_qwen_errors_when_config_dir_missing() {
    let base = unique_base();
    let missing = base.join(".qwen");
    set_var("QWEN_HOME", &missing);

    let err = run(Agent::Qwen, install).unwrap_err().to_string();
    assert!(err.contains("qwen code config directory not found"));

    remove_var("QWEN_HOME");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_and_uninstall_letta_preserve_unrelated_settings_and_hooks() {
    let base = unique_base();
    let home = base.join("home");
    let letta_dir = home.join(".letta");
    fs::create_dir_all(&letta_dir).unwrap();
    let settings_path = letta_dir.join("settings.json");
    fs::write(
        &settings_path,
        r#"{"theme":"dark","hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"echo user"}]}]}}"#,
    )
    .unwrap();
    let previous_home = var_os("HOME");
    set_var("HOME", &home);

    let installed = run(Agent::Letta, install).unwrap();
    assert_eq!(
        installed.hook_path,
        letta_dir
            .join("hooks")
            .join(script_name(Agent::Letta, Os::HERE))
    );
    let first_install = fs::read_to_string(&settings_path).unwrap();
    let settings: Value = serde_json::from_str(&first_install).unwrap();
    let entries = settings["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["hooks"][0]["command"], "echo user");
    assert!(entries[1].get("matcher").is_none());
    assert_eq!(entries[1]["hooks"][0]["timeout"], 10_000);
    assert_eq!(entries[1]["hooks"][0]["quiet"], true);
    assert!(
        entries[1]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .ends_with("session")
    );
    assert_eq!(settings["theme"], "dark");

    run(Agent::Letta, install).unwrap();
    assert_eq!(fs::read_to_string(&settings_path).unwrap(), first_install);

    let result = run(Agent::Letta, remove).unwrap();
    assert!(result.removed_hook_file);
    assert!(result.updated_settings);
    assert!(!installed.hook_path.exists());
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
    assert_eq!(settings["theme"], "dark");
    let remaining = settings["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["hooks"][0]["command"], "echo user");

    if let Some(home) = previous_home {
        set_var("HOME", home);
    } else {
        remove_var("HOME");
    }
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_letta_errors_when_config_dir_missing() {
    let base = unique_base();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    let previous_home = var_os("HOME");
    set_var("HOME", &home);

    let err = run(Agent::Letta, install).unwrap_err().to_string();
    assert!(err.contains("letta code config directory not found"));

    if let Some(home) = previous_home {
        set_var("HOME", home);
    } else {
        remove_var("HOME");
    }
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_letta_does_not_publish_hook_when_settings_are_invalid() {
    let base = unique_base();
    let home = base.join("home");
    let letta_dir = home.join(".letta");
    fs::create_dir_all(&letta_dir).unwrap();
    fs::write(letta_dir.join("settings.json"), "not json").unwrap();
    let previous_home = var_os("HOME");
    set_var("HOME", &home);

    assert!(run(Agent::Letta, install).is_err());
    assert!(
        !letta_dir
            .join("hooks")
            .join(script_name(Agent::Letta, Os::HERE))
            .exists()
    );

    if let Some(home) = previous_home {
        set_var("HOME", home);
    } else {
        remove_var("HOME");
    }
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_cursor_writes_hook_and_updates_hooks_json() {
    let base = unique_base();
    let cursor_dir = base.join(".cursor");
    fs::create_dir_all(&cursor_dir).unwrap();
    fs::write(
        cursor_dir.join("hooks.json"),
        r#"{"version":1,"hooks":{"stop":[{"command":"echo keep-me"}]}}"#,
    )
    .unwrap();
    set_var("CURSOR_CONFIG_DIR", &cursor_dir);

    let installed = run(Agent::Cursor, install).unwrap();

    assert_eq!(
        installed.hook_path,
        cursor_dir.join(script_name(Agent::Cursor, Os::HERE))
    );
    assert_eq!(installed.hooks_path, cursor_dir.join("hooks.json"));
    assert_eq!(
        fs::read_to_string(&installed.hook_path).unwrap(),
        script(Agent::Cursor, Os::HERE)
    );

    let hooks_file: Value =
        serde_json::from_str(&fs::read_to_string(cursor_dir.join("hooks.json")).unwrap()).unwrap();
    let hooks = hooks_file.get("hooks").and_then(Value::as_object).unwrap();
    let session_start = hooks.get("sessionStart").and_then(Value::as_array).unwrap();
    assert_eq!(session_start.len(), 1);
    assert_eq!(
        session_start[0].get("command").and_then(Value::as_str),
        Some(hook_command(&installed.hook_path, Some("session")).as_str())
    );
    assert!(hooks.get("beforeSubmitPrompt").is_none());
    assert!(hooks.get("beforeShellExecution").is_none());
    let stop = hooks.get("stop").and_then(Value::as_array).unwrap();
    assert_eq!(stop.len(), 1);
    assert_eq!(
        stop[0].get("command").and_then(Value::as_str),
        Some("echo keep-me")
    );

    remove_var("CURSOR_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_cursor_is_idempotent_for_hook_entries() {
    let base = unique_base();
    let cursor_dir = base.join(".cursor");
    fs::create_dir_all(&cursor_dir).unwrap();
    set_var("CURSOR_CONFIG_DIR", &cursor_dir);

    run(Agent::Cursor, install).unwrap();
    run(Agent::Cursor, install).unwrap();

    let hooks_file: Value =
        serde_json::from_str(&fs::read_to_string(cursor_dir.join("hooks.json")).unwrap()).unwrap();
    let hooks = hooks_file.get("hooks").and_then(Value::as_object).unwrap();
    let session_start = hooks.get("sessionStart").and_then(Value::as_array).unwrap();
    assert_eq!(session_start.len(), 1);

    remove_var("CURSOR_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_cursor_removes_apollo_hooks_and_preserves_others() {
    let base = unique_base();
    let cursor_dir = base.join(".cursor");
    fs::create_dir_all(&cursor_dir).unwrap();
    set_var("CURSOR_CONFIG_DIR", &cursor_dir);

    run(Agent::Cursor, install).unwrap();
    let mut hooks_file: Value =
        serde_json::from_str(&fs::read_to_string(cursor_dir.join("hooks.json")).unwrap()).unwrap();
    hooks_file["hooks"]["beforeSubmitPrompt"] = json!([{ "command": "echo user-defined" }]);
    fs::write(
        cursor_dir.join("hooks.json"),
        serde_json::to_string_pretty(&hooks_file).unwrap(),
    )
    .unwrap();

    let result = run(Agent::Cursor, remove).unwrap();
    assert!(result.removed_hook_file);
    assert!(result.updated_hooks);
    assert!(
        !cursor_dir
            .join(script_name(Agent::Cursor, Os::HERE))
            .is_file()
    );

    let hooks_file: Value =
        serde_json::from_str(&fs::read_to_string(cursor_dir.join("hooks.json")).unwrap()).unwrap();
    let hooks = hooks_file.get("hooks").and_then(Value::as_object).unwrap();
    assert!(!hooks.contains_key("sessionStart"));
    assert!(hooks.contains_key("beforeSubmitPrompt"));

    remove_var("CURSOR_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_cursor_uses_cursor_config_dir_env() {
    let base = unique_base();
    let cursor_dir = base.join("custom-cursor");
    fs::create_dir_all(&cursor_dir).unwrap();
    set_var("CURSOR_CONFIG_DIR", &cursor_dir);

    let installed = run(Agent::Cursor, install).unwrap();

    assert_eq!(
        installed.hook_path,
        cursor_dir.join(script_name(Agent::Cursor, Os::HERE))
    );
    assert_eq!(installed.hooks_path, cursor_dir.join("hooks.json"));

    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_cursor_errors_when_config_dir_missing() {
    let base = unique_base();
    let missing = base.join(".cursor");
    set_var("CURSOR_CONFIG_DIR", &missing);

    let err = run(Agent::Cursor, install).unwrap_err().to_string();
    assert!(
        err.contains("cursor config directory not found"),
        "unexpected error: {err}"
    );

    remove_var("CURSOR_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_mastracode_writes_hook_and_updates_hooks_json() {
    let base = unique_base();
    let original_home = var_os("HOME");
    let mastracode_dir = base.join(".mastracode");
    fs::create_dir_all(&mastracode_dir).unwrap();
    fs::write(
        mastracode_dir.join("hooks.json"),
        r#"{"PostToolUse":[{"type":"command","command":"echo keep-me"}]}"#,
    )
    .unwrap();
    set_var("HOME", &base);

    let installed = run(Agent::Mastracode, install).unwrap();

    assert_eq!(
        installed.hook_path,
        mastracode_dir
            .join("hooks")
            .join(script_name(Agent::Mastracode, Os::HERE))
    );
    assert_eq!(installed.hooks_path, mastracode_dir.join("hooks.json"));
    assert_eq!(
        fs::read_to_string(&installed.hook_path).unwrap(),
        script(Agent::Mastracode, Os::HERE)
    );

    let hooks_file: Value =
        serde_json::from_str(&fs::read_to_string(mastracode_dir.join("hooks.json")).unwrap())
            .unwrap();
    let hooks = hooks_file.as_object().unwrap();
    for (event, action) in events(Agent::Mastracode) {
        let entries = hooks.get(event).and_then(Value::as_array).unwrap();
        assert_eq!(entries.len(), 1, "{event} should have one Apollo hook");
        let command = entries[0].get("command").and_then(Value::as_str).unwrap();
        assert_eq!(command, encoded(&installed.hook_path, action));
        assert_eq!(
            entries[0].get("type").and_then(Value::as_str),
            Some("command")
        );
        assert_eq!(
            entries[0].get("timeout").and_then(Value::as_u64),
            Some(10_000)
        );
    }
    assert_eq!(
        hooks["PostToolUse"][0]
            .get("command")
            .and_then(Value::as_str),
        Some("echo keep-me")
    );

    if let Some(home) = original_home {
        set_var("HOME", home);
    } else {
        remove_var("HOME");
    }
    let _ = fs::remove_dir_all(base);
}

fn grok_session_command(config: &Value) -> String {
    config["hooks"]["SessionStart"][0]["hooks"][0]["command"]
        .as_str()
        .expect("grok SessionStart command")
        .to_string()
}

#[test]
fn install_grok_writes_hook_and_config() {
    let base = unique_base();
    let grok_dir = base.join(".grok");
    fs::create_dir_all(&grok_dir).unwrap();
    set_var("GROK_CONFIG_DIR", &grok_dir);

    let installed = run(Agent::Grok, install).unwrap();

    let hooks_dir = grok_dir.join("hooks");
    assert_eq!(
        installed.hook_path,
        hooks_dir.join(script_name(Agent::Grok, Os::HERE))
    );
    assert_eq!(installed.config_path, hooks_dir.join("apollo.json"));
    assert_eq!(
        fs::read_to_string(&installed.hook_path).unwrap(),
        script(Agent::Grok, Os::HERE)
    );

    let config: Value =
        serde_json::from_str(&fs::read_to_string(&installed.config_path).unwrap()).unwrap();
    assert_eq!(config, grok_config(&installed.hook_path));
    let session_start = config["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(session_start.len(), 1);
    let command = grok_session_command(&config);
    #[cfg(windows)]
    assert_eq!(command, hook_command(&installed.hook_path, Some("session")));
    #[cfg(not(windows))]
    {
        assert!(command.starts_with("sh "));
        assert!(command.contains("apollo-agent-state.sh"));
        assert!(command.ends_with(" session"));
    }

    remove_var("GROK_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_mastracode_is_idempotent_for_hook_entries() {
    let base = unique_base();
    let original_home = var_os("HOME");
    set_var("HOME", &base);

    run(Agent::Mastracode, install).unwrap();
    run(Agent::Mastracode, install).unwrap();

    let hooks_file: Value = serde_json::from_str(
        &fs::read_to_string(base.join(".mastracode").join("hooks.json")).unwrap(),
    )
    .unwrap();
    let hooks = hooks_file.as_object().unwrap();
    for (event, _) in events(Agent::Mastracode) {
        assert_eq!(hooks.get(event).and_then(Value::as_array).unwrap().len(), 1);
    }

    if let Some(home) = original_home {
        set_var("HOME", home);
    } else {
        remove_var("HOME");
    }
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_grok_is_idempotent() {
    let base = unique_base();
    let grok_dir = base.join(".grok");
    fs::create_dir_all(&grok_dir).unwrap();
    set_var("GROK_CONFIG_DIR", &grok_dir);

    run(Agent::Grok, install).unwrap();
    let first = fs::read_to_string(grok_dir.join("hooks").join("apollo.json")).unwrap();
    run(Agent::Grok, install).unwrap();
    let second = fs::read_to_string(grok_dir.join("hooks").join("apollo.json")).unwrap();
    assert_eq!(first, second);

    remove_var("GROK_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_mastracode_removes_apollo_hooks_and_preserves_others() {
    let base = unique_base();
    let original_home = var_os("HOME");
    set_var("HOME", &base);

    run(Agent::Mastracode, install).unwrap();
    let hooks_path = base.join(".mastracode").join("hooks.json");
    let mut hooks_file: Value =
        serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
    hooks_file["UserPromptSubmit"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "type": "command", "command": "echo user-defined" }));
    fs::write(
        &hooks_path,
        serde_json::to_string_pretty(&hooks_file).unwrap(),
    )
    .unwrap();

    let result = run(Agent::Mastracode, remove).unwrap();
    assert!(result.removed_hook_file);
    assert!(result.updated_hooks);
    assert!(
        !base
            .join(".mastracode")
            .join("hooks")
            .join(script_name(Agent::Mastracode, Os::HERE))
            .is_file()
    );

    let hooks_file: Value =
        serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
    let hooks = hooks_file.as_object().unwrap();
    for (event, _) in events(Agent::Mastracode) {
        if event == "UserPromptSubmit" {
            continue;
        }
        assert!(!hooks.contains_key(event), "{event} should be removed");
    }
    let user_prompt_submit = hooks
        .get("UserPromptSubmit")
        .and_then(Value::as_array)
        .unwrap();
    assert_eq!(user_prompt_submit.len(), 1);
    assert_eq!(
        user_prompt_submit[0].get("command").and_then(Value::as_str),
        Some("echo user-defined")
    );

    if let Some(home) = original_home {
        set_var("HOME", home);
    } else {
        remove_var("HOME");
    }
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_grok_errors_when_config_dir_missing() {
    let base = unique_base();
    // Deliberately do not create the ~/.grok directory ahead of time: the
    // installer must refuse instead of conjuring a config dir for an agent
    // that is not installed.
    let missing = base.join(".grok");
    set_var("GROK_CONFIG_DIR", &missing);

    let err = run(Agent::Grok, install).unwrap_err().to_string();
    assert!(
        err.contains("grok config directory not found"),
        "unexpected error: {err}"
    );

    remove_var("GROK_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_grok_removes_files() {
    let base = unique_base();
    let grok_dir = base.join(".grok");
    fs::create_dir_all(&grok_dir).unwrap();
    set_var("GROK_CONFIG_DIR", &grok_dir);

    run(Agent::Grok, install).unwrap();
    let result = run(Agent::Grok, remove).unwrap();
    assert!(result.removed_hook_file);
    assert!(result.removed_config_file);
    assert!(!result.hook_path.is_file());
    assert!(!result.config_path.is_file());

    // Uninstalling again is a no-op.
    let again = run(Agent::Grok, remove).unwrap();
    assert!(!again.removed_hook_file);
    assert!(!again.removed_config_file);

    remove_var("GROK_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_grok_uses_grok_config_dir_env() {
    let base = unique_base();
    let grok_dir = base.join("custom-grok");
    fs::create_dir_all(&grok_dir).unwrap();
    set_var("GROK_CONFIG_DIR", &grok_dir);

    let installed = run(Agent::Grok, install).unwrap();

    let hooks_dir = grok_dir.join("hooks");
    assert_eq!(
        installed.hook_path,
        hooks_dir.join(script_name(Agent::Grok, Os::HERE))
    );
    assert_eq!(installed.config_path, hooks_dir.join("apollo.json"));

    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_mastracode_errors_when_event_value_not_array() {
    let base = unique_base();
    let original_home = var_os("HOME");
    let mastracode_dir = base.join(".mastracode");
    fs::create_dir_all(&mastracode_dir).unwrap();
    fs::write(mastracode_dir.join("hooks.json"), r#"{"SessionStart":{}}"#).unwrap();
    set_var("HOME", &base);

    let err = run(Agent::Mastracode, install).unwrap_err().to_string();
    assert!(
        err.contains("hook entries for SessionStart must be an array"),
        "unexpected error: {err}"
    );

    if let Some(home) = original_home {
        set_var("HOME", home);
    } else {
        remove_var("HOME");
    }
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_mastracode_errors_when_event_value_not_array() {
    let base = unique_base();
    let original_home = var_os("HOME");
    let mastracode_dir = base.join(".mastracode");
    fs::create_dir_all(&mastracode_dir).unwrap();
    fs::write(mastracode_dir.join("hooks.json"), r#"{"SessionStart":{}}"#).unwrap();
    set_var("HOME", &base);

    let err = run(Agent::Mastracode, remove).unwrap_err().to_string();
    assert!(
        err.contains("hook entries for SessionStart must be an array"),
        "unexpected error: {err}"
    );

    if let Some(home) = original_home {
        set_var("HOME", home);
    } else {
        remove_var("HOME");
    }
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_antigravity_cli_writes_hook_and_updates_hooks_json() {
    let base = unique_base();
    let agy_dir = base.join(".gemini").join("config");
    fs::create_dir_all(&agy_dir).unwrap();
    fs::write(
        agy_dir.join("hooks.json"),
        r#"{"lint-checker":{"PreInvocation":[{"type":"command","command":"echo keep-me"}]}}"#,
    )
    .unwrap();
    set_var("ANTIGRAVITY_CLI_CONFIG_DIR", &agy_dir);

    let installed = run(Agent::Antigravity, install).unwrap();

    assert_eq!(
        installed.hook_path,
        agy_dir
            .join("hooks")
            .join(script_name(Agent::Antigravity, Os::HERE))
    );
    assert_eq!(installed.hooks_path, agy_dir.join("hooks.json"));
    assert_eq!(
        fs::read_to_string(&installed.hook_path).unwrap(),
        script(Agent::Antigravity, Os::HERE)
    );

    let hooks_file: Value =
        serde_json::from_str(&fs::read_to_string(agy_dir.join("hooks.json")).unwrap()).unwrap();
    let hooks = hooks_file.as_object().unwrap();

    // Apollo entries live under a named hook block; Antigravity CLI rejects a
    // file whose top level maps event names straight to arrays.
    let block = hooks.get("apollo").and_then(Value::as_object).unwrap();

    for (event, action) in events(Agent::Antigravity) {
        let entries = block.get(event).and_then(Value::as_array).unwrap();
        assert_eq!(entries.len(), 1, "{event} should hold one Apollo entry");
        let handler = &entries[0];

        // Handlers must be a flat list; the matcher/hooks wrapper is only
        // valid for tool events and invalidates the whole file here.
        assert!(
            handler.get("matcher").is_none() && handler.get("hooks").is_none(),
            "{event} must be a flat handler, got {handler}"
        );

        assert_eq!(handler.get("type").and_then(Value::as_str), Some("command"));
        assert_eq!(handler.get("timeout").and_then(Value::as_u64), Some(10));
        let command = handler.get("command").and_then(Value::as_str).unwrap();
        assert_eq!(command, encoded(&installed.hook_path, action));
    }

    // The integration is session-only. Antigravity CLI cannot express blocked
    // state, skips PostInvocation on interruption, and fires Stop at end of
    // turn rather than process exit, so Apollo never claims lifecycle authority
    // here and screen detection owns agent state.
    for event in ["PreToolUse", "PostToolUse", "PostInvocation", "Stop"] {
        assert!(
            block.get(event).is_none(),
            "{event} must not be registered; lifecycle stays with screen detection"
        );
    }

    // Other named hooks are left untouched.
    assert_eq!(
        hooks
            .get("lint-checker")
            .and_then(|block| block.get("PreInvocation"))
            .and_then(Value::as_array)
            .and_then(|entries| entries.first())
            .and_then(|entry| entry.get("command"))
            .and_then(Value::as_str),
        Some("echo keep-me")
    );

    remove_var("ANTIGRAVITY_CLI_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn install_antigravity_cli_errors_when_config_dir_missing() {
    let base = unique_base();
    let agy_dir = base.join(".gemini").join("config");
    set_var("ANTIGRAVITY_CLI_CONFIG_DIR", &agy_dir);

    let err = run(Agent::Antigravity, install).unwrap_err();
    assert!(err.to_string().contains("install antigravity cli first"));
    assert!(!agy_dir.exists(), "install must not create the config dir");

    remove_var("ANTIGRAVITY_CLI_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn grok_status_reports_outdated_when_hook_config_missing_or_broken() {
    let base = unique_base();
    let grok_dir = base.join(".grok");
    fs::create_dir_all(&grok_dir).unwrap();
    set_var("GROK_CONFIG_DIR", &grok_dir);
    run(Agent::Grok, install).unwrap();
    let config_path = grok_dir.join("hooks").join("apollo.json");

    let grok_state = || {
        statuses()
            .into_iter()
            .find(|status| status.target == Agent::Grok)
            .expect("grok integration status")
            .state
    };

    // Missing config: grok never runs the hook, so the install is not current.
    fs::remove_file(&config_path).unwrap();
    assert_eq!(grok_state(), HookState::Outdated);

    // Corrupt config.
    fs::write(&config_path, "{not json").unwrap();
    assert_eq!(grok_state(), HookState::Outdated);

    // Config that no longer references the hook script.
    fs::write(
        &config_path,
        r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"echo other"}]}]}}"#,
    )
    .unwrap();
    assert_eq!(grok_state(), HookState::Outdated);

    // Config that mentions the script name without invoking it, and one that
    // invokes it without the required `session` action: both are
    // nonfunctional, so neither may report current.
    fs::write(
        &config_path,
        r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"echo apollo-agent-state.sh"}]}]}}"#,
    )
    .unwrap();
    assert_eq!(grok_state(), HookState::Outdated);
    let hook_path = grok_dir
        .join("hooks")
        .join(script_name(Agent::Grok, Os::HERE));
    fs::write(
        &config_path,
        format!(
            r#"{{"hooks":{{"SessionStart":[{{"hooks":[{{"type":"command","command":"sh '{}'"}}]}}]}}}}"#,
            hook_path.display()
        ),
    )
    .unwrap();
    assert_eq!(grok_state(), HookState::Outdated);

    // Correct command but not a command-type hook: grok will not execute it.
    let session_command = grok_session_command(&grok_config(&hook_path));
    fs::write(
        &config_path,
        format!(
            r#"{{"hooks":{{"SessionStart":[{{"hooks":[{{"type":"http","command":{}}}]}}]}}}}"#,
            serde_json::to_string(&session_command).unwrap()
        ),
    )
    .unwrap();
    assert_eq!(grok_state(), HookState::Outdated);

    // A matcher can prevent the expected hook from running.
    let mut config = grok_config(&hook_path);
    config["hooks"]["SessionStart"][0]["matcher"] = json!("(");
    fs::write(&config_path, serde_json::to_string(&config).unwrap()).unwrap();
    assert_eq!(grok_state(), HookState::Outdated);

    // A malformed sibling group makes grok reject the event's hook groups.
    let mut config = grok_config(&hook_path);
    config["hooks"]["SessionStart"]
        .as_array_mut()
        .unwrap()
        .push(json!({}));
    fs::write(&config_path, serde_json::to_string(&config).unwrap()).unwrap();
    assert_eq!(grok_state(), HookState::Outdated);

    // Reinstall repairs both files.
    run(Agent::Grok, install).unwrap();
    assert_eq!(grok_state(), HookState::Current);

    clear();
    let _ = fs::remove_dir_all(base);
}

#[test]
fn uninstall_antigravity_cli_removes_hooks_json_entries_and_hook_file() {
    let base = unique_base();
    let agy_dir = base.join(".gemini").join("config");
    fs::create_dir_all(&agy_dir).unwrap();
    fs::write(
        agy_dir.join("hooks.json"),
        r#"{"lint-checker":{"PreInvocation":[{"type":"command","command":"echo keep-me"}]}}"#,
    )
    .unwrap();
    set_var("ANTIGRAVITY_CLI_CONFIG_DIR", &agy_dir);

    // Install first
    let installed = run(Agent::Antigravity, install).unwrap();
    assert!(installed.hook_path.is_file());

    // Uninstall
    let result = run(Agent::Antigravity, remove).unwrap();
    assert!(result.removed_hook_file);
    assert!(!installed.hook_path.is_file());
    assert!(result.updated_hooks);

    let hooks_file: Value =
        serde_json::from_str(&fs::read_to_string(agy_dir.join("hooks.json")).unwrap()).unwrap();
    let hooks = hooks_file.as_object().unwrap();

    // The Apollo block is gone and unrelated named hooks survive.
    assert!(hooks.get("apollo").is_none());
    assert!(hooks.contains_key("lint-checker"));

    remove_var("ANTIGRAVITY_CLI_CONFIG_DIR");
    let _ = fs::remove_dir_all(base);
}

#[test]
fn grok_dir_honors_grok_home_after_config_dir_seam() {
    let base = unique_base();
    let home_dir = base.join("grok-home");
    fs::create_dir_all(&home_dir).unwrap();
    remove_var("GROK_CONFIG_DIR");
    set_var("GROK_HOME", &home_dir);

    // The grok CLI reads its config (and hooks/) from $GROK_HOME, so the
    // integration must install there too.
    let installed = run(Agent::Grok, install).unwrap();
    assert_eq!(
        installed.hook_path,
        home_dir
            .join("hooks")
            .join(script_name(Agent::Grok, Os::HERE))
    );

    // The apollo-level test seam still wins over GROK_HOME when set.
    let seam_dir = base.join("seam");
    fs::create_dir_all(&seam_dir).unwrap();
    set_var("GROK_CONFIG_DIR", &seam_dir);
    let installed = run(Agent::Grok, install).unwrap();
    assert_eq!(
        installed.hook_path,
        seam_dir
            .join("hooks")
            .join(script_name(Agent::Grok, Os::HERE))
    );

    remove_var("GROK_HOME");
    clear();
    let _ = fs::remove_dir_all(base);
}
