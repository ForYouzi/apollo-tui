//! The prefix opens a control mode that lasts until Esc (#132).

use super::*;
use crate::api::schema::Method;
use crate::input::TerminalKey;
use crate::raw_input::RawInputEvent;
use crossterm::event::{KeyEventKind, MouseButton, MouseEventKind};

const PREFIX: (KeyCode, KeyModifiers) = (KeyCode::Char('q'), KeyModifiers::CONTROL);
const ESC: (KeyCode, KeyModifiers) = (KeyCode::Esc, KeyModifiers::NONE);

const fn ch(c: char) -> (KeyCode, KeyModifiers) {
    (KeyCode::Char(c), KeyModifiers::NONE)
}

/// Two tabs, two panes in the first one, on the shipped defaults.
fn projected() -> ClientShellSnapshot {
    let mut projected = snapshot();
    let mut pane = projected.panes[0].clone();
    pane.pane_id = "pane_2".into();
    pane.focused = false;
    projected.panes.push(pane);
    let mut tab = projected.tabs[0].clone();
    tab.tab_id = "tab_2".into();
    tab.number = 2;
    tab.focused = false;
    projected.tabs.push(tab);
    projected
}

fn state_with(config: &Config) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
    state.set_snapshot(Box::new(projected()));
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 20,
        viewport_rows: 2,
    });
    state.set_pane_surface(surface);
    // Not the real host: its name may be as long as the label.
    state.local_host = "apollo-host".into();
    state.compose(120, 30).unwrap();
    state
}

/// The shipped settings, for both binaries' test builds.
fn shipped() -> Config {
    crate::config::config_with_apollo_for_test(DOT_CONFIGS_APOLLO)
}

fn state() -> ClientShellState {
    state_with(&shipped())
}

fn key(
    state: &mut ClientShellState,
    (code, modifiers): (KeyCode, KeyModifiers),
    kind: KeyEventKind,
) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Key(
        TerminalKey::new(code, modifiers).with_kind(kind),
    )])
}

/// A full key press and release, as a host with key reports sends it.
fn press(state: &mut ClientShellState, combo: (KeyCode, KeyModifiers)) -> ClientShellInput {
    let outcome = key(state, combo, KeyEventKind::Press);
    key(state, combo, KeyEventKind::Release);
    outcome
}

fn methods(outcome: &ClientShellInput) -> Vec<&Method> {
    outcome
        .actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => Some(&request.method),
            _ => None,
        })
        .collect()
}

fn typed(outcome: &ClientShellInput) -> bool {
    outcome
        .requests
        .iter()
        .any(|request| matches!(request, ClientMessage::ClientShellPaneInput { .. }))
}

fn click(state: &mut ClientShellState, column: u16, row: u16) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })])
}

#[test]
fn control_mode_runs_commands_until_escape_returns_to_typing() {
    let mut state = state();
    press(&mut state, PREFIX);
    for _ in 0..3 {
        let next = press(&mut state, (KeyCode::Right, KeyModifiers::NONE));
        assert!(matches!(methods(&next)[..], [Method::TabFocus(_)]));
        assert!(!typed(&next));
        assert_eq!(state.mode, ClientShellMode::Prefix);
    }
    // Creating a pane keeps the mode too.
    let split = press(&mut state, ch('|'));
    assert!(matches!(methods(&split)[..], [Method::PaneSplit(_)]));
    assert_eq!(state.mode, ClientShellMode::Prefix);

    // Until the pane is there every key would wait for it.
    state.forget_opening();
    let escape = press(&mut state, ESC);
    assert!(!typed(&escape), "Esc belongs to Apollo here");
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(typed(&press(&mut state, ch('l'))));
}

#[test]
fn control_mode_ignores_unknown_keys() {
    let mut state = state();
    press(&mut state, PREFIX);
    let unknown = press(&mut state, ch('u'));
    assert!(unknown.requests.is_empty() && unknown.actions.is_empty());
    assert_eq!(state.mode, ClientShellMode::Prefix);
}

#[test]
fn control_mode_prefix_sends_itself_only_right_after_entry() {
    let mut state = state();
    press(&mut state, PREFIX);
    assert!(typed(&press(&mut state, PREFIX)), "double prefix");
    assert_eq!(state.mode, ClientShellMode::Terminal);

    // `prefix l prefix l`, the one-shot habit, never leaks the prefix.
    press(&mut state, PREFIX);
    press(&mut state, ch('l'));
    assert!(!typed(&press(&mut state, PREFIX)));
    assert_eq!(state.mode, ClientShellMode::Prefix);
    press(&mut state, ch('l'));
    assert_eq!(state.mode, ClientShellMode::Prefix);

    // It re-arms: two presses in a row still send one.
    press(&mut state, PREFIX);
    assert!(typed(&press(&mut state, PREFIX)));
    assert_eq!(state.mode, ClientShellMode::Terminal);
}

