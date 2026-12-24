use super::*;
use crate::client::state::ClientState;

use crate::client::{
    endpoint::{
        EndpointActivationIntent, EndpointCatalog, EndpointNegotiation, EndpointRegistry,
        EndpointTransport,
    },
    endpoint_commands::EndpointCommands,
    shell_runtime::{
        begin_endpoint_activation, dispatch_client_shell_actions, select_endpoint_for_activation,
    },
    ClientLoopEvent,
};
use std::sync::{Arc, Mutex};
pub(super) struct Capture(pub(super) Arc<Mutex<Vec<ClientMessage>>>);
impl EndpointTransport for Capture {
    fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
        self.0.lock().unwrap().push(message.clone());
        Ok(())
    }
}
pub(super) fn negotiation() -> EndpointNegotiation {
    EndpointNegotiation::new(
        vec!["client_shell.surface.set".into(), "pane.focus".into()],
        vec![
            crate::protocol::endpoint::SURFACE_INTEREST_CAPABILITY.into(),
            crate::protocol::endpoint::PRESENTATION_EFFECTS_FENCE_CAPABILITY.into(),
        ],
    )
}

fn present(client: &mut ClientState, cols: u16) {
    let frame = client.shell.as_mut().unwrap().compose(cols, 30).unwrap();
    assert!(client.try_present_frame_to(&mut Vec::new(), frame));
}

fn two_panes(apollo: bool) -> ClientState {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config_for(
        &legacy_shell_config(),
        apollo,
    ));
    let mut projected = snapshot();
    let mut second = projected.panes[0].clone();
    second.pane_id = "pane_2".into();
    second.focused = false;
    projected.panes.push(second);
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(projected));
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02g");
    let mut client = ClientState::test_new();
    client.shell = Some(shell);
    present(&mut client, 106);
    client
}

fn no_intent(outcome: ClientShellInput) {
    assert!(
        outcome.actions.is_empty() && outcome.requests.is_empty(),
        "{:?}",
        outcome.actions
    );
}

fn pane_focus(outcome: ClientShellInput, expected: &str) {
    assert!(
        matches!(outcome.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, crate::api::schema::Method::PaneFocus(pane) if pane.pane_id == expected)),
        "{:?}",
        outcome.actions
    );
}

#[test]
fn batched_enter_waits_for_the_displayed_pane_only_in_apollo() {
    for apollo in [false, true] {
        let mut client = two_panes(apollo);
        let outcome = client
            .shell
            .as_mut()
            .unwrap()
            .handle_input_bytes(b"\x1b[B\r");
        if !apollo {
            pane_focus(outcome, "pane_2");
            continue;
        }
        assert!(outcome.repaint);
        no_intent(outcome);
        assert!(matches!(
            client.shell.as_ref().unwrap().overlay,
            Some(ClientShellOverlay::Navigator(_))
        ));
        present(&mut client, 106);
        pane_focus(
            client.shell.as_mut().unwrap().handle_input_bytes(b"\r"),
            "pane_2",
        );
    }
}

#[test]
fn inactive_pane_requires_the_original_connection_until_reselected() {
    for replacement in ["revision", "boot", "connection"] {
        let (mut shell, id) = state_with_remote();
        shell.config.apollo_ui = true;
        let mut remote = snapshot();
        remote.boot_id = "first-boot".into();
        shell.cache_endpoint_snapshot_inactive_for_generation(&id, 7, Box::new(remote.clone()));
        shell.handle_input_bytes(b"\x02g\x1b[F");
        let mut client = ClientState::test_new();
        client.shell = Some(shell);
        present(&mut client, 106);
        remote.revision += 1;
        if replacement == "boot" {
            remote.boot_id = "replacement-boot".into();
        }
        let generation = if replacement == "revision" { 7 } else { 8 };
        client
            .shell
            .as_mut()
            .unwrap()
            .cache_endpoint_snapshot_inactive_for_generation(&id, generation, Box::new(remote));
        if replacement != "revision" {
            no_intent(client.shell.as_mut().unwrap().handle_input_bytes(b"\r"));
            present(&mut client, 106);
            no_intent(client.shell.as_mut().unwrap().handle_input_bytes(b"\r"));
            client
                .shell
                .as_mut()
                .unwrap()
                .handle_input_bytes(b"\x1b[A\x1b[B");
            present(&mut client, 106);
        }
        let shell = client.shell.as_mut().unwrap();
        assert_eq!(shell.active_endpoint_id, ClientEndpointId::Local);
        let outcome = shell.handle_input_bytes(b"\r");
        assert!(
            matches!(outcome.actions.as_slice(), [ClientShellAction::ActivateEndpoint { endpoint_id, target: Some(_), .. }] if endpoint_id == &id),
            "{replacement}: {:?}",
            outcome.actions
        );
    }
}

