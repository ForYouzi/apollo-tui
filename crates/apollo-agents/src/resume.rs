//! The conversation that an agent has open, and how it comes back to it.
//!
//! An agent comes back with the options that it was started with, above all those about its
//! permissions, and without its first message. With an option that is not known here, what it
//! allows or takes away can't be promised: then the terminal gets a shell.
//!
//! These rules are only here. A client writes what comes out on the terminal as [`RESUME_LABEL`],
//! and the hook of the agent only puts its conversation there.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::agent::{Agent, Os, basename, lookup_name};
use crate::processes::{Owner, Processes};

/// `<agent>/<id>`, from the hook.
pub const CONVERSATION_LABEL: &str = "apollo.conversation";
/// The process that has it open. For another one the label says nothing.
pub const PID_LABEL: &str = "apollo.conversation-pid";
/// What the variable of [`folder_variable`] says for this process. Core drops a label that is empty,
/// so read it with [`told_folder`].
pub const FOLDER_LABEL: &str = "apollo.conversation-folder";
/// How this process starts again, from the first client that sees it: see [`resume_label`].
pub const RESUME_LABEL: &str = "apollo.resume";

/// Where the conversation goes. `{}` would not do: it is a real value of `--settings`.
const PLACE: &str = "{conversation}";

/// What core keeps of a command.
const MOST_ARGS: usize = 64;
const MOST_BYTES: usize = 8192;

/// A conversation of an agent. Pi and oh-my-pi name theirs with the path of a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Conversation {
    agent: &'static str,
    id: String,
}

impl Conversation {
    /// `None`: that is no id. It goes into commands, so it can't look like an option.
    pub fn new(agent: Agent, id: &str) -> Option<Self> {
        let is_id = id.len() <= 200
            && !id.is_empty()
            && !id.starts_with('-')
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte));
        let is_path = matches!(agent, Agent::Pi | Agent::Omp)
            && id.len() <= 4096
            && !id.chars().any(char::is_control)
            && is_absolute(id);
        (is_id || is_path).then(|| Self {
            agent: agent.label(),
            id: id.to_owned(),
        })
    }

    /// The label and the key: `claude/<id>`.
    pub fn parse(text: &str) -> Option<Self> {
        let (agent, id) = text.split_once('/')?;
        Self::new(Agent::parse(agent)?, id)
    }

    /// The one that the hook wrote on a terminal, as long as its process is there and is that agent.
    pub fn of_terminal(labels: &BTreeMap<String, String>, processes: &Processes) -> Option<Self> {
        let pid = labels.get(PID_LABEL)?.parse().ok()?;
        processes
            .lives(pid)
            .then(|| Self::parse(labels.get(CONVERSATION_LABEL)?))?
    }

    pub fn agent(&self) -> Agent {
        Agent::from_label(self.agent).unwrap_or(Agent::Claude)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// For `terminal.resume`: core keeps one command with it, so a conversation comes back once. It
    /// takes 256 bytes, and the end of a path tells it from others.
    pub fn key(&self) -> String {
        let most = 256 - self.agent.len() - 1;
        let mut start = self.id.len().saturating_sub(most);
        while !self.id.is_char_boundary(start) {
            start += 1;
        }
        format!("{}/{}", self.agent, &self.id[start..])
    }
}

impl fmt::Display for Conversation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.agent, self.id)
    }
}

