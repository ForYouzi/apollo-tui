//! Typed `[apollo.ui]`: apollo's client-side UX keys. Stock apollo ignores the
//! whole `[apollo]` table.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::theme::is_valid_color;

/// Largest pill `pad`; wider values are clamped with a warning.
pub const MAX_PILL_PAD: u16 = 16;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ApolloConfig {
    pub ui: ApolloUiConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApolloUiConfig {
    pub command_palette_key: String,
    pub sidebar_side: SidebarSideConfig,
    #[serde(deserialize_with = "rename_key_value")]
    pub rename_agent_key: Option<String>,
    /// When pane hyperlinks reach the host terminal.
    pub host_hyperlinks: HostHyperlinksConfig,
    /// Which plain-text links apollo detects in panes.
    pub link_detect: LinkDetectConfig,
    /// Report the focused local pane's folder to the host terminal.
    pub host_cwd: HostCwdConfig,
    /// Tab label template with tokens `{number}`, `{icon}`, `{name}`, `{zoom}`.
    pub tab_label: Option<String>,
    /// Text that `{zoom}` expands to on a zoomed tab.
    pub tab_zoom_text: String,
    /// Left and right caps drawn around each tab.
    pub tab_caps: Option<[String; 2]>,
    /// Text between tabs.
    pub tab_separator: String,
    /// Show the `+` new-tab button.
    pub tab_bar_new_tab_button: bool,
    /// Agent name to tab icon; `default` covers tabs with no known agent.
    /// Supplied keys override the built-in icons; omitted keys keep them.
    #[serde(deserialize_with = "overlay_tab_icons")]
    pub tab_icons: BTreeMap<String, String>,
    pub tab_style: ApolloTabStyles,
    /// Pills drawn left of the tabs.
    pub tab_bar_left: Vec<ApolloPillConfig>,
    /// Pills drawn right of the tabs; `Some` replaces the server's segments.
    pub tab_bar_right: Option<Vec<ApolloPillConfig>>,
    /// Per-icon sidebar overrides; an omitted key keeps the built-in glyph.
    pub sidebar_icons: SidebarIconsConfig,
}

/// `[apollo.ui.sidebar_icons]`: each key overrides one built-in sidebar glyph.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SidebarIconsConfig {
    pub folder_open: Option<String>,
    pub folder_closed: Option<String>,
    pub terminal: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "toml::Value")]
pub enum SidebarSideConfig {
    Left,
    #[default]
    Right,
    Invalid,
}

impl From<toml::Value> for SidebarSideConfig {
    fn from(value: toml::Value) -> Self {
        match value.as_str() {
            Some("left") => Self::Left,
            Some("right") => Self::Right,
            _ => Self::Invalid,
        }
    }
}

// Keep malformed input local to this shortcut; an invalid type must not discard
// other valid client settings during startup or reload.
fn rename_key_value<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match toml::Value::deserialize(d)? {
        toml::Value::String(s) => Some(s),
        _ => None,
    })
}

/// Built-in tab icons: Apollo ships a few, stock has none.
fn default_tab_icons() -> BTreeMap<String, String> {
    if !crate::brand::IS_APOLLO {
        return BTreeMap::new();
    }
    [("claude", ""), ("copilot", ""), ("default", "")]
        .into_iter()
        .map(|(agent, icon)| (agent.into(), icon.into()))
        .collect()
}

// Supplied keys override built-ins; omitted keys keep them; an empty string hides one.
fn overlay_tab_icons<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    let mut icons = default_tab_icons();
    icons.extend(BTreeMap::<String, String>::deserialize(d)?);
    Ok(icons)
}

impl Default for ApolloUiConfig {
    fn default() -> Self {
        let apollo = crate::brand::IS_APOLLO;
        Self {
            command_palette_key: "prefix+p".to_string(),
            sidebar_side: SidebarSideConfig::default(),
            rename_agent_key: Some("prefix+a".into()),
            host_hyperlinks: if apollo {
                HostHyperlinksConfig::Always
            } else {
                HostHyperlinksConfig::default()
            },
            link_detect: if apollo {
                LinkDetectConfig::UrlsAndPaths
            } else {
                LinkDetectConfig::default()
            },
            host_cwd: if apollo {
                HostCwdConfig::Osc7
            } else {
                HostCwdConfig::default()
            },
            tab_label: apollo.then(|| " {icon} {name}{zoom} ".into()),
            tab_zoom_text: " ZOOM".to_string(),
            tab_caps: apollo.then(|| ["".into(), "".into()]),
            tab_separator: " ".to_string(),
            tab_bar_new_tab_button: !apollo,
            tab_icons: default_tab_icons(),
            tab_style: ApolloTabStyles::default(),
            sidebar_icons: SidebarIconsConfig::default(),
            tab_bar_left: if apollo {
                vec![ApolloPillConfig {
                    kind: ApolloPillKind::Session,
                    text: None,
                    format: None,
                    fg: Some("#141617".into()),
                    bg: Some("#fabd2f".into()),
                    bold: Some(true),
                    pad: 1,
                }]
            } else {
                Vec::new()
            },
            tab_bar_right: apollo.then(|| {
                vec![
                    ApolloPillConfig {
                        kind: ApolloPillKind::Prefix,
                        text: Some("PREFIX".into()),
                        format: None,
                        fg: Some("#d5c4a1".into()),
                        bg: Some("#141617".into()),
                        bold: None,
                        pad: 0,
                    },
                    ApolloPillConfig {
                        kind: ApolloPillKind::Datetime,
                        text: None,
                        format: Some("%H:%M".into()),
                        fg: Some("#d5c4a1".into()),
                        bg: Some("#141617".into()),
                        bold: None,
                        pad: 1,
                    },
                ]
            }),
        }
    }
}

