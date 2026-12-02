//! Golden captures of the untouched upstream tab bar (master e8d7d970, the
//! base apollo forks; the `v095_` fixture names predate that base). With no
//! `[apollo.ui]` keys set, apollo must draw the same cells and send the same
//! host bytes. Regenerate only from untouched e8d7d970 with
//! `APOLLO_WRITE_GOLDEN=1`.

use super::*;

const COLS: u16 = 106;
const ROWS: u16 = 24;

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
fn tab_state(tabs: usize, mouse: bool, position: TabBarPositionConfig) -> ClientShellState {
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
    let mut config = ClientShellConfig::from_config(&Config::default());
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
    let mut out = String::new();
    for position in [TabBarPositionConfig::Top, TabBarPositionConfig::Bottom] {
        for tabs in [1usize, 12] {
            for mouse in [true, false] {
                let mut state = tab_state(tabs, mouse, position);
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

/// The full first-frame host bytes for the twelve-tab shell, hex-encoded with
/// 64 bytes per line, for mouse capture on and off.
fn host_bytes_capture() -> String {
    let mut out = String::new();
    for mouse in [true, false] {
        let mut state = tab_state(12, mouse, TabBarPositionConfig::Top);
        let frame = state.compose(COLS, ROWS).expect("host frame");
        let mut client = crate::client::state::ClientState::test_new();
        client.shell_mouse_capture_preference = mouse;
        client.mouse_capture_active = mouse;
        client.repaint_pending = true;
        let mut output = Vec::new();
        assert!(client.try_present_frame_to(&mut output, frame));
        out.push_str(&format!(
            "== tabs=12 mouse={mouse} bytes={}\n",
            output.len()
        ));
        for chunk in output.chunks(64) {
            for byte in chunk {
                out.push_str(&format!("{byte:02x}"));
            }
            out.push('\n');
        }
    }
    out
}

fn check(name: &str, got: String) {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("APOLLO_WRITE_GOLDEN").is_some() {
        std::fs::write(&path, &got).unwrap();
    }
    assert_eq!(
        got,
        std::fs::read_to_string(&path).unwrap(),
        "{name} drifted from v0.9.5"
    );
}

#[test]
fn unset_keys_match_v095_tab_rows() {
    check("v095_tab_rows.txt", upstream_tab_row_capture())
}

#[test]
fn unset_keys_match_v095_host_bytes() {
    check("v095_host_bytes.txt", host_bytes_capture())
}
