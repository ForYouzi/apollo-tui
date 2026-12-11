use serde::Deserialize;
use tracing::warn;

pub const THEME_NAMES: &[&str] = &[
    "catppuccin",
    "catppuccin-latte",
    "terminal",
    "tokyo-night",
    "tokyo-night-day",
    "dracula",
    "nord",
    "gruvbox",
    "gruvbox-light",
    "one-dark",
    "one-light",
    "solarized",
    "solarized-light",
    "kanagawa",
    "kanagawa-lotus",
    "rose-pine",
    "rose-pine-dawn",
    "vesper",
];

pub(crate) fn canonical_theme_name(name: &str) -> Option<&'static str> {
    match name.to_lowercase().replace([' ', '_'], "-").as_str() {
        "catppuccin" | "catppuccin-mocha" => Some("catppuccin"),
        "catppuccin-latte" | "latte" | "light" => Some("catppuccin-latte"),
        "terminal" => Some("terminal"),
        "tokyo-night" | "tokyonight" => Some("tokyo-night"),
        "tokyo-night-day" | "tokyo-day" | "tokyonight-day" => Some("tokyo-night-day"),
        "dracula" => Some("dracula"),
        "nord" => Some("nord"),
        "gruvbox" | "gruvbox-dark" => Some("gruvbox"),
        "gruvbox-light" => Some("gruvbox-light"),
        "one-dark" | "onedark" => Some("one-dark"),
        "one-light" | "onelight" => Some("one-light"),
        "solarized" | "solarized-dark" => Some("solarized"),
        "solarized-light" => Some("solarized-light"),
        "kanagawa" => Some("kanagawa"),
        "kanagawa-lotus" | "lotus" => Some("kanagawa-lotus"),
        "rose-pine" | "rosepine" => Some("rose-pine"),
        "rose-pine-dawn" | "rosepine-dawn" | "dawn" => Some("rose-pine-dawn"),
        "vesper" => Some("vesper"),
        _ => None,
    }
}

/// Theme configuration: pick a built-in or override individual tokens.
///
/// ```toml
/// [theme]
/// name = "tokyo-night"  # built-in: catppuccin, terminal, dracula, nord, etc.
///
/// [theme.custom]        # override individual tokens on top of the base
/// accent = "#f5c2e7"
/// red = "#ff6188"
/// ```
#[derive(Debug, Clone)]
pub struct ThemeConfig {
    /// Built-in theme name. Default: "gruvbox".
    pub name: Option<String>,
    /// Follow host terminal light/dark appearance and switch between theme names.
    pub auto_switch: bool,
    /// Theme name used when `auto_switch` selects a dark appearance.
    pub dark_name: Option<String>,
    /// Theme name used when `auto_switch` selects a light appearance.
    pub light_name: Option<String>,
    /// Custom overrides — applied on top of the selected base theme.
    pub custom: Option<CustomThemeColors>,
}

impl<'de> Deserialize<'de> for ThemeConfig {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct ThemeOverrides {
            name: Option<String>,
            auto_switch: bool,
            dark_name: Option<String>,
            light_name: Option<String>,
            custom: Option<CustomThemeColors>,
        }

        let overrides = ThemeOverrides::deserialize(deserializer)?;
        let defaults = Self::default();
        // Explicit themes and automatic light/dark switching use their built-in
        // colors. Otherwise partial custom colors overlay the shipped palette.
        let custom = if overrides.name.is_some() || overrides.auto_switch {
            overrides.custom
        } else {
            match (overrides.custom, defaults.custom) {
                (Some(custom), Some(defaults)) => Some(custom.with_defaults(defaults)),
                (custom, defaults) => custom.or(defaults),
            }
        };
        Ok(Self {
            name: overrides.name.or(defaults.name),
            auto_switch: overrides.auto_switch,
            dark_name: overrides.dark_name,
            light_name: overrides.light_name,
            custom,
        })
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            name: Some("gruvbox".into()),
            auto_switch: false,
            dark_name: None,
            light_name: None,
            custom: Some(CustomThemeColors {
                accent: Some("#fabd2f".into()),
                panel_bg: Some("#141617".into()),
                sidebar_bg: Some("#141617".into()),
                active_row_bg: Some("#1d2021".into()),
                selection_bg: Some("#3c3836".into()),
                surface0: Some("#3c3836".into()),
                surface1: Some("#32302f".into()),
                surface_dim: Some("#1d2021".into()),
                overlay0: Some("#928374".into()),
                overlay1: Some("#d5c4a1".into()),
                text: Some("#cfbc97".into()),
                subtext0: Some("#d5c4a1".into()),
                mauve: Some("#d3869b".into()),
                green: Some("#b8bb26".into()),
                yellow: Some("#fabd2f".into()),
                peach: Some("#fabd2f".into()),
                red: Some("#fb4934".into()),
                blue: Some("#83a598".into()),
                teal: Some("#8ec07c".into()),
                ..CustomThemeColors::default()
            }),
        }
    }
}

