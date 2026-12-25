//! apollo tab look: label template, U3 tab titles, caps and styles. Reads only
//! stock apollo 0.9.5 wire fields.

use super::*;

use ratatui::style::Color;

use super::super::tab_look::{folder_name, tab_title, TabAttention, TabLook, TabLookStyle};

/// The config dot-configs generates (install.sh `apollo_tui_generate`).
pub(super) fn dot_configs_config() -> Config {
    crate::config::config_with_apollo_for_test(super::DOT_CONFIGS_APOLLO)
}

/// Explicit unstyled inputs for layout/fallback tests, independent of shipped defaults.
pub(super) fn unstyled_tab_look() -> TabLook {
    TabLook {
        label: None,
        zoom_text: " ZOOM".into(),
        icons: Default::default(),
        active: TabLookStyle::default(),
        inactive: TabLookStyle::default(),
        activity: TabLookStyle::default(),
        bell: TabLookStyle::default(),
        caps: None,
        separator: " ".into(),
        new_tab_button: true,
        home: None,
        local: true,
        titles: None,
    }
}

/// Geometry tests opt out of default pills and keep the original available tab width.
fn layout_config() -> Config {
    let mut config = Config::default();
    config.ui.sidebar_start_collapsed = false;
    config.ui.tab_bar_position = TabBarPositionConfig::Top;
    config.apollo.ui.tab_bar_left.clear();
    config.apollo.ui.tab_bar_right = None;
    config
}

fn palette() -> Palette {
    ClientShellConfig::from_config(&Config::default()).palette
}

fn tab(number: usize, label: &str) -> ClientShellTab {
    ClientShellTab {
        tab_id: format!("tab_{number}"),
        workspace_id: "ws_1".into(),
        number,
        label: label.into(),
        custom_label: false,
        zoomed: false,
        focused: false,
        agent_status: AgentStatus::Idle,
    }
}

fn pane(pane_id: &str, tab_id: &str, cwd: Option<&str>, focused: bool) -> ClientShellPane {
    ClientShellPane {
        pane_id: pane_id.into(),
        workspace_id: "ws_1".into(),
        tab_id: tab_id.into(),
        label: None,
        cwd: cwd.map(str::to_owned),
        foreground_cwd: cwd.map(str::to_owned),
        focused,
        right_click_passthrough: false,
    }
}

/// dot-configs `test/fixtures/tabs.js` `tabSpace(n)` + `tabPanes()`: the
/// workspace "dot-configs" is not renamed, tab 2 is renamed "fix login", tab
/// 1 is active, and every pane is in `/w`. Tabs past 3 have no panes.
fn tab_space(count: usize) -> ClientShellSnapshot {
    let mut projected = snapshot();
    projected.workspaces[0].label = "dot-configs".into();
    projected.tabs = (1..=count)
        .map(|number| ClientShellTab {
            custom_label: number == 2,
            focused: number == 1,
            ..tab(number, if number == 2 { "fix login" } else { "" })
        })
        .map(|tab| ClientShellTab {
            label: if tab.custom_label {
                tab.label
            } else {
                tab.number.to_string()
            },
            ..tab
        })
        .collect();
    projected.panes = vec![
        pane("p1", "tab_1", Some("/w"), false),
        pane("p2", "tab_1", Some("/w"), false),
        pane("p3", "tab_2", Some("/w"), false),
        pane("p4", "tab_3", Some("/w"), false),
    ];
    projected
}

fn titles(projected: &ClientShellSnapshot, home: Option<&str>) -> Vec<String> {
    projected
        .tabs
        .iter()
        .map(|tab| tab_title(tab, projected, home))
        .collect()
}

#[test]
fn u3_titles_end_with_the_number_and_follow_the_workspace() {
    assert_eq!(
        titles(&tab_space(3), Some("/home/ann")),
        ["w #1", "fix login #2", "w #3"]
    );
}

#[test]
fn u3_a_tab_with_no_panes_shows_the_workspace_folder() {
    assert_eq!(titles(&tab_space(4), Some("/home/ann"))[3], "repo #4");
}

#[test]
fn u3_home_shows_tilde() {
    let mut projected = tab_space(1);
    projected.panes = vec![pane("h", "tab_1", Some("/home/ann/"), true)];
    assert_eq!(titles(&projected, Some("/home/ann")), ["~ #1"]);
}

/// dot-configs `test/naming.test.js` twoTabs + notes: tab 2 is active, its
/// pane p3 is focused in `/w/web/src`; tab 3 is renamed "notes".
fn two_tabs() -> ClientShellSnapshot {
    let mut projected = snapshot();
    projected.workspaces[0].label = "dot-configs".into();
    projected.workspaces[0].active_tab_id = "tab_2".into();
    projected.tabs = vec![
        tab(1, "1"),
        ClientShellTab {
            focused: true,
            ..tab(2, "2")
        },
        ClientShellTab {
            custom_label: true,
            ..tab(3, "notes")
        },
    ];
    projected.panes = vec![
        pane("p1", "tab_1", Some("/w/api"), false),
        pane("p2", "tab_2", Some("/w/web"), false),
        pane("p3", "tab_2", Some("/w/web/src"), true),
        pane("p4", "tab_3", Some("/w/api"), false),
    ];
    projected
}

#[test]
fn u3_name_follows_a_cd_and_a_renamed_workspace() {
    let mut projected = two_tabs();
    assert_eq!(titles(&projected, None), ["api #1", "src #2", "notes #3"]);
    projected.panes[2].cwd = Some("/w/docs".into());
    assert_eq!(titles(&projected, None), ["api #1", "docs #2", "notes #3"]);
    projected.workspaces[0].label = "Work".into();
    projected.workspaces[0].custom_label = true;
    assert_eq!(titles(&projected, None), ["api #1", "docs #2", "notes #3"]);
}

#[test]
fn u3_workspace_name_fallbacks() {
    let title = |projected: &ClientShellSnapshot| tab_title(&projected.tabs[0], projected, None);
    let mut projected = two_tabs();
    for pane in &mut projected.panes {
        pane.focused = false;
    }
    assert_eq!(
        title(&projected),
        "api #1",
        "use this tab, not another active tab"
    );
    projected.panes.retain(|pane| pane.tab_id == "tab_1");
    assert_eq!(
        title(&projected),
        "api #1",
        "else any pane of the workspace"
    );
    projected.panes[0].cwd = None;
    assert_eq!(
        title(&projected),
        "repo #1",
        "else the workspace starting folder"
    );
    projected.panes.clear();
    projected.workspaces[0].new_workspace_cwd.clear();
    assert_eq!(title(&projected), "Tab #1");
}

#[test]
fn u3_folder_name_vectors() {
    let home = Some("/home/ann");
    assert_eq!(
        folder_name("/home/ann/Public/apollo-config", home).as_deref(),
        Some("apollo-config")
    );
    assert_eq!(folder_name("/home/ann/api/", home).as_deref(), Some("api"));
    assert_eq!(folder_name("/home/ann", home).as_deref(), Some("~"));
    assert_eq!(folder_name("/home/ann/", home).as_deref(), Some("~"));
    let windows = Some("C:\\Users\\ann");
    assert_eq!(
        folder_name("C:\\Users\\ann\\api", windows).as_deref(),
        Some("api")
    );
    assert_eq!(folder_name("C:\\Users\\ann", windows).as_deref(), Some("~"));
    assert_eq!(
        folder_name("C:\\Users\\Ann", Some("c:\\users\\ann")).as_deref(),
        Some("~"),
        "Windows paths match in any case"
    );
    assert_eq!(
        folder_name("/", home).as_deref(),
        Some("/"),
        "QA: the root is /"
    );
    assert_eq!(folder_name("", home), None);
}

#[test]
fn template_tokens_number_name_zoom() {
    let look = TabLook {
        label: Some("{number}:{name}{zoom}".into()),
        ..unstyled_tab_look()
    };
    let mut projected = snapshot();
    let work = ClientShellTab {
        custom_label: true,
        zoomed: true,
        ..tab(3, "work")
    };
    projected.tabs.push(tab(2, "2"));
    projected.tabs.push(work.clone());
    assert_eq!(look.label(&work, &projected), "3:work #3 ZOOM");

    let look = TabLook {
        label: Some("{number}".into()),
        ..look
    };
    assert_eq!(
        look.label(&work, &projected),
        "3 ZOOM",
        "a template without {{zoom}} gets the zoom text at the end"
    );
    let look = TabLook {
        label: Some("{name}{zoom}".into()),
        zoom_text: "{number}".into(),
        ..look
    };
    assert_eq!(
        look.label(&work, &projected),
        "work #3{number}",
        "token values are not expanded again"
    );
}

#[test]
fn template_label_takes_its_exact_width_plus_caps() {
    let mut look = TabLook {
        label: Some("{number}".into()),
        ..unstyled_tab_look()
    };
    let projected = snapshot();
    let one = tab(1, "1");
    assert_eq!(look.width(&one, &projected), 1);
    look.caps = Some(["\u{e0ba}".into(), "\u{e0bc}".into()]);
    assert_eq!(look.width(&one, &projected), 3);
    assert_eq!(
        unstyled_tab_look().width(&one, &projected),
        MIN_TAB_WIDTH,
        "the stock label keeps its padding and minimum"
    );
}

/// The v0.9.5 `tab_label` (tabs.rs:374).
fn stock_tab_label(tab: &ClientShellTab) -> String {
    if tab.zoomed {
        format!("{} Z", tab.label)
    } else {
        tab.label.clone()
    }
}

#[test]
fn default_label_is_stock_for_every_golden_tab() {
    let state = super::tab_golden::tab_state(12, true, TabBarPositionConfig::Top);
    let projected = state.snapshot.as_deref().expect("golden snapshot");
    let look = unstyled_tab_look();
    assert_eq!(projected.tabs.len(), 12);
    for tab in &projected.tabs {
        assert_eq!(look.label(tab, projected), stock_tab_label(tab), "{tab:?}");
    }
}

#[test]
fn from_ui_reads_the_dot_configs_contract() {
    let config = dot_configs_config();
    let look = TabLook::from_ui(&config.apollo.ui);
    assert_eq!(look.label.as_deref(), Some(" {icon} {name}{zoom} "));
    assert_eq!(look.zoom_text, " ZOOM");
    assert_eq!(
        look.caps,
        Some(["\u{e0ba}".to_string(), "\u{e0bc}".to_string()])
    );
    assert_eq!(look.separator, " ");
    assert!(!look.new_tab_button);
    assert_eq!(
        look.icons.get("claude").map(String::as_str),
        Some("\u{f0e7}")
    );
    let rgb = |hex: u32| Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
    assert_eq!(
        look.active,
        TabLookStyle {
            fg: Some(rgb(0x141617)),
            bg: Some(rgb(0x83a598)),
            bold: Some(true),
        }
    );
    assert_eq!(
        look.inactive,
        TabLookStyle {
            fg: Some(rgb(0x928374)),
            bg: Some(rgb(0x141617)),
            bold: None,
        }
    );
    assert_eq!(look.activity.fg, Some(rgb(0xfb4934)));
    assert_eq!(look.bell.bg, Some(rgb(0xfb4934)));
}

