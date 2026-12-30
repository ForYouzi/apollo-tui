//! The hooks in a real core: a stand-in for each agent runs what is installed, with the input that
//! the agent gives. No agent and no program of Apollo is needed, and no variable of one is there.
//!
//! `APOLLO_TEST_CORE=<folder with apc>` turns it on. It needs `bash`, `python3` for Hermes and
//! `bun` for the agents that load a plugin.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use apollo_agents::hooks::{self, Files, Machine, Step};
use apollo_agents::processes::{Owner, Processes, Sight};
use apollo_agents::resume::{self, Conversation, RESUME_LABEL};
use apollo_agents::{Agent, Elsewhere, Os};
use serde_json::{Value, json};

struct Disk;

impl Files for Disk {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn is_folder(&self, path: &str) -> Result<bool, String> {
        Ok(Path::new(path).is_dir())
    }
}

/// A core with a home, a session and a folder of its own.
struct World {
    folder: PathBuf,
    apc: PathBuf,
}

impl World {
    /// `None`: no core to test with.
    fn new(name: &str) -> Option<Self> {
        let bin = PathBuf::from(std::env::var_os("APOLLO_TEST_CORE")?);
        // Short: the path of a socket has a limit.
        let folder = PathBuf::from(format!("/var/tmp/apag-{name}-{}", std::process::id()));
        for part in ["r", "bin", "c", "s"] {
            std::fs::create_dir_all(folder.join(part)).unwrap();
        }
        let private = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        std::fs::set_permissions(folder.join("r"), private).unwrap();
        Some(Self {
            folder,
            apc: bin.join("apc"),
        })
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.apc);
        let path = format!(
            "{}:{}:{}",
            self.folder.join("bin").display(),
            self.apc.parent().unwrap().display(),
            std::env::var("PATH").unwrap()
        );
        // Only what core gives a terminal, on another machine too: nothing of a client.
        command.env_clear();
        command
            .env("HOME", &self.folder)
            .env("SHELL", "/bin/bash")
            .env("LANG", "en_US.UTF-8")
            .env("XDG_CONFIG_HOME", self.folder.join("c"))
            .env("XDG_STATE_HOME", self.folder.join("s"))
            .env("XDG_RUNTIME_DIR", self.folder.join("r"))
            .env("APC_SESSION", self.folder.file_name().unwrap())
            .env("PATH", path)
            .current_dir(&self.folder);
        command
    }

    fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params).unwrap()
    }

    fn try_call(&self, method: &str, params: Value) -> Result<Value, String> {
        let mut child = self
            .command()
            .arg("connect")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        child.wait().unwrap();
        let mut answer: Value = serde_json::from_str(&line).unwrap();
        if answer["error"].is_null() {
            Ok(answer["result"].take())
        } else {
            Err(format!("{method}: {answer}"))
        }
    }

    /// Every program ends, as when the computer starts again.
    fn restart(&self) {
        let done = self.command().args(["server", "stop"]).status();
        assert!(done.unwrap().success());
    }

    /// Starts a stand-in that says it is this agent: a terminal with `bash` in front of it.
    fn start(&self, script: &str) -> String {
        let record = self.call(
            "terminal.run",
            json!({"argv": ["/bin/bash", "-c", script], "literal": true, "keep": true,
                   "cwd": self.folder}),
        );
        record["address"].as_str().unwrap().to_owned()
    }

    fn labels(&self, terminal: &str) -> BTreeMap<String, String> {
        let record = self.call("terminal.get", json!({"terminal": terminal}));
        serde_json::from_value(record["labels"].clone()).unwrap()
    }

    fn processes(&self, terminal: &str) -> Processes {
        Processes::read(&self.call("terminal.processes", json!({"terminal": terminal})))
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.folder.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Installs the hook of an agent here, as a client does.
    fn install(&self, agent: Agent) -> Vec<Step> {
        let machine = Machine {
            os: Os::HERE,
            home: self.folder.display().to_string(),
            env: BTreeMap::from([(
                "XDG_CONFIG_HOME".to_owned(),
                self.folder.join("c").display().to_string(),
            )]),
        };
        // Its own folder is there once the agent was used.
        let folder = hooks::needs(agent, &machine).pop().unwrap();
        std::fs::create_dir_all(folder).unwrap();
        let plan = hooks::install(agent, &machine, &Disk).unwrap();
        for step in &plan.steps {
            match step {
                Step::Put { path, bytes, .. }
                | Step::Change {
                    path, after: bytes, ..
                } => {
                    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
                    std::fs::write(path, bytes).unwrap();
                }
                step => panic!("{step:?}"),
            }
        }
        plan.steps
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.command().args(["server", "stop"]).output();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn wait_for<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < until, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The command that the settings of an agent have for the start of a conversation.
fn session_command(steps: &[Step]) -> String {
    fn find(value: &Value) -> Option<String> {
        match value {
            Value::String(text) => {
                (text.contains("apollo-agent") && text.ends_with(" session")).then(|| text.clone())
            }
            Value::Array(values) => values.iter().find_map(find),
            Value::Object(values) => values.values().find_map(find),
            _ => None,
        }
    }
    let texts = steps.iter().filter_map(|step| match step {
        Step::Put { bytes, .. } | Step::Change { after: bytes, .. } => {
            std::str::from_utf8(bytes).ok()
        }
        _ => None,
    });
    for text in texts {
        if let Some(command) = serde_json::from_str(text).ok().and_then(|json| find(&json)) {
            return command;
        }
        // Kimi has TOML, Copilot no word for the event.
        if let Some(line) = text.lines().find(|line| {
            let own = line.contains("apollo-agent-state.sh");
            own && (line.contains(" session\"") || line.trim_start().starts_with("\"bash\""))
        }) {
            let start = line.find("bash '").unwrap();
            return line[start..].trim_end_matches([',', '"']).to_owned();
        }
    }
    panic!("no command in {steps:?}");
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

const PLUGIN: &str = r#"
const [, , kind, path, conversation] = process.argv;
const plugin = await import(path);
if (kind === "pi" || kind === "omp") {
  const on = {};
  plugin.default({ on: (name, handler) => (on[name] = handler), events: { on() {} } });
  on.session_start({}, {
    hasUI: true, mode: "tui", isIdle: () => true,
    sessionManager: { getSessionFile: () => conversation, getSessionId: () => "unused" },
  });
} else {
  process.argv = ["bun", kind, "run"];
  const { event } = await plugin.ApolloAgentStatePlugin();
  await event({ event: { type: "session.updated", properties: { sessionID: conversation } } });
  await event({ event: { type: "session.idle", properties: { sessionID: conversation } } });
}
setInterval(() => {}, 1000);
"#;

const HERMES: &str = r#"
import importlib.util, sys, time
spec = importlib.util.spec_from_file_location("hook", sys.argv[1])
hook = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hook)
hooks = {}
class Context:
    def register_hook(self, name, callback): hooks[name] = callback
hook.register(Context())
hooks["on_session_start"](session_id=sys.argv[2], platform="cli")
time.sleep(600)
"#;

/// The input that this agent gives its hook, and the conversation that comes out.
fn input_of(agent: Agent) -> (Value, String) {
    let fixtures: Vec<Value> =
        serde_json::from_str(include_str!("../src/hooks/assets/hooks.fixture.json")).unwrap();
    let target = hooks::name(agent).replace('-', "_");
    let fixture = fixtures
        .into_iter()
        .find(|fixture| fixture["target"] == target)
        .unwrap();
    let id = fixture["told"][0]["conversation"].as_str().unwrap();
    (fixture["input"].clone(), id.to_owned())
}

/// What the stand-in of an agent runs.
fn stand_in(world: &World, agent: Agent) -> (String, String) {
    let steps = world.install(agent);
    let (input, id) = input_of(agent);
    let label = agent.label();
    let hook = steps
        .iter()
        .find_map(|step| match step {
            Step::Put { path, .. } if !path.ends_with(".yaml") => Some(path.clone()),
            _ => None,
        })
        .unwrap();
    let plugin = world.write("plugin.mjs", PLUGIN);
    // Its processes are a Python with this script.
    let hermes = world.write("hermes", HERMES);
    let command = match agent {
        Agent::Pi | Agent::Omp | Agent::OpenCode | Agent::Kilo => format!(
            "exec -a {label} bun {} {label} {} {}",
            quoted(&plugin.display().to_string()),
            quoted(&hook),
            quoted(&id)
        ),
        Agent::Hermes => format!(
            "exec python3 {} {} {}",
            quoted(&hermes.display().to_string()),
            quoted(&hook),
            quoted(&id)
        ),
        _ => {
            let script = world.write(
                &format!("{label}.sh"),
                &format!(
                    "printf '%s' {} | {}\nsleep 600\n",
                    quoted(&input.to_string()),
                    session_command(&steps)
                ),
            );
            // A shell is no agent for the hook, and Letta with an argument is none for a client.
            format!(
                "exec -a {} bash < {}",
                agent.command(Os::HERE),
                quoted(&script.display().to_string())
            )
        }
    };
    (command, id)
}

#[test]
fn the_hook_of_every_agent_tells_core_its_conversation() {
    let Some(world) = World::new("all") else {
        return;
    };
    let started: Vec<_> = hooks::AGENTS
        .into_iter()
        .map(|agent| {
            let (command, id) = stand_in(&world, agent);
            // A shell is before it, as for a person.
            (agent, world.start(&format!("({command}); exec bash")), id)
        })
        .collect();
    for (agent, terminal, id) in started {
        let found = wait_for(&format!("{agent:?} tells its conversation"), || {
            Conversation::of_terminal(&world.labels(&terminal), &world.processes(&terminal))
        });
        assert_eq!((found.agent(), found.id()), (agent, id.as_str()));
        let labels = world.labels(&terminal);
        // The process is the one that a client finds by itself.
        let Sight::InFront(seen, owner) = world.processes(&terminal).look_for(None, &Elsewhere)
        else {
            panic!("{agent:?} is not in front");
        };
        assert_eq!(seen, agent);
        assert_eq!(labels[resume::PID_LABEL], owner.pid.to_string());
        if matches!(
            agent,
            Agent::Pi | Agent::Omp | Agent::OpenCode | Agent::Kilo
        ) {
            let status = wait_for(&format!("{agent:?} tells its state"), || {
                let record = world.call("terminal.get", json!({"terminal": terminal}));
                record["status"].is_object().then_some(record)
            });
            assert_eq!(status["status"]["state"], "idle");
            assert_eq!(status["status_by"], format!("apollo.{}", agent.label()));
        }
    }
}

#[test]
fn a_hook_that_runs_for_each_event_tells_the_state() {
    let Some(world) = World::new("state") else {
        return;
    };
    for agent in [Agent::Kimi, Agent::Mastracode] {
        let command = session_command(&world.install(agent));
        let command = command.strip_suffix("session").unwrap();
        let script = world.write(
            "states.sh",
            &format!(
                "for state in working blocked idle; do echo '{{}}' | {command} $state\nread -r _ < {}\ndone\nsleep 600\n",
                quoted(&world.folder.join("go").display().to_string())
            ),
        );
        let go = world.folder.join("go");
        let _ = std::fs::remove_file(&go);
        assert!(Command::new("mkfifo").arg(&go).status().unwrap().success());
        let terminal = world.start(&format!(
            "exec -a {} bash {}",
            agent.label(),
            quoted(&script.display().to_string())
        ));
        for state in ["working", "blocked", "idle"] {
            wait_for(&format!("{agent:?} is {state}"), || {
                let record = world.call("terminal.get", json!({"terminal": terminal}));
                (record["status"]["state"] == state).then_some(())
            });
            if state != "idle" {
                std::fs::write(&go, "\n").unwrap();
            }
        }
        world.call("terminal.kill", json!({"terminal": terminal}));
    }
}

/// Finds the agent, and writes how it starts again, as the first client does that sees it.
fn write_resume(world: &World, terminal: &str, argv: &[&str]) -> Owner {
    let owner = wait_for("the agent is in front", || {
        match world.processes(terminal).look_for(None, &Elsewhere) {
            Sight::InFront(_, owner) => Some(owner),
            _ => None,
        }
    });
    let argv: Vec<String> = argv.iter().map(|word| (*word).to_owned()).collect();
    let start = resume::start_again(Agent::Claude, Os::HERE, &argv, "");
    let (label, _) = resume::resume_label(Agent::Claude, &owner, start.as_deref());
    world.call(
        "terminal.label",
        json!({"terminal": terminal, "labels": {RESUME_LABEL: label}}),
    );
    owner
}

/// A `claude` that writes down how it was started, and one that runs its hook when it is told to.
fn fake_claude(world: &World) -> (PathBuf, String) {
    let args = world.folder.join("args");
    let program = world.write(
        "bin/claude",
        &format!(
            "#!/bin/bash\nprintf '%s\\n' \"$@\" > {0}.new; mv {0}.new {0}\nsleep 600\n",
            args.display()
        ),
    );
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(program, mode).unwrap();
    let hook = session_command(&world.install(Agent::Claude));
    let script = world.write(
        "agent.sh",
        &format!(
            "go=$1; id=$2\nwhile [ ! -e \"$go\" ]; do sleep 0.05; done\nprintf '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"%s\"}}' \"$id\" | {hook}\nwhile [ -e \"$go\" ]; do sleep 0.05; done\n"
        ),
    );
    (
        args,
        format!(
            "exec -a claude bash {}",
            quoted(&script.display().to_string())
        ),
    )
}

#[test]
fn an_agent_comes_back_in_its_conversation_with_no_client() {
    let Some(world) = World::new("back") else {
        return;
    };
    let (args, claude) = fake_claude(&world);
    let terminal = world.start(&format!("{claude} go new-one"));
    write_resume(&world, &terminal, &["claude", "--model", "opus"]);
    // The person opens another conversation, and no client is there any more.
    world.write("go", "");
    wait_for("the hook told the conversation", || {
        let told = world
            .labels(&terminal)
            .get(resume::CONVERSATION_LABEL)?
            .clone();
        (told == "claude/new-one").then_some(())
    });
    std::thread::sleep(Duration::from_millis(300));
    world.restart();
    // Any command starts core again, and nothing else does something.
    world.call("terminal.list", json!({}));
    let started = wait_for("claude is back", || std::fs::read_to_string(&args).ok());
    assert_eq!(started, "--model\nopus\n--resume\nnew-one\n");
}

#[test]
fn a_plain_claude_never_comes_back_with_the_rights_of_the_one_before_it() {
    let Some(world) = World::new("rights") else {
        return;
    };
    let (args, claude) = fake_claude(&world);
    let terminal = world.start(&format!(
        "({claude} go-1 first); while [ ! -e next ]; do sleep 0.05; done; {claude} go-2 second"
    ));
    let first = write_resume(
        &world,
        &terminal,
        &["claude", "--dangerously-skip-permissions"],
    );
    let told = |conversation: &str| {
        wait_for(conversation, || {
            let labels = world.labels(&terminal);
            let told = labels.get(resume::CONVERSATION_LABEL)?;
            (told == conversation).then(|| labels.clone())
        })
    };
    world.write("go-1", "");
    told("claude/first");
    // It ends, and a plain one starts. Its hook runs before any client has seen it.
    std::fs::remove_file(world.folder.join("go-1")).unwrap();
    world.write("next", "");
    world.write("go-2", "");
    let labels = told("claude/second");
    assert!(labels[RESUME_LABEL].contains("--dangerously-skip-permissions"));
    assert_ne!(labels[resume::PID_LABEL], first.pid.to_string());
    std::thread::sleep(Duration::from_millis(300));
    world.restart();
    wait_for("a shell is there", || {
        let answer = world.try_call("terminal.processes", json!({"terminal": terminal}));
        let processes = Processes::read(&answer.ok()?);
        processes.has_agent(&Elsewhere).filter(|found| !found)
    });
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        !args.exists(),
        "claude came back with rights it didn't have"
    );
}
