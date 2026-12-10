use super::*;

fn copying(apollo: bool) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config_for(
        &legacy_shell_config(),
        apollo,
    ));
    state.set_snapshot(Box::new(snapshot()));
    let mut pane = surface();
    pane.panes[0].content_revision = 8;
    pane.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 2,
        max_offset_from_bottom: 20,
        viewport_rows: 2,
    });
    state.set_pane_surface(pane);
    state.compose(106, 20).unwrap();
    assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
    state.compose(106, 20).unwrap();
    state
}

fn press_open(state: &mut ClientShellState) -> String {
    let out = state.handle_input_bytes(b"o");
    assert!(out.requests.is_empty());
    let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
        panic!("expected one explicit link request: {:?}", out.actions)
    };
    assert!(
        matches!(&request.method, crate::api::schema::Method::PaneLinkActivate(p) if p.viewport_row == 1 && p.col == 1 && p.pane_id == "pane_1" && p.content_revision == Some(8) && p.offset_from_bottom == Some(2))
    );
    request.id.clone()
}

fn reply(
    state: &mut ClientShellState,
    id: &str,
    url: Option<&str>,
    handled: bool,
) -> Vec<ClientShellAction> {
    state
        .handle_endpoint_result(
            "boot-1",
            id,
            Ok(crate::api::schema::ResponseResult::PaneLinkActivated {
                url: url.map(str::to_owned),
                handled,
            }),
        )
        .1
}

#[test]
fn keyboard_link_opens_only_an_explicit_unclaimed_web_target() {
    for (url, handled, open) in [
        (Some("https://example.test/one"), false, true),
        (Some("http://example.test/two"), false, true),
        (Some("https://example.test/plugin"), true, false),
        (Some("file:///tmp/test"), false, false),
        (Some("custom://target"), false, false),
        (Some("https://example.test/one\ntwo"), false, false),
        (None, false, false),
    ] {
        let mut state = copying(true);
        let id = press_open(&mut state);
        assert!(
            state.handle_input_bytes(b"o").actions.is_empty(),
            "duplicate in flight"
        );
        let actions = reply(&mut state, &id, url, handled);
        if open {
            assert!(
                matches!(actions.as_slice(), [ClientShellAction::OpenSafeWebUrl(value)] if Some(value.as_str())==url)
            );
        } else {
            assert!(actions.is_empty());
        }
        if url.is_none() {
            assert!(state.endpoint_error.is_some() || state.visible_endpoint_notice.is_some());
        }
        assert!(!state.url_click_consumes_until_up);
        assert_eq!(state.mode, ClientShellMode::Copy);
    }
}

#[test]
fn keyboard_link_refuses_stale_replies_and_hidden_or_unsettled_cells() {
    for change in [
        "cursor",
        "covered",
        "revision",
        "generation",
        "exit",
        "scroll",
        "focus",
        "modal",
        "old-session",
        "future-surface",
    ] {
        let mut state = copying(true);
        let id = press_open(&mut state);
        match change {
            "cursor" => state.copy_mode.as_mut().unwrap().cursor.col = 0,
            "covered" => state.hits.link_covered.push(state.hits.panes[0].inner_rect),
            "revision" => state.pane_surface.as_mut().unwrap().panes[0].content_revision += 2,
            "generation" => state.active_snapshot_generation = Some(8),
            "exit" => {
                state.handle_input_bytes(b"q");
            }
            "scroll" => {
                state.pane_scroll_targets.insert("pane_1".into(), 1);
            }
            "focus" => state.outer_focused = Some(false),
            "modal" => state.toggle_global_menu(),
            "old-session" => state.copy_session_generation += 1,
            "future-surface" => state.pending_pane_surface = state.pane_surface.clone(),
            _ => unreachable!(),
        }
        assert!(
            reply(&mut state, &id, Some("https://example.test"), false).is_empty(),
            "{change}"
        );
    }
    let mut covered = copying(true);
    covered
        .hits
        .link_covered
        .push(covered.hits.panes[0].inner_rect);
    assert!(covered.handle_input_bytes(b"o").actions.is_empty());
    let mut outside = copying(true);
    outside.copy_mode.as_mut().unwrap().cursor.row = 0;
    assert!(outside.handle_input_bytes(b"o").actions.is_empty());
}

#[test]
fn keyboard_link_does_not_take_stock_or_search_input_or_key_repeats() {
    let mut stock = copying(false);
    assert!(stock.handle_input_bytes(b"o").actions.is_empty());
    assert!(!frame_rows(&stock.compose(160, 30).unwrap())
        .iter()
        .any(|r| r.contains("o open link")));
    let mut limited = copying(true);
    assert!(frame_rows(&limited.compose(160, 30).unwrap())
        .iter()
        .any(|r| r.contains("o open link")));
    limited.set_endpoint_methods(Some(vec![]));
    assert!(limited.handle_input_bytes(b"o").actions.is_empty());
    assert!(limited.visible_endpoint_notice.is_some());
    let mut state = copying(true);
    let repeat = crate::input::TerminalKey::new(KeyCode::Char('o'), KeyModifiers::empty())
        .with_kind(crossterm::event::KeyEventKind::Repeat);
    let mut outcome = ClientShellInput::default();
    state.route_copy_mode_key(&repeat, &mut outcome);
    assert!(outcome.actions.is_empty());
    state.handle_input_bytes(b"/");
    let typed = state.handle_input_bytes(b"o");
    assert!(typed.actions.is_empty());
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .unwrap()
            .search_prompt
            .as_ref()
            .unwrap()
            .query
            .as_str(),
        "o"
    );
}

