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
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    shell.set_snapshot(Box::new(snapshot()));
    shell.set_pane_surface(wide_surface(first));
    let mut client = ClientState::test_new();
    client.shell = Some(shell);
    client.shell_mouse_capture_preference = capture;
    client.mouse_capture_active = capture;
    crate::client::config_reload::apply_apollo_ui_for(
        &mut client,
        &ApolloUiConfig {
            link_detect,
            host_hyperlinks: HostHyperlinksConfig::WithoutMouseCapture,
            host_cwd: crate::config::HostCwdConfig::Off,
            ..Default::default()
        },
        true,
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

/// Runs in both bins under `--features apollo`: the stock `apollo` bin must
/// ignore `[apollo.ui]` entirely, so it sends no host OSC 8 under capture.
#[test]
fn only_the_apollo_bin_applies_apollo_ui() {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    shell.set_snapshot(Box::new(snapshot()));
    let mut surface = wide_surface(&format!("{URL} plain"));
    surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(
        &Buffer::with_lines([format!("{:<40}", format!("LIVE {URL}")).as_str(), ""]),
        None,
        &[((0, 0), "L".into(), "https://pane.example/".into())],
    );
    shell.set_pane_surface(surface);
    let mut client = ClientState::test_new();
    client.shell = Some(shell);
    client.shell_mouse_capture_preference = true;
    client.mouse_capture_active = true;
    crate::client::config_reload::apply_apollo_ui(
        &mut client,
        &ApolloUiConfig {
            host_hyperlinks: HostHyperlinksConfig::Always,
            link_detect: LinkDetectConfig::UrlsAndPaths,
            ..Default::default()
        },
    );
    let output = String::from_utf8(present(&mut client)).unwrap();
    assert_eq!(
        output.contains("\x1b]8;;https://"),
        crate::brand::IS_APOLLO,
        "IS_APOLLO={} must decide whether [apollo.ui] reaches the host",
        crate::brand::IS_APOLLO
    );
}

/// Applies a patch made of `runs` (column, text) on pane row 0 and presents
/// it as the client loop does. Returns the host bytes and whether the patch
/// path presented.
fn present_runs(client: &mut ClientState, revision: u64, runs: &[(u16, &str)]) -> (Vec<u8>, bool) {
    let mut pane = wide_surface("").panes.remove(0);
    pane.content_revision = revision * 2;
    let rows = runs
        .iter()
        .map(|(x, text)| PaneSurfacePatchRow {
            x: *x,
            y: 0,
            cells: FrameData::from_ratatui_buffer(&Buffer::with_lines([*text]), None).cells,
        })
        .collect();
    let patch = PaneSurfacePatch {
        boot_id: "boot-1".into(),
        projection_revision: 1,
        base_surface_revision: revision - 1,
        surface_revision: revision,
        rows,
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
fn a_patch_is_scanned_against_its_whole_new_row() {
    // Two dirty runs only make a URL together: `hXtp:YY` -> `http://`.
    let mut client = client("hXtp:YYplain.example/x", LinkDetectConfig::Urls, false);
    let mut terminal = crate::ghostty::Terminal::new(COLS, ROWS, 0).unwrap();
    terminal.write(&present(&mut client));
    let (output, presented) = present_runs(&mut client, 2, &[(1, "t"), (5, "//")]);
    assert!(!presented, "the row's link set changed, so it is composed");
    terminal.write(&output);
    let (x, y) = pane_origin(&client);
    assert_eq!(
        terminal
            .viewport_hyperlink_uri(x, u32::from(y))
            .unwrap()
            .as_deref(),
        Some(URL.replace("https", "http").as_str())
    );
}

#[test]
fn a_row_edit_that_keeps_its_links_stays_a_patch() {
    let mut client = client(&format!("see {URL} now"), LinkDetectConfig::Urls, false);
    present(&mut client);
    let (_, presented) = present_runs(&mut client, 2, &[(0, "SEE")]);
    assert!(presented, "same link set: no forced compose");
}

#[test]
fn overlays_clear_pane_links_on_the_cells_they_cover() {
    let mut client = client("", LinkDetectConfig::Urls, false);
    let shell = client.shell.as_mut().unwrap();
    let area = shell.layout(COLS, ROWS).pane_surface;
    // A pane OSC 8 link over blank cells, as padded links often are.
    let mut surface = sized_surface(&[], area.width, area.height);
    surface
        .frame
        .hyperlinks
        .push("https://pane.example/".into());
    for cell in &mut surface.frame.cells {
        cell.hyperlink = Some(0);
    }
    shell.set_pane_surface(surface);
    let mut open = ClientShellInput::default();
    shell.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::Help),
        &mut open,
    );
    let output = present(&mut client);
    let popup = client.shell.as_ref().unwrap().hits.help_popup;
    assert!(!popup.is_empty());
    let mut terminal = crate::ghostty::Terminal::new(COLS, ROWS, 0).unwrap();
    terminal.write(&output);
    let (mut hidden, mut kept) = (0, 0);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let link = terminal.viewport_hyperlink_uri(x, u32::from(y)).unwrap();
            if popup.contains((x, y).into()) {
                assert_eq!(link, None, "a hidden pane link at {x},{y}");
                hidden += 1;
            } else if link.is_some() {
                kept += 1;
            }
        }
    }
    assert!(hidden > 0 && kept > 0, "hidden={hidden} kept={kept}");
}

