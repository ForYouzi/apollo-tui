use super::*;

#[path = "navigator_presentation.rs"]
mod navigator_presentation;
#[path = "sidebar_memory.rs"]
mod sidebar_memory;
#[path = "navigator_search.rs"]
mod navigator_search;
#[path = "workspace_navigation.rs"]
mod workspace_navigation;
use crate::client::endpoint::{
    ClientEndpointId, ClientEndpointStatus, ProfileId, SavedSshEndpoint,
};
use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};

pub(super) fn remote_profile() -> SavedSshEndpoint {
    SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "dev@build.example".into(),
        session: "agents".into(),
        enabled: true,
    }
}

pub(super) fn agent(
    name: &str,
    status: crate::api::schema::AgentStatus,
    state_change_seq: u64,
) -> ClientShellAgent {
    ClientShellAgent {
        pane_id: "pane_1".into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_1".into(),
        name: Some(name.into()),
        display_agent: None,
        agent: Some("pi".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: status,
        state_change_seq,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: true,
    }
}

fn current_workspace_view() -> crate::api::schema::AgentViewSetParams {
    use crate::api::schema::{
        AgentViewBuiltinField, AgentViewContext, AgentViewField, AgentViewFilter, AgentViewValue,
    };

    crate::api::schema::AgentViewSetParams {
        source: "example.views".into(),
        label: Some("current space".into()),
        filter: Some(AgentViewFilter::Eq {
            field: AgentViewField::Builtin(AgentViewBuiltinField::WorkspaceId),
            value: AgentViewValue::Context {
                context: AgentViewContext::CurrentWorkspaceId,
            },
        }),
        sort: Vec::new(),
    }
}

fn state_with_remote() -> (ClientShellState, ClientEndpointId) {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    let profile = remote_profile();
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.workspaces[0].label = "remote-workspace".into();
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));
    (state, endpoint_id)
}

#[test]
fn what_waits_for_a_new_pane_never_goes_to_another_machine_and_the_next_line_goes_whole() {
    let (mut state, remote) = state_with_remote();
    let opened = state.handle_input_bytes(b"\x02v");
    assert!(matches!(&opened.actions[..], [ClientShellAction::Endpoint { .. }]));
    assert!(state.handle_input_bytes(b"\x1b").requests.is_empty());
    assert!(state.handle_input_bytes(b"half").requests.is_empty());
    assert!(state.activate_endpoint_projection(&remote));
    state.set_pane_surface(surface());
    let left = state.typed_ahead(std::time::Instant::now()).unwrap();
    assert!(state.handle_raw_events(left).requests.is_empty());
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.handle_input_bytes(b"er\r").requests.is_empty(), "the rest of that line");
    let typed = state.handle_input_bytes(b"ls\r");
    let [ClientMessage::ClientShellPaneInput { events, .. }] = &typed.requests[..] else {
        panic!("one line: {:?}", typed.requests);
    };
    assert_eq!(events.len(), 3, "{events:?}");
}

/// Keys as text, and the pane that gets them.
fn typed(out: &ClientShellInput) -> Vec<(String, String)> {
    let text = |event: &ClientPaneInputEvent| match event {
        ClientPaneInputEvent::Key { code: crate::protocol::ClientKeyCode::Char(key), .. } => key.to_string(),
        ClientPaneInputEvent::Key { code: crate::protocol::ClientKeyCode::Enter, .. } => "\n".into(),
        other => format!("{other:?}"),
    };
    let requests = out.requests.iter().filter_map(|request| match request {
        ClientMessage::ClientShellPaneInput { pane_id, events } => {
            Some((pane_id.clone(), events.iter().map(text).collect()))
        }
        _ => None,
    });
    requests.collect()
}

/// A window that shows this computer, and its pane `pane_there` on the other machine.
fn goes_to_remote(after: &[u8]) -> (ClientShellState, ClientEndpointId, ClientShellInput) {
    let (mut state, remote) = state_with_remote();
    let mut there = snapshot();
    there.boot_id = "remote-boot".into();
    there.panes[0].pane_id = "pane_there".into();
    there.focused_pane_id = Some("pane_there".into());
    state.set_endpoint_snapshot(&remote, Box::new(there));
    let mut out = ClientShellInput::default();
    assert!(state.activate_endpoint(remote.clone(), &mut out));
    let [ClientShellAction::ActivateEndpoint { endpoint_id, target, .. }] = &out.actions[..] else {
        panic!("a change: {:?}", out.actions);
    };
    state.goes_to_machine(endpoint_id, target.as_ref(), std::time::Instant::now());
    let typed = state.handle_input_bytes(after);
    (state, remote, typed)
}

fn shows_remote(state: &mut ClientShellState, remote: &ClientEndpointId) {
    assert!(state.activate_endpoint_projection(remote));
    let mut surface = surface();
    surface.boot_id = "remote-boot".into();
    surface.panes[0].pane_id = "pane_there".into();
    state.set_pane_surface(surface);
}

#[test]
fn keys_during_a_change_to_another_machine_reach_it_in_order_and_once() {
    let now = std::time::Instant::now();
    let (mut state, remote, out) = goes_to_remote(b"ls");
    assert_eq!(typed(&out), [], "the old pane gets nothing");
    state.machine_change(true, true, now);
    assert!(state.typed_ahead(now).is_none());
    // The picture can come before the change is over.
    shows_remote(&mut state, &remote);
    assert_eq!(typed(&state.handle_input_bytes(b" -l\r")), []);
    state.machine_change(true, true, now);
    assert!(state.typed_ahead(now).is_none());

    state.machine_change(false, true, now);
    let waited = state.typed_ahead(now).unwrap();
    let out = state.handle_raw_events(waited);
    let all: String = typed(&out).into_iter().map(|(pane, text)| { assert_eq!(pane, "pane_there"); text }).collect();
    assert_eq!(all, "ls -l\n");
    assert!(state.visible_endpoint_notice.is_none());
    assert!(state.typed_ahead(now).is_none(), "only once");
    assert_eq!(typed(&state.handle_input_bytes(b"x")), [("pane_there".into(), "x".into())]);
}

#[test]
fn a_click_on_the_first_picture_of_another_machine_waits_in_order_with_the_keys() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let now = std::time::Instant::now();
    let mouse = |kind, (column, row): (u16, u16)| {
        let modifiers = crossterm::event::KeyModifiers::NONE;
        vec![RawInputEvent::Mouse(MouseEvent { kind, column, row, modifiers })]
    };
    let (mut state, remote, _) = goes_to_remote(b"");
    state.compose(120, 40).unwrap();
    let old = state.hits.panes[0].inner_rect;
    // It was for what was there before.
    state.handle_raw_events(mouse(MouseEventKind::Down(MouseButton::Left), (old.x, old.y)));
    assert!(state.ahead.is_empty());
    shows_remote(&mut state, &remote);
    state.compose(120, 40).unwrap();
    let pane = state.hits.panes[0].inner_rect;
    for kind in [MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left)] {
        let out = state.handle_raw_events(mouse(kind, (pane.x, pane.y)));
        assert!(out.requests.is_empty() && out.actions.is_empty(), "it would be lost");
    }
    state.handle_input_bytes(b"ls");
    state.machine_change(false, true, now);
    let waited = state.typed_ahead(now).unwrap();
    assert_eq!(waited.len(), 4);
    assert!(matches!(waited[..2], [RawInputEvent::Mouse(_), RawInputEvent::Mouse(_)]), "{waited:?}");

    // A click alone is no line that somebody misses.
    let (mut state, remote, _) = goes_to_remote(b"");
    shows_remote(&mut state, &remote);
    state.compose(120, 40).unwrap();
    state.handle_raw_events(mouse(MouseEventKind::Down(MouseButton::Left), (pane.x, pane.y)));
    assert!(!state.machine_change(false, false, now));
    assert!(state.typed_ahead(now).is_none());
}

/// Two panes side by side on the other machine, in a window with so many columns.
fn shows_two(state: &mut ClientShellState, cols: u16) {
    let mut wide = surface();
    (wide.boot_id, wide.surface_revision) = ("remote-boot".into(), u64::from(cols));
    let size = state.surface_size(cols, 40);
    let blank = Buffer::empty(Rect::new(0, 0, size.cols, size.rows));
    wide.frame = FrameData::from_ratatui_buffer(&blank, None);
    let half = size.cols / 2;
    wide.panes = [("pane_left", 0, half), ("pane_there", half, size.cols - half)]
        .map(|(id, x, width)| {
            let rect = SurfaceRect { x, y: 0, width, height: size.rows };
            PaneSurfacePane { pane_id: id.into(), rect, inner_rect: rect, ..surface().panes.remove(0) }
        })
        .into();
    state.set_pane_surface(wide);
    state.compose(cols, 40).unwrap();
}

#[test]
fn a_click_that_waits_is_for_its_pane_also_in_a_window_of_another_size() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let now = std::time::Instant::now();
    let begins = || {
        let (mut state, remote, _) = goes_to_remote(b"");
        assert!(state.activate_endpoint_projection(&remote));
        shows_two(&mut state, 120);
        let right = state.hits.panes[1].inner_rect;
        let (column, row) = (right.x + 2, right.y + 3);
        for kind in [MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left)] {
            let modifiers = crossterm::event::KeyModifiers::NONE;
            state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent { kind, column, row, modifiers })]);
        }
        state.handle_input_bytes(b"ls");
        state.invalidate_pane_surface();
        state.machine_change(false, true, now);
        assert!(state.typed_ahead(now).is_none(), "nothing is drawn");
        state
    };
    let mut state = begins();
    shows_two(&mut state, 200);
    let right = state.hits.panes[1].inner_rect;
    let waited = state.typed_ahead(now).unwrap();
    let RawInputEvent::Mouse(click) = &waited[0] else { panic!("{waited:?}") };
    assert_eq!((click.column, click.row, waited.len()), (right.x + 2, right.y + 3, 4));

    // That pane is gone: nobody gets the keys.
    let mut state = begins();
    shows_remote(&mut state, &ClientEndpointId::Ssh(remote_profile().id));
    let mut other = state.pane_surface.clone().unwrap();
    (other.panes[0].pane_id, other.surface_revision) = ("pane_left".into(), 300);
    state.set_pane_surface(other);
    state.compose(120, 40).unwrap();
    assert!(state.typed_ahead(now).is_none());
    assert!(state.typed_ahead(now + std::time::Duration::from_secs(2)).is_none());
    assert_eq!(state.visible_endpoint_notice.as_ref().unwrap().title, "Your keys were not sent");
    assert_eq!(typed(&state.handle_input_bytes(b"\r")), [], "the rest of that line");
}

#[test]
fn a_change_that_fails_drops_the_line_and_says_so() {
    let now = std::time::Instant::now();
    let (mut state, _, _) = goes_to_remote(b"rm x");
    state.receive_endpoint_unavailable("remote: it did not answer".into());
    assert!(state.machine_change(false, true, now), "the notice is drawn at once");
    assert!(!state.machine_change(false, true, now));
    assert!(state.typed_ahead(now).is_none());
    assert_eq!(typed(&state.handle_input_bytes(b"y\r")), [], "the rest of that line");
    assert_eq!(typed(&state.handle_input_bytes(b"ls")).len(), 1, "the next line is whole");
    let notice = state.visible_endpoint_notice.as_ref().unwrap();
    assert_eq!(notice.title, "Your keys were not sent");
    assert_eq!(notice.body, "remote: it did not answer");
}

#[test]
fn a_change_that_fails_without_keys_keeps_its_own_notice() {
    let now = std::time::Instant::now();
    let (mut state, _, _) = goes_to_remote(b"");
    state.receive_endpoint_unavailable("remote: it did not answer".into());
    assert!(!state.machine_change(false, true, now));
    let notice = state.visible_endpoint_notice.as_ref().unwrap();
    assert_eq!(notice.title, "Endpoint unavailable");
    assert_eq!(typed(&state.handle_input_bytes(b"ls")).len(), 1);
}

#[test]
fn keys_wait_ten_seconds_at_most_for_another_machine() {
    let (mut state, _, _) = goes_to_remote(b"ls");
    let late = std::time::Instant::now() + std::time::Duration::from_secs(11);
    assert!(state.machine_change(true, true, late), "the notice is drawn at once");
    assert!(state.typed_ahead(late).is_none());
    assert_eq!(state.visible_endpoint_notice.as_ref().unwrap().title, "Your keys were not sent");
}

#[test]
fn who_goes_to_a_third_machine_drops_what_was_for_the_second() {
    let now = std::time::Instant::now();
    let (mut state, remote, _) = goes_to_remote(b"ls");
    state.goes_to_machine(&ClientEndpointId::Local, None, now);
    state.pauses();
    assert_eq!(typed(&state.handle_input_bytes(b"pwd")), []);
    // The same change, seen again in the next round, keeps what was typed since.
    state.goes_to_machine(&ClientEndpointId::Local, None, now);
    state.machine_change(false, true, now);
    let waited = state.typed_ahead(now).unwrap();
    let out = typed(&state.handle_raw_events(waited));
    let all: String = out.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(all, "pwd", "{out:?}");
    assert!(out.iter().all(|(pane, _)| pane != "pane_there"));
    let notice = state.visible_endpoint_notice.as_ref().unwrap();
    assert_eq!((notice.title.as_str(), notice.body.as_str()), ("Your keys were not sent", "You went elsewhere."));
    assert_ne!(state.active_endpoint_id, remote);
}

#[test]
fn a_machine_that_is_lost_right_after_its_first_picture_gets_no_keys() {
    let now = std::time::Instant::now();
    let (mut state, remote, _) = goes_to_remote(b"ls\r");
    shows_remote(&mut state, &remote);
    state.receive_endpoint_unavailable("remote: its line is cut".into());
    assert!(state.machine_change(false, false, now));
    assert!(state.typed_ahead(now).is_none());
    assert_eq!(state.visible_endpoint_notice.as_ref().unwrap().body, "remote: its line is cut");
}

#[test]
fn a_popup_there_gets_all_keys_in_order_once_it_is_in_front() {
    let now = std::time::Instant::now();
    let (mut state, remote, _) = goes_to_remote(b"ab");
    shows_remote(&mut state, &remote);
    state.popup_terminal_id = Some("popup_there".into());
    assert!(state.handle_input_bytes(b"cd\r").requests.is_empty(), "the change goes on");
    state.machine_change(false, true, now);
    let waited = state.typed_ahead(now).unwrap();
    let out = state.handle_raw_events(waited);
    let keys = out.requests.iter().map(|request| match request {
        ClientMessage::ClientShellPopupInput { terminal_id, events } => {
            assert_eq!(terminal_id, "popup_there");
            events.len()
        }
        other => panic!("{other:?}"),
    });
    assert_eq!(keys.sum::<usize>(), 5);
}

#[test]
fn what_is_typed_before_the_first_picture_goes_to_the_machine_that_the_window_starts_with() {
    let now = std::time::Instant::now();
    let (mut state, remote, _) = goes_to_remote(b"");
    state.machine_change(false, true, now);
    state.pane_surface = None;
    state.expects_picture(now);
    assert_eq!(typed(&state.handle_input_bytes(b"l")), []);
    state.goes_to_machine(&remote, None, now);
    assert_eq!(typed(&state.handle_input_bytes(b"s")), []);
    shows_remote(&mut state, &remote);
    state.machine_change(false, true, now);
    let waited = state.typed_ahead(now).unwrap();
    let out = typed(&state.handle_raw_events(waited));
    let all: String = out.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(all, "ls");
}

#[test]
fn what_is_for_a_place_that_the_window_cannot_reach_goes_nowhere() {
    let now = std::time::Instant::now();
    let (mut state, remote, _) = goes_to_remote(b"");
    // While that change goes on, the person asks for a workspace there that is gone.
    let gone = ClientEndpointFocusTarget::Workspace("ws_gone".into());
    state.goes_to_machine(&remote, Some(&gone), now);
    assert_eq!(typed(&state.handle_input_bytes(b"rm x\r")), []);
    state.reject_stale_navigator_activation();
    state.machine_refused(now);
    assert!(state.machine_change(true, true, now));
    let notice = state.visible_endpoint_notice.as_ref().unwrap();
    assert_eq!(notice.title, "Your keys were not sent");
    assert_eq!(notice.body, "Reopen the navigator and select the target again.");
    shows_remote(&mut state, &remote);
    state.machine_change(false, true, now);
    assert!(state.typed_ahead(now).is_none());
}

#[test]
fn that_keys_were_dropped_shows_while_the_window_still_changes() {
    let now = std::time::Instant::now();
    let (shell, remote, _) = goes_to_remote(b"");
    let mut client = crate::client::ClientState::test_new();
    client.reported_size = (100, 30);
    client.shell = Some(shell);
    client.freeze_presentation();
    let shell = client.shell.as_mut().unwrap();
    let gone = ClientEndpointFocusTarget::Workspace("ws_gone".into());
    shell.goes_to_machine(&remote, Some(&gone), now);
    shell.handle_input_bytes(b"rm x\r");
    shell.machine_refused(now);
    client.settle_machine_change(true, true, now);
    let frame = client.blit_encoder.last_frame().expect("a picture");
    let rows = frame_rows(frame);
    assert!(rows.iter().any(|row| row.contains("Your keys were not sent")), "{rows:?}");
}

#[test]
fn the_rest_of_a_line_whose_beginning_was_refused_goes_nowhere_too() {
    let now = std::time::Instant::now();
    let (mut state, remote, _) = goes_to_remote(b"");
    let gone = ClientEndpointFocusTarget::Workspace("ws_gone".into());
    state.goes_to_machine(&remote, Some(&gone), now);
    assert_eq!(typed(&state.handle_input_bytes(b"rm x")), []);
    state.machine_refused(now);
    // The first change still goes on, and Enter comes only now.
    assert_eq!(typed(&state.handle_input_bytes(b"y\r")), []);
    assert_eq!(typed(&state.handle_input_bytes(b"ls\r")), []);
    shows_remote(&mut state, &remote);
    state.machine_change(false, true, now);
    let waited = state.typed_ahead(now).unwrap();
    let out = typed(&state.handle_raw_events(waited));
    let all: String = out.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(all, "ls\n", "the next line is whole");
}

