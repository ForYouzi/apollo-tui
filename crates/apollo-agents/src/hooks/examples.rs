//! What the hooks do to the files of a person, on a machine that is only in memory.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::draft::Draft;
use super::opencode::*;
use super::*;

/// The files of a machine. A folder is there when something is in it, or when it is named.
#[derive(Clone, Default)]
pub(super) struct Memory {
    pub files: BTreeMap<String, Vec<u8>>,
    folders: BTreeSet<String>,
}

impl Memory {
    pub fn with(files: &[(&str, &str)]) -> Self {
        let files = files.iter();
        Self {
            files: files
                .map(|(path, text)| ((*path).to_owned(), (*text).into()))
                .collect(),
            folders: BTreeSet::new(),
        }
    }

    pub fn text(&self, path: &str) -> &str {
        std::str::from_utf8(&self.files[path]).unwrap()
    }

    pub fn carry_out(&mut self, plan: &Plan) {
        assert_eq!(plan.trouble, Vec::<String>::new());
        for step in &plan.steps {
            match step.clone() {
                Step::Put { path, bytes, .. } => {
                    self.files.insert(path, bytes);
                }
                Step::Change {
                    path,
                    before,
                    after,
                } => assert_eq!(self.files.insert(path, after), before),
                Step::Remove { path } => assert!(self.files.remove(&path).is_some(), "{path}"),
                Step::RemoveFolder { .. } => {}
            }
        }
    }
}

impl Files for Memory {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.files.get(path).cloned())
    }

    fn is_folder(&self, path: &str) -> Result<bool, String> {
        let inside = |file: &String| {
            file.strip_prefix(path)
                .is_some_and(|rest| rest.starts_with(['/', '\\']))
        };
        Ok(self.folders.contains(path) || self.files.keys().any(inside))
    }
}

/// What a plan did: our files by their path, those of the person with their text.
fn told(plan: &Plan) -> Value {
    let (mut put, mut changed, mut removed) = (Vec::new(), BTreeMap::new(), Vec::new());
    for step in &plan.steps {
        match step {
            Step::Put { path, .. } => put.push(path),
            Step::Change { path, after, .. } => {
                changed.insert(path, std::str::from_utf8(after).unwrap());
            }
            Step::Remove { path } | Step::RemoveFolder { path } => removed.push(path),
        }
    }
    json!({"put": put, "changed": changed, "removed": removed, "say": plan.say})
}

/// The examples, for this crate and for the clients. `UPDATE_EXAMPLES=1` writes what comes out now:
/// read the difference before you commit it.
#[test]
fn every_example_of_a_person_keeps_what_is_theirs() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/hooks");
    let mut seen = BTreeSet::new();
    for file in std::fs::read_dir(folder).unwrap() {
        let file = file.unwrap().path();
        let name = file.display();
        let text = std::fs::read_to_string(&file).unwrap();
        let mut example: Value = serde_json::from_str(&text).unwrap();
        let agent = Agent::from_label(example["agent"].as_str().unwrap()).unwrap();
        let machine = Machine {
            os: Os::read(example["machine"]["os"].as_str().unwrap()),
            home: example["machine"]["home"].as_str().unwrap().to_owned(),
            env: serde_json::from_value(example["machine"]["env"].clone()).unwrap(),
        };
        let texts: BTreeMap<String, String> =
            serde_json::from_value(example["files"].clone()).unwrap();
        let mut disk = Memory {
            files: texts
                .into_iter()
                .map(|(at, text)| (at, text.into()))
                .collect(),
            folders: BTreeSet::from([example["folder"].as_str().unwrap().to_owned()]),
        };
        let state = |disk: &Memory| check(agent, &machine, disk).unwrap().unwrap().state;
        let before = disk.clone();
        assert_eq!(state(&disk), HookState::NotInstalled, "{name}");

        let installed = install(agent, &machine, &disk).unwrap();
        disk.carry_out(&installed);
        assert_eq!(state(&disk), HookState::Current, "{name}");
        // The hook of an older version is there.
        let hook = check(agent, &machine, &disk).unwrap().unwrap();
        let mut old = disk.clone();
        let text = disk.text(&hook.path).replace(
            &format!("APOLLO_INTEGRATION_VERSION={}", hook.expected),
            "APOLLO_INTEGRATION_VERSION=1",
        );
        old.files.insert(hook.path.clone(), text.into());
        let hook = check(agent, &machine, &old).unwrap().unwrap();
        assert_eq!(
            (hook.state, hook.installed),
            (HookState::Outdated, Some(1)),
            "{name}"
        );
        old.carry_out(&install(agent, &machine, &old).unwrap());
        assert_eq!(state(&old), HookState::Current, "{name}");
        // Once more changes nothing of the person.
        let again = install(agent, &machine, &disk).unwrap();
        assert_eq!(told(&again)["changed"], json!({}), "{name}");

        let removed = remove(agent, &machine, &disk).unwrap();
        disk.carry_out(&removed);
        assert_eq!(state(&disk), HookState::NotInstalled, "{name}");
        for (path, was) in &before.files {
            // The setting that hooks may run is not only ours any more.
            if !path.ends_with("config.toml") || agent != Agent::Codex {
                let was = std::str::from_utf8(was).unwrap();
                assert_eq!(disk.text(path), was, "{name}");
            }
        }

        let result = json!({"install": told(&installed), "remove": told(&removed)});
        if std::env::var_os("UPDATE_EXAMPLES").is_some() {
            example["result"] = result;
            std::fs::write(&file, format!("{example:#}\n")).unwrap();
        } else {
            assert_eq!(example["result"], result, "{name}");
        }
        seen.insert(agent.label());
    }
    assert_eq!(seen, AGENTS.iter().map(|agent| agent.label()).collect());
}