/// `[apollo.ui] host_cwd = "osc7"`: the focused local pane's process folder
/// reaches the host as OSC 7 once the server says no remote shell runs in
/// the pane; once per change and again after a reload. Off, inside an SSH
/// login, while ssh runs in the pane (also after a reload), and for a pane
/// that path links treat as remote, nothing is written. On Unix the folder a
/// program claims by its own OSC 7 (`cwd`) is never sent.
#[test]
#[cfg(not(windows))]
fn host_cwd_osc7_reports_the_focused_local_folder_once() {
    use crate::client::host_cwd;
    let osc7 = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .matches("\u{1b}]7;file://")
            .count()
    };
    let on_ui = || ApolloUiConfig {
        host_cwd: crate::config::HostCwdConfig::Osc7,
        ..Default::default()
    };
    let (dir, uri, other, far) = if cfg!(windows) {
        (
            r"C:\srv\demo dir",
            "file:///C:/srv/demo%20dir",
            r"C:\srv\other",
            r"C:\far",
        )
    } else {
        (
            "/srv/demo dir",
            "file:///srv/demo%20dir",
            "/srv/other",
            "/far",
        )
    };
    // Windows has no process folder: the shell's reported one stands in.
    let set = |snap: &mut crate::protocol::ClientShellSnapshot, folder: &str| {
        if cfg!(windows) {
            snap.panes[0].foreground_cwd = None;
            snap.panes[0].cwd = Some(folder.into());
        } else {
            snap.panes[0].foreground_cwd = Some(folder.into());
            snap.panes[0].cwd = Some(far.into());
        }
    };
    let show = |client: &mut ClientState, snap: &crate::protocol::ClientShellSnapshot| {
        client
            .shell
            .as_mut()
            .unwrap()
            .set_snapshot(Box::new(snap.clone()));
    };
    // A stub server: the pane runs `ssh` while `running_ssh` holds.
    let running_ssh = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (answers_tx, answers) = std::sync::mpsc::channel();
    let with_server = |client: &mut ClientState| {
        let ssh = running_ssh.clone();
        let tx = answers_tx.clone();
        client.host_cwd_asker = Some(
            host_cwd::spawn(
                move |_pane| {
                    Some(if ssh.load(std::sync::atomic::Ordering::SeqCst) {
                        vec!["zsh".into(), "ssh".into()]
                    } else {
                        vec!["zsh".into()]
                    })
                },
                move |answer| tx.send(answer).is_ok(),
            )
            .unwrap(),
        );
    };
    // Presents, hands the server's answer back as the loop does, and
    // presents again when it asks to; returns the host bytes of both.
    let round = |client: &mut ClientState| {
        let mut bytes = present(client);
        while let Ok(answer) = answers.recv_timeout(std::time::Duration::from_millis(200)) {
            if client.absorb_host_cwd(answer) {
                bytes.extend(present(client));
            }
        }
        bytes
    };

    let mut off = client("hello", LinkDetectConfig::Off, false);
    with_server(&mut off);
    assert_eq!(osc7(&round(&mut off)), 0, "explicit off emits no OSC 7");

    let mut on = client("hello", LinkDetectConfig::Off, false);
    with_server(&mut on);
    let mut snap = snapshot();
    set(&mut snap, dir);
    show(&mut on, &snap);
    crate::client::config_reload::apply_apollo_ui_for(&mut on, &on_ui(), true);
    assert_eq!(
        osc7(&present(&mut on)),
        0,
        "nothing before the server answers"
    );
    let first = String::from_utf8_lossy(&round(&mut on)).into_owned();
    assert!(
        first.contains(&format!("\u{1b}]7;{uri}\u{1b}\\")),
        "{first:?}"
    );
    assert_eq!(
        osc7(&round(&mut on)),
        0,
        "an unchanged folder is not re-sent"
    );

    crate::client::config_reload::apply_apollo_ui_for(&mut on, &on_ui(), true);
    assert_eq!(osc7(&round(&mut on)), 1, "a reload re-reports");

    set(&mut snap, other);
    show(&mut on, &snap);
    assert_eq!(osc7(&round(&mut on)), 1, "a new folder is sent");

    // A plain, unlabeled pane running ssh: the OS gives ssh's own local
    // folder, but the server lists ssh in the pane, so nothing goes out,
    // not after a reload and not for a new folder.
    running_ssh.store(true, std::sync::atomic::Ordering::SeqCst);
    crate::client::config_reload::apply_apollo_ui_for(&mut on, &on_ui(), true);
    assert_eq!(
        osc7(&round(&mut on)),
        0,
        "an ssh pane reports nothing after a reload"
    );
    set(&mut snap, dir);
    show(&mut on, &snap);
    assert_eq!(osc7(&round(&mut on)), 0, "nor a new folder");
    running_ssh.store(false, std::sync::atomic::Ordering::SeqCst);

    if !cfg!(windows) {
        // The folder a program claims by its own OSC 7 is never sent.
        snap.panes[0].foreground_cwd = None;
        show(&mut on, &snap);
        crate::client::config_reload::apply_apollo_ui_for(&mut on, &on_ui(), true);
        assert_eq!(
            osc7(&round(&mut on)),
            0,
            "a program's own OSC 7 folder is never sent"
        );
        set(&mut snap, dir);
    }

    // Inside an SSH login the host terminal is another machine.
    let mut ssh_login = client("hello", LinkDetectConfig::Off, false);
    with_server(&mut ssh_login);
    ssh_login.host_is_remote = true;
    show(&mut ssh_login, &snap);
    crate::client::config_reload::apply_apollo_ui_for(&mut ssh_login, &on_ui(), true);
    assert_eq!(
        osc7(&round(&mut ssh_login)),
        0,
        "an SSH login sends nothing"
    );

    // An agent named ssh: path links treat the pane as remote, so it
    // reports no folder either (one shared locality rule).
    snap.agents = vec![crate::protocol::ClientShellAgent {
        pane_id: snap.panes[0].pane_id.clone(),
        workspace_id: snap.panes[0].workspace_id.clone(),
        tab_id: snap.panes[0].tab_id.clone(),
        name: Some("ssh".into()),
        display_agent: None,
        agent: None,
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: crate::api::schema::AgentStatus::Idle,
        state_change_seq: 0,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: true,
    }];
    show(&mut on, &snap);
    crate::client::config_reload::apply_apollo_ui_for(&mut on, &on_ui(), true);
    assert_eq!(
        osc7(&round(&mut on)),
        0,
        "an ssh-looking pane reports nothing"
    );
}

