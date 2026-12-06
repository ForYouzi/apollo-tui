use super::*;

#[test]
fn tree_qa_folded_machine_reports_all_projected_agents_and_highest_state() {
    for orphan in [true, false] {
        let mut s = populated_tree_shell();
        let profile = remote_profile();
        s.set_endpoint_catalog(std::slice::from_ref(&profile));
        let remote = ClientEndpointId::Ssh(profile.id);
        s.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
        let mut snap = s.snapshot.clone().unwrap();
        if orphan {
            snap.agents[1].workspace_id = "missing".into();
        }
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        show_tree(&mut s, 120, 40);
        let toggle = s
            .hits
            .machines
            .iter()
            .find(|h| h.endpoint_id.is_local())
            .unwrap()
            .collapse_toggle;
        let out = s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: toggle.x,
            row: toggle.y,
            modifiers: KeyModifiers::NONE,
        })]);
        assert!(out.actions.is_empty());
        let text = show_tree(&mut s, 120, 40);
        let r = s
            .hits
            .machines
            .iter()
            .find(|h| h.endpoint_id.is_local())
            .unwrap()
            .rect;
        let lines = text
            .lines()
            .skip(r.y as usize)
            .take(r.height as usize)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            lines.contains("2 agents") && lines.contains("blocked") && !lines.contains("2 blocked"),
            "{lines}"
        );
        assert_eq!(s.hits.workspaces.len(), 1);
        let pinned = &s.hits.workspaces[0];
        assert_eq!(pinned.workspace_id, "ws_1");
        assert!(pinned.rect.bottom() <= s.hits.workspace_body.y && s.tree.deadline.is_none());
        assert!(!s.tick_tree_age(std::time::Instant::now() + std::time::Duration::from_secs(120)));
        assert!(!s
            .hits
            .machines
            .iter()
            .find(|h| h.endpoint_id == remote)
            .unwrap()
            .status_badge
            .is_empty());
    }
}

#[derive(Clone, Copy, Debug)]
enum Change {
    WorkspaceDuplicate,
    AgentDuplicate,
    PaneDuplicate,
    TabDuplicate,
    WorkspaceMove,
    TabMove,
    AgentMove,
    PaneMove,
}
impl Change {
    fn alter(self, s: &mut ClientShellSnapshot) {
        let a = s
            .agents
            .iter()
            .position(|a| a.pane_id == "alpha-child")
            .unwrap();
        let p = s
            .panes
            .iter()
            .position(|p| p.pane_id == "alpha-child")
            .unwrap();
        match self {
            Self::WorkspaceDuplicate => s.workspaces.push(s.workspaces[0].clone()),
            Self::AgentDuplicate => {
                let mut dup = s.agents[a].clone();
                dup.workspace_id = "ws_2".into();
                s.agents.push(dup);
            }
            Self::PaneDuplicate => {
                let mut dup = s.panes[p].clone();
                dup.workspace_id = "ws_2".into();
                s.panes.push(dup);
            }
            Self::TabDuplicate => {
                let mut dup = s.tabs[0].clone();
                dup.workspace_id = "ws_2".into();
                s.tabs.push(dup);
            }
            Self::WorkspaceMove => {
                s.agents[a].workspace_id = "ws_2".into();
                s.agents[a].tab_id = "tab_2".into();
                s.panes[p].workspace_id = "ws_2".into();
                s.panes[p].tab_id = "tab_2".into();
            }
            Self::TabMove => {
                let mut t = s.tabs[0].clone();
                t.tab_id = "new-tab".into();
                s.tabs.push(t);
                s.agents[a].tab_id = "new-tab".into();
                s.panes[p].tab_id = "new-tab".into();
            }
            Self::AgentMove => s.agents[a].workspace_id = "ws_2".into(),
            Self::PaneMove => s.panes[p].tab_id = "tab_2".into(),
        }
    }
}

#[test]
fn tree_qa_old_rendered_child_cannot_follow_moved_or_ambiguous_lineage() {
    for change in [
        Change::WorkspaceMove,
        Change::TabMove,
        Change::AgentMove,
        Change::PaneMove,
        Change::AgentDuplicate,
        Change::PaneDuplicate,
        Change::TabDuplicate,
        Change::WorkspaceDuplicate,
    ] {
        for click in [false, true] {
            let mut s = populated_tree_shell();
            preview_tree(&mut s, 1);
            let rect=s.hits.tree_rows.iter().find(|(_,id)|matches!(&id.target,ClientNavigatorTarget::Pane{pane_id,..} if pane_id=="alpha-child")).unwrap().0;
            let mut next = s.snapshot.clone().unwrap();
            change.alter(&mut next);
            s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, next);
            let result = if click {
                s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: rect.x + 5,
                    row: rect.y,
                    modifiers: KeyModifiers::NONE,
                })])
            } else {
                s.handle_input_bytes(b"\r")
            };
            assert!(
                result.actions.is_empty() && result.requests.is_empty(),
                "{change:?} click={click}: {:?}",
                result.actions
            );
        }
    }
}

