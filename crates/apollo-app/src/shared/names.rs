//! Names of documents and topics. Core allows only `a-z 0-9 - _ .` in them.

/// Write an id so that it can be part of a document's name: `w1:p1` becomes
/// `w1_3ap1`. Two ids never give the same text.
pub(crate) fn part(id: &str) -> String {
    let mut name = String::with_capacity(id.len());
    for byte in id.bytes() {
        match byte {
            b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' => name.push(byte as char),
            _ => name.push_str(&format!("_{byte:02x}")),
        }
    }
    name
}

/// Whether core keeps this document only in memory. Core refuses a write that
/// asks for the other kind.
pub(crate) fn is_ephemeral(name: &str) -> bool {
    name == "tui.title"
        || name == super::hooks::DOCUMENT
        || name == super::hooks::AGENTS
        || ["tui.lease.", "apollo.window.", "tui.team."]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_become_document_names() {
        assert_eq!(part("w1:p1"), "w1_3ap1");
        assert_eq!(part("wA:t2"), "w_41_3at2");
        assert_eq!(part("a_b"), "a_5fb");
        assert_eq!(part("t7"), "t7");
        assert_eq!(part("é"), "_c3_a9");
        assert_ne!(part("w1:p1"), part("w1_3ap1"));
    }

    #[test]
    fn leases_windows_and_teams_stay_in_memory() {
        assert!(is_ephemeral("tui.lease.detect"));
        assert!(is_ephemeral("apollo.window.a"));
        assert!(is_ephemeral("tui.team.x.y"));
        assert!(is_ephemeral("tui.title"));
        assert!(is_ephemeral("tui.hooks"));
        assert!(is_ephemeral("tui.hooks.agents"));
        assert!(!is_ephemeral("apollo.layout"));
        assert!(!is_ephemeral("apollo.names"));
    }
}