#[test]
fn a_refusal_counts_and_shows_also_after_the_first_change_is_over() {
    let now = std::time::Instant::now();
    let (mut state, remote, _) = goes_to_remote(b"");
    let gone = ClientEndpointFocusTarget::Workspace("ws_gone".into());
    state.goes_to_machine(&remote, Some(&gone), now);
    state.handle_input_bytes(b"rm x");
    state.machine_refused(now);
    shows_remote(&mut state, &remote);
    let frame = state.compose(100, 30).unwrap();
    assert!(frame_rows(&frame).iter().any(|row| row.contains("Your keys were not sent")));
    // Enter comes before the window noticed that the change is over, or right after it.
    assert_eq!(typed(&state.handle_input_bytes(b"y")), []);
    state.machine_change(false, true, now);
    assert!(state.typed_ahead(now).is_none());
    assert_eq!(typed(&state.handle_input_bytes(b"\r")), []);
    let next = typed(&state.handle_input_bytes(b"ls"));
    assert_eq!(next.iter().map(|(_, text)| text.as_str()).collect::<String>(), "ls");
}

#[test]
fn a_notice_about_keys_from_an_earlier_change_goes_with_the_next_one() {
    let now = std::time::Instant::now();
    let (mut state, remote, _) = goes_to_remote(b"ls");
    state.machine_change(false, true, now);
    assert!(state.visible_endpoint_notice.is_some(), "the first change did not work");
    state.goes_to_machine(&remote, None, now);
    state.handle_input_bytes(b"pwd\r");
    shows_remote(&mut state, &remote);
    assert!(state.visible_endpoint_notice.is_none(), "these keys do arrive");
}

#[test]
fn a_notice_from_before_is_not_the_reason() {
    let now = std::time::Instant::now();
    let (mut state, remote) = state_with_remote();
    state.receive_endpoint_unavailable("something else".into());
    state.goes_to_machine(&remote, None, now);
    state.handle_input_bytes(b"ls");
    state.machine_change(false, true, now);
    assert_eq!(state.visible_endpoint_notice.as_ref().unwrap().body, "Build is not in front");
}

#[test]
fn keys_in_the_same_write_as_the_key_that_changes_the_machine_wait_too() {
    let (mut state, remote) = state_with_remote();
    let mut out = ClientShellInput::default();
    assert!(state.activate_endpoint(remote, &mut out));
    state.note_machine_change(&out.actions);
    assert_eq!(typed(&state.handle_input_bytes(b"ls\r")), []);
}

/// Types `a`, this and `b` while a split on another machine is on its way. Gives what goes out once
/// it is there, or once it is known that it does not start.
fn waits_on_another_machine(typed: &str, starts: bool) -> Vec<String> {
    use crate::client::clipboard_images::{brings, endpoint_accepts_local_images};

    let (mut state, remote) = state_with_remote();
    assert!(state.activate_endpoint_projection(&remote));
    assert!(endpoint_accepts_local_images(false, &remote, true));
    let opened = state.handle_input_bytes(b"\x02v");
    let [ClientShellAction::Endpoint { request, .. }] = &opened.actions[..] else {
        panic!("a split: {:?}", opened.actions);
    };
    state.mode = ClientShellMode::Terminal;
    for typed in ["a", typed, "b"] {
        assert_eq!(state.clipboard_image_target(), None, "the old pane gets none");
        assert!(state.handle_input_bytes(typed.as_bytes()).requests.is_empty());
    }
    assert!(state.typed_ahead(std::time::Instant::now()).is_none());

    let crate::api::schema::ResponseResult::PaneInfo { mut pane } = pane_scroll_result(0, 0, 1)
    else {
        panic!("a pane");
    };
    pane.pane_id = "pane_new".into();
    let answer = if starts {
        Ok(crate::api::schema::ResponseResult::PaneInfo { pane })
    } else {
        Err(ClientShellEndpointError {
            code: Some("denied".into()),
            message: "no".into(),
        })
    };
    state.handle_endpoint_result("remote-boot", &request.id, answer);
    if starts {
        let mut now = snapshot();
        now.boot_id = "remote-boot".into();
        now.revision = 2;
        let mut new = now.panes[0].clone();
        new.pane_id = "pane_new".into();
        now.panes.push(new);
        now.focused_pane_id = Some("pane_new".into());
        state.set_endpoint_snapshot(&remote, Box::new(now));
        let mut surface = surface();
        surface.boot_id = "remote-boot".into();
        surface.panes[0].pane_id = "pane_new".into();
        surface.projection_revision = 2;
        state.set_pane_surface(surface);
    }
    let key = Some((KeyCode::Char('v'), KeyModifiers::CONTROL));
    let mut out = Vec::new();
    let waited = state.typed_ahead(std::time::Instant::now());
    for event in waited.unwrap_or_default() {
        if let Some((target, what)) = brings(&state, &event, key) {
            out.push(format!("{target:?} {what:?}"));
            continue;
        }
        for request in state.handle_raw_events(vec![event]).requests {
            if let ClientMessage::ClientShellPaneInput { pane_id, events } = request {
                out.push(format!("{pane_id} {} key", events.len()));
            }
        }
    }
    // Nor does the rest of a dropped line bring anything.
    assert_eq!(state.clipboard_image_target().is_some(), starts);
    out
}

#[test]
fn a_picture_waits_for_its_turn_in_the_new_pane_of_another_machine() {
    // The key for it, and the empty paste that some terminals send for a picture.
    for paste in ["\x16", "\x1b[200~\x1b[201~"] {
        assert_eq!(
            waits_on_another_machine(paste, true),
            ["pane_new 1 key", r#"Pane("pane_new") Picture"#, "pane_new 1 key"]
        );
        assert!(waits_on_another_machine(paste, false).is_empty());
    }
}

#[test]
fn a_dropped_file_waits_for_its_turn_in_the_new_pane_of_another_machine() {
    let file = if cfg!(windows) { "C:/Users/me/a.txt" } else { "/home/me/a.txt" };
    let drop = format!("\x1b[200~{file}\x1b[201~");
    let files = format!("Pane(\"pane_new\") Files({file:?})");
    assert_eq!(
        waits_on_another_machine(&drop, true),
        ["pane_new 1 key", &files, "pane_new 1 key"]
    );
    assert!(waits_on_another_machine(&drop, false).is_empty());
    // Other text is pasted as it is.
    assert_eq!(
        waits_on_another_machine("\x1b[200~some text\x1b[201~", true),
        ["pane_new 1 key"; 3]
    );
}

#[test]
fn workspace_navigation_waits_for_the_target_presentation_fence() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry};
    use crate::client::endpoint_commands::EndpointCommands;

    struct Capture(std::sync::Arc<std::sync::Mutex<Vec<ClientMessage>>>);
    impl crate::client::endpoint::EndpointTransport for Capture {
        fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
            self.0.lock().unwrap().push(message.clone());
            Ok(())
        }
    }

    for (key, focused, expected, surface_active) in [
        (KeyCode::Down, "ws_1", "ws_2", true),
        (KeyCode::Up, "ws_2", "ws_1", true),
        (KeyCode::Down, "ws_1", "ws_2", false),
    ] {
        let (mut state, remote) = state_with_remote();
        let config: Config =
            toml::from_str("[keys]\nnext_workspace = 'ctrl+down'\nprevious_workspace = 'ctrl+up'")
                .unwrap();
        state.config = ClientShellConfig::from_config(&config);
        let mut projection = snapshot();
        projection.boot_id = "remote-boot".into();
        let mut second = projection.workspaces[0].clone();
        second.workspace_id = "ws_2".into();
        second.number = 2;
        projection.workspaces.push(second);
        projection.focused_workspace_id = Some(focused.into());
        for workspace in &mut projection.workspaces {
            workspace.focused = workspace.workspace_id == focused;
        }
        state.set_endpoint_snapshot(&remote, Box::new(projection));
        assert!(state.activate_endpoint_projection(&remote));

        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut endpoints = EndpointRegistry::empty();
        endpoints.insert(
            remote.clone(),
            Capture(sent.clone()),
            7,
            EndpointNegotiation::default(),
            true,
        );
        assert!(endpoints.set_active(&remote));
        endpoints.set_surface_active(&remote, surface_active);
        // Activation publishes this coherent target before releasing its effects fence.
        endpoints.freeze_input();
        let outcome = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(key, KeyModifiers::CONTROL),
        )]);
        assert!(matches!(outcome.actions.as_slice(),
            [ClientShellAction::Endpoint { request, .. }]
            if matches!(&request.method, crate::api::schema::Method::WorkspaceFocus(target)
                if target.workspace_id == expected)));
        let mut commands = EndpointCommands::default();
        let mut scheduled = None;
        crate::client::shell_runtime::dispatch_client_shell_actions(
            outcome.actions,
            &mut commands,
            &mut endpoints,
            Some(&mut state),
            &mut Vec::new(),
            &mut scheduled,
        )
        .unwrap();
        if !surface_active {
            assert!(state
                .visible_endpoint_notice
                .as_ref()
                .is_some_and(|notice| notice.title == "Action interrupted"));
            assert!(commands.disconnect(&remote).is_empty());
            assert!(sent.lock().unwrap().is_empty());
            continue;
        }
        assert!(
            state.visible_endpoint_notice.is_none(),
            "navigation was cancelled"
        );
        assert!(
            sent.lock().unwrap().is_empty(),
            "the fence must still block sends"
        );
        assert!(!endpoints.active_surface_available());

        endpoints.unfreeze_input();
        assert!(commands.send_next(&remote, &mut endpoints, None).is_empty());
        let messages = sent.lock().unwrap();
        let [ClientMessage::ClientShellEndpointRequest { request, .. }] = messages.as_slice()
        else {
            panic!("queued navigation must reach the target after the fence");
        };
        let request: crate::api::schema::Request = serde_json::from_str(request).unwrap();
        assert!(
            matches!(request.method, crate::api::schema::Method::WorkspaceFocus(target)
            if target.workspace_id == expected)
        );
    }
}

#[test]
fn a_failure_on_a_machine_that_is_not_in_front_names_it() {
    let (mut state, remote) = state_with_remote();
    let label = state.endpoint_label(&remote).to_owned();
    let title = |state: &ClientShellState| {
        state.visible_endpoint_notice.as_ref().unwrap().title.clone()
    };
    for (endpoint, machine) in [(&ClientEndpointId::Local, String::new()), (&remote, format!("{label}: "))] {
        assert!(state.receive_endpoint_error(endpoint, "make failed\nno such port".into()));
        assert_eq!(title(&state), format!("{machine}make failed"));
        assert!(state.receive_endpoint_error(endpoint, "too large".into()));
        assert_eq!(title(&state), format!("{machine}Paste rejected"));
        state.show_files_copied(endpoint, &[], vec!["a.zip was not copied".into()]);
        assert_eq!(title(&state), format!("{machine}Not copied"));
    }
}

#[cfg(windows)]
#[test]
fn system_notification_clicks_keep_endpoint_and_boot_identity() {
    let (mut state, remote) = state_with_remote();
    state.config.toast_delivery = crate::config::ToastDelivery::System;
    state.config.toast_delay_seconds = 0;
    state.outer_focused = Some(false);
    for endpoint_id in [ClientEndpointId::Local, remote.clone()] {
        let (effects, _) = state.receive_notification(
            &endpoint_id,
            SemanticNotification {
                kind: SemanticNotificationKind::Custom,
                title: "test".into(),
                body: None,
                sound: None,
                agent: None,
                workspace_id: Some("ws_1".into()),
                tab_id: Some("tab_1".into()),
                pane_id: Some("pane_1".into()),
                position: None,
            },
            std::time::Instant::now(),
        );
        let [ClientShellNotificationEffect::System {
            target: Some(target),
            ..
        }] = effects.as_slice()
        else {
            panic!("system effect must retain notification target");
        };
        let target = target.clone();
        assert_eq!(target.endpoint_id, endpoint_id);
        let outcome = state.activate_system_notification(target.clone());
        assert!(
            !outcome.actions.is_empty(),
            "a current target must navigate"
        );
        if endpoint_id == remote {
            assert!(
                matches!(&outcome.actions[..], [ClientShellAction::ActivateEndpoint {
                endpoint_id: id, target: Some(ClientEndpointFocusTarget::Notification { pane_id, boot_id }), ..
            }] if id == &remote && pane_id == "pane_1" && boot_id == "remote-boot")
            );
        }
        state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Reconnecting);
        assert!(state
            .activate_system_notification(target.clone())
            .actions
            .is_empty());
        state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);
        assert!(
            !state
                .activate_system_notification(target.clone())
                .actions
                .is_empty(),
            "same-boot reconnect remains valid"
        );
        let endpoint = state
            .endpoints
            .iter_mut()
            .find(|endpoint| endpoint.endpoint_id == endpoint_id)
            .unwrap();
        let snapshot = endpoint.snapshot.as_mut().unwrap();
        snapshot.boot_id = "replacement-boot".into();
        assert!(
            state
                .activate_system_notification(target.clone())
                .actions
                .is_empty(),
            "same pane ID from another boot must not navigate"
        );
        let endpoint = state
            .endpoints
            .iter_mut()
            .find(|endpoint| endpoint.endpoint_id == endpoint_id)
            .unwrap();
        let snapshot = endpoint.snapshot.as_mut().unwrap();
        snapshot.boot_id = target.boot_id.clone();
        snapshot.panes.clear();
        assert!(
            state
                .activate_system_notification(target.clone())
                .actions
                .is_empty(),
            "closed pane must not navigate"
        );
        if endpoint_id == remote {
            state.set_endpoint_catalog(&[]);
            assert!(
                state
                    .activate_system_notification(target)
                    .actions
                    .is_empty(),
                "removed profile must not navigate"
            );
        }
    }
}

fn click_machine(state: &mut ClientShellState, id: &ClientEndpointId, badge: bool) -> bool {
    compose_shown(state, 120, 40);
    click_drawn_machine(state, id, badge)
}

fn click_drawn_machine(state: &mut ClientShellState, id: &ClientEndpointId, badge: bool) -> bool {
    let hit = state
        .hits
        .machines
        .iter()
        .find(|hit| &hit.endpoint_id == id)
        .unwrap();
    let (column, row) = if badge {
        (hit.status_badge.x, hit.status_badge.y)
    } else {
        (hit.rect.x.saturating_add(3), hit.rect.y)
    };
    let mouse = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    state
        .handle_raw_events(vec![RawInputEvent::Mouse(mouse)])
        .repaint
}

#[test]
fn machine_badge_retries_and_reports_the_fresh_diagnostic() {
    let (mut state, id) = state_with_remote();
    state.set_endpoint_status(&id, ClientEndpointStatus::Attention);
    state.set_machine_diagnostic(&id, "ssh: connect to host build: No route to host".into());
    state.retry_machine(&id);
    state.set_endpoint_status(&id, ClientEndpointStatus::Attention);
    state.report_machine_retry(&id);
    assert!(state
        .visible_endpoint_notice
        .as_ref()
        .unwrap()
        .body
        .contains("No route to host"));
    assert_eq!(state.take_machine_retries(), vec![id.clone()]);

    for _ in 0..2 {
        assert!(click_machine(&mut state, &id, true));
        assert!(!state.collapsed_endpoints.contains(&id));
        assert_eq!(
            state.endpoint_status(&id),
            Some(ClientEndpointStatus::Connecting)
        );
        assert!(
            state.visible_endpoint_notice.is_none(),
            "the stale diagnostic must not outlive the retry it describes"
        );
    }
    assert_eq!(state.take_machine_retries(), vec![id.clone()]);

    state.set_endpoint_status(&id, ClientEndpointStatus::Attention);
    state.set_machine_diagnostic(&id, "Permission denied (keyboard-interactive)".into());
    state.report_machine_retry(&id);
    let notice = state.visible_endpoint_notice.take().unwrap();
    assert!(notice.body.contains("Permission denied"));
    assert!(notice
        .title
        .contains("apollo machine reconnect 0123456789abcdef0123456789abcdef"));
    state.set_machine_diagnostic(&id, "a later background failure".into());
    state.report_machine_retry(&id);
    assert!(
        state.visible_endpoint_notice.is_none(),
        "unrequested attempts stay quiet"
    );

    state.set_endpoint_status(&id, ClientEndpointStatus::Online);
    state.compose(120, 40).unwrap();
    assert!(!state.machine_diagnostics.required_for(
        state
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == id)
            .unwrap()
    ));
    click_machine(&mut state, &id, true);
    assert!(state.take_machine_retries().is_empty());
}

#[test]
fn active_retry_failure_preserves_diagnostic_and_presentation_freeze() {
    use crate::client::shell_runtime::{
        present_endpoint_connection_failure, present_handoff_unavailable,
    };
    use crate::client::state::ClientState;

    for (status, message, command) in [
        (
            ClientEndpointStatus::Attention,
            "Permission denied (keyboard-interactive)",
            "apollo machine reconnect",
        ),
        (
            ClientEndpointStatus::Reconnecting,
            "connection refused",
            "apollo machine status",
        ),
    ] {
        for previous in [
            None,
            Some("disconnect"),
            Some("attention"),
            Some("paste"),
            Some("other"),
            Some("duplicate-label"),
        ] {
            let (mut shell, id) = state_with_remote();
            assert!(shell.activate_endpoint_projection(&id));
            shell.mark_endpoint_disconnected(&id);
            let mut state = ClientState::test_new();
            state.shell = Some(shell);
            match previous {
                Some("disconnect") => {
                    present_handoff_unavailable(
                        &mut state,
                        "Build connection was lost".into(),
                        Some(&id),
                    );
                }
                Some("attention") => {
                    present_handoff_unavailable(&mut state, "Build: old failure".into(), Some(&id));
                }
                Some("paste") => {
                    state
                        .shell
                        .as_mut()
                        .unwrap()
                        .receive_endpoint_error(&id, "another notice".into());
                }
                Some("other") => {
                    state
                        .shell
                        .as_mut()
                        .unwrap()
                        .receive_endpoint_unavailable("Build west: connection lost".into());
                }
                Some("duplicate-label") => {
                    state
                        .shell
                        .as_mut()
                        .unwrap()
                        .receive_endpoint_unavailable("Build: unrelated error".into());
                }
                _ => {}
            }
            assert!(click_machine(state.shell.as_mut().unwrap(), &id, false));
            present_endpoint_connection_failure(&mut state, &id, status, message.into());
            assert!(state.presentation_frozen);
            let notice = state
                .shell
                .as_ref()
                .unwrap()
                .visible_endpoint_notice
                .as_ref()
                .unwrap();
            if previous == Some("paste") {
                assert_eq!(notice.body, "another notice");
            } else if previous == Some("other") {
                assert_eq!(notice.body, "Build west: connection lost");
            } else if previous == Some("duplicate-label") {
                assert_eq!(notice.body, "Build: unrelated error");
            } else {
                assert_eq!(notice.body, message);
                assert!(notice.title.contains(command));
            }
            let frame = state
                .shell
                .as_mut()
                .unwrap()
                .compose(state.reported_size.0, state.reported_size.1)
                .unwrap();
            assert!(
                state.blit_encoder.is_current(&frame.frame),
                "the failure notice must reach the screen while frozen"
            );
        }
    }
}

