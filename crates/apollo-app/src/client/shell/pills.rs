//! Client-rendered tab bar pills from `[apollo.ui]` `tab_bar_left` and
//! `tab_bar_right`: session, datetime, text and zoom. A pill with any
//! fg, bg or bold set is styled and gets the tab caps; others keep the stock
//! status look. Nothing here needs a server change.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use time::format_description::OwnedFormatItem;

use super::render::{put_cells, put_segment};
use super::tab_look::{
    cell_width as display_width, clamp_cells, parse_ui_colour, truncate_to_width, TabAttention,
    TabLook, TabLookStyle, MAX_PART_CELLS,
};
use crate::app::state::Palette;
use crate::config::{ApolloPillConfig, ApolloPillKind, ApolloUiConfig};

const DEFAULT_DATETIME_FORMAT: &str = "%H:%M";
/// Largest pill `pad`; the config check warns past it.
const MAX_PAD: i64 = 16;
/// A time whose English names and numbers are among the widest; the clock
/// width also probes a year of dates (see [`widest_clock`]).
const WIDEST_TIME: (i32, time::Month, u8) = (2000, time::Month::September, 27);
/// Most cells a session name takes, like the dot-configs tmux bar
/// (`#{=19:session_name}`); a longer name ends in `…`.
pub(crate) const SESSION_MAX_CELLS: u16 = 19;
/// What the session pill reads while control mode lasts.
pub(crate) const CONTROL_MODE: &str = "Control Mode";

/// The colours of the tab row in control mode. The row is red whatever the
/// theme and the `[apollo.ui]` colours say; only the label and the active tab
/// have their own background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ControlLook {
    red: Color,
    /// Text on red, and the label's background.
    ink: Color,
    /// The active tab's background.
    light: Color,
}

impl ControlLook {
    pub(crate) fn new(palette: &Palette) -> Self {
        let red = palette.red;
        let ink = readable_on(red, &[palette.fill_foreground()], 4.5);
        let light = readable_on(ink, &[palette.text, palette.fill_foreground()], 7.0);
        Self { red, ink, light }
    }

    /// `palette` for what the row draws around the pills and tabs.
    pub(crate) fn bar_palette(self, palette: &Palette) -> Palette {
        Palette {
            panel_bg: self.red,
            surface0: self.red,
            overlay0: self.ink,
            overlay1: self.ink,
            text: self.ink,
            accent: self.red,
            accent_fg: Some(self.ink),
            ..palette.clone()
        }
    }

    pub(crate) fn row(self) -> Style {
        Style::default().fg(self.ink).bg(self.red)
    }

    pub(crate) fn label(self) -> Style {
        Style::default()
            .fg(self.red)
            .bg(self.ink)
            .add_modifier(Modifier::BOLD)
    }

    pub(crate) fn tab(self, focused: bool, attention: Option<TabAttention>) -> Style {
        if focused {
            return Style::default()
                .fg(self.ink)
                .bg(self.light)
                .add_modifier(Modifier::BOLD);
        }
        self.row().add_modifier(match attention {
            Some(TabAttention::Bell) => Modifier::BOLD | Modifier::UNDERLINED,
            Some(TabAttention::Activity) => Modifier::BOLD,
            None => Modifier::empty(),
        })
    }
}

/// The first of `wanted` with at least `ratio` contrast on `bg`, else black or
/// white, whichever reads better. A colour the terminal picks has no known
/// contrast: it counts as light.
fn readable_on(bg: Color, wanted: &[Color], ratio: f64) -> Color {
    let rgb = |colour| match colour {
        Color::Rgb(r, g, b) => Some(crate::terminal_theme::RgbColor { r, g, b }),
        Color::Black => Some(crate::terminal_theme::RgbColor { r: 0, g: 0, b: 0 }),
        _ => None,
    };
    let Some(bg) = rgb(bg) else {
        return Color::Black;
    };
    let contrast = |colour| rgb(colour).map_or(0.0, |colour| bg.contrast_ratio(colour));
    let (black, white) = (Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255));
    wanted
        .iter()
        .copied()
        .find(|colour| contrast(*colour) >= ratio)
        .unwrap_or(if contrast(black) >= contrast(white) {
            black
        } else {
            white
        })
}

