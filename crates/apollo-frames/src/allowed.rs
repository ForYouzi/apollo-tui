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

/// One line that a build may show beside those of a stored frame.
struct New {
    frame: &'static str,
    /// The stored line that it stands behind.
    after: &'static str,
    now: &'static str,
    line: &'static str,
    why: &'static str,
}

const NEW: [New; 1] = [New {
    frame: "identity/00-environment.txt",
    after: "APOLLO_BIN_PATH=/apollo/apollo-server",
    now: "APOLLO_CORE_PATH=/core/apollo-core",
    line: "the lead on 2026-12-29",
    why: "apollo in a pane needs core when the shell there has another PATH",
}];

/// Screens that got something new on purpose. They are stored once more in `v1.0.0`, and compared
/// with that.
const GROWN: [(&str, &str); 5] = [
    ("menus/02-tab.txt", "the menu of a tab starts agents"),
    ("menus/03-tab-second.txt", "the menu of a tab starts agents"),
    ("menus/04-pane.txt", "a working agent can be interrupted"),
    (
        "menus/05-pane-second.txt",
        "a working agent can be interrupted",
    ),
    (
        "palette/04-help.txt",
        "there is no server whose release notes could be shown",
    ),
];

/// Why a frame is another one than in v0.5.8, if it is.
pub fn grown(frame: &str) -> Option<&'static str> {
    let found = GROWN.iter().find(|(name, _)| *name == frame);
    found.map(|(_, why)| *why)
}

/// One stored line that a build may leave out.
struct Gone {
    frame: &'static str,
    was: &'static str,
    line: &'static str,
    why: &'static str,
}

const GONE: [Gone; 1] = [Gone {
    frame: "identity/00-environment.txt",
    was: "APOLLO_SOCKET_PATH=/tmp/frames0/af-000000/run/apollo.sock",
    line: "F2",
    why: "no server of Apollo listens there: `apollo api call` does it",
}];

/// The stored frame with the allowed differences that `got` shows, and a note for each of them.
pub fn apply(frame: &str, want: &str, got: &str) -> (String, Vec<String>) {
    let mut notes = Vec::new();
    let mut lines: Vec<_> = want.split('\n').collect();
    let seen: Vec<_> = got.split('\n').collect();
    for new in NEW.iter().filter(|new| new.frame == frame) {
        let at = lines
            .iter()
            .position(|line| *line == new.after)
            .map(|at| at + 1);
        if let Some(at) = at.filter(|at| seen.get(*at) == Some(&new.now)) {
            lines.insert(at, new.now);
            notes.push(format!(
                "{frame}: {} is new: allowed by {}, {}",
                new.now, new.line, new.why
            ));
        }
    }
    for gone in GONE.iter().filter(|gone| gone.frame == frame) {
        let at = lines.iter().position(|line| *line == gone.was);
        // The line behind it stands in its place.
        if let Some(at) = at.filter(|at| seen.get(*at) == lines.get(at + 1)) {
            lines.remove(at);
            notes.push(format!(
                "{frame}: {} is gone: allowed by {}, {}",
                gone.was, gone.line, gone.why
            ));
        }
    }
    let want = lines.join("\n");
    let mut seen = seen.into_iter();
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
    fn one_new_line_is_accepted_in_its_place_and_no_other() {
        let want = "APOLLO_BIN_PATH=/apollo/apollo-server\nTERM=x\n";
        let core = "APOLLO_CORE_PATH=/core/apollo-core";
        let got = format!("APOLLO_BIN_PATH=/apollo/apollo\n{core}\nTERM=x\n");
        let (wanted, notes) = apply(FRAME, want, &got);
        assert_eq!(wanted, got);
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("APOLLO_CORE_PATH=/core/apollo-core is new: allowed by"));
        for got in [
            "APOLLO_BIN_PATH=/apollo/apollo-server\nAPOLLO_OTHER=1\nTERM=x\n".to_owned(),
            "APOLLO_BIN_PATH=/apollo/apollo-server\nAPOLLO_CORE_PATH=/elsewhere\nTERM=x\n"
                .to_owned(),
            format!("APOLLO_BIN_PATH=/apollo/apollo-server\nTERM=x\n{core}\n"),
        ] {
            assert_eq!(apply(FRAME, want, &got), (want.to_owned(), Vec::new()));
        }
        assert_eq!(apply("identity/01-xtversion.txt", want, &got).0, want);
    }

    #[test]
    fn one_line_may_be_gone_and_no_other() {
        let socket = "APOLLO_SOCKET_PATH=/tmp/frames0/af-000000/run/apollo.sock";
        let want = format!("A=1\n{socket}\nB=2\nTERM_PROGRAM=apollo\n");
        let got = "A=1\nB=2\nTERM_PROGRAM=kitty\n";
        let (wanted, notes) = apply(FRAME, &want, got);
        assert_eq!(wanted, got);
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains(&format!("{socket} is gone: allowed by F2")));
        for (frame, got) in [
            (FRAME, format!("A=1\n{socket}\nTERM_PROGRAM=apollo\n")),
            (
                FRAME,
                "A=1\nAPOLLO_SOCKET_PATH=/elsewhere\nB=2\n".to_owned(),
            ),
            ("identity/01-xtversion.txt", got.to_owned()),
        ] {
            assert_eq!(apply(frame, &want, &got), (want.clone(), Vec::new()));
        }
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