#[test]
fn enter_needs_a_full_current_navigator_presentation() {
    struct FailedFlush;
    impl std::io::Write for FailedFlush {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("test flush"))
        }
    }
    for event in [
        "frozen",
        "pane patch",
        "reopen",
        "filter",
        "resize",
        "failed flush",
    ] {
        let mut client = two_panes(true);
        let shell = client.shell.as_mut().unwrap();
        match event {
            "frozen" => {
                let frame = shell.compose(106, 30).unwrap();
                client.freeze_presentation();
                client.present_frozen_chrome(frame);
                client.unfreeze_presentation();
            }
            "pane patch" => {
                shell.handle_input_bytes(b"\x1b[B");
                let _unpresented = shell.compose(106, 30).unwrap();
                assert!(
                    matches!(shell.hits.navigator_selected_row.and_then(|i|shell.hits.navigator_rows.get(i)), Some((_, ClientNavigatorTarget::Pane { pane_id, .. })) if pane_id == "pane_2")
                );
                let patch = crate::client::shell::ClientComposedSurfacePatch {
                    rows: vec![],
                    cursor: None,
                };
                assert!(client
                    .present_surface_patch_to(&mut Vec::new(), patch)
                    .unwrap());
            }
            "reopen" => {
                shell.handle_input_bytes(b"\x1b");
                shell.handle_input_bytes(b"\x02g");
            }
            "filter" => {
                shell.handle_input_bytes(b"/pane_1");
            }
            "resize" => {
                client.reported_size = (100, 30);
                assert!(shell.navigator_frame.presented());
                shell.invalidate_pane_surface();
                assert!(!shell.navigator_frame.presented());
            }
            "failed flush" => {
                let frame = shell.compose(106, 30).unwrap();
                assert!(!client.try_present_frame_to(&mut FailedFlush, frame));
            }
            _ => unreachable!(),
        }
        let shell = client.shell.as_mut().unwrap();
        let outcome = shell.handle_input_bytes(b"\r");
        assert!(
            outcome.actions.is_empty() && outcome.requests.is_empty(),
            "{event} must not authorize {:?}",
            outcome.actions
        );
        if event == "resize" {
            shell.set_pane_surface(surface());
        }
        present(&mut client, if event == "resize" { 100 } else { 106 });
        pane_focus(
            client.shell.as_mut().unwrap().handle_input_bytes(b"\r"),
            if event == "pane patch" {
                "pane_2"
            } else {
                "pane_1"
            },
        );
    }
}

#[test]
fn mouse_uses_presented_coordinates_but_not_an_unpainted_hover_selection() {
    let mut client = two_panes(true);
    let second = |client: &ClientState| {
        client
            .shell
            .as_ref()
            .unwrap()
            .hits
            .navigator_rows
            .iter()
            .find_map(|(rect, target)| {
                matches!(target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_2")
                    .then_some(*rect)
            })
            .unwrap()
    };
    let mouse = |kind, r: Rect| {
        RawInputEvent::Mouse(MouseEvent {
            kind,
            column: r.x + 2,
            row: r.y,
            modifiers: KeyModifiers::NONE,
        })
    };
    let rect = second(&client);
    let hover_enter = client.shell.as_mut().unwrap().handle_raw_events(vec![
        mouse(MouseEventKind::Moved, rect),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )),
    ]);
    no_intent(hover_enter);
    no_intent(client.shell.as_mut().unwrap().handle_input_bytes(b"\x1b[A"));
    let frame = client.shell.as_mut().unwrap().compose(92, 30).unwrap();
    let new_rect = second(&client);
    no_intent(client.shell.as_mut().unwrap().handle_raw_events(vec![mouse(
        MouseEventKind::Down(MouseButton::Left),
        new_rect,
    )]));
    assert!(client.try_present_frame_to(&mut Vec::new(), frame));
    pane_focus(
        client.shell.as_mut().unwrap().handle_raw_events(vec![mouse(
            MouseEventKind::Down(MouseButton::Left),
            new_rect,
        )]),
        "pane_2",
    );
}

#[test]
fn navigator_does_not_upgrade_a_presented_unsupported_target_without_a_repaint() {
    let mut client = two_panes(true);
    client
        .shell
        .as_mut()
        .unwrap()
        .set_endpoint_methods(Some(vec![]));
    present(&mut client, 106);
    no_intent(client.shell.as_mut().unwrap().handle_input_bytes(b"\r"));
    client
        .shell
        .as_mut()
        .unwrap()
        .set_endpoint_methods(Some(vec!["pane.focus".into()]));
    let shell = client.shell.as_mut().unwrap();
    let r = shell
        .hits
        .navigator_rows
        .iter()
        .find_map(|(rect, row)| {
            matches!(row, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_1")
                .then_some(*rect)
        })
        .unwrap();
    let click = || {
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: r.x + 2,
            row: r.y,
            modifiers: KeyModifiers::NONE,
        })
    };
    no_intent(shell.handle_raw_events(vec![click()]));
    no_intent(shell.handle_input_bytes(b"\r"));
    present(&mut client, 106);
    pane_focus(
        client
            .shell
            .as_mut()
            .unwrap()
            .handle_raw_events(vec![click()]),
        "pane_1",
    );
}

