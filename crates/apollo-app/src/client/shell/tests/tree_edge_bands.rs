use super::*;
use crate::api::schema::{AgentDetails, TerminalCommandInfo, TerminalCommandStatus};
use crate::protocol::endpoint::{EndpointSnapshot, SessionFacts};

fn install_facts(shell: &mut ClientShellState, facts: SessionFacts) {
    shell.install_endpoint_snapshot(
        &ClientEndpointId::Local,
        1,
        EndpointSnapshot {
            core: shell.snapshot.as_deref().unwrap().clone(),
            session_facts: Some(facts),
        },
        true,
    );
}

fn pane_rect(shell: &ClientShellState, pane: &str) -> Rect {
    shell
        .hits
        .tree_rows
        .iter()
        .find(|(_, id)| {
            matches!(&id.target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == pane)
        })
        .unwrap_or_else(|| panic!("missing pane row {pane}"))
        .0
}

/// Grouped rows drop the workspace line; the nearest header above names it.
fn header_above(shell: &ClientShellState, row: Rect) -> Rect {
    shell
        .hits
        .tree_rows
        .iter()
        .filter(|(rect, id)| {
            rect.bottom() <= row.y && matches!(id.target, ClientNavigatorTarget::Workspace { .. })
        })
        .max_by_key(|(rect, _)| rect.y)
        .expect("workspace header above the group")
        .0
}

#[test]
fn edge_bands_plain_terminals_have_two_lines_in_both_views() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        shell.sidebar_width = 40;
        let mut snap = shell.snapshot.clone().unwrap();
        snap.panes[0].label = Some("Test runner".into());
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        if management {
            preview_tree(&mut shell, 0);
        }
        let frame = shell.compose(120, 40).unwrap();
        let terminal = pane_rect(&shell, "pane_1");
        assert_eq!(terminal.height, 2, "management={management}");
        assert_eq!(
            cell_symbol_position(&frame, terminal, "Test runner").1,
            terminal.y
        );
        assert_eq!(
            cell_symbol_position(&frame, terminal, "unknown").1,
            terminal.y
        );
        assert_eq!(
            cell_symbol_position(&frame, terminal, "Command unavailable").1,
            terminal.y + 1
        );
        let header = header_above(&shell, terminal);
        cell_symbol_position(&frame, header, "alpha-space");
        assert_eq!(
            shell.hits.tree_rows.iter().filter(|(_, id)| {
                matches!(&id.target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_1")
            }).count(),
            1,
            "plain terminals appear once in management and everyday views"
        );
    }
}

#[test]
fn edge_bands_native_name_is_not_a_terminal_title_or_alias_in_either_view() {
    for management in [false, true] {
        for (native, expected) in [
            (None, "checking tests"),
            (Some(""), "Unnamed session"),
            (Some("Native session"), "Native session"),
        ] {
            let mut shell = populated_tree_shell();
            shell.config.sidebar_max_width = 64;
            shell.sidebar_width = 60;
            install_facts(
                &mut shell,
                SessionFacts {
                    agent_details: [(
                        "alpha-child".into(),
                        AgentDetails {
                            native_name: native.map(str::to_owned),
                        },
                    )]
                    .into(),
                    ..Default::default()
                },
            );
            if management {
                preview_tree(&mut shell, 0);
            }
            let frame = shell.compose(140, 40).unwrap();
            let row = pane_rect(&shell, "alpha-child");
            assert_eq!(row.height, 2);
            assert_eq!(cell_symbol_position(&frame, row, "alpha-agent").1, row.y);
            assert_eq!(cell_symbol_position(&frame, row, expected).1, row.y + 1);
            cell_symbol_position(&frame, header_above(&shell, row), "alpha-space");
            let text = sidebar_only(&frame_rows(&frame).join("\n"), row);
            assert!(
                native.is_none() || !text.contains("checking tests"),
                "a terminal title never replaces a reported native name"
            );
        }
    }
}

fn set_alpha_titles(
    shell: &mut ClientShellState,
    title: Option<&str>,
    stripped: Option<&str>,
    raw: Option<&str>,
) {
    let mut snap = shell.snapshot.clone().unwrap();
    let alpha = snap
        .agents
        .iter_mut()
        .find(|a| a.pane_id == "alpha-child")
        .unwrap();
    alpha.title = title.map(str::to_owned);
    alpha.terminal_title_stripped = stripped.map(str::to_owned);
    alpha.terminal_title = raw.map(str::to_owned);
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
}

