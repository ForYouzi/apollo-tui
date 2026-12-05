use super::*;

#[test]
fn a_deliberate_search_after_retirement_can_open_the_newly_presented_row() {
    for input in ["typed", "paste", "filter", "all", "clear filter"] {
        let (mut shell, id) = state_with_remote();
        shell.config.apollo_ui = true;
        let mut local = snapshot();
        local.workspaces[0].label = "local-search-row".into();
        local.agents.push(agent(
            "local-agent",
            crate::api::schema::AgentStatus::Working,
            1,
        ));
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(local));
        shell.set_pane_surface(surface());
        let mut remote = snapshot();
        remote.boot_id = "remote-boot".into();
        remote.agents.push(agent(
            "foreign-agent",
            crate::api::schema::AgentStatus::Working,
            1,
        ));
        shell.cache_endpoint_snapshot_inactive_for_generation(&id, 7, Box::new(remote.clone()));
        shell.handle_input_bytes(b"\x02g");
        if input == "clear filter" {
            shell.handle_input_bytes(b"w");
        }
        shell.handle_input_bytes(b"\x1b[F");
        assert_eq!(
            shell.selected_navigator_target(),
            Some(ClientNavigatorTarget::Pane {
                endpoint_id: id.clone(),
                pane_id: "pane_1".into()
            })
        );
        let frame = shell.compose(106, 30).unwrap();
        present_shell_test_frame(&mut shell, frame);
        shell.cache_endpoint_snapshot_inactive_for_generation(&id, 8, Box::new(remote));
        let frame = shell.compose(106, 30).unwrap();
        present_shell_test_frame(&mut shell, frame);
        assert!(shell.handle_input_bytes(b"\r").actions.is_empty());
        match input {
            "typed" => {
                shell.handle_input_bytes(b"/local-search-row");
            }
            "paste" => {
                shell.handle_input_bytes(b"/");
                assert!(shell.insert_overlay_text("local-search-row"));
            }
            "filter" => {
                shell.handle_input_bytes(b"w");
            }
            "all" => {
                shell.handle_input_bytes(b"a");
            }
            "clear filter" => {
                shell.handle_input_bytes(b"\x7f");
            }
            _ => unreachable!(),
        }
        let local_row = ClientNavigatorTarget::Pane {
            endpoint_id: ClientEndpointId::Local,
            pane_id: "pane_1".into(),
        };
        assert_eq!(
            shell.selected_navigator_target(),
            Some(local_row),
            "{input}: expected the independently chosen local pane"
        );
        assert!(shell.handle_input_bytes(b"\r").actions.is_empty());
        let frame = shell.compose(106, 30).unwrap();
        present_shell_test_frame(&mut shell, frame);
        let outcome = shell.handle_input_bytes(b"\r");
        assert!(
            matches!(outcome.actions.as_slice(), [ClientShellAction::ActivateEndpoint { endpoint_id:ClientEndpointId::Local, target: Some(ClientEndpointFocusTarget::Pane(pane_id)), expected: Some(stamp) }] if pane_id == "pane_1" && stamp.generation == 1),
            "{input}: displayed local selection should focus once: {:?}",
            outcome.actions
        );
    }
}