#[test]
fn selecting_a_reconnecting_machine_retries_it() {
    for active in [false, true] {
        let (mut state, id) = state_with_remote();
        if active {
            assert!(state.activate_endpoint_projection(&id));
        }
        state.mark_endpoint_disconnected(&id);
        compose_list(&mut state, 120, 40);
        assert!(click_drawn_machine(&mut state, &id, false));
        assert_eq!(state.take_machine_retries(), vec![id.clone()]);
        assert!(state.visible_endpoint_notice.is_none());
        assert_eq!(
            state.endpoint_status(&id),
            Some(ClientEndpointStatus::Connecting)
        );

        // A successful attempt has nothing left to report.
        state.set_endpoint_status(&id, ClientEndpointStatus::Online);
        state.set_endpoint_status(&id, ClientEndpointStatus::Reconnecting);
        state.set_machine_diagnostic(&id, "connection refused".into());
        state.report_machine_retry(&id);
        assert!(state.visible_endpoint_notice.is_none());

        state.set_endpoint_status(&id, ClientEndpointStatus::Disabled);
        compose_list(&mut state, 120, 40);
        assert!(click_drawn_machine(&mut state, &id, false));
        assert!(state.take_machine_retries().is_empty());
        if active {
            assert!(state.visible_endpoint_notice.is_none());
            assert!(state.collapsed_endpoints.contains(&id));
        } else {
            assert!(state
                .visible_endpoint_notice
                .as_ref()
                .is_some_and(|notice| notice.body == "Build is not ready"));
        }
    }
}

fn state_with_scrollable_agents() -> (ClientShellState, ClientEndpointId) {
    let (mut state, remote) = state_with_remote();
    for endpoint_id in [ClientEndpointId::Local, remote.clone()] {
        let mut projection = state
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == endpoint_id)
            .unwrap()
            .snapshot
            .clone()
            .unwrap();
        projection.agents = (0..8)
            .map(|index| ClientShellAgent {
                pane_id: format!("pane_{}", index + 1),
                focused: index == 0,
                ..agent(&format!("agent {index}"), AgentStatus::Idle, 1)
            })
            .collect();
        projection.panes = projection
            .agents
            .iter()
            .map(|agent| ClientShellPane {
                pane_id: agent.pane_id.clone(),
                focused: agent.focused,
                ..projection.panes[0].clone()
            })
            .collect();
        state.set_endpoint_snapshot(&endpoint_id, projection);
    }
    compose_list(&mut state, 100, 28);
    state.agent_scroll = 6;
    compose_list(&mut state, 100, 28);
    assert_eq!(state.agent_scroll, 6);
    (state, remote)
}

#[test]
fn sidebar_side_keeps_a_recovery_machine_clickable_with_no_snapshot_or_surface() {
    for side in ["left", "right"] {
        let config = legacy_shell_config_with(&format!("[apollo.ui]\nsidebar_side={side:?}"));
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&config));
        let remote = remote_profile();
        let id = ClientEndpointId::Ssh(remote.id.clone());
        shell.set_endpoint_catalog(&[remote]);
        shell.set_endpoint_status(&id, ClientEndpointStatus::Online);
        shell.set_endpoint_snapshot_for_generation(&id, 7, Box::new(snapshot()));
        assert!(shell.snapshot.is_none() && shell.pane_surface.is_none());
        assert!(shell.receive_endpoint_unavailable("Local is not available".into()));
        let frame = shell.compose(106, 30).unwrap();
        let displayed = frame_rows(&frame);
        let sidebar = shell.layout(106, 30).sidebar;
        let hit = shell
            .hits
            .machines
            .iter()
            .find(|row| row.endpoint_id == id)
            .unwrap();
        let point = cell_symbol_position(&frame, hit.rect, "Build");
        assert!(!contains(hit.collapse_toggle, point), "recovery clicks the machine name, not its fold control");
        present_shell_test_frame(&mut shell, frame);
        let result = shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: point.0,
            row: point.1,
            modifiers: KeyModifiers::NONE,
        })]);
        assert!(
            matches!(result.actions.as_slice(),[ClientShellAction::ActivateEndpoint{endpoint_id,target:None,..}] if endpoint_id==&id),
            "notice intercepted machine recovery on side={side}: {:?}",
            result.actions
        );
        assert!(shell.visible_endpoint_notice.is_some());
        assert!(
            !shell.hits.notification_toast.is_empty()
                && !shell.hits.notification_toast.intersects(sidebar)
        );
        assert!(displayed
            .iter()
            .any(|row| row.contains("Local is not available")));
    }
}

/// Checks that the visible toggle wins overlapping scrollbar clicks and can reopen
/// the sidebar, for both endpoint layouts and both ends of the overflowing list.
#[test]
fn sidebar_toggle_remains_clickable_with_overflowing_agents() {
    for saved_machine in [false, true] {
        for scroll_to_bottom in [false, true] {
            let (mut state, _) = state_with_scrollable_agents();
            state.sidebar_collapsed = false;
            state.config.sidebar_collapsed_mode = SidebarCollapsedModeConfig::Compact;
            state.set_pane_surface(surface());
            if !saved_machine {
                state.set_endpoint_catalog(&[]);
            }
            state.workspace_scroll = if scroll_to_bottom { usize::MAX } else { 0 };
            let frame = compose_shown(&mut state, 100, 16);
            assert!(!state.hits.workspace_scrollbar.is_empty());
            let scroll = state.workspace_scroll;

            let toggle = state.hits.sidebar_toggle;
            let buffer = frame.to_ratatui_buffer().expect("sidebar buffer");
            assert_eq!(
                buffer[(toggle.x, toggle.y)].symbol(),
                if state.config.sidebar_right {
                    "»"
                } else {
                    "«"
                }
            );
            let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: toggle.x,
                row: toggle.y,
                modifiers: KeyModifiers::NONE,
            })]);
            assert!(
                state.sidebar_collapsed,
                "collapse with saved_machine={saved_machine}, scroll_to_bottom={scroll_to_bottom}"
            );
            assert!(state.sidebar_collapsed_manual);
            assert!(outcome.repaint && outcome.resize);
            assert_eq!(state.workspace_scroll, scroll);
            assert!(state.chrome_drag.is_none());

            compose_shown(&mut state, 100, 16);
            let toggle = state.hits.sidebar_toggle;
            let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: toggle.x,
                row: toggle.y,
                modifiers: KeyModifiers::NONE,
            })]);
            assert!(!state.sidebar_collapsed);
            assert!(outcome.repaint && outcome.resize);
            assert!(state.chrome_drag.is_none());
        }
    }
}

#[test]
fn agent_navigation_reveals_offscreen_targets() {
    use crate::input::KeybindAction;

    for action in [
        KeybindAction::NextAgent,
        KeybindAction::PreviousAgent,
        KeybindAction::FocusAgent(0),
    ] {
        let (mut state, remote) = state_with_scrollable_agents();
        let (endpoint_id, pane_id) = match action {
            KeybindAction::NextAgent => (ClientEndpointId::Local, "pane_2"),
            KeybindAction::PreviousAgent => (remote, "pane_8"),
            _ => (ClientEndpointId::Local, "pane_1"),
        };
        state.agent_scroll = if action == KeybindAction::PreviousAgent {
            0
        } else {
            state.hits.agent_max_scroll
        };
        compose_list(&mut state, 100, 28);
        assert!(!state
            .hits
            .endpoint_agents
            .iter()
            .any(|(_, endpoint, pane)| { endpoint == &endpoint_id && pane == pane_id }));

        let mut outcome = ClientShellInput::default();
        assert!(state.handle_endpoint_navigation(action, &mut outcome));
        assert!(outcome.repaint, "agent navigation must request a frame");
        if endpoint_id != state.active_endpoint_id {
            assert!(state.activate_endpoint_projection(&endpoint_id));
        }
        compose_list(&mut state, 100, 28);
        assert!(
            state
                .hits
                .endpoint_agents
                .iter()
                .any(|(_, endpoint, pane)| { endpoint == &endpoint_id && pane == pane_id }),
            "{action:?} must reveal the selected agent"
        );
    }
}

#[test]
fn agent_navigation_reveals_target_using_destination_sort() {
    use crate::api::schema::{
        AgentViewBuiltinSortField, AgentViewSort, AgentViewSortField, AgentViewSortOrder,
    };

    let (mut state, remote) = state_with_scrollable_agents();
    for (endpoint_id, base) in [(ClientEndpointId::Local, 0), (remote.clone(), 8)] {
        let mut projection = state
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == endpoint_id)
            .unwrap()
            .snapshot
            .clone()
            .unwrap();
        for (index, agent) in projection.agents.iter_mut().enumerate() {
            agent.state_change_seq = base + index as u64;
        }
        if endpoint_id == remote {
            projection.agent_view_label = Some("recent".into());
        }
        state.set_endpoint_snapshot(&endpoint_id, projection);
    }
    state.set_test_endpoint_agent_view(&ClientEndpointId::Local, None);
    let mut view = current_workspace_view();
    view.label = Some("recent".into());
    view.filter = None;
    view.sort = vec![AgentViewSort {
        field: AgentViewSortField::Builtin(AgentViewBuiltinSortField::StateChangeSeq),
        order: AgentViewSortOrder::Desc,
    }];
    state.set_test_endpoint_agent_view(&remote, Some(view));
    compose_list(&mut state, 100, 28);

    let mut outcome = ClientShellInput::default();
    assert!(state
        .handle_endpoint_navigation(crate::input::KeybindAction::FocusAgent(15), &mut outcome,));
    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint {
            endpoint_id,
            target: Some(ClientEndpointFocusTarget::Pane(pane_id)),
            ..
        }] if endpoint_id == &remote && pane_id == "pane_8"
    ));
    // A superseded handoff restores its source before activating the new target.
    assert!(state.activate_endpoint_projection(&ClientEndpointId::Local));
    compose_list(&mut state, 100, 28);
    assert!(state.activate_endpoint_projection(&remote));
    compose_list(&mut state, 100, 28);
    assert!(state
        .hits
        .endpoint_agents
        .iter()
        .any(|(_, endpoint, pane)| { endpoint == &remote && pane == "pane_8" }));
}

#[test]
fn agent_navigation_reveal_is_cancelled_by_another_selection() {
    for select_pane in [false, true] {
        let (mut state, remote) = state_with_scrollable_agents();
        let scroll = state.agent_scroll;
        let mut outcome = ClientShellInput::default();
        assert!(state
            .handle_endpoint_navigation(crate::input::KeybindAction::PreviousAgent, &mut outcome,));
        assert_eq!(state.agent_scroll, scroll);
        if select_pane {
            assert!(state.focus_or_activate(
                remote.clone(),
                ClientEndpointFocusTarget::Pane("pane_1".into()),
                &mut outcome,
            ));
        } else {
            assert!(state.activate_endpoint(remote.clone(), &mut outcome));
        }
        assert!(state.activate_endpoint_projection(&remote));
        compose_list(&mut state, 100, 28);
        assert_eq!(state.agent_scroll, scroll);
    }
}

#[test]
fn agent_navigation_keeps_scroll_when_target_is_visible() {
    let (mut state, _) = state_with_scrollable_agents();
    let (_, endpoint_id, pane_id) = state.hits.endpoint_agents[1].clone();
    let targets = super::super::aggregate_navigation::online_agent_targets(
        &state.endpoints,
        &state.active_endpoint_id,
        state.config.agent_panel_sort,
    );
    let index = targets
        .iter()
        .position(|target| target.endpoint_id == endpoint_id && target.pane_id == pane_id)
        .unwrap();
    let scroll = state.agent_scroll;
    assert!(state.handle_endpoint_navigation(
        crate::input::KeybindAction::FocusAgent(index),
        &mut ClientShellInput::default(),
    ));
    compose_list(&mut state, 100, 28);
    assert_eq!(state.agent_scroll, scroll);
}

#[test]
fn switching_machines_preserves_aggregate_agent_scroll_and_visible_rows() {
    let (mut state, remote) = state_with_scrollable_agents();
    for endpoint_id in [remote.clone(), ClientEndpointId::Local, remote] {
        let visible = state.hits.endpoint_agents.clone();
        let (rect, _, pane_id) = visible
            .iter()
            .find(|(_, endpoint, _)| endpoint == &endpoint_id)
            .expect("destination agent remains visible");
        let click = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x + 2,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        })]);
        assert!(matches!(
            click.actions.as_slice(),
            [ClientShellAction::ActivateEndpoint {
                endpoint_id: target,
                target: Some(ClientEndpointFocusTarget::Pane(target_pane)),
                ..
            }] if target == &endpoint_id && target_pane == pane_id
        ));

        state.workspace_scroll = 3;
        state.tab_scroll = 2;
        assert!(state.activate_endpoint_projection(&endpoint_id));
        assert_eq!(state.agent_scroll, 6);
        assert_eq!(state.workspace_scroll, 0);
        assert_eq!(state.tab_scroll, 0);
        assert!(state.pane_surface.is_none());

        let mut next_surface = surface();
        next_surface.boot_id = state.endpoint_boot_id(&endpoint_id).unwrap().into();
        state.set_pane_surface(next_surface);
        compose_list(&mut state, 100, 28);
        assert_eq!(state.agent_scroll, 6);
        assert_eq!(state.hits.endpoint_agents, visible);
    }
}

#[test]
fn local_agent_click_can_cancel_a_pending_remote_switch() {
    for reconnecting in [false, true] {
        let (mut state, remote) = state_with_scrollable_agents();
        assert!(state.activate_endpoint(remote, &mut ClientShellInput::default()));
        if reconnecting {
            state.mark_endpoint_disconnected(&ClientEndpointId::Local);
        }
        compose_list(&mut state, 100, 28);
        let (rect, _, pane_id) = state
            .hits
            .endpoint_agents
            .iter()
            .find(|(_, endpoint, _)| endpoint.is_local())
            .unwrap()
            .clone();
        let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x + 2,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        })]);
        assert!(
            matches!(outcome.actions.as_slice(), [ClientShellAction::ActivateEndpoint {
            endpoint_id: ClientEndpointId::Local,
            target: Some(ClientEndpointFocusTarget::Pane(target)),
            ..
        }] if target == &pane_id)
        );
    }
}

#[test]
fn aggregate_agent_scroll_still_clamps_when_rows_shrink_on_activation() {
    let (mut state, remote) = state_with_scrollable_agents();
    for endpoint_id in [ClientEndpointId::Local, remote.clone()] {
        let mut projection = state
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == endpoint_id)
            .unwrap()
            .snapshot
            .clone()
            .unwrap();
        projection.revision += 1;
        projection.agents.truncate(1);
        state.set_endpoint_snapshot(&endpoint_id, projection);
    }
    assert!(state.activate_endpoint_projection(&remote));
    compose_list(&mut state, 100, 28);
    assert_eq!(state.agent_scroll, 0);
    assert_eq!(state.hits.agent_max_scroll, 0);
    assert_eq!(state.hits.endpoint_agents.len(), 2);
}

#[test]
fn same_machine_reboot_still_resets_agent_scroll() {
    let (mut state, _) = state_with_scrollable_agents();
    let mut projection = state.snapshot.clone().unwrap();
    projection.boot_id = "restarted-local".into();
    state.cache_endpoint_snapshot(&ClientEndpointId::Local, projection);
    assert!(state.activate_endpoint_projection(&ClientEndpointId::Local));
    assert_eq!(state.agent_scroll, 0);
}

#[test]
fn switching_machines_from_copy_mode_restores_terminal_input() {
    let (mut state, remote) = state_with_remote();
    let mut local_surface = surface();
    local_surface.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 20,
        viewport_rows: 2,
    });
    state.set_pane_surface(local_surface);
    state.compose(100, 28).unwrap();
    assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
    assert_eq!(state.mode, ClientShellMode::Copy);

    assert!(state.activate_endpoint_projection(&remote));
    let mut remote_surface = surface();
    remote_surface.boot_id = "remote-boot".into();
    state.set_pane_surface(remote_surface);
    state.compose(100, 28).unwrap();

    assert!(state.copy_mode.is_none());
    assert_eq!(state.mode, ClientShellMode::Terminal);
    let input = state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('x'),
        KeyModifiers::NONE,
    ))]);
    assert!(matches!(
        input.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { pane_id, events }]
            if pane_id == "pane_1" && events.len() == 1
    ));
}

#[test]
fn live_catalog_rename_preserves_snapshot_and_disable_reenable_clears_it() {
    let (mut state, remote) = state_with_remote();
    let mut profile = remote_profile();
    profile.label = "Renamed".into();
    state.set_endpoint_catalog(&[profile.clone()]);
    assert_eq!(state.endpoint_label(&remote), "Renamed");
    assert!(state.endpoint_is_online(&remote));
    assert_eq!(state.endpoint_boot_id(&remote), Some("remote-boot"));
    profile.enabled = false;
    state.set_endpoint_catalog(&[profile.clone()]);
    assert_eq!(
        state.endpoint_status(&remote),
        Some(ClientEndpointStatus::Disabled)
    );
    assert!(!state.endpoint_has_snapshot(&remote));
    profile.enabled = true;
    state.set_endpoint_catalog(&[profile]);
    assert_eq!(
        state.endpoint_status(&remote),
        Some(ClientEndpointStatus::Connecting)
    );
    assert!(!state.endpoint_has_snapshot(&remote));
}