/// One pill, parsed once at startup and on reload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pill {
    kind: ApolloPillKind,
    text: Option<String>,
    format: OwnedFormatItem,
    style: TabLookStyle,
    styled: bool,
    pad: usize,
    /// The widest text a datetime pill's format renders; 0 for other pills.
    clock_width: u16,
}

impl Pill {
    fn from_config(config: &ApolloPillConfig) -> Self {
        let format = config
            .format
            .as_deref()
            .and_then(|format| crate::config::parse_tab_bar_datetime_format(format).ok())
            .unwrap_or_else(default_format);
        let style = TabLookStyle {
            fg: config.fg.as_deref().and_then(parse_ui_colour),
            bg: config.bg.as_deref().and_then(parse_ui_colour),
            bold: config.bold,
        };
        let clock_width = if config.kind == ApolloPillKind::Datetime {
            widest_clock(&format)
        } else {
            0
        };
        Self {
            kind: config.kind,
            text: config
                .text
                .as_deref()
                .map(|text| clamp_cells(text, MAX_PART_CELLS, "apollo.ui pill text")),
            format,
            styled: style.fg.is_some() || style.bg.is_some() || style.bold.is_some(),
            style,
            pad: config.pad.clamp(0, MAX_PAD) as usize,
            clock_width,
        }
    }

    /// The stock look: zoom takes the stock zoom segment's bold accent; the
    /// rest take the plain status colours.
    fn stock_style(&self, palette: &Palette) -> Style {
        match self.kind {
            ApolloPillKind::Zoom => Style::default()
                .fg(palette.accent_foreground())
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD),
            ApolloPillKind::Session
            | ApolloPillKind::Prefix
            | ApolloPillKind::Datetime
            | ApolloPillKind::Text => Style::default().fg(palette.overlay1).bg(palette.panel_bg),
        }
    }
}

fn default_format() -> OwnedFormatItem {
    crate::config::parse_tab_bar_datetime_format(DEFAULT_DATETIME_FORMAT)
        .expect("the default datetime format parses")
}

/// Both sides of the tab bar. `right` is `Some` when apollo replaces the
/// server's `tab_bar_right` segments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PillBar {
    pub(crate) left: Vec<Pill>,
    pub(crate) right: Option<Vec<Pill>>,
}

impl PillBar {
    pub(crate) fn from_ui(ui: &ApolloUiConfig) -> Self {
        let parse = |pills: &[ApolloPillConfig]| pills.iter().map(Pill::from_config).collect();
        Self {
            left: parse(&ui.tab_bar_left),
            right: ui.tab_bar_right.as_deref().map(parse),
        }
    }

    fn pills(&self) -> impl Iterator<Item = &Pill> {
        self.left.iter().chain(self.right.iter().flatten())
    }

    /// Whether a clock is drawn, so the client redraws it each second.
    pub(crate) fn has_datetime(&self) -> bool {
        self.pills()
            .any(|pill| pill.kind == ApolloPillKind::Datetime)
    }

    /// The text of every clock pill at `now`; a change means a redraw.
    pub(crate) fn clock_text(&self, now: Option<time::PrimitiveDateTime>) -> String {
        self.pills()
            .filter(|pill| pill.kind == ApolloPillKind::Datetime)
            .filter_map(|pill| now.and_then(|now| datetime_text(pill, now)))
            .collect()
    }
}

/// What pills read at draw time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PillContext<'a> {
    pub(crate) session: &'a str,
    /// Most cells the session pill's text takes; less on a narrow tab bar.
    pub(crate) session_cells: u16,
    /// Control mode is on.
    pub(crate) prefix: bool,
    /// Esc leaves control mode now: no popup would take it first.
    pub(crate) hint: bool,
    pub(crate) now: Option<time::PrimitiveDateTime>,
    pub(crate) zoomed: bool,
}

impl<'a> PillContext<'a> {
    /// Every pill at its widest: zoomed, a clock. Sides reserve this, so a
    /// clock tick never moves the tabs. The session pill is the exception: it
    /// takes only the width of its text now, so the tabs follow control mode.
    pub(crate) fn widest(session: &'a str, session_cells: u16, prefix: bool) -> Self {
        let (year, month, day) = WIDEST_TIME;
        Self {
            session,
            session_cells,
            prefix,
            hint: true,
            now: time::Date::from_calendar_date(year, month, day)
                .and_then(|date| date.with_hms(23, 59, 59))
                .ok(),
            zoomed: true,
        }
    }
}

