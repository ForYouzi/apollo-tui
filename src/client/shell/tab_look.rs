//! Client-side tab look read from `[apollo.ui]`: label template, icons,
//! per-state colours, caps and separator. Unset keys keep the stock tab bar.
//!
//! Template tokens: `{number}` (the tab's stable number), `{icon}`, `{name}`
//! (the apollo-app tab title, see [`tab_title`]) and `{zoom}`. A zoomed tab
//! whose template has no `{zoom}` gets the zoom text at the end.
//!
//! Only stock herdr 0.9.5 wire fields are read, so apollo works against a
//! stock server.

// shortcut: the tab row reads this from T14 on; drop the allow there.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::BTreeMap;

use ratatui::style::{Color, Modifier, Style};

use crate::api::schema::AgentStatus;
use crate::app::state::Palette;
use crate::config::{ApolloTabStyle, ApolloUiConfig};
use crate::protocol::{
    ClientShellAgent, ClientShellSnapshot, ClientShellTab, ClientShellWorkspace,
};

const ICON_FALLBACK_KEY: &str = "default";

/// Parsed colours for one tab state. Unset fields keep the layer below.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TabLookStyle {
    pub(crate) fg: Option<Color>,
    pub(crate) bg: Option<Color>,
    pub(crate) bold: Option<bool>,
}

impl TabLookStyle {
    /// Applies each set field over `style`; unset fields keep it.
    /// `bold = false` is `Some(false)` and drops a bold from below.
    pub(super) fn over(&self, mut style: Style) -> Style {
        if let Some(fg) = self.fg {
            style = style.fg(fg);
        }
        if let Some(bg) = self.bg {
            style = style.bg(bg);
        }
        match self.bold {
            Some(true) => style.add_modifier(Modifier::BOLD),
            Some(false) => style.remove_modifier(Modifier::BOLD),
            None => style,
        }
    }

    fn from_config(style: &ApolloTabStyle) -> Self {
        Self {
            fg: style.fg.as_deref().map(crate::config::parse_color),
            bg: style.bg.as_deref().map(crate::config::parse_color),
            bold: style.bold,
        }
    }
}

/// What an unfocused tab asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabAttention {
    Activity,
    Bell,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabLook {
    /// Label template; `None` keeps the stock label and padding.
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
    /// The local home, so a pane in it is named `~`.
    // shortcut: a remote endpoint's home is not on the wire, so its home
    // folder shows by name instead of `~`.
    pub(crate) home: Option<String>,
}

impl Default for TabLook {
    fn default() -> Self {
        Self::from_ui(&ApolloUiConfig::default())
    }
}

impl TabLook {
    pub(crate) fn from_ui(ui: &ApolloUiConfig) -> Self {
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
            home: local_home(),
        }
    }

    /// The tab's text. With no template this is the stock label.
    pub(super) fn label(&self, tab: &ClientShellTab, snapshot: &ClientShellSnapshot) -> String {
        let Some(template) = self.label.as_deref() else {
            return if tab.zoomed {
                format!("{} Z", tab.label)
            } else {
                tab.label.clone()
            };
        };
        let zoom = if tab.zoomed {
            self.zoom_text.as_str()
        } else {
            ""
        };
        let number = tab.number.to_string();
        let name = tab_title(tab, snapshot, self.home.as_deref());
        let mut label = expand_template(
            template,
            &[
                ("{number}", &number),
                ("{icon}", self.icon(tab, snapshot)),
                ("{name}", &name),
                ("{zoom}", zoom),
            ],
        );
        if !template.contains("{zoom}") {
            label.push_str(zoom);
        }
        label
    }

    /// `tab_icons[agent]` for the tab's agent (see [`tab_agent`]), then
    /// `tab_icons["default"]`, then "".
    fn icon(&self, tab: &ClientShellTab, snapshot: &ClientShellSnapshot) -> &str {
        tab_agent(tab, snapshot)
            .and_then(|agent| agent.agent.as_deref())
            .and_then(|agent| self.icons.get(agent))
            .or_else(|| self.icons.get(ICON_FALLBACK_KEY))
            .map_or("", String::as_str)
    }

    /// Cells the tab takes, caps included. A template label takes exactly its
    /// display width (at least one cell); the stock label keeps its padding.
    pub(super) fn width(&self, tab: &ClientShellTab, snapshot: &ClientShellSnapshot) -> u16 {
        let label = super::render::display_width(&self.label(tab, snapshot));
        let body = if self.label.is_some() {
            label.max(1)
        } else {
            label.saturating_add(4).max(super::MIN_TAB_WIDTH)
        };
        let (left, right) = self.cap_widths();
        body.saturating_add(left).saturating_add(right)
    }

    /// Display widths of the left and right caps; zero without caps.
    pub(super) fn cap_widths(&self) -> (u16, u16) {
        self.caps.as_ref().map_or((0, 0), |[left, right]| {
            (
                super::render::display_width(left),
                super::render::display_width(right),
            )
        })
    }

    /// Active wins; otherwise bell over activity over inactive. Each unset
    /// field falls through to the layer below, ending at the stock style.
    pub(super) fn style(
        &self,
        tab: &ClientShellTab,
        attention: Option<TabAttention>,
        palette: &Palette,
    ) -> Style {
        let stock = stock_tab_style(tab, palette);
        if tab.focused {
            return self.active.over(stock);
        }
        let style = self.inactive.over(stock);
        match attention {
            Some(TabAttention::Bell) => self.bell.over(style),
            Some(TabAttention::Activity) => self.activity.over(style),
            None => style,
        }
    }

    /// Caps take the segment's bg as fg, over the panel background.
    pub(super) fn cap_style(segment: Style, palette: &Palette) -> Style {
        Style::default()
            .fg(segment.bg.unwrap_or(palette.panel_bg))
            .bg(palette.panel_bg)
    }
}