#[test]
fn edge_bands_missing_native_name_falls_back_to_reported_names_in_both_views() {
    for management in [false, true] {
        for (native, title, stripped, raw, expected) in [
            (None, Some("Fix login"), Some("stripped"), Some("raw"), "Fix login"),
            (None, Some("alpha-agent"), Some("stripped"), Some("raw"), "stripped"),
            (None, Some("  "), Some("alpha-agent"), Some("raw title"), "raw title"),
            (None, None, None, Some("alpha-agent"), "Session name unavailable"),
            (None, None, None, None, "Session name unavailable"),
            (Some(""), Some("Fix login"), None, None, "Unnamed session"),
            (Some("Native"), Some("Fix login"), None, None, "Native"),
        ] {
            let mut shell = populated_tree_shell();
            shell.config.sidebar_max_width = 64;
            shell.sidebar_width = 60;
            set_alpha_titles(&mut shell, title, stripped, raw);
            install_facts(
                &mut shell,
                SessionFacts {
                    agent_details: native
                        .map(|native| {
                            (
                                "alpha-child".into(),
                                AgentDetails {
                                    native_name: Some(native.to_owned()),
                                },
                            )
                        })
                        .into_iter()
                        .collect(),
                    ..Default::default()
                },
            );
            if management {
                preview_tree(&mut shell, 0);
            }
            let frame = shell.compose(140, 40).unwrap();
            let row = pane_rect(&shell, "alpha-child");
            assert_eq!(
                cell_symbol_position(&frame, row, expected).1,
                row.y + 1,
                "management={management} expected={expected}"
            );
        }
    }
}

#[test]
fn edge_bands_focused_agent_card_uses_the_same_session_detail_in_both_views() {
    for management in [false, true] {
        for (native, expected) in [
            (None, "Fix login"),
            (Some(""), "Unnamed session"),
            (Some("Native"), "Native"),
        ] {
            let mut shell = populated_tree_shell();
            shell.config.sidebar_max_width = 64;
            shell.sidebar_width = 60;
            let mut snap = shell.snapshot.clone().unwrap();
            snap.focused_pane_id = Some("alpha-child".into());
            shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
            set_alpha_titles(&mut shell, Some("Fix login"), None, None);
            install_facts(
                &mut shell,
                SessionFacts {
                    agent_details: native
                        .map(|native| {
                            (
                                "alpha-child".into(),
                                AgentDetails {
                                    native_name: Some(native.to_owned()),
                                },
                            )
                        })
                        .into_iter()
                        .collect(),
                    ..Default::default()
                },
            );
            if management {
                preview_tree(&mut shell, 0);
            }
            let frame = shell.compose(140, 40).unwrap();
            assert_eq!(
                shell.tree.focus.as_ref().map(|f| f.task.as_str()),
                Some(expected),
                "management={management}"
            );
            // Index view marks the focused roster row; management pins a card under "Focused pane".
            let card = if management {
                let side = shell.layout(140, 40).sidebar;
                let header = cell_symbol_position(&frame, side, "Focused pane").1;
                Rect::new(side.x, header + 1, side.width, 3)
            } else {
                pane_rect(&shell, "alpha-child")
            };
            assert_eq!(
                cell_symbol_position(&frame, card, expected).1,
                card.y + 1,
                "management={management} expected={expected}"
            );
            let text = sidebar_only(&frame_rows(&frame).join("\n"), card);
            assert!(
                native.is_none() || !text.contains("Fix login"),
                "a reported title never replaces a native name: {text}"
            );
        }
    }
}

#[test]
fn edge_bands_background_agent_falls_back_to_reported_title_in_both_views() {
    for management in [false, true] {
        for (native, title, expected) in [
            (None, Some("Fix login"), "Fix login"),
            (None, Some("Background builder"), "Session name unavailable"),
            (None, Some(" "), "Session name unavailable"),
            (Some(""), Some("Fix login"), "Unnamed session"),
            (Some("Native bg"), Some("Fix login"), "Native bg"),
        ] {
            let mut shell = populated_tree_shell();
            shell.config.sidebar_max_width = 64;
            shell.sidebar_width = 60;
            let mut detached = test_detached_agent("bg-1", "Background builder", Some("ws_1"));
            detached.native_session_name = native.map(str::to_owned);
            detached.title = title.map(str::to_owned);
            install_facts(
                &mut shell,
                SessionFacts {
                    detached_agents: vec![detached],
                    ..Default::default()
                },
            );
            if management {
                preview_tree(&mut shell, 0);
            }
            let frame = shell.compose(140, 50).unwrap();
            let row = pane_rect(&shell, "bg-1");
            assert_eq!(
                cell_symbol_position(&frame, row, expected).1,
                row.y + 1,
                "management={management} expected={expected}"
            );
        }
    }
}