/// The session pill's name: the named session, else apollo's default name.
pub(crate) fn session_label(active: Option<String>) -> String {
    active.unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned())
}

/// The pill's text with its pad, or `None` when it is hidden now.
pub(crate) fn pill_text(pill: &Pill, ctx: &PillContext) -> Option<String> {
    let text = match pill.kind {
        ApolloPillKind::Session => {
            // The label is never cut: without room for it the pill is left out,
            // and the free space or the mode bar names the mode.
            if ctx.prefix {
                (ctx.session_cells >= display_width(CONTROL_MODE)).then(|| CONTROL_MODE.to_owned())
            } else {
                Some(shorten(ctx.session, ctx.session_cells))
            }
        }
        // The old label: the session pill and the red row show the mode now.
        ApolloPillKind::Prefix => None,
        ApolloPillKind::Zoom => ctx
            .zoomed
            .then(|| pill.text.clone().unwrap_or_else(|| "ZOOM".to_owned())),
        ApolloPillKind::Datetime => ctx.now.and_then(|now| datetime_text(pill, now)),
        ApolloPillKind::Text => pill.text.clone(),
    }
    .map(|text| text.chars().filter(|c| !c.is_control()).collect::<String>())
    .filter(|text| !text.is_empty())?;
    let pad = " ".repeat(pill.pad);
    Some(format!("{pad}{text}{pad}"))
}

/// `text` in at most `cells` cells: as is when it fits, else its first
/// `cells - 1` cells and `…`.
pub(crate) fn shorten(text: &str, cells: u16) -> String {
    // Both cuts stop after `cells`, so a huge name costs no more than a short one.
    let whole = truncate_to_width(text, cells);
    if whole.len() == text.len() {
        return whole;
    }
    format!("{}…", truncate_to_width(text, cells.saturating_sub(1)))
}

/// `now` in the pill's format, padded at the end to the format's widest text,
/// so the clock never changes width as it ticks.
fn datetime_text(pill: &Pill, now: time::PrimitiveDateTime) -> Option<String> {
    let mut text = now.format(&pill.format).ok()?;
    let short = pill.clock_width.saturating_sub(display_width(&text));
    text.extend(std::iter::repeat_n(' ', usize::from(short)));
    Some(text)
}

/// Probe times for clock widths: two years (1- and 2-digit `%-y`), every
/// month, days 1-7 (every weekday name) plus 10, 16, 28 and 31 (1- and
/// 2-digit days), and times that cover 1- and 2-digit hours on both clocks,
/// AM and PM, and 1- and 2-digit minutes and seconds. 2026-09-16 and
/// 2026-12-31 23:59 are in the set.
fn clock_probes() -> Vec<time::PrimitiveDateTime> {
    let times = [
        (0, 0, 0),
        (9, 9, 9),
        (10, 10, 10),
        (12, 59, 59),
        (13, 0, 0),
        (23, 59, 59),
    ];
    let mut probes = Vec::new();
    for year in [2005, 2026] {
        let mut month = time::Month::January;
        for _ in 0..12 {
            for day in [1, 2, 3, 4, 5, 6, 7, 10, 16, 28, 31] {
                let Ok(date) = time::Date::from_calendar_date(year, month, day) else {
                    continue;
                };
                probes.extend(times.iter().filter_map(|(hour, minute, second)| {
                    date.with_hms(*hour, *minute, *second).ok()
                }));
            }
            month = month.next();
        }
    }
    probes
}

/// The widest text `format` can render: each component's widest probe (see
/// [`clock_probes`]) plus its literals. Taking each part's own maximum is an
/// upper bound for every real date, even when no probe hits all at once.
fn widest_clock(format: &OwnedFormatItem) -> u16 {
    let probes = clock_probes();
    widest_item(format, &probes)
}

fn widest_item(item: &OwnedFormatItem, probes: &[time::PrimitiveDateTime]) -> u16 {
    match item {
        OwnedFormatItem::Compound(items) => items.iter().fold(0u16, |width, item| {
            width.saturating_add(widest_item(item, probes))
        }),
        OwnedFormatItem::StringLiteral(text) => display_width(text),
        _ => probes
            .iter()
            .filter_map(|probe| probe.format(item).ok())
            .map(|text| display_width(&text))
            .max()
            .unwrap_or(0),
    }
}