#[test]
fn tree_qa_ambiguous_workspace_close_cannot_fall_back_to_first_match() {
    let mut s = populated_tree_shell();
    s.config.confirm_close = false;
    preview_tree(&mut s, 2);
    let unique = s.snapshot.clone().unwrap();
    let mut ambiguous = unique.clone();
    let mut duplicate = ambiguous.workspaces[1].clone();
    duplicate.label = "impostor".into();
    ambiguous.workspaces.push(duplicate);
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, ambiguous);
    show_tree(&mut s, 120, 40);
    let o = s.handle_input_bytes(b"D");
    assert!(o.actions.is_empty() && s.visible_endpoint_notice.is_some());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, unique);
    s.handle_input_bytes(b"\x1b");
    preview_tree(&mut s, 2);
    let o = s.handle_input_bytes(b"D");
    assert!(
        matches!(o.actions.as_slice(),[ClientShellAction::Endpoint{expected_generation:Some(1),request,..}] if matches!(&request.method,crate::api::schema::Method::WorkspaceClose(w) if w.workspace_id=="ws_2"))
    );
}

#[test]
fn tree_qa_unfocused_workspace_close_rejection_never_writes_or_replaces_a_newer_prompt() {
    for code in ["confirmation_required", "stale_target"] {
        for newer in [false, true] {
            let mut s = populated_tree_shell();
            s.config.confirm_close = true;
            preview_tree(&mut s, 2);
            s.handle_input_bytes(b"D");
            let submit = s.handle_input_bytes(b"\r");
            let [ClientShellAction::Endpoint { request, .. }] = submit.actions.as_slice() else {
                panic!("qualified close missing")
            };
            assert!(
                matches!(&request.method,crate::api::schema::Method::WorkspaceClose(w) if w.workspace_id=="ws_2")
            );
            if newer {
                s.handle_input_bytes(b"\x02W");
            }
            let (repaint, follow) = s.handle_endpoint_result(
                "boot-1",
                &request.id,
                Err(ClientShellEndpointError {
                    code: Some(code.into()),
                    message: "reject original close".into(),
                }),
            );
            assert!(repaint && follow.is_empty());
            assert!(s.visible_endpoint_notice.is_some(), "silent {code}");
            if newer {
                assert!(matches!(s.overlay, Some(ClientShellOverlay::Rename(_))));
            } else {
                assert!(s.overlay.is_none());
            }
            assert_eq!(
                s.snapshot.as_ref().unwrap().focused_workspace_id.as_deref(),
                Some("ws_1")
            );
        }
    }
}

#[test]
fn tree_qa_stale_prepare_does_not_open_worktree_prompt_even_when_it_still_owns_lane() {
    for newer in [false, true] {
        let mut s = populated_tree_shell();
        preview_tree(&mut s, 2);
        let o = s.handle_input_bytes(b"G");
        let [ClientShellAction::Endpoint { request, .. }] = o.actions.as_slice() else {
            panic!("prepare")
        };
        assert!(
            matches!(&request.method,crate::api::schema::Method::WorktreeList(w) if w.workspace_id.as_deref()==Some("ws_2"))
        );
        let mut snap = s.snapshot.clone().unwrap();
        snap.focused_workspace_id = Some("ws_3".into());
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        if newer {
            s.handle_input_bytes(b"\x02?");
        } else {
            assert_eq!(
                s.command_dialog_request.as_deref(),
                Some(request.id.as_str())
            );
        }
        let (_, actions) =
            s.handle_endpoint_result("boot-1", &request.id, Ok(worktree_list_result(None)));
        assert!(actions.is_empty() && s.visible_endpoint_notice.is_some());
        if newer {
            assert!(matches!(s.overlay, Some(ClientShellOverlay::Help(_))));
        } else {
            assert!(s.overlay.is_none());
        }
    }
}

