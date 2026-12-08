//! Client-side tab look read from `[apollo.ui]`: label template, icons,
//! per-state colours, caps and separator. Apollo names each tab from its own pane.
//!
//! Template tokens: `{number}` (the tab's stable number), `{icon}`, `{name}`
//! (the apollo-app tab title, see [`tab_title`]), `{zoom}` and the opt-in
//! `{status}` (one cell: `!` blocked, `*` working, else blank). A zoomed tab
//! whose template has no `{zoom}` gets the zoom text at the end.
//!
//! A companion can supply per-tab focus. Older servers still work, without guessing split focus.

use std::collections::BTreeMap;

use ratatui::style::{Color, Modifier, Style};

use crate::api::schema::AgentStatus;
use crate::app::state::Palette;
use crate::config::{ApolloTabStyle, ApolloUiConfig};
use crate::protocol::{ClientShellAgent, ClientShellPane, ClientShellSnapshot, ClientShellTab};

const ICON_FALLBACK_KEY: &str = "default";

/// Most cells a cap, separator, zoom text, icon or pill text takes.
pub(crate) const MAX_PART_CELLS: u16 = 64;
/// Most cells a label template takes.
const MAX_TEMPLATE_CELLS: u16 = 256;

/// Cells `text` takes when apollo draws it ([`super::render::put_cells`]):
/// the sum over its graphemes, with a control grapheme as one space.
pub(crate) fn cell_width(text: &str) -> u16 {
    use unicode_segmentation::UnicodeSegmentation;
    text.graphemes(true).fold(0u16, |width, grapheme| {
        width.saturating_add(grapheme_cells(grapheme))
    })
}

/// Cells one grapheme takes in apollo's drawer: a control grapheme (a TAB)
/// draws as one space.
fn grapheme_cells(grapheme: &str) -> u16 {
    if grapheme.contains(char::is_control) {
        1
    } else {
        grapheme_width(grapheme)
    }
}

fn grapheme_width(grapheme: &str) -> u16 {
    u16::try_from(unicode_width::UnicodeWidthStr::width(grapheme)).unwrap_or(u16::MAX)
}

/// `text` cut to `max` cells (and a sane byte length), with a warning when
/// it was longer; `key` names the config key.
pub(crate) fn clamp_cells(text: &str, max: u16, key: &str) -> String {
    let max_bytes = usize::from(max).saturating_mul(16);
    if cell_width(text) <= max && text.len() <= max_bytes {
        return text.to_owned();
    }
    tracing::warn!(key, max, "[apollo.ui] value is too wide; truncated");
    let mut clamped = truncate_to_width(text, max);
    if clamped.len() > max_bytes {
        let mut end = max_bytes;
        while !clamped.is_char_boundary(end) {
            end -= 1;
        }
        clamped.truncate(end);
    }
    clamped
}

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
            width.saturating_add(cell_width(&piece.text))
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
    pub(super) titles: Option<std::sync::Arc<TabTitles>>,
}

impl Default for TabLook {
    fn default() -> Self {
        Self::from_ui(&ApolloUiConfig::default())
    }
}

impl TabLook {
    pub(crate) fn from_ui(ui: &ApolloUiConfig) -> Self {
        let part = |text: &str, key: &str| clamp_cells(text, MAX_PART_CELLS, key);
        Self {
            label: ui
                .tab_label
                .as_deref()
                .map(|label| clamp_cells(label, MAX_TEMPLATE_CELLS, "apollo.ui.tab_label")),
            zoom_text: part(&ui.tab_zoom_text, "apollo.ui.tab_zoom_text"),
            icons: ui
                .tab_icons
                .iter()
                .map(|(agent, icon)| (agent.clone(), part(icon, "apollo.ui.tab_icons")))
                .collect(),
            active: TabLookStyle::from_config(&ui.tab_style.active),
            inactive: TabLookStyle::from_config(&ui.tab_style.inactive),
            activity: TabLookStyle::from_config(&ui.tab_style.activity),
            bell: TabLookStyle::from_config(&ui.tab_style.bell),
            caps: ui.tab_caps.as_ref().map(|[left, right]| {
                [
                    part(left, "apollo.ui.tab_caps"),
                    part(right, "apollo.ui.tab_caps"),
                ]
            }),
            separator: part(&ui.tab_separator, "apollo.ui.tab_separator"),
            new_tab_button: ui.tab_bar_new_tab_button,
            home: local_home(),
            local: true,
            titles: None,
        }
    }

