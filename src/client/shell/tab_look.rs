//! Client-side tab bar look read from `[ui]`: label template, icons, per-state
//! colors, caps, and separator. Defaults keep the stock tab bar unchanged.

use std::collections::BTreeMap;

use ratatui::style::Color;

use crate::config::{TabStyle, UiConfig};

/// Parsed colors for one tab state. Unset fields keep the default look.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TabLookStyle {
    pub(crate) fg: Option<Color>,
    pub(crate) bg: Option<Color>,
    pub(crate) bold: Option<bool>,
}

impl TabLookStyle {
    fn from_config(style: &TabStyle) -> Self {
        Self {
            fg: style.fg.as_deref().map(crate::config::parse_color),
            bg: style.bg.as_deref().map(crate::config::parse_color),
            bold: style.bold,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabLook {
    /// Label template with {index}, {icon}, and {name}; `None` keeps the stock label.
    pub(crate) label: Option<String>,
    pub(crate) zoom_text: String,
    pub(crate) icons: BTreeMap<String, String>,
    pub(crate) active: TabLookStyle,
    pub(crate) inactive: TabLookStyle,
    pub(crate) activity: TabLookStyle,
    pub(crate) bell: TabLookStyle,
    pub(crate) caps: Option<[String; 2]>,
    pub(crate) separator: String,
    pub(crate) new_tab_button: bool,
}

impl Default for TabLook {
    fn default() -> Self {
        Self {
            label: None,
            zoom_text: " ZOOM".into(),
            icons: BTreeMap::new(),
            active: TabLookStyle::default(),
            inactive: TabLookStyle::default(),
            activity: TabLookStyle::default(),
            bell: TabLookStyle::default(),
            caps: None,
            separator: " ".into(),
            new_tab_button: true,
        }
    }
}

impl TabLook {
    pub(crate) fn from_ui(ui: &UiConfig) -> Self {
        Self {
            label: ui.tab_label.clone(),
            zoom_text: ui.tab_zoom_text.clone(),
            icons: ui.tab_icons.clone(),
            active: TabLookStyle::from_config(&ui.tab_style.active),
            inactive: TabLookStyle::from_config(&ui.tab_style.inactive),
            activity: TabLookStyle::from_config(&ui.tab_style.activity),
            bell: TabLookStyle::from_config(&ui.tab_style.bell),
            caps: ui.tab_caps.clone(),
            separator: ui.tab_separator.clone(),
            new_tab_button: ui.tab_bar_new_tab_button,
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::style::Color;

    use super::*;
    use crate::config::Config;

    #[test]
    fn from_ui_reads_every_key() {
        let config: Config = toml::from_str(
            r##"
[ui]
tab_label = " {index}:{icon} {name} "
tab_zoom_text = " Z"
tab_caps = ["<", ">"]
tab_separator = "|"
tab_bar_new_tab_button = false

[ui.tab_icons]
nvim = "N"

[ui.tab_style.active]
fg = "#1d2021"
bg = "#83a598"
bold = true

[ui.tab_style.inactive]
fg = "#a89984"
bg = "#3c3836"

[ui.tab_style.activity]
fg = "red"
bold = true

[ui.tab_style.bell]
bg = "rgb(251,73,52)"
bold = false
"##,
        )
        .unwrap();

        let look = TabLook::from_ui(&config.ui);

        assert_eq!(look.label.as_deref(), Some(" {index}:{icon} {name} "));
        assert_eq!(look.zoom_text, " Z");
        assert_eq!(look.caps, Some(["<".to_string(), ">".to_string()]));
        assert_eq!(look.separator, "|");
        assert!(!look.new_tab_button);
        assert_eq!(look.icons.get("nvim").map(String::as_str), Some("N"));
        assert_eq!(
            look.active,
            TabLookStyle {
                fg: Some(Color::Rgb(0x1d, 0x20, 0x21)),
                bg: Some(Color::Rgb(0x83, 0xa5, 0x98)),
                bold: Some(true),
            }
        );
        assert_eq!(
            look.inactive,
            TabLookStyle {
                fg: Some(Color::Rgb(0xa8, 0x99, 0x84)),
                bg: Some(Color::Rgb(0x3c, 0x38, 0x36)),
                bold: None,
            }
        );
        assert_eq!(
            look.activity,
            TabLookStyle {
                fg: Some(Color::Red),
                bg: None,
                bold: Some(true),
            }
        );
        assert_eq!(
            look.bell,
            TabLookStyle {
                fg: None,
                bg: Some(Color::Rgb(251, 73, 52)),
                bold: Some(false),
            }
        );
    }

    #[test]
    fn default_matches_default_ui() {
        let look = TabLook::default();
        assert_eq!(look, TabLook::from_ui(&Config::default().ui));
        assert_eq!(look.label, None);
        assert_eq!(look.zoom_text, " ZOOM");
        assert!(look.icons.is_empty());
        assert_eq!(look.active, TabLookStyle::default());
        assert_eq!(look.caps, None);
        assert_eq!(look.separator, " ");
        assert!(look.new_tab_button);
    }
}