#[test]
fn live_catalog_active_removal_does_not_retain_remote_projection_or_input() {
    let (mut state, remote) = state_with_remote();
    assert!(state.activate_endpoint_projection(&remote));
    state.set_pane_surface(surface());
    state.mode = ClientShellMode::Prefix;
    state.overlay = Some(ClientShellOverlay::Onboarding);
    state.select_unavailable_local();
    state.retire_endpoint(&remote);
    state.set_endpoint_catalog(&[]);
    assert!(state.endpoint_is_active(&ClientEndpointId::Local));
    assert!(state.snapshot.is_none());
    assert!(state.pane_surface.is_none());
    assert!(state.pending_pane_surface.is_none());
    assert!(state.overlay.is_none());
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.endpoint_has_snapshot(&ClientEndpointId::Local));
    let frame = state.compose(100, 30).unwrap();
    let buffer = frame.to_ratatui_buffer().unwrap();
    let text = buffer
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(!text.contains("remote-workspace"));
}

#[test]
fn machine_navigation_does_not_require_a_local_snapshot_or_surface() {
    for (cols, rows) in [(100, 28), (36, 18)] {
        let mut state =
            ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
        let profile = remote_profile();
        let remote = ClientEndpointId::Ssh(profile.id.clone());
        state.set_endpoint_catalog(&[profile]);
        state.set_endpoint_status(&ClientEndpointId::Local, ClientEndpointStatus::Reconnecting);
        state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
        state.set_endpoint_snapshot(&remote, Box::new(snapshot()));
        assert!(state.snapshot.is_none());
        assert!(state.pane_surface.is_none());
        let frame = compose_list(&mut state, cols, rows);
        let local = state
            .hits
            .machines
            .iter()
            .find(|hit| hit.endpoint_id.is_local())
            .unwrap()
            .rect;
        let buffer = frame.to_ratatui_buffer().unwrap();
        let local_row = (local.x..local.right())
            .map(|x| buffer[(x, local.y)].symbol())
            .collect::<String>();
        assert!(!local_row.contains("reconnecting"));
        assert!(
            !local_row.contains('◐'),
            "Local never gets a connection badge"
        );
        let hit = state
            .hits
            .machines
            .iter()
            .find(|hit| hit.endpoint_id == remote)
            .unwrap()
            .rect;
        let mut outcome = ClientShellInput::default();
        state.handle_mouse(
            crossterm::event::MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: hit.x + 5,
                row: hit.y,
                modifiers: KeyModifiers::NONE,
            },
            &mut outcome,
        );
        assert!(
            matches!(outcome.actions.as_slice(), [ClientShellAction::ActivateEndpoint { endpoint_id,
            ..
        }] if endpoint_id == &remote)
        );
        assert!(
            state.snapshot.is_none(),
            "selection is committed only by coherent activation"
        );
    }
}

#[test]
fn sidebar_renders_local_and_saved_ssh_endpoints_with_status() {
    let (mut state, _) = state_with_remote();
    state.sidebar_collapsed = true;
    let frame = state.compose(100, 28).expect("collapsed endpoint frame");
    let local = state
        .hits
        .machines
        .iter()
        .find(|hit| hit.endpoint_id.is_local())
        .expect("collapsed local machine row")
        .rect;
    let remote = state
        .hits
        .machines
        .iter()
        .find(|hit| !hit.endpoint_id.is_local())
        .expect("collapsed remote machine row")
        .rect;
    let buffer = frame.to_ratatui_buffer().expect("frame should reconstruct");
    assert_ne!(buffer[(local.right() - 1, local.y)].symbol(), "●");
    assert_eq!(buffer[(remote.right() - 1, remote.y)].symbol(), "●");

    let frame = compose_list(&mut state, 100, 28);
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Local"));
    assert!(text.contains("Build"));
    assert!(text.contains("remote-workspace"));
    let local = state
        .hits
        .machines
        .iter()
        .find(|hit| hit.endpoint_id.is_local())
        .expect("local machine row")
        .rect;
    let remote = state
        .hits
        .machines
        .iter()
        .find(|hit| !hit.endpoint_id.is_local())
        .expect("remote machine row")
        .rect;
    let buffer = frame.to_ratatui_buffer().expect("frame should reconstruct");
    assert_ne!(buffer[(local.right() - 1, local.y)].symbol(), "●");
    assert_eq!(buffer[(remote.right() - 1, remote.y)].symbol(), "●");
    assert_eq!(
        buffer[(remote.right() - 1, remote.y)].fg,
        state.config.palette.green
    );
}

#[test]
fn saved_machine_preserves_endpoint_scoped_worktree_collapses() {
    fn add_worktree_group(snapshot: &mut ClientShellSnapshot, parent_id: &str, child_id: &str) {
        snapshot.workspaces[0].workspace_id = parent_id.into();
        snapshot.workspaces[0].worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: false,
        });
        let mut child = snapshot.workspaces[0].clone();
        child.workspace_id = child_id.into();
        child.active_tab_id = format!("tab_{child_id}");
        child.number = 2;
        child.label = "feature".into();
        child.focused = false;
        child.agent_status = AgentStatus::Blocked;
        child.worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: true,
        });
        snapshot.workspaces.push(child);
    }

    let (mut state, remote_id) = state_with_remote();
    let mut local = snapshot();
    add_worktree_group(&mut local, "ws_1", "ws_2");
    state.set_snapshot(Box::new(local));
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.focused_workspace_id = Some("remote_ws_1".into());
    add_worktree_group(&mut remote, "remote_ws_1", "remote_ws_2");
    state.set_endpoint_snapshot(&remote_id, Box::new(remote));

    state.open_workspace_context_menu("ws_1".into(), 0, 0);
    let toggle_index = match state.overlay.as_ref() {
        Some(ClientShellOverlay::ContextMenu(menu)) => menu
            .items()
            .iter()
            .position(|item| item.action == ClientContextMenuAction::ToggleGroup)
            .expect("collapse menu item"),
        _ => panic!("workspace context menu"),
    };
    state.activate_context_menu_item(toggle_index, &mut ClientShellInput::default());

    let frame = compose_list(&mut state, 100, 28);
    assert!(!state
        .hits
        .workspaces
        .iter()
        .any(|hit| { hit.endpoint_id == ClientEndpointId::Local && hit.workspace_id == "ws_2" }));
    assert!(state
        .hits
        .workspaces
        .iter()
        .any(|hit| hit.endpoint_id == remote_id && hit.workspace_id == "remote_ws_2"));
    let local_parent = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == ClientEndpointId::Local && hit.workspace_id == "ws_1")
        .expect("local parent workspace");
    let (local_toggle, key) = local_parent
        .group_toggle
        .as_ref()
        .expect("local worktree group marker");
    assert_eq!(key, "repo");
    let buffer = frame.to_ratatui_buffer().expect("frame should reconstruct");
    // A collapsed group shows a closed folder before the parent's name, not a triangle.
    assert_eq!(
        buffer[(local_toggle.x, local_toggle.y)].symbol(),
        "\u{f07b}"
    );
    assert!((local_parent.rect.x..local_parent.rect.right())
        .any(|x| buffer[(x, local_parent.rect.y)].fg == state.config.palette.red));

    assert!(state.activate_endpoint_projection(&remote_id));
    let mut remote_surface = surface();
    remote_surface.boot_id = "remote-boot".into();
    state.set_pane_surface(remote_surface);
    compose_list(&mut state, 100, 28);
    let mut switch = ClientShellInput::default();
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::SwitchWorkspace(1)),
        &mut switch,
    );
    assert!(matches!(
        &switch.actions[..],
        [ClientShellAction::Endpoint { request, .. }]
            if matches!(
                &request.method,
                crate::api::schema::Method::WorkspaceFocus(target)
                    if target.workspace_id == "remote_ws_2"
            )
    ));
    let remote_parent = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == remote_id && hit.workspace_id == "remote_ws_1")
        .expect("visible remote worktree parent")
        .rect;
    let remote_child = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == remote_id && hit.workspace_id == "remote_ws_2")
        .expect("visible remote worktree child")
        .rect;
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: remote_parent.x + 7,
        row: remote_parent.y,
        modifiers: KeyModifiers::empty(),
    })]);
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: remote_child.x + 7,
        row: remote_child.bottom(),
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        state.chrome_drag,
        Some(ClientChromeDrag::Workspace {
            target: Some(_),
            ..
        })
    ));
    state.chrome_drag = None;
    state.workspace_press = None;

    let remote_toggle = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == remote_id && hit.workspace_id == "remote_ws_1")
        .and_then(|hit| hit.group_toggle.as_ref())
        .expect("remote worktree group marker")
        .0;
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: remote_toggle.x,
        row: remote_toggle.y,
        modifiers: KeyModifiers::empty(),
    })]);
    compose_list(&mut state, 100, 28);
    assert!(!state
        .hits
        .workspaces
        .iter()
        .any(|hit| { hit.endpoint_id == remote_id && hit.workspace_id == "remote_ws_2" }));

    let local_toggle = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == ClientEndpointId::Local && hit.workspace_id == "ws_1")
        .and_then(|hit| hit.group_toggle.as_ref())
        .expect("collapsed local group marker")
        .0;
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: local_toggle.x,
        row: local_toggle.y,
        modifiers: KeyModifiers::empty(),
    })]);
    compose_list(&mut state, 100, 28);
    assert!(state
        .hits
        .workspaces
        .iter()
        .any(|hit| { hit.endpoint_id == ClientEndpointId::Local && hit.workspace_id == "ws_2" }));
    assert!(!state
        .hits
        .workspaces
        .iter()
        .any(|hit| { hit.endpoint_id == remote_id && hit.workspace_id == "remote_ws_2" }));
}

#[test]
fn expanded_machine_sidebar_reveals_newly_focused_workspace() {
    let (mut state, remote_id) = state_with_remote();
    let mut initial = snapshot();
    let template = initial.workspaces[0].clone();
    initial.workspaces = (1..=12)
        .map(|number| ClientShellWorkspace {
            workspace_id: format!("ws_{number}"),
            number,
            label: format!("space-{number}"),
            focused: number == 1,
            ..template.clone()
        })
        .collect();
    // Reuse workspace IDs across machines so revealing must be endpoint-scoped.
    let mut remote = initial.clone();
    remote.boot_id = "remote-boot".into();
    remote.workspaces.push(ClientShellWorkspace {
        workspace_id: "ws_13".into(),
        number: 13,
        focused: false,
        ..template.clone()
    });
    state.set_endpoint_snapshot(&remote_id, Box::new(remote));
    state.set_snapshot(Box::new(initial));
    compose_list(&mut state, 106, 20);
    assert!(state.hits.workspace_max_scroll > 0);

    let mut update = state.snapshot.as_deref().expect("snapshot").clone();
    update.revision = 2;
    update.workspaces.push(ClientShellWorkspace {
        workspace_id: "ws_13".into(),
        number: 13,
        label: "new-space".into(),
        ..template
    });
    update.focused_workspace_id = Some("ws_13".into());
    for workspace in &mut update.workspaces {
        workspace.focused = workspace.workspace_id == "ws_13";
    }
    state.set_snapshot(Box::new(update));
    let mut updated_surface = surface();
    updated_surface.projection_revision = 2;
    state.set_pane_surface(updated_surface);
    compose_list(&mut state, 106, 2);
    assert!(state.reveal_focused_workspace);
    compose_list(&mut state, 106, 20);
    assert!(state
        .hits
        .workspaces
        .iter()
        .any(|hit| { hit.endpoint_id == ClientEndpointId::Local && hit.workspace_id == "ws_13" }));

    state.workspace_scroll = 0;
    compose_list(&mut state, 106, 20);
    assert_eq!(state.workspace_scroll, 0);
    assert!(!state
        .hits
        .workspaces
        .iter()
        .any(|hit| { hit.endpoint_id == ClientEndpointId::Local && hit.workspace_id == "ws_13" }));
    let unchanged = state.snapshot.as_deref().expect("snapshot").clone();
    state.set_snapshot(Box::new(unchanged));
    compose_list(&mut state, 106, 20);
    assert_eq!(state.workspace_scroll, 0);
}

#[test]
fn expanded_machine_sidebar_applies_space_row_gap_within_each_machine() {
    let (mut state, remote_id) = state_with_remote();
    state.config.spaces.row_gap = 1;

    let add_second_workspace = |snapshot: &mut ClientShellSnapshot| {
        let mut workspace = snapshot.workspaces[0].clone();
        workspace.workspace_id = "ws_2".into();
        workspace.active_tab_id = "tab_2".into();
        workspace.number = 2;
        workspace.label = "second-workspace".into();
        workspace.focused = false;
        snapshot.workspaces.push(workspace);
    };
    let mut local = snapshot();
    add_second_workspace(&mut local);
    state.set_snapshot(Box::new(local));
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.workspaces[0].worktree = Some(ClientShellWorktree {
        key: "repo".into(),
        label: "repo".into(),
        is_linked_worktree: false,
    });
    add_second_workspace(&mut remote);
    remote.workspaces[1].worktree = Some(ClientShellWorktree {
        key: "repo".into(),
        label: "repo".into(),
        is_linked_worktree: true,
    });
    let mut third = remote.workspaces[1].clone();
    third.workspace_id = "ws_3".into();
    third.number = 3;
    third.label = "third-workspace".into();
    third.worktree = None;
    remote.workspaces.push(third);
    state.set_endpoint_snapshot(&remote_id, Box::new(remote));

    compose_list(&mut state, 100, 40);
    let local_workspaces = state
        .hits
        .workspaces
        .iter()
        .filter(|hit| hit.endpoint_id.is_local())
        .collect::<Vec<_>>();
    assert_eq!(local_workspaces.len(), 2);
    assert_eq!(
        local_workspaces[1].rect.y,
        local_workspaces[0].rect.bottom() + 1
    );

    let local_machine = state
        .hits
        .machines
        .iter()
        .find(|hit| hit.endpoint_id.is_local())
        .expect("local machine");
    let remote_machine = state
        .hits
        .machines
        .iter()
        .find(|hit| hit.endpoint_id == remote_id)
        .expect("remote machine");
    assert_eq!(local_workspaces[0].rect.y, local_machine.rect.bottom());
    assert_eq!(remote_machine.rect.y, local_workspaces[1].rect.bottom());

    let remote_workspaces = state
        .hits
        .workspaces
        .iter()
        .filter(|hit| hit.endpoint_id == remote_id)
        .collect::<Vec<_>>();
    assert_eq!(remote_workspaces.len(), 3);
    assert_eq!(remote_workspaces[0].rect.y, remote_machine.rect.bottom());
    assert_eq!(
        remote_workspaces[1].rect.y,
        remote_workspaces[0].rect.bottom()
    );
    assert_eq!(
        remote_workspaces[2].rect.y,
        remote_workspaces[1].rect.bottom() + 1
    );

    state.workspace_scroll = usize::MAX;
    compose_list(&mut state, 100, 20);
    let metrics = state
        .hits
        .workspace_scroll_metrics
        .expect("workspace scroll metrics");
    assert!(metrics.max_offset_from_bottom > 0);
    assert_eq!(metrics.offset_from_bottom, 0);
    assert_eq!(state.workspace_scroll, metrics.max_offset_from_bottom);
    let visible_remote = state
        .hits
        .workspaces
        .iter()
        .filter(|hit| hit.endpoint_id == remote_id)
        .collect::<Vec<_>>();
    assert_eq!(visible_remote.len(), 3);
    let gap_y = visible_remote[1].rect.bottom();
    assert_eq!(visible_remote[2].rect.y, gap_y + 1);
    assert!(visible_remote[2].rect.bottom() <= state.hits.workspace_body.bottom());
    assert!(state
        .hits
        .workspaces
        .iter()
        .all(|hit| gap_y < hit.rect.top() || gap_y >= hit.rect.bottom()));
}

#[test]
fn active_workspace_is_the_only_highlight_when_machine_is_expanded() {
    let (mut state, endpoint_id) = state_with_remote();
    assert!(state.activate_endpoint_projection(&endpoint_id));
    let mut remote_surface = surface();
    remote_surface.boot_id = "remote-boot".into();
    state.set_pane_surface(remote_surface);

    let frame = compose_list(&mut state, 100, 28);
    let machine = state
        .hits
        .machines
        .iter()
        .find(|hit| hit.endpoint_id == endpoint_id)
        .expect("remote machine hit")
        .rect;
    let workspace = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == endpoint_id)
        .expect("remote workspace hit")
        .rect;
    let buffer = frame.to_ratatui_buffer().expect("frame should reconstruct");
    assert_ne!(
        buffer[(machine.x, machine.y)].bg,
        state.config.palette.active_row_bg
    );
    assert_eq!(
        buffer[(workspace.x + 2, workspace.y)].bg,
        state.config.palette.active_row_bg
    );

    state.collapsed_endpoints.insert(endpoint_id.clone());
    let frame = compose_list(&mut state, 100, 28);
    let machine = state
        .hits
        .machines
        .iter()
        .find(|hit| hit.endpoint_id == endpoint_id)
        .expect("remote machine hit")
        .rect;
    let buffer = frame.to_ratatui_buffer().expect("frame should reconstruct");
    assert_eq!(
        buffer[(machine.x, machine.y)].bg,
        state.config.palette.active_row_bg
    );
}

#[test]
fn aggregate_agents_use_configured_rows_machine_token_and_status_colors() {
    use crate::api::schema::AgentStatus;
    use crate::config::{AgentSidebarToken, StatusIndicatorStyle};

    let mut config = legacy_shell_config();
    config.ui.status_indicators = StatusIndicatorStyle::Symbols;
    config.ui.sidebar.agents.rows = vec![vec![
        AgentSidebarToken::StateIcon,
        AgentSidebarToken::Machine,
        AgentSidebarToken::Agent,
    ]];
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profile = remote_profile();
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);

    let mut local = snapshot();
    local.agents = vec![agent("local agent", AgentStatus::Idle, 1)];
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(surface());
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.agents = vec![agent("remote agent", AgentStatus::Blocked, 1)];
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));

    let frame = compose_list(&mut state, 100, 28);
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("○ Local · local agent"), "frame: {text}");
    assert!(text.contains("× Build · remote agent"), "frame: {text}");
    assert!(text.contains("grouped"), "frame: {text}");
    let toggle = state.hits.agent_sort_toggle;
    assert!(!toggle.is_empty());
    let click = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: toggle.x,
        row: toggle.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert_eq!(
        state.config.agent_panel_sort,
        crate::config::AgentPanelSortConfig::Priority
    );
    assert!(click.actions.is_empty());

    let buffer = frame
        .to_ratatui_buffer()
        .expect("aggregate frame should reconstruct");
    assert!(buffer
        .content()
        .iter()
        .any(|cell| cell.symbol() == "×" && cell.fg == state.config.palette.red));
}