/// On any system: the agent can run on another one than this program.
fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with(r"\\")
        || matches!(bytes, [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

/// The options that an agent can come back with, by how they take values, and those that only
/// picked a conversation or started it (`gone`), which must not be used twice.
#[derive(Default)]
struct Options {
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

/// The options known of an agent, and the words that open a conversation.
fn known(agent: Agent) -> Option<(Options, &'static [&'static str])> {
    let only = |gone_maybe| Options {
        gone_maybe,
        ..Options::default()
    };
    Some(match agent {
        Agent::Claude => (CLAUDE, &["--resume", PLACE]),
        Agent::Codex => (CODEX, &["resume", PLACE]),
        Agent::GithubCopilot => (
            Options {
                gone_alone: &["--continue"],
                ..only(&["--resume"])
            },
            &["--resume={conversation}"],
        ),
        Agent::Devin
        | Agent::Droid
        | Agent::Hermes
        | Agent::Qodercli
        | Agent::Qwen
        | Agent::Cursor
        | Agent::Grok => (only(&["--resume"]), &["--resume", PLACE]),
        Agent::Kimi | Agent::Pi | Agent::OpenCode | Agent::Kilo => {
            (only(&["--session"]), &["--session", PLACE])
        }
        // It has no `--session`. A path or the first part of an id goes with `--resume=`.
        Agent::Omp => (only(&["--resume"]), &["--resume={conversation}"]),
        Agent::Mastracode => (only(&["--thread"]), &["--thread", PLACE]),
        Agent::Antigravity | Agent::Letta => {
            (only(&["--conversation"]), &["--conversation", PLACE])
        }
        Agent::Gemini | Agent::Cline | Agent::Kiro | Agent::Amp | Agent::Maki | Agent::Muse => {
            return None;
        }
    })
}

/// The variable that moves the folder of an agent, where its conversations are: it has to come back
/// with it.
pub fn folder_variable(agent: Agent) -> Option<&'static str> {
    match agent {
        Agent::Claude => Some("CLAUDE_CONFIG_DIR"),
        Agent::Codex => Some("CODEX_HOME"),
        _ => None,
    }
}

/// What the hook said that [`folder_variable`] is for this process: empty for the default folder.
/// `None`: nobody said it yet. Then only the environment of the process can tell, and a client that
/// can't read that must not write [`RESUME_LABEL`].
pub fn told_folder(labels: &BTreeMap<String, String>, pid: u32) -> Option<&str> {
    (labels.get(PID_LABEL)?.parse() == Ok(pid))
        .then(|| labels.get(FOLDER_LABEL).map_or("", String::as_str))
}

/// Where the arguments of this agent begin in `argv`, if that is what it runs. Installs of npm run as
/// `node <script>`, and those of Python as `python3 <script>`.
fn arguments_of(agent: Agent, argv: &[String]) -> Option<usize> {
    let is_agent = |path: &str| {
        let path = path.replace('\\', "/");
        Agent::parse(&path) == Some(agent)
            || match agent {
                Agent::Claude => path.ends_with("/@anthropic-ai/claude-code/cli.js"),
                _ => false,
            }
    };
    let mut at = 0;
    let runtime = lookup_name(basename(argv.first()?));
    if matches!(runtime.as_str(), "node" | "bun") || runtime.starts_with("python") {
        at = argv.iter().skip(1).position(|arg| !arg.starts_with('-'))? + 1;
        // The installer of Hermes starts it with a text of Python.
        if agent == Agent::Hermes && argv[at - 1] == "-c" && argv[at].contains("hermes_cli") {
            return Some(at + 1);
        }
    }
    is_agent(&argv[at]).then_some(at + 1)
}

/// Whether `argv` starts this agent.
pub fn runs(agent: Agent, argv: &[String]) -> bool {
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
/// variable says. `None`: it can't come back as it was.
pub fn start_again(agent: Agent, os: Os, argv: &[String], folder: &str) -> Option<Vec<String>> {
    let (options, _) = known(agent)?;
    let mut again = Vec::new();
    if let Some(variable) = folder_variable(agent).filter(|_| !folder.is_empty()) {
        // `env` gives it the folder that a variable for one command gave it. Windows has none, and
        // a relative one depends on where it was set.
        if os == Os::Windows || !folder.starts_with('/') {
            return None;
        }
        again.extend(["env".to_owned(), format!("{variable}={folder}")]);
    }
    again.push(agent.command(os).to_owned());
    again.extend(kept(&options, &argv[arguments_of(agent, argv)?..])?);
    Some(again)
}

/// The words that open a conversation, put into the command of [`start_again`].
fn with_words(agent: Agent, start: &[String], words: &[String]) -> Option<Vec<String>> {
    let program = start
        .iter()
        .position(|word| Agent::parse(word) == Some(agent))?;
    let (before, options) = start.split_at(program + 1);
    // Codex takes the same options before and after `resume`.
    let argv = match agent {
        Agent::Codex => [before, words, options].concat(),
        _ => [before, options, words].concat(),
    };
    let fits = argv.len() <= MOST_ARGS
        && argv.iter().map(String::len).sum::<usize>() <= MOST_BYTES
        && !argv.iter().any(|arg| arg.chars().any(char::is_control));
    fits.then_some(argv)
}

/// Puts a conversation into the place in the command.
fn filled(argv: &[String], conversation: &Conversation) -> Vec<String> {
    let mut words = Vec::new();
    for word in argv {
        match conversation.id.strip_prefix("default:") {
            // Letta has one conversation without an id for each of its agents.
            Some(owner) if conversation.agent() == Agent::Letta && word == PLACE => {
                words.extend(["default", "--agent", owner].map(str::to_owned));
            }
            _ => words.push(word.replacen(PLACE, &conversation.id, 1)),
        }
    }
    words
}

/// How an agent goes on with its conversation, started as [`start_again`] says. `None`: core
/// can't keep the command.
///
/// Claude Code can't open a conversation without a message of the person. Then `start` is right as
/// it is.
pub fn resume(conversation: &Conversation, start: &[String]) -> Option<Vec<String>> {
    let agent = conversation.agent();
    let (_, words) = known(agent)?;
    let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    with_words(agent, start, &filled(&words, conversation))
}

#[derive(Serialize, Deserialize)]
struct Label {
    agent: String,
    pid: u32,
    started_ms: u64,
    argv: Vec<String>,
}

/// The text of [`RESUME_LABEL`] for this process: its command with a place for the conversation.
/// `start` is what [`start_again`] said. The hooks know the order of its fields.
///
/// An agent that can't come back as it was gets one without a command, and the reason for the log.
pub fn resume_label(
    agent: Agent,
    owner: &Owner,
    start: Option<&[String]>,
) -> (String, Option<&'static str>) {
    let (argv, why) = match (start, known(agent)) {
        (Some(start), Some((_, words))) => {
            let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            if start.iter().any(|word| word.contains(PLACE)) {
                (Vec::new(), Some("one of its own arguments has the place"))
            } else {
                match with_words(agent, start, &words) {
                    Some(argv) => (argv, None),
                    None => (Vec::new(), Some("its command is too long for core")),
                }
            }
        }
        _ => (
            Vec::new(),
            Some("an option or the place of its folder is not known"),
        ),
    };
    let label = Label {
        agent: agent.label().to_owned(),
        pid: owner.pid,
        started_ms: owner.started_ms,
        argv,
    };
    (serde_json::to_string(&label).unwrap_or_default(), why)
}

/// The command for `terminal.resume` from a label, as the hooks make it too. `None`: a shell, or the
/// label is about another process or agent.
pub fn from_label(label: &str, owner: &Owner, conversation: &Conversation) -> Option<Vec<String>> {
    let label: Label = serde_json::from_str(label).ok()?;
    let same = label.agent == conversation.agent
        && (label.pid, label.started_ms) == (owner.pid, owner.started_ms);
    (same && !label.argv.is_empty()).then(|| filled(&label.argv, conversation))
}

/// Of the terminals that have one conversation, the newest keeps it: each with the time since when.
pub fn who_keeps<'a>(held: impl IntoIterator<Item = (&'a str, u64)>) -> Option<&'a str> {
    held.into_iter()
        .max_by_key(|(_, since_ms)| *since_ms)
        .map(|(terminal, _)| terminal)
}

#[cfg(test)]
mod tests;
