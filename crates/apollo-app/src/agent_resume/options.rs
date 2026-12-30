//! An agent comes back with the options that it was started with, above all those about its
//! permissions, and without its first message. With an option that is not known here, what it
//! allows or takes away can't be promised: then the pane gets a shell.
//!
//! For Claude Code these are the rules of the Apollo app, in its `src/resume.rs`. Codex takes the
//! same options before and after `resume`. Of other agents only the conversation is known.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use super::{AgentResumePlan, PersistedAgentSession, MAX_RESUME_ARGS, MAX_RESUME_ARGV_BYTES};

/// The options that an agent can come back with, by how they take values, and those that only
/// picked a conversation or started it (`gone`), which must not be used twice.
struct Options {
    /// The variable that moves its folder.
    folder: &'static str,
    alone: &'static [&'static str],
    one: &'static [&'static str],
    /// One value, then any that don't look like options.
    many: &'static [&'static str],
    maybe: &'static [&'static str],
    gone_alone: &'static [&'static str],
    gone_one: &'static [&'static str],
    gone_many: &'static [&'static str],
    gone_maybe: &'static [&'static str],
}

const CLAUDE: Options = Options {
    folder: "CLAUDE_CONFIG_DIR",
    alone: &[
        "--allow-account-switch",
        "--allow-dangerously-skip-permissions",
        "--dangerously-skip-permissions",
        "--ax-screen-reader",
        "--bare",
        "--brief",
        "--chrome",
        "--no-chrome",
        "--disable-slash-commands",
        "--exclude-dynamic-system-prompt-sections",
        "--ide",
        "--restricted",
        "--safe-mode",
        "--strict-mcp-config",
        "--verbose",
    ],
    one: &[
        "--model",
        "--permission-mode",
        "--effort",
        "--agent",
        "--agents",
        "--append-system-prompt",
        "--append-system-prompt-file",
        "--system-prompt",
        "--system-prompt-file",
        "--system-prompt-snapshot",
        "--settings",
        "--setting-sources",
        "--fallback-model",
        "--plugin-dir",
        "--plugin-url",
        "--autocompact",
        "--debug-file",
        "--remote-control-session-name-prefix",
    ],
    many: &[
        "--add-dir",
        "--allowedTools",
        "--allowed-tools",
        "--disallowedTools",
        "--disallowed-tools",
        "--tools",
        "--mcp-config",
        "--betas",
    ],
    maybe: &["--debug", "-d", "--prompt-suggestions", "--remote-control"],
    gone_alone: &["--continue", "-c", "--fork-session"],
    // The conversation keeps the name it has now.
    gone_one: &["--name", "-n", "--session-id"],
    gone_many: &[],
    gone_maybe: &["--resume", "-r", "--from-pr", "--worktree", "-w"],
};

const CODEX: Options = Options {
    folder: "CODEX_HOME",
    alone: &[
        "--strict-config",
        "--search",
        "--no-alt-screen",
        "--no-daemon",
        "--oss",
        "--full-auto",
        "--approve-for-me",
        "--not-so-yolo",
        "--dangerously-bypass-approvals-and-sandbox",
        "--yolo",
        "--dangerously-bypass-hook-trust",
    ],
    one: &[
        "--model",
        "-m",
        "--local-provider",
        "--profile",
        "-p",
        "--sandbox",
        "-s",
        "--ask-for-approval",
        "-a",
        "--config",
        "-c",
        "--enable",
        "--disable",
        "--cd",
        "-C",
        "--add-dir",
    ],
    many: &[],
    maybe: &[],
    gone_alone: &["--last", "--all", "--include-non-interactive", "--worktree"],
    gone_one: &[],
    gone_many: &["--image", "-i"],
    gone_maybe: &[],
};

fn of(agent: &str) -> Option<&'static Options> {
    match agent {
        "claude" => Some(&CLAUDE),
        "codex" => Some(&CODEX),
        _ => None,
    }
}

/// The variable that has to come back with this agent. `None` when its options are not known
/// here at all, so that it can only come back without them.
pub(crate) fn folder_variable(agent: &str) -> Option<&'static str> {
    of(agent).map(|options| options.folder)
}

