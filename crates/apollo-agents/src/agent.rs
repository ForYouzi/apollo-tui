use serde::{Deserialize, Serialize};

/// The system of the machine that an agent runs on, which can be another one than ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Macos,
    Linux,
    Windows,
}

impl Os {
    /// The system this program was built for.
    pub const HERE: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Macos
    } else {
        Self::Linux
    };

    /// `os` in the `facts` of core. Other Unix systems count as Linux.
    pub fn read(name: &str) -> Self {
        match name {
            "windows" => Self::Windows,
            "macos" => Self::Macos,
            _ => Self::Linux,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentState {
    /// It has finished and shows its prompt.
    Idle,
    Working,
    /// It waits for an answer of a person.
    Blocked,
    /// Nothing is known, or it is no agent.
    Unknown,
}

impl AgentState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Pi,
    Claude,
    Codex,
    Gemini,
    Cursor,
    Devin,
    Antigravity,
    Cline,
    Omp,
    Mastracode,
    OpenCode,
    GithubCopilot,
    Kimi,
    Kiro,
    Droid,
    Amp,
    Grok,
    Hermes,
    Kilo,
    Qodercli,
    Qwen,
    Letta,
    Maki,
    Muse,
}

struct About {
    label: &'static str,
    name: &'static str,
    icon: char,
    color: Option<u32>,
    /// Other names of its program, and other spellings.
    others: &'static [&'static str],
}

impl Agent {
    pub const ALL: [Self; 24] = [
        Self::Pi,
        Self::Claude,
        Self::Codex,
        Self::Gemini,
        Self::Cursor,
        Self::Devin,
        Self::Antigravity,
        Self::Cline,
        Self::Omp,
        Self::Mastracode,
        Self::OpenCode,
        Self::GithubCopilot,
        Self::Kimi,
        Self::Kiro,
        Self::Droid,
        Self::Amp,
        Self::Grok,
        Self::Hermes,
        Self::Kilo,
        Self::Qodercli,
        Self::Qwen,
        Self::Letta,
        Self::Maki,
        Self::Muse,
    ];

    fn about(self) -> About {
        let (label, name, icon, color, others): (_, _, _, _, &[&str]) = match self {
            Self::Pi => ("pi", "Pi", '\u{f03ff}', None, &[]),
            Self::Claude => (
                "claude",
                "Claude Code",
                '\u{ec82}',
                Some(0xd97757),
                &["claude-code"],
            ),
            Self::Codex => ("codex", "Codex", '\u{ec81}', Some(0x7a9dff), &[]),
            Self::Gemini => ("gemini", "Gemini", '\u{f0ae2}', Some(0x3186ff), &[]),
            Self::Cursor => ("cursor", "Cursor", '\u{ec5c}', None, &["cursor-agent"]),
            Self::Devin => (
                "devin",
                "Devin",
                '\u{ec20}',
                Some(0x3969ca),
                &["devin-cli", "devin cli"],
            ),
            Self::Antigravity => (
                "agy",
                "Antigravity",
                '\u{f0018}',
                Some(0x3186ff),
                &["antigravity", "antigravity-cli"],
            ),
            Self::Cline => ("cline", "Cline", '\u{f07b7}', None, &[".cline"]),
            Self::Omp => ("omp", "oh-my-pi", '\u{ebd2}', None, &[]),
            Self::Mastracode => (
                "mastracode",
                "Mastra Code",
                '\u{f0628}',
                None,
                &["mastra-code", "mastra code"],
            ),
            Self::OpenCode => (
                "opencode",
                "OpenCode",
                '\u{f1cb}',
                None,
                &["opencode2", "open-code"],
            ),
            Self::GithubCopilot => (
                "copilot",
                "Copilot",
                '\u{ec1e}',
                Some(0x8534f3),
                &["github-copilot", "ghcs"],
            ),
            Self::Kimi => (
                "kimi",
                "Kimi",
                '\u{f0b12}',
                Some(0x1783ff),
                &["kimi-code", "kimi code"],
            ),
            Self::Kiro => ("kiro", "Kiro", '\u{ebcf}', Some(0x9046ff), &["kiro-cli"]),
            Self::Droid => ("droid", "Droid", '\u{f0032}', None, &[]),
            Self::Amp => ("amp", "Amp", '\u{f0241}', Some(0xf34e3f), &["amp-local"]),
            Self::Grok => ("grok", "Grok", '\u{ea61}', None, &["grok-build"]),
            Self::Hermes => ("hermes", "Hermes", '\u{f06d3}', None, &["hermes-agent"]),
            Self::Kilo => (
                "kilo",
                "Kilo Code",
                '\u{f029a}',
                Some(0xf8f676),
                &["kilo-code", "kilo code"],
            ),
            Self::Qodercli => (
                "qodercli",
                "Qoder",
                '\u{f0432}',
                Some(0x2adb5c),
                &["qoderclicn", "qoder", "qodercn"],
            ),
            Self::Qwen => (
                "qwen",
                "Qwen Code",
                '\u{f1b3}',
                Some(0x082dff),
                &["qwen-code", "qwen code"],
            ),
            Self::Letta => (
                "letta",
                "Letta",
                '\u{f01a7}',
                None,
                &["letta-code", "letta code"],
            ),
            Self::Maki => ("maki", "Maki", '\u{ebd5}', None, &[]),
            Self::Muse => ("muse", "Muse", '\u{ec1b}', None, &["muse-code", "muse-cli"]),
        };
        About {
            label,
            name,
            icon,
            color,
            others,
        }
    }