#[test]
fn default_look_is_the_default_apollo_ui() {
    let look = TabLook::default();
    assert_eq!(look, TabLook::from_ui(&Config::default().apollo.ui));
    assert_eq!(look.separator, " ");
    if crate::brand::IS_APOLLO {
        assert_eq!(look, TabLook::from_ui(&dot_configs_config().apollo.ui));
        assert_eq!(look.label.as_deref(), Some(" {icon} {name}{zoom} "));
        assert_eq!(look.caps, Some(["\u{e0ba}".into(), "\u{e0bc}".into()]));
        assert!(!look.new_tab_button);
    } else {
        assert_eq!(look.label, None);
        assert_eq!(look.caps, None);
        assert!(look.new_tab_button);
        assert_eq!(look.active, TabLookStyle::default());
    }
}

#[test]
fn precedence_and_field_fallback() {
    let look = TabLook {
        active: TabLookStyle {
            fg: Some(Color::White),
            bg: None,
            bold: None,
        },
        inactive: TabLookStyle {
            fg: Some(Color::Gray),
            bg: Some(Color::Blue),
            bold: Some(true),
        },
        activity: TabLookStyle {
            fg: Some(Color::Green),
            bg: Some(Color::Yellow),
            bold: None,
        },
        bell: TabLookStyle {
            fg: Some(Color::Red),
            bg: None,
            bold: Some(false),
        },
        ..unstyled_tab_look()
    };
    let palette = palette();
    let focused = ClientShellTab {
        focused: true,
        ..tab(1, "1")
    };
    let plain = tab(2, "2");
    let style = |tab: &ClientShellTab, attention| {
        let style = look.style(tab, attention, &palette);
        (style.fg, style.bg, style.add_modifier)
    };
    assert_eq!(
        style(&focused, Some(TabAttention::Bell)),
        (Some(Color::White), Some(palette.accent), Modifier::empty()),
        "active wins over bell; unset active fields stay stock"
    );
    assert_eq!(
        style(&plain, None),
        (Some(Color::Gray), Some(Color::Blue), Modifier::BOLD)
    );
    assert_eq!(
        style(&plain, Some(TabAttention::Activity)),
        (Some(Color::Green), Some(Color::Yellow), Modifier::BOLD),
        "activity over inactive; bold falls back to inactive"
    );
    let bell = look.style(&plain, Some(TabAttention::Bell), &palette);
    assert_eq!((bell.fg, bell.bg), (Some(Color::Red), Some(Color::Blue)));
    assert!(
        bell.sub_modifier.contains(Modifier::BOLD),
        "bold = false is Some(false): it drops the inactive bold"
    );
}

#[test]
fn shaped_inactive_tab_is_visible_without_overriding_custom_ink() {
    let mut look = TabLook {
        caps: Some([String::new(), String::new()]),
        ..unstyled_tab_look()
    };
    let palette = palette();
    let inactive = tab(2, "work");
    assert_eq!(look.style(&inactive, None, &palette).fg, Some(palette.teal));
    look.inactive.fg = Some(Color::Blue);
    assert_eq!(look.style(&inactive, None, &palette).fg, Some(Color::Blue));
}

#[test]
fn unset_styles_are_stock() {
    let palette = palette();
    let look = unstyled_tab_look();
    let focused = ClientShellTab {
        focused: true,
        ..tab(1, "1")
    };
    let custom = ClientShellTab {
        custom_label: true,
        ..tab(3, "work")
    };
    for attention in [None, Some(TabAttention::Activity), Some(TabAttention::Bell)] {
        assert_eq!(
            look.style(&focused, attention, &palette),
            Style::default()
                .fg(palette.accent_foreground())
                .bg(palette.accent)
        );
        assert_eq!(
            look.style(&tab(2, "2"), attention, &palette),
            Style::default().fg(palette.overlay0).bg(palette.surface0)
        );
        assert_eq!(
            look.style(&custom, attention, &palette),
            Style::default().fg(palette.overlay1).bg(palette.surface0)
        );
    }
}

#[test]
fn cap_colours_are_segment_bg_over_panel_bg() {
    let palette = palette();
    let segment = Style::default().fg(Color::Black).bg(Color::Rgb(1, 2, 3));
    assert_eq!(
        TabLook::cap_style(segment, &palette),
        Style::default()
            .fg(Color::Rgb(1, 2, 3))
            .bg(palette.panel_bg)
    );
    assert_eq!(
        TabLook::cap_style(Style::default(), &palette),
        Style::default().fg(palette.panel_bg).bg(palette.panel_bg)
    );
}

fn agent(pane_id: &str, tab_id: &str, name: &str) -> ClientShellAgent {
    ClientShellAgent {
        pane_id: pane_id.into(),
        workspace_id: "ws_1".into(),
        tab_id: tab_id.into(),
        name: None,
        display_agent: Some(name.into()),
        agent: Some(name.into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: AgentStatus::Idle,
        state_change_seq: 0,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: false,
    }
}

#[test]
fn tab_attention_from_agent_status() {
    use super::super::tab_look::tab_attention;
    let with = |focused, agent_status| ClientShellTab {
        focused,
        agent_status,
        ..tab(1, "1")
    };
    assert_eq!(
        tab_attention(&with(true, AgentStatus::Blocked)),
        None,
        "focused + Blocked: no bell"
    );
    assert_eq!(tab_attention(&with(true, AgentStatus::Working)), None);
    assert_eq!(
        tab_attention(&with(false, AgentStatus::Working)),
        Some(TabAttention::Activity)
    );
    assert_eq!(
        tab_attention(&with(false, AgentStatus::Blocked)),
        Some(TabAttention::Bell)
    );
    for status in [AgentStatus::Idle, AgentStatus::Done, AgentStatus::Unknown] {
        assert_eq!(tab_attention(&with(false, status)), None, "{status:?}");
    }
}

/// Tab 1 has a shell pane p1 and a claude pane p2; tab 2 has copilot in p3.
fn agent_space() -> ClientShellSnapshot {
    let mut projected = snapshot();
    projected.tabs = vec![
        ClientShellTab {
            focused: true,
            ..tab(1, "1")
        },
        tab(2, "2"),
        tab(3, "3"),
    ];
    projected.panes = vec![
        pane("p1", "tab_1", Some("/w"), true),
        pane("p2", "tab_1", Some("/w"), false),
        pane("p3", "tab_2", Some("/w"), false),
        pane("p4", "tab_3", Some("/w"), false),
    ];
    projected.agents = vec![
        agent("p3", "tab_2", "copilot"),
        agent("p2", "tab_1", "claude"),
    ];
    projected
}

#[test]
fn tab_agent_follows_the_focused_pane_then_snapshot_order() {
    use super::super::tab_look::tab_agent;
    let mut projected = agent_space();
    let agent_of = |projected: &ClientShellSnapshot, index: usize| {
        tab_agent(&projected.tabs[index], projected).and_then(|agent| agent.agent.clone())
    };
    assert_eq!(
        agent_of(&projected, 0),
        None,
        "the focused pane is known and runs no agent: default"
    );
    projected.panes[0].focused = false;
    projected.panes[1].focused = true;
    assert_eq!(
        agent_of(&projected, 0).as_deref(),
        Some("claude"),
        "the focused agent pane"
    );
    projected.panes[1].focused = false;
    assert_eq!(
        agent_of(&projected, 0).as_deref(),
        Some("claude"),
        "no focused pane in the tab: the first pane with an agent"
    );
    assert_eq!(agent_of(&projected, 1).as_deref(), Some("copilot"));
    assert_eq!(agent_of(&projected, 2), None, "no agents: default");
}

#[test]
fn icon_is_the_agent_then_default_then_empty() {
    let mut look = TabLook {
        label: Some("{icon}|{number}".into()),
        icons: [("claude", "C"), ("default", "D")]
            .into_iter()
            .map(|(key, icon)| (key.to_string(), icon.to_string()))
            .collect(),
        ..unstyled_tab_look()
    };
    let mut projected = agent_space();
    projected.panes[0].focused = false;
    let labels = |look: &TabLook, projected: &ClientShellSnapshot| {
        projected
            .tabs
            .iter()
            .map(|tab| look.label(tab, projected))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels(&look, &projected),
        ["C|1", "D|2", "D|3"],
        "copilot is unmapped"
    );
    look.icons.remove("default");
    assert_eq!(labels(&look, &projected), ["C|1", "|2", "|3"]);
    let custom = ClientShellAgent {
        agent: None,
        ..agent("p4", "tab_3", "pi")
    };
    projected.agents.push(custom);
    assert_eq!(
        labels(&look, &projected)[2],
        "|3",
        "an agent with no id uses default"
    );
}

pub(super) fn local_at(hour: u8, minute: u8, second: u8) -> time::PrimitiveDateTime {
    time::Date::from_calendar_date(2026, time::Month::December, 1)
        .unwrap()
        .with_hms(hour, minute, second)
        .unwrap()
}

fn shell_with(config: &Config) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config_for(config, true));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state
}

#[test]
fn pill_clock_ticks_once_a_second_only_with_a_datetime_pill() {
    use std::time::Duration;
    let mut state = shell_with(&dot_configs_config());
    let start = std::time::Instant::now();
    let tick = |state: &mut ClientShellState, after_ms: u64, time| {
        state.tick_pill_clock(start + Duration::from_millis(after_ms), || Some(time))
    };
    assert!(
        tick(&mut state, 0, local_at(9, 5, 0)),
        "the first read repaints"
    );
    assert_eq!(state.pill_clock, Some(local_at(9, 5, 0)));
    assert!(
        !state.tick_pill_clock(start + Duration::from_millis(500), || {
            panic!("the clock is read once a second")
        }),
    );
    assert!(
        !tick(&mut state, 1_000, local_at(9, 5, 30)),
        "same minute: no repaint"
    );
    assert!(
        tick(&mut state, 2_000, local_at(9, 6, 0)),
        "a new minute repaints"
    );
    assert!(
        state.timer_delay(start + Duration::from_millis(2_950)) <= Duration::from_millis(50),
        "the 1 s deadline is in the loop timer"
    );

    let mut stock = shell_with(&layout_config());
    assert!(!stock.tick_pill_clock(start, || panic!("no datetime pill: no clock read")));
    assert_eq!(stock.pill_clock, None);
}

#[test]
fn startup_and_reload_set_the_pills() {
    let defaults = ClientShellConfig::from_config(&Config::default());
    assert_eq!(
        defaults.pills,
        super::super::pills::PillBar::from_ui(&Config::default().apollo.ui)
    );
    let config = dot_configs_config();
    let startup = ClientShellConfig::from_config_for(&config, true);
    assert_eq!(
        startup.pills,
        super::super::pills::PillBar::from_ui(&config.apollo.ui)
    );
    assert_eq!(startup.pills.left.len(), 1);
    assert_eq!(startup.pills.right.as_ref().map(Vec::len), Some(1));

    let mut shell = ClientShellConfig::from_config_for(&Config::default(), true);
    shell.apply_live_config(&config, &[], &[]);
    assert_eq!(shell.pills, startup.pills);
    shell.apply_live_config(&Config::default(), &[], &["apollo".to_owned()]);
    assert_eq!(
        shell.pills, startup.pills,
        "an invalid [apollo] keeps the pills"
    );
    shell.apply_live_config(&Config::default(), &[], &[]);
    assert_eq!(shell.pills, defaults.pills);
    shell.apply_live_config(&layout_config(), &[], &[]);
    assert_eq!(shell.pills, super::super::pills::PillBar::default());
}

