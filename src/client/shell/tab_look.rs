//! Client-side tab look read from `[apollo.ui]`: label template, icons,
//! per-state colours, caps and separator. Unset keys keep the stock tab bar.
//!
//! Template tokens: `{number}` (the tab's stable number), `{icon}`, `{name}`
//! (the apollo-app tab title, see [`tab_title`]), `{zoom}` and the opt-in
//! `{status}` (one cell: `!` blocked, `*` working, else blank). A zoomed tab
//! whose template has no `{zoom}` gets the zoom text at the end.
//!
//! Only stock herdr 0.9.5 wire fields are read, so apollo works against a
//! stock server.

use std::collections::BTreeMap;

use ratatui::style::{Color, Modifier, Style};

use crate::api::schema::AgentStatus;
use crate::app::state::Palette;
use crate::config::{ApolloTabStyle, ApolloUiConfig};
use crate::protocol::{
    ClientShellAgent, ClientShellSnapshot, ClientShellTab, ClientShellWorkspace,
};

const ICON_FALLBACK_KEY: &str = "default";

/// Parses an `[apollo.ui]` colour: `#rgb`, `#rrggbb`, `rgb(r, g, b)`, a
/// colour name or a reset alias. Anything else, non-ASCII included, is `None`
/// so the stock colour stays; this never slices inside a character.
pub(crate) fn parse_ui_colour(value: &str) -> Option<Color> {
    let value = value.trim();
    if !value.is_ascii() {
        return None;
    }
    let value = value.to_ascii_lowercase();
    if let Some(hex) = value.strip_prefix('#') {
        let digits = hex
            .chars()
            .map(|c| c.to_digit(16).map(|digit| digit as u8))
            .collect::<Option<Vec<_>>>()?;
        return match digits.as_slice() {
            [r, g, b] => Some(Color::Rgb(r * 17, g * 17, b * 17)),
            [r1, r2, g1, g2, b1, b2] => Some(Color::Rgb(r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2)),
            _ => None,
        };
    }
    if let Some(inner) = value
        .strip_prefix("rgb(")
        .and_then(|inner| inner.strip_suffix(')'))
    {
        let parts = inner
            .split(',')
            .map(|part| part.trim().parse::<u8>().ok())
            .collect::<Option<Vec<_>>>()?;
        return match parts.as_slice() {
            [r, g, b] => Some(Color::Rgb(*r, *g, *b)),
            _ => None,
        };
    }
    Some(match value.as_str() {
        "reset" | "default" | "none" | "transparent" => Color::Reset,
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
            fg: style.fg.as_deref().and_then(parse_ui_colour),
            bg: style.bg.as_deref().and_then(parse_ui_colour),
            bold: style.bold,
        }
    }
}

/// What a piece of a tab label is, so the row can shrink the name and
/// colour the status mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PieceKind {
    Text,
    /// The title before ` #n`; the only part a narrow tab shrinks.
    Name,
    /// The one-cell `{status}` mark.
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LabelPiece {
    pub(crate) text: String,
    pub(crate) kind: PieceKind,
}

/// A tab label as pieces, at full width or shrunk to fit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FittedLabel {
    pub(crate) pieces: Vec<LabelPiece>,
}

impl FittedLabel {
    #[cfg(test)]
    pub(crate) fn text(&self) -> String {
        self.pieces
            .iter()
            .map(|piece| piece.text.as_str())
            .collect()
    }

    pub(crate) fn width(&self) -> u16 {
        self.pieces.iter().fold(0u16, |width, piece| {
            width.saturating_add(super::render::display_width(&piece.text))
        })
    }

    /// Appends `text`, joining it to a trailing text piece.
    fn push(&mut self, text: &str, kind: PieceKind) {
        if text.is_empty() && kind != PieceKind::Name {
            return;
        }
        match self.pieces.last_mut() {
            Some(last) if kind == PieceKind::Text && last.kind == PieceKind::Text => {
                last.text.push_str(text);
            }
            _ => self.pieces.push(LabelPiece {
                text: text.to_owned(),
                kind,
            }),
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
    /// The local home, so a local pane in it is named `~`.
    // folder shows by name instead of `~`.
    pub(crate) home: Option<String>,
    /// Whether the panes run on this machine (the shell sets it from the
    /// active endpoint). Only then can a pane be at [`Self::home`].
    pub(crate) local: bool,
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
            local: true,
        }
    }

    #[cfg(test)]
    /// The tab's text. With no template this is the stock label.
    pub(super) fn label(&self, tab: &ClientShellTab, snapshot: &ClientShellSnapshot) -> String {
        self.pieces(tab, snapshot).text()
    }