    /// The word for it in labels, documents and commands.
    pub fn label(self) -> &'static str {
        self.about().label
    }

    /// Its name for people.
    pub fn name(self) -> &'static str {
        self.about().name
    }

    /// Its mark in a Nerd Font.
    pub fn icon(self) -> char {
        self.about().icon
    }

    /// The color of its mark, as `0xrrggbb`. `None`: the color of text, for marks in black or
    /// white and those without a known color.
    pub fn color(self) -> Option<u32> {
        self.about().color
    }

    /// The program that a person starts.
    pub fn command(self, os: Os) -> &'static str {
        match self {
            Self::Cursor if os == Os::Windows => "cursor-agent.cmd",
            Self::Cursor => "cursor-agent",
            Self::Kiro => "kiro-cli",
            _ => self.label(),
        }
    }

    /// The agent with exactly this label.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| agent.label() == label)
    }

    /// The agent that a label, a program or another spelling means, also with a folder before it.
    pub fn parse(name: &str) -> Option<Self> {
        let name = lookup_name(name);
        let name = basename(&name);
        Self::ALL
            .into_iter()
            .find(|agent| {
                let about = agent.about();
                about.label == name || about.others.contains(&name)
            })
            .or_else(|| is_muse_release(name).then_some(Self::Muse))
    }
}

/// The launcher of Muse starts `muse-bin-<version>`. Without a number behind it, that is another
/// program.
fn is_muse_release(name: &str) -> bool {
    name.strip_prefix("muse-bin-")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

pub(crate) fn lookup_name(name: &str) -> String {
    let mut name = name.trim().to_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".ps1", ".js"] {
        if name.ends_with(suffix) {
            name.truncate(name.len() - suffix.len());
            break;
        }
    }
    name
}