#[test]
fn control_mode_with_an_escape_prefix_still_ends_on_escape() {
    let mut config = shipped();
    config.keys.prefix = crate::config::BindingConfig::one("esc");
    let mut state = state_with(&config);
    press(&mut state, ESC);
    press(&mut state, ch('l'));
    assert!(!typed(&press(&mut state, ESC)));
    assert_eq!(state.mode, ClientShellMode::Terminal);
}

#[test]
fn control_mode_held_keys_repeat_movement_but_not_creation() {
    let mut state = state();
    press(&mut state, PREFIX);
    for (combo, repeats) in [
        ((KeyCode::Right, KeyModifiers::NONE), true),
        ((KeyCode::Char('L'), KeyModifiers::SHIFT), true),
        ((KeyCode::Char('l'), KeyModifiers::ALT), true),
        (ch('c'), false),
        (ch('|'), false),
        (ch('x'), false),
        (ch('z'), false),
    ] {
        assert_eq!(state.mode, ClientShellMode::Prefix, "{combo:?}");
        key(&mut state, combo, KeyEventKind::Press);
        let held = key(&mut state, combo, KeyEventKind::Repeat);
        assert_eq!(!methods(&held).is_empty(), repeats, "{combo:?}");
        key(&mut state, combo, KeyEventKind::Release);
        state.overlay = None;
    }
    // A held prefix neither leaves the mode nor types.
    key(&mut state, PREFIX, KeyEventKind::Press);
    assert!(!typed(&key(&mut state, PREFIX, KeyEventKind::Repeat)));
    assert_eq!(state.mode, ClientShellMode::Prefix);
}

#[test]
fn a_late_close_key_in_control_mode_asks_nothing_about_the_next_pane() {
    for combo in [ch('x'), ch('&')] {
        let mut state = state();
        // The pane in front has two others beside it.
        let mut before = (**state.snapshot.as_ref().unwrap()).clone();
        let front = before.focused_pane_id.clone().unwrap();
        let front = before.panes.iter().find(|pane| pane.pane_id == front);
        let front = front.unwrap().clone();
        for id in ["pane_next", "pane_last"] {
            let mut pane = front.clone();
            (pane.pane_id, pane.focused) = (id.into(), false);
            before.panes.push(pane);
        }
        before.revision += 1;
        state.set_snapshot(Box::new(before.clone()));
        press(&mut state, PREFIX);
        press(&mut state, ch('u'));

        // Its program ends just before the person closes it.
        let mut after = before;
        after.panes.retain(|pane| pane.pane_id != front.pane_id);
        after.focused_pane_id = Some("pane_next".into());
        after.revision += 1;
        state.set_snapshot(Box::new(after));
        assert!(methods(&press(&mut state, combo)).is_empty());
        assert!(state.overlay.is_none(), "it asks about the next pane");
        assert_eq!(state.mode, ClientShellMode::Prefix);

        std::thread::sleep(std::time::Duration::from_millis(1_050));
        press(&mut state, combo);
        assert!(matches!(
            state.overlay,
            Some(ClientShellOverlay::ConfirmClose(_))
        ));
    }
}

#[test]
fn control_mode_confirms_a_close_once_another_key_was_used() {
    // The first key after the prefix is deliberate.
    for (combo, tab) in [(ch('x'), false), (ch('&'), true)] {
        let mut state = state();
        press(&mut state, PREFIX);
        let close = press(&mut state, combo);
        assert!(state.overlay.is_none());
        match methods(&close)[..] {
            [Method::TabClose(_)] => assert!(tab),
            [Method::PaneClose(_)] => assert!(!tab),
            ref other => panic!("{other:?}"),
        }
    }
    // "ex...": a word typed after a forgotten Esc must not kill the pane.
    for (combo, title) in [(ch('x'), "Close pane?"), (ch('&'), "Close tab?")] {
        let mut state = state();
        press(&mut state, PREFIX);
        press(&mut state, ch('u'));
        assert!(methods(&press(&mut state, combo)).is_empty());
        match state.overlay.as_ref() {
            Some(ClientShellOverlay::ConfirmClose(confirm)) => assert_eq!(confirm.title, title),
            other => panic!("{other:?}"),
        }
        press(&mut state, ESC);
        assert!(state.overlay.is_none());
        assert_eq!(state.mode, ClientShellMode::Prefix, "cancel keeps the mode");

        press(&mut state, combo);
        let close = press(&mut state, (KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            methods(&close)[..],
            [Method::PaneClose(_)] | [Method::TabClose(_)]
        ));
        assert_eq!(state.mode, ClientShellMode::Prefix);

        // A fresh prefix makes the close deliberate again.
        press(&mut state, PREFIX);
        assert_eq!(methods(&press(&mut state, combo)).len(), 1);
    }
    // `confirm_close = false` turns every close question off.
    let mut config = shipped();
    config.ui.confirm_close = false;
    let mut state = state_with(&config);
    press(&mut state, PREFIX);
    press(&mut state, ch('u'));
    assert_eq!(methods(&press(&mut state, ch('x'))).len(), 1);
}