/// An answer to a question asked before a reload cannot clear the question
/// asked after it, even for the same pane and folder: a stale "local" never
/// lets a folder out while the new question is pending or refused.
#[test]
#[cfg(not(windows))]
fn host_cwd_a_stale_answer_never_clears_a_newer_question() {
    use crate::client::host_cwd::{spawn, HostCwdAnswer};
    let osc7 = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .matches("\u{1b}]7;file://")
            .count()
    };
    let on_ui = ApolloUiConfig {
        host_cwd: crate::config::HostCwdConfig::Osc7,
        ..Default::default()
    };
    let dir = if cfg!(windows) { r"C:\work" } else { "/work" };
    let mut on = client("hello", LinkDetectConfig::Off, false);
    // A server that answers nothing by itself: the test hands in answers.
    let (held_tx, held) = std::sync::mpsc::channel();
    on.host_cwd_asker = Some(
        spawn(
            |_| None,
            move |answer: HostCwdAnswer| held_tx.send(answer).is_ok(),
        )
        .unwrap(),
    );
    let mut snap = snapshot();
    snap.panes[0].foreground_cwd = Some(dir.into());
    snap.panes[0].cwd = Some(dir.into());
    on.shell.as_mut().unwrap().set_snapshot(Box::new(snap));
    crate::client::config_reload::apply_apollo_ui_for(&mut on, &on_ui, true);

    assert_eq!(osc7(&present(&mut on)), 0);
    let before = held.recv().unwrap().ask;
    // ssh starts; a reload asks again for the same pane and folder.
    crate::client::config_reload::apply_apollo_ui_for(&mut on, &on_ui, true);
    assert_eq!(osc7(&present(&mut on)), 0);
    let after = held.recv().unwrap().ask;
    assert_eq!((&before.pane_id, &before.cwd), (&after.pane_id, &after.cwd));
    assert_ne!(before.seq, after.seq);

    // The old "local" arrives first: it clears nothing.
    on.absorb_host_cwd(HostCwdAnswer {
        ask: before,
        local: true,
    });
    assert_eq!(osc7(&present(&mut on)), 0, "a stale answer clears nothing");
    // The new refusal arrives: still nothing.
    assert!(!on.absorb_host_cwd(HostCwdAnswer {
        ask: after,
        local: false
    }));
    assert_eq!(osc7(&present(&mut on)), 0, "the refusal holds");
}