#[test]
fn keyboard_link_plain_vt_repeat_after_reply_activates_only_once_until_rearmed() {
    // Legacy VT has no release event: an autorepeat is another ordinary `o` byte.
    for plugin_handled in [false, true] {
        let mut state = copying(true);
        let id = press_open(&mut state);
        let actions = reply(
            &mut state,
            &id,
            Some("https://example.test/one"),
            plugin_handled,
        );
        assert_eq!(actions.len(), usize::from(!plugin_handled));
        for _ in 0..3 {
            assert!(
                state.handle_input_bytes(b"o").actions.is_empty(),
                "plain repeat reactivated the link after the reply"
            );
        }
        state.handle_input_bytes(b"hl");
        let next = press_open(&mut state);
        assert_ne!(id, next);
        reply(
            &mut state,
            &next,
            Some("https://example.test/one"),
            plugin_handled,
        );
        let quit = state.handle_input_bytes(b"q");
        let [ClientShellAction::Endpoint { request, .. }] = quit.actions.as_slice() else {
            panic!("expected a viewport restore")
        };
        state.handle_endpoint_result("boot-1", &request.id, Ok(pane_scroll_result(2, 20, 2)));
        let mut frame = state.pane_surface.clone().unwrap();
        frame.surface_revision += 1;
        state.set_pane_surface(frame);
        state.compose(106, 20).unwrap();
        assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
        state.compose(106, 20).unwrap();
        assert_ne!(next, press_open(&mut state));
    }
}

#[test]
fn keyboard_link_retries_after_scroll_settles_without_moving_cursor() {
    let mut state = copying(true);
    state.pane_scroll_in_flight.insert("pane_1".into(), 1);
    assert!(state.handle_input_bytes(b"o").actions.is_empty());
    state.complete_pane_scroll(
        "pane_1".into(),
        1,
        Ok(pane_scroll_result(2, 20, 2)),
        &mut ClientShellInput::default(),
    );
    press_open(&mut state);
}

#[test]
fn keyboard_link_retries_after_stale_or_no_link_reply_without_moving_cursor() {
    for result in ["stale-frame", "no-link", "endpoint-error"] {
        let mut state = copying(true);
        let id = press_open(&mut state);
        match result {
            "stale-frame" => {
                let mut frame = state.pane_surface.clone().unwrap();
                frame.surface_revision += 1;
                frame.panes[0].content_revision += 2;
                state.set_pane_surface(frame);
                assert!(reply(&mut state, &id, Some("https://example.test/old"), false).is_empty());
                state.compose(106, 20).unwrap();
            }
            "no-link" => assert!(reply(&mut state, &id, None, false).is_empty()),
            _ => assert!(state
                .handle_endpoint_result(
                    "boot-1",
                    &id,
                    Err(ClientShellEndpointError {
                        code: Some("stale_content".into()),
                        message: "content changed".into()
                    })
                )
                .1
                .is_empty()),
        }
        let retry = state.handle_input_bytes(b"o");
        assert!(
            matches!(retry.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }] if matches!(&request.method, crate::api::schema::Method::PaneLinkActivate(p) if p.viewport_row == 1 && p.col == 1)),
            "{result} must be retryable without another key"
        );
    }
}

#[test]
fn palette_copy_link_uses_original_copy_cell_and_real_link_result() {
    for change in ["unchanged", "cursor"] {
        let mut state = copying(true);
        let pane = state.pane_surface.as_ref().unwrap().clone();
        state.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            7,
            Box::new(snapshot()),
        );
        state.set_pane_surface(pane);
        let frame = state.compose(106, 20).unwrap();
        present_shell_test_frame(&mut state, frame);
        state.handle_input_bytes(b"\x02popen cursor link");
        let frame = state.compose(106, 20).unwrap();
        present_shell_test_frame(&mut state, frame);
        if change == "cursor" {
            state.copy_mode.as_mut().unwrap().cursor.col = 0;
        }
        let out = state.handle_input_bytes(b"\r");
        if change == "cursor" {
            assert!(out.actions.is_empty());
            continue;
        }
        let [ClientShellAction::Endpoint {
            request,
            expected_generation: Some(7),
            ..
        }] = out.actions.as_slice()
        else {
            panic!("missing copy link request: {:?}", out.actions)
        };
        assert!(
            matches!(&request.method,crate::api::schema::Method::PaneLinkActivate(p) if p.viewport_row==1 && p.col==1 && p.content_revision==Some(8))
        );
        assert!(matches!(
            reply(
                &mut state,
                &request.id,
                Some("https://example.test/one"),
                false
            )
            .as_slice(),
            [ClientShellAction::OpenSafeWebUrl(_)]
        ));
        assert_eq!(state.mode, ClientShellMode::Copy);
    }
}