#[test]
fn control_mode_survives_prompts_and_the_palette() {
    let mut state = state();
    press(&mut state, PREFIX);
    for combo in [ch('p'), ch('n'), ch('?'), ch('g')] {
        press(&mut state, combo);
        assert!(state.overlay.is_some(), "{combo:?}");
        assert!(
            !state.host_keyboard_report_all_requested(),
            "a prompt reads text as in typing mode"
        );
        press(&mut state, ESC);
        assert!(state.overlay.is_none(), "{combo:?}");
        assert_eq!(state.mode, ClientShellMode::Prefix, "{combo:?}");
        assert!(state.host_keyboard_report_all_requested());
    }
}

#[test]
fn control_mode_ends_when_another_mode_or_the_mouse_takes_over() {
    // Resize mode has its own keys and returns to typing.
    let mut resize = state();
    press(&mut resize, PREFIX);
    press(&mut resize, (KeyCode::Char('R'), KeyModifiers::SHIFT));
    assert_eq!(resize.mode, ClientShellMode::Resize);
    press(&mut resize, ESC);
    assert_eq!(resize.mode, ClientShellMode::Terminal);

    let mut clicked = state();
    press(&mut clicked, PREFIX);
    let pane = clicked.hits.panes[0].inner_rect;
    click(&mut clicked, pane.x, pane.y);
    assert_eq!(clicked.mode, ClientShellMode::Terminal);
    assert!(typed(&press(&mut clicked, ch('x'))));

    // The wheel only looks around.
    let mut scrolled = state();
    press(&mut scrolled, PREFIX);
    scrolled.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: pane.x,
        row: pane.y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert_eq!(scrolled.mode, ClientShellMode::Prefix);
}

#[test]
fn control_mode_paste_returns_to_typing_and_reaches_the_pane() {
    let mut state = state();
    press(&mut state, PREFIX);
    let paste = state.handle_raw_events(vec![RawInputEvent::Paste("exit".into())]);
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(typed(&paste));
    assert!(methods(&paste).is_empty());

    // An open prompt takes the paste and the mode stays.
    press(&mut state, PREFIX);
    press(&mut state, ch('n'));
    let paste = state.handle_raw_events(vec![RawInputEvent::Paste("name".into())]);
    assert!(!typed(&paste));
    assert_eq!(state.mode, ClientShellMode::Prefix);
}

#[test]
fn control_mode_keeps_copy_mode_underneath() {
    let mut state = state();
    press(&mut state, PREFIX);
    press(&mut state, ch('v'));
    assert_eq!(state.mode, ClientShellMode::Copy);
    press(&mut state, PREFIX);
    press(&mut state, ch('u'));
    assert_eq!(state.mode, ClientShellMode::Prefix);
    press(&mut state, ESC);
    assert_eq!(state.mode, ClientShellMode::Copy);
    // The palette's copy commands need copy mode itself.
    press(&mut state, PREFIX);
    press(&mut state, ch('p'));
    assert_eq!(state.mode, ClientShellMode::Copy);
}

#[test]
fn control_mode_turns_the_hostname_red_and_the_tabs_follow_its_width() {
    let mut state = state();
    let bar = state.layout(120, 30).tab_bar;
    let row = |frame: &FrameData| frame_rows(frame)[usize::from(bar.y)].clone();
    let typing = state.compose(120, 30).unwrap().frame;
    let first_tab = |state: &ClientShellState| state.hits.tabs[0].0.x;
    let pill = |state: &ClientShellState, text: &str| {
        let caps = state.config.tab_look.cap_widths();
        // One space of padding on each side; the first tab follows directly.
        caps.0 + caps.1 + text.chars().count() as u16 + 2
    };
    let host = state.active_session().to_owned();
    assert_eq!(first_tab(&state), pill(&state, &host), "no gap");
    assert!(!row(&typing).contains("Control"));

    press(&mut state, PREFIX);
    let frame = state.compose(120, 30).unwrap().frame;
    assert!(row(&frame).contains("Control Mode"), "{:?}", row(&frame));
    assert_eq!(first_tab(&state), pill(&state, "Control Mode"));
    let (x, y) = cell_symbol_position(&frame, bar, "Control Mode");
    let cell = frame.to_ratatui_buffer().unwrap()[(x, y)].clone();
    assert_eq!(cell.fg, state.config.palette.red, "it stands out on the red row");
    assert!(cell.modifier.contains(Modifier::BOLD));

    press(&mut state, ch('l'));
    let frame = state.compose(120, 30).unwrap().frame;
    assert!(row(&frame).contains("Control Mode"), "it stays");
    press(&mut state, ESC);
    assert_eq!(row(&state.compose(120, 30).unwrap().frame), row(&typing));
}