/// An answer is for one visit: report B, visit A and hold A's "local",
/// return to B (already reported), deliver A's answer there, then ssh starts
/// in A and A is focused again: A must be asked again, and the new refusal
/// keeps its folder in.
#[test]
#[cfg(not(windows))]
fn host_cwd_an_answer_does_not_outlive_a_focus_change() {
    use crate::client::host_cwd::{spawn, HostCwdAnswer};
    let osc7 = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .matches("\u{1b}]7;file://")
            .count()
    };
    let on_ui = ApolloUiConfig {
        host_cwd: crate::config::HostCwdConfig::Osc7,
        ..Default::default()
    };
    let mut on = client("hello", LinkDetectConfig::Off, false);
    let (held_tx, held) = std::sync::mpsc::channel();
    on.host_cwd_asker = Some(
        spawn(
            |_| None,
            move |answer: HostCwdAnswer| held_tx.send(answer).is_ok(),
        )
        .unwrap(),
    );
    let mut snap = snapshot();
    snap.panes[0].foreground_cwd = Some("/b".into());
    let mut pane_a = snap.panes[0].clone();
    pane_a.pane_id = "pane_a".into();
    pane_a.foreground_cwd = Some("/a".into());
    snap.panes.push(pane_a);
    let focus =
        |client: &mut ClientState, snap: &mut crate::protocol::ClientShellSnapshot, pane: &str| {
            snap.focused_pane_id = Some(pane.into());
            client
                .shell
                .as_mut()
                .unwrap()
                .set_snapshot(Box::new(snap.clone()));
        };
    crate::client::config_reload::apply_apollo_ui_for(&mut on, &on_ui, true);

    // B is asked, cleared and reported.
    focus(&mut on, &mut snap, "pane_1");
    assert_eq!(osc7(&present(&mut on)), 0);
    let b = held.recv().unwrap().ask;
    assert!(on.absorb_host_cwd(HostCwdAnswer {
        ask: b,
        local: true
    }));
    assert_eq!(osc7(&present(&mut on)), 1, "B reported");

    // A is asked; its "local" is held. Back to B, then A's answer arrives.
    focus(&mut on, &mut snap, "pane_a");
    assert_eq!(osc7(&present(&mut on)), 0);
    let a = held.recv().unwrap().ask;
    focus(&mut on, &mut snap, "pane_1");
    assert_eq!(osc7(&present(&mut on)), 0, "B is already reported");
    on.absorb_host_cwd(HostCwdAnswer {
        ask: a,
        local: true,
    });
    assert_eq!(
        osc7(&present(&mut on)),
        0,
        "an answer for a pane no longer focused clears nothing"
    );

    // ssh starts in A; A is focused again and must be asked afresh.
    focus(&mut on, &mut snap, "pane_a");
    assert_eq!(osc7(&present(&mut on)), 0, "no report from an old answer");
    let again = held
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("A asked again")
        .ask;
    assert!(!on.absorb_host_cwd(HostCwdAnswer {
        ask: again,
        local: false
    }));
    assert_eq!(osc7(&present(&mut on)), 0, "the new refusal holds");
}

