use serde::{Deserialize, Serialize};

pub(crate) const DEFAULT_TAB_BAR_COMMAND_INTERVAL_SECONDS: u64 = 5;
pub(crate) const DEFAULT_TAB_BAR_COMMAND_TIMEOUT_SECONDS: u64 = 2;
pub(crate) const MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS: u64 = 31_536_000;
pub(crate) const MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS: u64 = 3_600;
pub(crate) const MAX_TAB_BAR_RIGHT_ENTRIES: usize = 16;

fn default_datetime_format() -> String {
    "%H:%M".to_string()
}

fn default_prefix_text() -> String {
    "PREFIX".to_string()
}

fn default_command_interval_seconds() -> u64 {
    DEFAULT_TAB_BAR_COMMAND_INTERVAL_SECONDS
}

fn default_command_timeout_seconds() -> u64 {
    DEFAULT_TAB_BAR_COMMAND_TIMEOUT_SECONDS
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TabBarRightEntryConfig {
    Zoom,
    Hostname,
    Datetime {
        #[serde(default = "default_datetime_format")]
        format: String,
    },
    Text {
        text: String,
    },
    Command {
        command: String,
        #[serde(default = "default_command_interval_seconds")]
        interval_seconds: u64,
        #[serde(default = "default_command_timeout_seconds")]
        timeout_seconds: u64,
    },
    /// The active session name, or "default".
    Session,
    /// Text shown only while prefix mode is active.
    Prefix {
        #[serde(default = "default_prefix_text")]
        text: String,
    },
}

/// Style keys any tab bar entry may carry next to its `type`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct EntryStyle {
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub bold: bool,
    /// Spaces added on each side of the entry text.
    pub pad: u16,
}

const ENTRY_STYLE_KEYS: [&str; 4] = ["fg", "bg", "bold", "pad"];

/// One `ui.tab_bar_left` or `ui.tab_bar_right` entry: its kind plus style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBarEntryConfig {
    pub kind: TabBarRightEntryConfig,
    pub style: EntryStyle,
}

impl From<TabBarRightEntryConfig> for TabBarEntryConfig {
    fn from(kind: TabBarRightEntryConfig) -> Self {
        Self {
            kind,
            style: EntryStyle::default(),
        }
    }
}

impl<'de> Deserialize<'de> for TabBarEntryConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;

        // Take the style keys out first so the kind enum keeps
        // `deny_unknown_fields` for everything else.
        let mut table = toml::Table::deserialize(deserializer)?;
        let mut style = toml::Table::new();
        for key in ENTRY_STYLE_KEYS {
            if let Some(value) = table.remove(key) {
                style.insert(key.to_string(), value);
            }
        }
        let style = EntryStyle::deserialize(toml::Value::Table(style)).map_err(D::Error::custom)?;
        let kind = TabBarRightEntryConfig::deserialize(toml::Value::Table(table.clone()))
            .map_err(D::Error::custom)?;
        // serde ignores extra keys on internally tagged unit variants even with
        // `deny_unknown_fields`, so `{ type = "zoom", bogus = 1 }` would pass.
        // The serialized kind holds every key it owns (defaults included).
        let known = toml::Table::try_from(&kind).map_err(D::Error::custom)?;
        if let Some(unknown) = table.keys().find(|key| !known.contains_key(*key)) {
            return Err(D::Error::unknown_field(unknown, &[]));
        }
        Ok(Self { kind, style })
    }
}

pub(crate) fn parse_tab_bar_datetime_format(
    value: &str,
) -> Result<time::format_description::OwnedFormatItem, String> {
    if value.is_empty() {
        return Err("datetime format is empty".into());
    }
    let format = time::format_description::parse_strftime_owned(value)
        .map_err(|err| format!("invalid datetime format: {err}"))?;
    time::PrimitiveDateTime::MIN
        .format(&format)
        .map_err(|err| format!("unsupported datetime format: {err}"))?;
    Ok(format)
}

