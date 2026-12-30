//! How a line says which terminal it is about: by its id, and by what a person calls it.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

/// What a line calls each name, and the label that has it. Core reads the same for its log.
const NAMES: [(&str, &str); 3] = [
    ("agent", "apollo.name"),
    ("pane", "apollo.pane-name"),
    ("space", "apollo.space-name"),
];
const LONGEST: usize = 60;

type Names = [Option<String>; NAMES.len()];

/// The last names of every terminal this process heard of, also of closed ones.
static KNOWN: Mutex<BTreeMap<String, Names>> = Mutex::new(BTreeMap::new());

/// Remembers those of `labels` that are names. Others stay as they are; an empty one goes.
pub(crate) fn name_terminal<'a>(
    id: &str,
    labels: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) {
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    for (label, value) in labels {
        let Some(at) = NAMES.iter().position(|(_, name)| *name == label) else {
            continue;
        };
        let names = known.entry(id.to_owned()).or_default();
        names[at] = value.filter(|name| !name.trim().is_empty()).map(quoted);
    }
}

/// `t7 (agent "Fix login", pane "server", space "storefront")`, with the names there are.
pub(crate) fn terminal(id: &str) -> String {
    let known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let names: Vec<_> = known
        .get(id)
        .into_iter()
        .flat_map(|names| NAMES.iter().zip(names))
        .filter_map(|((what, _), name)| Some(format!("{what} {}", name.as_ref()?)))
        .collect();
    if names.is_empty() {
        id.to_owned()
    } else {
        format!("{id} ({})", names.join(", "))
    }
}

/// People choose these: whatever is in one, it ends at its last quote.
pub(crate) fn quoted(name: &str) -> String {
    let mut short: String = name.chars().take(LONGEST).collect();
    if short.len() < name.len() {
        short.push('…');
    }
    format!("\"{}\"", short.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_has_the_names_there_are_in_one_order() {
        let id = "logging-test-t7";
        assert_eq!(terminal(id), id);
        name_terminal(
            id,
            [("tui.pane", Some("w1:p1")), ("apollo.name", Some(" "))],
        );
        assert_eq!(terminal(id), id);
        name_terminal(
            id,
            [
                ("apollo.space-name", Some("storefront")),
                ("apollo.pane-name", Some("storefront #1")),
            ],
        );
        name_terminal(id, [("apollo.name", Some("修复 \"登录\" \\"))]);
        assert_eq!(
            terminal(id),
            r#"logging-test-t7 (agent "修复 \"登录\" \\", pane "storefront #1", space "storefront")"#
        );
        name_terminal(id, [("apollo.name", None), ("apollo.pane-name", Some(""))]);
        assert_eq!(terminal(id), r#"logging-test-t7 (space "storefront")"#);
    }

    #[test]
    fn a_long_name_is_cut() {
        assert_eq!(quoted(&"界".repeat(60)), format!("\"{}\"", "界".repeat(60)));
        assert_eq!(
            quoted(&"界".repeat(61)),
            format!("\"{}…\"", "界".repeat(60))
        );
    }
}
