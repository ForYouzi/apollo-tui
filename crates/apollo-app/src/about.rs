//! The complete allowlist for About, including clipboard and JSON exports.
//! Never serialize a raw status, diagnostic, environment value or session snapshot.
use serde::Serialize;
use std::env;

#[derive(Default, Serialize)]
pub(crate) struct Runtime {
    server_version: Option<String>,
    version_mismatch: Option<bool>,
    pub protocol_compatible: Option<bool>,
    pub workspaces: Option<usize>,
    pub tabs: Option<usize>,
    pub panes: Option<usize>,
    pub active_agents: Option<usize>,
    pub background_agents: Option<usize>,
}

impl Runtime {
    pub fn connected(version: Option<&str>, compatible: Option<bool>) -> Self {
        // A remote peer controls its version string. Accept only release triplets.
        let version = version.filter(|v| {
            let mut parts = v.split('.');
            (0..3).all(|_| {
                parts.next().is_some_and(|s| {
                    !s.is_empty() && s.len() <= 5 && s.bytes().all(|b| b.is_ascii_digit())
                })
            }) && parts.next().is_none()
        });
        Self {
            server_version: version.map(str::to_owned),
            version_mismatch: version.map(|v| v != crate::brand::APOLLO_VERSION),
            protocol_compatible: compatible,
            ..Self::default()
        }
    }

    /// Core has versions of its own. It is another one than expected when the program on disk was
    /// `replaced` and the core that runs is still the old one.
    pub fn on_core(version: Option<&str>, compatible: bool, replaced: bool) -> Self {
        let mut runtime = Self::connected(version, Some(compatible));
        runtime.version_mismatch = Some(replaced);
        runtime
    }
}

#[derive(Serialize)]
pub(crate) struct Report {
    version: &'static str,
    build: Option<&'static str>,
    channel: &'static str,
    config: &'static str,
    os: &'static str,
    architecture: &'static str,
    shell: Option<&'static str>,
    terminal: Option<&'static str>,
    columns: Option<u16>,
    rows: Option<u16>,
    color_support: Option<&'static str>,
    connection: &'static str,
    #[serde(flatten)]
    runtime: Runtime,
}

fn shell(value: &str) -> Option<&'static str> {
    let name = value.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    [
        "sh",
        "bash",
        "zsh",
        "fish",
        "nu",
        "pwsh",
        "powershell",
        "cmd",
        "dash",
        "ksh",
    ]
    .into_iter()
    .find(|s| *s == name)
}

fn terminal(term: &str) -> Option<&'static str> {
    if env::var_os("TMUX").is_some() {
        return Some("tmux");
    }
    match env::var("TERM_PROGRAM")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "ghostty" => Some("Ghostty"),
        "iterm.app" | "iterm2" => Some("iTerm2"),
        "apple_terminal" => Some("Apple Terminal"),
        "wezterm" => Some("WezTerm"),
        "vscode" => Some("VS Code"),
        // Apollo's own panes say `kitty` too.
        "kitty" if env::var_os(crate::APOLLO_ENV_VAR).is_none() => Some("kitty"),
        "alacritty" => Some("Alacritty"),
        "tmux" => Some("tmux"),
        _ if env::var_os("WT_SESSION").is_some() => Some("Windows Terminal"),
        _ => match term {
            "xterm-kitty" => Some("kitty"),
            "xterm-ghostty" => Some("Ghostty"),
            "alacritty" => Some("Alacritty"),
            _ => None,
        },
    }
}