#[test]
fn tree_qa_unfocused_prompt_changed_focus_boot_or_machine_has_zero_writes() {
    use super::super::navigator_presentation::{negotiation, Capture};
    use crate::client::{
        endpoint::EndpointRegistry, endpoint_commands::EndpointCommands,
        shell_runtime::dispatch_client_shell_actions,
    };
    use std::sync::{Arc, Mutex};
    for key in ["W", "D", "N", "c"] {
        for change in ["focus", "boot", "endpoint"] {
            let mut s = populated_tree_shell();
            s.config.confirm_close = true;
            s.config.prompt_new_workspace_name = true;
            s.config.prompt_new_tab_name = true;
            let profile = remote_profile();
            let remote = ClientEndpointId::Ssh(profile.id.clone());
            s.set_endpoint_catalog(&[profile]);
            s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
            s.set_endpoint_snapshot_for_generation(&remote, 1, s.snapshot.clone().unwrap());
            preview_tree(&mut s, 2);
            assert_eq!(s.workspace_action_id().as_deref(), Some("ws_2"));
            s.handle_input_bytes(key.as_bytes());
            assert!(s.overlay.is_some(), "{key}");
            let local = ClientEndpointId::Local;
            let a = Arc::new(Mutex::new(Vec::new()));
            let b = Arc::new(Mutex::new(Vec::new()));
            let mut registry = EndpointRegistry::new(Capture(a.clone()), 1, negotiation());
            registry.insert(remote.clone(), Capture(b.clone()), 1, negotiation(), false);
            if change == "endpoint" {
                assert!(s.activate_endpoint_projection(&remote));
                registry.set_surface_active(&remote, true);
                assert!(registry.set_active(&remote));
            } else {
                let mut snap = s.snapshot.clone().unwrap();
                if change == "boot" {
                    snap.boot_id = "next".into();
                } else {
                    snap.focused_workspace_id = Some("ws_3".into());
                }
                s.set_endpoint_snapshot_for_generation(&local, 1, snap);
            }
            let submit = s.handle_input_bytes(b"\r");
            assert!(
                submit.actions.is_empty(),
                "{key} after {change}: {:?}",
                submit.actions
            );
            dispatch_client_shell_actions(
                submit.actions,
                &mut EndpointCommands::default(),
                &mut registry,
                Some(&mut s),
                &mut Vec::new(),
                &mut None,
            )
            .unwrap();
            assert!(a.lock().unwrap().is_empty() && b.lock().unwrap().is_empty());
        }
    }
}

#[test]
fn tree_qa_narrow_temporary_workspace_actions_and_pane_motion() {
    for width in [40, 64] {
        for mode in [
            SidebarCollapsedModeConfig::Hidden,
            SidebarCollapsedModeConfig::Compact,
        ] {
            for key in ["W", "D", "h", "l"] {
                let mut s = populated_tree_shell();
                s.sidebar_collapsed = true;
                s.config.sidebar_collapsed_mode = mode;
                s.config.confirm_close = true;
                show_tree(&mut s, width, 22);
                s.handle_input_bytes(b"\x02w");
                show_tree(&mut s, width, 22);
                for _ in 0..2 {
                    s.handle_input_bytes(b"\x1b[B");
                    show_tree(&mut s, width, 22);
                }
                assert_eq!(s.workspace_action_id().as_deref(), Some("ws_2"));
                let o = s.handle_input_bytes(key.as_bytes());
                assert!(o.actions.is_empty() && o.requests.is_empty());
                if key == "W" || key == "D" {
                    assert!(s.overlay.is_some());
                    let submit = s.handle_input_bytes(b"\r");
                    assert!(
                        matches!(submit.actions.as_slice(),[ClientShellAction::Endpoint{expected_generation:Some(1),request,..}] if match &request.method{crate::api::schema::Method::WorkspaceRename(w)=>w.workspace_id=="ws_2",crate::api::schema::Method::WorkspaceClose(w)=>w.workspace_id=="ws_2",_=>false})
                    );
                } else {
                    assert!(s.visible_endpoint_notice.is_some());
                    for _ in 0..2 {
                        s.handle_input_bytes(b"\x1b[A");
                        show_tree(&mut s, width, 22);
                    }
                    let focus = s.handle_input_bytes(key.as_bytes());
                    assert!(
                        matches!(focus.actions.as_slice(),[ClientShellAction::Endpoint{expected_generation:Some(1),request,..}] if matches!(&request.method,crate::api::schema::Method::PaneFocusDirection(p) if p.pane_id.as_deref()==Some("pane_1")))
                    );
                }
                assert!(s.sidebar_collapsed);
            }
        }
    }
}