// ---- T14: the tab row draws the look and the pills ----

fn numbered_snapshot(count: usize, focused: usize) -> ClientShellSnapshot {
    let mut projected = snapshot();
    projected.tabs = (1..=count)
        .map(|number| ClientShellTab {
            focused: number == focused,
            ..tab(number, &format!("tab {number}"))
        })
        .collect();
    let focused_id = format!("tab_{focused}");
    projected.focused_tab_id = Some(focused_id.clone());
    projected.workspaces[0].active_tab_id = focused_id;
    projected
}

/// A shell on `config` at 106x24, session `apollo`, clock at 09:05.
fn row_state(config: &Config, projected: ClientShellSnapshot) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config_for(config, true));
    state.local_host = "apollo".into();
    state.pill_clock = Some(local_at(9, 5, 0));
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state
}

fn look_state(look: TabLook, projected: ClientShellSnapshot) -> ClientShellState {
    let mut state = row_state(&layout_config(), projected);
    state.config.tab_look = look;
    state
}

fn compose_row(state: &mut ClientShellState) -> (FrameData, Rect) {
    let frame = state.compose(106, 24).expect("tab row frame").frame;
    (frame, state.layout(106, 24).tab_bar)
}

fn hit(state: &ClientShellState, tab_id: &str) -> Rect {
    state
        .hits
        .tabs
        .iter()
        .find(|(_, id)| id == tab_id)
        .unwrap_or_else(|| panic!("{tab_id} has a hit"))
        .0
}

fn tab_rects(state: &ClientShellState) -> Vec<Rect> {
    state.hits.tabs.iter().map(|(rect, _)| *rect).collect()
}

fn text(frame: &FrameData, rect: Rect) -> String {
    frame_rows(frame)[rect.y as usize]
        .chars()
        .skip(rect.x as usize)
        .take(rect.width as usize)
        .collect()
}

/// The symbols of the cells in `rect`, one per cell (a wide grapheme's
/// trailing cell is a space).
fn cell_text(frame: &FrameData, rect: Rect) -> String {
    let row = usize::from(rect.y) * usize::from(frame.width);
    frame.cells[row + usize::from(rect.x)..row + usize::from(rect.right())]
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect()
}

fn cell(frame: &FrameData, x: u16, y: u16) -> ratatui::buffer::Cell {
    frame.to_ratatui_buffer().expect("frame buffer")[(x, y)].clone()
}

#[test]
fn tab_row_separator_moves_tab_2_three_columns_later() {
    let (mut stock, mut wide) = (
        look_state(unstyled_tab_look(), numbered_snapshot(3, 1)),
        look_state(
            TabLook {
                separator: " | ".into(),
                ..unstyled_tab_look()
            },
            numbered_snapshot(3, 1),
        ),
    );
    compose_row(&mut stock);
    let (frame, _) = compose_row(&mut wide);
    assert_eq!(hit(&stock, "tab_2").x, hit(&stock, "tab_1").right() + 1);
    assert_eq!(hit(&wide, "tab_1"), hit(&stock, "tab_1"));
    assert_eq!(
        hit(&wide, "tab_2").x,
        hit(&wide, "tab_1").right() + 3,
        "tab 2 hit x"
    );
    let gap = Rect::new(hit(&wide, "tab_1").right(), hit(&wide, "tab_1").y, 3, 1);
    assert_eq!(text(&frame, gap), " | ");
}

#[test]
fn tab_row_hits_include_caps_and_skip_separators() {
    let apollo = TabLook {
        label: Some(" {number}:{name} ".into()),
        caps: Some(["<".into(), ">".into()]),
        separator: " | ".into(),
        ..unstyled_tab_look()
    };
    for (name, look, gap) in [("stock", unstyled_tab_look(), 1), ("apollo", apollo, 3)] {
        let caps = look.caps.is_some();
        let mut state = look_state(look, numbered_snapshot(3, 2));
        let (frame, _) = compose_row(&mut state);
        let rects = tab_rects(&state);
        assert_eq!(rects.len(), 3, "{name}");
        for pair in rects.windows(2) {
            assert_eq!(pair[1].x, pair[0].right() + gap, "{name}: separator width");
        }
        if caps {
            for rect in &rects {
                assert_eq!(
                    cell(&frame, rect.x, rect.y).symbol(),
                    "<",
                    "{name}: cap in hit"
                );
                assert_eq!(cell(&frame, rect.right() - 1, rect.y).symbol(), ">");
            }
            assert_eq!(text(&frame, rects[1]), "< 2:repo #2 >");
        }
    }
}

#[test]
fn tab_row_separator_is_only_between_tabs_and_keeps_the_plus_gap() {
    let look = TabLook {
        separator: " || ".into(),
        ..unstyled_tab_look()
    };
    let mut state = look_state(look, numbered_snapshot(1, 1));
    let (frame, bar) = compose_row(&mut state);
    let rect = hit(&state, "tab_1");
    assert_eq!(state.hits.new_tab, Rect::new(rect.right() + 1, bar.y, 3, 1));
    assert_eq!(text(&frame, state.hits.new_tab), " + ");
    assert!(!text(&frame, bar).contains('|'), "{:?}", text(&frame, bar));
}

#[test]
fn tab_row_new_tab_button_false_has_no_plus_hit() {
    for count in [2, 12] {
        let look = TabLook {
            new_tab_button: false,
            ..unstyled_tab_look()
        };
        let mut state = look_state(look, numbered_snapshot(count, 1));
        let (frame, bar) = compose_row(&mut state);
        assert_eq!(state.hits.new_tab, Rect::default(), "{count} tabs");
        assert!(
            !text(&frame, bar).contains('+'),
            "{count}: {:?}",
            text(&frame, bar)
        );
        if count == 12 {
            assert_eq!(state.hits.tab_scroll_right.right(), bar.right());
        }
    }
}

#[test]
fn tab_row_overflow_arrows_with_caps_and_separator() {
    let look = TabLook {
        label: Some(" {number} ".into()),
        caps: Some(["<".into(), ">".into()]),
        separator: " | ".into(),
        ..unstyled_tab_look()
    };
    let projected = numbered_snapshot(30, 20);
    let focused_width = look.width(&projected.tabs[19], &projected);
    let mut state = look_state(look, projected);
    let (frame, _) = compose_row(&mut state);
    let (left, right) = (state.hits.tab_scroll_left, state.hits.tab_scroll_right);
    assert_eq!(
        (text(&frame, left), text(&frame, right)),
        (" < ".into(), " > ".into())
    );
    assert_eq!(
        hit(&state, "tab_20").width,
        focused_width,
        "the focused tab fits"
    );
    let rects = tab_rects(&state);
    for pair in rects.windows(2) {
        assert_eq!(pair[1].x, pair[0].right() + 3);
    }
    assert!(rects.iter().all(|rect| rect.right() <= right.x));
}

fn text_pill(text: &str) -> crate::config::ApolloPillConfig {
    crate::config::ApolloPillConfig {
        kind: crate::config::ApolloPillKind::Text,
        text: Some(text.into()),
        format: None,
        fg: None,
        bg: None,
        bold: None,
        pad: 0,
    }
}

fn server_segment(text: &str) -> crate::protocol::ClientShellTabStatusSegment {
    crate::protocol::ClientShellTabStatusSegment {
        text: text.into(),
        accent: false,
    }
}

#[test]
fn tab_row_apollo_right_pills_replace_the_server_segments() {
    let mut projected = numbered_snapshot(2, 1);
    projected.tab_bar_right = vec![server_segment("server-seg")];
    let mut stock = row_state(&layout_config(), projected.clone());
    let (frame, bar) = compose_row(&mut stock);
    assert!(text(&frame, bar).ends_with("server-seg"));

    for (right, want) in [(vec![text_pill("mine")], "mine"), (Vec::new(), "")] {
        let mut config = Config::default();
        config.apollo.ui.tab_bar_right = Some(right);
        let mut state = row_state(&config, projected.clone());
        let (frame, bar) = compose_row(&mut state);
        let row = text(&frame, bar);
        assert!(!row.contains("server-seg"), "{row:?}");
        assert!(row.trim_end().ends_with(want), "{row:?}");
    }
}

#[test]
fn tab_row_left_pills_reserve_the_left_edge() {
    let mut config = Config::default();
    config.apollo.ui.tab_caps = Some(["<".into(), ">".into()]);
    config.apollo.ui.tab_bar_left = vec![crate::config::ApolloPillConfig {
        kind: crate::config::ApolloPillKind::Session,
        pad: 1,
        bg: Some("#fabd2f".into()),
        ..text_pill("")
    }];
    let mut state = row_state(&config, numbered_snapshot(2, 1));
    let (frame, bar) = compose_row(&mut state);
    let pill = Rect::new(bar.x, bar.y, 10, 1);
    assert_eq!(text(&frame, pill), "< apollo >");
    assert_eq!(
        hit(&state, "tab_1").x,
        pill.right() + 1,
        "tabs start one cell after the left pills"
    );
}

#[test]
fn tab_row_status_width_change_reveals_the_focused_tab() {
    let mut config = Config::default();
    config.apollo.ui.tab_bar_left = vec![crate::config::ApolloPillConfig {
        kind: crate::config::ApolloPillKind::Session,
        ..text_pill("")
    }];
    let mut state = row_state(&config, numbered_snapshot(12, 7));
    compose_row(&mut state);
    let revealed = state.tab_scroll;
    assert!(revealed > 0, "tab 7 is revealed");
    state.tab_scroll = 0;
    compose_row(&mut state);
    assert_eq!(state.tab_scroll, 0, "a manual scroll stays");
    state.local_host = "a-much-longer-session".into();
    compose_row(&mut state);
    assert!(
        state.tab_scroll > 0,
        "a left width change reveals the focused tab again"
    );
}

/// Case name, look, snapshot edit, and whether the focused tab is revealed.
type RevealCase = (
    &'static str,
    fn() -> TabLook,
    fn(&mut ClientShellSnapshot),
    bool,
);

#[test]
fn tab_row_default_look_keeps_manual_scroll_when_only_attention_changes() {
    let edits: [RevealCase; 6] = [
        ("stock: revision only", unstyled_tab_look, |_| {}, false),
        (
            "stock: attention",
            unstyled_tab_look,
            |s| s.tabs[1].agent_status = AgentStatus::Working,
            false,
        ),
        (
            "stock: label",
            unstyled_tab_look,
            |s| s.tabs[1].label = "x".into(),
            true,
        ),
        (
            "name: attention",
            || TabLook {
                label: Some("{name}".into()),
                ..unstyled_tab_look()
            },
            |s| s.tabs[1].agent_status = AgentStatus::Blocked,
            false,
        ),
        (
            "name: a cd changes the width",
            || TabLook {
                label: Some("{name}".into()),
                ..unstyled_tab_look()
            },
            |s| s.panes[0].cwd = Some("/srv/longer-folder".into()),
            true,
        ),
        (
            "name: a cd keeps the width",
            || TabLook {
                label: Some("{name}".into()),
                ..unstyled_tab_look()
            },
            |s| s.panes[0].cwd = Some("/srv/epor".into()),
            false,
        ),
    ];
    for (name, look, edit, reveals) in edits {
        let mut projected = numbered_snapshot(3, 1);
        projected.panes[0].tab_id = "tab_1".into();
        let mut state = look_state(look(), projected.clone());
        compose_row(&mut state);
        state.reveal_focused_tab = false;
        projected.revision = 2;
        edit(&mut projected);
        state.set_snapshot(Box::new(projected));
        assert_eq!(state.reveal_focused_tab, reveals, "{name}");
    }
}