/// Windows: the stock server cannot list a plain `ssh.exe` in a pane, so
/// `host_cwd` never sends there.
#[test]
#[cfg(windows)]
fn host_cwd_sends_nothing_on_windows() {
    let mut on = client("hello", LinkDetectConfig::Off, false);
    // A live loop channel, so only the Windows rule keeps the worker off.
    let (events, _keep) = tokio::sync::mpsc::channel(4);
    on.host_link_events = Some(events);
    let mut snap = snapshot();
    // The absolute fallback folder, so only the Windows rule stops it.
    snap.panes[0].foreground_cwd = None;
    snap.panes[0].cwd = Some(r"C:\work".into());
    on.shell.as_mut().unwrap().set_snapshot(Box::new(snap));
    crate::client::config_reload::apply_apollo_ui_for(
        &mut on,
        &ApolloUiConfig {
            host_cwd: crate::config::HostCwdConfig::Osc7,
            ..Default::default()
        },
        true,
    );
    let bytes = present(&mut on);
    assert!(!String::from_utf8_lossy(&bytes).contains("\u{1b}]7;"));
    assert!(on.host_cwd_asker.is_none(), "the server is not even asked");
}

/// A clearance is spent by its report: if the same pane and folder need a
/// report again (a write retried after the folder is forgotten), apollo
/// asks the server again instead of reusing it.
#[test]
#[cfg(not(windows))]
fn host_cwd_a_clearance_is_spent_by_its_report() {
    use crate::client::host_cwd::{spawn, HostCwdAnswer};
    let mut on = client("hello", LinkDetectConfig::Off, false);
    let (held_tx, held) = std::sync::mpsc::channel();
    on.host_cwd_asker = Some(
        spawn(
            |_| None,
            move |answer: HostCwdAnswer| held_tx.send(answer).is_ok(),
        )
        .unwrap(),
    );
    let mut snap = snapshot();
    snap.panes[0].foreground_cwd = Some("/work".into());
    on.shell.as_mut().unwrap().set_snapshot(Box::new(snap));
    crate::client::config_reload::apply_apollo_ui_for(
        &mut on,
        &ApolloUiConfig {
            host_cwd: crate::config::HostCwdConfig::Osc7,
            ..Default::default()
        },
        true,
    );
    present(&mut on);
    let ask = held.recv().unwrap().ask;
    assert!(on.absorb_host_cwd(HostCwdAnswer { ask, local: true }));
    present(&mut on);
    assert!(on.host_cwd_cleared.is_none(), "spent by the report");
    on.reported_host_cwd = None;
    let bytes = present(&mut on);
    assert!(!String::from_utf8_lossy(&bytes).contains("\u{1b}]7;"));
    held.recv_timeout(std::time::Duration::from_secs(2))
        .expect("asked again");
}