#[test]
fn navigator_activation_revalidates_its_presented_lease_before_source_off() {
    for change in [
        "revision",
        "registry reconnect",
        "cached reboot",
        "pane removed",
        "unsupported",
    ] {
        let (mut shell, id) = state_with_remote();
        shell.config.apollo_ui = true;
        let mut remote = snapshot();
        remote.boot_id = "server-a".into();
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            1,
            Box::new(snapshot()),
        );
        shell.set_pane_surface(surface());
        shell.cache_endpoint_snapshot_inactive_for_generation(&id, 7, Box::new(remote.clone()));
        shell.handle_input_bytes(b"\x02g\x1b[F");
        let mut client = ClientState::test_new();
        client.shell = Some(shell);
        present(&mut client, 106);
        let actions = client
            .shell
            .as_mut()
            .unwrap()
            .handle_input_bytes(b"\r")
            .actions;
        let loc = Arc::new(Mutex::new(Vec::new()));
        let rem = Arc::new(Mutex::new(Vec::new()));
        let mut endpoints = EndpointRegistry::new(Capture(loc.clone()), 1, negotiation());
        endpoints.insert(id.clone(), Capture(rem.clone()), 7, negotiation(), false);
        let mut commands = EndpointCommands::default();
        let mut scheduled = None;
        dispatch_client_shell_actions(
            actions,
            &mut commands,
            &mut endpoints,
            client.shell.as_mut(),
            &mut vec![],
            &mut scheduled,
        )
        .unwrap();
        let Some(ClientLoopEvent::ActivateEndpoint {
            endpoint_id,
            target,
            expected,
            force,
        }) = scheduled.take()
        else {
            panic!("missing scheduled focus")
        };
        assert_eq!(
            expected
                .as_ref()
                .map(|s| (s.generation, s.boot_id.as_str())),
            Some((7, "server-a"))
        );
        remote.revision += 1;
        match change {
            "registry reconnect" => {
                endpoints.insert(id.clone(), Capture(rem.clone()), 8, negotiation(), false)
            }
            "cached reboot" => remote.boot_id = "server-b".into(),
            "pane removed" => remote.panes.clear(),
            "unsupported" => client
                .shell
                .as_mut()
                .unwrap()
                .set_endpoint_methods_for(&id, Some(vec![])),
            _ => {}
        }
        client
            .shell
            .as_mut()
            .unwrap()
            .cache_endpoint_snapshot_inactive_for_generation(&id, 7, Box::new(remote));
        let mut catalog = EndpointCatalog::default();
        catalog.ssh.push(remote_profile());
        let dir = std::env::temp_dir().join(format!(
            "apollo-nav-selection-{}-{}",
            std::process::id(),
            crate::client::endpoint::ProfileId::generate()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("selection.json");
        let intent = EndpointActivationIntent {
            endpoint_id,
            target,
            expected,
        };
        let allowed = select_endpoint_for_activation(
            &mut client,
            &endpoints,
            None,
            &mut catalog,
            &path,
            &intent,
        );
        assert_eq!(allowed, change == "revision", "{change}");
        if allowed {
            assert_eq!(
                catalog.selected_profile.as_ref(),
                Some(&remote_profile().id)
            );
            let selection: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(selection["selected_profile"], remote_profile().id.as_str());
            std::fs::remove_file(&path).unwrap();
        } else {
            assert!(
                catalog.selected_profile.is_none() && !path.exists(),
                "{change} persisted"
            );
            assert!(client
                .shell
                .as_ref()
                .unwrap()
                .visible_endpoint_notice
                .as_ref()
                .is_some_and(|notice| notice.body.contains("Reopen the navigator")));
        }
        std::fs::remove_dir(dir).unwrap();
        let mut pending = None;
        let mut serial = 0;
        begin_endpoint_activation(
            &mut client,
            &mut endpoints,
            &mut commands,
            &mut pending,
            &mut serial,
            intent.endpoint_id,
            intent.target,
            intent.expected,
            force,
            std::time::Instant::now(),
            &mut scheduled,
        )
        .unwrap();
        assert_eq!(endpoints.active_id(), &ClientEndpointId::Local);
        assert!(rem.lock().unwrap().is_empty());
        if change == "revision" {
            assert!(pending
                .as_ref()
                .is_some_and(|handoff| handoff.navigator_scoped));
            assert_eq!(serial, 1);
            assert!(!loc.lock().unwrap().is_empty());
        } else {
            assert!(
                pending.is_none() && serial == 0 && loc.lock().unwrap().is_empty(),
                "{change}"
            );
            assert!(endpoints.active_surface_available() && !client.presentation_frozen);
        }
    }
}

#[test]
fn a_disabled_machine_header_does_not_silently_become_an_activation() {
    let (mut shell, id) = state_with_remote();
    shell.config.apollo_ui = true;
    shell.set_endpoint_snapshot_for_generation(&id, 7, Box::new(snapshot()));
    shell.set_endpoint_status(&id, ClientEndpointStatus::Reconnecting);
    shell.open_navigator_overlay();
    let Some(ClientShellOverlay::Navigator(n)) = shell.overlay.as_mut() else {
        panic!("expected navigator")
    };
    n.selected = Some(ClientNavigatorTarget::Machine {
        endpoint_id: id.clone(),
    });
    let mut client = ClientState::test_new();
    client.shell = Some(shell);
    present(&mut client, 106);
    let shell = client.shell.as_mut().unwrap();
    no_intent(shell.handle_input_bytes(b"\r"));
    assert_eq!(shell.take_machine_retries(), vec![id.clone()]);
    shell.set_endpoint_status(&id, ClientEndpointStatus::Online);
    no_intent(shell.handle_input_bytes(b"\r"));
    present(&mut client, 106);
    let selected = client.shell.as_mut().unwrap().handle_input_bytes(b"\r");
    assert!(
        matches!(selected.actions.as_slice(), [ClientShellAction::ActivateEndpoint { endpoint_id, target:None, expected:Some(_) }] if endpoint_id == &id)
    );
}

#[test]
fn a_presented_offline_pane_needs_online_reselection_before_keyboard_or_mouse_focus() {
    let (mut shell, id) = state_with_remote();
    shell.config.apollo_ui = true;
    shell.cache_endpoint_snapshot_inactive_for_generation(&id, 7, Box::new(snapshot()));
    shell.set_endpoint_status(&id, ClientEndpointStatus::Reconnecting);
    shell.handle_input_bytes(b"\x02g\x1b[F");
    let mut client = ClientState::test_new();
    client.shell = Some(shell);
    present(&mut client, 106);
    let shell = client.shell.as_mut().unwrap();
    let rect = shell
        .hits
        .navigator_rows
        .iter()
        .find_map(|(r, t)| {
            matches!(t,ClientNavigatorTarget::Pane {endpoint_id,..} if endpoint_id == &id)
                .then_some(*r)
        })
        .unwrap();
    let click = || {
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x + 2,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        })
    };
    no_intent(shell.handle_input_bytes(b"\r"));
    assert!(shell.take_machine_retries().is_empty());
    shell.set_endpoint_status(&id, ClientEndpointStatus::Online);
    no_intent(shell.handle_raw_events(vec![click()]));
    no_intent(shell.handle_input_bytes(b"\r"));
    present(&mut client, 106);
    let shell = client.shell.as_mut().unwrap();
    no_intent(shell.handle_input_bytes(b"\r"));
    shell.set_endpoint_status(&id, ClientEndpointStatus::Online);
    let valid = shell.handle_raw_events(vec![click()]);
    assert!(
        matches!(valid.actions.as_slice(), [ClientShellAction::ActivateEndpoint{endpoint_id,target:Some(ClientEndpointFocusTarget::Pane(pane_id)),expected:Some(s)}] if endpoint_id==&id && pane_id=="pane_1" && s.generation==7)
    );
}