const FOLDER: &str = "/opencode";
const STATE: &str = "/state";

fn linux() -> Machine {
    Machine {
        os: Os::Linux,
        home: "/home/me".to_owned(),
        env: BTreeMap::new(),
    }
}

/// Changes the files with a part of a plan.
fn change<T>(disk: &mut Memory, what: impl FnOnce(&mut Draft<'_>) -> T) -> T {
    let machine = linux();
    let mut draft = Draft::new(&machine, disk);
    let answer = what(&mut draft);
    let plan = draft.done();
    disk.carry_out(&plan);
    answer
}

fn tui_plugin(disk: &Memory, spec: &str) -> bool {
    tui_plugin_is_configured(&Draft::new(&linux(), disk), FOLDER, spec)
}

#[test]
fn a_plugin_of_opencode_leaves_comments_alone() {
    let was = concat!(
        "{\n",
        "  // Keep this comment.\n",
        "  \"theme\": \"system\",\n",
        "  \"plugin\": [\"example\", [\"configured\", {\"enabled\": true}]],\n",
        "}\n",
    );
    let mut disk = Memory::with(&[("/opencode/tui.jsonc", was)]);
    for _ in 0..2 {
        change(&mut disk, |draft| {
            add_tui_plugin(draft, FOLDER, "./ours.js")
        })
        .unwrap();
    }
    assert_eq!(
        disk.text("/opencode/tui.jsonc"),
        was.replace("true}]]", "true}], \"./ours.js\"]")
    );
    let changed = change(&mut disk, |draft| {
        remove_plugins(draft, FOLDER, "./ours.js", "./ours")
    });
    assert_eq!(changed, ["/opencode/tui.jsonc"]);
    assert_eq!(disk.text("/opencode/tui.jsonc"), was);
}

#[test]
fn opencode_can_still_move_its_old_settings() {
    // It does so only while there is no tui.json.
    let old = "{\n  \"theme\": \"system\"\n}\n";
    let mut disk = Memory::with(&[("/opencode/opencode.json", old)]);
    let path = change(&mut disk, |draft| {
        add_tui_plugin(draft, FOLDER, "./ours.js")
    })
    .unwrap();
    assert_eq!(path, "/opencode/tui.jsonc");
    assert!(!disk.files.contains_key("/opencode/tui.json"));
    assert_eq!(disk.text("/opencode/opencode.json"), old);
    let settings: Value = serde_json::from_str(disk.text(&path)).unwrap();
    assert_eq!(settings, json!({"plugin": ["./ours.js"]}));

    change(&mut disk, |draft| {
        remove_plugins(draft, FOLDER, "./ours.js", "./ours")
    });
    let settings: Value = serde_json::from_str(disk.text(&path)).unwrap();
    assert_eq!(settings, json!({}));
}

#[test]
fn a_plugin_of_opencode_is_found_in_every_form() {
    for (path, text) in [
        ("/opencode/tui.json", r#"{"plugin":["./ours.js"]}"#),
        (
            "/opencode/tui.jsonc",
            r#"{"plugin":[["./ours.js",{"enabled":true}]]}"#,
        ),
    ] {
        let mut disk = Memory::with(&[(path, text)]);
        assert!(tui_plugin(&disk, "./ours.js"));
        let changed = change(&mut disk, |draft| {
            remove_plugins(draft, FOLDER, "./ours.js", "./ours")
        });
        assert_eq!(changed, [path]);
        assert!(!tui_plugin(&disk, "./ours.js"));
    }
}

#[test]
fn the_second_opencode_keeps_the_options_of_a_plugin() {
    let path = "/opencode/cli.json";
    let was = r#"{"theme":{"name":"catppuccin"},"plugins":[{"package":"./ours","options":{"custom":true}},"example"]}"#;
    let mut disk = Memory::with(&[(path, was)]);
    let add = |disk: &mut Memory| {
        change(disk, |draft| add_cli_plugin(draft, FOLDER, STATE, "./ours")).unwrap()
    };
    assert!(add(&mut disk));
    assert_eq!(disk.text(path), was);
    change(&mut disk, |draft| {
        remove_plugins(draft, FOLDER, "./ours.js", "./ours")
    });
    let settings: Value = serde_json::from_str(disk.text(path)).unwrap();
    assert_eq!(
        settings,
        json!({"theme": {"name": "catppuccin"}, "plugins": ["example"]})
    );
    assert!(add(&mut disk) && add(&mut disk));
    let settings: Value = serde_json::from_str(disk.text(path)).unwrap();
    assert_eq!(settings["plugins"], json!(["example", "./ours"]));
}

#[test]
fn the_second_opencode_first_moves_its_old_settings() {
    for (files, added) in [
        (&[][..], true),
        (&[("/opencode/tui.json", "{}")], false),
        (&[("/state/kv.json", "{}")], false),
    ] {
        let mut disk = Memory::with(files);
        let done = change(&mut disk, |draft| {
            add_cli_plugin(draft, FOLDER, STATE, "./ours")
        });
        assert_eq!(done, Ok(added));
        assert_eq!(disk.files.contains_key("/opencode/cli.json"), added);
        let machine = linux();
        let draft = Draft::new(&machine, &disk);
        assert_eq!(cli_plugin_is_configured(&draft, FOLDER, "./ours"), added);
    }
}

#[test]
fn a_plugin_list_that_is_none_is_not_touched() {
    let disk = Memory::with(&[("/opencode/cli.json", r#"{"plugins":{}}"#)]);
    let machine = linux();
    assert!(validate_tui_plugin_config(&Draft::new(&machine, &disk), FOLDER).is_err());
}
