use serde_json::{Value, json};

use super::*;

const ID: &str = "98eb3f24-ff28-46d9-b8ef-923a94959ad1";

fn words(line: &[&str]) -> Vec<String> {
    line.iter().map(|word| (*word).to_owned()).collect()
}

fn conversation(agent: Agent) -> Conversation {
    Conversation::new(agent, ID).unwrap()
}

/// What a command line comes back as.
fn back(argv: &[&str]) -> Option<Vec<String>> {
    let agent = if argv.iter().any(|word| word.contains("codex")) {
        Agent::Codex
    } else {
        Agent::Claude
    };
    let start = start_again(agent, Os::Linux, &words(argv), "")?;
    resume(&conversation(agent), &start)
}

#[test]
fn claude_comes_back_with_its_options_and_without_its_first_message() {
    let table: &[(&[&str], &[&str])] = &[
        (&[], &[]),
        (&["fix the login"], &[]),
        (
            &["--permission-mode", "plan"],
            &["--permission-mode", "plan"],
        ),
        (
            &["--permission-mode=acceptEdits", "go"],
            &["--permission-mode=acceptEdits"],
        ),
        (
            &["--dangerously-skip-permissions"],
            &["--dangerously-skip-permissions"],
        ),
        (
            &["--allow-dangerously-skip-permissions", "--restricted"],
            &["--allow-dangerously-skip-permissions", "--restricted"],
        ),
        (
            &["--model", "opus", "--effort", "high"],
            &["--model", "opus", "--effort", "high"],
        ),
        (
            &["--add-dir", "/a", "/b", "--verbose", "go"],
            &["--add-dir", "/a", "/b", "--verbose"],
        ),
        (
            &["--disallowedTools", "Bash", "Write", "--allowed-tools=Read"],
            &["--disallowedTools", "Bash", "Write", "--allowed-tools=Read"],
        ),
        (
            &["--tools", "", "--debug", "hooks", "go"],
            &["--tools", "", "--debug", "hooks"],
        ),
        // The conversation is picked anew, and nothing is forked again.
        (
            &["--resume", "other", "--model", "opus"],
            &["--model", "opus"],
        ),
        (&["--resume"], &[]),
        (
            &["--resume=other", "-c", "--continue", "--fork-session"],
            &[],
        ),
        (
            &[
                "--session-id",
                "x",
                "-n",
                "old name",
                "--worktree",
                "w",
                "-r",
            ],
            &[],
        ),
        // A value is never read as an option, and nothing after `--` is one.
        (&["--name", "--dangerously-skip-permissions"], &[]),
        (
            &[
                "--append-system-prompt",
                "--dangerously-skip-permissions",
                "hi",
            ],
            &["--append-system-prompt", "--dangerously-skip-permissions"],
        ),
        (
            &["--append-system-prompt", "", "first"],
            &["--append-system-prompt", ""],
        ),
        (
            &["--effort=high", "--debug", "--", "--verbose"],
            &["--effort=high", "--debug"],
        ),
        (&["-", "--ide"], &["--ide"]),
    ];
    for (args, options) in table {
        let expected = [&["claude"], *options, &["--resume", ID]].concat();
        for program in [
            &["claude"][..],
            &["/opt/bin/claude"],
            &[
                "node",
                "--no-warnings",
                "/lib/@anthropic-ai/claude-code/cli.js",
            ],
        ] {
            let argv = [program, *args].concat();
            assert_eq!(back(&argv), Some(words(&expected)), "{argv:?}");
        }
    }
}