/// A shown pill's place in its row.
struct Slot {
    text: String,
    width: u16,
}

fn slot(pill: &Pill, ctx: &PillContext, caps: Option<&[String; 2]>) -> Option<Slot> {
    let text = pill_text(pill, ctx)?;
    let width = pill_width(pill, &text, caps);
    Some(Slot { text, width })
}

fn pill_width(pill: &Pill, text: &str, caps: Option<&[String; 2]>) -> u16 {
    let caps = match caps {
        Some([left, right]) if pill.styled => {
            display_width(left).saturating_add(display_width(right))
        }
        _ => 0,
    };
    display_width(text).saturating_add(caps)
}

/// Cells the pills take: caps on styled pills and `separator` between.
pub(crate) fn pills_width(
    pills: &[Pill],
    ctx: &PillContext,
    caps: Option<&[String; 2]>,
    separator: &str,
) -> u16 {
    let (count, width) = pills
        .iter()
        .filter_map(|pill| slot(pill, ctx, caps))
        .fold((0u16, 0u16), |(count, sum), slot| {
            (count.saturating_add(1), sum.saturating_add(slot.width))
        });
    width.saturating_add(display_width(separator).saturating_mul(count.saturating_sub(1)))
}

/// What a pill row drew.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PillLayout {
    pub(crate) width: u16,
    /// The drawn cells of the first pill that shows control mode, caps
    /// included; empty when there is none.
    pub(crate) prefix_rect: Rect,
}

/// Draws the pills from `x`, clipped to `width` cells. In control mode every
/// pill takes the row's colours, and the session pill is the label.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_pills(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    pills: &[Pill],
    ctx: &PillContext,
    caps: Option<&[String; 2]>,
    separator: &str,
    palette: &Palette,
) -> PillLayout {
    let right = x.saturating_add(width);
    let control = ctx.prefix.then(|| ControlLook::new(palette));
    let bar_palette = control.map(|control| control.bar_palette(palette));
    let palette = bar_palette.as_ref().unwrap_or(palette);
    let mut layout = PillLayout::default();
    let mut cursor = x;
    let mut first = true;
    for (pill, slot) in pills
        .iter()
        .filter_map(|pill| slot(pill, ctx, caps).map(|slot| (pill, slot)))
    {
        if !std::mem::take(&mut first) {
            cursor = put_segment(
                buffer,
                cursor,
                y,
                right,
                separator,
                Style::default().fg(palette.overlay0).bg(palette.panel_bg),
            );
        }
        let text = slot.text;
        let start = cursor;
        let mut style = pill.style.over(pill.stock_style(palette));
        let label = control.filter(|_| pill.kind == ApolloPillKind::Session);
        if let Some(label) = label {
            style = label.label();
        } else if let Some(control) = control {
            // Bold stays; a configured colour would leave a patch on the row.
            style = style.patch(control.row());
        }
        let cap_style = TabLook::cap_style(style, palette);
        let caps = caps.filter(|_| pill.styled);
        if let Some([left, _]) = caps {
            cursor = put_segment(buffer, cursor, y, right, left, cap_style);
        }
        cursor = put_cells(buffer, cursor, y, right, &text, style);
        if let Some([_, right_cap]) = caps {
            cursor = put_segment(buffer, cursor, y, right, right_cap, cap_style);
        }
        let drawn = cursor - start;
        // A cut label says too little; the mode bar takes over.
        let shows_mode = label.is_some() && text.contains(CONTROL_MODE) && drawn == slot.width;
        if shows_mode && layout.prefix_rect.is_empty() {
            layout.prefix_rect = Rect::new(start, y, drawn, 1);
        }
    }
    layout.width = cursor.saturating_sub(x);
    layout
}