/// From the stock `agent_status`: Working asks for activity, Blocked for the
/// bell. The focused tab asks for nothing.
pub(crate) fn tab_attention(tab: &ClientShellTab) -> Option<TabAttention> {
    if tab.focused {
        return None;
    }
    match tab.agent_status {
        AgentStatus::Working => Some(TabAttention::Activity),
        AgentStatus::Blocked => Some(TabAttention::Bell),
        AgentStatus::Idle | AgentStatus::Done | AgentStatus::Unknown => None,
    }
}

/// The agent a tab's icon shows (apollo-app: the agent pane, else the first
/// pane). The tab's focused pane decides when it is known: its agent, or none
/// (the `default` icon) for a plain shell. Otherwise the first of the tab's
/// panes, in snapshot order, that runs an agent.
pub(crate) fn tab_agent<'a>(
    tab: &ClientShellTab,
    snapshot: &'a ClientShellSnapshot,
) -> Option<&'a ClientShellAgent> {
    let agent_of = |pane_id: &str| {
        snapshot
            .agents
            .iter()
            .find(|agent| agent.pane_id == pane_id)
    };
    let mut panes = snapshot
        .panes
        .iter()
        .filter(|pane| pane.tab_id == tab.tab_id);
    if let Some(focused) = panes.clone().find(|pane| pane.focused) {
        return agent_of(&focused.pane_id);
    }
    panes.find_map(|pane| agent_of(&pane.pane_id))
}

/// The v0.9.5 tab colours.
fn stock_tab_style(tab: &ClientShellTab, palette: &Palette) -> Style {
    if tab.focused {
        let base = Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent);
        if tab.custom_label {
            base.add_modifier(Modifier::BOLD)
        } else {
            base
        }
    } else if tab.custom_label {
        Style::default().fg(palette.overlay1).bg(palette.surface0)
    } else {
        Style::default().fg(palette.overlay0).bg(palette.surface0)
    }
}

fn local_home() -> Option<String> {
    let home = std::env::var_os("HOME").or_else(|| {
        cfg!(windows)
            .then(|| std::env::var_os("USERPROFILE"))
            .flatten()
    })?;
    Some(home.to_string_lossy().into_owned()).filter(|home| !home.is_empty())
}

/// The apollo-app tab title (dot-configs `apollo-tabs` `tabPills`): a renamed
/// tab keeps its name, any other tab shows its workspace's name; then ` #<n>`.
pub(crate) fn tab_title(
    tab: &ClientShellTab,
    snapshot: &ClientShellSnapshot,
    home: Option<&str>,
) -> String {
    let title = if tab.custom_label {
        tab.label.clone()
    } else {
        snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == tab.workspace_id)
            .map_or_else(
                || tab.label.clone(),
                |workspace| workspace_name(workspace, snapshot, home),
            )
    };
    format!("{title} #{}", tab.number)
}

/// The apollo-app workspace name (`spaceLabel`): its own name if renamed;
/// else the folder of its active tab's focused pane, else that tab's first
/// pane with a cwd, else any of its panes with a cwd; else its label.
fn workspace_name(
    workspace: &ClientShellWorkspace,
    snapshot: &ClientShellSnapshot,
    home: Option<&str>,
) -> String {
    if workspace.custom_label {
        return workspace.label.clone();
    }
    let with_cwd = || {
        snapshot.panes.iter().filter(|pane| {
            pane.workspace_id == workspace.workspace_id
                && pane.cwd.as_deref().is_some_and(|cwd| !cwd.is_empty())
        })
    };
    let here = || with_cwd().filter(|pane| pane.tab_id == workspace.active_tab_id);
    here()
        .find(|pane| pane.focused)
        .or_else(|| here().next())
        .or_else(|| with_cwd().next())
        .and_then(|pane| folder_name(pane.cwd.as_deref()?, home))
        .unwrap_or_else(|| workspace.label.clone())
}

/// The last folder of a path (`/` or `\`), `~` at home (any case on a
/// Windows path); `None` for an empty path or the root.
pub(crate) fn folder_name(cwd: &str, home: Option<&str>) -> Option<String> {
    let trim = |value: &str| value.trim_end_matches(['/', '\\']).to_owned();
    let path = trim(cwd);
    if path.is_empty() {
        return None;
    }
    let bytes = path.as_bytes();
    let windows = path.contains('\\')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':');
    if let Some(home) = home.map(trim).filter(|home| !home.is_empty()) {
        let at_home = if windows {
            path.eq_ignore_ascii_case(&home)
        } else {
            path == home
        };
        if at_home {
            return Some("~".to_owned());
        }
    }
    path.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// Replaces each token in one left-to-right pass, so a value that contains a
/// token is not expanded again.
fn expand_template(template: &str, tokens: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    'scan: while let Some(next) = rest.chars().next() {
        for (token, value) in tokens {
            if let Some(after) = rest.strip_prefix(token) {
                out.push_str(value);
                rest = after;
                continue 'scan;
            }
        }
        out.push(next);
        rest = &rest[next.len_utf8()..];
    }
    out
}