#[test]
fn edge_bands_terminal_command_facts_keep_running_last_and_unavailable_distinct() {
    for management in [false, true] {
        for (state, executable, status, detail, age) in [
            (
                TerminalCommandStatus::Running,
                Some("cargo"),
                "running",
                "Running: cargo",
                Some("2m"),
            ),
            (
                TerminalCommandStatus::Last,
                Some("git"),
                "idle",
                "Last: git",
                Some("2m"),
            ),
            (
                TerminalCommandStatus::Unavailable,
                None,
                "unknown",
                "Command unavailable",
                None,
            ),
        ] {
            let mut shell = populated_tree_shell();
            shell.config.sidebar_max_width = 64;
            shell.sidebar_width = 60;
            install_facts(
                &mut shell,
                SessionFacts {
                    terminal_commands: [(
                        "pane_1".into(),
                        TerminalCommandInfo {
                            state,
                            executable: executable.map(str::to_owned),
                            elapsed_ms: 125_000,
                        },
                    )]
                    .into(),
                    ..Default::default()
                },
            );
            if management {
                preview_tree(&mut shell, 0);
            }
            let frame = shell.compose(140, 40).unwrap();
            let row = pane_rect(&shell, "pane_1");
            assert_eq!(row.height, 2);
            assert_eq!(cell_symbol_position(&frame, row, status).1, row.y);
            assert_eq!(cell_symbol_position(&frame, row, detail).1, row.y + 1);
            cell_symbol_position(&frame, header_above(&shell, row), "alpha-space");
            if let Some(age) = age {
                assert_eq!(cell_symbol_position(&frame, row, age).1, row.y + 1);
            } else {
                let text = sidebar_only(&frame_rows(&frame).join("\n"), row);
                assert!(
                    !text.contains("2m"),
                    "unavailable metadata must not invent an age"
                );
            }
        }
    }
}

#[test]
fn edge_bands_contiguous_workspace_runs_preserve_priority_and_custom_order() {
    for custom in [false, true] {
        let mut shell = populated_tree_shell();
        shell.sidebar_width = 40;
        shell.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
        let mut snap = shell.snapshot.clone().unwrap();
        let mut last = snap.agents[1].clone();
        last.name = Some("last-alpha".into());
        last.pane_id = "pane_1".into();
        last.agent_status = AgentStatus::Idle;
        snap.agents.push(last);
        if custom {
            snap.agent_view_label = Some("manual".into());
            snap.agent_order = vec!["pane_1".into(), "pane_2".into(), "alpha-child".into()];
        }
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        let frame = shell.compose(120, 40).unwrap();
        let panes = if custom {
            ["pane_1", "pane_2", "alpha-child"]
        } else {
            ["alpha-child", "pane_2", "pane_1"]
        };
        let rows = panes.map(|pane| pane_rect(&shell, pane));
        assert!(rows.windows(2).all(|pair| pair[0].y < pair[1].y));
        for (row, workspace) in rows.into_iter().zip(["ws_1", "ws_2", "ws_1"]) {
            assert!(shell.hits.tree_rows.iter().any(|(header, id)| {
                header.height == 1 && header.bottom() == row.y
                    && matches!(&id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == workspace)
            }), "each contiguous run needs its own workspace band, custom={custom}");
        }
        let text = sidebar_only(&frame_rows(&frame).join("\n"), shell.hits.workspace_body);
        assert!(text.contains("Terminals"));
    }
}