#[test]
fn local_navigator_request_is_not_recaptured_by_a_replacement_connection() {
    for change in [
        "unrelated revision",
        "replacement connection",
        "replacement boot",
    ] {
        let delivered = change == "unrelated revision";
        let generation = if change == "replacement connection" {
            2
        } else {
            1
        };
        let mut client = two_panes(true);
        let shell = client.shell.as_mut().unwrap();
        let actions = shell.handle_input_bytes(b"\r").actions;
        let [ClientShellAction::Endpoint {
            expected_generation: Some(1),
            boot_id,
            request,
            ..
        }] = actions.as_slice()
        else {
            panic!("expected one qualified local focus")
        };
        assert_eq!(boot_id, "boot-1");
        let id = request.id.clone();
        assert!(shell.pending_requests.contains_key(&id));
        let mut next = shell.snapshot.as_deref().unwrap().clone();
        next.revision += 1;
        if change == "replacement boot" {
            next.boot_id = "new-local".into();
        }
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            generation,
            Box::new(next),
        );
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut endpoints = EndpointRegistry::new(Capture(sent.clone()), generation, negotiation());
        let mut lane = EndpointCommands::default();
        dispatch_client_shell_actions(
            actions,
            &mut lane,
            &mut endpoints,
            Some(shell),
            &mut Vec::new(),
            &mut None,
        )
        .unwrap();
        assert!(lane
            .send_next(&ClientEndpointId::Local, &mut endpoints, None)
            .is_empty());
        assert_eq!(shell.pending_requests.contains_key(&id), delivered);
        let sent = sent.lock().unwrap().clone();
        if delivered {
            let [ClientMessage::ClientShellEndpointRequest { boot_id, request }] = sent.as_slice()
            else {
                panic!("one actual write expected: {sent:?}")
            };
            let request: crate::api::schema::Request = serde_json::from_str(request).unwrap();
            assert_eq!(boot_id, "boot-1");
            assert_eq!(request.id, id);
            assert!(
                matches!(request.method,crate::api::schema::Method::PaneFocus(p) if p.pane_id=="pane_1")
            );
        } else {
            assert!(sent.is_empty());
            assert!(shell.visible_endpoint_notice.is_some(), "{change}");
        }
    }
}

#[test]
fn active_navigator_selection_survives_reorder_but_not_removed_or_restarted_rows() {
    for change in [
        "unrelated revision",
        "reorder",
        "deletion",
        "new generation",
        "new boot",
    ] {
        let mut client = two_panes(true);
        let shell = client.shell.as_mut().unwrap();
        shell.handle_input_bytes(b"\x1b[B");
        present(&mut client, 106);
        let shell = client.shell.as_mut().unwrap();
        let mut updated = shell.snapshot.as_deref().unwrap().clone();
        updated.revision += 1;
        match change {
            "reorder" => updated.panes.reverse(),
            "deletion" => updated.panes.retain(|p| p.pane_id != "pane_2"),
            "new boot" => updated.boot_id = "next-server".into(),
            _ => {}
        }
        let current_boot = updated.boot_id.clone();
        let revision = updated.revision;
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            if change == "new generation" { 2 } else { 1 },
            Box::new(updated),
        );
        let mut frame = surface();
        frame.boot_id = current_boot;
        frame.projection_revision = revision;
        frame.surface_revision += 1;
        shell.set_pane_surface(frame);
        let before_present = shell.handle_input_bytes(b"\r");
        assert!(
            before_present.actions.is_empty(),
            "{change}: {:?}",
            before_present.actions
        );
        present(&mut client, 106);
        let shell = client.shell.as_mut().unwrap();
        if change == "new boot" {
            assert!(!matches!(
                shell.overlay,
                Some(ClientShellOverlay::Navigator(_))
            ));
            continue;
        }
        let outcome = shell.handle_input_bytes(b"\r");
        if matches!(change, "unrelated revision" | "reorder") {
            pane_focus(outcome, "pane_2");
        } else {
            no_intent(outcome);
            assert!(matches!(
                shell.overlay,
                Some(ClientShellOverlay::Navigator(_))
            ));
        }
    }
}