#[test]
fn tab_row_clock_tick_and_prefix_toggle_do_not_reflow() {
    // A PREFIX pill keeps its cells; only the session pill changes width.
    let top = prefix_config(true, TabBarPositionConfig::Top);
    let mut state = row_state(&top, numbered_snapshot(30, 20));
    compose_row(&mut state);
    let before = (tab_rects(&state), state.tab_scroll);
    state.pill_clock = Some(local_at(12, 34, 0));
    compose_row(&mut state);
    assert_eq!((tab_rects(&state), state.tab_scroll), before, "clock tick");
    state.mode = ClientShellMode::Prefix;
    compose_row(&mut state);
    assert_eq!((tab_rects(&state), state.tab_scroll), before, "PREFIX on");
    state.mode = ClientShellMode::Terminal;
    compose_row(&mut state);
    assert_eq!((tab_rects(&state), state.tab_scroll), before, "PREFIX off");
}

#[test]
fn tab_row_attention_styles_unfocused_tabs_only() {
    let mut projected = numbered_snapshot(3, 1);
    projected.tabs[0].agent_status = AgentStatus::Blocked;
    projected.tabs[1].agent_status = AgentStatus::Working;
    projected.tabs[2].agent_status = AgentStatus::Blocked;
    let mut state = row_state(&dot_configs_config(), projected);
    let frame = state.compose(120, 20).expect("frame").frame;
    let rgb = |hex: u32| Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
    let body = |tab_id: &str| {
        let rect = hit(&state, tab_id);
        let body = cell(&frame, rect.x + 1, rect.y);
        let cap = cell(&frame, rect.x, rect.y);
        (body.fg, body.bg, body.modifier, cap.fg)
    };
    assert_eq!(
        body("tab_1"),
        (rgb(0x141617), rgb(0x83a598), Modifier::BOLD, rgb(0x83a598)),
        "active wins over the bell"
    );
    assert_eq!(
        body("tab_2"),
        (rgb(0xfb4934), rgb(0x141617), Modifier::BOLD, rgb(0x141617)),
        "Working: activity"
    );
    assert_eq!(
        body("tab_3"),
        (rgb(0x141617), rgb(0xfb4934), Modifier::BOLD, rgb(0xfb4934)),
        "Blocked: bell"
    );
}

/// The full visual target: the exact dot-configs config at 120x20, session
/// `apollo`, clock 09:05; tab 1 runs claude, tab 2 is renamed "fix login",
/// tab 3 is a plain shell, all in `/tmp/demo/apollo-tui`.
pub(super) fn full_target(prefix: bool) -> (ClientShellState, FrameData) {
    let mut projected = snapshot();
    projected.workspaces[0].label = "1".into();
    projected.tabs = vec![
        ClientShellTab {
            focused: true,
            ..tab(1, "1")
        },
        ClientShellTab {
            custom_label: true,
            ..tab(2, "fix login")
        },
        tab(3, "3"),
    ];
    let demo = Some("/tmp/demo/apollo-tui");
    projected.panes = vec![
        pane("p1", "tab_1", demo, true),
        pane("p2", "tab_2", demo, false),
        pane("p3", "tab_3", demo, false),
    ];
    projected.agents = vec![agent("p1", "tab_1", "claude")];
    projected.focused_pane_id = Some("p1".into());
    let mut state = row_state(&dot_configs_config(), projected);
    if prefix {
        state.mode = ClientShellMode::Prefix;
    }
    let frame = state.compose(120, 20).expect("full target frame").frame;
    (state, frame)
}

/// One expected cell: symbol, fg, bg, bold.
type Want = (String, Color, Color, bool);

pub(super) fn want_row(prefix: bool) -> Vec<Want> {
    let rgb = |hex: u32| Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
    let (chrome, yellow, blue, dim, muted) = (
        rgb(0x141617),
        rgb(0xfabd2f),
        rgb(0x83a598),
        rgb(0x928374),
        rgb(0xd5c4a1),
    );
    let mut row: Vec<Want> = Vec::new();
    let mut put = |text: &str, fg: Color, bg: Color, bold: bool| {
        row.extend(text.chars().map(|c| (c.to_string(), fg, bg, bold)));
    };
    let pill = |put: &mut dyn FnMut(&str, Color, Color, bool), body: &str, fg, bg, bold| {
        put("\u{e0ba}", bg, chrome, false);
        put(body, fg, bg, bold);
        put("\u{e0bc}", bg, chrome, false);
    };
    if prefix {
        pill(&mut put, " Command Mode ", chrome, rgb(0xfb4934), true);
    } else {
        pill(&mut put, " apollo ", chrome, yellow, true);
    }
    put(" ", Color::Reset, chrome, false);
    pill(&mut put, " \u{f0e7} apollo-tui #1 ", chrome, blue, true);
    put(" ", Color::Reset, chrome, false);
    pill(&mut put, " \u{f120} fix login #2 ", dim, chrome, false);
    put(" ", Color::Reset, chrome, false);
    pill(&mut put, " \u{f120} apollo-tui #3 ", dim, chrome, false);
    let used = row.len();
    let right = 9;
    let mut put = |text: &str, fg: Color, bg: Color, bold: bool| {
        row.extend(text.chars().map(|c| (c.to_string(), fg, bg, bold)));
    };
    put(&" ".repeat(120 - used - right), Color::Reset, chrome, false);
    pill(&mut put, " 09:05 ", muted, chrome, false);
    row
}

pub(super) fn got_row(frame: &FrameData, y: u16) -> Vec<Want> {
    let buffer = frame.to_ratatui_buffer().expect("frame buffer");
    (0..frame.width)
        .map(|x| {
            let cell = &buffer[(x, y)];
            (
                cell.symbol().to_owned(),
                cell.fg,
                cell.bg,
                cell.modifier.contains(Modifier::BOLD),
            )
        })
        .collect()
}

pub(super) fn assert_row(got: &[Want], want: &[Want]) {
    let symbols = |row: &[Want]| row.iter().map(|cell| cell.0.as_str()).collect::<String>();
    assert_eq!(symbols(got), symbols(want), "bottom row text");
    for (x, (got, want)) in got.iter().zip(want).enumerate() {
        assert_eq!(got, want, "cell {x}");
    }
    assert_eq!(got.len(), want.len());
}

#[test]
fn full_target_bottom_row_prefix_off() {
    let (state, frame) = full_target(false);
    let bar = state.layout(120, 20).tab_bar;
    assert_eq!(bar, Rect::new(0, 19, 120, 1), "bottom bar, no sidebar");
    assert_row(&got_row(&frame, 19), &want_row(false));
    assert_eq!(
        tab_rects(&state),
        [
            Rect::new(11, 19, 19, 1),
            Rect::new(31, 19, 18, 1),
            Rect::new(50, 19, 19, 1)
        ],
        "hits are the drawn tabs, caps included"
    );
    assert_eq!(state.hits.new_tab, Rect::default());
}

// ---- T15: PREFIX pill replaces the prefix mode bar (G6) ----

fn prefix_pill() -> crate::config::ApolloPillConfig {
    crate::config::ApolloPillConfig {
        kind: crate::config::ApolloPillKind::Prefix,
        text: Some("PREFIX".into()),
        fg: Some("#d5c4a1".into()),
        bg: Some("#141617".into()),
        ..text_pill("")
    }
}

fn prefix_config(with_pill: bool, position: TabBarPositionConfig) -> Config {
    let mut config = dot_configs_config();
    config.ui.tab_bar_position = position;
    // A custom bar: PREFIX on the right, no session pill to show the mode.
    config.apollo.ui.tab_bar_left.clear();
    if with_pill {
        let right = config.apollo.ui.tab_bar_right.as_mut();
        right.expect("right pills").insert(0, prefix_pill());
    }
    config
}

fn prefix_state(config: &Config) -> ClientShellState {
    let mut state = row_state(config, numbered_snapshot(2, 1));
    state.mode = ClientShellMode::Prefix;
    state
}

fn all_rows(frame: &FrameData) -> String {
    frame_rows(frame).join("\n")
}

#[test]
fn prefix_pill_keeps_the_tab_row_and_shows_prefix() {
    let mut state = prefix_state(&prefix_config(true, TabBarPositionConfig::Bottom));
    let (frame, bar) = compose_row(&mut state);
    let row = text(&frame, bar);
    assert!(
        !all_rows(&frame).contains("send prefix"),
        "mode bar drawn over tab row"
    );
    assert!(row.contains("PREFIX"), "{row:?}");
    assert_eq!(state.hits.tabs.len(), 2, "the tab row keeps its hits");
    assert!(state.hits.tab_bar_prefix.width > 0);
}

#[test]
fn prefix_pill_missing_keeps_the_stock_mode_bar() {
    let mut state = prefix_state(&prefix_config(false, TabBarPositionConfig::Bottom));
    let (frame, bar) = compose_row(&mut state);
    assert!(
        text(&frame, bar).contains("send prefix"),
        "{:?}",
        text(&frame, bar)
    );
    assert!(
        state.hits.tabs.is_empty(),
        "the stock mode bar takes the bottom row"
    );

    let mut terminal = row_state(
        &prefix_config(true, TabBarPositionConfig::Bottom),
        numbered_snapshot(2, 1),
    );
    let (frame, bar) = compose_row(&mut terminal);
    assert!(
        !text(&frame, bar).contains("PREFIX"),
        "PREFIX only in prefix mode"
    );
}

#[test]
fn prefix_pill_with_an_overlay_open_keeps_the_stock_decision() {
    let mut state = prefix_state(&prefix_config(true, TabBarPositionConfig::Bottom));
    let layout = state.layout(106, 24);
    compose_row(&mut state);
    assert!(state.prefix_pill_visible(layout, 106, 24));
    state.overlay = Some(ClientShellOverlay::Onboarding);
    compose_row(&mut state);
    assert!(
        !state.prefix_pill_visible(layout, 106, 24),
        "an overlay may cover PREFIX"
    );
}