/// The last part of a path of any system.
pub(crate) fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|component| !component.is_empty())
        .unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identify_known_agents() {
        assert_eq!(Agent::parse("pi"), Some(Agent::Pi));
        assert_eq!(Agent::parse("claude"), Some(Agent::Claude));
        assert_eq!(Agent::parse("claude-code"), Some(Agent::Claude));
        assert_eq!(Agent::parse("codex"), Some(Agent::Codex));
        assert_eq!(Agent::parse("gemini"), Some(Agent::Gemini));
        assert_eq!(Agent::parse("cursor"), Some(Agent::Cursor));
        assert_eq!(Agent::parse("cursor-agent"), Some(Agent::Cursor));
        assert_eq!(Agent::parse("devin"), Some(Agent::Devin));
        assert_eq!(Agent::parse("devin-cli"), Some(Agent::Devin));
        assert_eq!(Agent::parse("agy"), Some(Agent::Antigravity));
        assert_eq!(Agent::parse("antigravity-cli"), Some(Agent::Antigravity));
        assert_eq!(Agent::parse("cline"), Some(Agent::Cline));
        assert_eq!(Agent::parse("omp"), Some(Agent::Omp));
        assert_eq!(Agent::parse("mastracode"), Some(Agent::Mastracode));
        assert_eq!(Agent::parse("mastra-code"), Some(Agent::Mastracode));
        assert_eq!(Agent::parse("opencode"), Some(Agent::OpenCode));
        assert_eq!(Agent::parse("opencode.exe"), Some(Agent::OpenCode));
        assert_eq!(Agent::parse("opencode2"), Some(Agent::OpenCode));
        assert_eq!(Agent::parse("opencode2.exe"), Some(Agent::OpenCode));
        assert_eq!(Agent::parse("kimi"), Some(Agent::Kimi));
        assert_eq!(Agent::parse("Kimi Code"), Some(Agent::Kimi));
        assert_eq!(Agent::parse("kiro"), Some(Agent::Kiro));
        assert_eq!(Agent::parse("kiro-cli"), Some(Agent::Kiro));
        assert_eq!(Agent::parse("copilot"), Some(Agent::GithubCopilot));
        assert_eq!(Agent::parse("ghcs"), Some(Agent::GithubCopilot));
        assert_eq!(Agent::parse("grok"), Some(Agent::Grok));
        assert_eq!(Agent::parse("grok-build"), Some(Agent::Grok));
        assert_eq!(Agent::parse("hermes"), Some(Agent::Hermes));
        assert_eq!(Agent::parse("hermes-agent"), Some(Agent::Hermes));
        assert_eq!(Agent::parse("kilo"), Some(Agent::Kilo));
        assert_eq!(Agent::parse("kilo-code"), Some(Agent::Kilo));
        assert_eq!(Agent::parse("qwen"), Some(Agent::Qwen));
        assert_eq!(Agent::parse("Qwen Code"), Some(Agent::Qwen));
        assert_eq!(Agent::parse("letta"), Some(Agent::Letta));
        assert_eq!(Agent::parse("Letta Code"), Some(Agent::Letta));
        assert_eq!(Agent::parse("maki"), Some(Agent::Maki));
        assert_eq!(Agent::parse("muse"), Some(Agent::Muse));
        assert_eq!(Agent::parse("muse-code"), Some(Agent::Muse));
        assert_eq!(Agent::parse("muse-cli"), Some(Agent::Muse));
        assert_eq!(Agent::parse("muse-bin-0.1.0-R708.1"), Some(Agent::Muse));
        assert_eq!(Agent::parse("muse-bin-1.2.3"), Some(Agent::Muse));
        assert_eq!(
            Agent::parse("/home/user/.local/bin/muse-bin-0.2.1-R1215.1"),
            Some(Agent::Muse)
        );
        assert_eq!(
            Agent::parse(r"C:\Users\user\muse-bin-0.2.1-R1215.1.exe"),
            Some(Agent::Muse)
        );
    }

    #[test]
    fn parse_known_agent_labels() {
        assert_eq!(Agent::parse("pi"), Some(Agent::Pi));
        assert_eq!(Agent::parse("claude"), Some(Agent::Claude));
        assert_eq!(Agent::parse("cursor-agent"), Some(Agent::Cursor));
        assert_eq!(Agent::parse("devin-cli"), Some(Agent::Devin));
        assert_eq!(Agent::parse("agy"), Some(Agent::Antigravity));
        assert_eq!(Agent::parse("antigravity"), Some(Agent::Antigravity));
        assert_eq!(Agent::parse("omp"), Some(Agent::Omp));
        assert_eq!(Agent::parse("mastracode"), Some(Agent::Mastracode));
        assert_eq!(Agent::parse("mastra code"), Some(Agent::Mastracode));
        assert_eq!(Agent::parse("opencode.exe"), Some(Agent::OpenCode));
        assert_eq!(Agent::parse("copilot"), Some(Agent::GithubCopilot));
        assert_eq!(Agent::parse("kimi-code"), Some(Agent::Kimi));
        assert_eq!(Agent::parse("github-copilot"), Some(Agent::GithubCopilot));
        assert_eq!(Agent::parse("amp-local"), Some(Agent::Amp));
        assert_eq!(Agent::parse("kiro-cli"), Some(Agent::Kiro));
        assert_eq!(Agent::parse("grok-build"), Some(Agent::Grok));
        assert_eq!(Agent::parse("hermes-agent"), Some(Agent::Hermes));
        assert_eq!(Agent::parse("qwen-code"), Some(Agent::Qwen));
        assert_eq!(Agent::parse("letta-code"), Some(Agent::Letta));
        assert_eq!(Agent::parse("maki"), Some(Agent::Maki));
        assert_eq!(Agent::parse("kilo-code"), Some(Agent::Kilo));
    }

    #[test]
    fn every_agent_label_round_trips_through_canonical_and_alias_parsers() {
        for agent in Agent::ALL {
            let label = agent.label();
            assert_eq!(Agent::from_label(label), Some(agent));
            assert_eq!(Agent::parse(label), Some(agent));
        }
    }

    #[test]
    fn every_agent_has_a_canonical_interactive_executable() {
        let expected = [
            (Agent::Pi, "pi"),
            (Agent::Claude, "claude"),
            (Agent::Codex, "codex"),
            (Agent::Gemini, "gemini"),
            (
                Agent::Cursor,
                if cfg!(windows) {
                    "cursor-agent.cmd"
                } else {
                    "cursor-agent"
                },
            ),
            (Agent::Devin, "devin"),
            (Agent::Antigravity, "agy"),
            (Agent::Cline, "cline"),
            (Agent::Omp, "omp"),
            (Agent::Mastracode, "mastracode"),
            (Agent::OpenCode, "opencode"),
            (Agent::GithubCopilot, "copilot"),
            (Agent::Kimi, "kimi"),
            (Agent::Kiro, "kiro-cli"),
            (Agent::Droid, "droid"),
            (Agent::Amp, "amp"),
            (Agent::Grok, "grok"),
            (Agent::Hermes, "hermes"),
            (Agent::Kilo, "kilo"),
            (Agent::Qodercli, "qodercli"),
            (Agent::Qwen, "qwen"),
            (Agent::Letta, "letta"),
            (Agent::Maki, "maki"),
            (Agent::Muse, "muse"),
        ];
        assert_eq!(expected.len(), Agent::ALL.len());
        for (agent, executable) in expected {
            assert_eq!(agent.command(Os::HERE), executable);
        }
    }

    #[test]
    fn canonical_agent_labels_are_strict() {
        assert_eq!(Agent::from_label("claude-code"), None);
        assert_eq!(Agent::from_label("Pi"), None);
        assert_eq!(Agent::from_label(" pi "), None);
        assert_eq!(Agent::from_label("opencode.exe"), None);
    }

    #[test]
    fn identify_unknown_processes() {
        assert_eq!(Agent::parse("bash"), None);
        assert_eq!(Agent::parse("zsh"), None);
        assert_eq!(Agent::parse("vim"), None);
        assert_eq!(Agent::parse("node"), None);
        assert_eq!(Agent::parse("museum"), None);
        assert_eq!(Agent::parse("muse-helper"), None);
        assert_eq!(Agent::parse("muser"), None);
        assert_eq!(Agent::parse("musescore"), None);
        assert_eq!(Agent::parse("muse-bin"), None);
        assert_eq!(Agent::parse("muse-bin-"), None);
        assert_eq!(Agent::parse("muse-binary"), None);
    }

    #[test]
    fn identify_case_insensitive() {
        assert_eq!(Agent::parse("Pi"), Some(Agent::Pi));
        assert_eq!(Agent::parse("CLAUDE"), Some(Agent::Claude));
        assert_eq!(Agent::parse("Codex"), Some(Agent::Codex));
        assert_eq!(Agent::parse("Devin"), Some(Agent::Devin));
    }
}