#[test]
fn tree_qa_final_command_lane_checks_uniqueness_and_presented_parent() {
    use super::super::navigator_presentation::{negotiation, Capture};
    use crate::api::schema::{Method, PaneTarget, Request};
    use crate::client::{
        endpoint::EndpointRegistry, endpoint_commands::EndpointCommands,
        shell_runtime::dispatch_client_shell_actions,
    };
    use std::sync::{Arc, Mutex};
    for change in [
        Change::WorkspaceDuplicate,
        Change::PaneDuplicate,
        Change::AgentDuplicate,
        Change::TabDuplicate,
        Change::WorkspaceMove,
        Change::TabMove,
        Change::AgentMove,
        Change::PaneMove,
    ] {
        let mut s = populated_tree_shell();
        let local = ClientEndpointId::Local;
        let ws = matches!(change, Change::WorkspaceDuplicate);
        s.config.confirm_close = false;
        preview_tree(&mut s, usize::from(!ws));
        let intent = s.handle_input_bytes(if ws { b"D" } else { b"\r" });
        assert_eq!(intent.actions.len(), 1);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut registry = EndpointRegistry::new(Capture(sent.clone()), 1, negotiation());
        let mut lane = EndpointCommands::default();
        lane.enqueue(
            local.clone(),
            1,
            "boot-1".into(),
            Box::new(Request {
                id: "hold".into(),
                method: Method::PaneFocus(PaneTarget {
                    pane_id: "pane_1".into(),
                }),
            }),
            false,
        );
        lane.send_next(&local, &mut registry, None);
        dispatch_client_shell_actions(
            intent.actions,
            &mut lane,
            &mut registry,
            Some(&mut s),
            &mut Vec::new(),
            &mut None,
        )
        .unwrap();
        let original = s.snapshot.clone().unwrap();
        let mut malformed = original.clone();
        change.alter(&mut malformed);
        s.set_endpoint_snapshot_for_generation(&local, 1, malformed);
        lane.receive_chunk(
            &local,
            1,
            "boot-1",
            "hold",
            true,
            br#"{"id":"hold","result":{}}"#.to_vec(),
        )
        .unwrap();
        dispatch_client_shell_actions(
            vec![],
            &mut lane,
            &mut registry,
            Some(&mut s),
            &mut Vec::new(),
            &mut None,
        )
        .unwrap();
        let writes = sent.lock().unwrap().len();
        assert_eq!(writes, 1, "{change:?} stale intent was written");
        s.set_endpoint_snapshot_for_generation(&local, 1, original);
        preview_tree(&mut s, usize::from(!ws));
        let fresh = s.handle_input_bytes(if ws { b"D" } else { b"\r" });
        dispatch_client_shell_actions(
            fresh.actions,
            &mut lane,
            &mut registry,
            Some(&mut s),
            &mut Vec::new(),
            &mut None,
        )
        .unwrap();
        let messages = sent.lock().unwrap().clone();
        assert_eq!(messages.len(), 2, "{change:?}");
        let ClientMessage::ClientShellEndpointRequest { request, .. } = &messages[1] else {
            panic!("missing write")
        };
        let r: Request = serde_json::from_str(request).unwrap();
        assert!(match r.method {
            Method::WorkspaceClose(w) => ws && w.workspace_id == "ws_1",
            Method::PaneFocus(p) => !ws && p.pane_id == "alpha-child",
            _ => false,
        });
    }
}