    /// The full label as pieces.
    pub(crate) fn pieces(
        &self,
        tab: &ClientShellTab,
        snapshot: &ClientShellSnapshot,
    ) -> FittedLabel {
        let mut label = FittedLabel::default();
        let Some(template) = self.label.as_deref() else {
            let stock = if tab.zoomed {
                format!("{} Z", tab.label)
            } else {
                tab.label.clone()
            };
            label.push(&stock, PieceKind::Text);
            return label;
        };
        let zoom = if tab.zoomed {
            self.zoom_text.as_str()
        } else {
            ""
        };
        let number = tab.number.to_string();
        let home = self.home.as_deref().filter(|_| self.local);
        let (title, suffix) = tab_title_parts(tab, snapshot, home);
        let tokens: [(&str, &[(&str, PieceKind)]); 5] = [
            ("{number}", &[(&number, PieceKind::Text)]),
            ("{icon}", &[(self.icon(tab, snapshot), PieceKind::Text)]),
            (
                "{name}",
                &[(&title, PieceKind::Name), (&suffix, PieceKind::Text)],
            ),
            ("{zoom}", &[(zoom, PieceKind::Text)]),
            ("{status}", &[(status_mark(tab), PieceKind::Status)]),
        ];
        expand_template(template, &tokens, &mut label);
        if !template.contains("{zoom}") {
            label.push(zoom, PieceKind::Text);
        }
        label
    }

    /// The label shrunk to `max` cells: the name part loses cells and gains
    /// `…`; ` #n`, `{zoom}` and the rest always stay. `None` when even an
    /// empty name does not fit, or with no template (the stock label clips).
    pub(crate) fn fit_label(
        &self,
        tab: &ClientShellTab,
        snapshot: &ClientShellSnapshot,
        max: u16,
    ) -> Option<FittedLabel> {
        self.label.as_ref()?;
        let mut label = self.pieces(tab, snapshot);
        let width = label.width();
        if width <= max {
            return Some(label);
        }
        let name = label
            .pieces
            .iter_mut()
            .find(|piece| piece.kind == PieceKind::Name)?;
        let other = width - super::render::display_width(&name.text);
        let room = max.checked_sub(other)?.checked_sub(1)?;
        name.text = format!("{}…", truncate_to_width(&name.text, room));
        Some(label)
    }

    /// The `{status}` mark's style: blocked takes `tab_style.bell.bg`, working
    /// `tab_style.activity.fg` (stock red and yellow when unset), on the tab's
    /// own bg. A mark colour equal to that bg would vanish, so it keeps the
    /// tab's fg there.
    pub(super) fn mark_style(
        &self,
        tab: &ClientShellTab,
        style: Style,
        palette: &Palette,
    ) -> Style {
        let colour = match tab.agent_status {
            AgentStatus::Blocked => self.bell.bg.unwrap_or(palette.red),
            AgentStatus::Working => self.activity.fg.unwrap_or(palette.yellow),
            AgentStatus::Idle | AgentStatus::Done | AgentStatus::Unknown => return style,
        };
        if style.bg == Some(colour) {
            style
        } else {
            style.fg(colour)
        }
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
        let label = self.pieces(tab, snapshot).width();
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

/// The `{status}` cell: `!` blocked, `*` working, else a blank, whatever the
/// focus, so a status change never moves the title.
fn status_mark(tab: &ClientShellTab) -> &'static str {
    match tab.agent_status {
        AgentStatus::Blocked => "!",
        AgentStatus::Working => "*",
        AgentStatus::Idle | AgentStatus::Done | AgentStatus::Unknown => " ",
    }
}

#[cfg(test)]
/// The apollo-app tab title (dot-configs `apollo-tabs` `tabPills`): a renamed
/// tab keeps its name, any other tab shows its workspace's name; then ` #<n>`,
/// the tab's position in its workspace (the tab `prefix+<n>` selects).
pub(crate) fn tab_title(
    tab: &ClientShellTab,
    snapshot: &ClientShellSnapshot,
    home: Option<&str>,
) -> String {
    let (title, suffix) = tab_title_parts(tab, snapshot, home);
    title + &suffix
}

/// [`tab_title`] as the name and its ` #<n>` suffix.
fn tab_title_parts(
    tab: &ClientShellTab,
    snapshot: &ClientShellSnapshot,
    home: Option<&str>,
) -> (String, String) {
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
    let position = snapshot
        .tabs
        .iter()
        .filter(|other| other.workspace_id == tab.workspace_id)
        .position(|other| other.tab_id == tab.tab_id)
        .map_or(tab.number, |index| index + 1);
    (title, format!(" #{position}"))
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

/// The longest prefix of `text` that fits in `max` cells.
pub(crate) fn truncate_to_width(text: &str, max: u16) -> String {
    let mut width = 0u16;
    text.chars()
        .take_while(|c| {
            let cell = unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0) as u16;
            width = width.saturating_add(cell);
            width <= max
        })
        .collect()
}

/// Expands each token in one left-to-right pass into `out`, so a value that
/// contains a token is not expanded again.
fn expand_template(template: &str, tokens: &[(&str, &[(&str, PieceKind)])], out: &mut FittedLabel) {
    let mut rest = template;
    'scan: while let Some(next) = rest.chars().next() {
        for (token, pieces) in tokens {
            if let Some(after) = rest.strip_prefix(token) {
                for (text, kind) in pieces.iter() {
                    out.push(text, *kind);
                }
                rest = after;
                continue 'scan;
            }
        }
        out.push(&rest[..next.len_utf8()], PieceKind::Text);
        rest = &rest[next.len_utf8()..];
    }
}