    #[cfg(test)]
    /// The tab's text. With no template this is the stock label.
    pub(super) fn label(&self, tab: &ClientShellTab, snapshot: &ClientShellSnapshot) -> String {
        self.pieces(tab, snapshot).text()
    }

    pub(super) fn for_client(ui: &ApolloUiConfig, apollo: bool) -> Self {
        let mut look = Self::from_ui(ui);
        if apollo && look.label.is_none() {
            look.label = Some(" {name}{zoom} ".into());
        }
        look
    }

    /// The full label as pieces.
    pub(crate) fn pieces(
        &self,
        tab: &ClientShellTab,
        snapshot: &ClientShellSnapshot,
    ) -> FittedLabel {
        self.pieces_using(tab, snapshot, self.titles.as_deref())
    }

    fn pieces_using(
        &self,
        tab: &ClientShellTab,
        snapshot: &ClientShellSnapshot,
        titles: Option<&TabTitles>,
    ) -> FittedLabel {
        let mut label = FittedLabel::default();
        let Some(template) = self.label.as_deref() else {
            label.push(&stock_label(tab), PieceKind::Text);
            return label;
        };
        let zoom = if tab.zoomed {
            self.zoom_text.as_str()
        } else {
            ""
        };
        let number = tab.number.to_string();
        let home = self.home.as_deref().filter(|_| self.local);
        let cached = titles.and_then(|titles| titles.names.get(&tab.tab_id));
        let (title, suffix) = match cached {
            Some(t) => t.parts(home),
            None if titles.is_none() => tab_title_parts(tab, snapshot, home),
            None => ("Tab".into(), format!(" #{}", tab.number)),
        };
        let tokens: [(&str, &[(&str, PieceKind)]); 5] = [
            ("{number}", &[(&number, PieceKind::Text)]),
            (
                "{icon}",
                &[(self.icon(tab, snapshot, cached), PieceKind::Text)],
            ),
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
        // The other pieces' width, summed on their own: `width` saturates at
        // u16::MAX for a huge name, which would reserve nothing for ` #n`.
        let other = label
            .pieces
            .iter()
            .filter(|piece| piece.kind != PieceKind::Name)
            .fold(0u16, |sum, piece| {
                sum.saturating_add(cell_width(&piece.text))
            });
        let room = max.checked_sub(other)?.checked_sub(1)?;
        let name = label
            .pieces
            .iter_mut()
            .find(|piece| piece.kind == PieceKind::Name)?;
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
    fn icon(
        &self,
        tab: &ClientShellTab,
        snapshot: &ClientShellSnapshot,
        cached: Option<&TabTitle>,
    ) -> &str {
        let kind = match cached {
            Some(title) => title.icon_kind.as_deref(),
            None => tab_agent(tab, snapshot).and_then(|a| a.agent.as_deref()),
        };
        kind.and_then(|agent| self.icons.get(agent))
            .or_else(|| self.icons.get(ICON_FALLBACK_KEY))
            .map_or("", String::as_str)
    }

    /// Cells the tab takes, caps included. A template label takes exactly its
    /// display width (at least one cell); the stock label keeps its padding.
    pub(super) fn width(&self, tab: &ClientShellTab, snapshot: &ClientShellSnapshot) -> u16 {
        self.width_using(tab, snapshot, self.titles.as_deref())
    }
    pub(super) fn width_using(
        &self,
        tab: &ClientShellTab,
        snapshot: &ClientShellSnapshot,
        titles: Option<&TabTitles>,
    ) -> u16 {
        let body = if self.label.is_some() {
            self.pieces_using(tab, snapshot, titles).width().max(1)
        } else {
            // The v0.9.5 width, measured as upstream measures it.
            super::render::display_width(&stock_label(tab))
                .saturating_add(4)
                .max(super::MIN_TAB_WIDTH)
        };
        let (left, right) = self.cap_widths();
        body.saturating_add(left).saturating_add(right)
    }

    /// Display widths of the left and right caps; zero without caps.
    pub(super) fn cap_widths(&self) -> (u16, u16) {
        self.caps.as_ref().map_or((0, 0), |[left, right]| {
            (cell_width(left), cell_width(right))
        })
    }

    /// Whether the tabs take an apollo shape (a template or caps). Colours
    /// alone keep the stock geometry and drawing path.
    pub(super) fn shaped(&self) -> bool {
        self.label.is_some() || self.caps.is_some()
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
        // Shaped tabs are Apollo-only. Leave the unconfigured v0.9.5 style intact.
        let inactive = if self.shaped() {
            stock.fg(palette.teal)
        } else {
            stock
        };
        let style = self.inactive.over(inactive);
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

/// The v0.9.5 tab label.
pub(super) fn stock_label(tab: &ClientShellTab) -> String {
    if tab.zoomed {
        format!("{} Z", tab.label)
    } else {
        tab.label.clone()
    }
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
/// The automatic title on a legacy snapshot without per-tab focus metadata.
pub(crate) fn tab_title(
    tab: &ClientShellTab,
    snapshot: &ClientShellSnapshot,
    home: Option<&str>,
) -> String {
    let (title, suffix) = tab_title_parts(tab, snapshot, home);
    title + &suffix
}

/// Cache the presentation inputs when a snapshot changes, not once per tab per paint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TabTitles {
    names: BTreeMap<String, TabTitle>,
    /// From the same displayed snapshot as the names, not an unpresented cached frame.
    pub(super) hostname: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TabTitle {
    icon_kind: Option<String>,
    value: String,
    folder: bool,
    position: usize,
}

impl TabTitle {
    fn parts(&self, home: Option<&str>) -> (String, String) {
        let title = if self.folder {
            folder_name(&self.value, home).unwrap_or_else(|| "Tab".into())
        } else {
            self.value.clone()
        };
        (title, format!(" #{}", self.position))
    }
}

impl TabTitles {
    pub(super) fn project(
        s: &ClientShellSnapshot,
        facts: Option<&crate::protocol::endpoint::SessionFacts>,
    ) -> Self {
        use std::collections::HashMap;
        let mut panes = HashMap::<(&str, &str), Vec<&ClientShellPane>>::new();
        for p in &s.panes {
            panes
                .entry((&p.workspace_id, &p.tab_id))
                .or_default()
                .push(p);
        }
        let mut agents = HashMap::new();
        for a in &s.agents {
            // Duplicate records are ambiguous even if only one has a name.
            agents
                .entry((
                    a.workspace_id.as_str(),
                    a.tab_id.as_str(),
                    a.pane_id.as_str(),
                ))
                .and_modify(|v| *v = None)
                .or_insert(Some(a));
        }
        let starts: HashMap<_, _> = s
            .workspaces
            .iter()
            .map(|w| (w.workspace_id.as_str(), w.new_workspace_cwd.as_str()))
            .collect();
        let mut positions = HashMap::new();
        let mut names = BTreeMap::new();
        for t in &s.tabs {
            let ws = t.workspace_id.as_str();
            let id = t.tab_id.as_str();
            let pos = positions.entry(ws).or_insert(0);
            *pos += 1;
            let pp = panes.get(&(ws, id)).map(Vec::as_slice).unwrap_or_default();
            let reported = facts.and_then(|f| f.tab_focus.get(id)).map(String::as_str);
            let focused = if let Some(pid) = reported {
                let mut hits = pp.iter().copied().filter(|p| p.pane_id == pid);
                hits.next().filter(|_| hits.next().is_none())
            } else {
                let mut hits = pp.iter().copied().filter(|p| p.focused);
                match (hits.next(), hits.next()) {
                    (Some(p), None) => Some(p),
                    (None, None) if pp.len() == 1 => Some(pp[0]),
                    _ => None,
                }
            };
            let agent_of =
                |p: &ClientShellPane| agents.get(&(ws, id, p.pane_id.as_str())).copied().flatten();
            let active_agent = focused.and_then(agent_of);
            let alias = active_agent
                .and_then(|a| a.name.as_deref())
                .filter(|n| !n.trim().is_empty());
            // Legacy servers don't identify the focused split of an inactive tab.
            // Only the icon keeps the historical first-agent fallback in that case.
            let icon_agent = if reported.is_none() && focused.is_none() {
                pp.iter().find_map(|p| agent_of(p))
            } else {
                active_agent
            };
            let (value, folder) = if t.custom_label {
                (t.label.as_str(), false)
            } else if let Some(name) = alias {
                (name, false)
            } else {
                let cwd = focused
                    .and_then(|p| p.cwd.as_deref())
                    .filter(|v| !v.is_empty())
                    .or_else(|| {
                        pp.iter()
                            .filter_map(|p| p.cwd.as_deref())
                            .find(|v| !v.is_empty())
                    })
                    .or_else(|| starts.get(ws).copied().filter(|v| !v.is_empty()));
                cwd.map_or(("Tab", false), |cwd| (cwd, true))
            };
            names.insert(
                t.tab_id.clone(),
                TabTitle {
                    icon_kind: icon_agent.and_then(|a| a.agent.clone()),
                    value: value.into(),
                    folder,
                    position: *pos,
                },
            );
        }
        Self {
            names,
            hostname: facts.and_then(|f| f.hostname.clone()),
        }
    }
}

fn tab_title_parts(
    tab: &ClientShellTab,
    s: &ClientShellSnapshot,
    home: Option<&str>,
) -> (String, String) {
    TabTitles::project(s, None)
        .names
        .get(&tab.tab_id)
        .map(|t| t.parts(home))
        .unwrap_or_else(|| {
            (
                if tab.custom_label {
                    tab.label.clone()
                } else {
                    "Tab".into()
                },
                format!(" #{}", tab.number),
            )
        })
}

/// Whether `path` is Windows-shaped: a drive letter (`C:`) or a UNC
/// prefix (`\\`). Only those split on `\`.
fn windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with("\\\\")
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
}

/// The last folder of a path, `~` at home (any case on a Windows path), `/`
/// for the POSIX root; `None` for an empty path. POSIX paths split on `/`
/// only, so `a\b` is one folder name there.
pub(crate) fn folder_name(cwd: &str, home: Option<&str>) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    let windows = windows_path(cwd);
    let separators: &[char] = if windows { &['/', '\\'] } else { &['/'] };
    let trim = |value: &str| {
        let trimmed = value.trim_end_matches(separators);
        if trimmed.is_empty() && !value.is_empty() && !windows {
            "/".to_owned()
        } else {
            trimmed.to_owned()
        }
    };
    let path = trim(cwd);
    if path.is_empty() {
        return None;
    }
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
    if path == "/" {
        return Some(path);
    }
    path.rsplit(separators)
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The longest prefix of `text` that fits in `max` cells, cut between
/// graphemes and measured as the drawer measures them (see [`cell_width`]).
pub(crate) fn truncate_to_width(text: &str, max: u16) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let mut width = 0u16;
    let mut out = String::new();
    for grapheme in text.graphemes(true) {
        let cells = grapheme_cells(grapheme);
        if width.saturating_add(cells) > max {
            break;
        }
        width = width.saturating_add(cells);
        out.push_str(grapheme);
    }
    out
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
