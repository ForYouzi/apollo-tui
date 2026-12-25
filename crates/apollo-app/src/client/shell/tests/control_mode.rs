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
    let mut state = ClientShellState::new(ClientShellConfig::from_config_for(config, true));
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
        // One space of padding on each side, then one cell before the tabs.
        caps.0 + caps.1 + text.chars().count() as u16 + 3
    };
    let host = state.active_session().to_owned();
    assert_eq!(first_tab(&state), pill(&state, &host), "no gap");
    assert!(!row(&typing).contains("CTRL"));

    press(&mut state, PREFIX);
    let frame = state.compose(120, 30).unwrap().frame;
    assert!(row(&frame).contains("CTRL"), "{:?}", row(&frame));
    assert!(!row(&frame).contains("PREFIX"), "one indicator is enough");
    assert_eq!(first_tab(&state), pill(&state, "CTRL"));
    let (x, y) = cell_symbol_position(&frame, bar, "CTRL");
    let red = state.config.palette.red;
    assert_eq!(frame.to_ratatui_buffer().unwrap()[(x, y)].bg, red);

    press(&mut state, ch('l'));
    let frame = state.compose(120, 30).unwrap().frame;
    assert!(row(&frame).contains("CTRL"), "it stays");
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
fn control_mode_without_a_hostname_pill_draws_the_mode_bar() {
    let mut config = shipped();
    config.apollo.ui.tab_bar_left.clear();
    let mut state = state_with(&config);
    press(&mut state, PREFIX);
    let frame = state.compose(120, 30).unwrap().frame;
    let text = frame_rows(&frame).join("\n");
    assert!(text.contains(" CTRL "), "{text}");
    assert!(text.contains("send prefix"));
    press(&mut state, ch('u'));
    let frame = state.compose(120, 30).unwrap().frame;
    let text = frame_rows(&frame).join("\n");
    assert!(text.contains(" CTRL ") && !text.contains("send prefix"));
}

#[test]
fn control_mode_is_named_in_full_at_every_width() {
    let mut state = state();
    press(&mut state, PREFIX);
    for cols in 24..=200 {
        let frame = state.compose(cols, 24).unwrap().frame;
        let text = frame_rows(&frame).join("\n");
        assert!(text.contains("CTRL"), "{cols} columns: {text}");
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
        assert_eq!(composed.is_some(), pill);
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