#[test]
fn what_cannot_come_back_as_it_was_does_not_come_back() {
    let long = "x".repeat(MOST_BYTES);
    let folders = vec!["d"; MOST_ARGS];
    let folders = [&["claude", "--add-dir"][..], &folders].concat();
    let table: &[&[&str]] = &[
        &["claude", "--new-option"],
        &["claude", "--new-option=x", "--model", "opus"],
        &["claude", "--print"],
        &["claude", "--model"],
        &["claude", "--append-system-prompt", "two\nlines"],
        &["claude", "--append-system-prompt", &long],
        &folders,
        &["vim", "claude"],
        &["/bin/sh", "/usr/bin/claude"],
        &["codex", "--sandbox", "read-only", "--new-option"],
        &["codex", "-a"],
    ];
    for argv in table {
        assert_eq!(back(argv), None, "{:?}", &argv[..2]);
    }
}

#[test]
fn codex_comes_back_with_its_options_too() {
    let table: &[(&[&str], &[&str])] = &[
        (&["fix it"], &[]),
        (
            &["--sandbox", "read-only", "-a", "never", "go"],
            &["--sandbox", "read-only", "-a", "never"],
        ),
        (&["--yolo", "-m", "gpt"], &["--yolo", "-m", "gpt"]),
        (
            &["-c", "model=\"x\"", "resume", "other"],
            &["-c", "model=\"x\""],
        ),
        (&["resume", "--last", "--search", "go"], &["--search"]),
        (
            &["-i", "a.png", "b.png", "--sandbox=workspace-write"],
            &["--sandbox=workspace-write"],
        ),
    ];
    for (args, options) in table {
        let expected = [&["codex", "resume", ID], *options].concat();
        let argv = [&["codex"], *args].concat();
        assert_eq!(back(&argv), Some(words(&expected)), "{argv:?}");
    }
}

#[test]
fn an_agent_whose_options_are_not_known_comes_back_only_without_any() {
    for (argv, comes) in [
        (&["opencode"][..], true),
        (&["opencode", "--session", "other"], true),
        (
            &[
                "node",
                "/usr/lib/node_modules/opencode/bin/opencode",
                "fix it",
            ],
            true,
        ),
        (&["opencode", "--port", "0"], false),
        (&["opencode", "--yolo"], false),
        (&["vim", "opencode"], false),
    ] {
        let again = start_again(Agent::OpenCode, Os::Linux, &words(argv), "");
        assert_eq!(again, comes.then(|| words(&["opencode"])), "{argv:?}");
    }
    assert_eq!(
        start_again(Agent::Gemini, Os::Linux, &words(&["gemini"]), ""),
        None
    );
}

#[test]
fn only_what_can_go_into_a_command_is_a_conversation() {
    for (agent, id, is) in [
        (Agent::Claude, ID, true),
        (Agent::Letta, "default:agent-1", true),
        (Agent::Codex, "abc; rm -rf /", false),
        (Agent::Codex, "--yolo", false),
        (Agent::Codex, "", false),
        (Agent::Codex, "a\nb", false),
        (Agent::Codex, "/a/b", false),
        (Agent::Pi, "/a b/c.jsonl", true),
        (Agent::Omp, r"C:\a\b.jsonl", true),
        (Agent::Pi, "a/b.jsonl", false),
        (Agent::Pi, "/a\nb", false),
    ] {
        let found = Conversation::new(agent, id);
        assert_eq!(found.is_some(), is, "{id}");
        if let Some(found) = found {
            assert_eq!(
                Conversation::parse(&found.to_string()).as_ref(),
                Some(&found)
            );
            assert_eq!(found.key(), format!("{}/{id}", agent.label()));
        }
    }
    // Another word for the same agent.
    let other = Conversation::parse("antigravity/x").unwrap();
    assert_eq!(other.to_string(), "agy/x");
    assert_eq!(Conversation::parse("goose/x"), None);
}