#[test]
fn prefix_pill_under_a_toast_keeps_the_mode_bar() {
    let toast = |position| ClientVisibleNotification {
        endpoint_id: ClientEndpointId::Local,
        event: SemanticNotification {
            kind: SemanticNotificationKind::Custom,
            title: "toast".into(),
            body: None,
            sound: None,
            agent: None,
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            position: Some(position),
        },
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(60),
    };
    let render = |position| {
        let mut state = prefix_state(&prefix_config(true, TabBarPositionConfig::Bottom));
        state.visible_notification = Some(toast(position));
        let (frame, bar) = compose_row(&mut state);
        (state, frame, bar)
    };

    let (state, frame, bar) = render(crate::config::ToastApolloPosition::TopLeft);
    assert!(
        state.hits.notification_toast.width > 0,
        "the toast is drawn"
    );
    assert!(!state.hits.notification_toast.intersects(bar));
    assert!(
        !all_rows(&frame).contains("send prefix"),
        "a far toast leaves PREFIX visible"
    );
    assert!(text(&frame, bar).contains("PREFIX"));

    let (state, frame, _) = render(crate::config::ToastApolloPosition::BottomRight);
    assert!(
        state
            .hits
            .notification_toast
            .intersects(state.hits.tab_bar_prefix)
            || all_rows(&frame).contains("send prefix"),
        "precondition: the toast covers PREFIX, or the bar shows"
    );
    assert!(
        all_rows(&frame).contains("send prefix"),
        "a toast over PREFIX keeps the mode bar"
    );
}

#[test]
fn prefix_pill_under_the_config_warning_keeps_the_mode_bar() {
    let warning = Some("config.toml has unknown keys".to_owned());
    let mut top = prefix_state(&prefix_config(true, TabBarPositionConfig::Top));
    let (frame, _) = compose_row(&mut top);
    assert!(
        !all_rows(&frame).contains("send prefix"),
        "PREFIX on the top row"
    );

    let mut top = prefix_state(&prefix_config(true, TabBarPositionConfig::Top));
    top.set_local_config_diagnostic(warning.clone());
    let (frame, _) = compose_row(&mut top);
    assert!(
        all_rows(&frame).contains("send prefix"),
        "the warning covers the top row"
    );

    let mut bottom = prefix_state(&prefix_config(true, TabBarPositionConfig::Bottom));
    bottom.set_local_config_diagnostic(warning);
    let (frame, bar) = compose_row(&mut bottom);
    assert!(
        !all_rows(&frame).contains("send prefix"),
        "the warning is not on the bottom row"
    );
    assert!(text(&frame, bar).contains("PREFIX"));
}

#[test]
fn prefix_pill_full_target_bottom_row() {
    let (state, frame) = full_target(true);
    assert_row(&got_row(&frame, 19), &want_row(true));
    assert!(!all_rows(&frame).contains("send prefix"));
    let (off, _) = full_target(false);
    let wider = ("Command Mode".len() - "apollo".len()) as u16;
    let moved = tab_rects(&off).into_iter().map(|rect| Rect {
        x: rect.x + wider,
        ..rect
    });
    assert_eq!(
        tab_rects(&state),
        moved.collect::<Vec<_>>(),
        "the tabs follow the wider label"
    );
}

// ---- Design: `{status}` mark and narrow-width titles ----

/// The label dot-configs will move to: a status cell after the icon.
const STATUS_LABEL: &str = " {icon}{status} {name}{zoom} ";

fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

#[test]
fn status_token_marks_blocked_and_working_independent_of_focus() {
    let look = TabLook {
        label: Some("{status}|{number}".into()),
        ..unstyled_tab_look()
    };
    let projected = snapshot();
    for (status, mark) in [
        (AgentStatus::Blocked, "!"),
        (AgentStatus::Working, "*"),
        (AgentStatus::Idle, " "),
        (AgentStatus::Done, " "),
        (AgentStatus::Unknown, " "),
    ] {
        for focused in [false, true] {
            let tab = ClientShellTab {
                agent_status: status,
                focused,
                ..tab(1, "1")
            };
            assert_eq!(
                look.label(&tab, &projected),
                format!("{mark}|1"),
                "{status:?}"
            );
            assert_eq!(
                look.width(&tab, &projected),
                3,
                "one reserved cell: {status:?}"
            );
        }
    }
}

#[test]
fn status_token_is_opt_in() {
    let projected = snapshot();
    let blocked = ClientShellTab {
        agent_status: AgentStatus::Blocked,
        ..tab(1, "1")
    };
    assert_eq!(unstyled_tab_look().label(&blocked, &projected), "1");
    let fixture = TabLook::from_ui(&dot_configs_config().apollo.ui);
    assert!(!fixture.label(&blocked, &projected).contains('!'));
}

fn status_space() -> ClientShellSnapshot {
    let mut projected = numbered_snapshot(3, 1);
    projected.panes = vec![
        pane("p1", "tab_1", Some("/tmp/demo/apollo-tui"), true),
        pane("p2", "tab_2", Some("/tmp/demo/apollo-tui"), false),
        pane("p3", "tab_3", Some("/tmp/demo/apollo-tui"), false),
    ];
    projected.tabs[1].agent_status = AgentStatus::Blocked;
    projected.tabs[2].agent_status = AgentStatus::Working;
    projected
}

fn status_config() -> Config {
    let mut config = dot_configs_config();
    config.apollo.ui.tab_label = Some(STATUS_LABEL.into());
    config
}

/// Cap, space, icon, then the status cell.
fn mark_cell(state: &ClientShellState, frame: &FrameData, tab_id: &str) -> ratatui::buffer::Cell {
    let rect = hit(state, tab_id);
    cell(frame, rect.x + 3, rect.y)
}

#[test]
fn status_mark_stays_when_a_blocked_tab_is_selected() {
    let mut state = row_state(&status_config(), status_space());
    let frame = state.compose(120, 20).expect("frame").frame;
    let before = tab_rects(&state);
    let body = cell(&frame, hit(&state, "tab_2").x + 1, 19);
    assert_eq!(body.bg, rgb(0xfb4934), "unselected blocked: the bell fill");
    let mark = mark_cell(&state, &frame, "tab_2");
    assert_eq!(mark.symbol(), "!");
    assert_eq!(
        (mark.fg, mark.bg),
        (rgb(0x141617), rgb(0xfb4934)),
        "a red mark on the red bell fill would vanish: it takes the tab fg"
    );
    let working = mark_cell(&state, &frame, "tab_3");
    assert_eq!(working.symbol(), "*");
    assert_eq!(
        (working.fg, working.bg),
        (rgb(0xfb4934), rgb(0x141617)),
        "activity.fg"
    );
    assert_eq!(
        mark_cell(&state, &frame, "tab_1").symbol(),
        " ",
        "idle: a blank cell"
    );

    let mut selected = status_space();
    for tab in &mut selected.tabs {
        tab.focused = tab.tab_id == "tab_2";
    }
    selected.focused_tab_id = Some("tab_2".into());
    selected.workspaces[0].active_tab_id = "tab_2".into();
    selected.revision = 2;
    state.set_snapshot(Box::new(selected));
    state.set_pane_surface(PaneSurfaceFrame {
        projection_revision: 2,
        ..surface()
    });
    let frame = state.compose(120, 20).expect("frame").frame;
    assert_eq!(
        tab_rects(&state),
        before,
        "status changes never shift titles"
    );
    let body = cell(&frame, hit(&state, "tab_2").x + 1, 19);
    assert_eq!(body.bg, rgb(0x83a598), "selected: the teal fill");
    let mark = mark_cell(&state, &frame, "tab_2");
    assert_eq!(mark.symbol(), "!", "the blocked mark stays when selected");
    assert_eq!(
        (mark.fg, mark.bg, mark.modifier),
        (rgb(0xfb4934), rgb(0x83a598), Modifier::BOLD),
        "bell.bg as fg on the tab's own bg"
    );
}

#[test]
fn status_change_keeps_tab_widths() {
    let look = TabLook::from_ui(&status_config().apollo.ui);
    let mut projected = status_space();
    let widths = |projected: &ClientShellSnapshot| {
        projected
            .tabs
            .iter()
            .map(|tab| look.width(tab, projected))
            .collect::<Vec<_>>()
    };
    let before = widths(&projected);
    for tab in &mut projected.tabs {
        tab.agent_status = AgentStatus::Idle;
    }
    assert_eq!(widths(&projected), before);
}

/// The status target: the dot-configs config with [`STATUS_LABEL`] at
/// 120x20; tab 1 (claude) is selected and blocked, tab 2 is renamed and
/// idle, tab 3 is working.
pub(super) fn status_target(prefix: bool) -> (ClientShellState, FrameData) {
    let (mut state, _) = full_target(prefix);
    state.config.tab_look = TabLook::from_ui(&status_config().apollo.ui);
    let mut projected = state.snapshot.as_deref().expect("snapshot").clone();
    // The client derives a tab's status from its agents.
    projected.tabs[0].agent_status = AgentStatus::Blocked;
    projected.agents[0].agent_status = AgentStatus::Blocked;
    projected.tabs[2].agent_status = AgentStatus::Working;
    projected.revision = 2;
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(PaneSurfaceFrame {
        projection_revision: 2,
        ..surface()
    });
    let frame = state.compose(120, 20).expect("status target frame").frame;
    (state, frame)
}

pub(super) fn want_status_row(prefix: bool) -> Vec<Want> {
    let (chrome, yellow, blue, dim, muted, red) = (
        rgb(0x141617),
        rgb(0xfabd2f),
        rgb(0x83a598),
        rgb(0x928374),
        rgb(0xd5c4a1),
        rgb(0xfb4934),
    );
    let mut row: Vec<Want> = Vec::new();
    let mut put = |text: &str, fg: Color, bg: Color, bold: bool| {
        row.extend(text.chars().map(|c| (c.to_string(), fg, bg, bold)));
    };
    let tab = |put: &mut dyn FnMut(&str, Color, Color, bool),
               icon: &str,
               mark: (&str, Color),
               name: &str,
               (fg, bg, bold): (Color, Color, bool)| {
        put("\u{e0ba}", bg, chrome, false);
        put(&format!(" {icon}"), fg, bg, bold);
        put(mark.0, mark.1, bg, bold);
        put(&format!(" {name} "), fg, bg, bold);
        put("\u{e0bc}", bg, chrome, false);
    };
    let (session, bg) = if prefix {
        (" Command Mode ", red)
    } else {
        (" apollo ", yellow)
    };
    put("\u{e0ba}", bg, chrome, false);
    put(session, chrome, bg, true);
    put("\u{e0bc}", bg, chrome, false);
    put(" ", Color::Reset, chrome, false);
    tab(
        &mut put,
        "\u{f0e7}",
        ("!", red),
        "apollo-tui #1",
        (chrome, blue, true),
    );
    put(" ", Color::Reset, chrome, false);
    tab(
        &mut put,
        "\u{f120}",
        (" ", dim),
        "fix login #2",
        (dim, chrome, false),
    );
    put(" ", Color::Reset, chrome, false);
    tab(
        &mut put,
        "\u{f120}",
        ("*", red),
        "apollo-tui #3",
        (red, chrome, true),
    );
    let used = row.len();
    let right = 9;
    let mut put = |text: &str, fg: Color, bg: Color, bold: bool| {
        row.extend(text.chars().map(|c| (c.to_string(), fg, bg, bold)));
    };
    put(&" ".repeat(120 - used - right), Color::Reset, chrome, false);
    put("\u{e0ba}", chrome, chrome, false);
    put(" 09:05 ", muted, chrome, false);
    put("\u{e0bc}", chrome, chrome, false);
    row
}

#[test]
fn status_target_bottom_row() {
    for prefix in [false, true] {
        let (_, frame) = status_target(prefix);
        assert_row(&got_row(&frame, 19), &want_status_row(prefix));
    }
}