/// Stock's config grammar doesn't name Home, but Apollo's existing width-reset shortcut does.
pub(crate) fn apollo_prefix_combo(key: &str) -> Option<super::KeyCombo> {
    let body = key.trim().strip_prefix("prefix+")?;
    if body.eq_ignore_ascii_case("ctrl+home") {
        return Some((
            crossterm::event::KeyCode::Home,
            crossterm::event::KeyModifiers::CONTROL,
        ));
    }
    super::parse_key_combo(body)
}

impl ApolloUiConfig {
    pub(crate) fn palette_combo(&self) -> Result<Option<super::KeyCombo>, &'static str> {
        let key = self.command_palette_key.trim();
        if key.is_empty() {
            return Ok(None);
        }
        apollo_prefix_combo(key)
            .map(Some)
            .ok_or("invalid apollo.ui.command_palette_key; using prefix+p")
    }

    fn rename_combo(&self) -> Result<Option<super::KeyCombo>, &'static str> {
        const INVALID: &str = "invalid apollo.ui.rename_agent_key; using prefix+a";
        let key = self.rename_agent_key.as_deref().ok_or(INVALID)?.trim();
        if key.is_empty() {
            return Ok(None);
        }
        apollo_prefix_combo(key).map(Some).ok_or(INVALID)
    }

    pub(crate) fn effective_rename_combo(&self) -> Option<super::KeyCombo> {
        self.rename_combo().unwrap_or(Some((
            crossterm::event::KeyCode::Char('a'),
            crossterm::event::KeyModifiers::NONE,
        )))
    }

    pub(crate) fn effective_palette_combo(&self) -> Option<super::KeyCombo> {
        self.palette_combo().unwrap_or(Some((
            crossterm::event::KeyCode::Char('p'),
            crossterm::event::KeyModifiers::NONE,
        )))
    }

    /// Value warnings, each naming its full `apollo.ui.*` key path. Bad
    /// colours fall back to stock and out-of-range pads are clamped.
    pub fn diagnostics(&self) -> Vec<String> {
        let styles = [
            ("active", &self.tab_style.active),
            ("inactive", &self.tab_style.inactive),
            ("activity", &self.tab_style.activity),
            ("bell", &self.tab_style.bell),
        ];
        let style_colours = styles.into_iter().flat_map(|(name, style)| {
            colour_diagnostics(&format!("apollo.ui.tab_style.{name}"), &style.fg, &style.bg)
        });
        let pills = self
            .tab_bar_left
            .iter()
            .enumerate()
            .map(|(index, pill)| (format!("apollo.ui.tab_bar_left[{index}]"), pill))
            .chain(
                self.tab_bar_right
                    .iter()
                    .flatten()
                    .enumerate()
                    .map(|(index, pill)| (format!("apollo.ui.tab_bar_right[{index}]"), pill)),
            );
        let pill_diagnostics = pills.flat_map(|(path, pill)| {
            colour_diagnostics(&path, &pill.fg, &pill.bg)
                .into_iter()
                .chain(pill.pad_diagnostic(&path))
        });
        style_colours
            .chain(pill_diagnostics)
            .chain(self.palette_combo().err().map(str::to_owned))
            .chain((self.sidebar_side == SidebarSideConfig::Invalid).then(|| {
                "invalid apollo.ui.sidebar_side; expected left or right; using right".to_owned()
            }))
            .chain(self.rename_combo().err().map(str::to_owned))
            .collect()
    }
}

