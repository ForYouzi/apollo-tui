//! apollo `link_detect` through the client frame writer: full frames and
//! retained patches both reach the host with OSC 8 links.

use super::*;
use crate::client::state::ClientState;
use crate::config::{ApolloUiConfig, HostHyperlinksConfig, LinkDetectConfig};
use crate::protocol::{PaneSurfacePatch, PaneSurfacePatchRow};

const COLS: u16 = 106;
const ROWS: u16 = 20;
const PANE_WIDTH: u16 = 40;
const URL: &str = "https://plain.example/x";

fn row_cells(text: &str) -> Vec<crate::protocol::CellData> {
    let padded = format!("{text:<width$}", width = usize::from(PANE_WIDTH));
    FrameData::from_ratatui_buffer(&Buffer::with_lines([padded.as_str()]), None).cells
}

/// One 40x2 pane whose first row reads `first`.
fn wide_surface(first: &str) -> PaneSurfaceFrame {
    sized_surface(&[first], PANE_WIDTH, 2)
}

/// One `width`x`height` pane whose rows start with `lines`.
fn sized_surface(lines: &[&str], width: u16, height: u16) -> PaneSurfaceFrame {
    let mut surface = surface();
    let rows: Vec<String> = (0..usize::from(height))
        .map(|row| {
            format!(
                "{:<width$}",
                lines.get(row).copied().unwrap_or(""),
                width = usize::from(width)
            )
        })
        .collect();
    surface.frame =
        FrameData::from_ratatui_buffer(&Buffer::with_lines(rows.iter().map(String::as_str)), None);
    let rect = SurfaceRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    surface.panes[0].rect = rect;
    surface.panes[0].inner_rect = rect;
    surface
}

fn client(first: &str, link_detect: LinkDetectConfig, capture: bool) -> ClientState {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.set_snapshot(Box::new(snapshot()));
    shell.set_pane_surface(wide_surface(first));
    let mut client = ClientState::test_new();
    client.shell = Some(shell);
    client.shell_mouse_capture_preference = capture;
    client.mouse_capture_active = capture;
    crate::client::config_reload::apply_apollo_ui(
        &mut client,
        &ApolloUiConfig {
            link_detect,
            ..Default::default()
        },
    );
    client
}

/// Composes and presents a full frame; returns the host bytes.
fn present(client: &mut ClientState) -> Vec<u8> {
    let frame = client
        .shell
        .as_mut()
        .unwrap()
        .compose(COLS, ROWS)
        .expect("frame");
    client.repaint_pending = true;
    let mut output = Vec::new();
    assert!(client.try_present_frame_to(&mut output, frame));
    output
}

fn pane_origin(client: &ClientState) -> (u16, u16) {
    let hit = &client.shell.as_ref().unwrap().hits.panes[0];
    (hit.inner_rect.x, hit.inner_rect.y)
}

/// Applies a one-row server patch and presents it the way the client loop
/// does: the retained patch path first, then the composed frame when the
/// patch path declines. Returns the host bytes and whether the patch path
/// presented.
fn present_patch(client: &mut ClientState, revision: u64, first: &str) -> (Vec<u8>, bool) {
    let mut pane = wide_surface(first).panes.remove(0);
    pane.content_revision = revision * 2;
    let patch = PaneSurfacePatch {
        boot_id: "boot-1".into(),
        projection_revision: 1,
        base_surface_revision: revision - 1,
        surface_revision: revision,
        rows: vec![PaneSurfacePatchRow {
            x: 0,
            y: 0,
            cells: row_cells(first),
        }],
        panes: vec![pane],
        cursor: None,
    };
    let ClientPaneSurfacePatchOutcome::Applied(Some(patch)) = client
        .shell
        .as_mut()
        .unwrap()
        .apply_pane_surface_patch(patch)
    else {
        panic!("expected a fast retained patch");
    };
    let mut output = Vec::new();
    let presented = client
        .present_surface_patch_to(&mut output, patch)
        .expect("patch written");
    if !presented {
        let frame = client
            .shell
            .as_mut()
            .unwrap()
            .compose(COLS, ROWS)
            .expect("fallback frame");
        assert!(client.try_present_frame_to(&mut output, frame));
    }
    (output, presented)
}

#[test]
fn link_detect_urls_wraps_a_plain_url_with_capture_off() {
    let mut client = client(&format!("see {URL} now"), LinkDetectConfig::Urls, false);
    let output = String::from_utf8(present(&mut client)).unwrap();
    assert!(
        output.contains(&format!("\x1b]8;;{URL}\x1b\\")),
        "no OSC 8 for the plain URL"
    );
}