fn fit_text(
    look: &TabLook,
    tab: &ClientShellTab,
    projected: &ClientShellSnapshot,
    max: u16,
) -> Option<String> {
    look.fit_label(tab, projected, max)
        .map(|fitted| fitted.text())
}

#[test]
fn narrow_fit_truncates_the_name_and_keeps_the_number_and_zoom() {
    let look = TabLook {
        label: Some(STATUS_LABEL.into()),
        icons: [("default".to_string(), "X".to_string())].into(),
        ..unstyled_tab_look()
    };
    let mut projected = snapshot();
    projected.panes[0].cwd = Some("/tmp/demo/apollo-tui".into());
    let zoomed = ClientShellTab {
        zoomed: true,
        focused: true,
        ..tab(1, "1")
    };
    let full = " X  apollo-tui #1 ZOOM ";
    assert_eq!(look.label(&zoomed, &projected), full);
    assert_eq!(
        fit_text(&look, &zoomed, &projected, 40).as_deref(),
        Some(full)
    );
    assert_eq!(
        fit_text(&look, &zoomed, &projected, 23).as_deref(),
        Some(full)
    );
    assert_eq!(
        fit_text(&look, &zoomed, &projected, 16).as_deref(),
        Some(" X  ap… #1 ZOOM ")
    );
    assert_eq!(
        fit_text(&look, &zoomed, &projected, 14).as_deref(),
        Some(" X  … #1 ZOOM ")
    );
    assert_eq!(
        fit_text(&look, &zoomed, &projected, 13),
        None,
        "no room for the number"
    );
    let wide = ClientShellTab {
        custom_label: true,
        ..tab(2, "字字字")
    };
    assert_eq!(
        fit_text(&look, &wide, &projected, 12).as_deref(),
        Some(" X  字… #2 "),
        "wide glyphs cut on a cell boundary"
    );
}

/// `count` unnamed tabs in one workspace, each with a pane in `cwd`.
fn narrow_space(count: usize, focused: usize, cwd: &str) -> ClientShellSnapshot {
    let mut projected = numbered_snapshot(count, focused);
    projected.panes = (1..=count)
        .map(|number| {
            pane(
                &format!("p{number}"),
                &format!("tab_{number}"),
                Some(cwd),
                number == focused,
            )
        })
        .collect();
    projected.focused_pane_id = Some(format!("p{focused}"));
    projected
}

#[test]
fn narrow_80_columns_keep_every_number_and_the_focused_tab() {
    for (name, config) in [
        ("fixture", dot_configs_config()),
        ("status", status_config()),
    ] {
        for focused in 1..=8 {
            let projected = narrow_space(8, focused, "/tmp/demo/apollo");
            let look = TabLook::from_ui(&config.apollo.ui);
            let focused_width = look.width(&projected.tabs[focused - 1], &projected);
            let mut state = row_state(&config, projected);
            let frame = state.compose(80, 24).expect("narrow frame").frame;
            let bar = state.layout(80, 24).tab_bar;
            assert_eq!(bar.width, 80, "{name}");
            assert!(state.hits.tabs.len() >= 2, "{name} {focused}");
            for (rect, tab_id) in &state.hits.tabs {
                let number = tab_id.trim_start_matches("tab_");
                let drawn = text(&frame, *rect);
                assert!(
                    drawn.contains(&format!(" #{number} ")),
                    "{name} focus {focused}: {tab_id} keeps its number: {drawn:?}"
                );
                assert!(
                    drawn.starts_with('\u{e0ba}') && drawn.ends_with('\u{e0bc}'),
                    "{name}: {drawn:?}"
                );
            }
            assert_eq!(
                hit(&state, &format!("tab_{focused}")).width,
                focused_width,
                "{name}: focused tab {focused} is fully visible"
            );
        }
    }
    // The PREFIX pill's cells leave a tab only part of its width.
    let mut config = dot_configs_config();
    let right = config.apollo.ui.tab_bar_right.as_mut();
    right.expect("right pills").insert(0, prefix_pill());
    let projected = narrow_space(8, 5, "/tmp/demo/apollo");
    let mut state = row_state(&config, projected);
    let frame = state.compose(80, 24).expect("narrow frame").frame;
    let shown = state
        .hits
        .tabs
        .iter()
        .map(|(rect, _)| text(&frame, *rect))
        .collect::<Vec<_>>();
    assert!(
        shown.iter().any(|drawn| drawn.contains('…')),
        "a clipped tab shrinks its name: {shown:?}"
    );
}

// ---- Lane C QA cycle 1 ----

#[test]
fn qa1_apollo_bin_config_ignores_apollo_ui_at_startup_and_reload() {
    use super::super::pills::PillBar;
    let mut config = dot_configs_config();
    // The shipped client look now matches dot-configs; use a distinct override.
    config.apollo.ui.tab_label = Some("custom {number}".into());
    config.apollo.ui.tab_bar_right = Some(vec![text_pill("custom")]);
    let stock = ClientShellConfig::from_config_for(&config, false);
    let default_pills = PillBar::from_ui(&Config::default().apollo.ui);
    assert_eq!(stock.tab_look, TabLook::default());
    assert_eq!(stock.pills, default_pills);
    let mut reloaded = ClientShellConfig::from_config_for(&Config::default(), false);
    reloaded.apply_live_config(&config, &[], &[]);
    assert_eq!(
        reloaded.tab_look,
        TabLook::default(),
        "a reload ignores client-only overrides"
    );
    assert_eq!(reloaded.pills, default_pills);
    let apollo = ClientShellConfig::from_config_for(&config, true);
    assert_ne!(apollo.tab_look, TabLook::default());
    let built = ClientShellConfig::from_config(&config);
    assert_eq!(
        built.tab_look == apollo.tab_look,
        crate::brand::IS_APOLLO,
        "from_config follows the binary"
    );
}

#[test]
fn qa2_hash_number_is_the_position_prefix_n_selects() {
    let mut projected = numbered_snapshot(3, 2);
    projected.tabs.remove(0);
    let mut state = row_state(&dot_configs_config(), projected);
    let (frame, _) = compose_row(&mut state);
    let first = text(&frame, hit(&state, "tab_2"));
    assert!(
        first.contains(" #1 "),
        "the first remaining tab is #1: {first:?}"
    );
    let second = text(&frame, hit(&state, "tab_3"));
    assert!(second.contains(" #2 "), "{second:?}");
    let Some(crate::api::schema::Method::TabFocus(target)) =
        state.endpoint_method_for_action(crate::input::KeybindAction::SwitchTab(0))
    else {
        panic!("prefix+1 focuses a tab");
    };
    assert_eq!(target.tab_id, "tab_2", "#1 is the tab prefix+1 selects");
}

fn ssh_profile(session: &str) -> crate::client::endpoint::SavedSshEndpoint {
    crate::client::endpoint::SavedSshEndpoint {
        id: crate::client::endpoint::ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "dev@build.example".into(),
        session: session.into(),
        enabled: true,
    }
}

/// Makes an SSH endpoint whose session is `session` the active one.
fn switch_to_ssh(state: &mut ClientShellState, session: &str, projected: ClientShellSnapshot) {
    let profile = ssh_profile(session);
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);
    let mut remote = projected;
    remote.boot_id = "remote-boot".into();
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));
    assert!(state.activate_endpoint_projection(&endpoint_id));
    let mut remote_surface = surface();
    remote_surface.boot_id = "remote-boot".into();
    state.set_pane_surface(remote_surface);
}

fn bar_text(state: &mut ClientShellState) -> String {
    let (frame, bar) = compose_row(state);
    text(&frame, bar)
}

#[test]
fn qa3_tilde_only_for_local_panes() {
    let mut projected = numbered_snapshot(1, 1);
    projected.panes[0].cwd = Some("/home/ann".into());
    let mut state = row_state(&dot_configs_config(), projected.clone());
    state.config.tab_look.home = Some("/home/ann".into());
    let row = bar_text(&mut state);
    assert!(row.contains(" ~ #1 "), "a local pane at home: {row:?}");
    state.config.keybinding_source = ClientShellKeybindingSource::RemoteLocal;
    let row = bar_text(&mut state);
    assert!(row.contains(" ann #1 "), "a remote-client process: {row:?}");
    state.config.keybinding_source = ClientShellKeybindingSource::Local;
    switch_to_ssh(&mut state, "build", projected);
    let row = bar_text(&mut state);
    assert!(row.contains(" ann #1 "), "an SSH endpoint: {row:?}");
}

#[test]
fn qa4_non_ascii_colours_fall_back_to_stock_without_panic() {
    use super::super::tab_look::parse_ui_colour;
    assert_eq!(
        parse_ui_colour("#\u{ff11}\u{ff12}"),
        None,
        "fullwidth digits"
    );
    assert_eq!(parse_ui_colour("#83a598"), Some(rgb(0x83a598)));
    assert_eq!(
        parse_ui_colour(" #ABC "),
        Some(Color::Rgb(0xaa, 0xbb, 0xcc))
    );
    assert_eq!(parse_ui_colour("rgb(1, 2, 3)"), Some(Color::Rgb(1, 2, 3)));
    assert_eq!(parse_ui_colour("Blue"), Some(Color::Blue));
    assert_eq!(parse_ui_colour("default"), Some(Color::Reset));
    for bad in [
        "",
        "#12345",
        "#ggg",
        "rgb(1,2)",
        "rgb(1,2,300)",
        "bluish",
        "\u{ff42}lue",
    ] {
        assert_eq!(parse_ui_colour(bad), None, "{bad:?}");
    }
    let mut config = dot_configs_config();
    config.apollo.ui.tab_style.active.bg = Some("#\u{ff11}\u{ff12}".into());
    config.apollo.ui.tab_bar_left[0].bg = Some("#\u{ff11}\u{ff12}".into());
    let look = TabLook::from_ui(&config.apollo.ui);
    assert_eq!(look.active.bg, None, "a bad colour keeps stock");
    let mut state = row_state(&config, numbered_snapshot(2, 1));
    let row = bar_text(&mut state);
    assert!(row.contains("#1"), "{row:?}");
}

#[test]
fn qa5_session_pill_follows_the_active_endpoint() {
    let projected = numbered_snapshot(1, 1);
    let mut state = row_state(&dot_configs_config(), projected.clone());
    assert!(bar_text(&mut state).starts_with("\u{e0ba} apollo \u{e0bc}"));
    switch_to_ssh(&mut state, "build", projected);
    let row = bar_text(&mut state);
    assert!(row.starts_with("\u{e0ba} Remote \u{e0bc}"), "{row:?}");
    assert!(state.activate_endpoint_projection(&ClientEndpointId::Local));
    state.set_pane_surface(surface());
    let row = bar_text(&mut state);
    assert!(
        row.starts_with("\u{e0ba} apollo \u{e0bc}"),
        "back on Local: {row:?}"
    );
}