impl ThemeConfig {
    pub(crate) fn diagnostics(&self) -> Vec<String> {
        let valid = THEME_NAMES.join(", ");
        [
            ("theme.name", self.name.as_deref(), "catppuccin"),
            ("theme.dark_name", self.dark_name.as_deref(), "catppuccin"),
            (
                "theme.light_name",
                self.light_name.as_deref(),
                "catppuccin-latte",
            ),
        ]
        .into_iter()
        .filter_map(|(field, value, fallback)| {
            let value = value?;
            canonical_theme_name(value).is_none().then(|| {
                format!(
                    "unknown theme name {field} = {value:?}; using {fallback:?}; valid themes: {valid}"
                )
            })
        })
        .collect()
    }
}

/// Per-token color overrides. All fields optional — only set what you want to change.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CustomThemeColors {
    pub accent: Option<String>,
    pub panel_bg: Option<String>,
    pub sidebar_bg: Option<String>,
    pub active_row_bg: Option<String>,
    pub selection_bg: Option<String>,
    pub surface0: Option<String>,
    pub surface1: Option<String>,
    pub surface_dim: Option<String>,
    pub overlay0: Option<String>,
    pub overlay1: Option<String>,
    pub text: Option<String>,
    pub subtext0: Option<String>,
    pub mauve: Option<String>,
    pub green: Option<String>,
    pub yellow: Option<String>,
    pub red: Option<String>,
    pub blue: Option<String>,
    pub teal: Option<String>,
    pub peach: Option<String>,
    /// Overrides applied when `auto_switch` selects a light appearance.
    pub light: Option<ModeThemeColors>,
    /// Overrides applied when `auto_switch` selects a dark appearance.
    pub dark: Option<ModeThemeColors>,
}

impl CustomThemeColors {
    fn with_defaults(self, defaults: Self) -> Self {
        Self {
            accent: self.accent.or(defaults.accent),
            panel_bg: self.panel_bg.or(defaults.panel_bg),
            sidebar_bg: self.sidebar_bg.or(defaults.sidebar_bg),
            active_row_bg: self.active_row_bg.or(defaults.active_row_bg),
            selection_bg: self.selection_bg.or(defaults.selection_bg),
            surface0: self.surface0.or(defaults.surface0),
            surface1: self.surface1.or(defaults.surface1),
            surface_dim: self.surface_dim.or(defaults.surface_dim),
            overlay0: self.overlay0.or(defaults.overlay0),
            overlay1: self.overlay1.or(defaults.overlay1),
            text: self.text.or(defaults.text),
            subtext0: self.subtext0.or(defaults.subtext0),
            mauve: self.mauve.or(defaults.mauve),
            green: self.green.or(defaults.green),
            yellow: self.yellow.or(defaults.yellow),
            red: self.red.or(defaults.red),
            blue: self.blue.or(defaults.blue),
            teal: self.teal.or(defaults.teal),
            peach: self.peach.or(defaults.peach),
            light: self.light.or(defaults.light),
            dark: self.dark.or(defaults.dark),
        }
    }
}