/// Where the arguments of this agent begin in `argv`, if that is what it runs. Installs of npm
/// run as `node <script>`.
fn arguments_of(agent: &str, argv: &[String]) -> Option<usize> {
    let split = |path: &str| {
        let path = if cfg!(windows) {
            path.replace('\\', "/").to_lowercase()
        } else {
            path.to_owned()
        };
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
        let name = name
            .strip_suffix(".exe")
            .filter(|_| cfg!(windows))
            .unwrap_or(name);
        (name.to_owned(), format!("/{folder}/"))
    };
    let (mut name, mut folder) = split(argv.first()?);
    let mut at = 0;
    if matches!(name.as_str(), "node" | "bun") {
        at = argv.iter().skip(1).position(|arg| !arg.starts_with('-'))? + 1;
        (name, folder) = split(&argv[at]);
    }
    let script = match agent {
        "claude" => name == "cli.js" && folder.contains("/@anthropic-ai/claude-code/"),
        "codex" => name == "codex.js" && folder.contains("/@openai/codex/"),
        _ => false,
    };
    (name == agent || script).then_some(at + 1)
}

/// Whether `argv` starts this agent.
pub(crate) fn runs(agent: &str, argv: &[String]) -> bool {
    arguments_of(agent, argv).is_some()
}

/// The options to start an agent with again, without a first message. `None`: one isn't known
/// here.
fn kept(options: &Options, args: &[String]) -> Option<Vec<String>> {
    let o = options;
    let (mut out, mut args) = (Vec::new(), args.iter().peekable());
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            continue;
        }
        if let Some((name, _)) = arg.split_once('=') {
            if [o.one, o.many, o.maybe]
                .iter()
                .any(|list| list.contains(&name))
            {
                out.push(arg.clone());
            } else if ![o.gone_one, o.gone_many, o.gone_maybe]
                .iter()
                .any(|list| list.contains(&name))
            {
                return None;
            }
            continue;
        }
        let has = |list: &[&str]| list.contains(&arg.as_str());
        let mut taken = vec![arg.clone()];
        // A required value is the next word, even one that looks like an option.
        if has(o.one) || has(o.many) || has(o.gone_one) || has(o.gone_many) {
            taken.push(args.next()?.clone());
        }
        if has(o.maybe) || has(o.gone_maybe) {
            taken.extend(args.next_if(|arg| !arg.starts_with('-')).cloned());
        }
        if has(o.many) || has(o.gone_many) {
            while let Some(value) = args.next_if(|arg| !arg.starts_with('-')) {
                taken.push(value.clone());
            }
        }
        if [o.alone, o.one, o.many, o.maybe]
            .iter()
            .any(|list| has(list))
        {
            out.append(&mut taken);
        } else if ![o.gone_alone, o.gone_one, o.gone_many, o.gone_maybe]
            .iter()
            .any(|list| has(list))
        {
            return None;
        }
    }
    Some(out)
}

/// The command that starts this agent as `argv` did, without a conversation. `folder` is what its
/// variable says; without a word about it, the folder is the usual one. `None`: the agent can't
/// come back as it was.
pub(crate) fn start_again(
    agent: &str,
    argv: &[String],
    folder: Option<&str>,
) -> Option<Vec<String>> {
    let options = of(agent)?;
    let mut again = Vec::new();
    if let Some(folder) = folder.filter(|folder| !folder.is_empty()) {
        // `env` gives it the folder that a variable for one command gave it. Windows has none, and
        // a relative one depends on where it was set.
        if cfg!(windows) || !Path::new(folder).is_absolute() {
            return None;
        }
        again.extend(["env".to_owned(), format!("{}={folder}", options.folder)]);
    }
    again.push(agent.to_owned());
    again.extend(kept(options, &argv[arguments_of(agent, argv)?..])?);
    Some(again)
}

/// How an agent goes on with its conversation, started as [`start_again`] says. `None`: core
/// can't keep the command.
pub(crate) fn plan(session: &PersistedAgentSession, start: &[String]) -> Option<AgentResumePlan> {
    let mut plan = super::plan(&session.source, &session.agent, &session.session_ref)?;
    let program = start.iter().position(|word| *word == session.agent)?;
    let conversation = plan.argv.split_off(1);
    let (before, options) = start.split_at(program + 1);
    plan.argv = match session.agent.as_str() {
        "codex" => [before, &conversation, options].concat(),
        _ => [before, options, &conversation].concat(),
    };
    let fits = plan.argv.len() <= MAX_RESUME_ARGS
        && plan.argv.iter().map(String::len).sum::<usize>() <= MAX_RESUME_ARGV_BYTES
        && !plan
            .argv
            .iter()
            .any(|arg| arg.chars().any(char::is_control));
    fits.then_some(plan)
}