#[test]
fn edge_bands_workspace_strip_is_continuous_in_both_views_and_not_a_focus_marker() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        shell.sidebar_width = 40;
        if management {
            preview_tree(&mut shell, 0);
        }
        let frame = shell.compose(120, 40).unwrap();
        let agent = pane_rect(&shell, "alpha-child");
        let header = shell.hits.tree_rows.iter().find(|(rect, id)| {
            rect.bottom() == agent.y && matches!(&id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_1")
        }).expect("workspace header immediately before its first member").0;
        let buffer = frame.to_ratatui_buffer().unwrap();
        let edge = &buffer[(header.x, header.y)];
        assert_eq!(
            edge.symbol(),
            "┃",
            "workspace edge has a separate column from preview/input markers"
        );
        let name = cell_symbol_position(&frame, header, "alpha-space");
        assert_eq!(
            edge.fg, buffer[name].fg,
            "edge uses its workspace's ink adjusted for the same row background"
        );
        for y in header.y..agent.bottom() {
            assert_eq!(
                buffer[(header.x, y)].symbol(),
                "┃",
                "broken band at {y}, management={management}"
            );
        }
        for y in agent.y..agent.bottom() {
            assert_eq!(
                buffer[(agent.x, y)].fg,
                buffer[(agent.x, agent.y)].fg,
                "one workspace ink for every line of the block"
            );
        }
        let blocked = cell_symbol_position(&frame, agent, "blocked");
        assert_ne!(
            buffer[blocked].fg, edge.fg,
            "workspace color must not replace status color"
        );
        assert_ne!(
            buffer[name].bg, edge.fg,
            "the header has a neutral fill, not a workspace-color fill"
        );
    }
}

#[test]
fn edge_bands_everyday_workspace_header_fold_does_not_redirect_input() {
    let mut shell = populated_tree_shell();
    shell.sidebar_width = 40;
    show_tree(&mut shell, 120, 40);
    let agent = pane_rect(&shell, "alpha-child");
    let header = shell.hits.tree_toggles.iter().find(|(rect, id)| {
        rect.y + 1 == agent.y && matches!(&id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_1")
    }).expect("everyday band has a fold toggle").0;
    let folded = shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: header.x,
        row: header.y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(folded.actions.is_empty() && folded.requests.is_empty());
    let text = show_tree(&mut shell, 120, 40);
    assert!(!sidebar_only(&text, shell.hits.workspace_body).contains("alpha-agent"));
    let input = shell.handle_input_bytes(b"x");
    assert!(
        matches!(input.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1")
    );
}

#[test]
fn edge_bands_background_agents_keep_native_name_and_honest_workspace_in_both_views() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        shell.config.sidebar_max_width = 64;
        shell.sidebar_width = 60;
        let mut detached = test_detached_agent("bg-1", "Background builder", Some("ws_1"));
        detached.native_session_name = Some("Background session".into());
        let orphan = test_detached_agent("bg-2", "Background orphan", Some("gone"));
        install_facts(
            &mut shell,
            SessionFacts {
                detached_agents: vec![detached, orphan],
                ..Default::default()
            },
        );
        if management {
            preview_tree(&mut shell, 0);
        }
        let frame = shell.compose(140, 50).unwrap();
        for (id, name, workspace) in [
            ("bg-1", "Background session", "alpha-space"),
            ("bg-2", "Session name unavailable", "Workspace unavailable"),
        ] {
            let row = pane_rect(&shell, id);
            assert_eq!(row.height, 3);
            assert_eq!(cell_symbol_position(&frame, row, name).1, row.y + 1);
            assert_eq!(cell_symbol_position(&frame, row, workspace).1, row.y + 2);
            assert!(shell
                .hits
                .detached_agents
                .iter()
                .any(|(rect, endpoint, terminal)| {
                    *rect == row && endpoint.is_local() && terminal == id
                }));
        }
        if !management {
            cell_symbol_position(&frame, shell.hits.workspace_body, "BACKGROUND");
        }
    }
}