/// Per-token color overrides for one auto-switch appearance.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ModeThemeColors {
    pub accent: Option<String>,
    pub panel_bg: Option<String>,
    pub sidebar_bg: Option<String>,
    pub active_row_bg: Option<String>,
    pub selection_bg: Option<String>,
    pub surface0: Option<String>,
    pub surface1: Option<String>,
    pub surface_dim: Option<String>,
    pub overlay0: Option<String>,
    pub overlay1: Option<String>,
    pub text: Option<String>,
    pub subtext0: Option<String>,
    pub mauve: Option<String>,
    pub green: Option<String>,
    pub yellow: Option<String>,
    pub red: Option<String>,
    pub blue: Option<String>,
    pub teal: Option<String>,
    pub peach: Option<String>,
}

/// Parse a color string into a ratatui Color.
/// Supports: hex (#rrggbb, #rgb), named colors, rgb(r,g,b), and reset aliases.
pub fn parse_color(s: &str) -> ratatui::style::Color {
    try_parse_color(s).unwrap_or_else(|| {
        warn!(
            color = s.trim().to_lowercase(),
            "unknown color, defaulting to cyan"
        );
        ratatui::style::Color::Cyan
    })
}

/// True when [`parse_color`] understands `s` instead of falling back to cyan.
/// apollo is stricter than stock here: every documented colour form is ASCII,
/// so a look-alike (Kelvin sign `K`, NBSP inside `rgb(...)`) is a warning
/// even where stock's lowercase/trim would accept it.
pub fn is_valid_color(s: &str) -> bool {
    s.is_ascii() && try_parse_color(s).is_some()
}