/// Claude Code can't open a conversation that has no message of the person: it only starts again.
/// Says whether that is so. `has_message` looks for one in the folder of Claude Code.
pub(crate) fn leave_out_empty(
    plan: &mut AgentResumePlan,
    home: &Path,
    has_message: impl FnOnce(&Path, &str) -> Option<bool>,
) -> bool {
    let [.., option, id] = plan.argv.as_slice() else {
        return false;
    };
    if plan.agent != "claude" || option != "--resume" || !is_id(id) {
        return false;
    }
    let moved = plan.argv[..2]
        .iter()
        .find_map(|word| word.strip_prefix("CLAUDE_CONFIG_DIR="));
    let folder = moved.map_or_else(|| home.join(".claude"), PathBuf::from);
    let empty = has_message(&folder, id) == Some(false);
    if empty {
        plan.argv.truncate(plan.argv.len() - 2);
    }
    empty
}

/// `None`: it can't be read.
pub(crate) fn has_message(folder: &Path, id: &str) -> Option<bool> {
    let mut found = false;
    for project in std::fs::read_dir(folder.join("projects")).ok()? {
        found |= file_has_message(&project.ok()?.path().join(format!("{id}.jsonl")))?;
    }
    Some(found)
}

fn file_has_message(path: &Path) -> Option<bool> {
    #[derive(serde::Deserialize)]
    struct Record {
        #[serde(rename = "type")]
        kind: String,
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // A pipe would never end.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) => {
            // A file beside the folders has none either.
            let absent = [
                std::io::ErrorKind::NotFound,
                std::io::ErrorKind::NotADirectory,
            ];
            return absent.contains(&error.kind()).then_some(false);
        }
    };
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    for line in std::io::BufReader::new(file).split(b'\n') {
        // The last line can be half written.
        if serde_json::from_slice::<Record>(&line.ok()?).is_ok_and(|record| record.kind == "user") {
            return Some(true);
        }
    }
    Some(false)
}

/// Conversation ids name files here: only real ones count.
fn is_id(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|group| group.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_resume::AgentSessionRef;

    const ID: &str = "98eb3f24-ff28-46d9-b8ef-923a94959ad1";

    fn words(line: &[&str]) -> Vec<String> {
        line.iter().map(|word| (*word).to_owned()).collect()
    }

    fn session(agent: &str) -> PersistedAgentSession {
        PersistedAgentSession {
            source: format!("apollo:{agent}"),
            agent: agent.into(),
            session_ref: AgentSessionRef::id(ID).unwrap(),
        }
    }

    /// What a command line comes back as.
    fn back(argv: &[&str]) -> Option<Vec<String>> {
        let agent = if argv.iter().any(|word| word.contains("codex")) {
            "codex"
        } else {
            "claude"
        };
        let start = start_again(agent, &words(argv), Some(""))?;
        plan(&session(agent), &start).map(|plan| plan.argv)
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
        let long = "x".repeat(MAX_RESUME_ARGV_BYTES);
        let folders = vec!["d"; MAX_RESUME_ARGS];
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
    fn a_moved_folder_comes_back_with_the_agent() {
        let argv = words(&["claude", "--ide"]);
        let again = start_again("claude", &argv, Some("/moved"));
        if cfg!(windows) {
            return assert_eq!(again, None);
        }
        let again = again.unwrap();
        assert_eq!(
            again,
            ["env", "CLAUDE_CONFIG_DIR=/moved", "claude", "--ide"]
        );
        let plan = plan(&session("claude"), &again).unwrap();
        assert_eq!(plan.argv[2..], ["claude", "--ide", "--resume", ID]);
        assert_eq!(start_again("claude", &argv, Some("relative")), None);
        assert_eq!(start_again("claude", &argv, None), Some(argv));
    }

    #[test]
    fn a_conversation_without_a_message_starts_anew() {
        let home = std::env::temp_dir().join(format!("apollo-options-{}", std::process::id()));
        let project = home.join(".claude/projects/-work");
        let argv = |home: &Path| {
            let mut plan = plan(&session("claude"), &words(&["claude", "--ide"])).unwrap();
            leave_out_empty(&mut plan, home, has_message);
            plan.argv
        };
        let opens = words(&["claude", "--ide", "--resume", ID]);
        assert_eq!(argv(&home), opens, "nothing is known");
        std::fs::create_dir_all(&project).unwrap();
        assert_eq!(argv(&home), ["claude", "--ide"]);
        let file = project.join(format!("{ID}.jsonl"));
        std::fs::write(&file, "{\"type\":\"summary\"}\n").unwrap();
        assert_eq!(argv(&home), ["claude", "--ide"]);
        std::fs::write(&file, "{\"type\":\"summary\"}\n{\"type\":\"user\"}\n{\"ty").unwrap();
        assert_eq!(argv(&home), opens);
        std::fs::remove_dir_all(&home).unwrap();
    }
}