fn colour_diagnostics(path: &str, fg: &Option<String>, bg: &Option<String>) -> Vec<String> {
    [("fg", fg), ("bg", bg)]
        .into_iter()
        .filter_map(|(field, value)| {
            let value = value.as_deref()?;
            (!is_valid_color(value))
                .then(|| format!("{path}.{field} {value:?} is not a colour; using stock"))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostHyperlinksConfig {
    /// Send links to the host only while mouse capture is off (stock behavior).
    #[default]
    WithoutMouseCapture,
    Always,
}

/// `osc7`: like tmux's `osc7` feature, apollo writes `ESC ] 7 ; file://…`
/// to the host when the focused local pane's folder changes or focus moves,
/// so new host tabs and splits start there. The folder is the pane's
/// foreground process folder as the OS reports it. Before sending, apollo
/// asks the server which programs run in the pane (`pane.process_info`):
/// nothing is sent while a remote shell runs there, inside an SSH login,
/// for remote endpoints, or for panes labeled as a remote shell. macOS and
/// Linux only: on Windows the stock server cannot list a plain `ssh.exe`
/// in a pane, so nothing is sent there.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostCwdConfig {
    #[default]
    Off,
    Osc7,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinkDetectConfig {
    #[default]
    Off,
    Urls,
    /// URLs and file paths that exist on this machine. Remote endpoints link
    /// URLs only, and so do local panes labelled or titled like `ssh`,
    /// `mosh`, `et` or `sshpass`. apollo does not report a plain pane's
    /// foreground command, so an untitled ssh session inside a local pane
    /// can still link a printed path to a local file with the same name.
    UrlsAndPaths,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApolloTabStyles {
    pub active: ApolloTabStyle,
    pub inactive: ApolloTabStyle,
    pub activity: ApolloTabStyle,
    pub bell: ApolloTabStyle,
}

impl<'de> Deserialize<'de> for ApolloTabStyles {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct StyleOverrides {
            active: ApolloTabStyle,
            inactive: ApolloTabStyle,
            activity: ApolloTabStyle,
            bell: ApolloTabStyle,
        }

        let overrides = StyleOverrides::deserialize(deserializer)?;
        let defaults = Self::default();
        Ok(Self {
            active: overrides.active.with_defaults(defaults.active),
            inactive: overrides.inactive.with_defaults(defaults.inactive),
            activity: overrides.activity.with_defaults(defaults.activity),
            bell: overrides.bell.with_defaults(defaults.bell),
        })
    }
}

impl Default for ApolloTabStyles {
    fn default() -> Self {
        if crate::brand::IS_APOLLO {
            Self {
                active: ApolloTabStyle {
                    fg: Some("#141617".into()),
                    bg: Some("#83a598".into()),
                    bold: Some(true),
                },
                inactive: ApolloTabStyle {
                    fg: Some("#928374".into()),
                    bg: Some("#141617".into()),
                    bold: None,
                },
                activity: ApolloTabStyle {
                    fg: Some("#fb4934".into()),
                    bg: Some("#141617".into()),
                    bold: Some(true),
                },
                bell: ApolloTabStyle {
                    fg: Some("#141617".into()),
                    bg: Some("#fb4934".into()),
                    bold: Some(true),
                },
            }
        } else {
            Self {
                active: ApolloTabStyle::default(),
                inactive: ApolloTabStyle::default(),
                activity: ApolloTabStyle::default(),
                bell: ApolloTabStyle::default(),
            }
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApolloTabStyle {
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub bold: Option<bool>,
}

impl ApolloTabStyle {
    fn with_defaults(self, defaults: Self) -> Self {
        Self {
            fg: self.fg.or(defaults.fg),
            bg: self.bg.or(defaults.bg),
            bold: self.bold.or(defaults.bold),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ApolloPillConfig {
    #[serde(rename = "type")]
    pub kind: ApolloPillKind,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub fg: Option<String>,
    #[serde(default)]
    pub bg: Option<String>,
    #[serde(default)]
    pub bold: Option<bool>,
    /// Parsed wide so an out-of-range value is clamped with a warning instead
    /// of dropping the section.
    #[serde(default)]
    pub pad: i64,
}

impl ApolloPillConfig {
    /// `pad` clamped to `0..=MAX_PILL_PAD`.
    pub fn clamped_pad(&self) -> u16 {
        self.pad.clamp(0, i64::from(MAX_PILL_PAD)) as u16
    }

    fn pad_diagnostic(&self, path: &str) -> Option<String> {
        let clamped = self.clamped_pad();
        if self.pad > i64::from(MAX_PILL_PAD) {
            Some(format!(
                "{path}.pad {} is above {MAX_PILL_PAD}; clamped to {clamped}",
                self.pad
            ))
        } else if self.pad < 0 {
            Some(format!(
                "{path}.pad {} is below 0; clamped to {clamped}",
                self.pad
            ))
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApolloPillKind {
    Session,
    Prefix,
    Datetime,
    Text,
    Zoom,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_default_has_default_apollo_ui() {
        assert_eq!(
            crate::config::Config::default().apollo.ui,
            ApolloUiConfig::default()
        );
    }

    #[test]
    fn apollo_ui_defaults_use_managed_look_only_in_the_client() {
        let ui = ApolloUiConfig::default();
        if crate::brand::IS_APOLLO {
            let expected = crate::config::config_with_apollo_for_test(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/dot_configs_apollo.toml"
            )));
            assert_eq!(ui, expected.apollo.ui);
            return;
        }
        assert_eq!(
            ui.host_hyperlinks,
            HostHyperlinksConfig::WithoutMouseCapture
        );
        assert_eq!(ui.link_detect, LinkDetectConfig::Off);
        assert_eq!(ui.tab_label, None);
        assert_eq!(ui.tab_zoom_text, " ZOOM");
        assert_eq!(ui.tab_caps, None);
        assert_eq!(ui.tab_separator, " ");
        assert!(ui.tab_bar_new_tab_button);
        assert!(ui.tab_icons.is_empty());
        assert_eq!(ui.tab_style, ApolloTabStyles::default());
        assert!(ui.tab_bar_left.is_empty());
        assert_eq!(ui.tab_bar_right, None);
    }

    #[test]
    fn empty_apollo_ui_table_is_the_default() {
        let parsed: ApolloConfig = toml::from_str("[ui]\n").unwrap();
        assert_eq!(parsed.ui, ApolloUiConfig::default());
    }

    #[test]
    fn tab_style_ignores_unknown_fields() {
        let parsed: ApolloConfig =
            toml::from_str("[ui.tab_style.active]\nbolt = true\nbold = false\n").unwrap();
        assert_eq!(parsed.ui.tab_style.active.bold, Some(false));
    }

    #[test]
    fn pill_ignores_unknown_fields() {
        let parsed: ApolloConfig =
            toml::from_str("[ui]\ntab_bar_left = [{ type = \"session\", colour = \"red\" }]\n")
                .unwrap();
        assert_eq!(parsed.ui.tab_bar_left[0].kind, ApolloPillKind::Session);
    }

    fn ui(content: &str) -> ApolloUiConfig {
        toml::from_str::<ApolloConfig>(content).unwrap().ui
    }

    #[test]
    fn default_ui_has_no_diagnostics() {
        assert!(ApolloUiConfig::default().diagnostics().is_empty());
    }

    #[test]
    fn pill_pad_above_max_is_clamped_with_a_warning() {
        let ui = ui("[ui]\ntab_bar_left = [{ type = \"session\", pad = 16 }, { type = \"zoom\", pad = 20 }]\n");
        assert_eq!(
            ui.diagnostics(),
            vec!["apollo.ui.tab_bar_left[1].pad 20 is above 16; clamped to 16"]
        );
        assert_eq!(ui.tab_bar_left[1].clamped_pad(), 16);
        assert_eq!(ui.tab_bar_left[0].clamped_pad(), 16);
    }

    #[test]
    fn negative_pill_pad_is_clamped_to_zero_with_a_warning() {
        let ui = ui("[ui]\ntab_bar_right = [{ type = \"prefix\", pad = -3 }]\n");
        assert_eq!(
            ui.diagnostics(),
            vec!["apollo.ui.tab_bar_right[0].pad -3 is below 0; clamped to 0"]
        );
        assert_eq!(ui.tab_bar_right.as_ref().unwrap()[0].clamped_pad(), 0);
    }

    #[test]
    fn kelvin_sign_colour_is_a_warning() {
        let ui = ui("[ui.tab_style.active]\nfg = \"blac\u{212a}\"\n");
        assert_eq!(
            ui.diagnostics(),
            vec!["apollo.ui.tab_style.active.fg \"blac\u{212a}\" is not a colour; using stock"]
        );
    }

    #[test]
    fn invalid_colours_name_their_key_path() {
        let ui = ui(r##"
[ui]
tab_bar_left = [{ type = "session", fg = "#141617", bg = "blurple" }]
tab_bar_right = [{ type = "datetime", fg = "nah" }]
[ui.tab_style.active]
fg = "nope"
bg = "#83a598"
[ui.tab_style.bell]
bg = "#12"
"##);
        assert_eq!(
            ui.diagnostics(),
            vec![
                "apollo.ui.tab_style.active.fg \"nope\" is not a colour; using stock",
                "apollo.ui.tab_style.bell.bg \"#12\" is not a colour; using stock",
                "apollo.ui.tab_bar_left[0].bg \"blurple\" is not a colour; using stock",
                "apollo.ui.tab_bar_right[0].fg \"nah\" is not a colour; using stock",
            ]
        );
    }
}