#[test]
fn qa7_long_session_is_truncated_not_dropped() {
    let name = "a-very-long-session-name-that-will-not-fit-at-80";
    assert_eq!(name.len(), 48);
    let mut state = row_state(
        &dot_configs_config(),
        narrow_space(8, 1, "/tmp/demo/apollo"),
    );
    state.local_host = name.into();
    let frame = state.compose(80, 24).expect("narrow frame").frame;
    let bar = state.layout(80, 24).tab_bar;
    let row = text(&frame, bar);
    let pill = format!("\u{e0ba} {}\u{2026} \u{e0bc}", &name[..18]);
    assert!(row.starts_with(&pill), "{row:?}");
    assert!(!state.hits.tabs.is_empty());
    for (rect, tab_id) in &state.hits.tabs {
        let number = tab_id.trim_start_matches("tab_");
        assert!(text(&frame, *rect).contains(&format!(" #{number} ")));
    }
}

#[test]
fn qa7_left_pills_shrink_when_the_right_side_is_wide() {
    let mut config = dot_configs_config();
    config.apollo.ui.tab_bar_right = Some(vec![text_pill(&"r".repeat(45))]);
    let mut state = row_state(&config, narrow_space(1, 1, "/tmp/demo/apollo"));
    state.local_host = "a-much-longer-session".into();
    let frame = state.compose(80, 24).expect("narrow frame").frame;
    let bar = state.layout(80, 24).tab_bar;
    let left: String = text(&frame, bar).chars().take(16).collect();
    assert_eq!(left, "\u{e0ba} a-much-long\u{2026} \u{e0bc}");
    assert_eq!(
        hit(&state, "tab_1").x,
        17,
        "tabs start after the shrunk pill"
    );
}

#[test]
fn qa8_blank_or_invisible_prefix_pill_keeps_the_stock_mode_bar() {
    for (prefix_text, fg, caps) in [(" ", "#d5c4a1", true), ("PREFIX", "#141617", false)] {
        let mut config = prefix_config(true, TabBarPositionConfig::Bottom);
        if !caps {
            config.apollo.ui.tab_caps = None;
        }
        let right = config
            .apollo
            .ui
            .tab_bar_right
            .as_mut()
            .expect("right pills");
        right[0].text = Some(prefix_text.into());
        right[0].fg = Some(fg.into());
        let mut state = prefix_state(&config);
        let (frame, _) = compose_row(&mut state);
        assert!(
            all_rows(&frame).contains("send prefix"),
            "{prefix_text:?} fg {fg}: the stock mode bar shows"
        );
    }
}

// ---- Lane C QA cycle 2 ----

#[test]
fn qa2_1_huge_config_strings_never_panic() {
    let mut config = dot_configs_config();
    config.ui.mobile_width_threshold = 0;
    let ui = &mut config.apollo.ui;
    ui.tab_caps = Some(["\u{e0ba}".repeat(32_768), "\u{e0bc}".repeat(32_768)]);
    ui.tab_separator = "-".repeat(40_000);
    ui.tab_zoom_text = "Z".repeat(50_000);
    ui.tab_label = Some(format!(
        "{}{{icon}}{{status}} {{name}}{{zoom}}",
        "L".repeat(70_000)
    ));
    ui.tab_icons.insert("default".into(), "I".repeat(70_000));
    ui.tab_bar_left[0].pad = 16;
    ui.tab_bar_right = Some(vec![text_pill(&"r".repeat(70_000)), text_pill("t")]);
    let look = TabLook::from_ui(&config.apollo.ui);
    let cells = super::super::tab_look::cell_width;
    let caps = look.caps.clone().expect("caps");
    assert!(
        cells(&caps[0]) <= 64 && cells(&caps[1]) <= 64,
        "caps clamped"
    );
    assert!(cells(&look.separator) <= 64 && cells(&look.zoom_text) <= 64);
    assert!(look.icons.values().all(|icon| cells(icon) <= 64));
    assert!(
        cells(look.label.as_deref().unwrap()) <= 256,
        "template clamped"
    );
    for mouse in [true, false] {
        let mut projected = narrow_space(12, 6, "/tmp/x");
        projected.tabs[5].zoomed = true;
        projected.tabs[2].agent_status = AgentStatus::Blocked;
        let mut state = row_state(&config, projected);
        state.config.mouse_capture = mouse;
        state.local_host = "s".repeat(100_000);
        for cols in 1..=200u16 {
            state.mode = if cols % 2 == 0 {
                ClientShellMode::Prefix
            } else {
                ClientShellMode::Terminal
            };
            let _ = state.compose(cols, 24);
        }
    }
}

#[test]
fn qa2_2_truncation_counts_graphemes_like_the_drawer() {
    let keycaps = "1\u{fe0f}\u{20e3}".repeat(15);
    let look = TabLook {
        label: Some("{name}".into()),
        ..unstyled_tab_look()
    };
    let projected = snapshot();
    let renamed = ClientShellTab {
        custom_label: true,
        ..tab(1, &keycaps)
    };
    let fitted = look
        .fit_label(&renamed, &projected, 17)
        .expect("fits in 17");
    let mut buffer = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 17, 1));
    super::super::render::put_text(&mut buffer, 0, 0, 17, &fitted.text(), Style::default());
    let drawn: String = (0..17)
        .map(|x| buffer[(x, 0)].symbol().to_owned())
        .collect();
    assert!(drawn.trim_end().ends_with(" #1"), "{drawn:?}");

    let mut projected = narrow_space(8, 3, "/tmp/demo/apollo");
    for tab in &mut projected.tabs {
        tab.custom_label = true;
        tab.label = keycaps.clone();
    }
    let mut state = row_state(&dot_configs_config(), projected);
    let frame = state.compose(80, 24).expect("frame").frame;
    // Each title is about 40 cells, so at 80 columns the focused tab is
    // whole and a neighbour is shown only if its cut `… #n` still fits.
    assert!(
        state.hits.tabs.iter().any(|(_, id)| id == "tab_3"),
        "the focused tab is shown"
    );
    for (rect, tab_id) in &state.hits.tabs {
        let number = tab_id.trim_start_matches("tab_");
        let shown = cell_text(&frame, *rect);
        assert!(
            shown.contains(&format!(" #{number} ")),
            "{tab_id}: {shown:?}"
        );
        assert!(shown.ends_with('\u{e0bc}'), "{tab_id}: {shown:?}");
    }
}

#[test]
fn qa2_3_overflow_marker_owns_its_cell() {
    for label in [None, Some(STATUS_LABEL)] {
        for mouse in [true, false] {
            for focused in [1, 6, 12] {
                let mut config = dot_configs_config();
                config.apollo.ui.tab_label = label.map(str::to_owned);
                let mut state =
                    row_state(&config, narrow_space(12, focused, "/tmp/demo/apollo-tui"));
                state.config.mouse_capture = mouse;
                let (frame, bar) = compose_row(&mut state);
                let case = format!("label={label:?} mouse={mouse} focused={focused}");
                let rects = tab_rects(&state);
                assert!(!rects.is_empty(), "{case}");
                for rect in &rects {
                    assert_eq!(cell(&frame, rect.x, rect.y).symbol(), "\u{e0ba}", "{case}");
                    assert_eq!(
                        cell(&frame, rect.right() - 1, rect.y).symbol(),
                        "\u{e0bc}",
                        "{case}"
                    );
                }
                // A templated name cut (`ap… #3`) is not the overflow marker.
                let name_cut = |x: u16| {
                    cell(&frame, x + 1, bar.y).symbol() == " "
                        && cell(&frame, x + 2, bar.y).symbol() == "#"
                };
                let inside = |x: u16| {
                    rects.iter().any(|rect| x >= rect.x && x < rect.right()) && !name_cut(x)
                };
                let ellipses = (bar.x..bar.right())
                    .filter(|x| cell(&frame, *x, bar.y).symbol() == "\u{2026}")
                    .collect::<Vec<_>>();
                assert!(
                    ellipses.iter().any(|x| !inside(*x)),
                    "{case}: a marker is drawn"
                );
                assert!(
                    ellipses.iter().all(|x| !inside(*x)),
                    "{case}: markers are not hits"
                );
            }
        }
    }
}

#[test]
fn qa2_4_prefix_needs_readable_text_not_just_caps() {
    let mut config = prefix_config(true, TabBarPositionConfig::Bottom);
    let right = config
        .apollo
        .ui
        .tab_bar_right
        .as_mut()
        .expect("right pills");
    // Caps take the pill bg (yellow) over the bar bg, so they stand out; the
    // text is yellow on yellow and cannot be read.
    right[0].fg = Some("#fabd2f".into());
    right[0].bg = Some("#fabd2f".into());
    let mut state = prefix_state(&config);
    let pill_style = Style::default().fg(rgb(0xfabd2f)).bg(rgb(0xfabd2f));
    let cap = TabLook::cap_style(pill_style, &state.config.palette);
    assert_ne!(cap.fg, cap.bg, "precondition: the caps are visible");
    let (frame, _) = compose_row(&mut state);
    assert_eq!(state.hits.tab_bar_prefix, Rect::default());
    assert!(
        all_rows(&frame).contains("send prefix"),
        "caps alone do not make PREFIX readable"
    );
}

#[test]
fn qa2_6_right_pills_do_not_reflow_when_prefix_toggles() {
    let mut config = prefix_config(true, TabBarPositionConfig::Bottom);
    config
        .apollo
        .ui
        .tab_bar_right
        .as_mut()
        .expect("right pills")
        .reverse();
    let render = |prefix: bool| {
        let mut state = row_state(&config, numbered_snapshot(2, 1));
        if prefix {
            state.mode = ClientShellMode::Prefix;
        }
        let (frame, bar) = compose_row(&mut state);
        let clock = cell_symbol_position(&frame, bar, "09:05").0;
        (text(&frame, bar), clock, tab_rects(&state))
    };
    let (off, off_clock, off_tabs) = render(false);
    let (on, on_clock, on_tabs) = render(true);
    assert!(
        on.contains("PREFIX") && !off.contains("PREFIX"),
        "{on:?} / {off:?}"
    );
    assert_eq!(off_clock, on_clock, "the clock column stays");
    assert_eq!(off_tabs, on_tabs);
    assert_eq!(
        off.matches('\u{e0ba}').count() + 1,
        on.matches('\u{e0ba}').count(),
        "the hidden PREFIX slot is blank, without caps"
    );
    assert_eq!(off.chars().count(), on.chars().count());
}

#[test]
fn qa2_7_right_session_pill_shrinks_like_the_left() {
    let mut config = dot_configs_config();
    config.apollo.ui.tab_bar_left.clear();
    config.apollo.ui.tab_bar_right = Some(vec![
        text_pill(&"r".repeat(45)),
        crate::config::ApolloPillConfig {
            kind: crate::config::ApolloPillKind::Session,
            pad: 1,
            bg: Some("#fabd2f".into()),
            ..text_pill("")
        },
    ]);
    let mut state = row_state(&config, narrow_space(1, 1, "/tmp/demo/apollo"));
    state.local_host = "a-much-longer-session".into();
    let frame = state.compose(80, 24).expect("narrow frame").frame;
    let bar = state.layout(80, 24).tab_bar;
    let row = text(&frame, bar);
    assert!(
        row.ends_with("\u{e0ba} a-much-long\u{2026} \u{e0bc}"),
        "{row:?}"
    );
    assert_eq!(state.hits.tabs.len(), 1);
}