/// Focus A, B, C fast while the worker is busy: C's question finds it busy.
/// The stale answers for A and B free it, and C must then be asked and
/// reported exactly once, with no other frame from the user.
#[test]
#[cfg(not(windows))]
fn host_cwd_the_last_focused_folder_is_asked_after_the_worker_was_busy() {
    use crate::client::host_cwd::{spawn, HostCwdAnswer};
    let on_ui = ApolloUiConfig {
        host_cwd: crate::config::HostCwdConfig::Osc7,
        ..Default::default()
    };
    let mut on = client("hello", LinkDetectConfig::Off, false);
    // The worker tells when it took a question, then waits at a gate.
    let (taken_tx, taken) = std::sync::mpsc::channel::<String>();
    let (gate, gate_rx) = std::sync::mpsc::channel::<()>();
    let (answers_tx, answers) = std::sync::mpsc::channel();
    on.host_cwd_asker = Some(
        spawn(
            move |pane| {
                taken_tx.send(pane.to_owned()).ok()?;
                gate_rx.recv().ok()?;
                Some(vec!["zsh".into()])
            },
            move |answer: HostCwdAnswer| answers_tx.send(answer).is_ok(),
        )
        .unwrap(),
    );
    let mut snap = snapshot();
    snap.panes[0].foreground_cwd = Some("/a".into());
    for (id, dir) in [("pane_b", "/b"), ("pane_c", "/c")] {
        let mut pane = snap.panes[0].clone();
        pane.pane_id = id.into();
        pane.foreground_cwd = Some(dir.into());
        snap.panes.push(pane);
    }
    let wait = std::time::Duration::from_secs(2);
    let mut out = Vec::new();
    let mut focus = |on: &mut ClientState, pane: &str, out: &mut Vec<u8>| {
        snap.focused_pane_id = Some(pane.into());
        on.shell
            .as_mut()
            .unwrap()
            .set_snapshot(Box::new(snap.clone()));
        out.extend(present(on));
    };
    crate::client::config_reload::apply_apollo_ui_for(&mut on, &on_ui, true);
    focus(&mut on, "pane_1", &mut out);
    assert_eq!(
        taken.recv_timeout(wait).unwrap(),
        "pane_1",
        "A is in the worker"
    );
    focus(&mut on, "pane_b", &mut out); // B fills the one-slot queue
    focus(&mut on, "pane_c", &mut out); // C finds it busy
                                        // Moving on dropped B's question; C was not sent.
    assert!(on.host_cwd_pending.is_none());

    // Run the loop: open the gate per question; present only when asked.
    let mut asked = Vec::new();
    for _ in 0..3 {
        gate.send(()).unwrap();
        let answer = answers.recv_timeout(wait).expect("an answer");
        if on.absorb_host_cwd(answer) {
            out.extend(present(&mut on));
        }
        if let Ok(pane) = taken.recv_timeout(std::time::Duration::from_millis(500)) {
            asked.push(pane);
        }
    }
    assert_eq!(asked, ["pane_b", "pane_c"]);
    let text = String::from_utf8_lossy(&out);
    assert_eq!(text.matches("\u{1b}]7;file://").count(), 1, "{text:?}");
    assert!(text.contains("\u{1b}]7;file:///c\u{1b}\\"), "{text:?}");
}