#[test]
fn navigator_catalog_removal_or_retirement_cannot_rebind_the_selected_pane() {
    for retire in [false, true] {
        let (mut shell, id) = state_with_remote();
        shell.config.apollo_ui = true;
        let remote = snapshot();
        shell.cache_endpoint_snapshot_inactive_for_generation(&id, 7, Box::new(remote.clone()));
        shell.handle_input_bytes(b"\x02g\x1b[F");
        let mut client = ClientState::test_new();
        client.shell = Some(shell);
        present(&mut client, 106);
        let shell = client.shell.as_mut().unwrap();
        if retire {
            shell.retire_endpoint(&id);
        } else {
            shell.set_endpoint_catalog(&[]);
        }
        no_intent(shell.handle_input_bytes(b"\r"));
        shell.set_endpoint_catalog(&[remote_profile()]);
        shell.set_endpoint_status(&id, ClientEndpointStatus::Online);
        shell.cache_endpoint_snapshot_inactive_for_generation(&id, 8, Box::new(remote));
        present(&mut client, 106);
        let shell = client.shell.as_mut().unwrap();
        no_intent(shell.handle_input_bytes(b"\r"));
        shell.handle_input_bytes(b"\x1b[A\x1b[B");
        present(&mut client, 106);
        let recovered = client.shell.as_mut().unwrap().handle_input_bytes(b"\r");
        assert!(
            matches!(recovered.actions.as_slice(),[ClientShellAction::ActivateEndpoint{endpoint_id,target:Some(ClientEndpointFocusTarget::Pane(p)),expected:Some(s)}] if endpoint_id==&id && p=="pane_1" && s.generation==8)
        );
    }
}

#[test]
fn palette_rename_revalidates_prompt_and_final_enqueue_without_retargeting() {
    for (stage, change) in [
        ("submit", "generation"),
        ("submit", "workspace"),
        ("enqueue", "workspace"),
        ("enqueue", "boot"),
        ("enqueue", "revision"),
    ] {
        let mut client = two_panes(true);
        let shell = client.shell.as_mut().unwrap();
        shell.overlay = None;
        shell.handle_input_bytes(b"\x02pWoRkSpAcE ReNaMe");
        present(&mut client, 106);
        let shell = client.shell.as_mut().unwrap();
        shell.handle_input_bytes(b"\r");
        assert!(matches!(shell.overlay, Some(ClientShellOverlay::Rename(_))));
        let mut next = shell.snapshot.as_deref().unwrap().clone();
        next.revision += 1;
        if change == "workspace" {
            next.workspaces.clear();
        }
        if change == "boot" {
            next.boot_id = "other".into();
        }
        let generation = if change == "generation" { 2 } else { 1 };
        if stage == "submit" {
            shell.set_endpoint_snapshot_for_generation(
                &ClientEndpointId::Local,
                generation,
                Box::new(next.clone()),
            );
        }
        let actions = shell.handle_input_bytes(b"renamed\r").actions;
        if stage == "submit" {
            assert!(actions.is_empty(), "{stage}/{change}: {actions:?}");
            continue;
        }
        assert!(
            matches!(actions.as_slice(), [ClientShellAction::Endpoint { request, .. }] if matches!(&request.method, crate::api::schema::Method::WorkspaceRename(r) if r.workspace_id == "ws_1"))
        );
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            generation,
            Box::new(next),
        );
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut endpoints = EndpointRegistry::new(Capture(sent.clone()), generation, negotiation());
        let mut lane = EndpointCommands::default();
        dispatch_client_shell_actions(
            actions,
            &mut lane,
            &mut endpoints,
            Some(shell),
            &mut Vec::new(),
            &mut None,
        )
        .unwrap();
        assert_eq!(
            sent.lock().unwrap().len(),
            usize::from(change == "revision"),
            "{stage}/{change}"
        );
    }
}

#[test]
fn palette_uses_only_flushed_visible_hits_after_query_navigation_and_resize() {
    let mut client = two_panes(true);
    let shell = client.shell.as_mut().unwrap();
    shell.overlay = None;
    shell.handle_input_bytes(b"\x02pReNaMe");
    present(&mut client, 106);
    let shell = client.shell.as_mut().unwrap();
    assert!(shell.hits.palette_rows.len() >= 3);
    shell.handle_input_bytes(b"\x0e\r");
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::CommandPalette(_))
    ));
    let frame = shell.compose(45, 12).unwrap();
    shell.handle_input_bytes(b"\r");
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::CommandPalette(_))
    ));
    assert!(client.try_present_frame_to(&mut Vec::new(), frame));
    let shell = client.shell.as_mut().unwrap();
    shell.handle_input_bytes(b"\r");
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            target: ClientRenameTarget::Tab { .. },
            ..
        }))
    ));
    shell.overlay = None;
    shell.handle_input_bytes(b"\x02prename pane");
    present(&mut client, 42);
    let shell = client.shell.as_mut().unwrap();
    let hit = shell.hits.palette_rows[0].0;
    let click = || {
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x + 1,
            row: hit.y,
            modifiers: KeyModifiers::NONE,
        })
    };
    shell.handle_input_bytes(b"x");
    shell.handle_raw_events(vec![click()]);
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::CommandPalette(_))
    ));
    shell.handle_input_bytes(b"\x7f");
    present(&mut client, 42);
    let shell = client.shell.as_mut().unwrap();
    shell.handle_raw_events(vec![click()]);
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            target: ClientRenameTarget::Pane { .. },
            ..
        }))
    ));
}

