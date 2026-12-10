//! Golden captures of the untouched upstream tab bar (master e8d7d970, the
//! base apollo forks; the `v095_` fixture names predate that base). With no
//! other `[apollo.ui]` overrides and explicit legacy geometry and palette,
//! the legacy renderer must draw the same cells and send the same host bytes.
//! Regenerate only from untouched e8d7d970 with
//! `APOLLO_WRITE_GOLDEN=1`.

use super::*;

const COLS: u16 = 106;
const ROWS: u16 = 24;

fn stock_geometry() -> Config {
    crate::config::config_with_apollo_for_test(
        "[theme]\nname='catppuccin'\n[ui]\nsidebar_width=26\nsidebar_start_collapsed=false\nsidebar_collapsed_mode='compact'\npane_outer_borders=true\npane_gaps=true\ntab_bar_position='top'\n[apollo.ui]\nsidebar_side='left'",
    )
}

fn legacy_capture_config(source: &Config, apollo: bool) -> ClientShellConfig {
    let mut config = ClientShellConfig::from_config_for(source, apollo);
    if !apollo {
        // Binary defaults now differ; pin the unchanged renderer inputs captured upstream.
        config.tab_look = super::tab_look::unstyled_tab_look();
        config.pills = super::super::pills::PillBar::default();
    }
    config
}

/// Every cell of every row as `symbol|fg|bg|modifier` (colors and modifier in hex).
fn styled_rows(frame: &FrameData) -> Vec<Vec<String>> {
    frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| {
                    format!(
                        "{}|{:08x}|{:08x}|{:04x}",
                        cell.symbol, cell.fg, cell.bg, cell.modifier
                    )
                })
                .collect()
        })
        .collect()
}

/// A shell with `tabs` tabs. Past one tab, tab 7 is focused, tab 5 is zoomed
/// and every third tab has a custom label.
pub(super) fn tab_state(
    tabs: usize,
    mouse: bool,
    position: TabBarPositionConfig,
) -> ClientShellState {
    tab_state_for(
        tabs,
        mouse,
        position,
        &Config::default(),
        crate::brand::IS_APOLLO,
    )
}

/// [`tab_state`] on `source`, as the apollo (`apollo = false`) or apollo bin.
fn tab_state_for(
    tabs: usize,
    mouse: bool,
    position: TabBarPositionConfig,
    source: &Config,
    apollo: bool,
) -> ClientShellState {
    let mut projected = snapshot();
    let base = projected.tabs[0].clone();
    for number in 2..=tabs {
        projected.tabs.push(ClientShellTab {
            tab_id: format!("tab_{number}"),
            number,
            label: if number % 3 == 0 {
                format!("work {number}")
            } else {
                number.to_string()
            },
            custom_label: number % 3 == 0,
            zoomed: number == 5,
            focused: false,
            ..base.clone()
        });
    }
    if tabs > 1 {
        for tab in &mut projected.tabs {
            tab.focused = tab.tab_id == "tab_7";
        }
        projected.focused_tab_id = Some("tab_7".into());
        projected.workspaces[0].active_tab_id = "tab_7".into();
    }
    let mut config = legacy_capture_config(source, apollo);
    config.mouse_capture = mouse;
    config.tab_bar_position = position;
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state
}

/// Tab rows at 106x24 for one and twelve tabs, mouse capture on and off, bar
/// on top and bottom. One styled cell per line, then the tab hit rects.
fn upstream_tab_row_capture() -> String {
    tab_row_capture(&stock_geometry(), false)
}

fn tab_row_capture(base: &Config, apollo: bool) -> String {
    let mut out = String::new();
    for position in [TabBarPositionConfig::Top, TabBarPositionConfig::Bottom] {
        for tabs in [1usize, 12] {
            for mouse in [true, false] {
                let mut state = tab_state_for(tabs, mouse, position, base, apollo);
                let frame = state.compose(COLS, ROWS).expect("tab row frame");
                let bar = state.layout(COLS, ROWS).tab_bar;
                out.push_str(&format!(
                    "== position={position:?} tabs={tabs} mouse={mouse} bar={},{} {}x{}\n",
                    bar.x, bar.y, bar.width, bar.height
                ));
                let rows = styled_rows(&frame);
                for cell in &rows[bar.y as usize][bar.x as usize..bar.right() as usize] {
                    out.push_str(cell);
                    out.push('\n');
                }
                for (rect, tab_id) in &state.hits.tabs {
                    out.push_str(&format!(
                        "hit tab {tab_id} {},{} {}x{}\n",
                        rect.x, rect.y, rect.width, rect.height
                    ));
                }
                for (name, rect) in [
                    ("new_tab", state.hits.new_tab),
                    ("scroll_left", state.hits.tab_scroll_left),
                    ("scroll_right", state.hits.tab_scroll_right),
                ] {
                    out.push_str(&format!(
                        "hit {name} {},{} {}x{}\n",
                        rect.x, rect.y, rect.width, rect.height
                    ));
                }
            }
        }
    }
    out
}