#[test]
fn control_mode_tab_click_selects_the_clicked_tab_as_the_row_moves() {
    let mut state = state();
    press(&mut state, PREFIX);
    state.compose(120, 30).unwrap();
    let (rect, id) = state.hits.tabs[1].clone();
    click(&mut state, rect.x, rect.y);
    assert_eq!(state.mode, ClientShellMode::Terminal);
    // Leaving control mode moves the tabs before the button is released.
    state.compose(120, 30).unwrap();
    assert_ne!(state.hits.tabs[1].0, rect);
    let released = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })]);
    match methods(&released)[..] {
        [Method::TabFocus(target)] => assert_eq!(target.tab_id, id),
        ref other => panic!("{other:?}"),
    }
}

#[test]
fn control_mode_without_a_hostname_pill_is_named_in_the_free_space_or_the_mode_bar() {
    let mut config = shipped();
    config.apollo.ui.tab_bar_left.clear();
    let mut state = state_with(&config);
    press(&mut state, PREFIX);
    let frame = state.compose(120, 30).unwrap().frame;
    let bar = state.layout(120, 30).tab_bar;
    let row = frame_rows(&frame)[usize::from(bar.y)].clone();
    assert!(row.contains(" Control Mode   esc Normal Mode   ? all keys"), "{row}");
    assert_eq!(state.hits.tabs.len(), 2, "the tabs stay");
    assert_all_red(&state, &frame, 120, 30, "no hostname");

    // With no room on the tab row, the red bar takes it.
    let bar_text = |state: &mut ClientShellState| {
        let frame = state.compose(70, 30).unwrap().frame;
        let bar = state.layout(70, 30).tab_bar;
        assert!(!state.hits.control_mode_on_tab_row);
        let red = state.config.palette.red;
        let buffer = frame.to_ratatui_buffer().unwrap();
        let row = frame_rows(&frame)[usize::from(bar.y)].clone();
        let label = cell_symbol_position(&frame, bar, "Control Mode").0;
        for x in bar.x..bar.right() {
            let label = x + 1 >= label && x < label + 13;
            assert_eq!(buffer[(x, bar.y)].bg == red, !label, "cell {x}: {row}");
        }
        row
    };
    let mut state = state_with(&config);
    attention(&mut state);
    press(&mut state, PREFIX);
    assert!(bar_text(&mut state).contains("send ctrl+q"));
    press(&mut state, ch('u'));
    assert!(!bar_text(&mut state).contains("send ctrl+q"));
}

#[test]
fn control_mode_is_named_in_full_at_every_width() {
    let mut state = state();
    press(&mut state, PREFIX);
    for cols in 24..=200 {
        let frame = state.compose(cols, 24).unwrap().frame;
        let text = frame_rows(&frame).join("\n");
        assert!(text.contains("Control Mode"), "{cols} columns: {text}");
    }
}

#[test]
fn control_mode_keeps_partial_redraws_while_the_pill_shows_it() {
    for pill in [true, false] {
        let mut config = shipped();
        if !pill {
            config.apollo.ui.tab_bar_left.clear();
        }
        let mut state = state_with(&config);
        press(&mut state, PREFIX);
        let before = state.compose(120, 30).unwrap().frame;
        let mut pane = surface().panes[0].clone();
        pane.content_revision = 2;
        let cell = crate::protocol::CellData {
            symbol: "N".into(),
            fg: 0,
            bg: 0,
            modifier: 0,
            skip: false,
            hyperlink: None,
        };
        let patch = crate::protocol::PaneSurfacePatch {
            boot_id: "boot-1".into(),
            projection_revision: 1,
            base_surface_revision: 1,
            surface_revision: 2,
            rows: vec![crate::protocol::PaneSurfacePatchRow {
                x: 0,
                y: 0,
                cells: vec![cell; 4],
            }],
            panes: vec![pane],
            cursor: surface().frame.cursor,
        };
        let ClientPaneSurfacePatchOutcome::Applied(composed) = state.apply_pane_surface_patch(patch)
        else {
            panic!("rejected");
        };
        assert!(composed.is_some());
        if let Some(composed) = composed {
            let patched = apply_composed_surface_patch(&before, composed).unwrap();
            let full = state.compose(120, 30).unwrap().frame;
            assert_eq!(patched.cells, full.cells);
            assert_eq!(patched.cursor, full.cursor);
        }
    }
}

#[test]
fn control_mode_ends_when_a_popup_command_starts() {
    let config = format!(
        "{DOT_CONFIGS_APOLLO}\n[[keys.command]]\nkey = 'prefix+t'\ntype = 'popup'\ncommand = 'popup'\n"
    );
    let mut state = state_with(&crate::config::config_with_apollo_for_test(&config));
    let mut snapshot = projected();
    snapshot.revision = 2;
    snapshot
        .commands
        .push(crate::protocol::ClientShellCommand {
            command_id: "popup".into(),
            binding_label: "prefix+t".into(),
            binding_labels: vec!["prefix+t".into()],
            action: crate::protocol::ClientShellCommandAction::Popup,
            description: None,
        });
    state.set_snapshot(Box::new(snapshot));
    press(&mut state, PREFIX);
    let invoke = press(&mut state, ch('t'));
    let [ClientShellAction::Endpoint { request, .. }] = invoke.actions.as_slice() else {
        panic!("{:?}", invoke.actions)
    };
    assert!(state.popup_pending);
    assert_eq!(state.mode, ClientShellMode::Terminal);
    // A popup that never opens leaves the shell typing, not in control mode.
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Err(ClientShellEndpointError {
            code: Some("command_failed".into()),
            message: "popup failed".into(),
        }),
    );
    assert!(!state.popup_pending);
    assert!(typed(&press(&mut state, ch('x'))));
}