#[test]
fn current_workspace_agent_view_excludes_same_workspace_id_on_other_machine() {
    use crate::api::schema::AgentStatus;
    use crate::config::AgentSidebarToken;

    let mut config = legacy_shell_config();
    config.ui.sidebar.agents.rows =
        vec![vec![AgentSidebarToken::Machine, AgentSidebarToken::Agent]];
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profile = remote_profile();
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);

    let mut local = snapshot();
    local.agent_view_label = Some("current space".into());
    local.agent_order = vec!["pane_1".into()];
    local.agents = vec![agent("local agent", AgentStatus::Idle, 1)];
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(surface());

    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.agent_view_label = Some("current space".into());
    remote.agent_order = vec!["pane_1".into()];
    remote.agents = vec![agent("remote agent", AgentStatus::Idle, 1)];
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));
    let view = current_workspace_view();
    state.set_test_endpoint_agent_view(&ClientEndpointId::Local, Some(view.clone()));
    state.set_test_endpoint_agent_view(&endpoint_id, Some(view));

    let frame = compose_list(&mut state, 100, 28);
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Local · local agent"), "frame: {text}");
    assert!(!text.contains("Build · remote agent"), "frame: {text}");

    assert!(state.activate_endpoint_projection(&endpoint_id));
    let mut remote_surface = surface();
    remote_surface.boot_id = "remote-boot".into();
    state.set_pane_surface(remote_surface);
    let frame = compose_list(&mut state, 100, 28);
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!text.contains("Local · local agent"), "frame: {text}");
    assert!(text.contains("Build · remote agent"), "frame: {text}");
}

#[test]
fn current_workspace_or_blocked_keeps_foreign_attention_only() {
    use crate::api::schema::{
        AgentStatus, AgentViewBuiltinField, AgentViewField, AgentViewFilter, AgentViewValue,
    };
    use crate::config::AgentSidebarToken;

    let mut config = legacy_shell_config();
    config.ui.sidebar.agents.rows =
        vec![vec![AgentSidebarToken::Machine, AgentSidebarToken::Agent]];
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profile = remote_profile();
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);

    let mut local = snapshot();
    local.agent_view_label = Some("focus".into());
    local.agents = vec![agent("local agent", AgentStatus::Idle, 1)];
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(surface());

    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.agents = vec![
        agent("remote idle", AgentStatus::Idle, 1),
        ClientShellAgent {
            pane_id: "pane_2".into(),
            name: Some("remote blocked".into()),
            agent_status: AgentStatus::Blocked,
            focused: false,
            ..agent("remote blocked", AgentStatus::Blocked, 2)
        },
    ];
    remote.panes.push(ClientShellPane {
        pane_id: "pane_2".into(),
        focused: false,
        ..remote.panes[0].clone()
    });
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));

    let mut view = current_workspace_view();
    view.label = Some("focus".into());
    view.filter = Some(AgentViewFilter::Any {
        filters: vec![
            view.filter.take().expect("current workspace filter"),
            AgentViewFilter::Eq {
                field: AgentViewField::Builtin(AgentViewBuiltinField::Status),
                value: AgentViewValue::String("blocked".into()),
            },
        ],
    });
    state.set_test_endpoint_agent_view(&ClientEndpointId::Local, Some(view));

    let frame = compose_list(&mut state, 100, 28);
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Local · local agent"), "frame: {text}");
    assert!(!text.contains("Build · remote idle"), "frame: {text}");
    assert!(text.contains("Build · remote blocked"), "frame: {text}");
}

#[test]
fn selected_default_view_ignores_inactive_endpoint_projection() {
    use crate::api::schema::{
        AgentStatus, AgentViewBuiltinField, AgentViewField, AgentViewFilter, AgentViewValue,
    };
    use crate::config::AgentSidebarToken;

    let mut config = legacy_shell_config();
    config.ui.sidebar.agents.rows =
        vec![vec![AgentSidebarToken::Machine, AgentSidebarToken::Agent]];
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profile = remote_profile();
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);

    let mut local = snapshot();
    local.agents = vec![agent("local agent", AgentStatus::Idle, 1)];
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(surface());
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.agent_view_label = Some("blocked".into());
    remote.agent_order.clear();
    remote.agents = vec![agent("remote agent", AgentStatus::Idle, 1)];
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));
    state.set_test_endpoint_agent_view(&ClientEndpointId::Local, None);
    state.set_test_endpoint_agent_view(
        &endpoint_id,
        Some(crate::api::schema::AgentViewSetParams {
            source: "remote.views".into(),
            label: Some("blocked".into()),
            filter: Some(AgentViewFilter::Eq {
                field: AgentViewField::Builtin(AgentViewBuiltinField::Status),
                value: AgentViewValue::String("blocked".into()),
            }),
            sort: Vec::new(),
        }),
    );

    let frame = compose_list(&mut state, 100, 28);
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Local · local agent"), "frame: {text}");
    assert!(text.contains("Build · remote agent"), "frame: {text}");
    assert!(text.contains("grouped"), "frame: {text}");
}

#[test]
fn newer_snapshot_does_not_reuse_stale_agent_view_projection() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    let mut local = snapshot();
    local.agent_view_label = Some("current space".into());
    state.set_snapshot(Box::new(local.clone()));
    state.set_test_endpoint_agent_view(&ClientEndpointId::Local, Some(current_workspace_view()));
    let endpoint = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id.is_local())
        .expect("local endpoint");
    assert!(matches!(
        ClientShellState::endpoint_agent_view(endpoint),
        Some(Ok(Some(_)))
    ));

    state.set_test_endpoint_agent_view_projection(
        &ClientEndpointId::Local,
        "foreign-boot",
        99,
        None,
    );
    let endpoint = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id.is_local())
        .expect("local endpoint");
    assert!(matches!(
        ClientShellState::endpoint_agent_view(endpoint),
        Some(Ok(Some(_)))
    ));

    local.revision += 1;
    state.set_snapshot(Box::new(local));
    let endpoint = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id.is_local())
        .expect("local endpoint");
    assert!(ClientShellState::endpoint_agent_view(endpoint).is_none());
}

#[test]
fn legacy_custom_views_keep_v1_per_endpoint_projection() {
    use crate::api::schema::AgentStatus;
    use crate::config::AgentSidebarToken;

    let mut config = legacy_shell_config();
    config.ui.sidebar.agents.rows =
        vec![vec![AgentSidebarToken::Machine, AgentSidebarToken::Agent]];
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profile = remote_profile();
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);

    let mut local = snapshot();
    local.agent_view_label = Some("current space".into());
    local.agent_order = vec!["pane_1".into()];
    local.agents = vec![agent("local agent", AgentStatus::Idle, 1)];
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(surface());
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.agent_view_label = Some("current space".into());
    remote.agent_order = vec!["pane_1".into()];
    remote.agents = vec![agent("remote agent", AgentStatus::Idle, 1)];
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));

    let frame = compose_list(&mut state, 100, 28);
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Local · local agent"), "frame: {text}");
    assert!(text.contains("Build · remote agent"), "frame: {text}");
}

#[test]
fn selected_custom_sort_orders_rendering_and_indexed_navigation() {
    use crate::api::schema::{
        AgentStatus, AgentViewBuiltinSortField, AgentViewSort, AgentViewSortField,
        AgentViewSortOrder,
    };
    use crate::config::AgentSidebarToken;

    let mut config = legacy_shell_config();
    config.ui.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    config.ui.sidebar.agents.rows =
        vec![vec![AgentSidebarToken::Machine, AgentSidebarToken::Agent]];
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profile = remote_profile();
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);

    let mut local = snapshot();
    local.agent_view_label = Some("recent".into());
    local.agents = vec![agent("local blocked", AgentStatus::Blocked, 1)];
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(surface());
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.agents = vec![agent("remote idle", AgentStatus::Idle, 9)];
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));

    let mut view = current_workspace_view();
    view.label = Some("recent".into());
    view.filter = None;
    view.sort = vec![AgentViewSort {
        field: AgentViewSortField::Builtin(AgentViewBuiltinSortField::StateChangeSeq),
        order: AgentViewSortOrder::Desc,
    }];
    state.set_test_endpoint_agent_view(&ClientEndpointId::Local, Some(view));

    let frame = compose_list(&mut state, 100, 28);
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.find("Build · remote idle").expect("remote row")
            < text.find("Local · local blocked").expect("local row"),
        "frame: {text}"
    );

    let mut outcome = ClientShellInput::default();
    assert!(
        state.handle_endpoint_navigation(crate::input::KeybindAction::FocusAgent(0), &mut outcome,)
    );
    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint {
            endpoint_id: selected,
            target: Some(ClientEndpointFocusTarget::Pane(pane_id)),
            ..
        }] if selected == &endpoint_id && pane_id == "pane_1"
    ));
}

#[test]
fn selected_position_sort_uses_public_tab_and_pane_numbers() {
    use crate::api::schema::{
        AgentStatus, AgentViewBuiltinSortField, AgentViewSort, AgentViewSortField,
        AgentViewSortOrder,
    };

    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    let mut selected = snapshot();
    selected.agent_view_label = Some("positions".into());

    let mut tab_nine = selected.tabs[0].clone();
    tab_nine.tab_id = "ws_1:t9".into();
    tab_nine.number = 9;
    let mut tab_two = tab_nine.clone();
    tab_two.tab_id = "ws_1:t2".into();
    tab_two.number = 2;
    selected.tabs = vec![tab_nine, tab_two];

    let mut pane_tab_nine = selected.panes[0].clone();
    pane_tab_nine.tab_id = "ws_1:t9".into();
    pane_tab_nine.pane_id = "ws_1:p1".into();
    let mut pane_nine = pane_tab_nine.clone();
    pane_nine.tab_id = "ws_1:t2".into();
    pane_nine.pane_id = "ws_1:p9".into();
    let mut pane_two = pane_nine.clone();
    pane_two.pane_id = "ws_1:p2".into();
    selected.panes = vec![pane_tab_nine, pane_nine, pane_two];

    let mut late_tab = agent("tab nine", AgentStatus::Idle, 1);
    late_tab.tab_id = "ws_1:t9".into();
    late_tab.pane_id = "ws_1:p1".into();
    let mut late_pane = agent("pane nine", AgentStatus::Idle, 1);
    late_pane.tab_id = "ws_1:t2".into();
    late_pane.pane_id = "ws_1:p9".into();
    let mut early_pane = agent("pane two", AgentStatus::Idle, 1);
    early_pane.tab_id = "ws_1:t2".into();
    early_pane.pane_id = "ws_1:p2".into();
    selected.agents = vec![late_tab, late_pane, early_pane];
    state.set_snapshot(Box::new(selected));

    let mut view = current_workspace_view();
    view.label = Some("positions".into());
    view.filter = None;
    view.sort = vec![
        AgentViewSort {
            field: AgentViewSortField::Builtin(AgentViewBuiltinSortField::TabOrder),
            order: AgentViewSortOrder::Asc,
        },
        AgentViewSort {
            field: AgentViewSortField::Builtin(AgentViewBuiltinSortField::PaneOrder),
            order: AgentViewSortOrder::Asc,
        },
    ];
    state.set_test_endpoint_agent_view(&ClientEndpointId::Local, Some(view));

    let names = aggregate_navigation::aggregate_agent_rows(
        &state.endpoints,
        &state.active_endpoint_id,
        crate::config::AgentPanelSortConfig::Priority,
    )
    .into_iter()
    .map(|row| row.agent.name.as_deref().expect("agent name"))
    .collect::<Vec<_>>();
    assert_eq!(names, ["pane two", "pane nine", "tab nine"]);
}

#[test]
fn aggregate_priority_uses_client_observed_recency_across_machines() {
    use crate::api::schema::AgentStatus;
    use crate::config::AgentSidebarToken;

    let mut config = legacy_shell_config();
    config.ui.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    config.ui.sidebar.agents.rows =
        vec![vec![AgentSidebarToken::Machine, AgentSidebarToken::Agent]];
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profile = remote_profile();
    let endpoint_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);

    let mut local = snapshot();
    local.agents = vec![agent("local agent", AgentStatus::Idle, 1)];
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(surface());
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.agents = vec![agent("remote agent", AgentStatus::Idle, 1)];
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote.clone()));

    let mut local = snapshot();
    local.agents = vec![agent("local agent", AgentStatus::Idle, 2)];
    state.set_snapshot(Box::new(local));
    let frame_text = |state: &mut ClientShellState| {
        let frame = compose_list(state, 100, 28);
        frame
            .cells
            .chunks(frame.width as usize)
            .map(|row| {
                row.iter()
                    .map(|cell| cell.symbol.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let text = frame_text(&mut state);
    assert!(
        text.find("Local · local agent").expect("local agent")
            < text.find("Build · remote agent").expect("remote agent")
    );

    remote.agents = vec![agent("remote agent", AgentStatus::Working, 2)];
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote.clone()));
    let text = frame_text(&mut state);
    assert!(
        text.find("Build · remote agent").expect("remote agent")
            < text.find("Local · local agent").expect("local agent")
    );

    remote.agents = vec![agent("remote agent", AgentStatus::Idle, 3)];
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));
    let text = frame_text(&mut state);
    assert!(
        text.find("Build · remote agent").expect("remote agent")
            < text.find("Local · local agent").expect("local agent")
    );
    let mut outcome = ClientShellInput::default();
    assert!(
        state.handle_endpoint_navigation(crate::input::KeybindAction::FocusAgent(0), &mut outcome,)
    );
    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint {
            endpoint_id: activated,
            target: Some(ClientEndpointFocusTarget::Pane(pane_id)),
            ..
        }] if activated == &endpoint_id && pane_id == "pane_1"
    ));
}

#[test]
fn unselected_endpoint_completion_projects_done_client_side() {
    use crate::api::schema::AgentStatus;

    let (mut state, endpoint_id) = state_with_remote();
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.agents = vec![agent("background agent", AgentStatus::Working, 2)];
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote.clone()));
    remote.revision = 2;
    remote.agents = vec![agent("background agent", AgentStatus::Done, 3)];

    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));

    let status = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == endpoint_id)
        .and_then(|endpoint| endpoint.snapshot.as_deref())
        .and_then(|snapshot| snapshot.agents.first())
        .map(|agent| agent.agent_status);
    assert_eq!(status, Some(AgentStatus::Done));
    assert_eq!(state.active_endpoint_id, ClientEndpointId::Local);
}

#[test]
fn clicking_remote_machine_name_requests_activation_without_mutating_projection() {
    let (mut state, endpoint_id) = state_with_remote();
    compose_list(&mut state, 100, 28);
    let hit = state
        .hits
        .machines
        .iter()
        .find(|hit| hit.endpoint_id == endpoint_id)
        .expect("remote endpoint hit")
        .rect;
    let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: hit.x + 3,
        row: hit.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint {
            endpoint_id: activated,
            target: None,
            ..
        }] if activated == &endpoint_id
    ));
    assert_eq!(state.active_endpoint_id, ClientEndpointId::Local);
    assert_eq!(
        state
            .snapshot
            .as_deref()
            .map(|snapshot| snapshot.boot_id.as_str()),
        Some("boot-1")
    );
}

#[test]
fn clicking_local_can_cancel_a_remote_switch_while_local_is_still_displayed() {
    for workspace in [false, true] {
        let (mut state, remote) = state_with_remote();
        compose_list(&mut state, 100, 28);
        let mut pending = ClientShellInput::default();
        assert!(state.activate_endpoint(remote, &mut pending));
        assert_eq!(state.active_endpoint_id, ClientEndpointId::Local);
        let rect = if workspace {
            state
                .hits
                .workspaces
                .iter()
                .find(|hit| hit.endpoint_id.is_local())
                .unwrap()
                .rect
        } else {
            state
                .hits
                .machines
                .iter()
                .find(|hit| hit.endpoint_id.is_local())
                .unwrap()
                .rect
        };
        let outcome = state.handle_raw_events(vec![
            RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: rect.x + 5,
                row: rect.y,
                modifiers: KeyModifiers::empty(),
            }),
            RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: rect.x + 5,
                row: rect.y,
                modifiers: KeyModifiers::empty(),
            }),
        ]);
        assert!(
            matches!(outcome.actions.as_slice(), [ClientShellAction::ActivateEndpoint {
            endpoint_id: ClientEndpointId::Local, target,
            ..
        }] if target.is_some() == workspace)
        );
    }
}

#[test]
fn reconnecting_local_selection_still_reaches_the_runtime() {
    let (mut state, _) = state_with_remote();
    state.mark_endpoint_disconnected(&ClientEndpointId::Local);
    let mut outcome = ClientShellInput::default();
    state.focus_or_activate(
        ClientEndpointId::Local,
        ClientEndpointFocusTarget::Workspace("local-workspace".into()),
        &mut outcome,
    );
    assert!(
        matches!(outcome.actions.as_slice(), [ClientShellAction::ActivateEndpoint {
        endpoint_id: ClientEndpointId::Local,
        target: Some(ClientEndpointFocusTarget::Workspace(id)),
        ..
    }] if id == "local-workspace")
    );
}

#[test]
fn navigator_space_folds_and_unfolds_a_remote_sidebar_section_without_activation() {
    for status in [
        ClientEndpointStatus::Online,
        ClientEndpointStatus::Reconnecting,
    ] {
        let (mut state, remote) = state_with_remote();
        state.set_endpoint_status(&remote, status);
        state.compose(106, 30).unwrap();
        for collapsed in [true, false] {
            state.handle_input_bytes(b"\x02g");
            // Starts on the focused local pane; the next row is the remote machine.
            state.handle_input_bytes(b"\x1b[B");
            assert!(
                matches!(&state.overlay, Some(ClientShellOverlay::Navigator(n)) if matches!(&n.selected, Some(ClientNavigatorTarget::Machine { endpoint_id }) if endpoint_id == &remote))
            );
            let out = state.handle_input_bytes(b" ");
            assert!(
                out.repaint && out.actions.is_empty() && out.requests.is_empty() && !out.resize
            );
            assert!(state.overlay.is_none());
            assert_eq!(state.active_endpoint_id, ClientEndpointId::Local);
            assert_eq!(
                state.snapshot.as_ref().unwrap().focused_pane_id.as_deref(),
                Some("pane_1")
            );
            assert_eq!(state.collapsed_endpoints.contains(&remote), collapsed);
            assert!(!state.collapsed_endpoints.contains(&ClientEndpointId::Local));
            state.handle_input_bytes(b"\x02w");
            state.compose(106, 30).unwrap();
            assert_eq!(
                state
                    .hits
                    .workspaces
                    .iter()
                    .any(|hit| hit.endpoint_id == remote),
                !collapsed && status == ClientEndpointStatus::Online
            );
            state.handle_input_bytes(b"\x1b");
        }
    }
}