impl Report {
    pub fn new(
        channel: &'static str,
        warning: bool,
        size: Option<(u16, u16)>,
        connection: &'static str,
        runtime: Runtime,
    ) -> Self {
        let size = size.filter(|&(w, h)| w > 0 && h > 0);
        let term = env::var("TERM").unwrap_or_default();
        let build = env!("APOLLO_BUILD_COMMIT");
        Self {
            version: crate::brand::APOLLO_VERSION,
            build: ((7..=12).contains(&build.len())
                && build.bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some(build),
            channel,
            config: if warning { "Warning" } else { "Valid" },
            os: env::consts::OS,
            architecture: env::consts::ARCH,
            shell: env::var("SHELL")
                .or_else(|_| env::var("COMSPEC"))
                .ok()
                .as_deref()
                .and_then(shell),
            terminal: terminal(&term),
            columns: size.map(|s| s.0),
            rows: size.map(|s| s.1),
            color_support: match env::var("COLORTERM")
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "truecolor" | "24bit" => Some("Truecolor"),
                _ if term.ends_with("-256color") => Some("256 colors"),
                _ => None,
            },
            connection,
            runtime,
        }
    }

    pub fn lines(&self) -> Vec<String> {
        const UNKNOWN: &str = "Unavailable";
        let r = &self.runtime;
        let count = |v: Option<usize>| v.map_or_else(|| UNKNOWN.to_owned(), |n| n.to_string());
        let size = self
            .columns
            .zip(self.rows)
            .map(|(w, h)| format!("{w} x {h}"));
        let server = r.server_version.as_deref().unwrap_or(UNKNOWN);
        let mismatch = if r.version_mismatch == Some(true) {
            " (version mismatch)"
        } else {
            ""
        };
        let protocol = match r.protocol_compatible {
            Some(true) => "Compatible",
            Some(false) => "Incompatible",
            None => UNKNOWN,
        };
        vec![
            "About Apollo".into(),
            format!("Version         {}", self.version),
            format!("Build           {}", self.build.unwrap_or(UNKNOWN)),
            format!("Channel         {}", self.channel),
            format!("Server          {server}{mismatch}"),
            format!("Protocol        {protocol}"),
            format!("Config          {}", self.config),
            "System".into(),
            format!("OS              {}", self.os),
            format!("Architecture    {}", self.architecture),
            format!("Shell           {}", self.shell.unwrap_or(UNKNOWN)),
            format!("Terminal        {}", self.terminal.unwrap_or(UNKNOWN)),
            format!("Terminal size   {}", size.as_deref().unwrap_or(UNKNOWN)),
            format!("Color support   {}", self.color_support.unwrap_or(UNKNOWN)),
            "Runtime".into(),
            format!("Connection      {}", self.connection),
            format!("Workspaces      {}", count(r.workspaces)),
            format!("Tabs            {}", count(r.tabs)),
            format!("Panes           {}", count(r.panes)),
            format!("Active agents   {}", count(r.active_agents)),
            format!("Background      {}", count(r.background_agents)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_rejects_arbitrary_strings_and_separates_version_from_protocol() {
        assert_eq!(shell("/private/user/zsh"), Some("zsh"));
        assert_eq!(shell(r"C:\private\pwsh.exe"), Some("pwsh"));
        assert_eq!(shell("/private/user/custom"), None);
        for version in [
            "private-name",
            "0.2.5\n",
            "0.2.5 /path",
            "1.2.3.4",
            "1.2.3\x1b[31m",
        ] {
            let rejected = Runtime::connected(Some(version), Some(true));
            assert_eq!(rejected.server_version, None);
            assert_eq!(rejected.version_mismatch, None);
        }
        let mut r = Runtime::connected(Some("0.0.1"), Some(true));
        r.panes = Some(0);
        let report = Report::new("stable", false, None, "Local", r);
        let text = report.lines().join("\n");
        assert!(text.contains("0.0.1 (version mismatch)") && text.contains("Compatible"));
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(json["version_mismatch"], true);
        assert_eq!(json["protocol_compatible"], true);
        assert_eq!(json["panes"], 0);
        assert!(json["background_agents"].is_null());
        let r = Runtime::connected(Some(crate::brand::APOLLO_VERSION), Some(false));
        assert_eq!(r.version_mismatch, Some(false));
        assert_eq!(r.protocol_compatible, Some(false));
        let r = Runtime::on_core(Some("0.0.1"), true, false);
        assert_eq!(r.server_version.as_deref(), Some("0.0.1"));
        assert_eq!(r.version_mismatch, Some(false));
    }
}