fn try_parse_color(s: &str) -> Option<ratatui::style::Color> {
    use ratatui::style::Color;
    let s = s.trim().to_lowercase();

    match s.as_str() {
        "reset" | "default" | "none" | "transparent" => return Some(Color::Reset),
        _ => {}
    }

    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 {
            // `get` keeps a multi-byte char (`"#一二"` is six bytes) from
            // panicking the slice; such input is simply not a hex colour.
            let channel = |range: std::ops::Range<usize>| {
                hex.get(range).map(|digits| u8::from_str_radix(digits, 16))
            };
            if let (Some(Ok(r)), Some(Ok(g)), Some(Ok(b))) =
                (channel(0..2), channel(2..4), channel(4..6))
            {
                return Some(Color::Rgb(r, g, b));
            }
        } else if hex.len() == 3 {
            let chars: Vec<u8> = hex
                .chars()
                .filter_map(|c| u8::from_str_radix(&c.to_string(), 16).ok())
                .collect();
            if chars.len() == 3 {
                return Some(Color::Rgb(chars[0] * 17, chars[1] * 17, chars[2] * 17));
            }
        }
    }

    if let Some(inner) = s.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() == 3 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                parts[0].trim().parse::<u8>(),
                parts[1].trim().parse::<u8>(),
                parts[2].trim().parse::<u8>(),
            ) {
                return Some(Color::Rgb(r, g, b));
            }
        }
    }

    Some(match s.as_str() {
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" | "purple" => Color::Magenta,
        "cyan" => Color::Cyan,
        "white" => Color::White,
        "gray" | "grey" => Color::Gray,
        "darkgray" | "darkgrey" => Color::DarkGray,
        "lightred" => Color::LightRed,
        "lightgreen" => Color::LightGreen,
        "lightyellow" => Color::LightYellow,
        "lightblue" => Color::LightBlue,
        "lightmagenta" => Color::LightMagenta,
        "lightcyan" => Color::LightCyan,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn theme_name_parses() {
        let toml = r#"
[theme]
name = "dracula"
"#;
        let config: Config = toml::from_str(toml).unwrap();
        assert_eq!(config.theme.name.as_deref(), Some("dracula"));
    }

    #[test]
    fn unknown_theme_names_are_diagnosed() {
        let config: Config = toml::from_str(
            r#"
[theme]
name = "catppucin"
dark_name = "tokio-night"
light_name = "lattee"
"#,
        )
        .unwrap();

        let diagnostics = config.theme.diagnostics();
        assert_eq!(diagnostics.len(), 3);
        assert!(diagnostics[0].contains("theme.name = \"catppucin\""));
        assert!(diagnostics[0].contains("using \"catppuccin\""));
        assert!(diagnostics[1].contains("theme.dark_name = \"tokio-night\""));
        assert!(diagnostics[2].contains("theme.light_name = \"lattee\""));
        assert!(diagnostics[2].contains("using \"catppuccin-latte\""));
    }

    #[test]
    fn theme_name_aliases_are_valid() {
        for name in ["catppuccin-mocha", "tokyonight", "gruvbox-dark", "dawn"] {
            assert!(canonical_theme_name(name).is_some(), "alias: {name}");
        }
    }

    #[test]
    fn parse_color_accepts_reset_aliases() {
        use ratatui::style::Color;

        for value in ["reset", "default", "none", "transparent"] {
            assert_eq!(parse_color(value), Color::Reset, "value: {value}");
        }
    }

    #[test]
    fn is_valid_color_accepts_what_parse_color_understands() {
        for value in [
            "#141617",
            "#fff",
            "rgb(1, 2, 3)",
            "Cyan",
            "lightred",
            "reset",
        ] {
            assert!(is_valid_color(value), "value: {value}");
        }
        for value in ["nope", "#12345", "#ggg", "rgb(1,2)", "rgb(256,0,0)", ""] {
            assert!(!is_valid_color(value), "value: {value}");
        }
    }

    #[test]
    fn colours_with_non_ascii_bytes_are_invalid_and_do_not_panic() {
        use ratatui::style::Color;

        // Six or three bytes, so the hex branches see a plausible length.
        for value in ["#一二", "#ab一c", "#一"] {
            assert!(!is_valid_color(value), "value: {value}");
            assert_eq!(parse_color(value), Color::Cyan, "value: {value}");
        }
    }

    /// `parse_color` from upstream e8d7d970, verbatim, to pin the shared
    /// parser to stock behaviour. It panics on some non-ASCII hex input
    /// (`"#一二"`), so callers keep to inputs it survives.
    fn upstream_parse_color(s: &str) -> ratatui::style::Color {
        use ratatui::style::Color;
        let s = s.trim().to_lowercase();

        match s.as_str() {
            "reset" | "default" | "none" | "transparent" => return Color::Reset,
            _ => {}
        }

        if let Some(hex) = s.strip_prefix('#') {
            if hex.len() == 6 {
                if let (Ok(r), Ok(g), Ok(b)) = (
                    u8::from_str_radix(&hex[0..2], 16),
                    u8::from_str_radix(&hex[2..4], 16),
                    u8::from_str_radix(&hex[4..6], 16),
                ) {
                    return Color::Rgb(r, g, b);
                }
            } else if hex.len() == 3 {
                let chars: Vec<u8> = hex
                    .chars()
                    .filter_map(|c| u8::from_str_radix(&c.to_string(), 16).ok())
                    .collect();
                if chars.len() == 3 {
                    return Color::Rgb(chars[0] * 17, chars[1] * 17, chars[2] * 17);
                }
            }
        }

        if let Some(inner) = s.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
            let parts: Vec<&str> = inner.split(',').collect();
            if parts.len() == 3 {
                if let (Ok(r), Ok(g), Ok(b)) = (
                    parts[0].trim().parse::<u8>(),
                    parts[1].trim().parse::<u8>(),
                    parts[2].trim().parse::<u8>(),
                ) {
                    return Color::Rgb(r, g, b);
                }
            }
        }

        match s.as_str() {
            "black" => Color::Black,
            "red" => Color::Red,
            "green" => Color::Green,
            "yellow" => Color::Yellow,
            "blue" => Color::Blue,
            "magenta" | "purple" => Color::Magenta,
            "cyan" => Color::Cyan,
            "white" => Color::White,
            "gray" | "grey" => Color::Gray,
            "darkgray" | "darkgrey" => Color::DarkGray,
            "lightred" => Color::LightRed,
            "lightgreen" => Color::LightGreen,
            "lightyellow" => Color::LightYellow,
            "lightblue" => Color::LightBlue,
            "lightmagenta" => Color::LightMagenta,
            "lightcyan" => Color::LightCyan,
            _ => Color::Cyan,
        }
    }

    #[test]
    fn parse_color_matches_upstream_on_every_input_upstream_survives() {
        for value in [
            "rgb(1, 2,3)",
            "rgb(1,\u{a0}2,3)",
            "blac\u{212a}",
            "\u{a0}Red\u{a0}",
            "#FFF",
            "#a1b2c3",
            "  LightCyan ",
            "reset",
            "nope",
            "#\u{4e00}",
            "#ab\u{e9}",
            "rgb(256,0,0)",
            "#12345",
            "",
        ] {
            assert_eq!(
                parse_color(value),
                upstream_parse_color(value),
                "value: {value:?}"
            );
        }
    }

    #[test]
    fn apollo_colour_check_rejects_non_ascii_that_stock_accepts() {
        use ratatui::style::Color;

        // Stock lowercases the Kelvin sign to `k` and trims NBSP.
        assert_eq!(parse_color("blac\u{212a}"), Color::Black);
        assert_eq!(parse_color("rgb(1,\u{a0}2,3)"), Color::Rgb(1, 2, 3));
        for value in ["blac\u{212a}", "rgb(1,\u{a0}2,3)", "\u{a0}red"] {
            assert!(!is_valid_color(value), "value: {value:?}");
        }
    }

    #[test]
    fn theme_auto_switch_fields_parse() {
        let toml = r#"
[theme]
name = "catppuccin"
auto_switch = true
dark_name = "tokyo-night"
light_name = "catppuccin-latte"
"#;
        let config: Config = toml::from_str(toml).unwrap();
        assert_eq!(config.theme.name.as_deref(), Some("catppuccin"));
        assert!(config.theme.auto_switch);
        assert_eq!(config.theme.dark_name.as_deref(), Some("tokyo-night"));
        assert_eq!(config.theme.light_name.as_deref(), Some("catppuccin-latte"));
    }

    #[test]
    fn theme_custom_overrides_parse() {
        let toml = r##"
[theme]
name = "nord"

[theme.custom]
panel_bg = "#1e1e2e"
sidebar_bg = "#181825"
active_row_bg = "#313244"
selection_bg = "#45475a"
accent = "#ff79c6"
red = "rgb(255, 85, 85)"
"##;
        let config: Config = toml::from_str(toml).unwrap();
        assert_eq!(config.theme.name.as_deref(), Some("nord"));
        let custom = config.theme.custom.as_ref().unwrap();
        assert_eq!(custom.panel_bg.as_deref(), Some("#1e1e2e"));
        assert_eq!(custom.sidebar_bg.as_deref(), Some("#181825"));
        assert_eq!(custom.active_row_bg.as_deref(), Some("#313244"));
        assert_eq!(custom.selection_bg.as_deref(), Some("#45475a"));
        assert_eq!(custom.accent.as_deref(), Some("#ff79c6"));
        assert_eq!(custom.red.as_deref(), Some("rgb(255, 85, 85)"));
        assert!(custom.green.is_none());
    }

    #[test]
    fn theme_custom_mode_overrides_parse() {
        let toml = r##"
[theme.custom]
accent = "#010203"

[theme.custom.light]
accent = "#040506"
text = "#070809"
selection_bg = "#101112"

[theme.custom.dark]
panel_bg = "#0a0b0c"
sidebar_bg = "#0d0e0f"
active_row_bg = "#131415"
"##;
        let config: Config = toml::from_str(toml).unwrap();
        let custom = config.theme.custom.as_ref().unwrap();
        assert_eq!(custom.accent.as_deref(), Some("#010203"));
        let light = custom.light.as_ref().unwrap();
        assert_eq!(light.accent.as_deref(), Some("#040506"));
        assert_eq!(light.text.as_deref(), Some("#070809"));
        assert_eq!(light.selection_bg.as_deref(), Some("#101112"));
        let dark = custom.dark.as_ref().unwrap();
        assert_eq!(dark.panel_bg.as_deref(), Some("#0a0b0c"));
        assert_eq!(dark.sidebar_bg.as_deref(), Some("#0d0e0f"));
        assert_eq!(dark.active_row_bg.as_deref(), Some("#131415"));
    }

    #[test]
    fn theme_defaults_when_missing() {
        let config: Config = toml::from_str("").unwrap();
        assert_eq!(config.theme.name.as_deref(), Some("gruvbox"));
        assert!(!config.theme.auto_switch);
        assert!(config.theme.dark_name.is_none());
        assert!(config.theme.light_name.is_none());
        assert_eq!(
            config.theme.custom.as_ref().unwrap().accent.as_deref(),
            Some("#fabd2f")
        );
    }
}