#[test]
fn navigator_fold_local_preserves_remote_and_default_selection_matches_enter() {
    let (mut state, remote) = state_with_remote();
    state.compose(106, 30).unwrap();
    state.handle_input_bytes(b"\x02g\x1b[A\x1b[A");
    let out = state.handle_input_bytes(b" ");
    assert!(out.actions.is_empty() && out.requests.is_empty());
    assert!(state.collapsed_endpoints.contains(&ClientEndpointId::Local));
    assert!(!state.collapsed_endpoints.contains(&remote));
    assert!(state.overlay.is_none());
    // With no explicit cursor, the normal default row is a pane, not a machine.
    state.open_navigator_overlay();
    let Some(ClientShellOverlay::Navigator(n)) = state.overlay.as_mut() else {
        panic!("expected navigator")
    };
    n.selected = None;
    state.handle_input_bytes(b" ");
    assert!(state.overlay.is_some());
    // A matching saved machine with no available children is instead the
    // default highlighted machine row. Space must not activate or retry it.
    let mut disabled = remote_profile();
    disabled.enabled = false;
    state.set_endpoint_catalog(&[disabled]);
    let Some(ClientShellOverlay::Navigator(n)) = state.overlay.as_mut() else {
        panic!("expected navigator")
    };
    n.query.insert("Build");
    let out = state.handle_input_bytes(b" ");
    assert!(out.repaint && out.actions.is_empty() && out.requests.is_empty());
    assert!(state.overlay.is_none());
    assert!(state.collapsed_endpoints.contains(&remote));
    assert!(state.collapsed_endpoints.contains(&ClientEndpointId::Local));
    assert_eq!(state.active_endpoint_id, ClientEndpointId::Local);
}

#[test]
fn navigator_fold_stale_selection_does_not_fall_back_to_another_machine() {
    for remove_selected in [true, false] {
        let (mut state, selected_id) = state_with_remote();
        let mut spare = remote_profile();
        spare.id = ProfileId::parse("1123456789abcdef0123456789abcdef").unwrap();
        spare.label = "Build spare".into();
        spare.enabled = false;
        let spare_id = ClientEndpointId::Ssh(spare.id.clone());
        state.set_endpoint_catalog(&[remote_profile(), spare.clone()]);
        state.compose(106, 30).unwrap();
        state.handle_input_bytes(b"\x02g\x1b[B");
        let stale = ClientNavigatorTarget::Machine {
            endpoint_id: selected_id,
        };
        let Some(ClientShellOverlay::Navigator(n)) = state.overlay.as_mut() else {
            panic!("expected navigator")
        };
        assert_eq!(n.selected.as_ref(), Some(&stale));
        if remove_selected {
            n.query.insert("Build");
            state.set_endpoint_catalog(&[spare]);
        } else {
            n.query.insert("spare");
        }
        assert!(state.multi_endpoint_active());
        let Some(ClientShellOverlay::Navigator(n)) = state.overlay.as_ref() else {
            panic!("expected navigator")
        };
        let rows = render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, n);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].target,
            ClientNavigatorTarget::Machine {
                endpoint_id: spare_id.clone()
            }
        );
        let out = state.handle_input_bytes(b" ");
        assert!(out.requests.is_empty() && out.actions.is_empty());
        assert!(state.collapsed_endpoints.is_empty());
        let Some(ClientShellOverlay::Navigator(n)) = state.overlay.as_mut() else {
            panic!("a stale selection dismissed the navigator")
        };
        assert_eq!(n.selected.as_ref(), Some(&stale));
        // Control: when there is *no* explicit selection, the very same key
        // folds the visible spare. An invalid explicit selection must not.
        n.selected = None;
        state.handle_input_bytes(b" ");
        assert!(state.overlay.is_none());
        assert_eq!(state.collapsed_endpoints, HashSet::from([spare_id]));
        assert_eq!(state.active_endpoint_id, ClientEndpointId::Local);
    }
}

#[test]
fn navigator_fold_key_respects_search_and_visibility() {
    for case in [
        "workspace",
        "pane",
        "search",
        "modified",
        "single",
        "compact",
        "mobile",
    ] {
        let (mut state, remote) = state_with_remote();
        state.sidebar_collapsed = case == "compact";
        if case == "single" {
            state.set_endpoint_catalog(&[]);
        }
        state
            .compose(if case == "mobile" { 36 } else { 106 }, 30)
            .unwrap();
        state.handle_input_bytes(b"\x02g");
        let Some(ClientShellOverlay::Navigator(n)) = state.overlay.as_mut() else {
            panic!("expected navigator: {case}")
        };
        n.selected = Some(match case {
            "workspace" => ClientNavigatorTarget::Workspace {
                endpoint_id: remote.clone(),
                workspace_id: "ws_1".into(),
            },
            "pane" => ClientNavigatorTarget::Pane {
                endpoint_id: remote.clone(),
                pane_id: "pane_1".into(),
            },
            _ => ClientNavigatorTarget::Machine {
                endpoint_id: remote.clone(),
            },
        });
        if case == "search" {
            state.handle_input_bytes(b"/");
        }
        let out = if case == "modified" {
            state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
                KeyCode::Char(' '),
                KeyModifiers::ALT,
            ))])
        } else {
            state.handle_input_bytes(b" ")
        };
        assert!(out.actions.is_empty() && out.requests.is_empty());
        assert!(state.collapsed_endpoints.is_empty(), "{case}");
        let Some(ClientShellOverlay::Navigator(n)) = state.overlay.as_ref() else {
            panic!("{case} unexpectedly dismissed navigator")
        };
        if case == "search" {
            assert_eq!(n.query.as_str(), " ");
        }
    }
}

#[test]
fn machine_arrow_toggles_inactive_machine_without_switching() {
    for list in [false, true] {
        for status in [
            ClientEndpointStatus::Online,
            ClientEndpointStatus::Reconnecting,
        ] {
            let (mut state, remote_id) = state_with_remote();
            let mut other_profile = remote_profile();
            other_profile.id = ProfileId::parse("1123456789abcdef0123456789abcdef").unwrap();
            let other_id = ClientEndpointId::Ssh(other_profile.id.clone());
            state.set_endpoint_catalog(&[remote_profile(), other_profile]);
            state.set_endpoint_status(&other_id, ClientEndpointStatus::Online);
            state.set_endpoint_snapshot(&other_id, Box::new(snapshot()));
            state.set_endpoint_status(&remote_id, status);
            state.sidebar_collapsed = true;
            let compose_machines = |state: &mut ClientShellState, cols, rows| {
                if list {
                    compose_list(state, cols, rows)
                } else {
                    compose_shown(state, cols, rows)
                }
            };

            for collapsed in [true, false] {
                let frame = compose_machines(&mut state, 100, 28);
                let machine = state
                    .hits
                    .machines
                    .iter()
                    .find(|hit| hit.endpoint_id == remote_id)
                    .expect("remote machine")
                    .rect;
                let column = machine.x + u16::from(list);
                let buffer = frame.to_ratatui_buffer().expect("frame buffer");
                assert_eq!(
                    buffer[(column, machine.y)].symbol(),
                    if collapsed { "▾" } else { "▸" }
                );
                let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column,
                    row: machine.y,
                    modifiers: KeyModifiers::empty(),
                })]);
                assert!(
                    outcome.actions.is_empty(),
                    "collapse must not switch machines"
                );
                assert!(outcome.requests.is_empty());
                assert!(outcome.repaint);
                assert_eq!(state.active_endpoint_id, ClientEndpointId::Local);
                assert_eq!(state.snapshot.as_ref().unwrap().boot_id, "boot-1");
                assert_eq!(
                    state
                        .snapshot
                        .as_ref()
                        .unwrap()
                        .focused_workspace_id
                        .as_deref(),
                    Some("ws_1")
                );
                assert_eq!(state.collapsed_endpoints.contains(&remote_id), collapsed);
                assert!(!state.collapsed_endpoints.contains(&ClientEndpointId::Local));
                assert!(!state.collapsed_endpoints.contains(&other_id));
                assert!(state.endpoint_error.is_none());

                compose_machines(&mut state, 100, 28);
                assert_eq!(
                    state
                        .hits
                        .workspaces
                        .iter()
                        .any(|hit| hit.endpoint_id == remote_id),
                    !collapsed
                );
                for endpoint_id in [&ClientEndpointId::Local, &other_id] {
                    assert!(state
                        .hits
                        .workspaces
                        .iter()
                        .any(|hit| &hit.endpoint_id == endpoint_id));
                }
            }
        }
    }
}

#[test]
fn context_menu_lookup_ignores_inactive_endpoint_workspaces() {
    let (mut state, endpoint_id) = state_with_remote();
    state.compose(100, 28).expect("combined endpoint frame");
    let remote = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == endpoint_id)
        .expect("remote workspace")
        .rect;
    let local = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id.is_local())
        .expect("local workspace")
        .rect;

    assert_eq!(
        state.active_endpoint_workspace_at((remote.x, remote.y)),
        None
    );
    assert_eq!(
        state.active_endpoint_workspace_at((local.x, local.y)),
        Some("ws_1".into())
    );
}

#[test]
fn future_surface_waits_for_its_exact_snapshot_revision() {
    let (mut state, _) = state_with_remote();
    let mut future = surface();
    future.projection_revision = 2;
    future.surface_revision = 2;
    state.set_pane_surface(future);
    assert_eq!(
        state
            .pane_surface
            .as_ref()
            .map(|surface| surface.projection_revision),
        Some(1)
    );
    assert_eq!(
        state
            .pending_pane_surface
            .as_ref()
            .map(|surface| surface.projection_revision),
        Some(2)
    );

    let mut next = snapshot();
    next.revision = 2;
    state.set_snapshot(Box::new(next));
    assert_eq!(
        state
            .pane_surface
            .as_ref()
            .map(|surface| surface.projection_revision),
        Some(2)
    );
    assert!(state.pending_pane_surface.is_none());
}

#[test]
fn inactive_endpoint_snapshot_cache_never_regresses_revision() {
    let (mut state, endpoint_id) = state_with_remote();
    let mut newest = snapshot();
    newest.boot_id = "remote-boot".into();
    newest.revision = 3;
    newest.workspaces[0].label = "newest".into();
    state.set_endpoint_snapshot(&endpoint_id, Box::new(newest));
    let mut delayed = snapshot();
    delayed.boot_id = "remote-boot".into();
    delayed.revision = 2;
    delayed.workspaces[0].label = "delayed".into();

    state.set_endpoint_snapshot(&endpoint_id, Box::new(delayed));

    let label = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == endpoint_id)
        .and_then(|endpoint| endpoint.snapshot.as_deref())
        .and_then(|snapshot| snapshot.workspaces.first())
        .map(|workspace| workspace.label.as_str());
    assert_eq!(label, Some("newest"));
}

#[test]
fn new_connection_generation_accepts_a_lower_same_boot_projection_revision() {
    let (mut state, endpoint_id) = state_with_remote();
    let mut previous = snapshot();
    previous.boot_id = "shared-server-boot".into();
    previous.revision = 9;
    previous.workspaces[0].label = "old connection".into();
    state.cache_endpoint_snapshot_inactive_for_generation(&endpoint_id, 4, Box::new(previous));
    let mut reconnected = snapshot();
    reconnected.boot_id = "shared-server-boot".into();
    reconnected.revision = 1;
    reconnected.workspaces[0].label = "new connection".into();

    state.cache_endpoint_snapshot_inactive_for_generation(&endpoint_id, 5, Box::new(reconnected));

    let endpoint = state
        .endpoints
        .iter()
        .find(|endpoint| endpoint.endpoint_id == endpoint_id)
        .expect("remote endpoint");
    assert_eq!(endpoint.snapshot_generation, Some(5));
    assert_eq!(endpoint.snapshot.as_ref().unwrap().revision, 1);
    assert_eq!(
        endpoint.snapshot.as_ref().unwrap().workspaces[0].label,
        "new connection"
    );
}

#[test]
fn reconnect_same_endpoint_accepts_new_generation_surface_revision() {
    for previous_revision in [9, 1] {
        let (mut state, endpoint_id) = state_with_remote();
        let mut previous = snapshot();
        previous.boot_id = "shared-server-boot".into();
        previous.revision = previous_revision;
        state.cache_endpoint_snapshot_inactive_for_generation(&endpoint_id, 4, Box::new(previous));
        assert!(state.activate_endpoint_projection(&endpoint_id));
        let mut previous_surface = surface();
        previous_surface.boot_id = "shared-server-boot".into();
        previous_surface.projection_revision = previous_revision;
        previous_surface.surface_revision = 9;
        state.set_pane_surface(previous_surface.clone());
        previous_surface.projection_revision += 1;
        state.set_pane_surface(previous_surface);
        assert!(state.pending_pane_surface.is_some());
        state.agent_scroll = 7;

        state.mark_endpoint_disconnected(&endpoint_id);
        let mut reconnected = snapshot();
        reconnected.boot_id = "shared-server-boot".into();
        reconnected.revision = 1;
        state.cache_endpoint_snapshot_inactive_for_generation(
            &endpoint_id,
            5,
            Box::new(reconnected),
        );
        assert_eq!(state.snapshot.as_ref().unwrap().revision, previous_revision);
        assert_eq!(state.pane_surface.as_ref().unwrap().surface_revision, 9);

        state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);
        assert!(state.activate_endpoint_projection(&endpoint_id));
        assert!(state.compose(106, 20).is_none());
        let mut reconnected_surface = surface();
        reconnected_surface.boot_id = "shared-server-boot".into();
        reconnected_surface.projection_revision = 1;
        reconnected_surface.surface_revision = 1;
        state.set_pane_surface(reconnected_surface);

        assert_eq!(state.snapshot.as_ref().unwrap().revision, 1);
        assert_eq!(state.pane_surface.as_ref().unwrap().projection_revision, 1);
        assert_eq!(state.pane_surface.as_ref().unwrap().surface_revision, 1);
        assert!(state.pending_pane_surface.is_none());
        assert_eq!(state.agent_scroll, 7);
        assert!(state.compose(106, 20).is_some());
    }
}

#[test]
fn reconnect_snapshot_waits_for_coherent_activation_before_replacing_projection() {
    let (mut state, endpoint_id) = state_with_remote();
    assert!(state.activate_endpoint_projection(&endpoint_id));
    assert_eq!(state.snapshot.as_deref().unwrap().boot_id, "remote-boot");

    state.mark_endpoint_disconnected(&endpoint_id);
    let mut replacement = snapshot();
    replacement.boot_id = "replacement-boot".into();
    state.cache_endpoint_snapshot(&endpoint_id, Box::new(replacement));
    assert_eq!(state.snapshot.as_deref().unwrap().boot_id, "remote-boot");

    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Online);
    assert!(state.activate_endpoint_projection(&endpoint_id));
    assert_eq!(
        state.snapshot.as_deref().unwrap().boot_id,
        "replacement-boot"
    );
}

#[test]
fn disconnected_active_endpoint_freezes_surface_and_marks_cached_ui_stale() {
    use crate::api::schema::AgentStatus;
    use crate::config::{AgentSidebarToken, StatusIndicatorStyle};

    let (mut state, endpoint_id) = state_with_remote();
    state.config.status_indicators = StatusIndicatorStyle::Symbols;
    state.config.agents.rows = vec![vec![
        AgentSidebarToken::StateIcon,
        AgentSidebarToken::Machine,
        AgentSidebarToken::Agent,
    ]];
    let endpoint = state
        .endpoints
        .iter_mut()
        .find(|endpoint| endpoint.endpoint_id == endpoint_id)
        .expect("remote endpoint");
    endpoint.snapshot.as_mut().expect("remote snapshot").agents =
        vec![agent("remote agent", AgentStatus::Blocked, 1)];
    assert!(state.activate_endpoint_projection(&endpoint_id));
    let mut remote_surface = surface();
    remote_surface.boot_id = "remote-boot".into();
    state.set_pane_surface(remote_surface);
    state.pending_integration_installs = 2;

    state.mark_endpoint_disconnected(&endpoint_id);
    let frame = state.compose(100, 28).expect("frozen endpoint frame");
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert_eq!(state.pending_integration_installs, 0);
    assert_eq!(
        state.endpoint_status(&endpoint_id),
        Some(ClientEndpointStatus::Reconnecting)
    );
    assert!(text.contains("remote agent"), "frame: {text}");
    assert!(
        text.contains("PANE"),
        "frozen surface should remain: {text}"
    );
    assert!(state.hits.panes.is_empty());
    assert!(frame.cursor.is_none());
    let frame = compose_list(&mut state, 100, 28);
    let text = frame_rows(&frame).join("\n");
    assert!(text.contains("◐ reconnecting"), "frame: {text}");
    assert!(text.contains("Build · remote agent"), "frame: {text}");
    let buffer = frame.to_ratatui_buffer().expect("frame should reconstruct");
    let stale_icon = buffer
        .content()
        .iter()
        .find(|cell| cell.symbol() == "×")
        .expect("stale blocked icon");
    assert_eq!(stale_icon.fg, state.config.palette.overlay0);
}

#[cfg(unix)]
#[test]
fn graphics_scope_qualifies_colliding_boot_ids_by_endpoint() {
    let (mut state, endpoint_id) = state_with_remote();
    let local_scope = state.graphics_scope().to_owned();
    let mut remote = snapshot();
    remote.boot_id = "boot-1".into();
    state.set_endpoint_snapshot(&endpoint_id, Box::new(remote));
    assert!(state.activate_endpoint_projection(&endpoint_id));
    let remote_scope = state.graphics_scope();
    assert_ne!(local_scope, remote_scope);
    assert!(remote_scope.starts_with("ssh:0123456789abcdef0123456789abcdef:"));
}