/// Diagnostics for one side; `side` is its config key, e.g. `ui.tab_bar_left`.
pub(crate) fn tab_bar_diagnostics(side: &str, entries: &[TabBarEntryConfig]) -> Vec<String> {
    let mut diagnostics = Vec::new();
    if entries.len() > MAX_TAB_BAR_RIGHT_ENTRIES {
        diagnostics.push(format!(
            "{side} may contain at most {MAX_TAB_BAR_RIGHT_ENTRIES} entries; ignoring extras"
        ));
    }

    for (index, entry) in entries.iter().enumerate().take(MAX_TAB_BAR_RIGHT_ENTRIES) {
        match &entry.kind {
            TabBarRightEntryConfig::Datetime { format } => {
                if format.is_empty() {
                    diagnostics.push(format!(
                        "{side}[{index}] datetime format is empty; hiding entry"
                    ));
                } else if let Err(err) = parse_tab_bar_datetime_format(format) {
                    diagnostics.push(format!("{side}[{index}] has {err}; hiding entry"));
                }
            }
            TabBarRightEntryConfig::Command {
                command,
                interval_seconds,
                timeout_seconds,
            } => {
                if command.trim().is_empty() {
                    diagnostics.push(format!("{side}[{index}] command is empty; hiding entry"));
                }
                if *interval_seconds == 0 {
                    diagnostics.push(format!(
                        "{side}[{index}] interval_seconds must be at least 1; hiding entry"
                    ));
                }
                if *interval_seconds > MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS {
                    diagnostics.push(format!(
                        "{side}[{index}] interval_seconds may be at most {MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS}; hiding entry"
                    ));
                }
                if *timeout_seconds == 0 {
                    diagnostics.push(format!(
                        "{side}[{index}] timeout_seconds must be at least 1; hiding entry"
                    ));
                }
                if *timeout_seconds > MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS {
                    diagnostics.push(format!(
                        "{side}[{index}] timeout_seconds may be at most {MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS}; hiding entry"
                    ));
                }
            }
            TabBarRightEntryConfig::Zoom
            | TabBarRightEntryConfig::Hostname
            | TabBarRightEntryConfig::Text { .. }
            | TabBarRightEntryConfig::Session
            | TabBarRightEntryConfig::Prefix { .. } => {}
        }
    }

    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_bar_entries_parse_with_command_defaults() {
        #[derive(Deserialize)]
        struct Wrapper {
            entries: Vec<TabBarRightEntryConfig>,
        }

        let parsed: Wrapper = toml::from_str(
            r#"
entries = [
  { type = "zoom" },
  { type = "hostname" },
  { type = "datetime", format = "%H:%M" },
  { type = "text", text = "prod" },
  { type = "command", command = "status.sh" },
]
"#,
        )
        .expect("parse tab bar entries");

        assert_eq!(parsed.entries.len(), 5);
        assert!(matches!(
            &parsed.entries[4],
            TabBarRightEntryConfig::Command {
                interval_seconds: DEFAULT_TAB_BAR_COMMAND_INTERVAL_SECONDS,
                timeout_seconds: DEFAULT_TAB_BAR_COMMAND_TIMEOUT_SECONDS,
                ..
            }
        ));
    }

    #[test]
    fn entry_style_fields_parse_on_both_sides() {
        #[derive(Debug, Deserialize)]
        struct Wrapper {
            left: Vec<TabBarEntryConfig>,
            right: Vec<TabBarEntryConfig>,
        }

        let parsed: Wrapper = toml::from_str(
            r##"
left = [
  { type = "session", fg = "#1d2021", bg = "yellow", bold = true, pad = 1 },
]
right = [
  { type = "prefix" },
  { type = "prefix", text = "WAIT", bg = "red" },
  { type = "datetime", format = "%H:%M", fg = "grey", pad = 2 },
  { type = "zoom" },
]
"##,
        )
        .expect("parse styled entries");

        assert_eq!(
            parsed.left,
            vec![TabBarEntryConfig {
                kind: TabBarRightEntryConfig::Session,
                style: EntryStyle {
                    fg: Some("#1d2021".into()),
                    bg: Some("yellow".into()),
                    bold: true,
                    pad: 1,
                },
            }]
        );
        assert_eq!(
            parsed.right,
            vec![
                TabBarEntryConfig {
                    kind: TabBarRightEntryConfig::Prefix {
                        text: "PREFIX".into(),
                    },
                    style: EntryStyle::default(),
                },
                TabBarEntryConfig {
                    kind: TabBarRightEntryConfig::Prefix {
                        text: "WAIT".into(),
                    },
                    style: EntryStyle {
                        bg: Some("red".into()),
                        ..EntryStyle::default()
                    },
                },
                TabBarEntryConfig {
                    kind: TabBarRightEntryConfig::Datetime {
                        format: "%H:%M".into(),
                    },
                    style: EntryStyle {
                        fg: Some("grey".into()),
                        pad: 2,
                        ..EntryStyle::default()
                    },
                },
                TabBarRightEntryConfig::Zoom.into(),
            ]
        );

        for rejected in [
            r#"{ type = "zoom", bogus = 1 }"#,
            r#"{ type = "zoom", bold = "yes" }"#,
            r#"{ type = "zoom", pad = -1 }"#,
            r#"{ type = "nope" }"#,
            r#"{ fg = "red" }"#,
        ] {
            let source = format!("left = []\nright = [{rejected}]\n");
            assert!(
                toml::from_str::<Wrapper>(&source).is_err(),
                "accepted {rejected}"
            );
        }

        let live: toml::Value = toml::from_str(r#"entry = { type = "session", pad = 3 }"#).unwrap();
        let entry = TabBarEntryConfig::deserialize(live["entry"].clone()).expect("value entry");
        assert_eq!(entry.kind, TabBarRightEntryConfig::Session);
        assert_eq!(entry.style.pad, 3);
    }

    #[test]
    fn diagnostics_name_their_side() {
        let entries: Vec<TabBarEntryConfig> = vec![TabBarRightEntryConfig::Datetime {
            format: String::new(),
        }
        .into()];

        let left = tab_bar_diagnostics("ui.tab_bar_left", &entries).join("\n");
        let right = tab_bar_diagnostics("ui.tab_bar_right", &entries).join("\n");
        assert!(
            left.contains("ui.tab_bar_left[0] datetime format is empty"),
            "{left}"
        );
        assert!(
            right.contains("ui.tab_bar_right[0] datetime format is empty"),
            "{right}"
        );
    }

    #[test]
    fn diagnostics_reject_invalid_datetime_and_command_schedules() {
        let entries = vec![
            TabBarRightEntryConfig::Datetime {
                format: "%Q".into(),
            },
            TabBarRightEntryConfig::Datetime {
                format: "%z".into(),
            },
            TabBarRightEntryConfig::Command {
                command: String::new(),
                interval_seconds: 0,
                timeout_seconds: 0,
            },
            TabBarRightEntryConfig::Command {
                command: "status.sh".into(),
                interval_seconds: MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS + 1,
                timeout_seconds: MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS + 1,
            },
        ];

        let entries: Vec<TabBarEntryConfig> = entries.into_iter().map(Into::into).collect();
        let diagnostics = tab_bar_diagnostics("ui.tab_bar_right", &entries).join("\n");
        assert!(diagnostics.contains("invalid datetime format"));
        assert!(diagnostics.contains("unsupported datetime format"));
        assert!(diagnostics.contains("command is empty"));
        assert!(diagnostics.contains("interval_seconds must be at least 1"));
        assert!(diagnostics.contains("interval_seconds may be at most"));
        assert!(diagnostics.contains("timeout_seconds must be at least 1"));
        assert!(diagnostics.contains("timeout_seconds may be at most"));
        assert!(parse_tab_bar_datetime_format("").is_err());
    }
}
