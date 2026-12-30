//! What may differ from v0.5.8, each with the line of the specification that asks for it.

/// One line of a stored frame, and what a build may show in its place.
struct Allowed {
    /// The file, such as `identity/00-environment.txt`.
    frame: &'static str,
    was: &'static str,
    now: &'static str,
    /// The line of the specification (ForYouzi/apollo-core#8).
    line: &'static str,
    why: &'static str,
}

const ALLOWED: [Allowed; 5] = [
    Allowed {
        frame: "identity/00-environment.txt",
        was: "TERM_PROGRAM=apollo",
        now: "TERM_PROGRAM=kitty",
        line: "C2",
        why: "programs show images in a terminal they know",
    },
    Allowed {
        frame: "identity/00-environment.txt",
        was: "TERM_PROGRAM_VERSION=VERSION",
        now: "TERM_PROGRAM_VERSION=apollo VERSION",
        line: "C2",
        why: "the version says that it is Apollo",
    },
    Allowed {
        frame: "identity/00-environment.txt",
        was: "APOLLO_BIN_PATH=/apollo/apollo-server",
        now: "APOLLO_BIN_PATH=/apollo/apollo",
        line: "F2",
        why: "Apollo is one program: v0.5.8 had apollo-server for this",
    },
    Allowed {
        frame: "identity/02-attributes.txt",
        was: r"(start)             [\x1b[?62;22c\x1b[>1;0;0c]",
        now: r"(start)             [\x1b[?62;22c\x1b[>1;10;0c]",
        line: "the lead on 2026-12-29",
        why: "the terminal of apollo-core says its own version",
    },
    Allowed {
        frame: "identity/03-colors.txt",
        was: r"(start)             [\x1b]10;rgb:e0e0/e0e0/e0e0\x1b\\\x1b]11;rgb:1010/1010/1010\x1b\\\x1b]4;1;rgb:cccc/6666/6666\x1b\\]",
        now: r"(start)             [\x1b]10;rgb:e0e0/e0e0/e0e0\x07\x1b]11;rgb:1010/1010/1010\x07\x1b]4;1;rgb:cccc/6666/6666\x07]",
        line: "the lead on 2026-12-29",
        why: "an answer ends as the question did, with BEL",
    },
];

/// The stored frame with the allowed differences that `got` shows, and a note for each of them.
pub fn apply(frame: &str, want: &str, got: &str) -> (String, Vec<String>) {
    let mut notes = Vec::new();
    let mut seen = got.split('\n');
    let lines: Vec<_> = want
        .split('\n')
        .map(|was| {
            let now = seen.next();
            let allowed = ALLOWED
                .iter()
                .find(|a| a.frame == frame && a.was == was && Some(a.now) == now);
            allowed.map_or(was, |a| {
                notes.push(format!(
                    "{frame}: {} instead of {}: allowed by {}, {}",
                    a.now, a.was, a.line, a.why
                ));
                a.now
            })
        })
        .collect();
    (lines.join("\n"), notes)
}

#[cfg(test)]
mod tests {
    use super::apply;

    const FRAME: &str = "identity/00-environment.txt";

    #[test]
    fn an_allowed_difference_is_accepted_and_told() {
        let (want, got) = ("A=1\nTERM_PROGRAM=apollo\n", "A=1\nTERM_PROGRAM=kitty\n");
        let (wanted, notes) = apply(FRAME, want, got);
        assert_eq!(wanted, got);
        assert_eq!(
            notes,
            [
                "identity/00-environment.txt: TERM_PROGRAM=kitty instead of TERM_PROGRAM=apollo: \
              allowed by C2, programs show images in a terminal they know"
            ]
        );
    }

    #[test]
    fn what_did_not_change_needs_no_note() {
        let want = "TERM_PROGRAM=apollo\n";
        assert_eq!(apply(FRAME, want, want), (want.to_owned(), Vec::new()));
    }

    #[test]
    fn any_other_difference_stays_one() {
        let want = "TERM_PROGRAM=apollo\nA=1\n";
        for (frame, got) in [
            (FRAME, "TERM_PROGRAM=ghostty\nA=1\n"),
            (FRAME, "A=1\nTERM_PROGRAM=kitty\n"),
            ("identity/01-xtversion.txt", "TERM_PROGRAM=kitty\nA=1\n"),
        ] {
            assert_eq!(apply(frame, want, got), (want.to_owned(), Vec::new()));
        }
        let (wanted, notes) = apply(FRAME, want, "TERM_PROGRAM=kitty\nA=2\n");
        assert_eq!(wanted, "TERM_PROGRAM=kitty\nA=1\n");
        assert_eq!(notes.len(), 1);
    }
}