#[cfg(test)]
mod tests {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Modifier};

    use super::*;
    use crate::config::{ApolloPillConfig, ApolloPillKind, ApolloUiConfig, Config};

    fn pill(kind: ApolloPillKind) -> ApolloPillConfig {
        ApolloPillConfig {
            kind,
            text: None,
            format: None,
            fg: None,
            bg: None,
            bold: None,
            pad: 0,
        }
    }

    fn parsed(config: ApolloPillConfig) -> Pill {
        let ui = ApolloUiConfig {
            tab_bar_left: vec![config],
            ..ApolloUiConfig::default()
        };
        PillBar::from_ui(&ui).left.remove(0)
    }

    fn at(hour: u8, minute: u8) -> time::PrimitiveDateTime {
        time::Date::from_calendar_date(2026, time::Month::December, 1)
            .unwrap()
            .with_hms(hour, minute, 7)
            .unwrap()
    }

    fn ctx(prefix: bool) -> PillContext<'static> {
        PillContext {
            session: "apollo",
            session_cells: SESSION_MAX_CELLS,
            prefix,
            hint: true,
            now: Some(at(9, 5)),
            zoomed: false,
        }
    }

    fn palette() -> crate::app::state::Palette {
        super::super::ClientShellConfig::from_config(&Config::default()).palette
    }

    fn caps() -> [String; 2] {
        ["<".into(), ">".into()]
    }

    #[test]
    fn pills_old_prefix_label_is_never_drawn() {
        let prefix = parsed(ApolloPillConfig {
            text: Some("PREFIX".into()),
            ..pill(ApolloPillKind::Prefix)
        });
        for on in [false, true] {
            assert_eq!(pill_text(&prefix, &ctx(on)), None);
            assert_eq!(pills_width(std::slice::from_ref(&prefix), &ctx(on), Some(&caps()), " "), 0);
        }
    }

    #[test]
    fn control_look_is_readable_in_every_theme() {
        let rgb = |colour| match colour {
            Color::Rgb(r, g, b) => crate::terminal_theme::RgbColor { r, g, b },
            other => panic!("{other:?}"),
        };
        for name in crate::config::THEME_NAMES {
            let palette = Palette::from_name(name).unwrap();
            let look = ControlLook::new(&palette);
            if !matches!(palette.red, Color::Rgb(..)) {
                assert_eq!(look.ink, Color::Black, "{name}: dark text on the terminal's red");
                assert_ne!(look.light, look.ink, "{name}");
                continue;
            }
            let contrast = |a, b| rgb(a).contrast_ratio(rgb(b));
            assert!(contrast(look.ink, look.red) >= 4.5, "{name}: text on red");
            assert!(contrast(look.ink, look.light) >= 7.0, "{name}: the active tab");
        }
    }

    #[test]
    fn pills_session_name_or_default() {
        assert_eq!(session_label(None), "default");
        assert_eq!(session_label(Some("apollo".into())), "apollo");
        let session = parsed(pill(ApolloPillKind::Session));
        assert_eq!(pill_text(&session, &ctx(false)).as_deref(), Some("apollo"));
    }

    #[test]
    fn pills_pad_two_adds_four_columns() {
        let plain = parsed(pill(ApolloPillKind::Session));
        let padded = parsed(ApolloPillConfig {
            pad: 2,
            ..pill(ApolloPillKind::Session)
        });
        assert_eq!(
            pill_text(&padded, &ctx(false)).as_deref(),
            Some("  apollo  ")
        );
        let width = |pill: Pill| pills_width(&[pill], &ctx(false), None, " ");
        assert_eq!(width(padded), width(plain) + 4);
    }

    #[test]
    fn pills_pad_is_clamped_to_0_through_16() {
        for (pad, spaces) in [(-3, 0), (0, 0), (16, 16), (17, 16), (65_536, 16)] {
            let pill = parsed(ApolloPillConfig {
                text: Some("x".into()),
                pad,
                ..pill(ApolloPillKind::Text)
            });
            let text = pill_text(&pill, &ctx(false)).unwrap();
            assert_eq!(text.len(), 1 + 2 * spaces, "pad {pad}");
        }
    }

    #[test]
    fn pills_datetime_defaults_and_bad_format_falls_back() {
        let default = parsed(pill(ApolloPillKind::Datetime));
        assert_eq!(pill_text(&default, &ctx(false)).as_deref(), Some("09:05"));
        let custom = parsed(ApolloPillConfig {
            format: Some("%H:%M:%S".into()),
            ..pill(ApolloPillKind::Datetime)
        });
        assert_eq!(pill_text(&custom, &ctx(false)).as_deref(), Some("09:05:07"));
        for bad in ["", "%Q"] {
            let pill = parsed(ApolloPillConfig {
                format: Some(bad.into()),
                ..pill(ApolloPillKind::Datetime)
            });
            assert_eq!(
                pill_text(&pill, &ctx(false)).as_deref(),
                Some("09:05"),
                "{bad:?}"
            );
        }
        let no_clock = PillContext {
            now: None,
            ..ctx(false)
        };
        assert_eq!(
            pill_text(&default, &no_clock),
            None,
            "no local time: hidden"
        );
    }

    #[test]
    fn pills_text_and_zoom() {
        let text = parsed(ApolloPillConfig {
            text: Some("a\u{7}b".into()),
            ..pill(ApolloPillKind::Text)
        });
        assert_eq!(pill_text(&text, &ctx(false)).as_deref(), Some("ab"));
        assert_eq!(
            pill_text(&parsed(pill(ApolloPillKind::Text)), &ctx(false)),
            None
        );
        let zoom = parsed(pill(ApolloPillKind::Zoom));
        assert_eq!(pill_text(&zoom, &ctx(false)), None);
        let zoomed = PillContext {
            zoomed: true,
            ..ctx(false)
        };
        assert_eq!(pill_text(&zoom, &zoomed).as_deref(), Some("ZOOM"));
    }

    fn draw(pills: &[Pill], ctx: &PillContext, width: u16) -> (Buffer, PillLayout) {
        let mut buffer = Buffer::empty(Rect::new(0, 0, width, 1));
        let layout = render_pills(
            &mut buffer,
            0,
            0,
            width,
            pills,
            ctx,
            Some(&caps()),
            " ",
            &palette(),
        );
        (buffer, layout)
    }

    fn row(buffer: &Buffer) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, 0)].symbol().to_owned())
            .collect()
    }

    #[test]
    fn pills_styled_pill_has_caps_unstyled_has_none() {
        let styled = parsed(ApolloPillConfig {
            pad: 1,
            fg: Some("#141617".into()),
            bg: Some("#fabd2f".into()),
            bold: Some(true),
            ..pill(ApolloPillKind::Session)
        });
        let plain = parsed(ApolloPillConfig {
            text: Some("t".into()),
            ..pill(ApolloPillKind::Text)
        });
        let (buffer, layout) = draw(&[styled, plain], &ctx(false), 20);
        assert_eq!(row(&buffer), "< apollo > t        ");
        assert_eq!(layout.width, 12);
        let palette = palette();
        let yellow = Color::Rgb(0xfa, 0xbd, 0x2f);
        for x in [0, 9] {
            let cap = &buffer[(x, 0)];
            assert_eq!((cap.fg, cap.bg), (yellow, palette.panel_bg), "cap at {x}");
        }
        for x in 1..9 {
            let cell = &buffer[(x, 0)];
            assert_eq!(
                (cell.fg, cell.bg, cell.modifier),
                (Color::Rgb(0x14, 0x16, 0x17), yellow, Modifier::BOLD),
                "pad and text share the pill style at {x}"
            );
        }
        let t = &buffer[(11, 0)];
        assert_eq!(
            (t.fg, t.bg),
            (palette.overlay1, palette.panel_bg),
            "unstyled: stock"
        );
        assert_eq!(layout.prefix_rect, Rect::default());
    }

    #[test]
    fn pills_bold_false_drops_the_zoom_bold() {
        let zoom = parsed(ApolloPillConfig {
            bold: Some(false),
            ..pill(ApolloPillKind::Zoom)
        });
        let zoomed = PillContext {
            zoomed: true,
            ..ctx(false)
        };
        let (buffer, _) = draw(&[zoom], &zoomed, 6);
        assert_eq!(
            row(&buffer),
            "<ZOOM>",
            "bold alone is styled, so it gets caps"
        );
        assert!(!buffer[(1, 0)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn pills_prefix_rect_is_the_whole_label() {
        let session = parsed(ApolloPillConfig {
            fg: Some("#d5c4a1".into()),
            ..pill(ApolloPillKind::Session)
        });
        let clock = parsed(ApolloPillConfig {
            pad: 1,
            ..pill(ApolloPillKind::Datetime)
        });
        let pills = [session, clock];
        let (buffer, layout) = draw(&pills, &ctx(true), 24);
        assert_eq!(row(&buffer), "<Control Mode>  09:05   ");
        assert_eq!(layout.prefix_rect, Rect::new(0, 0, 14, 1));
        let (_, off) = draw(&pills, &ctx(false), 24);
        assert_eq!(off.prefix_rect, Rect::default());
        let (_, clipped) = draw(&pills, &ctx(true), 13);
        assert_eq!(clipped.prefix_rect, Rect::default(), "a cut label does not count");
    }

    #[test]
    fn pills_clock_reserves_the_widest_rendering_of_its_format() {
        let pill = parsed(ApolloPillConfig {
            format: Some("%-m/%d".into()),
            ..pill(ApolloPillKind::Datetime)
        });
        let on = |month, day| PillContext {
            now: Some(
                time::Date::from_calendar_date(2026, month, day)
                    .unwrap()
                    .with_hms(9, 5, 0)
                    .unwrap(),
            ),
            ..ctx(false)
        };
        let december = on(time::Month::December, 2);
        assert_eq!(pill_text(&pill, &december).as_deref(), Some("12/02"));
        let widest = pills_width(
            std::slice::from_ref(&pill),
            &PillContext::widest("apollo", SESSION_MAX_CELLS, true),
            None,
            " ",
        );
        assert_eq!(widest, 5, "the reservation fits December");
        assert_eq!(
            pill_text(&pill, &on(time::Month::September, 9)).as_deref(),
            Some("9/09 "),
            "a shorter date keeps the reserved width"
        );
        let (buffer, _) = draw(std::slice::from_ref(&pill), &december, widest);
        assert_eq!(row(&buffer), "12/02", "drawn in full");
    }

    #[test]
    fn pills_clock_probes_every_name_and_digit_width() {
        let clock = parsed(ApolloPillConfig {
            format: Some("%A %B %-d %-y".into()),
            ..pill(ApolloPillKind::Datetime)
        });
        let now = time::Date::from_calendar_date(2026, time::Month::September, 16)
            .unwrap()
            .with_hms(23, 59, 0)
            .unwrap();
        let shown = pill_text(
            &clock,
            &PillContext {
                now: Some(now),
                ..ctx(false)
            },
        )
        .unwrap();
        assert_eq!(shown.trim_end(), "Wednesday September 16 26");
        let widest = pills_width(
            std::slice::from_ref(&clock),
            &PillContext::widest("apollo", SESSION_MAX_CELLS, true),
            None,
            " ",
        );
        assert!(widest >= 25, "reserved {widest}");
        let (buffer, _) = draw(
            std::slice::from_ref(&clock),
            &PillContext {
                now: Some(now),
                ..ctx(false)
            },
            widest,
        );
        assert!(row(&buffer).contains(" 16 26"), "{:?}", row(&buffer));
        for format in ["%-I:%M %p", "%-m/%-d %-H", "%a %b %e"] {
            let probe = parsed(ApolloPillConfig {
                format: Some(format.into()),
                ..pill(ApolloPillKind::Datetime)
            });
            let reserved = pills_width(
                std::slice::from_ref(&probe),
                &PillContext::widest("apollo", SESSION_MAX_CELLS, true),
                None,
                " ",
            );
            for (month, day, hour) in [
                (time::Month::December, 31, 23),
                (time::Month::September, 16, 10),
                (time::Month::May, 3, 0),
            ] {
                let now = time::Date::from_calendar_date(2026, month, day)
                    .unwrap()
                    .with_hms(hour, 59, 0)
                    .unwrap();
                let text = pill_text(
                    &probe,
                    &PillContext {
                        now: Some(now),
                        ..ctx(false)
                    },
                )
                .unwrap();
                assert!(
                    display_width(text.trim_end()) <= reserved,
                    "{format}: {text:?}"
                );
            }
        }
    }

    #[test]
    fn pills_bar_knows_its_clock() {
        let config =
            crate::config::config_with_apollo_for_test(super::super::tests::DOT_CONFIGS_APOLLO);
        let bar = PillBar::from_ui(&config.apollo.ui);
        assert!(bar.has_datetime());
        assert_eq!(bar.clock_text(Some(at(9, 5))), "09:05");
        assert_eq!(PillBar::from_ui(&ApolloUiConfig::default()).has_datetime(), crate::brand::IS_APOLLO);
        assert_eq!(
            PillBar::from_ui(&ApolloUiConfig::default()).clock_text(Some(at(9, 5))),
            if crate::brand::IS_APOLLO { "09:05" } else { "" }
        );
    }
}
