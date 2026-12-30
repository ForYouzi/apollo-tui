//! The files in `examples`, which the clients read in their tests too. Those about hooks and about
//! the way back are tested beside their code. `UPDATE_EXAMPLES=1` writes what comes out now: read
//! the difference before you commit it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use apollo_agents::names::{Names, Running};
use apollo_agents::processes::{Processes, Sight};
use apollo_agents::{Agent, Elsewhere, Os, hooks};
use serde_json::{Value, json};

fn read(file: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
}

fn compare(file: &Path, before: &Value, now: &Value) {
    if std::env::var_os("UPDATE_EXAMPLES").is_some() {
        std::fs::write(file, format!("{now:#}\n")).unwrap();
    } else {
        assert_eq!(before, now, "{}", file.display());
    }
}

fn folder(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(name)
}

/// Runs every example of a folder. Its `result` is what comes out.
fn each(name: &str, result: impl Fn(&Value) -> Value) {
    let mut count = 0;
    for file in std::fs::read_dir(folder(name)).unwrap() {
        let file = file.unwrap().path();
        let before = read(&file);
        let mut now = before.clone();
        now["result"] = result(&before);
        compare(&file, &before, &now);
        count += 1;
    }
    assert!(count > 5);
}

#[test]
fn agents() {
    let agents = Agent::ALL.map(|agent| {
        json!({
            "label": agent.label(),
            "name": agent.name(),
            "icon": format!("U+{:04X}", u32::from(agent.icon())),
            "color": agent.color().map(|color| format!("#{color:06x}")),
            "command": agent.command(Os::Linux),
            "command_on_windows": agent.command(Os::Windows),
            "hook": hooks::AGENTS.contains(&agent),
            "hook_tells_state": hooks::tells_state(agent),
        })
    });
    let file = folder("agents.json");
    compare(&file, &read(&file), &json!(agents));
}

#[test]
fn processes() {
    each("processes", |example| {
        let processes = Processes::read(&example["answer"]);
        // The agent that was seen before.
        let known = example["known"].as_object().map(|known| {
            let agent = Agent::from_label(known["agent"].as_str().unwrap()).unwrap();
            (
                agent,
                serde_json::from_value(known["owner"].clone()).unwrap(),
            )
        });
        let (sight, agent, pid) = match processes.look_for(known, &Elsewhere) {
            Sight::InFront(agent, owner) => ("in front", Some(agent.label()), Some(owner.pid)),
            Sight::Behind => ("behind", None, None),
            Sight::Unclear => ("unclear", None, None),
            Sight::Gone => ("gone", None, None),
        };
        json!({"sight": sight, "agent": agent, "pid": pid,
               "has_agent": processes.has_agent(&Elsewhere), "idle_shell": processes.idle_shell(10)})
    });
}

#[test]
#[cfg(feature = "screen")]
fn screens() {
    use apollo_agents::rules::{DetectionInput, Rules};

    each("screens", |example| {
        let text = |field: &str| example[field].as_str().unwrap();
        let agent = Agent::from_label(text("agent")).unwrap();
        let Some(rules) = Rules::built_in(agent) else {
            return Value::Null;
        };
        let input = DetectionInput {
            screen: text("screen"),
            osc_title: text("title"),
            osc_progress: text("progress"),
        };
        let seen = rules.explain(input);
        json!({"state": seen.detection.state.label(), "skip": seen.detection.skip_state_update,
               "rule": seen.matched_rule.map(|rule| rule.id)})
    });
}

#[test]
fn names() {
    each("names", |example| {
        let mut names: Names = serde_json::from_value(example["document"].clone()).unwrap();
        let now_ms = example["now_ms"].as_u64().unwrap();
        let agents: Vec<Running<'_>> = example["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|agent| Running {
                terminal: agent["terminal"].as_str().unwrap(),
                kind: agent["kind"].as_str(),
                session: agent["session"].as_str(),
                label: agent["label"].as_str(),
            })
            .collect();
        names.tidy(&agents, now_ms);
        let labels: BTreeMap<String, BTreeMap<String, String>> =
            serde_json::from_value(example["labels"].clone()).unwrap();
        let shown: BTreeMap<_, _> = agents
            .iter()
            .map(|agent| {
                let shown = names.shown(agent.terminal, agent.kind, agent.session, now_ms);
                (agent.terminal, shown)
            })
            .collect();
        let written: BTreeMap<_, _> = labels
            .iter()
            .filter_map(|(terminal, labels)| Some((terminal, names.labels(terminal, labels)?)))
            .collect();
        json!({"document": names, "shown": shown, "labels_to_write": written})
    });
}