#[test]
fn palette_relative_workspace_handoff_is_qualified_by_the_destination_not_the_source() {
    let (mut shell, id) = state_with_remote();
    shell.config.apollo_ui = true;
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snapshot()));
    let mut other = snapshot();
    other.boot_id = "remote-boot".into();
    other.workspaces[0].workspace_id = "remote_ws".into();
    shell.cache_endpoint_snapshot_inactive_for_generation(&id, 9, Box::new(other));
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02pnext workspace");
    let frame = shell.compose(100, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    let out = shell.handle_input_bytes(b"\r");
    assert!(
        matches!(out.actions.as_slice(),[ClientShellAction::ActivateEndpoint{endpoint_id,target:Some(ClientEndpointFocusTarget::Workspace(w)),expected:Some(s)}] if endpoint_id==&id && w=="remote_ws" && s.boot_id=="remote-boot" && s.generation==9),
        "{:?}",
        out.actions
    );
}

#[test]
fn palette_worktree_preparation_does_not_authorize_submission_on_a_replacement_connection() {
    let mut client = two_panes(true);
    let shell = client.shell.as_mut().unwrap();
    shell.overlay = None;
    shell.handle_input_bytes(b"\x02pnew worktree");
    present(&mut client, 106);
    let shell = client.shell.as_mut().unwrap();
    let out = shell.handle_input_bytes(b"\r");
    let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
        panic!("missing worktree.list")
    };
    shell.handle_endpoint_result("boot-1", &request.id, Ok(worktree_list_result(None)));
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::WorktreeCreate(_))
    ));
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 2, Box::new(snapshot()));
    let out = shell.handle_input_bytes(b"feature\r");
    assert!(out.actions.is_empty(), "{:?}", out.actions);
}

#[test]
fn palette_enter_does_not_retarget_after_a_selected_tab_is_removed_and_repainted() {
    let mut shell =
        ClientShellState::new(ClientShellConfig::from_config_for(&legacy_shell_config(), true));
    let mut s = snapshot();
    for name in ["orchid", "cedar"] {
        let mut t = s.tabs[0].clone();
        t.label = name.into();
        t.tab_id = name.into();
        t.focused = false;
        s.tabs.push(t);
    }
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(s.clone()));
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02pswitch tab");
    let frame = shell.compose(100, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"\x0e");
    let frame = shell.compose(100, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    s.tabs.remove(1);
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(s));
    let frame = shell.compose(100, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    let out = shell.handle_input_bytes(b"\r");
    assert!(out.actions.is_empty(), "{:?}", out.actions);
    assert!(matches!(
        shell.overlay,
        Some(ClientShellOverlay::CommandPalette(_))
    ));
}

#[test]
fn palette_custom_command_rechecks_manifest_type_and_binding_at_final_enqueue() {
    for change in ["binding", "type", "unchanged"] {
        let mut shell =
            ClientShellState::new(ClientShellConfig::from_config_for(&legacy_shell_config(), true));
        let mut snap = snapshot();
        snap.commands.push(crate::protocol::ClientShellCommand {
            command_id: "cmd_same".into(),
            binding_label: "prefix+f12".into(),
            binding_labels: vec!["prefix+f12".into()],
            action: crate::protocol::ClientShellCommandAction::Shell,
            description: Some("probe command".into()),
        });
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            1,
            Box::new(snap.clone()),
        );
        shell.set_pane_surface(surface());
        shell.handle_input_bytes(b"\x02pprobe command");
        let frame = shell.compose(100, 30).unwrap();
        present_shell_test_frame(&mut shell, frame);
        let out = shell.handle_input_bytes(b"\r");
        assert_eq!(out.actions.len(), 1);
        if change == "binding" {
            snap.commands[0].binding_label = "prefix+f11".into();
            snap.commands[0].binding_labels = vec!["prefix+f11".into()];
        }
        if change == "type" {
            snap.commands[0].action = crate::protocol::ClientShellCommandAction::Pane;
        }
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snap));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut endpoints = EndpointRegistry::new(Capture(sent.clone()), 1, negotiation());
        dispatch_client_shell_actions(
            out.actions,
            &mut EndpointCommands::default(),
            &mut endpoints,
            Some(&mut shell),
            &mut vec![],
            &mut None,
        )
        .unwrap();
        let writes = sent.lock().unwrap().len();
        assert_eq!(writes, usize::from(change == "unchanged"), "{change}");
    }
}

