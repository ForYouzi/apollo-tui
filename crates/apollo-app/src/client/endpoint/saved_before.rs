//! The machines that v0.5.8 saved in a file of its own. The list is core's now, so each of them
//! goes there as soon as it answers. The file stays as it is.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;

use crate::core::{machines, Core, CoreError};

const FILE: &str = "endpoints.json";
/// Which of them are in core, by the id of that core.
const DONE_FILE: &str = "endpoints-in-core.json";
/// How many names to try when others have the first one.
const NAMES: usize = 9;

#[derive(Deserialize)]
struct Before {
    #[serde(default)]
    ssh: Vec<Saved>,
}

#[derive(Deserialize)]
struct Saved {
    id: String,
    label: String,
    target: String,
    session: String,
    #[serde(default = "is_on")]
    enabled: bool,
}

fn is_on() -> bool {
    true
}

type Done = BTreeMap<String, BTreeSet<String>>;

/// Gives core those that it has not got yet. This can take its time, as core dials them.
pub(in crate::client) fn give_to_core(core: &Core) {
    let folder = crate::config::state_dir().join("client");
    give(&folder, core.id(), |saved| add(core, saved));
}

fn give(folder: &Path, core: &str, mut add: impl FnMut(&Saved) -> Result<(), CoreError>) {
    let Ok(content) = std::fs::read(folder.join(FILE)) else {
        return;
    };
    let Ok(before) = serde_json::from_slice::<Before>(&content) else {
        tracing::error!("cannot read the machines that were saved before: {FILE} is damaged");
        return;
    };
    let done_file = folder.join(DONE_FILE);
    let read_done = || -> Done {
        std::fs::read(&done_file)
            .ok()
            .and_then(|content| serde_json::from_slice(&content).ok())
            .unwrap_or_default()
    };
    let done = read_done().remove(core).unwrap_or_default();
    for saved in before.ssh.iter().filter(|saved| !done.contains(&saved.id)) {
        if let Err(error) = add(saved) {
            tracing::error!(
                "the machine {} of v0.5.8 is not in the list yet: {}. The next window tries again",
                saved.label,
                crate::logging::known(&error)
            );
            continue;
        }
        // Another window may have written meanwhile.
        let mut done = read_done();
        done.entry(core.to_owned())
            .or_default()
            .insert(saved.id.clone());
        let written = serde_json::to_vec_pretty(&done)
            .map_err(|error| error.to_string())
            .and_then(|content| {
                super::catalog::store_private_json(&done_file, &content, "list of machines")
            });
        if let Err(error) = written {
            tracing::debug!("the next window adds a machine again: {error}");
        }
    }
}

/// A label of v0.5.8 as a name that core takes.
fn name_of(label: &str) -> String {
    let plain = |letter: char| match letter.to_ascii_lowercase() {
        letter if letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_' | '.') => letter,
        _ => '-',
    };
    let name: String = label.chars().map(plain).collect();
    let name = name.trim_matches(|letter: char| !letter.is_ascii_alphanumeric());
    match name.get(..machines::NAME_LENGTH).unwrap_or(name) {
        "" => "machine".to_owned(),
        name => name.to_owned(),
    }
}

fn add(core: &Core, saved: &Saved) -> Result<(), CoreError> {
    let name = name_of(&saved.label);
    let mut last = None;
    for number in 1..=NAMES {
        let name = match number {
            1 => name.clone(),
            _ => format!("{name:.29}-{number}"),
        };
        match machines::add(core, &name, &saved.target, &saved.session) {
            Ok(()) if saved.enabled => return Ok(()),
            Ok(()) => return machines::turn(core, &name, false).map(drop),
            Err(error) if error.kind == "already_added" => return Ok(()),
            Err(error) if error.kind == "name_taken" => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| CoreError::new("name_taken", "no name is free")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_becomes_a_name_of_core() {
        assert_eq!(name_of("Demo online"), "demo-online");
        assert_eq!(name_of(" (B\u{fc}ro) "), "b-ro");
        assert_eq!(name_of("\u{5bb6}"), "machine");
        assert_eq!(name_of(&"x".repeat(80)).len(), 32);
    }

    #[test]
    fn a_machine_that_does_not_answer_is_tried_again_and_the_others_are_not() {
        let folder = std::env::temp_dir().join(format!("apollo-before-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let of = |id: &str, label: &str| {
            serde_json::json!({"id": id, "label": label, "target": "you@box",
                               "session": "default", "enabled": true})
        };
        let file = serde_json::json!({"version": 1, "ssh": [of("a", "Far"), of("b", "Near")]});
        std::fs::write(folder.join(FILE), file.to_string()).unwrap();
        let asked = |core: &str| {
            let mut asked = Vec::new();
            give(&folder, core, |saved| {
                asked.push(saved.label.clone());
                match saved.label.as_str() {
                    "Far" => Err(CoreError::new("unreachable", "no route")),
                    _ => Ok(()),
                }
            });
            asked
        };
        assert_eq!(asked("one"), ["Far", "Near"]);
        assert_eq!(asked("one"), ["Far"]);
        assert_eq!(asked("two"), ["Far", "Near"], "each core has a list");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