#[test]
fn link_detect_follows_the_host_hyperlink_policy() {
    let mut client = client(URL, LinkDetectConfig::Urls, true);
    let output = String::from_utf8(present(&mut client)).unwrap();
    assert!(
        !output.contains("\x1b]8;;https"),
        "capture on keeps the host link-free"
    );
    client.host_hyperlinks = HostHyperlinksConfig::Always;
    let output = String::from_utf8(present(&mut client)).unwrap();
    assert!(output.contains(&format!("\x1b]8;;{URL}\x1b\\")));
}

#[test]
fn link_detect_off_sends_no_detected_links() {
    let mut client = client(URL, LinkDetectConfig::Off, false);
    let output = String::from_utf8(present(&mut client)).unwrap();
    assert!(!output.contains("\x1b]8;;https"));
}

#[test]
fn patch_only_update_carries_and_retires_detected_links() {
    let mut client = client("plain text", LinkDetectConfig::Urls, false);
    let mut terminal = crate::ghostty::Terminal::new(COLS, ROWS, 0).unwrap();
    let full = present(&mut client);
    terminal.write(&full);
    let (x, y) = pane_origin(&client);
    assert_eq!(
        terminal.viewport_hyperlink_uri(x, u32::from(y)).unwrap(),
        None
    );

    let (patch, _) = present_patch(&mut client, 2, &format!("{URL} ok"));
    assert!(
        patch.len() < full.len() / 4,
        "only the changed cells are sent"
    );
    terminal.write(&patch);
    for col in 0..URL.len() as u16 {
        assert_eq!(
            terminal
                .viewport_hyperlink_uri(x + col, u32::from(y))
                .unwrap()
                .as_deref(),
            Some(URL),
            "col {col}"
        );
    }

    let (patch, _) = present_patch(&mut client, 3, "plain again");
    terminal.write(&patch);
    assert_eq!(
        terminal.viewport_hyperlink_uri(x, u32::from(y)).unwrap(),
        None
    );
}

#[test]
fn patches_without_links_keep_the_fast_path() {
    let mut client = client("plain text", LinkDetectConfig::UrlsAndPaths, false);
    present(&mut client);
    let (patch, presented) = present_patch(&mut client, 2, "still plain");
    assert!(presented, "a row with no link stays a retained patch");
    let patch = String::from_utf8(patch).unwrap();
    // The patch path always starts with an OSC 8 reset; no link may open.
    assert_eq!(
        patch.matches("\x1b]8;;").count(),
        patch.matches("\x1b]8;;\x1b\\").count(),
        "no link opens in {patch:?}"
    );
}

#[test]
fn stock_patch_path_is_unchanged_when_link_detect_is_off() {
    let mut client = client("plain text", LinkDetectConfig::Off, false);
    present(&mut client);
    let (patch, presented) = present_patch(&mut client, 2, URL);
    assert!(presented);
    assert!(!String::from_utf8(patch).unwrap().contains("\x1b]8;;https"));
}

#[test]
fn text_under_an_overlay_is_not_linked() {
    let mut client = client("", LinkDetectConfig::Urls, false);
    let shell = client.shell.as_mut().unwrap();
    let area = shell.layout(COLS, ROWS).pane_surface;
    let line = format!("{URL} ").repeat(usize::from(area.width) / (URL.len() + 1));
    let lines = vec![line.as_str(); usize::from(area.height)];
    shell.set_pane_surface(sized_surface(&lines, area.width, area.height));
    let mut open = ClientShellInput::default();
    shell.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::Help),
        &mut open,
    );
    assert!(shell.overlay.is_some());
    let output = present(&mut client);
    let shell = client.shell.as_ref().unwrap();
    let popup = shell.hits.help_popup;
    assert!(!popup.is_empty());
    assert!(
        shell
            .hits
            .link_covered
            .iter()
            .any(|rect| rect.intersection(popup) == popup),
        "the help popup is in the covered rects"
    );
    let mut terminal = crate::ghostty::Terminal::new(COLS, ROWS, 0).unwrap();
    terminal.write(&output);
    let (mut linked, mut hidden) = (0, 0);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let link = terminal.viewport_hyperlink_uri(x, u32::from(y)).unwrap();
            if popup.contains((x, y).into()) {
                assert_eq!(link, None, "linked under the overlay at {x},{y}");
                hidden += 1;
            } else if link.is_some() {
                linked += 1;
            }
        }
    }
    assert!(hidden > 0 && linked > 0, "hidden={hidden} linked={linked}");
}