#[test]
fn control_mode_palette_still_reports_a_command_that_did_nothing() {
    let mut state = state();
    // Copy mode needs scroll metrics, so it cannot start on this surface.
    state.set_endpoint_snapshot_for_generation(
        &ClientEndpointId::Local,
        1,
        Box::new(projected()),
    );
    let mut plain = surface();
    plain.surface_revision = 2;
    state.set_pane_surface(plain);
    press(&mut state, PREFIX);
    press(&mut state, ch('p'));
    for c in "copy mode".chars() {
        press(&mut state, ch(c));
    }
    let frame = state.compose(120, 30).unwrap();
    present_shell_test_frame(&mut state, frame);
    press(&mut state, (KeyCode::Enter, KeyModifiers::NONE));
    match state.overlay.as_ref() {
        Some(ClientShellOverlay::CommandPalette(palette)) => {
            assert_eq!(palette.notice, Some("Command unavailable"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn control_mode_lasts_while_a_workspace_selection_is_pending() {
    let mut state = state();
    press(&mut state, PREFIX);
    state.set_launch_workspace("not-here-yet".into());
    for combo in [ch('u'), PREFIX, ch('l')] {
        let ignored = press(&mut state, combo);
        assert!(ignored.requests.is_empty() && ignored.actions.is_empty());
        assert_eq!(state.mode, ClientShellMode::Prefix, "{combo:?}");
    }
    assert!(press(&mut state, ch('d')).detach);
    press(&mut state, ESC);
    assert!(!state.awaiting_workspace());
    assert_eq!(state.mode, ClientShellMode::Terminal);
}

/// The control mode row, with what may keep its own background: the label and
/// the active tab.
fn assert_all_red(state: &ClientShellState, frame: &FrameData, cols: u16, rows: u16, what: &str) {
    let bar = state.layout(cols, rows).tab_bar;
    let buffer = frame.to_ratatui_buffer().unwrap();
    let red = state.config.palette.red;
    let active = state
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.focused_tab_id.clone());
    let active = state
        .hits
        .tabs
        .iter()
        .find(|(_, id)| Some(id) == active.as_ref())
        .map(|(rect, _)| *rect)
        .unwrap_or_default();
    let label = state.hits.tab_bar_prefix;
    for x in bar.x..bar.right() {
        let cell = &buffer[(x, bar.y)];
        let at = ratatui::layout::Position::new(x, bar.y);
        if active.contains(at) || label.contains(at) {
            continue;
        }
        assert_eq!(cell.bg, red, "{what}: {cols} columns, cell {x} {:?}", cell.symbol());
        // The end cap of a red segment must not show as a patch of another color.
        if ["\u{e0ba}", "\u{e0bc}"].contains(&cell.symbol()) {
            let beside = |x: u16| active.contains(ratatui::layout::Position::new(x, bar.y));
            assert!(cell.fg == red || beside(x), "{what}: cap at {x}");
        }
    }
}

fn attention(state: &mut ClientShellState) {
    let mut projected = projected();
    for (number, status) in [(3, AgentStatus::Blocked), (4, AgentStatus::Working)] {
        let mut tab = projected.tabs[1].clone();
        tab.tab_id = format!("tab_{number}");
        tab.number = number;
        tab.label = format!("storefront #{number}");
        tab.agent_status = status;
        projected.tabs.push(tab);
    }
    state.set_snapshot(Box::new(projected));
}

#[test]
fn control_mode_turns_the_whole_tab_row_red_with_any_colors() {
    let full = include_str!("../../../../tests/fixtures/apollo_full.toml");
    let mut plain = shipped();
    plain.apollo.ui.tab_caps = None;
    plain.apollo.ui.tab_label = None;
    for (what, config) in [
        ("shipped", shipped()),
        ("custom colors", crate::config::config_with_apollo_for_test(full)),
        ("stock tabs", plain),
        ("defaults", Config::default()),
    ] {
        let mut state = state_with(&config);
        attention(&mut state);
        let typing = state.compose(120, 30).unwrap().frame;
        press(&mut state, PREFIX);
        for cols in 60..=200 {
            let frame = state.compose(cols, 30).unwrap().frame;
            if state.hits.control_mode_on_tab_row {
                assert_all_red(&state, &frame, cols, 30, what);
            }
        }
        state.compose(120, 30).unwrap();
        assert!(state.hits.control_mode_on_tab_row, "{what}");
        press(&mut state, ESC);
        let after = state.compose(120, 30).unwrap().frame;
        assert_eq!(after.cells, typing.cells, "{what}: Esc restores every cell");
    }
}

#[test]
fn control_mode_marks_the_active_tab_and_the_tabs_that_want_attention() {
    let mut state = state();
    attention(&mut state);
    press(&mut state, PREFIX);
    let frame = state.compose(160, 30).unwrap().frame;
    let buffer = frame.to_ratatui_buffer().unwrap();
    let cells = |id: &str| {
        let (rect, _) = state.hits.tabs.iter().find(|(_, tab)| tab == id).unwrap();
        (rect.x..rect.right())
            .map(|x| buffer[(x, rect.y)].clone())
            .filter(|cell| cell.symbol().chars().all(char::is_alphanumeric))
            .collect::<Vec<_>>()
    };
    let red = state.config.palette.red;
    let quiet = cells("tab_2");
    assert!(quiet.iter().all(|c| c.bg == red && !c.modifier.contains(Modifier::BOLD)));
    assert!(cells("tab_1").iter().all(|c| c.bg != red && c.modifier.contains(Modifier::BOLD)));
    assert!(cells("tab_3")
        .iter()
        .all(|c| c.bg == red && c.modifier.contains(Modifier::BOLD | Modifier::UNDERLINED)));
    assert!(cells("tab_4")
        .iter()
        .all(|c| c.modifier.contains(Modifier::BOLD) && !c.modifier.contains(Modifier::UNDERLINED)));
    // Only words are underlined, not the padding around them.
    let (rect, _) = &state.hits.tabs[2];
    assert!((rect.x..rect.right())
        .map(|x| &buffer[(x, rect.y)])
        .filter(|cell| cell.symbol() == " ")
        .all(|cell| !cell.modifier.contains(Modifier::UNDERLINED)));
}

#[test]
fn control_mode_hint_uses_free_space_only() {
    let mut state = state();
    attention(&mut state);
    press(&mut state, PREFIX);
    let mut seen = std::collections::BTreeSet::new();
    for cols in 24..=200 {
        let frame = state.compose(cols, 30).unwrap().frame;
        let bar = state.layout(cols, 30).tab_bar;
        if !state.hits.control_mode_on_tab_row {
            continue;
        }
        let row = frame_rows(&frame)[usize::from(bar.y)].clone();
        let full = row.contains("esc Normal Mode   ? all keys");
        let short = row.contains("esc back") || row.contains("esc Normal Mode");
        seen.insert((full, short));
        // Every tab keeps the place it has without the hint.
        let last = state.hits.tabs.last().unwrap().0.right();
        if short {
            let hint = cell_symbol_position(&frame, bar, "esc").0;
            assert!(hint >= last + 2, "{cols}: {row}");
        }
    }
    assert_eq!(seen.len(), 3, "full, short and hidden: {seen:?}");

    // With a popup open, Esc closes that first, so the hint goes away.
    press(&mut state, ch('p'));
    let frame = state.compose(200, 30).unwrap().frame;
    let bar = state.layout(200, 30).tab_bar;
    let row = &frame_rows(&frame)[usize::from(bar.y)];
    assert!(row.contains("Control Mode") && !row.contains("esc"), "{row}");

    // The hint names the key that is really bound.
    let mut config = shipped();
    config.keys.help = crate::config::BindingConfig::One("prefix+f1".into());
    let mut state = state_with(&config);
    press(&mut state, PREFIX);
    let text = frame_rows(&state.compose(200, 30).unwrap().frame).join("\n");
    assert!(text.contains("f1 all keys"), "{text}");
}

#[test]
fn control_mode_changes_no_cell_outside_the_tab_row() {
    let mut state = state();
    for cols in 24..=200 {
        let typing = state.compose(cols, 30).unwrap().frame;
        press(&mut state, PREFIX);
        let control = state.compose(cols, 30).unwrap().frame;
        let bar = state.layout(cols, 30).tab_bar;
        if state.hits.control_mode_on_tab_row {
            for (index, (before, after)) in typing.cells.iter().zip(&control.cells).enumerate() {
                let (x, y) = (index as u16 % cols, index as u16 / cols);
                if !bar.contains(ratatui::layout::Position::new(x, y)) {
                    assert_eq!(before, after, "{cols} columns: cell {x},{y}");
                }
            }
        }
        press(&mut state, ESC);
    }
}

#[test]
fn an_old_prefix_label_in_the_config_draws_nothing() {
    let config = |label: &str| {
        crate::config::config_with_apollo_for_test(&format!(
            "[apollo.ui]\ntab_bar_left = [{{ type = \"session\", pad = 1 }}]\ntab_bar_right = [{label}{{ type = \"text\", text = \"end\" }}]\n"
        ))
    };
    let mut old = state_with(&config("{ type = \"prefix\", text = \"PREFIX\", fg = \"#d5c4a1\", bg = \"#141617\" }, "));
    let mut new = state_with(&config(""));
    for _ in 0..2 {
        let (a, b) = (old.compose(120, 30).unwrap(), new.compose(120, 30).unwrap());
        assert_eq!(frame_rows(&a.frame), frame_rows(&b.frame));
        press(&mut old, PREFIX);
        press(&mut new, PREFIX);
    }
}

/// Everything a popup draws stays inside its frame, and the frame is whole.
fn assert_inside(frame: &FrameData, base: &FrameData, popup: Rect, what: &str) {
    let (buffer, base) = (frame.to_ratatui_buffer().unwrap(), base.to_ratatui_buffer().unwrap());
    for y in 0..frame.height {
        for x in 0..frame.width {
            let symbol = buffer[(x, y)].symbol();
            if !popup.contains(ratatui::layout::Position::new(x, y)) {
                assert_eq!(symbol, base[(x, y)].symbol(), "{what}: drew outside at {x},{y}");
            } else if x == popup.x || x + 1 == popup.right() {
                let corner = y == popup.y || y + 1 == popup.bottom();
                assert!(corner || symbol == "│", "{what}: {symbol:?} on the frame at {x},{y}");
            } else if y == popup.y || y + 1 == popup.bottom() {
                assert_eq!(symbol, "─", "{what}: on the frame at {x},{y}");
            }
        }
    }
}

fn long_names() -> Config {
    crate::config::config_with_apollo_for_test(&format!(
        "{DOT_CONFIGS_APOLLO}\n[[keys.command]]\nkey = ['prefix+ctrl+alt+shift+f1', 'prefix+ctrl+alt+shift+f2', 'ctrl+alt+shift+f3']\ntype = 'popup'\ncommand = 'popup'\ndescription = '{}'\n",
        "a very long description 汉字 ".repeat(6)
    ))
}

#[test]
fn control_mode_palette_and_help_name_keys_without_prefix_and_stay_in_their_frame() {
    for config in [shipped(), long_names()] {
        for open in ['p', '?'] {
            let mut state = state_with(&config);
            let mut shown = String::new();
            for (cols, rows) in (24..=160).map(|cols| (cols, 30)).chain((8..=50).map(|rows| (100, rows))) {
                let Some(base) = state.compose(cols, rows).map(|composed| composed.frame) else {
                    continue;
                };
                press(&mut state, PREFIX);
                press(&mut state, ch(open));
                for _ in 0..8 {
                    // Too small for the popup: nothing new is drawn.
                    let Some(frame) = state.compose(cols, rows).map(|composed| composed.frame) else {
                        break;
                    };
                    let popup = if open == 'p' { state.hits.palette_popup } else { state.hits.help_popup };
                    if popup.is_empty() {
                        break;
                    }
                    // The tab row changes with the mode, not with the popup.
                    let bar = state.layout(cols, rows).tab_bar;
                    let mut under = base.clone();
                    for x in bar.x..bar.right() {
                        let at = usize::from(bar.y) * usize::from(cols) + usize::from(x);
                        under.cells[at] = frame.cells[at].clone();
                    }
                    if !popup.intersects(bar) {
                        assert_inside(&frame, &under, popup, &format!("{open} {cols}x{rows}"));
                    }
                    shown.push_str(&frame_rows(&frame).join("\n"));
                    press(&mut state, (KeyCode::PageDown, KeyModifiers::NONE));
                }
                press(&mut state, ESC);
                press(&mut state, ESC);
                assert_eq!(state.mode, ClientShellMode::Terminal);
            }
            assert!(!shown.contains("prefix"), "{open}: the word is gone");
            assert!(shown.contains("Control Mode"));
        }
    }
}

#[test]
fn palette_says_when_each_key_works_and_still_finds_the_config_spelling() {
    let mut state = state();
    press(&mut state, PREFIX);
    press(&mut state, ch('p'));
    for c in "prefix+x".chars() {
        press(&mut state, ch(c));
    }
    let text = frame_rows(&state.compose(120, 30).unwrap().frame).join("\n");
    let row = text.lines().find(|line| line.contains("close pane")).expect(&text);
    assert!(row.contains("[Control Mode + x]"), "{row}");
    // Two keys share one label, and a key of another place names it.
    for (query, want) in [
        ("rename workspace", "[Control Mode + $ / shift+w]"),
        ("open cursor link", "[o in copy mode]"),
    ] {
        press(&mut state, ESC);
        for c in query.chars() {
            press(&mut state, ch(c));
        }
        let text = frame_rows(&state.compose(140, 30).unwrap().frame).join("\n");
        assert!(text.contains(want), "{query}: {text}");
    }

    let mut config = shipped();
    config.keys.zoom = crate::config::BindingConfig::Many(vec!["prefix+z".into(), "ctrl+alt+z".into()]);
    let mut state = state_with(&config);
    press(&mut state, PREFIX);
    press(&mut state, ch('p'));
    for c in "zoom pane".chars() {
        press(&mut state, ch(c));
    }
    let text = frame_rows(&state.compose(120, 30).unwrap().frame).join("\n");
    assert!(text.contains("[Control Mode + z] [ctrl+alt+z in Normal Mode]"), "{text}");
}

#[test]
fn control_mode_label_is_never_cut_on_a_narrow_tab_row() {
    for position in [TabBarPositionConfig::Top, TabBarPositionConfig::Bottom] {
        let mut config = shipped();
        config.ui.tab_bar_position = position;
        let mut state = state_with(&config);
        attention(&mut state);
        press(&mut state, PREFIX);
        for popup in [false, true] {
            if popup {
                press(&mut state, ch('p'));
            }
            for cols in 24..=200 {
                let Some(frame) = state.compose(cols, 30) else {
                    continue;
                };
                let text = frame_rows(&frame).join("\n");
                assert!(!text.contains("Contro\u{2026}") && !text.contains("Control\u{2026}"), "{cols}: {text}");
                let bar = state.layout(cols, 30).tab_bar;
                let row = &frame_rows(&frame)[usize::from(bar.y)];
                assert!(row.matches("Control").count() <= 1, "{cols}: {row}");
                assert_eq!(row.contains("Control"), row.contains("Control Mode"), "{cols}: {row}");
            }
        }
    }
}

#[test]
fn control_mode_hint_names_only_a_key_that_works_there() {
    let hint = |help: Option<&str>, palette: &str| {
        let mut config = shipped();
        if let Some(help) = help {
            config.keys.help = crate::config::BindingConfig::one(help);
        }
        config.apollo.ui.command_palette_key = palette.into();
        let mut state = state_with(&config);
        press(&mut state, PREFIX);
        frame_rows(&state.compose(200, 30).unwrap().frame).join("\n")
    };
    assert!(hint(None, "prefix+p").contains("? all keys"));
    // The palette took the key, or it works only in Normal Mode.
    assert!(!hint(None, "prefix+?").contains("all keys"));
    assert!(!hint(Some("ctrl+f1"), "prefix+p").contains("all keys"));
}

#[test]
fn palette_and_help_find_the_text_they_show() {
    let mut config = shipped();
    config.keys.zoom =
        crate::config::BindingConfig::Many(vec!["prefix+z".into(), "ctrl+alt+z".into()]);
    for (open, query, want) in [
        ('p', "control mode + x", "close pane"),
        ('p', "ctrl+alt+z in normal mode", "zoom pane"),
        ('p', "resize mode", "resize mode"),
        ('?', "w / s", "workspace navigation"),
        ('?', "prefix+x", "close pane"),
    ] {
        let mut state = state_with(&config);
        press(&mut state, PREFIX);
        press(&mut state, ch(open));
        if open == '?' {
            press(&mut state, ch('/'));
        }
        for c in query.chars() {
            press(&mut state, ch(c));
        }
        let text = frame_rows(&state.compose(140, 30).unwrap().frame).join("\n");
        assert!(text.contains(want), "{query}: {text}");
        // Every row names a mode; that must not make every row a match.
        assert!(query != "resize mode" || !text.contains("resize pane"), "{text}");
    }
}

#[test]
fn palette_names_the_place_of_a_key_whatever_its_row_does_now() {
    let state = state();
    let rows = state.palette_rows(&CommandPalette::default());
    let mut checked = 0;
    for spec in crate::input::APOLLO_COMMANDS {
        if spec.key.is_empty() || spec.key.contains("prefix+") {
            continue;
        }
        let row = rows.iter().find(|row| row.id == spec.id).unwrap();
        let place = spec.context.split(',').next().unwrap();
        assert_eq!(row.key_chips(), [format!("[{} in {place}]", spec.key)], "{}", spec.id);
        checked += 1;
    }
    assert!(checked >= 4);
}

#[test]
fn palette_key_labels_are_whole_or_end_in_an_ellipsis() {
    let mut state = state();
    press(&mut state, PREFIX);
    press(&mut state, ch('p'));
    for c in "close pane".chars() {
        press(&mut state, ch(c));
    }
    let mut whole = 0;
    for cols in 20..=120 {
        let Some(frame) = state.compose(cols, 30) else {
            continue;
        };
        let rows = frame_rows(&frame);
        let Some(line) = rows.iter().find(|line| line.contains("[Con")) else {
            continue;
        };
        let label = &line[line.find("[Con").unwrap()..line.rfind('│').unwrap()];
        let shown = label.split('│').next().unwrap().trim_end();
        let room = state.hits.palette_popup.width.saturating_sub(2);
        assert!(
            shown == "[Control Mode + x]" || (shown.ends_with('…') && room < 18),
            "{cols}: {shown:?} in {room}"
        );
        whole += usize::from(room == 18 && shown.ends_with(']'));
    }
    assert_eq!(whole, 1, "an exact fit keeps its bracket");
}