#[test]
fn tree_qa_worktree_removed_after_snapshot_acknowledges_only_its_matching_submission() {
    for scenario in [
        "snapshot first",
        "focused removal",
        "focus changed before removal",
        "unrelated focus changed",
        "response first",
        "wrong request",
        "newer dialog",
        "other boot",
        "other generation",
        "wrong workspace",
        "stale force",
        "current force",
    ] {
        let local = ClientEndpointId::Local;
        let mut s = populated_tree_shell();
        let cfg =
            crate::config::config_with_apollo_for_test("[keys]\nremove_worktree='prefix+shift+x'");
        s.config = ClientShellConfig::from_config_for(&cfg, true);
        let mut snap = s.snapshot.clone().unwrap();
        snap.workspaces[1].worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "linked".into(),
            is_linked_worktree: true,
        });
        let set_focus = |s: &mut ClientShellSnapshot, ws: &str, tab: &str, pane: &str| {
            s.focused_workspace_id = Some(ws.into());
            s.focused_tab_id = Some(tab.into());
            s.focused_pane_id = Some(pane.into());
            for w in &mut s.workspaces {
                w.focused = w.workspace_id == ws;
            }
            for t in &mut s.tabs {
                t.focused = t.tab_id == tab;
            }
            for p in &mut s.panes {
                p.focused = p.pane_id == pane;
            }
            for a in &mut s.agents {
                a.focused = a.pane_id == pane;
            }
        };
        let originally_focused =
            matches!(scenario, "focused removal" | "focus changed before removal");
        if originally_focused {
            set_focus(&mut snap, "ws_2", "tab_2", "pane_2");
        }
        s.set_endpoint_snapshot_for_generation(&local, 1, snap.clone());
        preview_tree(&mut s, if originally_focused { 0 } else { 2 });
        let prepare = s.handle_input_bytes(b"X");
        let [ClientShellAction::Endpoint { request, .. }] = prepare.actions.as_slice() else {
            panic!("list")
        };
        assert!(
            matches!(&request.method,crate::api::schema::Method::WorktreeList(p) if p.workspace_id.as_deref()==Some("ws_2"))
        );
        s.handle_endpoint_result(
            "boot-1",
            &request.id,
            Ok(worktree_list_result(Some("ws_2"))),
        );
        let submitted = s.handle_input_bytes(b"\r");
        let [ClientShellAction::Endpoint {
            request,
            expected_generation: Some(1),
            ..
        }] = submitted.actions.as_slice()
        else {
            panic!("remove")
        };
        assert!(
            matches!(&request.method,crate::api::schema::Method::WorktreeRemove(p) if p.workspace_id=="ws_2" && !p.force)
        );
        if !matches!(
            scenario,
            "response first" | "wrong workspace" | "current force"
        ) {
            if scenario != "focus changed before removal" {
                snap.workspaces.retain(|w| w.workspace_id != "ws_2");
                snap.tabs.retain(|t| t.workspace_id != "ws_2");
                snap.panes.retain(|p| p.workspace_id != "ws_2");
                snap.agents.retain(|a| a.workspace_id != "ws_2");
            }
            if originally_focused {
                set_focus(&mut snap, "ws_1", "tab_1", "pane_1");
            }
            if scenario == "unrelated focus changed" {
                set_focus(&mut snap, "ws_3", "tab_3", "pane_3");
            }
            snap.revision += 1;
            if scenario == "other boot" {
                snap.boot_id = "next".into();
            }
            s.set_endpoint_snapshot_for_generation(
                &local,
                if scenario == "other generation" { 2 } else { 1 },
                snap,
            );
        }
        if scenario == "newer dialog" || scenario == "other boot" {
            s.overlay = None;
            s.handle_input_bytes(b"\x02?");
            assert!(matches!(s.overlay, Some(ClientShellOverlay::Help(_))));
        }
        let response = if scenario.ends_with("force") {
            Err(ClientShellEndpointError {
                code: Some("dirty_worktree_requires_force".into()),
                message: "dirty".into(),
            })
        } else {
            Ok(crate::api::schema::ResponseResult::WorktreeRemoved {
                workspace_id: if scenario == "wrong workspace" {
                    "ws_3"
                } else {
                    "ws_2"
                }
                .into(),
                path: "/repo-feature".into(),
                forced: false,
            })
        };
        let (_, follow) = s.handle_endpoint_result(
            "boot-1",
            if scenario == "wrong request" {
                "different"
            } else {
                &request.id
            },
            response,
        );
        assert!(follow.is_empty());
        assert_eq!(
            s.snapshot.as_ref().unwrap().focused_workspace_id.as_deref(),
            Some(if scenario == "unrelated focus changed" {
                "ws_3"
            } else {
                "ws_1"
            })
        );
        match scenario {
            "snapshot first" | "response first" | "focused removal" => assert!(
                s.overlay.is_none() && s.visible_endpoint_notice.is_none(),
                "{scenario}: {:?}",
                s.visible_endpoint_notice.as_ref().map(|n| &n.body)
            ),
            "wrong request" => assert!(
                matches!(&s.overlay,Some(ClientShellOverlay::WorktreeRemove(p)) if p.removing && !p.force_confirmation)
            ),
            "newer dialog" | "other boot" => {
                assert!(matches!(s.overlay, Some(ClientShellOverlay::Help(_))))
            }
            "current force" => assert!(
                matches!(&s.overlay,Some(ClientShellOverlay::WorktreeRemove(p)) if p.force_confirmation)
            ),
            _ => assert!(
                s.visible_endpoint_notice.is_some()
                    && !matches!(&s.overlay,Some(ClientShellOverlay::WorktreeRemove(p)) if p.force_confirmation),
                "{scenario} incorrectly accepted"
            ),
        };
    }
}