#[test]
fn palette_indexed_activation_of_current_local_endpoint_waits_for_focus_success_for_recents() {
    let (mut shell, _) = state_with_remote();
    shell.config.apollo_ui = true;
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02pswitch workspace client-shell");
    let frame = shell.compose(100, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    let out = shell.handle_input_bytes(b"\r");
    let mut state = ClientState::test_new();
    state.shell = Some(shell);
    let sent = Arc::new(Mutex::new(Vec::new()));
    let mut endpoints = EndpointRegistry::new(Capture(sent.clone()), 1, negotiation());
    let mut lane = EndpointCommands::default();
    let mut scheduled = None;
    dispatch_client_shell_actions(
        out.actions,
        &mut lane,
        &mut endpoints,
        state.shell.as_mut(),
        &mut vec![],
        &mut scheduled,
    )
    .unwrap();
    let Some(ClientLoopEvent::ActivateEndpoint {
        endpoint_id,
        target,
        expected,
        force,
    }) = scheduled
    else {
        panic!("missing focus intent")
    };
    begin_endpoint_activation(
        &mut state,
        &mut endpoints,
        &mut lane,
        &mut None,
        &mut 1,
        endpoint_id,
        target,
        expected,
        force,
        std::time::Instant::now(),
        &mut None,
    )
    .unwrap();
    let sent = sent.lock().unwrap().clone();
    let [ClientMessage::ClientShellEndpointRequest { boot_id, request }] = sent.as_slice() else {
        panic!("missing focus write")
    };
    let request: crate::api::schema::Request = serde_json::from_str(request).unwrap();
    let shell = state.shell.as_mut().unwrap();
    shell.handle_input_bytes(b"\x02p");
    let frame = shell.compose(100, 30).unwrap();
    assert!(!frame_rows(&frame).iter().any(|r| r.contains("Recent")));
    shell.handle_endpoint_result(
        boot_id,
        &request.id,
        Ok(crate::api::schema::ResponseResult::Ok {}),
    );
    let frame = shell.compose(100, 30).unwrap();
    assert!(frame_rows(&frame)
        .iter()
        .any(|r| r.contains("Recent") && r.contains("switch workspace")));
}

#[test]
fn palette_enter_after_frozen_or_failed_flush_explains_why_it_cannot_run() {
    struct Failed;
    impl std::io::Write for Failed {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("not presented"))
        }
    }
    for frozen in [false, true] {
        let mut client = two_panes(true);
        let shell = client.shell.as_mut().unwrap();
        shell.overlay = None;
        shell.handle_input_bytes(b"\x02prename workspace");
        let frame = shell.compose(100, 30).unwrap();
        if frozen {
            client.freeze_presentation();
            client.present_frozen_chrome(frame);
            client.unfreeze_presentation();
        } else {
            assert!(!client.try_present_frame_to(&mut Failed, frame));
        }
        let shell = client.shell.as_mut().unwrap();
        let out = shell.handle_input_bytes(b"\r");
        assert!(out.actions.is_empty() && out.requests.is_empty());
        assert!(
            matches!(&shell.overlay,Some(ClientShellOverlay::CommandPalette(p)) if p.notice.is_some())
        );
    }
}

#[test]
fn rejected_palette_activation_notifies_without_capturing_input_or_sending_to_replacement() {
    let (mut shell, id) = state_with_remote();
    shell.config.apollo_ui = true;
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snapshot()));
    let mut other = snapshot();
    other.boot_id = "remote-boot".into();
    shell.cache_endpoint_snapshot_inactive_for_generation(&id, 9, Box::new(other));
    shell.set_pane_surface(surface());
    shell.handle_input_bytes(b"\x02pnext workspace");
    let frame = shell.compose(100, 30).unwrap();
    present_shell_test_frame(&mut shell, frame);
    let out = shell.handle_input_bytes(b"\r");
    let mut state = ClientState::test_new();
    state.shell = Some(shell);
    let local = Arc::new(Mutex::new(Vec::new()));
    let remote = Arc::new(Mutex::new(Vec::new()));
    let mut endpoints = EndpointRegistry::new(Capture(local.clone()), 1, negotiation());
    endpoints.insert(
        id.clone(),
        Capture(remote.clone()),
        10,
        negotiation(),
        false,
    );
    let mut lane = EndpointCommands::default();
    let mut scheduled = None;
    dispatch_client_shell_actions(
        out.actions,
        &mut lane,
        &mut endpoints,
        state.shell.as_mut(),
        &mut vec![],
        &mut scheduled,
    )
    .unwrap();
    let Some(ClientLoopEvent::ActivateEndpoint {
        endpoint_id,
        target,
        expected,
        force,
    }) = scheduled
    else {
        panic!("no activation")
    };
    begin_endpoint_activation(
        &mut state,
        &mut endpoints,
        &mut lane,
        &mut None,
        &mut 1,
        endpoint_id,
        target,
        expected,
        force,
        std::time::Instant::now(),
        &mut None,
    )
    .unwrap();
    assert!(local.lock().unwrap().is_empty() && remote.lock().unwrap().is_empty());
    let shell = state.shell.as_mut().unwrap();
    assert!(shell.overlay.is_none() && shell.visible_endpoint_notice.is_some());
    shell.handle_input_bytes(b"\x1b");
    let next = shell.handle_input_bytes(b"y");
    assert!(
        matches!(next.requests.as_slice(),[ClientMessage::ClientShellPaneInput {pane_id,..}] if pane_id=="pane_1")
    );
    assert!(next.actions.is_empty());
    assert!(shell
        .palette_recents
        .position(
            &id.storage_key(),
            "remote-boot",
            "next_workspace",
            Some("ws_1")
        )
        .is_none());
}

#[test]
fn palette_rename_prompt_recovers_when_method_is_revoked_before_submit() {
    let mut client = two_panes(true);
    let shell = client.shell.as_mut().unwrap();
    shell.overlay = None;
    shell.handle_input_bytes(b"\x02prename workspace");
    present(&mut client, 106);
    let shell = client.shell.as_mut().unwrap();
    shell.handle_input_bytes(b"\r");
    assert!(matches!(shell.overlay, Some(ClientShellOverlay::Rename(_))));
    shell.set_endpoint_methods(Some(vec!["workspace.focus".into()]));
    let out = shell.handle_input_bytes(b"renamed\r");
    no_intent(out);
    assert!(
        matches!(&shell.overlay,Some(ClientShellOverlay::CommandPalette(p)) if p.notice.is_some())
    );
}