/// The full first-frame host bytes for the twelve-tab shell, mouse capture on
/// and off: the frame through the final sync-output end as hex (64 bytes per
/// line), then the bytes after it on an `after_sync` line.
fn host_bytes_capture() -> String {
    host_bytes_capture_for(&stock_geometry(), false, None)
}

/// `host_bytes_capture` with `[apollo.ui]` applied to a client that owns the
/// composed shell, so the frame writer sees the real pane rects.
fn host_bytes_capture_with(ui: &crate::config::ApolloUiConfig) -> String {
    host_bytes_capture_for(&stock_geometry(), crate::brand::IS_APOLLO, Some(ui))
}

/// The capture with `base` config, the brand passed in, and an optional
/// `[apollo.ui]` table for the client frame writer (lane B links).
fn host_bytes_capture_for(
    base: &Config,
    apollo: bool,
    ui: Option<&crate::config::ApolloUiConfig>,
) -> String {
    let mut out = String::new();
    for mouse in [true, false] {
        let mut state = tab_state_for(12, mouse, TabBarPositionConfig::Top, base, apollo);
        let frame = state.compose(COLS, ROWS).expect("host frame");
        let mut client = crate::client::state::ClientState::test_new();
        client.shell = Some(state);
        if let Some(ui) = ui {
            crate::client::config_reload::apply_apollo_ui_for(&mut client, ui, true);
        }
        client.shell_mouse_capture_preference = mouse;
        client.mouse_capture_active = mouse;
        client.repaint_pending = true;
        let mut output = Vec::new();
        assert!(client.try_present_frame_to(&mut output, frame));
        let split = crate::protocol::render_ansi::final_sync_output_end(&output)
            .map(|start| start + b"\x1b[?2026l".len())
            .expect("frame ends synchronized output");
        let (frame_bytes, after_sync) = output.split_at(split);
        out.push_str(&format!(
            "== tabs=12 mouse={mouse} frame_bytes={}\n",
            frame_bytes.len()
        ));
        for chunk in frame_bytes.chunks(64) {
            out.push_str(&hex(chunk));
            out.push('\n');
        }
        out.push_str(&format!("after_sync {}\n", hex(after_sync)));
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The golden is the unix capture. Upstream leaves out the IME cursor anchor
/// it repeats after the sync block on Windows (`repeat_ime_anchor_after_sync`
/// in render_ansi.rs), so on Windows every `after_sync` line is empty.
fn host_bytes_for_platform(golden: &str, windows: bool) -> String {
    if !windows {
        return golden.to_owned();
    }
    golden
        .lines()
        .map(|line| {
            if line.starts_with("after_sync ") {
                "after_sync \n".to_owned()
            } else {
                format!("{line}\n")
            }
        })
        .collect()
}

fn fixture_path(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn check(name: &str, got: String) {
    check_with(name, got, str::to_owned)
}

/// `expect` maps the stored golden to what this platform should produce.
fn check_with(name: &str, got: String, expect: impl Fn(&str) -> String) {
    let path = fixture_path(name);
    if std::env::var_os("APOLLO_WRITE_GOLDEN").is_some() {
        if cfg!(windows) {
            panic!("write goldens on unix; the windows golden is derived from it");
        }
        std::fs::write(&path, &got).unwrap();
    }
    assert_eq!(
        got,
        expect(&std::fs::read_to_string(&path).unwrap()),
        "{name} drifted from v0.9.5"
    );
}

#[test]
fn windows_host_bytes_drop_only_the_after_sync_anchor() {
    let golden = "== tabs=12 mouse=true frame_bytes=2\n1b5b\nafter_sync 1b5b333b323848\n\
                  == tabs=12 mouse=false frame_bytes=2\n1b5b\nafter_sync 1b5b3f323568\n";
    assert_eq!(
        host_bytes_for_platform(golden, true),
        "== tabs=12 mouse=true frame_bytes=2\n1b5b\nafter_sync \n\
         == tabs=12 mouse=false frame_bytes=2\n1b5b\nafter_sync \n"
    );
    assert_eq!(host_bytes_for_platform(golden, false), golden);
}

#[test]
fn unset_keys_match_v095_tab_rows() {
    check("v095_tab_rows.txt", upstream_tab_row_capture())
}

/// With nothing to link, setting `link_detect` sends the same host bytes:
/// detection only ever adds OSC 8 around detected text.
#[test]
fn link_detect_without_links_matches_v095_host_bytes() {
    for link_detect in [
        crate::config::LinkDetectConfig::Off,
        crate::config::LinkDetectConfig::Urls,
        crate::config::LinkDetectConfig::UrlsAndPaths,
    ] {
        let ui = crate::config::ApolloUiConfig {
            link_detect,
            ..Default::default()
        };
        assert_eq!(
            host_bytes_capture_with(&ui),
            host_bytes_capture_for(&stock_geometry(), crate::brand::IS_APOLLO, None)
        );
        check_with(
            "v095_host_bytes.txt",
            host_bytes_capture_for(&stock_geometry(), false, Some(&ui)),
            |g| host_bytes_for_platform(g, cfg!(windows)),
        );
    }
}

#[test]
fn unset_keys_match_v095_host_bytes() {
    check_with("v095_host_bytes.txt", host_bytes_capture(), |golden| {
        host_bytes_for_platform(golden, cfg!(windows))
    })
}

/// Only the `[apollo]` part of the dot-configs config, on stock defaults.
fn dot_configs_apollo_only() -> Config {
    Config {
        apollo: super::tab_look::dot_configs_config().apollo,
        ..stock_geometry()
    }
}

#[test]
fn apollo_bin_with_the_dot_configs_apollo_ui_matches_v095() {
    check(
        "v095_tab_rows.txt",
        tab_row_capture(&dot_configs_apollo_only(), false),
    );
    check_with(
        "v095_host_bytes.txt",
        host_bytes_capture_for(&dot_configs_apollo_only(), false, None),
        |golden| host_bytes_for_platform(golden, cfg!(windows)),
    );
    assert_ne!(
        tab_row_capture(&dot_configs_apollo_only(), true),
        std::fs::read_to_string(fixture_path("v095_tab_rows.txt")).unwrap(),
        "the apollo bin draws the apollo look, so the check above is not vacuous"
    );
}

/// Upstream cells for labels that start with or are a combining mark, as
/// captured from untouched e8d7d970 (symbols escaped).
fn combining_tab_capture(make: impl Fn() -> ClientShellConfig) -> String {
    let mut out = String::new();
    for mouse in [true, false] {
        let mut projected = snapshot();
        projected.tabs[0].label = "\u{301}A".into();
        projected.tabs[0].custom_label = true;
        let base = projected.tabs[0].clone();
        projected.tabs.push(ClientShellTab {
            tab_id: "tab_2".into(),
            number: 2,
            label: "\u{301}".into(),
            custom_label: true,
            focused: false,
            ..base.clone()
        });
        projected.tabs.push(ClientShellTab {
            tab_id: "tab_3".into(),
            number: 3,
            label: "e\u{301}\u{301}x".into(),
            custom_label: false,
            zoomed: true,
            focused: false,
            ..base
        });
        let mut config = make();
        config.mouse_capture = mouse;
        let mut state = ClientShellState::new(config);
        state.set_snapshot(Box::new(projected));
        state.set_pane_surface(surface());
        let frame = state.compose(106, 24).expect("frame").frame;
        let bar = state.layout(106, 24).tab_bar;
        out.push_str(&format!(
            "== combining mouse={mouse} bar={},{} {}x{}\n",
            bar.x, bar.y, bar.width, bar.height
        ));
        let row = &frame.cells[usize::from(bar.y) * usize::from(frame.width)..]
            [..usize::from(frame.width)];
        for cell in &row[usize::from(bar.x)..usize::from(bar.right())] {
            out.push_str(&format!(
                "{}|{:08x}|{:08x}|{:04x}\n",
                cell.symbol.escape_unicode(),
                cell.fg,
                cell.bg,
                cell.modifier
            ));
        }
        for (rect, tab_id) in &state.hits.tabs {
            out.push_str(&format!(
                "hit tab {tab_id} {},{} {}x{}\n",
                rect.x, rect.y, rect.width, rect.height
            ));
        }
    }
    out
}

#[test]
fn unset_keys_match_v095_combining_mark_labels() {
    check(
        "v095_combining_tab.txt",
        combining_tab_capture(|| legacy_capture_config(&stock_geometry(), false)),
    );
    // Colours alone do not change the new Apollo names or hit geometry.
    let mut coloured = stock_geometry();
    coloured.apollo.ui.tab_style.inactive.fg = Some("#abcdef".into());
    let got = combining_tab_capture(|| ClientShellConfig::from_config_for(&coloured, true));
    let want =
        combining_tab_capture(|| ClientShellConfig::from_config_for(&stock_geometry(), true));
    let symbols = |capture: &str| {
        capture
            .lines()
            .map(|line| line.split('|').next().unwrap_or("").to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(symbols(&got), symbols(&want), "same cells and hits");
}