#[test]
fn edge_bands_running_duration_advances_without_new_snapshot_but_last_stays_frozen() {
    use std::time::{Duration, Instant};
    for (state, expected, ticking) in [
        (TerminalCommandStatus::Running, "3m", true),
        (TerminalCommandStatus::Last, "2m", false),
    ] {
        let mut shell = populated_tree_shell();
        let mut snap = shell.snapshot.clone().unwrap();
        snap.agents.clear();
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        install_facts(
            &mut shell,
            SessionFacts {
                terminal_commands: [(
                    "pane_1".into(),
                    TerminalCommandInfo {
                        state,
                        executable: Some("cargo".into()),
                        elapsed_ms: 125_000,
                    },
                )]
                .into(),
                ..Default::default()
            },
        );
        let now = Instant::now() + Duration::from_secs(70);
        for _ in 0..2 {
            shell.tree.dirty = true;
            shell.project_tree();
            let mut buffer = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 60, 40));
            let mut hits = ShellHitMap::default();
            tree_render::TreeView {
                tree: &shell.tree,
                endpoints: &shell.endpoints,
                diagnostics: &shell.machine_diagnostics,
                active: shell.snapshot.as_deref(),
                selecting: false,
                input_to_pane: true,
                reveal: false,
                now,
            }
            .draw(
                &mut buffer,
                Rect::new(0, 0, 60, 40),
                &shell.config,
                &mut 0,
                &mut hits,
            );
            let row = hits
                .tree_rows
                .iter()
                .find(|(_, id)| {
                    matches!(&id.target,
                ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_1")
                })
                .unwrap()
                .0;
            let text = (row.x..row.right())
                .map(|x| buffer[(x, row.y + 1)].symbol())
                .collect::<String>();
            assert!(text.contains(expected), "{state:?}: {text}");
            assert_eq!(hits.tree_age_deadline.is_some(), ticking);
            if let Some(deadline) = hits.tree_age_deadline {
                assert!(deadline > now && deadline <= now + Duration::from_secs(60));
            }
        }
    }
}

#[test]
fn edge_bands_zero_and_short_heights_keep_frames_and_hits_inside_the_viewport() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        if management {
            preview_tree(&mut shell, 0);
        }
        // Populate both kinds of hit rows before shrinking, so stale hits fail too.
        shell.compose(120, 40).unwrap();
        assert_eq!(pane_rect(&shell, "alpha-child").height, 2);
        assert_eq!(pane_rect(&shell, "pane_1").height, 2);
        let focused = shell.snapshot.as_ref().unwrap().focused_pane_id.clone();
        for height in [0, 1, 2, 40] {
            let frame = shell.compose(120, height).expect("tiny viewport composes");
            let viewport = Rect::new(0, 0, 120, height);
            let buffer = frame
                .to_ratatui_buffer()
                .expect("frame has width * height cells");
            assert_eq!(buffer.area, viewport, "management={management}");
            assert_eq!(frame.cells.len(), 120 * usize::from(height));
            let sidebar = shell.layout(120, height).sidebar;
            for (rect, _) in shell.hits.tree_rows.iter().chain(&shell.hits.tree_toggles) {
                assert!(!rect.is_empty(), "empty row hit at height={height}");
                assert_eq!(
                    rect.intersection(viewport),
                    *rect,
                    "management={management}, height={height}"
                );
                assert_eq!(
                    rect.intersection(sidebar),
                    *rect,
                    "hit escaped sidebar clip"
                );
            }
            for rect in [
                shell.hits.workspace_body,
                shell.hits.workspace_scrollbar,
                shell.hits.sidebar_divider,
                shell.hits.open_workspace_tree,
                shell.hits.new_workspace,
            ] {
                if !rect.is_empty() {
                    assert_eq!(
                        rect.intersection(viewport),
                        rect,
                        "management={management}, height={height}"
                    );
                    assert_eq!(
                        rect.intersection(sidebar),
                        rect,
                        "sidebar control escaped clip"
                    );
                }
            }
            assert_eq!(shell.snapshot.as_ref().unwrap().focused_pane_id, focused);
            assert_eq!(shell.tree_selecting(), management);
        }
        assert_eq!(pane_rect(&shell, "alpha-child").height, 2);
        assert_eq!(pane_rect(&shell, "pane_1").height, 2);
    }
}

#[test]
fn edge_bands_narrow_views_keep_both_identity_lines() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        shell.sidebar_width = 22;
        if management {
            preview_tree(&mut shell, 0);
        }
        let frame = shell.compose(120, 40).unwrap();
        for pane in ["alpha-child", "pane_1"] {
            let row = pane_rect(&shell, pane);
            assert_eq!(row.height, 2, "pane={pane}, management={management}");
            let buffer = frame.to_ratatui_buffer().unwrap();
            for y in row.y..row.bottom() {
                assert!(
                    (row.x + 2..row.right()).any(|x| !buffer[(x, y)].symbol().trim().is_empty()),
                    "empty identity line {y}"
                );
            }
        }
    }
}