#[test]
fn apollo_tree_queued_workspace_mutation_is_not_written_after_target_changes() {
    for key in ["r", "D"] {
        let mut shell = populated_tree_shell();
        let local = ClientEndpointId::Local;
        show_tree(&mut shell, 120, 40);
        shell.handle_input_bytes(b"\x02w");
        show_tree(&mut shell, 120, 40);
        if key == "D" {
            shell.config.confirm_close = true;
            for _ in 0..3 {
                shell.handle_input_bytes(b"\x1b[B");
                show_tree(&mut shell, 120, 40);
            }
        }
        shell.handle_input_bytes(key.as_bytes());
        let mutation = shell.handle_input_bytes(b"\r");
        assert_eq!(mutation.actions.len(), 1);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut registry = EndpointRegistry::new(Capture(sent.clone()), 1, negotiation());
        let mut lane = EndpointCommands::default();
        let first = crate::api::schema::Request {
            id: "first".into(),
            method: crate::api::schema::Method::PaneFocus(crate::api::schema::PaneTarget {
                pane_id: "pane_1".into(),
            }),
        };
        lane.enqueue(local.clone(), 1, "boot-1".into(), Box::new(first), false);
        lane.send_next(&local, &mut registry, None);
        dispatch_client_shell_actions(
            mutation.actions,
            &mut lane,
            &mut registry,
            Some(&mut shell),
            &mut Vec::new(),
            &mut None,
        )
        .unwrap();
        let mut next = shell.snapshot.clone().unwrap();
        if key == "r" {
            next.focused_workspace_id = Some("ws_2".into());
        } else {
            next.workspaces.retain(|w| w.workspace_id != "ws_2");
        }
        next.revision += 1;
        shell.set_endpoint_snapshot_for_generation(&local, 1, next);
        lane.receive_chunk(
            &local,
            1,
            "boot-1",
            "first",
            true,
            br#"{"id":"first","result":{}}"#.to_vec(),
        )
        .unwrap();
        dispatch_client_shell_actions(
            vec![],
            &mut lane,
            &mut registry,
            Some(&mut shell),
            &mut Vec::new(),
            &mut None,
        )
        .unwrap();
        let writes = sent.lock().unwrap().len();
        assert_eq!(writes, 1, "stale queued {key} reached the endpoint");
    }
}

#[test]
fn apollo_tree_source_off_ack_rechecks_target_before_first_remote_write() {
    let mut s = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let mut snap = s.snapshot.clone().unwrap();
    s.set_endpoint_snapshot_for_generation(&remote, 7, snap.clone());
    show_tree(&mut s, 120, 40);
    let r=s.hits.tree_rows.iter().find(|(_,id)|matches!(&id.target,ClientNavigatorTarget::Pane{endpoint_id,pane_id} if endpoint_id==&remote && pane_id=="alpha-child")).unwrap().0;
    let click = s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: r.x + 6,
        row: r.y,
        modifiers: KeyModifiers::NONE,
    })]);
    let Some(ClientShellAction::ActivateEndpoint {
        endpoint_id,
        target,
        expected,
    }) = click.actions.into_iter().next()
    else {
        panic!("tree activation missing")
    };
    let local = Arc::new(Mutex::new(Vec::new()));
    let writes = Arc::new(Mutex::new(Vec::new()));
    let mut registry = EndpointRegistry::new(Capture(local.clone()), 1, negotiation());
    registry.insert(
        remote.clone(),
        Capture(writes.clone()),
        7,
        negotiation(),
        false,
    );
    let mut client = ClientState::test_new();
    client.shell = Some(s);
    let mut pending = None;
    begin_endpoint_activation(
        &mut client,
        &mut registry,
        &mut EndpointCommands::default(),
        &mut pending,
        &mut 0,
        endpoint_id,
        target,
        expected,
        false,
        std::time::Instant::now(),
        &mut None,
    )
    .unwrap();
    let request_id = local
        .lock()
        .unwrap()
        .iter()
        .find_map(|m| {
            if let ClientMessage::ClientShellEndpointRequest { request, .. } = m {
                Some(
                    serde_json::from_str::<crate::api::schema::Request>(request)
                        .unwrap()
                        .id,
                )
            } else {
                None
            }
        })
        .unwrap();
    snap.agents.clear();
    snap.revision += 1;
    client
        .shell
        .as_mut()
        .unwrap()
        .cache_endpoint_snapshot_inactive_for_generation(&remote, 7, snap);
    let ack = serde_json::to_vec(&crate::api::schema::SuccessResponse {
        id: request_id.clone(),
        result: crate::api::schema::ResponseResult::ClientShellSurfaceSet {
            active: false,
            projection_revision: 1,
        },
    })
    .unwrap();
    let result = pending.as_mut().unwrap().receive_response_for_boot(
        &ClientEndpointId::Local,
        1,
        "boot-1",
        &request_id,
        &ack,
        &mut registry,
        client.shell.as_ref(),
    );
    assert!(matches!(
        result,
        crate::client::endpoint::SurfaceActivationProgress::Rejected { .. }
    ));
    let actual = writes.lock().unwrap().len();
    assert_eq!(actual, 0);
}