#[test]
fn qa2_9_root_and_posix_backslash_folders() {
    assert_eq!(folder_name("/", Some("/")).as_deref(), Some("~"));
    assert_eq!(folder_name("/", Some("/home/ann")).as_deref(), Some("/"));
    assert_eq!(folder_name("//", None).as_deref(), Some("/"));
    assert_eq!(
        folder_name("/tmp/a\\b", Some("/home")).as_deref(),
        Some("a\\b")
    );
    assert_eq!(folder_name("/tmp/a\\b/", None).as_deref(), Some("a\\b"));
    assert_eq!(
        folder_name("\\\\server\\share\\dir", None).as_deref(),
        Some("dir")
    );
    assert_eq!(folder_name("C:\\x\\y", None).as_deref(), Some("y"));
    assert_eq!(folder_name("C:/x/y/", None).as_deref(), Some("y"));
    assert_eq!(
        folder_name("c:\\Users\\Ann\\", Some("C:\\Users\\ann")).as_deref(),
        Some("~")
    );
}

/// Final verify: layout and drawing agree on every grapheme, so ` #n` is
/// never lost (an Arabic ligature pair, a TAB, a huge title).
#[test]
fn final_names_draw_the_cells_layout_measured() {
    let look = TabLook {
        label: Some("{name}".into()),
        ..unstyled_tab_look()
    };
    let projected = snapshot();
    for (title, width) in [
        ("\u{644}\u{627}", 12),
        ("a\tb", 12),
        (&"x".repeat(65_535)[..], 12),
    ] {
        let renamed = ClientShellTab {
            custom_label: true,
            ..tab(1, title)
        };
        let fitted = look
            .fit_label(&renamed, &projected, width)
            .unwrap_or_else(|| look.pieces(&renamed, &projected));
        assert!(fitted.width() <= width, "{title:.8?}: {}", fitted.width());
        let mut buffer = ratatui::buffer::Buffer::empty(Rect::new(0, 0, width, 1));
        let mut x = 0;
        for piece in &fitted.pieces {
            x = super::super::render::put_cells(
                &mut buffer,
                x,
                0,
                width,
                &piece.text,
                Style::default(),
            );
        }
        let drawn: String = (0..width)
            .map(|x| buffer[(x, 0)].symbol().to_owned())
            .collect();
        assert!(drawn.trim_end().ends_with(" #1"), "{title:.8?}: {drawn:?}");
    }
}

/// Final verify: in a strip too narrow to reserve marker cells, a shaped
/// look draws no `…` over a cap.
#[test]
fn final_no_marker_without_its_reserved_cell() {
    for width in 8..17u16 {
        let mut config = dot_configs_config();
        config.apollo.ui.tab_bar_new_tab_button = false;
        config.apollo.ui.tab_bar_left = Vec::new();
        config.apollo.ui.tab_bar_right = Some(Vec::new());
        config.apollo.ui.tab_label = Some(" {name} ".into());
        config.ui.mobile_width_threshold = 0;
        let mut projected = narrow_space(3, 1, "/tmp/demo/x");
        projected.tabs[0].custom_label = true;
        projected.tabs[0].label = "a-long-first-tab-name".into();
        let mut state = row_state(&config, projected);
        state.config.mouse_capture = true;
        let frame = state.compose(width, 6).expect("frame").frame;
        for (rect, id) in &state.hits.tabs {
            assert_eq!(
                cell(&frame, rect.right() - 1, rect.y).symbol(),
                "\u{e0bc}",
                "width={width} {id}: a marker covers the right cap"
            );
        }
    }
}

/// Final verify: a PREFIX that draws no cell (U+200B) keeps the stock hint.
#[test]
fn final_zero_width_prefix_keeps_the_mode_bar() {
    let mut config = prefix_config(true, TabBarPositionConfig::Bottom);
    let right = config
        .apollo
        .ui
        .tab_bar_right
        .as_mut()
        .expect("right pills");
    right[0].text = Some("\u{200b}".into());
    let mut state = prefix_state(&config);
    let (frame, _) = compose_row(&mut state);
    assert_eq!(state.hits.tab_bar_prefix, Rect::default());
    assert!(all_rows(&frame).contains("send prefix"));
}

#[test]
fn automatic_title_uses_only_its_focused_split_agent_or_folder() {
    let mut s = two_tabs();
    s.focused_tab_id = Some("tab_2".into());
    s.focused_pane_id = Some("p3".into());
    let mut idle = agent("p2", "tab_2", "pi");
    idle.name = Some("Wrong split".into());
    let mut active = agent("p3", "tab_2", "pi");
    active.name = Some("Agent Hello".into());
    s.agents = vec![idle, active];
    assert_eq!(titles(&s, None), ["api #1", "Agent Hello #2", "notes #3"]);
    s.agents.pop();
    assert_eq!(titles(&s, None)[1], "src #2");
}

#[test]
fn endpoint_tab_focus_is_atomic_across_machines_revisions_and_reconnects() {
    use crate::protocol::endpoint::{EndpointSnapshot, SessionFacts};
    let mut snapshot = two_tabs();
    snapshot.panes[1].focused = false;
    snapshot.panes[2].focused = false;
    let mut a = agent("p3", "tab_2", "claude");
    a.name = Some("Agent Hello".into());
    snapshot.agents = vec![a];
    let mut s = row_state(&dot_configs_config(), snapshot.clone());
    let msg = |boot: &str, rev: u64, host: &str, focus: &str| {
        let mut core = snapshot.clone();
        core.boot_id = boot.into();
        core.revision = rev;
        EndpointSnapshot {
            core,
            session_facts: Some(SessionFacts {
                hostname: Some(host.into()),
                tab_focus: [("tab_2".into(), focus.into())].into(),
                detached_agents: Vec::new(),
                ..Default::default()
            }),
        }
    };
    let local = ClientEndpointId::Local;
    let remote = ssh_profile("not-a-host");
    let rid = ClientEndpointId::Ssh(remote.id.clone());
    s.set_endpoint_catalog(&[remote]);
    s.set_endpoint_status(&rid, ClientEndpointStatus::Online);
    s.install_endpoint_snapshot(&local, 1, msg("boot-1", 4, "orbit", "p3"), true);
    let labels = |s: &ClientShellState| {
        let p = s.snapshot.as_ref().unwrap();
        s.config.tab_look.label(&p.tabs[1], p)
    };
    assert!(labels(&s).contains("Agent Hello #2"));
    assert_eq!(s.active_session(), "orbit");
    s.install_endpoint_snapshot(&rid, 2, msg("remote", 1, "build01", "p2"), false);
    assert!(labels(&s).contains("Agent Hello #2"));
    assert_eq!(s.active_session(), "orbit");
    assert!(s.activate_endpoint_projection(&rid));
    assert!(labels(&s).contains("web #2"));
    assert!(
        labels(&s).contains("\u{f120}"),
        "known plain split must use the terminal icon: {}",
        labels(&s)
    );
    assert_eq!(s.active_session(), "build01");
    s.install_endpoint_snapshot(&rid, 2, msg("remote", 3, "build01", "p3"), true);
    s.install_endpoint_snapshot(&rid, 2, msg("remote", 2, "wrong", "p2"), true);
    assert!(labels(&s).contains("Agent Hello #2"));
    assert_eq!(s.active_session(), "build01");
    s.install_endpoint_snapshot(&rid, 2, msg("remote", 4, "pending-host", "p2"), false);
    assert!(labels(&s).contains("Agent Hello #2"));
    assert_eq!(
        s.active_session(),
        "build01",
        "cached metadata must not change the displayed host before its surface activates"
    );
    let mut legacy = msg("new-boot", 1, "unused", "p3");
    legacy.session_facts = None;
    s.install_endpoint_snapshot(&rid, 3, legacy, true);
    assert!(labels(&s).contains("web #2"));
    assert_eq!(s.active_session(), "Remote");
    assert!(s.activate_endpoint_projection(&local));
    assert!(labels(&s).contains("Agent Hello #2"));
    assert_eq!(s.active_session(), "orbit");
}

#[test]
fn v022_tab_name_lifecycle_keeps_custom_alias_default_priority_across_clients() {
    use crate::protocol::endpoint::{EndpointSnapshot, SessionFacts};
    let mut snapshot = two_tabs();
    let mut agent = agent("p3", "tab_2", "claude");
    agent.name = Some("Builder".into());
    snapshot.agents = vec![agent];
    let mut clients = [row_state(&dot_configs_config(), snapshot.clone()), row_state(&dot_configs_config(), snapshot.clone())];
    for (revision, (custom, alias, alive, expected)) in (10..).zip([
        (None, Some("Builder"), true, "Builder #2"),
        (None, Some("Renamed"), true, "Renamed #2"),
        (Some("Code review"), Some("Again"), true, "Code review #2"),
        (Some("Code review"), None, false, "Code review #2"),
        (None, None, false, "src #2"),
    ]) {
        let mut core = snapshot.clone();
        core.revision = revision;
        core.tabs[1].custom_label = custom.is_some();
        if let Some(name) = custom { core.tabs[1].label = name.into(); }
        if alive { core.agents[0].name = alias.map(str::to_owned); } else { core.agents.clear(); }
        let facts = SessionFacts {
            tab_focus: [("tab_2".into(), "p3".into())].into(),
            agent_details: [("p3".into(), crate::api::schema::AgentDetails { native_name: Some("Native must not win".into()) })].into(),
            ..Default::default()
        };
        for client in &mut clients {
            client.install_endpoint_snapshot(&ClientEndpointId::Local, 1, EndpointSnapshot { core: core.clone(), session_facts: Some(facts.clone()) }, true);
            let shown = client.snapshot.as_ref().unwrap();
            assert!(client.config.tab_look.label(&shown.tabs[1], shown).contains(expected), "{expected}");
        }
    }
}

#[test]
fn split_tab_names_do_not_trust_ambiguous_moved_or_unnamed_agents() {
    use crate::protocol::endpoint::SessionFacts;
    let mut s = two_tabs();
    s.panes[2].focused = false;
    let mut a = agent("p3", "tab_2", "pi");
    a.name = Some("named".into());
    s.agents = vec![a.clone()];
    let facts = SessionFacts {
        hostname: None,
        tab_focus: [("tab_2".into(), "p3".into())].into(),
        detached_agents: Vec::new(),
        ..Default::default()
    };
    let label = |s: &ClientShellSnapshot, f: Option<&SessionFacts>| {
        let look = TabLook {
            label: Some("{name}".into()),
            titles: Some(std::sync::Arc::new(
                super::super::tab_look::TabTitles::project(s, f),
            )),
            ..Default::default()
        };
        look.label(&s.tabs[1], s)
    };
    assert_eq!(label(&s, None), "web #2");
    assert_eq!(label(&s, Some(&facts)), "named #2");
    s.agents.push(a);
    assert_eq!(label(&s, Some(&facts)), "src #2");
    s.agents.pop();
    s.agents[0].workspace_id = "other".into();
    assert_eq!(label(&s, Some(&facts)), "src #2");
    s.agents[0].workspace_id = "ws_1".into();
    s.agents[0].name = None;
    assert_eq!(label(&s, Some(&facts)), "src #2");
    s.tabs[1].custom_label = true;
    s.tabs[1].label = "Review".into();
    assert_eq!(label(&s, Some(&facts)), "Review #2");
}