#[test]
fn a_label_is_only_about_the_process_that_wrote_it() {
    let processes = Processes::read(&json!({"complete": true, "processes": [
        {"pid": 20, "started_ms": 5, "argv": ["claude"], "name": "claude"}
    ]}));
    let labels = |pid: &str| {
        BTreeMap::from([
            (CONVERSATION_LABEL.to_owned(), format!("claude/{ID}")),
            (PID_LABEL.to_owned(), pid.to_owned()),
        ])
    };
    let found = Conversation::of_terminal(&labels("20"), &processes);
    assert_eq!(found, Some(conversation(Agent::Claude)));
    assert_eq!(Conversation::of_terminal(&labels("21"), &processes), None);
    assert_eq!(Conversation::of_terminal(&labels(""), &processes), None);
}

#[test]
fn a_process_without_a_folder_has_the_default_one() {
    let mut labels = BTreeMap::from([(PID_LABEL.to_owned(), "20".to_owned())]);
    assert_eq!(told_folder(&labels, 20), Some(""));
    assert_eq!(told_folder(&labels, 21), None);
    labels.insert(FOLDER_LABEL.to_owned(), "/work/claude".to_owned());
    assert_eq!(told_folder(&labels, 20), Some("/work/claude"));
    assert_eq!(told_folder(&labels, 21), None);
    assert_eq!(told_folder(&BTreeMap::new(), 20), None);
}

#[test]
fn a_plain_agent_never_gets_the_rights_of_the_one_before_it() {
    let argv = words(&["claude", "--dangerously-skip-permissions"]);
    let start = start_again(Agent::Claude, Os::Linux, &argv, "");
    let old = Owner {
        pid: 20,
        started_ms: 1,
        group: Some(20),
    };
    let (label, why) = resume_label(Agent::Claude, &old, start.as_deref());
    assert_eq!(why, None);
    let conversation = conversation(Agent::Claude);
    assert!(from_label(&label, &old, &conversation).is_some());
    for other in [
        Owner { pid: 21, ..old },
        Owner {
            started_ms: 2,
            ..old
        },
    ] {
        assert_eq!(from_label(&label, &other, &conversation), None);
    }
    let codex = Conversation::new(Agent::Codex, ID).unwrap();
    assert_eq!(from_label(&label, &old, &codex), None);
    assert_eq!(from_label("", &old, &conversation), None);
}

#[test]
fn the_newest_terminal_keeps_a_conversation() {
    assert_eq!(who_keeps([("t1", 5), ("t2", 9), ("t3", 7)]), Some("t2"));
    assert_eq!(who_keeps([]), None);
}

/// The examples, for this crate, for the hooks and for the clients. `UPDATE_EXAMPLES=1` writes what
/// comes out now: read the difference before you commit it.
#[test]
fn every_example_gives_what_it_says() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/resume");
    let mut count = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let file = file.unwrap().path();
        let text = std::fs::read_to_string(&file).unwrap();
        let mut example: Value = serde_json::from_str(&text).unwrap();
        let agent = Agent::from_label(example["agent"].as_str().unwrap()).unwrap();
        let os = Os::read(example["os"].as_str().unwrap());
        let argv: Vec<String> = serde_json::from_value(example["argv"].clone()).unwrap();
        let owner: Owner = serde_json::from_value(example["owner"].clone()).unwrap();
        let conversation = Conversation::parse(example["conversation"].as_str().unwrap()).unwrap();
        let start = start_again(agent, os, &argv, example["folder"].as_str().unwrap());
        let (label, why) = resume_label(agent, &owner, start.as_deref());
        let resumed = from_label(&label, &owner, &conversation);
        let result = json!({
            "start": start, "label": label, "why": why, "resume": resumed,
            "key": conversation.key(),
        });
        // Without a hook a client gives the same command, but for a label that can't have it.
        if why.is_none() {
            let direct = start.and_then(|start| super::resume(&conversation, &start));
            assert_eq!(direct, resumed, "{file:?}");
        }
        if std::env::var_os("UPDATE_EXAMPLES").is_some() {
            example["result"] = result;
            std::fs::write(&file, format!("{example:#}\n")).unwrap();
        } else {
            assert_eq!(example["result"], result, "{file:?}");
        }
        count += 1;
    }
    assert!(count >= 20);
}
