//! apollo tab look: label template, U3 tab titles, caps and styles. Reads only
//! stock herdr 0.9.5 wire fields.

use super::*;

use ratatui::style::Color;

use super::super::tab_look::{folder_name, tab_title, TabAttention, TabLook, TabLookStyle};

/// The config dot-configs generates (install.sh `herdr_tui_generate`).
pub(super) fn dot_configs_config() -> Config {
    toml::from_str(super::DOT_CONFIGS_HERDR).expect("dot-configs herdr config parses")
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
    assert_eq!(titles(&tab_space(4), Some("/home/ann"))[3], "w #4");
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
    assert_eq!(titles(&projected, None), ["src #1", "src #2", "notes #3"]);
    projected.panes[2].cwd = Some("/w/docs".into());
    assert_eq!(titles(&projected, None), ["docs #1", "docs #2", "notes #3"]);
    projected.workspaces[0].label = "Work".into();
    projected.workspaces[0].custom_label = true;
    assert_eq!(titles(&projected, None), ["Work #1", "Work #2", "notes #3"]);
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
        "web #1",
        "else the active tab's first pane"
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
        "dot-configs #1",
        "else the workspace label"
    );
    projected.panes.clear();
    assert_eq!(title(&projected), "dot-configs #1");
}

#[test]
fn u3_folder_name_vectors() {
    let home = Some("/home/ann");
    assert_eq!(
        folder_name("/home/ann/Public/herdr-config", home).as_deref(),
        Some("herdr-config")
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
    assert_eq!(folder_name("/", home), None);
    assert_eq!(folder_name("", home), None);
}

#[test]
fn template_tokens_number_name_zoom() {
    let look = TabLook {
        label: Some("{number}:{name}{zoom}".into()),
        ..TabLook::default()
    };
    let mut projected = snapshot();
    let work = ClientShellTab {
        custom_label: true,
        zoomed: true,
        ..tab(3, "work")
    };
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
        ..TabLook::default()
    };
    let projected = snapshot();
    let one = tab(1, "1");
    assert_eq!(look.width(&one, &projected), 1);
    look.caps = Some(["\u{e0ba}".into(), "\u{e0bc}".into()]);
    assert_eq!(look.width(&one, &projected), 3);
    assert_eq!(
        TabLook::default().width(&one, &projected),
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
    let look = TabLook::default();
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
    assert_eq!(look.label, None);
    assert_eq!(look.caps, None);
    assert_eq!(look.separator, " ");
    assert!(look.new_tab_button);
    assert_eq!(look.active, TabLookStyle::default());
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
        ..TabLook::default()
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
fn unset_styles_are_stock() {
    let palette = palette();
    let look = TabLook::default();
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
        ..TabLook::default()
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
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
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

    let mut stock = shell_with(&Config::default());
    assert!(!stock.tick_pill_clock(start, || panic!("no datetime pill: no clock read")));
    assert_eq!(stock.pill_clock, None);
}

#[test]
fn startup_and_reload_set_the_pills() {
    let defaults = ClientShellConfig::from_config(&Config::default());
    assert_eq!(defaults.pills, super::super::pills::PillBar::default());
    let config = dot_configs_config();
    let startup = ClientShellConfig::from_config(&config);
    assert_eq!(
        startup.pills,
        super::super::pills::PillBar::from_ui(&config.apollo.ui)
    );
    assert_eq!(startup.pills.left.len(), 1);
    assert_eq!(startup.pills.right.as_ref().map(Vec::len), Some(2));

    let mut shell = ClientShellConfig::from_config(&Config::default());
    shell.apply_live_config(&config, &[], &[]);
    assert_eq!(shell.pills, startup.pills);
    shell.apply_live_config(&Config::default(), &[], &["apollo".to_owned()]);
    assert_eq!(
        shell.pills, startup.pills,
        "an invalid [apollo] keeps the pills"
    );
    shell.apply_live_config(&Config::default(), &[], &[]);
    assert_eq!(shell.pills, super::super::pills::PillBar::default());
}
