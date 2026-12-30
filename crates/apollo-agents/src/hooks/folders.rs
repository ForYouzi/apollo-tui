use super::Machine;
use crate::agent::{Agent, Os};

/// The variables that move the folder of an agent.
pub const VARIABLES: &[&str] = &[
    "PI_CODING_AGENT_DIR",
    "PI_CONFIG_DIR",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "KIMI_CODE_HOME",
    "COPILOT_HOME",
    "QODER_CONFIG_DIR",
    "QWEN_HOME",
    "CURSOR_CONFIG_DIR",
    "ANTIGRAVITY_CLI_CONFIG_DIR",
    "GROK_CONFIG_DIR",
    "GROK_HOME",
    "HERMES_HOME",
    "OPENCODE_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "APPDATA",
    "LOCALAPPDATA",
    "HOME",
    "USERPROFILE",
];

impl Machine {
    fn variable(&self, name: &str) -> Option<&str> {
        let value = self.env.get(name)?;
        (!value.is_empty()).then_some(value)
    }

    fn below_home(&self, rest: &str) -> String {
        self.join(&self.home, rest)
    }

    /// The folder that a variable names, where `~` is home.
    fn moved(&self, variable: &str) -> Option<String> {
        let value = self.variable(variable)?;
        Some(match value.strip_prefix('~') {
            Some("") => self.home.clone(),
            Some(rest) => self.below_home(rest.trim_start_matches(['/', '\\'])),
            None => value.to_owned(),
        })
    }

    fn config_folder(&self) -> String {
        self.variable("XDG_CONFIG_HOME")
            .map_or_else(|| self.below_home(".config"), str::to_owned)
    }

    pub(super) fn opencode_state(&self) -> String {
        let folder = self
            .moved("XDG_STATE_HOME")
            .unwrap_or_else(|| self.below_home(".local/state"));
        self.join(&folder, "opencode")
    }

    fn hermes_folder(&self) -> String {
        if let Some(folder) = self.moved("HERMES_HOME") {
            return folder;
        }
        if self.os == Os::Windows {
            let profile = self.variable("USERPROFILE");
            if let Some(home) = self.variable("HOME").filter(|home| profile != Some(home)) {
                return self.join(home, ".hermes");
            }
            if let Some(folder) = self.variable("LOCALAPPDATA") {
                return self.join(folder, "hermes");
            }
        }
        self.below_home(".hermes")
    }

    /// The folder with the settings of an agent.
    pub(super) fn folder(&self, agent: Agent) -> String {
        let or_home = |variables: &[&str], rest: &str| {
            let moved = variables.iter().find_map(|variable| self.moved(variable));
            moved.unwrap_or_else(|| self.below_home(rest))
        };
        match agent {
            Agent::Pi => self.join(
                &or_home(&["PI_CODING_AGENT_DIR"], ".pi/agent"),
                "extensions",
            ),
            Agent::Omp => {
                let folder = self.moved("PI_CODING_AGENT_DIR").unwrap_or_else(|| {
                    let name = self.variable("PI_CONFIG_DIR").unwrap_or(".omp");
                    let absolute = name.starts_with(['/', '\\']) || name.get(1..2) == Some(":");
                    let folder = if absolute {
                        name.to_owned()
                    } else {
                        self.below_home(name)
                    };
                    self.join(&folder, "agent")
                });
                self.join(&folder, "extensions")
            }
            Agent::Claude => or_home(&["CLAUDE_CONFIG_DIR"], ".claude"),
            Agent::Codex => or_home(&["CODEX_HOME"], ".codex"),
            Agent::Kimi => or_home(&["KIMI_CODE_HOME"], ".kimi-code"),
            Agent::GithubCopilot => or_home(&["COPILOT_HOME"], ".copilot"),
            Agent::Devin => {
                let folder = self.moved("XDG_CONFIG_HOME").or_else(|| {
                    let folder = self.variable("APPDATA")?;
                    (self.os == Os::Windows).then(|| folder.to_owned())
                });
                self.join(
                    &folder.unwrap_or_else(|| self.below_home(".config")),
                    "devin",
                )
            }
            Agent::Droid => self.below_home(".factory"),
            Agent::OpenCode => self
                .variable("OPENCODE_CONFIG_DIR")
                .map(str::to_owned)
                .unwrap_or_else(|| self.join(&self.config_folder(), "opencode")),
            Agent::Kilo => self.join(&self.config_folder(), "kilo"),
            Agent::Hermes => self.hermes_folder(),
            Agent::Qodercli => or_home(&["QODER_CONFIG_DIR"], ".qoder"),
            Agent::Qwen => or_home(&["QWEN_HOME"], ".qwen"),
            Agent::Letta => self.below_home(".letta"),
            Agent::Cursor => or_home(&["CURSOR_CONFIG_DIR"], ".cursor"),
            Agent::Mastracode => self.below_home(".mastracode"),
            // Antigravity reads hooks from here. `~/.gemini/antigravity-cli` has only its own data.
            Agent::Antigravity => or_home(&["ANTIGRAVITY_CLI_CONFIG_DIR"], ".gemini/config"),
            // Only we know GROK_CONFIG_DIR, so it comes first.
            Agent::Grok => or_home(&["GROK_CONFIG_DIR", "GROK_HOME"], ".grok"),
            Agent::Gemini | Agent::Cline | Agent::Kiro | Agent::Amp | Agent::Maki | Agent::Muse => {
                self.home.clone()
            }
        }
    }
}
