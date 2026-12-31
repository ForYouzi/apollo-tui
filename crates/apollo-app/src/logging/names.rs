//! How a line says which terminal it is about: by its id, and by what a person calls it.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

/// What a line calls each name, and the label that has it: only names that a person gave. What core
/// calls a terminal can be the title of a session.
const NAMES: [(&str, &str); 3] = [
    ("agent", "apollo.name"),
    ("pane", "apollo.given-pane"),
    ("space", "apollo.given-space"),
];
const LONGEST: usize = 60;

type Names = [Option<String>; NAMES.len()];

/// The last names of every terminal this process heard of, also of closed ones.
static KNOWN: Mutex<BTreeMap<String, Names>> = Mutex::new(BTreeMap::new());

/// Remembers the names among all labels of a terminal.
pub(crate) fn name_terminal(id: &str, labels: &BTreeMap<String, String>) {
    let name = |label| labels.get(label).filter(|name| !name.trim().is_empty());
    let names = NAMES.map(|(_, label)| name(label).map(|name| quoted(name)));
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known.insert(id.to_owned(), names);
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
        let name = |labels: &[(&str, &str)]| {
            let labels = labels
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()));
            name_terminal(id, &labels.collect());
            terminal(id)
        };
        assert_eq!(terminal(id), id);
        assert_eq!(name(&[("apollo.pane", "w1:p1"), ("apollo.name", " ")]), id);
        let all = [
            ("apollo.given-space", "storefront"),
            ("apollo.given-pane", "server"),
            ("apollo.name", "修复 \"登录\" \\"),
        ];
        assert_eq!(
            name(&all),
            r#"logging-test-t7 (agent "修复 \"登录\" \\", pane "server", space "storefront")"#
        );
        assert_eq!(name(&all[..1]), r#"logging-test-t7 (space "storefront")"#);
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