#[cfg(unix)]
#[test]
fn local_direct_graphics_accept_server_ids_across_endpoint_switches_and_restarts() {
    use crate::kitty_graphics::surface::{direct_upload_control, host_image_id};
    use crate::protocol::{SurfaceGraphicsAssetKey, SurfaceGraphicsFormat, SurfaceGraphicsSource};

    let (mut state, remote_id) = state_with_remote();
    let asset = SurfaceGraphicsAssetKey {
        source: SurfaceGraphicsSource::PaneLayer {
            pane_id: "pane_1".into(),
            layer_id: "primary".into(),
        },
        image_width: 2,
        image_height: 2,
        format: SurfaceGraphicsFormat::Rgba,
        data_len: 16,
        data_fingerprint: 17,
    };
    let (server_image_id, _) = direct_upload_control("boot-1", &asset);
    assert_eq!(
        host_image_id(state.graphics_scope(), &asset),
        server_image_id
    );
    assert!(state.trust_direct_graphics_asset(&asset, server_image_id));
    assert!(!state.trust_direct_graphics_asset(&asset, server_image_id + 1));

    let mut remote = snapshot();
    remote.boot_id = "boot-1".into();
    state.set_endpoint_snapshot(&remote_id, Box::new(remote));
    assert!(state.activate_endpoint_projection(&remote_id));
    assert!(!state.trust_direct_graphics_asset(&asset, server_image_id));
    assert!(state.activate_endpoint_projection(&ClientEndpointId::Local));
    assert!(state.trust_direct_graphics_asset(&asset, server_image_id));

    let mut restarted = snapshot();
    restarted.boot_id = "replacement-boot".into();
    state.set_snapshot(Box::new(restarted));
    let (restarted_image_id, _) = direct_upload_control("replacement-boot", &asset);
    assert!(!state.trust_direct_graphics_asset(&asset, server_image_id));
    assert_eq!(
        host_image_id(state.graphics_scope(), &asset),
        restarted_image_id
    );
    assert!(state.trust_direct_graphics_asset(&asset, restarted_image_id));
}

#[test]
fn navigator_uses_machine_parents_only_for_federated_clients() {
    let (mut state, _) = state_with_remote();
    state.open_navigator_overlay();
    let ClientShellOverlay::Navigator(navigator) = state.overlay.as_ref().expect("navigator")
    else {
        panic!("expected navigator");
    };
    let rows =
        render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, navigator);
    let machines = rows
        .iter()
        .filter(|row| matches!(row.target, ClientNavigatorTarget::Machine { .. }))
        .collect::<Vec<_>>();
    assert_eq!(
        machines
            .iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>(),
        vec!["Local", "Build"]
    );
    assert!(rows.iter().all(|row| {
        matches!(row.target, ClientNavigatorTarget::Machine { .. })
            || (!row.label.contains("Local ·") && !row.label.contains("Build ·"))
    }));
    assert!(rows.iter().all(|row| match row.target {
        ClientNavigatorTarget::Machine { .. } => row.depth == 0 && row.status.is_none(),
        ClientNavigatorTarget::Workspace { .. } => row.depth == 1 && row.status.is_none(),
        ClientNavigatorTarget::Pane { .. } => row.depth == 2 && row.status.is_some(),
    }));
    assert_eq!(rows.iter().filter(|row| row.current).count(), 1);

    let frame = state.compose(106, 30).expect("federated navigator");
    for (rect, target) in &state.hits.navigator_rows {
        let expected = match target {
            ClientNavigatorTarget::Machine { .. } => " ",
            ClientNavigatorTarget::Workspace { .. } => "   ",
            ClientNavigatorTarget::Pane { .. } => "   └─ ",
        };
        let prefix = frame.cells[rect.y as usize * frame.width as usize + rect.x as usize..]
            .iter()
            .take(expected.chars().count())
            .map(|cell| cell.symbol.as_str())
            .collect::<String>();
        assert_eq!(prefix, expected, "{target:?}");
    }

    let mut local = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    local.set_snapshot(Box::new(snapshot()));
    local.set_pane_surface(surface());
    let frame = local.compose(100, 28).expect("local-only sidebar");
    // The sidebar always names the machine; the navigator only when it has a choice.
    assert!(local.hits.machines.iter().all(|hit| hit.endpoint_id.is_local()));
    assert!(!frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .contains(" machines"));
    local.open_navigator_overlay();
    let ClientShellOverlay::Navigator(navigator) = local.overlay.as_ref().expect("navigator")
    else {
        panic!("expected navigator");
    };
    let rows =
        render::client_navigator_rows(&local.endpoints, &local.active_endpoint_id, navigator);
    assert!(rows
        .iter()
        .all(|row| !matches!(row.target, ClientNavigatorTarget::Machine { .. })));
    assert!(rows.iter().all(|row| match row.target {
        ClientNavigatorTarget::Workspace { .. } => row.depth == 0,
        ClientNavigatorTarget::Pane { .. } => row.depth == 1,
        ClientNavigatorTarget::Machine { .. } => false,
    }));
}

#[test]
fn navigator_keeps_saved_machine_visible_before_metadata_arrives() {
    let (mut state, endpoint_id) = state_with_remote();
    let endpoint = state
        .endpoints
        .iter_mut()
        .find(|endpoint| endpoint.endpoint_id == endpoint_id)
        .expect("saved remote endpoint");
    endpoint.snapshot = None;
    endpoint.status = ClientEndpointStatus::Connecting;
    state.open_navigator_overlay();
    let ClientShellOverlay::Navigator(navigator) = state.overlay.as_ref().expect("navigator")
    else {
        panic!("expected navigator");
    };

    let rows =
        render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, navigator);

    assert!(rows.iter().any(|row| {
        matches!(
            &row.target,
            ClientNavigatorTarget::Machine { endpoint_id: target } if target == &endpoint_id
        ) && row.label == "Build"
            && row.stale
    }));
    assert!(!rows.iter().any(|row| match &row.target {
        ClientNavigatorTarget::Machine { .. } => false,
        ClientNavigatorTarget::Workspace {
            endpoint_id: target,
            ..
        }
        | ClientNavigatorTarget::Pane {
            endpoint_id: target,
            ..
        } => target == &endpoint_id,
    }));
}

fn connected_navigator_fixture() -> (ClientShellState, ClientEndpointId) {
    let (mut shell, id) = state_with_remote();
    let snapshot = shell
        .endpoints
        .iter()
        .find(|e| e.endpoint_id == id)
        .unwrap()
        .snapshot
        .clone()
        .unwrap();
    shell.set_endpoint_snapshot_for_generation(&id, 7, snapshot);
    shell.open_navigator_overlay();
    (shell, id)
}

#[test]
fn navigator_machine_selection_opens_its_remembered_view() {
    let (mut state, endpoint_id) = connected_navigator_fixture();
    let selected = {
        let ClientShellOverlay::Navigator(navigator) = state.overlay.as_ref().expect("navigator")
        else {
            panic!("expected navigator");
        };
        render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, navigator)
            .into_iter()
            .find(|row| {
                matches!(
                    &row.target,
                    ClientNavigatorTarget::Machine { endpoint_id: target } if target == &endpoint_id
                )
            })
            .map(|row| row.target)
            .expect("remote machine row")
    };
    if let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_mut() {
        navigator.selected = Some(selected);
    }

    let frame = state.compose(106, 30).unwrap();
    present_shell_test_frame(&mut state, frame);
    let mut outcome = ClientShellInput::default();
    state.accept_navigator_selection(&mut outcome);

    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint {
            endpoint_id: activated,
            target: None,
            ..
        }] if activated == &endpoint_id
    ));
    assert!(state.overlay.is_none());
}

#[test]
fn navigator_foreign_pane_selection_activates_its_endpoint() {
    let (mut state, endpoint_id) = connected_navigator_fixture();
    let selected = {
        let ClientShellOverlay::Navigator(navigator) = state.overlay.as_ref().expect("navigator")
        else {
            panic!("expected navigator");
        };
        render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, navigator)
            .iter()
            .find(|row| {
                matches!(
                    &row.target,
                    ClientNavigatorTarget::Pane {
                        endpoint_id: target_endpoint,
                        pane_id,
                    } if target_endpoint == &endpoint_id && pane_id == "pane_1"
                )
            })
            .map(|row| row.target.clone())
            .expect("remote pane row")
    };
    if let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_mut() {
        navigator.selected = Some(selected);
    }
    let mut local = snapshot();
    let mut inserted = local.workspaces[0].clone();
    inserted.workspace_id = "ws_2".into();
    inserted.focused = false;
    local.workspaces.push(inserted);
    state.set_snapshot(Box::new(local));

    let frame = state.compose(106, 30).unwrap();
    present_shell_test_frame(&mut state, frame);
    let mut outcome = ClientShellInput::default();
    state.accept_navigator_selection(&mut outcome);

    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint {
            endpoint_id: activated,
            target: Some(ClientEndpointFocusTarget::Pane(pane_id)),
            ..
        }] if activated == &endpoint_id && pane_id == "pane_1"
    ));
    assert!(state.overlay.is_none());
}

#[test]
fn mobile_foreign_agent_and_workspace_targets_activate_their_endpoint() {
    use crate::api::schema::AgentStatus;

    let (mut state, endpoint_id) = state_with_remote();
    state
        .endpoints
        .iter_mut()
        .find(|endpoint| endpoint.endpoint_id == endpoint_id)
        .expect("remote endpoint")
        .snapshot
        .as_mut()
        .expect("remote snapshot")
        .agents = vec![agent("remote agent", AgentStatus::Working, 2)];
    state.mode = ClientShellMode::Navigate;
    state.compose(44, 30).expect("mobile switcher");
    let remote_agent = state
        .hits
        .mobile_targets
        .iter()
        .find_map(|(rect, target)| {
            matches!(
                target,
                ClientMobileTarget::Agent {
                    endpoint_id: target_endpoint,
                    pane_id,
                } if target_endpoint == &endpoint_id && pane_id == "pane_1"
            )
            .then_some(*rect)
        })
        .expect("remote agent target");
    let click = |rect: Rect| {
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::empty(),
        })
    };
    let outcome = state.handle_raw_events(vec![click(remote_agent)]);
    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint {
            endpoint_id: activated,
            target: Some(ClientEndpointFocusTarget::Pane(pane_id)),
            ..
        }] if activated == &endpoint_id && pane_id == "pane_1"
    ));

    state.mode = ClientShellMode::Navigate;
    state.compose(44, 30).expect("mobile switcher");
    let remote_workspace = state
        .hits
        .mobile_targets
        .iter()
        .find_map(|(rect, target)| {
            matches!(
                target,
                ClientMobileTarget::Workspace {
                    endpoint_id: target_endpoint,
                    workspace_id,
                } if target_endpoint == &endpoint_id && workspace_id == "ws_1"
            )
            .then_some(*rect)
        })
        .expect("remote workspace target");
    let outcome = state.handle_raw_events(vec![click(remote_workspace)]);
    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint {
            endpoint_id: activated,
            target: Some(ClientEndpointFocusTarget::Workspace(workspace_id)),
            ..
        }] if activated == &endpoint_id && workspace_id == "ws_1"
    ));
}

#[test]
fn cached_offline_navigator_and_mobile_targets_are_dimmed_and_disabled() {
    use crate::api::schema::AgentStatus;

    let (mut state, endpoint_id) = state_with_remote();
    state
        .endpoints
        .iter_mut()
        .find(|endpoint| endpoint.endpoint_id == endpoint_id)
        .expect("remote endpoint")
        .snapshot
        .as_mut()
        .expect("remote snapshot")
        .agents = vec![agent("remote agent", AgentStatus::Blocked, 2)];
    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Reconnecting);

    state.open_navigator_overlay();
    let selected = {
        let ClientShellOverlay::Navigator(navigator) = state.overlay.as_ref().expect("navigator")
        else {
            panic!("expected navigator");
        };
        let rows =
            render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, navigator);
        let machine = rows
            .iter()
            .find(|row| {
                matches!(
                    &row.target,
                    ClientNavigatorTarget::Machine { endpoint_id: target } if target == &endpoint_id
                )
            })
            .expect("cached remote machine row");
        assert!(machine.stale);
        let row = rows
            .iter()
            .find(|row| {
                matches!(
                    &row.target,
                    ClientNavigatorTarget::Pane {
                        endpoint_id: target_endpoint,
                        pane_id,
                    } if target_endpoint == &endpoint_id && pane_id == "pane_1"
                )
            })
            .expect("cached remote pane row");
        assert!(row.stale);
        assert!(!row.meta.contains("reconnecting"));
        row.target.clone()
    };
    if let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_mut() {
        navigator.selected = Some(selected);
    }
    let mut navigator_outcome = ClientShellInput::default();
    state.accept_navigator_selection(&mut navigator_outcome);
    assert!(navigator_outcome.actions.is_empty());
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Navigator(_))
    ));

    state.overlay = None;
    state.mode = ClientShellMode::Navigate;
    let frame = state.compose(44, 30).expect("offline mobile switcher");
    let mobile_target = state
        .hits
        .mobile_targets
        .iter()
        .find_map(|(rect, target)| {
            matches!(
                target,
                ClientMobileTarget::Workspace {
                    endpoint_id: target_endpoint,
                    workspace_id,
                } if target_endpoint == &endpoint_id && workspace_id == "ws_1"
            )
            .then_some(*rect)
        })
        .expect("cached remote workspace target");
    let buffer = frame.to_ratatui_buffer().expect("mobile frame buffer");
    assert_eq!(
        buffer[(mobile_target.x, mobile_target.y)].fg,
        state.config.palette.overlay0
    );
    let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: mobile_target.x,
        row: mobile_target.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(outcome.actions.is_empty());
    assert_eq!(state.mode, ClientShellMode::Navigate);
    assert_eq!(state.active_endpoint_id, ClientEndpointId::Local);
}

#[test]
fn focus_agent_index_uses_online_aggregate_rows() {
    use crate::api::schema::AgentStatus;

    let (mut state, endpoint_id) = state_with_remote();
    state
        .endpoints
        .iter_mut()
        .find(|endpoint| endpoint.endpoint_id == endpoint_id)
        .expect("remote endpoint")
        .snapshot
        .as_mut()
        .expect("remote snapshot")
        .agents = vec![agent("remote agent", AgentStatus::Working, 2)];
    let focus_agent =
        |index| crate::input::KeybindMatch::Action(crate::input::KeybindAction::FocusAgent(index));

    assert!(state.indexed_navigation_target_exists(&focus_agent(0)));
    assert!(!state.indexed_navigation_target_exists(&focus_agent(1)));

    state.set_endpoint_status(&endpoint_id, ClientEndpointStatus::Reconnecting);
    assert!(!state.indexed_navigation_target_exists(&focus_agent(0)));
}

#[test]
fn workspace_drag_rejects_foreign_endpoint_slots() {
    let (mut state, endpoint_id) = state_with_remote();
    state.compose(100, 28).expect("aggregate sidebar");
    let local = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id.is_local())
        .expect("local workspace")
        .rect;
    let remote = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == endpoint_id)
        .expect("remote workspace")
        .rect;
    let mouse = |kind, rect: Rect| {
        RawInputEvent::Mouse(MouseEvent {
            kind,
            column: rect.x.saturating_add(1),
            row: rect.y,
            modifiers: KeyModifiers::empty(),
        })
    };

    state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Left), local)]);
    state.handle_raw_events(vec![mouse(MouseEventKind::Drag(MouseButton::Left), remote)]);

    assert!(state.chrome_drag.is_none());
}

#[test]
fn collapsed_aggregate_workspace_status_uses_its_status_color() {
    use crate::api::schema::AgentStatus;

    let (mut state, endpoint_id) = state_with_remote();
    state
        .endpoints
        .iter_mut()
        .find(|endpoint| endpoint.endpoint_id == endpoint_id)
        .expect("remote endpoint")
        .snapshot
        .as_mut()
        .expect("remote snapshot")
        .workspaces[0]
        .agent_status = AgentStatus::Blocked;
    state.sidebar_collapsed = true;

    let frame = state.compose(100, 28).expect("collapsed aggregate sidebar");
    let workspace = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.endpoint_id == endpoint_id)
        .expect("remote workspace")
        .rect;
    let buffer = frame.to_ratatui_buffer().expect("frame buffer");
    assert_eq!(
        buffer[(workspace.x.saturating_add(2), workspace.y)].fg,
        state.config.palette.red
    );
}

#[test]
fn navigator_workspace_arrows_cross_machine_headings_without_activating_them() {
    let (mut state, endpoint_id) = state_with_remote();
    state.open_navigator_overlay();
    for (key, expected_endpoint) in [
        (KeyCode::Right, endpoint_id),
        (KeyCode::Left, ClientEndpointId::Local),
    ] {
        let outcome = state.handle_raw_events(vec![RawInputEvent::Key(
            crate::input::TerminalKey::new(key, KeyModifiers::empty()),
        )]);
        assert!(outcome.actions.is_empty());
        let Some(ClientShellOverlay::Navigator(navigator)) = &state.overlay else {
            panic!("navigator");
        };
        assert_eq!(
            navigator.selected,
            Some(ClientNavigatorTarget::Pane {
                endpoint_id: expected_endpoint,
                pane_id: "pane_1".into(),
            })
        );
    }
}

#[test]
fn navigator_foreign_workspace_heading_keeps_the_workspace_target() {
    let (mut state, endpoint_id) = connected_navigator_fixture();
    let selected = {
        let ClientShellOverlay::Navigator(navigator) = state.overlay.as_ref().expect("navigator")
        else {
            panic!("expected navigator");
        };
        render::client_navigator_rows(&state.endpoints, &state.active_endpoint_id, navigator)
            .iter()
            .find(|row| {
                matches!(
                    &row.target,
                    ClientNavigatorTarget::Workspace {
                        endpoint_id: target_endpoint,
                        workspace_id,
                    } if target_endpoint == &endpoint_id && workspace_id == "ws_1"
                )
            })
            .map(|row| row.target.clone())
            .expect("remote workspace heading")
    };
    if let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_mut() {
        navigator.selected = Some(selected);
    }

    let frame = state.compose(106, 30).unwrap();
    present_shell_test_frame(&mut state, frame);
    let mut outcome = ClientShellInput::default();
    state.accept_navigator_selection(&mut outcome);

    assert!(matches!(
        outcome.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint {
            endpoint_id: activated,
            target: Some(ClientEndpointFocusTarget::Workspace(workspace_id)),
            ..
        }] if activated == &endpoint_id && workspace_id == "ws_1"
    ));
}

#[path = "tree.rs"]
mod tree_tests;
use tree_tests::{populated_tree_shell, show_tree};

