//! The example documents, for this crate and for whoever reads or writes the layout without it.
//! Each says what a repair or an intent makes of a layout. `UPDATE_EXAMPLES=1` writes what comes
//! out now: read the difference before you commit it.

use std::collections::BTreeMap;
use std::path::Path;

use apollo_layout::{fits, label_changes, repair, Intent, Layout, Seen};
use serde_json::{json, Value};

fn read(value: &Value) -> Layout {
    let layout = Layout::read(value.clone()).unwrap();
    assert_eq!(
        &json!(layout),
        value,
        "read and written back it is the same"
    );
    layout
}

#[test]
fn every_example_gives_what_it_says() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    files.sort();
    assert!(files.len() >= 15);
    for file in files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let mut example: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let before = read(&example["layout"]);
        let result = if example["intent"].is_null() {
            let seen: Seen = serde_json::from_value(example["seen"].clone()).unwrap();
            let repaired = repair(&before, &seen);
            assert_eq!(repaired, repair(&before, &seen), "{name}: twice the same");
            let nothing = repaired.layout == before && repaired.kill.is_empty();
            assert_eq!(fits(&before, &seen), nothing, "{name}");
            json!({"layout": repaired.layout, "kill": repaired.kill})
        } else {
            let intent: Intent = serde_json::from_value(example["intent"].clone()).unwrap();
            assert_eq!(json!(intent), example["intent"], "{name}");
            match before.apply(&intent) {
                Ok(done) => {
                    let labels = label_changes(&before, &done.layout);
                    let labels: BTreeMap<_, _> = labels.into_iter().collect();
                    json!({"layout": done.layout, "made": done.made, "kill": done.kill,
                           "labels": labels})
                }
                Err(refused) => json!({"refused": refused}),
            }
        };
        if !result["layout"].is_null() {
            read(&result["layout"]);
        }
        if std::env::var_os("UPDATE_EXAMPLES").is_some() {
            example["result"] = result;
            std::fs::write(&file, format!("{example:#}\n")).unwrap();
        } else {
            assert_eq!(result, example["result"], "{name}: {}", example["about"]);
        }
    }
}