fn rename_snapshot() -> ClientShellSnapshot {
    let mut snap = snapshot();
    snap.agents = vec![agent("reviewer", AgentStatus::Working, 1)];
    let pane = "w1:p1".to_owned();
    snap.agents[0].pane_id = pane.clone();
    snap.panes[0].pane_id = pane.clone();
    snap.focused_pane_id = Some(pane);
    snap.agents[0].workspace_id = "w1".into();
    snap.panes[0].workspace_id = "w1".into();
    snap.workspaces[0].workspace_id = "w1".into();
    snap.tabs[0].workspace_id = "w1".into();
    snap.focused_workspace_id = Some("w1".into());
    snap
}

/// The one request to rename an agent: its ID, the agent and the name.
fn agent_rename(input: &ClientShellInput) -> Option<(String, String, Option<String>)> {
    let [ClientShellAction::Endpoint { request, .. }] = input.actions.as_slice() else {
        return None;
    };
    let crate::api::schema::Method::AgentRename(params) = &request.method else {
        return None;
    };
    Some((request.id.clone(), params.target.clone(), params.name.clone()))
}

fn answer_agent_rename(shell: &mut ClientShellState, request: &str, refused: Option<(&str, &str)>) -> bool {
    let result = refused.map_or(Ok(crate::api::schema::ResponseResult::Ok {}), |(code, message)| {
        Err(ClientShellEndpointError { code: Some(code.into()), message: message.into() })
    });
    shell.handle_endpoint_result("boot-1", request, result).0
}

#[test]
fn apollo_rename_agent_key_and_palette_open_the_same_name_prompt() {
    for palette in [false, true] {
        let mut shell =
            ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
        let snap = rename_snapshot();
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snap));
        let mut projected = surface();
        projected.panes[0].pane_id = "w1:p1".into();
        shell.set_pane_surface(projected);
        let f = shell.compose(106, 30).unwrap();
        present_shell_test_frame(&mut shell, f);
        if palette {
            shell.handle_input_bytes(b"\x02prename agent");
            let f = shell.compose(106, 30).unwrap();
            assert!(
                frame_rows(&f)
                    .iter()
                    .any(|row| row.to_lowercase().contains("rename agent")
                        && row.to_lowercase().contains("agents")),
                "missing Rename agent palette row"
            );
            present_shell_test_frame(&mut shell, f);
            shell.handle_input_bytes(b"\r");
        } else {
            let out = shell.handle_input_bytes(b"\x02a");
            assert!(out.actions.is_empty() && out.requests.is_empty());
        }
        let f = shell.compose(106, 30).unwrap();
        let rows = frame_rows(&f);
        assert!(
            rows.iter()
                .any(|row| row.to_lowercase().contains("rename agent")),
            "focused agent name prompt did not open: palette={palette}"
        );
        assert!(rows.iter().any(|row| row.contains("esc cancel")));
        shell.handle_input_bytes(b"\x1b");
        assert!(shell.overlay.is_none());
    }
}

#[test]
fn rename_agent_editor_rejects_replaced_or_ambiguous_targets_but_not_focus_changes() {
    for change in [
        "boot",
        "generation",
        "reused",
        "duplicate pane",
        "duplicate agent",
        "no agent",
        "offline",
        "focus",
    ] {
        let local = ClientEndpointId::Local;
        let mut shell =
            ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
        let mut snap = rename_snapshot();
        shell.set_endpoint_snapshot_for_generation(&local, 1, Box::new(snap.clone()));
        shell.handle_input_bytes(b"\x02a");
        match change {
            "boot" => snap.boot_id.push('2'),
            "reused" => snap.agents[0].agent = Some("other".into()),
            "duplicate pane" => snap.panes.push(snap.panes[0].clone()),
            "duplicate agent" => snap.agents.push(snap.agents[0].clone()),
            "no agent" => snap.agents.clear(),
            "offline" => shell.set_endpoint_status(&local, ClientEndpointStatus::Reconnecting),
            "focus" => snap.focused_pane_id = Some("w1:p2".into()),
            _ => {}
        }
        snap.revision += 1;
        shell.set_endpoint_snapshot_for_generation(
            &local,
            if change == "generation" { 2 } else { 1 },
            Box::new(snap),
        );
        let out = shell.handle_input_bytes(b"updated\r");
        assert_eq!(
            agent_rename(&out).is_some(),
            change == "focus",
            "{change}"
        );
        if change != "focus" {
            assert!(
                frame_rows(&shell.compose(106, 30).unwrap())
                    .iter()
                    .any(|r| r.contains(crate::client::shell::agent_rename::STALE)),
                "{change}: missing stale reason"
            );
        }
        assert!(out.requests.is_empty());
        assert!(
            matches!(shell.overlay.as_ref(),Some(ClientShellOverlay::Rename(p)) if p.input.as_str()=="updated")
        );
        assert_eq!(
            serde_json::to_value(&shell.palette_recents).unwrap(),
            serde_json::json!({})
        );
    }
}

#[test]
fn rename_agent_server_error_keeps_text_and_late_results_do_not_capture_input_or_save_recents() {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    let mut snap = rename_snapshot();
    let mut other = snap.agents[0].clone();
    other.pane_id = "w1:p2".into();
    other.name = Some("taken".into());
    snap.agents.push(other);
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snap));
    let mut projected = surface();
    projected.panes[0].pane_id = "w1:p1".into();
    shell.set_pane_surface(projected);
    shell.handle_input_bytes(b"\x02prename agent");
    let frame = shell.compose(106, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"\r");
    assert!(
        matches!(shell.overlay.as_ref(), Some(ClientShellOverlay::Rename(_))),
        "palette did not open a prompt"
    );
    for (input, msg) in [
        ("w1:p2", "Name cannot be a pane ID (e.g. w1:p2)"),
        ("taken", "already in use"),
    ] {
        shell.handle_input_bytes(b"\x03");
        let out = shell.handle_input_bytes(format!("{input}\r").as_bytes());
        assert!(out.actions.is_empty() && out.requests.is_empty());
        assert!(
            matches!(&shell.overlay,Some(ClientShellOverlay::Rename(p)) if p.input.as_str()==input)
        );
        assert!(frame_rows(&shell.compose(106, 30).unwrap())
            .iter()
            .any(|r| r.contains(msg)));
    }
    let submit = |s: &mut ClientShellState, bytes: &[u8]| {
        let out = s.handle_input_bytes(bytes);
        agent_rename(&out).expect("one request to rename").0
    };
    let first = submit(&mut shell, b"\x03Agent Hello\r");
    assert!(answer_agent_rename(&mut shell, &first, Some(("agent_pending", "startup pending"))));
    assert!(
        matches!(&shell.overlay,Some(ClientShellOverlay::Rename(p)) if p.input.as_str()=="Agent Hello")
    );
    assert!(frame_rows(&shell.compose(106, 30).unwrap())
        .iter()
        .any(|r| r.contains("startup pending")));
    let cancelled = submit(&mut shell, b"\r");
    shell.handle_input_bytes(b"\x1b");
    assert!(!answer_agent_rename(&mut shell, &cancelled, None));
    assert!(shell.overlay.is_none());
    shell.handle_input_bytes(b"\x02prename agent");
    let frame = shell.compose(106, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"\r");
    let fresh = submit(&mut shell, b"\x03another-private-name\r");
    assert!(!answer_agent_rename(&mut shell, &first, None));
    assert!(!answer_agent_rename(&mut shell, &cancelled, Some(("endpoint_timeout", ""))));
    assert!(
        matches!(&shell.overlay,Some(ClientShellOverlay::Rename(p)) if p.input.as_str()=="another-private-name")
    );
    assert_eq!(
        serde_json::to_value(&shell.palette_recents).unwrap(),
        serde_json::json!({})
    );
    assert!(answer_agent_rename(&mut shell, &fresh, None));
    assert!(shell.overlay.is_none());
    let recent = serde_json::to_string(&shell.palette_recents).unwrap();
    assert!(
        recent.contains("rename_agent")
            && recent.contains("w1:p1")
            && !recent.contains("private-name")
    );
}

#[test]
fn an_agent_of_the_machine_on_screen_gets_a_name_on_every_machine() {
    let remote = remote_profile();
    let ssh = ClientEndpointId::Ssh(remote.id.clone());
    for (shown, source) in [
        (ClientEndpointId::Local, ClientShellKeybindingSource::Local),
        (ClientEndpointId::Local, ClientShellKeybindingSource::RemoteLocal),
        (ssh.clone(), ClientShellKeybindingSource::Local),
    ] {
        let mut shell =
            ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
        shell.config.keybinding_source = source;
        shell.set_endpoint_catalog(std::slice::from_ref(&remote));
        for endpoint in [&ClientEndpointId::Local, &ssh] {
            shell.set_endpoint_status(endpoint, ClientEndpointStatus::Online);
            shell.set_endpoint_snapshot_for_generation(endpoint, 1, Box::new(rename_snapshot()));
        }
        if !shown.is_local() {
            assert!(shell.activate_endpoint_projection(&shown));
        }
        let opened = shell.handle_input_bytes(b"\x02a");
        assert!(opened.actions.is_empty() && opened.requests.is_empty());
        let sent = shell.handle_input_bytes(b"\x03night shift\r");
        let (request, pane, name) = agent_rename(&sent).expect("one request to rename");
        assert_eq!((pane.as_str(), name.as_deref()), ("w1:p1", Some("night shift")));
        assert!(matches!(
            &sent.actions[0],
            ClientShellAction::Endpoint { endpoint_id, .. } if endpoint_id == &shown
        ));
        // The new name can arrive before the answer.
        let mut named = rename_snapshot();
        named.revision += 1;
        named.agents[0].name = Some("night shift".into());
        shell.set_endpoint_snapshot_for_generation(&shown, 1, Box::new(named));
        assert!(answer_agent_rename(&mut shell, &request, None));
        assert!(shell.overlay.is_none());

        // One of a machine that is not on screen waits until it is.
        let other = if shown.is_local() { &ssh } else { &ClientEndpointId::Local };
        let mut out = ClientShellInput::default();
        shell.open_agent_rename_for(other, "w1:p1", &mut out);
        assert!(out.actions.is_empty() && shell.overlay.is_none());
        assert!(shell.visible_endpoint_notice.is_some());
    }
}

#[test]
fn an_agent_is_not_renamed_after_its_machine_was_left_or_lost() {
    let remote = remote_profile();
    let ssh = ClientEndpointId::Ssh(remote.id.clone());
    for lost in [false, true] {
        let mut shell =
            ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
        shell.set_endpoint_catalog(std::slice::from_ref(&remote));
        for endpoint in [&ClientEndpointId::Local, &ssh] {
            shell.set_endpoint_status(endpoint, ClientEndpointStatus::Online);
            shell.set_endpoint_snapshot_for_generation(endpoint, 1, Box::new(rename_snapshot()));
        }
        assert!(shell.activate_endpoint_projection(&ssh));
        shell.handle_input_bytes(b"\x02a");
        if lost {
            shell.set_endpoint_status(&ssh, ClientEndpointStatus::Reconnecting);
            shell.set_endpoint_status(&ssh, ClientEndpointStatus::Online);
        } else {
            assert!(shell.activate_endpoint_projection(&ClientEndpointId::Local));
        }
        let sent = shell.handle_input_bytes(b"other\r");
        assert!(sent.actions.is_empty() && sent.requests.is_empty(), "lost: {lost}");
    }
}

#[test]
fn rename_agent_does_not_open_from_an_outdated_active_projection() {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    let mut snap = rename_snapshot();
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snap.clone()));
    snap.revision += 1;
    snap.agents.clear();
    shell.cache_endpoint_snapshot_inactive_for_generation(
        &ClientEndpointId::Local,
        1,
        Box::new(snap),
    );
    let out = shell.handle_input_bytes(b"\x02a");
    assert!(
        shell.overlay.is_none()
            && shell.visible_endpoint_notice.is_some()
            && out.actions.is_empty()
    );
}

#[test]
fn rename_agent_effective_chord_respects_kitty_shift_prefix_escape_and_palette_priority() {
    for (key, extra, events, chip, expected) in [
        ("prefix+A", "", b"\x02a".as_slice(), "prefix+shift+a", None),
        (
            "prefix+A",
            "",
            b"\x02\x1b[97:65;2u",
            "prefix+shift+a",
            Some(ClientShellOverlayKind::Rename),
        ),
        (
            "prefix+a",
            "command_palette_key='prefix+a'",
            b"\x02a",
            "",
            Some(ClientShellOverlayKind::CommandPalette),
        ),
        (
            "prefix+a",
            "[keys]\nsettings='prefix+a'",
            b"\x02a",
            "",
            Some(ClientShellOverlayKind::Settings),
        ),
        (
            "prefix+left",
            "",
            b"\x02\x1b[D",
            "prefix+left",
            Some(ClientShellOverlayKind::Rename),
        ),
        (
            "prefix+right",
            "",
            b"\x02\x1b[C",
            "prefix+right",
            Some(ClientShellOverlayKind::Rename),
        ),
        (
            "prefix+f7",
            "",
            b"\x02\x1b[18~",
            "prefix+f7",
            Some(ClientShellOverlayKind::Rename),
        ),
        ("prefix+1", "", b"\x021", "", None),
        ("prefix+ctrl+b", "", b"\x02\x02", "", None),
        ("prefix+esc", "", b"\x02\x1b", "", None),
        ("", "", b"\x02a", "", None),
    ] {
        let config =
            legacy_shell_config_with(&format!("[apollo.ui]\nrename_agent_key={key:?}\n{extra}"));
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&config));
        let snap = rename_snapshot();
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snap));
        let row = shell
            .palette_rows(&Default::default())
            .into_iter()
            .find(|r| r.id == "rename_agent")
            .unwrap();
        assert_eq!(row.keys, chip, "{key} {extra}");
        if let Some(shadowed) = match key {
            "prefix+left" => Some("previous_tab"),
            "prefix+right" => Some("next_tab"),
            "prefix+f7" => Some("workspace_menu"),
            _ => None,
        } {
            let rows = shell.palette_rows(&Default::default());
            let hidden = rows.iter().find(|r| r.id == shadowed).unwrap();
            assert!(
                !hidden.keys.contains(key),
                "{shadowed} incorrectly advertises {key}"
            );
            let help = shell.config.command_help();
            assert!(
                !help
                    .iter()
                    .flat_map(|(_, lines)| lines)
                    .any(|(keys, about)| about.starts_with(hidden.label.as_str())
                        && keys.contains(key)),
                "help advertised {shadowed} as {key}"
            );
        }
        shell.handle_input_bytes(events);
        assert_eq!(
            shell.overlay.as_ref().map(ClientShellOverlay::kind),
            expected,
            "{key} {extra} {events:?}"
        );
    }
}

#[test]
fn rename_agent_requires_a_snapshot_generation_and_nonempty_boot() {
    let local = ClientEndpointId::Local;
    for missing in ["snapshot", "boot", "generation"] {
        let mut shell =
            ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
        let mut snap = rename_snapshot();
        match missing {
            "boot" => {
                snap.boot_id.clear();
                shell.set_endpoint_snapshot_for_generation(&local, 1, Box::new(snap));
            }
            "generation" => shell.set_endpoint_snapshot(&local, Box::new(snap)),
            _ => {}
        }
        let mut out = ClientShellInput::default();
        shell.open_agent_rename_for(&local, "w1:p1", &mut out);
        assert!(out.requests.is_empty() && out.actions.is_empty() && shell.overlay.is_none());
        assert!(shell.visible_endpoint_notice.is_some(), "{missing}");
    }
}

#[test]
fn tree_rename_dispatches_only_the_displayed_nonfocused_agent() {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    shell.sidebar_width = 36;
    let mut snap = rename_snapshot();
    let mut second_pane = snap.panes[0].clone();
    second_pane.pane_id = "w1:p2".into();
    second_pane.focused = false;
    snap.panes.push(second_pane);
    let mut second_agent = snap.agents[0].clone();
    second_agent.pane_id = "w1:p2".into();
    second_agent.name = Some("second-reviewer".into());
    second_agent.focused = false;
    snap.agents.push(second_agent);
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snap));
    let mut projected = surface();
    projected.panes[0].pane_id = "w1:p1".into();
    shell.set_pane_surface(projected);
    let frame = shell.compose(120, 40).unwrap();
    let (column, row) = cell_symbol_position(&frame, shell.layout(120, 40).sidebar, "second-reviewer");
    present_shell_test_frame(&mut shell, frame);
    let click = shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right), column, row, modifiers: KeyModifiers::NONE,
    })]);
    assert!(click.actions.is_empty() && click.requests.is_empty());
    let menu = show_tree(&mut shell, 120, 40);
    assert!(menu.contains("Rename agent") && menu.contains("Rename pane"));
    shell.handle_input_bytes(b"\r");
    assert!(matches!(&shell.overlay, Some(ClientShellOverlay::Rename(p)) if matches!(p.target, ClientRenameTarget::Agent(_)) && p.input.as_str()=="second-reviewer"));
    shell.handle_input_bytes(b"\x1b");
    assert_eq!(shell.focused_pane_id().as_deref(), Some("w1:p1"));
    show_tree(&mut shell, 120, 40);
    shell.handle_input_bytes(b"\x02w");
    let mut selection = String::new();
    for _ in 0..3 {
        selection = show_tree(&mut shell, 120, 40);
        if selection
            .lines()
            .any(|r| r.contains('>') && r.contains("second-reviewer"))
        {
            break;
        }
        let preview = shell.handle_input_bytes(b"\x1b[B");
        assert!(preview.actions.is_empty() && preview.requests.is_empty());
    }
    assert!(
        selection
            .lines()
            .any(|r| r.contains('>') && r.contains("second-reviewer")),
        "{selection}"
    );
    assert_eq!(shell.focused_pane_id().as_deref(), Some("w1:p1"));
    let open = shell.handle_input_bytes(b"r");
    assert!(open.actions.is_empty() && open.requests.is_empty());
    assert!(
        matches!(&shell.overlay, Some(ClientShellOverlay::Rename(p)) if matches!(p.target, ClientRenameTarget::Agent(_)) && p.input.as_str()=="second-reviewer"),
        "r must open the selected agent's editor without focusing it"
    );
    let submit = shell.handle_input_bytes(b"\x03new-reviewer\r");
    let (_, pane, name) = agent_rename(&submit).expect("one request to rename");
    assert_eq!((pane.as_str(), name.as_deref()), ("w1:p2", Some("new-reviewer")));
    assert_eq!(shell.focused_pane_id().as_deref(), Some("w1:p1"));
}
