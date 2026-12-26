use super::*;

pub(super) fn populated_tree_shell() -> ClientShellState {
    let mut shell =
        ClientShellState::new(ClientShellConfig::from_config_for(&legacy_shell_config(), true));
    shell.sidebar_collapsed = false;
    shell.sidebar_width = 40;
    shell.config.sidebar_width = 40;
    let mut s = snapshot();
    s.workspaces[0].label = "alpha-space".into();
    s.workspaces[0].custom_label = true;
    for (number, name) in [(2, "beta-space"), (3, "empty-space")] {
        let mut ws = s.workspaces[0].clone();
        ws.workspace_id = format!("ws_{number}");
        ws.active_tab_id = format!("tab_{number}");
        ws.number = number;
        ws.label = name.into();
        ws.focused = false;
        let mut tab = s.tabs[0].clone();
        tab.tab_id = ws.active_tab_id.clone();
        tab.workspace_id = ws.workspace_id.clone();
        tab.focused = false;
        let mut pane = s.panes[0].clone();
        pane.pane_id = format!("pane_{number}");
        pane.workspace_id = ws.workspace_id.clone();
        pane.tab_id = tab.tab_id.clone();
        pane.focused = false;
        s.workspaces.push(ws);
        s.tabs.push(tab);
        s.panes.push(pane);
    }
    let mut child = s.panes[0].clone();
    child.pane_id = "alpha-child".into();
    child.focused = false;
    s.panes.push(child);
    let mut alpha = agent("alpha-agent", AgentStatus::Blocked, 4);
    alpha.pane_id = "alpha-child".into();
    alpha.focused = false;
    alpha.terminal_title_stripped = Some("checking tests".into());
    let mut beta = agent("review-beta", AgentStatus::Working, 6);
    beta.workspace_id = "ws_2".into();
    beta.tab_id = "tab_2".into();
    beta.pane_id = "pane_2".into();
    beta.focused = false;
    s.agents = vec![beta, alpha];
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(s));
    shell.set_pane_surface(surface());
    shell
}

#[test]
fn focus_index_pins_the_real_pane_once_and_keeps_color_on_the_focus_band() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    let mut current = agent("test", AgentStatus::Idle, 1);
    current.terminal_title_stripped = Some("Claude Code".into());
    snap.agents.push(current);
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    shell.sidebar_width = 40;
    let frame = shell.compose(120, 30).unwrap();
    let side = shell.layout(120, 30).sidebar;
    let area = side;
    let buf = frame.to_ratatui_buffer().unwrap();
    let pane = shell.hits.tree_rows.iter().find(|(_,id)|matches!(&id.target, ClientNavigatorTarget::Pane { pane_id,.. } if pane_id=="pane_1")).unwrap().0;
    let name = cell_symbol_position(&frame, pane, "test");
    let idle = cell_symbol_position(&frame, pane, "idle");
    assert_eq!(name.1, idle.1);
    assert_ne!(buf[name].fg, buf[idle].fg);
    assert_ne!(buf[idle].fg, shell.config.palette.text);
    assert!(buf[name].modifier.contains(Modifier::BOLD));
    let rows = frame_rows(&frame);
    assert!(rows[0].contains("Agents") && rows[0].trim_end().ends_with("3 live"));
    assert_eq!(
        rows.iter()
            .filter(|line| line
                .chars()
                .skip(side.x as usize)
                .collect::<String>()
                .contains(" test "))
            .count(),
        1
    );
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"\x02w");
    show_tree(&mut shell, 120, 30);
    shell.handle_input_bytes(b"\x1b[B");
    let f = shell.compose(120, 30).unwrap();
    assert!(
        cell_symbol_position(&f, area, "test").1 < cell_symbol_position(&f, area, "alpha-agent").1
    );
    assert!(frame_rows(&f)[0].contains("Focused pane"));
    let b = f.to_ratatui_buffer().unwrap();
    let blocked = cell_symbol_position(&f, side, "blocked");
    assert_ne!(b[blocked].fg, shell.config.palette.text);
}

#[test]
fn focus_index_preview_browses_in_place_and_typing_stays_on_the_pinned_pane() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    snap.agents.push(agent("test", AgentStatus::Idle, 1));
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    shell.sidebar_width = 40;
    show_tree(&mut shell, 120, 30);
    for (key, label) in [
        (b"\x02\x1b[1;3B", "alpha-agent"),
        (b"\x02\x1b[1;3B", "review-beta"),
        (b"\x02\x1b[1;3A", "alpha-agent"),
    ] {
        let moved = shell.handle_input_bytes(key);
        assert!(moved.actions.is_empty() && moved.requests.is_empty());
        let frame = shell.compose(120, 30).unwrap();
        let text = frame_rows(&frame).join("\n");
        let buf = frame.to_ratatui_buffer().unwrap();
        assert!(
            text.lines().any(|l| l.contains("┃>") && l.contains(label)),
            "{text}"
        );
        let focused_row = shell
            .hits
            .tree_rows
            .iter()
            .find(|(_, id)| matches!(&id.target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_1"))
            .unwrap()
            .0;
        assert!(
            text.contains("Agents")
                && buf[(focused_row.x + 4, focused_row.y)].bg == shell.config.palette.active_row_bg,
            "{text}"
        );
        shell.handle_input_bytes(b"\x1b");
        let input = shell.handle_input_bytes(b"x");
        assert!(
            matches!(input.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1")
        );
    }
}

#[test]
fn focus_index_single_idle_and_disconnected_states_do_not_invent_other_agents() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    snap.agents = vec![agent("test", AgentStatus::Idle, 1)];
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    let text = show_tree(&mut shell, 120, 24);
    let text = sidebar_only(&text, shell.layout(120, 24).sidebar);
    assert!(
        text.contains("1 live") && text.lines().filter(|l| l.contains(" test ")).count() == 1,
        "{text}"
    );
    shell.mark_endpoint_disconnected(&ClientEndpointId::Local);
    let frame = show_tree(&mut shell, 120, 24);
    let text = sidebar_only(&frame, shell.layout(120, 24).sidebar);
    assert!(
        !text.contains("┃ ▎") && !text.contains(" test ") && frame.contains("reconnecting"),
        "{text}"
    );
}

#[test]
fn focus_index_clips_a_long_workspace_subtitle_at_a_grapheme_boundary() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    snap.workspaces[1].label = "界👩‍💻".repeat(18);
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    s.sidebar_width = 40;
    let frame = s.compose(120, 24).unwrap();
    // Grouped rows have no workspace line; the group header carries the long label.
    let rect = s.hits.tree_rows.iter().find(|(_,id)| matches!(&id.target, ClientNavigatorTarget::Workspace{workspace_id,..} if workspace_id == "ws_2")).unwrap().0;
    let buf = frame.to_ratatui_buffer().unwrap();
    let header = (rect.x..rect.right())
        .map(|x| buf[(x, rect.y)].symbol())
        .collect::<String>();
    assert!(header.contains("👩‍💻") && header.contains('…'), "{header}");
}

#[test]
fn focus_index_footer_actions_do_not_overlap_the_update_badge() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    snap.integration_updates_available = true;
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    shell.config.sidebar_max_width = 48;
    for right in [false, true] {
        shell.config.sidebar_right = right;
        for width in 18..=48 {
            shell.sidebar_width = width;
            shell.compose(120, 24).unwrap();
            let h = &shell.hits;
            let controls = [
                h.sidebar_toggle,
                h.new_workspace,
                h.open_workspace_tree,
                h.agent_sort_toggle,
                h.global_launcher,
            ];
            for (i, rect) in controls.iter().enumerate().filter(|(_, r)| !r.is_empty()) {
                assert!(
                    controls[i + 1..]
                        .iter()
                        .filter(|r| !r.is_empty())
                        .all(|r| !rect.intersects(*r)),
                    "overlapping footer controls at {width}, right={right}: {controls:?}"
                );
            }
        }
    }
}

#[test]
fn focus_index_short_resize_preserves_pin_footer_and_the_previewed_identity() {
    let mut s = populated_tree_shell();
    s.sidebar_width = 40;
    show_tree(&mut s, 120, 7);
    for _ in 0..2 {
        s.handle_input_bytes(b"\x02\x1b[1;3B");
        show_tree(&mut s, 120, 7);
    }
    let preview = s.tree.index_preview.clone().unwrap();
    for h in [7, 8, 6, 7, 8] {
        let text = show_tree(&mut s, 120, h);
        assert!(text.lines().last().unwrap().contains("menu"));
        assert!(s.hits.focus_index && text.contains("Agents"));
        assert_eq!(s.tree.index_preview.as_ref(), Some(&preview));
        assert_eq!(s.hits.workspace_body.y, 1);
        assert_eq!(s.hits.workspace_body.bottom(), h - 1);
        assert!(
            text.lines()
                .any(|l| l.contains("┃>") && l.contains("review-beta")),
            "{text}"
        );
    }
}

#[test]
fn focus_index_light_and_dark_pins_and_previews_keep_readable_status_ink() {
    use crate::terminal_theme::RgbColor;
    let rgb = |color| match color {
        ratatui::style::Color::Rgb(r, g, b) => RgbColor { r, g, b },
        _ => panic!("expected explicit theme color"),
    };
    for palette in [Palette::catppuccin(), Palette::catppuccin_latte()] {
        for status in [
            AgentStatus::Idle,
            AgentStatus::Working,
            AgentStatus::Blocked,
            AgentStatus::Done,
        ] {
            let mut s = populated_tree_shell();
            s.config.palette = palette.clone();
            s.sidebar_width = 40;
            let mut snap = s.snapshot.clone().unwrap();
            snap.agents[1].agent_status = status;
            snap.agents.push(agent("test", status, 2));
            if status == AgentStatus::Done {
                s.outer_focused = Some(false);
                let mut working = snap.clone();
                for a in &mut working.agents {
                    a.agent_status = AgentStatus::Working;
                }
                s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, working);
                for a in &mut snap.agents {
                    a.state_change_seq += 1;
                }
            }
            s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
            show_tree(&mut s, 120, 30);
            s.handle_input_bytes(b"\x02\x1b[1;3B");
            let f = s.compose(120, 30).unwrap();
            let buf = f.to_ratatui_buffer().unwrap();
            let pin = s.hits.tree_rows.iter().find(|(_,id)| matches!(&id.target, ClientNavigatorTarget::Pane {pane_id,..} if pane_id=="pane_1")).unwrap().0;
            let preview = s.hits.tree_rows.iter().find(|(_,id)| matches!(&id.target, ClientNavigatorTarget::Pane{pane_id,..} if pane_id == "alpha-child")).unwrap().0;
            let identity = &buf[cell_symbol_position(&f, pin, "test")];
            assert!(identity.modifier.contains(Modifier::BOLD));
            assert!(rgb(identity.fg).contrast_ratio(rgb(identity.bg)) >= 4.5);
            for rect in [pin, preview] {
                let cell = &buf[cell_symbol_position(&f, rect, status_text(status))];
                assert!(
                    rgb(cell.fg).contrast_ratio(rgb(cell.bg)) >= 4.5,
                    "{status:?}: {cell:?}"
                );
                assert_ne!(cell.fg, palette.text);
                assert_ne!(cell.fg, identity.fg);
            }
        }
    }
}

#[test]
fn focus_index_counts_remote_namesakes_but_drops_a_disconnected_endpoint() {
    let mut shell = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    shell.set_endpoint_catalog(&[profile]);
    let mut snap = shell.snapshot.clone().unwrap();
    snap.agents = vec![agent("test", AgentStatus::Idle, 1)];
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap.clone());
    shell.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    snap.agents[0].agent_status = AgentStatus::Blocked;
    shell.set_endpoint_snapshot_for_generation(&remote, 2, snap);
    show_tree(&mut shell, 120, 30);
    assert_eq!(shell.tree.roster.agents, 2);
    let body = shell.hits.workspace_body;
    let (rect, id) = shell
        .hits
        .tree_rows
        .iter()
        .find(|(r, id)| {
            body.intersects(*r)
                && id.target.endpoint() == &remote
                && matches!(id.target, ClientNavigatorTarget::Pane { .. })
        })
        .unwrap();
    assert_eq!(id.target.endpoint(), &remote);
    let row = *rect;
    let frame = shell.compose(120, 30).unwrap();
    cell_symbol_position(&frame, row, "test");
    cell_symbol_position(&frame, row, "blocked");
    shell.mark_endpoint_disconnected(&remote);
    let text = show_tree(&mut shell, 120, 30);
    assert_eq!(shell.tree.roster.agents, 1);
    assert!(text.contains("reconnecting") && !text.contains("blocked"));
    let frame = shell.compose(120, 30).unwrap();
    cell_symbol_position(&frame, shell.hits.workspace_body, "no live agent data");
}

#[test]
fn focus_index_refuses_ambiguous_focus_and_keeps_popups_off_the_input_pin() {
    let mut shell = populated_tree_shell();
    let active_bg = shell.config.palette.active_row_bg;
    let frame = shell.compose(120, 30).unwrap();
    let buf = frame.to_ratatui_buffer().unwrap();
    let focused_row = shell
        .hits
        .tree_rows
        .iter()
        .find(|(_, id)| matches!(&id.target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_1"))
        .unwrap()
        .0;
    assert_eq!(buf[(focused_row.x + 4, focused_row.y)].bg, active_bg);

    shell.popup_pending = true;
    let frame = shell.compose(120, 30).unwrap();
    let buf = frame.to_ratatui_buffer().unwrap();
    assert_eq!(
        buf[(focused_row.x + 4, focused_row.y)].bg,
        shell.config.palette.sidebar_bg,
        "pending popup must drop the live active highlight"
    );
    shell.popup_pending = false;
    let mut snap = shell.snapshot.clone().unwrap();
    snap.panes.push(snap.panes[0].clone());
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    let frame = shell.compose(120, 30).unwrap();
    let buf = frame.to_ratatui_buffer().unwrap();
    assert!(
        shell
            .hits
            .tree_rows
            .iter()
            .all(|(r, _)| buf[(r.x + 4, r.y)].bg != active_bg),
        "an ambiguous pane must not be highlighted as focused"
    );
}

#[test]
fn apollo_tree_nests_agents_beneath_their_workspace_not_in_a_separate_list() {
    let mut shell = populated_tree_shell();
    preview_tree(&mut shell, 0);
    let frame = shell.compose(120, 40).unwrap();
    let sidebar = shell.layout(120, 40).sidebar;
    let labels = [
        "alpha-space",
        "alpha-agent",
        "beta-space",
        "review-beta",
        "empty-space",
    ];
    let ys = labels.map(|name| cell_symbol_position(&frame, sidebar, name).1);
    assert!(
        ys.windows(2).all(|p| p[0] < p[1]),
        "agents must be between their workspace and the next workspace: {ys:?}"
    );
}

#[test]
fn apollo_tree_down_previews_the_child_then_enter_focuses_its_pane() {
    let mut shell = populated_tree_shell();
    let frame = shell.compose(120, 40).unwrap();
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"\x02w");
    let frame = shell.compose(120, 40).unwrap();
    present_shell_test_frame(&mut shell, frame);
    let preview = shell.handle_input_bytes(b"\x1b[B");
    assert!(preview.actions.is_empty() && preview.requests.is_empty());
    assert_eq!(
        shell.snapshot.as_ref().unwrap().focused_pane_id.as_deref(),
        Some("pane_1")
    );
    let frame = shell.compose(120, 40).unwrap();
    present_shell_test_frame(&mut shell, frame);
    let run = shell.handle_input_bytes(b"\r");
    assert!(
        matches!(run.actions.as_slice(),[ClientShellAction::Endpoint { request,.. }] if matches!(&request.method,crate::api::schema::Method::PaneFocus(p) if p.pane_id=="alpha-child")),
        "Down+Enter should focus the nested agent, got {:?}",
        run.actions
    );
}

fn sidebar_only(text: &str, side: Rect) -> String {
    text.lines()
        .skip(usize::from(side.y))
        .take(usize::from(side.height))
        .map(|l| {
            l.chars()
                .skip(usize::from(side.x))
                .take(usize::from(side.width))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn show_tree(shell: &mut ClientShellState, w: u16, h: u16) -> String {
    let f = shell.compose(w, h).unwrap();
    let text = frame_rows(&f).join("\n");
    present_shell_test_frame(shell, f);
    text
}

#[test]
fn ledger_groups_siblings_and_aligns_states_at_32_and_40_columns() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    snap.workspaces[0].branch = Some("main".into());
    let mut second = snap.agents[1].clone();
    second.name = Some("tester".into());
    second.pane_id = snap.panes[0].pane_id.clone();
    second.agent_status = AgentStatus::Idle;
    snap.agents.push(second);
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    preview_tree(&mut shell, 0);
    for width in [32, 40] {
        shell.config.sidebar_max_width = 48;
        shell.sidebar_width = width;
        let frame = shell.compose(120, 30).unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        let text = |rect: Rect| {
            (rect.x..rect.right())
                .map(|x| buf[(x, rect.y)].symbol())
                .collect::<String>()
        };
        let rows = &shell.hits.tree_rows;
        assert_eq!(rows[0].0.height, 1);
        let parent = text(rows[0].0);
        assert!(
            parent.contains("alpha-space") && parent.ends_with("main"),
            "{parent}"
        );
        for child in [rows[1].0, rows[2].0] {
            assert_eq!(child.height, 2);
            for y in child.y..child.bottom() {
                assert_eq!(buf[(child.x, y)].symbol(), "┃");
                assert_eq!(buf[(child.x, y)].fg, buf[(child.x, child.y)].fg);
            }
        }
        for (rect, id) in rows {
            if let ClientNavigatorTarget::Pane { pane_id, .. } = &id.target {
                let word = match pane_id.as_str() {
                    "alpha-child" => "blocked",
                    "pane_2" => "working",
                    "pane_1" => "idle",
                    _ => "unknown",
                };
                assert!(text(*rect).ends_with(word), "{} lacks {word}", text(*rect));
            }
        }
    }
}

#[test]
fn ledger_narrow_rows_keep_urgent_state_and_grapheme_ellipsis_without_empty_detail_lines() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    snap.agents[1].name = Some("墨墨墨墨墨墨墨墨墨墨墨墨".into());
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    shell.sidebar_width = 24;
    preview_tree(&mut shell, 0);
    let frame = shell.compose(120, 30).unwrap();
    let child = shell.hits.tree_rows[1].0;
    assert_eq!(child.height, 2);
    let buf = frame.to_ratatui_buffer().unwrap();
    let text = (child.x..child.right())
        .map(|x| buf[(x, child.y)].symbol())
        .collect::<String>();
    assert!(
        text.contains('┃')
            && text.contains('墨')
            && text.contains('…')
            && text.ends_with("blocked"),
        "{text}"
    );
}

#[test]
fn tree_workspace_shows_known_branch_and_git_counts_next_to_its_own_name() {
    let mut shell = populated_tree_shell();
    let mut projection = shell.snapshot.clone().unwrap();
    projection.workspaces[0].branch = Some("feat/db".into());
    projection.workspaces[0].git_ahead_behind = Some((2, 1));
    projection.workspaces[1].branch = None;
    projection.workspaces[1].git_ahead_behind = None;
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, projection);
    shell.sidebar_width = 36;
    preview_tree(&mut shell, 0);
    let frame = shell.compose(140, 40).unwrap();
    let rows = frame_rows(&frame);
    let alpha=shell.hits.tree_rows.iter().find(|(_,id)|matches!(&id.target,ClientNavigatorTarget::Workspace {workspace_id,..} if workspace_id=="ws_1")).unwrap().0;
    let beta=shell.hits.tree_rows.iter().find(|(_,id)|matches!(&id.target,ClientNavigatorTarget::Workspace {workspace_id,..} if workspace_id=="ws_2")).unwrap().0;
    let alpha = rows[alpha.y as usize..alpha.bottom() as usize].join("\n");
    assert!(
        alpha.contains("alpha-space")
            && alpha.contains("feat/db")
            && alpha.contains("↑2")
            && alpha.contains("↓1"),
        "workspace metadata missing: {alpha}"
    );
    let beta = rows[beta.y as usize..beta.bottom() as usize].join("\n");
    assert!(
        beta.contains("beta-space")
            && !beta.contains("feat/db")
            && !beta.contains('↑')
            && !beta.contains('↓')
    );
}

#[test]
fn apollo_tree_rich_row_and_fold_keep_urgency_and_detail() {
    let mut s = populated_tree_shell();
    preview_tree(&mut s, 0);
    let text = show_tree(&mut s, 120, 40);
    for value in ["checking tests", "blocked", "≥0m"] {
        assert!(text.contains(value), "missing {value}");
    }
    let out = s.handle_input_bytes(b"\x1b[D");
    assert!(out.actions.is_empty() && out.requests.is_empty());
    let folded = show_tree(&mut s, 120, 40);
    assert!(!folded.contains("alpha-agent"));
    assert!(folded
        .lines()
        .any(|r| r.contains("alpha-space") && r.contains("1·blocked")));
    assert!(folded.contains("review-beta"));
    s.handle_input_bytes(b"\x1b[C");
    assert!(show_tree(&mut s, 120, 40).contains("checking tests"));
}

#[test]
fn apollo_tree_temporary_selector_shows_its_child_at_desktop_and_mobile_widths() {
    for width in [40, 64, 120] {
        for mode in [
            SidebarCollapsedModeConfig::Hidden,
            SidebarCollapsedModeConfig::Compact,
        ] {
            let mut s = populated_tree_shell();
            s.sidebar_collapsed = true;
            s.config.sidebar_collapsed_mode = mode;
            let before = s.layout(width, 24).pane_surface;
            show_tree(&mut s, width, 24);
            s.handle_input_bytes(b"\x02w");
            show_tree(&mut s, width, 24);
            s.handle_input_bytes(b"\x1b[B");
            let text = show_tree(&mut s, width, 24);
            assert!(
                text.lines()
                    .any(|r| r.contains('>') && r.contains("alpha-agent")),
                "width={width}, mode={mode:?}"
            );
            let out = s.handle_input_bytes(b"\r");
            assert!(
                matches!(out.actions.as_slice(),[ClientShellAction::Endpoint{expected_generation:Some(1),request,..}] if matches!(&request.method,crate::api::schema::Method::PaneFocus(p) if p.pane_id=="alpha-child"))
            );
            assert!(s.sidebar_collapsed);
            assert_eq!(s.layout(width, 24).pane_surface, before);
        }
    }
}

#[test]
fn apollo_tree_click_pins_rendered_agent_and_workspace_press_before_reconnect() {
    let mut s = populated_tree_shell();
    preview_tree(&mut s, 0);
    let f = s.compose(120, 40).unwrap();
    let side = s.layout(120, 40).sidebar;
    let child = cell_symbol_position(&f, side, "alpha-agent");
    let ws = cell_symbol_position(&f, side, "beta-space");
    present_shell_test_frame(&mut s, f);
    let click = |s: &mut ClientShellState, p: (u16, u16), kind| {
        s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind,
            column: p.0,
            row: p.1,
            modifiers: KeyModifiers::NONE,
        })])
    };
    let down = MouseEventKind::Down(MouseButton::Left);
    let up = MouseEventKind::Up(MouseButton::Left);
    assert!(
        matches!(click(&mut s,child,down).actions.as_slice(),[ClientShellAction::Endpoint{expected_generation:Some(1),request,..}] if matches!(&request.method,crate::api::schema::Method::PaneFocus(p) if p.pane_id=="alpha-child"))
    );
    click(&mut s, ws, down);
    let snap = s.snapshot.clone().unwrap();
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 2, snap);
    assert!(click(&mut s, ws, up).actions.is_empty());
    assert!(click(&mut s, child, down).actions.is_empty());
}

#[test]
fn apollo_tree_rename_accepts_preview_on_active_endpoint_and_pins_submission() {
    let mut s = populated_tree_shell();
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x02w");
    show_tree(&mut s, 120, 40);
    for _ in 0..3 {
        s.handle_input_bytes(b"\x1b[B");
        show_tree(&mut s, 120, 40);
    }
    let open = s.handle_input_bytes(b"r");
    assert!(open.actions.is_empty() && open.requests.is_empty());
    assert!(
        matches!(&s.overlay,Some(ClientShellOverlay::Rename(prompt)) if prompt.input.as_str()=="beta-space"),
        "previewed workspace rename must open for ws_2 without focusing it"
    );
    let changed = s.handle_input_bytes(b"\x03new-beta\r");
    assert!(
        matches!(changed.actions.as_slice(),[ClientShellAction::Endpoint {expected_generation:Some(1),request,..}] if matches!(&request.method,crate::api::schema::Method::WorkspaceRename(w) if w.workspace_id=="ws_2" && w.label=="new-beta") && s.presented_request_current(request))
    );
    assert_eq!(
        s.snapshot.as_ref().unwrap().focused_workspace_id.as_deref(),
        Some("ws_1")
    );
    let mut s = populated_tree_shell();
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x02w");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"r");
    assert!(matches!(s.overlay, Some(ClientShellOverlay::Rename(_))));
    let out = s.handle_input_bytes(b"\r");
    assert!(
        matches!(out.actions.as_slice(),[ClientShellAction::Endpoint{expected_generation:Some(1),request,..}] if matches!(&request.method,crate::api::schema::Method::WorkspaceRename(w) if w.workspace_id=="ws_1"))
    );
}

#[test]
fn tree_close_shortcut_targets_the_presented_workspace_not_the_focused_one() {
    let mut shell = populated_tree_shell();
    shell.config.confirm_close = false;
    show_tree(&mut shell, 120, 40);
    shell.handle_input_bytes(b"\x02w");
    show_tree(&mut shell, 120, 40);
    for _ in 0..3 {
        shell.handle_input_bytes(b"\x1b[B");
        show_tree(&mut shell, 120, 40);
    }
    assert_eq!(shell.workspace_action_id().as_deref(), Some("ws_2"));
    let out = shell.handle_input_bytes(b"D");
    assert!(
        matches!(out.actions.as_slice(),[ClientShellAction::Endpoint {request,..}] if matches!(&request.method,crate::api::schema::Method::WorkspaceClose(w) if w.workspace_id=="ws_2")),
        "close command did not target the selected workspace: {:?}",
        out.actions
    );
}

#[test]
fn apollo_tree_custom_server_order_stays_inside_parent_and_omits_filtered_children() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    let mut other = snap.agents[1].clone();
    other.name = Some("other-alpha".into());
    other.pane_id = "pane_1".into();
    other.agent_status = AgentStatus::Idle;
    snap.agents.push(other);
    snap.agent_order = vec!["pane_1".into(), "alpha-child".into()];
    snap.agent_view_label = Some("mine".into());
    s.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    let text = show_tree(&mut s, 120, 40);
    assert!(!text.contains("review-beta"));
    assert!(text.find("other-alpha").unwrap() < text.find("alpha-agent").unwrap());
    assert!(s.hits.agent_sort_toggle.is_empty());
}

#[test]
fn apollo_tree_enter_requires_selected_row_on_applied_frame_not_just_any_visible_row() {
    let mut s = populated_tree_shell();
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x02w");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x1b[B");
    assert!(s.handle_input_bytes(b"\r").actions.is_empty());
    show_tree(&mut s, 120, 40);
    assert!(!s.handle_input_bytes(b"\r").actions.is_empty());
}

#[test]
fn apollo_tree_clock_tracks_projected_transitions_and_only_ticks_visible_rows() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let dt = Duration::from_secs(60);
    let mut s = populated_tree_shell();
    let id = ClientEndpointId::Local;
    let mut snap = s.snapshot.clone().unwrap();
    s.observe_tree_agents_at(&id, Some(1), &snap, now);
    preview_tree(&mut s, 0);
    let rebuilt = s.tree.rebuilds;
    for _ in 0..3 {
        show_tree(&mut s, 120, 40);
    }
    assert_eq!(s.tree.rebuilds, rebuilt);
    assert!(s.tick_tree_age(now + dt + dt));
    assert!(!s.tick_tree_age(now + dt + dt));
    let a = &mut snap.agents[1];
    a.agent_status = AgentStatus::Done;
    let seq = a.state_change_seq;
    s.observe_tree_agents_at(&id, Some(1), &snap, now + dt);
    snap.agents[1].agent_status = AgentStatus::Idle;
    assert_eq!(snap.agents[1].state_change_seq, seq);
    s.observe_tree_agents_at(&id, Some(1), &snap, now + dt + dt);
    assert_eq!(
        s.tree.age(&id, "alpha-child").unwrap().label(now + dt + dt),
        "0m"
    );
    snap.boot_id = "next".into();
    s.observe_tree_agents_at(&id, Some(1), &snap, now + dt + dt);
    assert_eq!(
        s.tree.age(&id, "alpha-child").unwrap().label(now + dt + dt),
        "≥0m"
    );
    s.handle_input_bytes(b"\x1b");
    s.sidebar_collapsed = true;
    s.config.sidebar_collapsed_mode = SidebarCollapsedModeConfig::Hidden;
    show_tree(&mut s, 120, 40);
    assert!(!s.tick_tree_age(now + dt * 10));
    s.mark_endpoint_disconnected(&id);
    assert!(s.tree.age(&id, "alpha-child").is_none());
}

#[test]
fn apollo_tree_palette_fold_and_unfold_use_projected_workspace() {
    let mut s = populated_tree_shell();
    show_tree(&mut s, 120, 40);
    for (query, visible) in [("fold branch", false), ("expand branch", true)] {
        s.handle_input_bytes(b"\x02p");
        s.handle_input_bytes(query.as_bytes());
        show_tree(&mut s, 120, 40);
        assert!(
            s.hits
                .palette_rows
                .iter()
                .any(|(_, r)| r.label == query && r.disabled.is_none()),
            "{query} not enabled"
        );
        let out = s.handle_input_bytes(b"\r");
        assert!(out.actions.is_empty());
        assert!(s.overlay.is_none());
        assert_eq!(show_tree(&mut s, 120, 40).contains("alpha-agent"), visible);
    }
}

#[test]
fn apollo_tree_temporary_selection_ends_on_host_or_external_pane_focus_change() {
    for host in [true, false] {
        let mut s = populated_tree_shell();
        s.sidebar_collapsed = true;
        s.config.sidebar_collapsed_mode = SidebarCollapsedModeConfig::Hidden;
        show_tree(&mut s, 120, 40);
        s.handle_input_bytes(b"\x02w");
        show_tree(&mut s, 120, 40);
        if host {
            s.handle_raw_events(vec![RawInputEvent::OuterFocusLost]);
        } else {
            let mut snap = s.snapshot.clone().unwrap();
            snap.focused_pane_id = Some("alpha-child".into());
            s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        }
        assert_eq!(s.mode, ClientShellMode::Terminal);
        assert!(s.sidebar_collapsed);
        assert!(!show_tree(&mut s, 120, 40).contains("alpha-agent"));
    }
}

#[test]
fn apollo_tree_federated_child_activation_revalidates_agent_not_just_surviving_pane() {
    let mut s = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let snap = s.snapshot.clone().unwrap();
    s.set_endpoint_snapshot_for_generation(&remote, 17, snap.clone());
    show_tree(&mut s, 120, 40);
    let row=s.hits.tree_rows.iter().find(|(_,id)|matches!(&id.target,ClientNavigatorTarget::Pane{endpoint_id,pane_id} if endpoint_id==&remote && pane_id=="alpha-child")).unwrap().0;
    let click = s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: row.x + 5,
        row: row.y + 1,
        modifiers: KeyModifiers::NONE,
    })]);
    let [ClientShellAction::ActivateEndpoint {
        expected: Some(stamp),
        target: Some(target),
        endpoint_id,
    }] = click.actions.as_slice()
    else {
        panic!("qualified activation missing")
    };
    assert_eq!(endpoint_id, &remote);
    assert_eq!(stamp.generation, 17);
    let mut snap = snap;
    snap.agents.retain(|a| a.pane_id != "alpha-child");
    s.set_endpoint_snapshot_for_generation(&remote, 17, snap);
    assert!(
        !s.navigator_activation_current(&remote, Some(target), stamp),
        "deferred activation must reject a disappearing agent even if its pane survives"
    );
}

#[test]
fn apollo_tree_offscreen_agent_reveal_uses_tree_scroll_not_removed_panel() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    for i in 0..15 {
        let mut a = snap.agents[1].clone();
        a.name = Some(format!("worker-{i}"));
        a.pane_id = format!("p-{i}");
        snap.agents.push(a);
    }
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    let first = show_tree(&mut s, 120, 12);
    assert!(!first.contains("worker-14"));
    s.reveal_endpoint_agent(&ClientEndpointId::Local, "p-14", s.hits.agent_body.height);
    assert!(show_tree(&mut s, 120, 12).contains("worker-14"));
}

#[test]
fn apollo_tree_wide_unicode_and_hover_do_not_obscure_keyboard_and_server_markers() {
    for width in [40, 64, 120] {
        for palette in [
            Palette::catppuccin(),
            Palette::catppuccin_latte(),
            Palette::terminal(),
        ] {
            let mut s = populated_tree_shell();
            s.config.palette = palette;
            let mut snap = s.snapshot.clone().unwrap();
            snap.agents[1].name = Some("界👩‍💻界👩‍💻界👩‍💻界👩‍💻".into());
            snap.agents[1].terminal_title_stripped = None;
            snap.agents[1].terminal_title = Some("fallback title".into());
            s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
            show_tree(&mut s, width, 40);
            s.handle_input_bytes(b"\x02w");
            show_tree(&mut s, width, 40);
            s.handle_input_bytes(b"\x1b[B");
            show_tree(&mut s, width, 40);
            let rect = s.hits.tree_rows[1].0;
            let ws = s.hits.tree_rows[0].0;
            s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: rect.x + 4,
                row: rect.y,
                modifiers: KeyModifiers::NONE,
            })]);
            let f = s.compose(width, 40).unwrap();
            let b = f.to_ratatui_buffer().unwrap();
            assert_eq!(b[(rect.x, rect.y)].symbol(), "┃");
            assert_eq!(b[(rect.x + 1, rect.y)].symbol(), ">");
            assert_eq!(b[(ws.x + 1, ws.y)].symbol(), " ");
            let expected_ws_bg = if s.config.palette.selection_bg == ratatui::style::Color::Reset {
                s.config.palette.sidebar_bg
            } else {
                s.config.palette.active_row_bg
            };
            assert_eq!(b[(ws.x + 2, ws.y)].bg, expected_ws_bg);
            assert!(!b[(rect.x + 1, rect.y)]
                .modifier
                .contains(Modifier::UNDERLINED));
            let rows = frame_rows(&f);
            assert!(
                rows[rect.y as usize].contains("界")
                    && rows[rect.y as usize].contains("👩‍💻")
                    && rows[rect.y as usize].contains("blocked")
            );
            assert!(rows[rect.y as usize + 1].contains("fallback title"));
        }
    }
}

#[test]
fn apollo_tree_palette_machine_fold_is_available_only_for_visible_online_machine() {
    let mut s = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x02pmachine fold");
    show_tree(&mut s, 120, 40);
    assert!(s
        .hits
        .palette_rows
        .iter()
        .any(|(_, r)| r.id == "machine_fold" && r.disabled.is_none()));
    let out = s.handle_input_bytes(b"\r");
    assert!(out.actions.is_empty() && s.overlay.is_none());
    assert!(s.collapsed_endpoints.contains(&ClientEndpointId::Local));
    assert!(!s.collapsed_endpoints.contains(&remote));
    let text = show_tree(&mut s, 120, 40);
    assert!(text.contains("2 agents · blocked"));
    assert!(!text.contains("alpha-agent"));
}

#[test]
fn apollo_tree_cancel_and_temporary_overlay_never_bind_offscreen_tab_or_sort_hits() {
    for key in [b"\x1b".as_slice(), b"\x02".as_slice()] {
        let mut s = populated_tree_shell();
        s.sidebar_collapsed = true;
        s.config.sidebar_collapsed_mode = SidebarCollapsedModeConfig::Hidden;
        s.config.mouse_capture = false;
        show_tree(&mut s, 120, 40);
        s.handle_input_bytes(b"\x02w");
        show_tree(&mut s, 120, 40);
        assert!(
            s.hits.sidebar_divider.is_empty() && s.hits.tree_toggles.is_empty(),
            "mouse capture disabled"
        );
        s.handle_input_bytes(key);
        assert!(!show_tree(&mut s, 120, 40).contains("alpha-agent"));
        assert!(s.sidebar_collapsed);
    }
}

#[test]
fn apollo_tree_palette_and_keys_do_not_fall_back_to_active_workspace_from_agent() {
    let mut s = populated_tree_shell();
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x02w");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x1b[B");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"r");
    assert!(s.overlay.is_none());
    assert!(s.visible_endpoint_notice.is_some());
    assert!(matches!(
        s.handle_input_bytes(b"x").requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { .. }]
    ));
    s.handle_input_bytes(b"\x02w");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x1b[B");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x1b[B");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x1b[B");
    show_tree(&mut s, 120, 40);
    assert_eq!(s.workspace_action_id().as_deref(), Some("ws_2"));
}

#[test]
fn apollo_tree_drag_shows_drop_line_and_rejects_reconnected_source_on_release() {
    for reconnect in [false, true] {
        let mut s = populated_tree_shell();
        preview_tree(&mut s, 0);
        show_tree(&mut s, 120, 40);
        let source = s.hits.workspaces[0].rect;
        let target = s.hits.workspaces.last().unwrap().rect;
        let event = |kind, col, row| {
            RawInputEvent::Mouse(MouseEvent {
                kind,
                column: col,
                row,
                modifiers: KeyModifiers::NONE,
            })
        };
        s.handle_raw_events(vec![
            event(
                MouseEventKind::Down(MouseButton::Left),
                source.x + 7,
                source.y,
            ),
            event(
                MouseEventKind::Drag(MouseButton::Left),
                target.x + 7,
                target.bottom(),
            ),
        ]);
        assert!(matches!(
            s.chrome_drag,
            Some(ClientChromeDrag::Workspace { .. })
        ));
        let text = show_tree(&mut s, 120, 40);
        assert!(
            text.lines().any(|r| r.contains("────")),
            "no visible drop indicator"
        );
        if reconnect {
            let snap = s.snapshot.clone().unwrap();
            s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 2, snap);
        }
        let out = s.handle_raw_events(vec![event(
            MouseEventKind::Up(MouseButton::Left),
            target.x + 7,
            target.bottom(),
        )]);
        if reconnect {
            assert!(out.actions.is_empty());
        } else {
            assert!(
                matches!(out.actions.as_slice(),[ClientShellAction::Endpoint{expected_generation:Some(1),request,..}] if matches!(&request.method,crate::api::schema::Method::WorkspaceMove(w) if w.workspace_id=="ws_1"))
            );
        }
    }
}

#[test]
fn apollo_tree_acknowledged_done_with_same_sequence_resets_elapsed_clock_on_real_surface() {
    let mut s = populated_tree_shell();
    let id = ClientEndpointId::Local;
    let mut snap = s.snapshot.clone().unwrap();
    let pane = "alpha-child";
    for (revision, status) in [(2, AgentStatus::Working), (3, AgentStatus::Idle)] {
        snap.revision = revision;
        snap.agents[1].agent_status = status;
        snap.agents[1].state_change_seq += 1;
        s.set_endpoint_snapshot_for_generation(&id, 1, snap.clone());
    }
    let old = s.snapshot.as_ref().unwrap().agents[1].clone();
    assert_eq!(old.agent_status, AgentStatus::Done);
    let before = std::time::Instant::now() - std::time::Duration::from_secs(125);
    let mut prior = s.snapshot.clone().unwrap();
    prior.agents[1].agent_status = AgentStatus::Working;
    s.observe_tree_agents_at(&id, Some(1), &prior, before);
    prior.agents[1].agent_status = AgentStatus::Done;
    s.observe_tree_agents_at(&id, Some(1), &prior, before);
    let mut f = surface();
    f.panes[0].pane_id = pane.into();
    f.projection_revision = 3;
    f.surface_revision += 1;
    s.set_pane_surface(f);
    let new = &s.snapshot.as_ref().unwrap().agents[1];
    assert_eq!(new.agent_status, AgentStatus::Idle);
    assert_eq!(new.state_change_seq, old.state_change_seq);
    assert_eq!(
        s.tree
            .age(&id, pane)
            .unwrap()
            .label(std::time::Instant::now()),
        "0m"
    );
}

#[test]
fn apollo_tree_inactive_legacy_custom_order_survives_local_priority() {
    let mut s = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let mut snap = s.snapshot.clone().unwrap();
    let mut other = snap.agents[1].clone();
    other.name = Some("first".into());
    other.agent_status = AgentStatus::Idle;
    other.pane_id = "pane_1".into();
    snap.agents.push(other);
    snap.agent_view_label = Some("manual".into());
    snap.agent_order = vec!["pane_1".into(), "alpha-child".into()];
    s.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    s.set_endpoint_snapshot_for_generation(&remote, 5, snap);
    show_tree(&mut s, 120, 40);
    let order = s
        .hits
        .tree_rows
        .iter()
        .filter_map(|(_, id)| match &id.target {
            ClientNavigatorTarget::Pane {
                endpoint_id,
                pane_id,
            } if endpoint_id == &remote => Some(pane_id.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        ["pane_1", "alpha-child", "pane_3"],
        "custom agent order followed by the only plain terminal"
    );
}

fn preview_tree(s: &mut ClientShellState, down: usize) {
    show_tree(s, 120, 40);
    s.handle_input_bytes(b"\x02w");
    show_tree(s, 120, 40);
    for _ in 0..down {
        s.handle_input_bytes(b"\x1b[B");
        show_tree(s, 120, 40);
    }
}

#[test]
fn tree_fix_workspace_commands_bind_displayed_workspace_through_submit_and_queue() {
    use crate::api::schema::Method;
    for (key, prompt) in [
        ("W", true),
        ("D", true),
        ("D", false),
        ("N", true),
        ("N", false),
        ("c", true),
        ("c", false),
    ] {
        let mut s = populated_tree_shell();
        s.config.confirm_close = prompt;
        s.config.prompt_new_workspace_name = prompt;
        s.config.prompt_new_tab_name = prompt;
        preview_tree(&mut s, 3);
        let mut o = s.handle_input_bytes(key.as_bytes());
        if prompt || key == "N" {
            assert!(o.actions.is_empty() && s.overlay.is_some(), "{key}");
            o = s.handle_input_bytes(b"\r");
        }
        let [ClientShellAction::Endpoint {
            request,
            expected_generation: Some(1),
            ..
        }] = o.actions.as_slice()
        else {
            panic!("{key}: {:?}", o.actions)
        };
        let target = match &request.method {
            Method::WorkspaceRename(t) => Some(t.workspace_id.as_str()),
            Method::WorkspaceClose(t) => Some(t.workspace_id.as_str()),
            Method::WorkspaceCreate(t) => t.source_workspace_id.as_deref(),
            Method::TabCreate(t) => t.workspace_id.as_deref(),
            m => panic!("{m:?}"),
        };
        assert_eq!(target, Some("ws_2"), "{key}");
        assert!(s.tree.selected.is_none());
        assert!(s.presented_request_current(request));
        let mut next = s.snapshot.clone().unwrap();
        next.workspaces.retain(|w| w.workspace_id != "ws_2");
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, next);
        assert!(
            !s.presented_request_current(request),
            "{key} queued target vanished"
        );
    }
}

#[test]
fn tree_fix_stale_confirm_and_create_and_unpainted_selection_send_nothing() {
    for key in ["D", "W", "N", "c"] {
        let mut s = populated_tree_shell();
        s.config.confirm_close = true;
        s.config.prompt_new_workspace_name = true;
        s.config.prompt_new_tab_name = true;
        preview_tree(&mut s, 3);
        s.handle_input_bytes(key.as_bytes());
        assert!(s.overlay.is_some());
        let snap = s.snapshot.clone().unwrap();
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 9, snap);
        let o = s.handle_input_bytes(b"\r");
        assert!(
            o.actions.is_empty() && o.requests.is_empty(),
            "{key}: {:?}",
            o.actions
        );
    }
    let mut s = populated_tree_shell();
    s.config.confirm_close = false;
    preview_tree(&mut s, 1);
    let out = s.handle_input_bytes(b"\x1b[BD");
    assert!(out.actions.is_empty() && out.requests.is_empty());
    assert!(s.visible_endpoint_notice.is_some());
}

#[test]
fn tree_fix_worktree_prepare_and_confirm_have_same_qualified_source_and_owner() {
    use crate::api::schema::Method;
    for key in ["G", "O", "X"] {
        for stale in [false, true] {
            let mut s = populated_tree_shell();
            let cfg = legacy_shell_config_with(
                "[keys]\nopen_worktree='prefix+shift+o'\nremove_worktree='prefix+shift+x'",
            );
            s.config = ClientShellConfig::from_config_for(&cfg, true);
            if key == "X" {
                let mut snap = s.snapshot.clone().unwrap();
                snap.workspaces[1].worktree = Some(ClientShellWorktree {
                    key: "repo".into(),
                    label: "child".into(),
                    is_linked_worktree: true,
                });
                s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
            }
            preview_tree(&mut s, 3);
            let o = s.handle_input_bytes(key.as_bytes());
            let [ClientShellAction::Endpoint {
                request,
                expected_generation: Some(1),
                ..
            }] = o.actions.as_slice()
            else {
                panic!("{key}: {:?}", o.actions)
            };
            assert!(
                matches!(&request.method,Method::WorktreeList(p) if p.workspace_id.as_deref()==Some("ws_2"))
            );
            if stale {
                s.handle_input_bytes(b"\x02?");
            }
            let (_, a) = s.handle_endpoint_result(
                "boot-1",
                &request.id,
                Ok(worktree_list_result(Some("ws_2"))),
            );
            assert!(a.is_empty());
            if stale {
                assert!(matches!(s.overlay, Some(ClientShellOverlay::Help(_))));
                continue;
            }
            let out = s.handle_input_bytes(b"\r");
            let [ClientShellAction::Endpoint {
                request,
                expected_generation: Some(1),
                ..
            }] = out.actions.as_slice()
            else {
                panic!("{key} submit: {:?}", out.actions)
            };
            assert!(match &request.method {
                Method::WorktreeCreate(p) => p.workspace_id.as_deref() == Some("ws_2"),
                Method::WorktreeOpen(p) => p.workspace_id.as_deref() == Some("ws_2"),
                Method::WorktreeRemove(p) => p.workspace_id == "ws_2",
                _ => false,
            });
            let snap = s.snapshot.clone().unwrap();
            s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 2, snap);
            assert!(!s.presented_request_current(request));
        }
    }
}

#[test]
fn tree_fix_focused_pane_commands_require_current_displayed_context() {
    for (key, down, allow) in [
        ("h", 0, true),
        ("l", 0, true),
        ("h", 1, false),
        ("l", 3, false),
        ("z", 3, false),
        ("\t", 3, false),
        ("D", 1, false),
        ("N", 1, false),
        ("G", 1, false),
        ("W", 1, false),
        ("D", 3, true),
        ("H", 0, true),
    ] {
        let mut s = populated_tree_shell();
        s.config.confirm_close = false;
        if key == "H" {
            let cfg =
                legacy_shell_config_with("[keys]\nnavigate_pane_left='shift+h'");
            s.config = ClientShellConfig::from_config_for(&cfg, true);
        }
        preview_tree(&mut s, down);
        let o = s.handle_input_bytes(key.as_bytes());
        assert_eq!(
            !o.actions.is_empty(),
            allow,
            "{key:?}/{down}: {:?}",
            o.actions
        );
        if !allow {
            assert!(
                s.overlay.is_none() && s.visible_endpoint_notice.is_some() && o.requests.is_empty()
            );
        }
    }
    let mut s = populated_tree_shell();
    preview_tree(&mut s, 0);
    s.handle_input_bytes(b"2");
    assert!(s.tree.selected.is_none());
}

#[test]
fn tree_fix_removed_remote_agent_requires_reselection_and_a_new_presentation() {
    let mut s = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let mut snap = s.snapshot.clone().unwrap();
    s.set_endpoint_snapshot_for_generation(&remote, 7, snap.clone());
    preview_tree(&mut s, 9);
    assert!(
        matches!(s.tree.selected.as_ref().map(|i|&i.target),Some(ClientNavigatorTarget::Pane{endpoint_id,pane_id}) if endpoint_id==&remote && pane_id=="alpha-child")
    );
    snap.agents.retain(|a| a.pane_id != "alpha-child");
    s.set_endpoint_snapshot_for_generation(&remote, 7, snap);
    show_tree(&mut s, 120, 40);
    assert!(s.handle_input_bytes(b"\r").actions.is_empty());
    assert!(
        s.visible_endpoint_notice.is_some(),
        "missing stale-selection notice"
    );
    s.handle_input_bytes(b"\x1b[B");
    assert!(s.handle_input_bytes(b"\r").actions.is_empty());
    show_tree(&mut s, 120, 40);
    let o = s.handle_input_bytes(b"\r");
    assert!(
        matches!(o.actions.as_slice(),[ClientShellAction::ActivateEndpoint{endpoint_id,target:Some(ClientEndpointFocusTarget::Pane(pane_id)),expected:Some(stamp)}] if endpoint_id==&remote && pane_id=="pane_1" && stamp.generation==7)
    );
}

#[test]
fn tree_fix_orphan_blocker_is_not_focusable_or_lost_and_has_no_invented_workspace() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    snap.agents[1].workspace_id = "absent".into();
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    preview_tree(&mut s, 0);
    let text = show_tree(&mut s, 120, 40);
    assert!(
        text.contains("missing workspace") && text.contains("blocked"),
        "orphaned attention must be explained"
    );
    assert!(!s.hits.workspaces.iter().any(|w| w.workspace_id == "absent"));
    let r=s.hits.tree_rows.iter().find(|(_,id)|matches!(&id.target,ClientNavigatorTarget::Pane{pane_id,..} if pane_id=="alpha-child")).expect("orphan keeps its qualified agent identity").0;
    assert!(r.y < s.hits.workspaces[0].rect.y);
    let o = s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: r.x + 6,
        row: r.y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(o.actions.is_empty() && o.requests.is_empty() && s.visible_endpoint_notice.is_some());
}

#[test]
fn tree_fix_collapsing_group_keeps_only_focused_child_workspace_with_parent_urgency() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    for (i, linked) in [(0, false), (1, true)] {
        snap.workspaces[i].worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: linked,
        });
        snap.workspaces[i].focused = linked;
    }
    snap.focused_workspace_id = Some("ws_2".into());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    preview_tree(&mut s, 0);
    s.handle_input_bytes(b"\x1b[A");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x1b[A");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x1b[A");
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x1b[D");
    let folded = show_tree(&mut s, 120, 40);
    assert!(
        folded.contains("alpha-space")
            && folded.contains("beta-space")
            && folded.contains("2·blocked")
            && !folded.contains("2 blocked")
    );
    let folded = sidebar_only(&folded, s.layout(120, 40).sidebar);
    assert!(!folded.contains("review-beta") && !folded.contains("alpha-agent"));
    let empty = s
        .tree
        .rows
        .iter()
        .find(|r| r.label == "empty-space")
        .unwrap();
    assert_eq!(empty.folded, Some(false), "a plain terminal keeps its workspace foldable");
}

#[test]
fn tree_fix_cancel_preview_confirmation_exits_and_does_not_restore_original_fallback() {
    let mut s = populated_tree_shell();
    s.config.confirm_close = true;
    preview_tree(&mut s, 3);
    s.handle_input_bytes(b"D");
    assert!(s.overlay.is_some());
    s.handle_input_bytes(b"\x1b");
    assert_eq!(s.mode, ClientShellMode::Terminal);
    assert!(s.tree.selected.is_none() && s.navigate_workspace_id.is_none());
    assert!(!s.handle_input_bytes(b"D").requests.is_empty());
}

#[test]
fn tree_fix_foreign_and_machine_rows_never_inherit_workspace_or_pane_actions() {
    for (down, key) in [
        (7, "D"),
        (7, "N"),
        (7, "G"),
        (7, "h"),
        (8, "r"),
        (8, "W"),
        (8, "D"),
        (8, "G"),
        (8, "c"),
        (8, "l"),
    ] {
        let mut s = populated_tree_shell();
        let profile = remote_profile();
        let remote = ClientEndpointId::Ssh(profile.id.clone());
        s.set_endpoint_catalog(&[profile]);
        s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
        s.set_endpoint_snapshot_for_generation(&remote, 7, s.snapshot.clone().unwrap());
        preview_tree(&mut s, down);
        let o = s.handle_input_bytes(key.as_bytes());
        assert!(
            o.actions.is_empty()
                && o.requests.is_empty()
                && s.overlay.is_none()
                && s.visible_endpoint_notice.is_some(),
            "{down} {key}"
        );
    }
}

#[test]
fn tree_fix_machine_removal_and_filtering_require_explicit_reselection() {
    for vanish in ["machine removed", "machine reconnected", "agent hidden"] {
        let mut s = populated_tree_shell();
        let profile = remote_profile();
        let remote = ClientEndpointId::Ssh(profile.id.clone());
        s.set_endpoint_catalog(&[profile]);
        s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
        let snap = s.snapshot.clone().unwrap();
        s.set_endpoint_snapshot_for_generation(&remote, 7, snap.clone());
        preview_tree(&mut s, if vanish == "agent hidden" { 9 } else { 7 });
        match vanish {
            "machine removed" => s.set_endpoint_catalog(&[]),
            "machine reconnected" => s.set_endpoint_snapshot_for_generation(&remote, 8, snap),
            _ => {
                s.toggle_machine_section(&remote, &mut ClientShellInput::default());
            }
        }
        show_tree(&mut s, 120, 40);
        assert!(
            s.handle_input_bytes(b"\r").actions.is_empty() && s.visible_endpoint_notice.is_some()
        );
        s.handle_input_bytes(b"\x1b[A");
        assert!(s.handle_input_bytes(b"\r").actions.is_empty());
        show_tree(&mut s, 120, 40);
        assert!(!s.handle_input_bytes(b"\r").actions.is_empty(), "{vanish}");
    }
}

#[test]
fn tree_fix_sibling_priority_yields_to_active_server_defined_custom_sort() {
    use crate::api::schema::{
        AgentViewBuiltinSortField, AgentViewSort, AgentViewSortField, AgentViewSortOrder,
    };
    let mut s = populated_tree_shell();
    let local = ClientEndpointId::Local;
    let mut snap = s.snapshot.clone().unwrap();
    let mut other = snap.agents[1].clone();
    other.name = Some("newer".into());
    other.agent_status = AgentStatus::Idle;
    other.state_change_seq = 77;
    other.pane_id = "pane_1".into();
    snap.agents.insert(0, other);
    s.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    s.set_endpoint_snapshot_for_generation(&local, 1, snap.clone());
    preview_tree(&mut s, 0);
    let text = show_tree(&mut s, 120, 40)
        .lines()
        .skip(5)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.find("alpha-agent").unwrap() < text.find("newer").unwrap()
            && text.find("newer").unwrap() < text.find("beta-space").unwrap()
    );
    snap.agent_view_label = Some("recent".into());
    s.set_endpoint_snapshot_for_generation(&local, 1, snap);
    let mut view = current_workspace_view();
    view.filter = None;
    view.sort = vec![AgentViewSort {
        field: AgentViewSortField::Builtin(AgentViewBuiltinSortField::StateChangeSeq),
        order: AgentViewSortOrder::Desc,
    }];
    s.set_endpoint_agent_view_projection_supported(&local, true);
    s.set_endpoint_agent_view_projection_for_generation(
        &local,
        1,
        crate::client::endpoint::DecodedAgentViewProjection {
            boot_id: "boot-1".into(),
            revision: 1,
            view: Ok(Some(view)),
        },
    );
    let text = show_tree(&mut s, 120, 40)
        .lines()
        .skip(5)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.find("newer").unwrap() < text.find("alpha-agent").unwrap()
            && text.find("alpha-agent").unwrap() < text.find("beta-space").unwrap()
    );
}

#[test]
fn tree_fix_direct_pane_motion_rejects_changed_origin_at_final_write() {
    let mut s = populated_tree_shell();
    preview_tree(&mut s, 0);
    let o = s.handle_input_bytes(b"h");
    let [ClientShellAction::Endpoint {
        request,
        expected_generation: Some(1),
        ..
    }] = o.actions.as_slice()
    else {
        panic!("qualified pane motion missing")
    };
    assert!(s.presented_request_current(request));
    let mut snap = s.snapshot.clone().unwrap();
    snap.focused_pane_id = Some("alpha-child".into());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    assert!(!s.presented_request_current(request));
}

#[test]
fn tree_fix_late_close_confirmation_preserves_origin_and_newer_dialog() {
    for interrupt in [false, true] {
        let mut s = populated_tree_shell();
        let mut snap = s.snapshot.clone().unwrap();
        let mut second = snap.tabs[0].clone();
        second.tab_id = "other".into();
        second.focused = false;
        snap.tabs.push(second);
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        s.config.confirm_close = true;
        preview_tree(&mut s, 0);
        let action = s.handle_input_bytes(b"X");
        let [ClientShellAction::Endpoint { request, .. }] = action.actions.as_slice() else {
            panic!("close tab")
        };
        if interrupt {
            s.handle_input_bytes(b"\x02?");
        }
        let (_, a) = s.handle_endpoint_result(
            "boot-1",
            &request.id,
            Err(ClientShellEndpointError {
                code: Some("confirmation_required".into()),
                message: "confirm".into(),
            }),
        );
        assert!(a.is_empty());
        if interrupt {
            assert!(matches!(s.overlay, Some(ClientShellOverlay::Help(_))));
            continue;
        }
        assert!(matches!(
            s.overlay,
            Some(ClientShellOverlay::ConfirmClose(_))
        ));
        let out = s.handle_input_bytes(b"\r");
        assert!(
            matches!(out.actions.as_slice(),[ClientShellAction::Endpoint{expected_generation:Some(1),request,..}] if matches!(&request.method,crate::api::schema::Method::WorkspaceClose(w) if w.workspace_id=="ws_1"))
        );
    }
}

#[path = "tree_qa.rs"]
mod qa;

#[path = "tree_edge_bands.rs"]
mod edge_bands;

#[path = "tree_layers.rs"]
mod layers;

#[test]
fn tree_child_icon_and_three_text_lines_read_as_banded_without_color() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    snap.agents[1].name = Some("墨a".into());
    shell.config.tab_look.icons.insert("pi".into(), "*".into());
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    preview_tree(&mut shell, 0);
    for width in [18, 36] {
        shell.sidebar_width = width;
        let frame = shell.compose(120, 24).unwrap();
        let sidebar = shell.hits.workspace_body;
        let col = |s| cell_symbol_position(&frame, sidebar, s).0;
        let child = shell.hits.tree_rows[1].0;
        assert_eq!(child.height, 2);
        assert!(col("┃") < col("*"), "the workspace edge leads into the CLI icon");
        assert!(col("*") < col("墨"));
        if width > 24 {
            assert_eq!(col("墨"), cell_symbol_position(&frame, child, "checking").0, "align session detail with the child name");
        }
        let agent_y = cell_symbol_position(&frame, sidebar, "墨").1;
        let badge_x = if width > 24 { col("blocked") } else { col("!") };
        let buf = frame.to_ratatui_buffer().unwrap();
        assert_eq!(
            buf[(badge_x - 1, agent_y)].symbol(),
            " ",
            "separate the urgency badge"
        );
    }
}

#[test]
fn tree_row_background_covers_three_lines_but_not_the_divider() {
    for palette in [
        Palette::catppuccin(),
        Palette::catppuccin_latte(),
        Palette::terminal(),
    ] {
        for (width, right) in [(18, false), (36, true)] {
            let mut s = populated_tree_shell();
            s.config.palette = palette.clone();
            s.config.sidebar_right = right;
            s.sidebar_width = width;
            let mut snap = s.snapshot.clone().unwrap();
            snap.agents[1].name = Some("界👩‍💻界👩‍💻".into());
            s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
            show_tree(&mut s, 120, 24);
            s.handle_input_bytes(b"\x02w");
            show_tree(&mut s, 120, 24);
            s.handle_input_bytes(b"\x1b[B");
            show_tree(&mut s, 120, 24);
            let workspace = s.hits.tree_rows[0].0;
            let child = s.hits.tree_rows[1].0;
            let sibling = s.hits.tree_rows[2].0;
            let divider_x = s.hits.sidebar_divider.x;
            let fallback = palette.selection_bg == ratatui::style::Color::Reset;
            for hovered in [child, sibling] {
                s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::Moved,
                    column: hovered.right() - 1,
                    row: hovered.bottom() - 1,
                    modifiers: KeyModifiers::NONE,
                })]);
                let buf = s.compose(120, 24).unwrap().to_ratatui_buffer().unwrap();
                assert_eq!(buf[(child.x, child.y)].symbol(), "┃");
                assert_eq!(buf[(child.x + 1, child.y)].symbol(), ">");
                assert_eq!(buf[(workspace.x + 1, workspace.y)].symbol(), " ");
                for (rect, bg) in [
                    (
                        child,
                        if fallback {
                            palette.active_row_bg
                        } else {
                            palette.selection_bg
                        },
                    ),
                    (
                        workspace,
                        if fallback {
                            palette.sidebar_bg
                        } else {
                            palette.active_row_bg
                        },
                    ),
                    (
                        sibling,
                        if hovered == sibling {
                            if palette == Palette::catppuccin_latte() {
                                palette.surface0
                            } else {
                                palette.surface1
                            }
                        } else {
                            palette.active_row_bg
                        },
                    ),
                ] {
                    assert_eq!(rect.height, if rect == workspace { 1 } else { 2 });
                    for y in rect.y..rect.bottom() {
                        for x in rect.x..rect.right() {
                            assert_eq!(buf[(x, y)].bg, bg, "width={width}, cell=({x}, {y})");
                        }
                        assert_eq!(buf[(divider_x, y)].symbol(), "│");
                        assert_eq!(buf[(divider_x, y)].bg, palette.sidebar_bg);
                    }
                }
            }
        }
    }
}

#[test]
fn tree_tiny_rows_keep_the_marker_gutter_and_clip_wide_names_before_the_badge() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    snap.agents[1].name = Some("界".repeat(16));
    snap.agents[1].focused = true;
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    s.config.sidebar_right = false;
    s.config.sidebar_min_width = 1;
    show_tree(&mut s, 120, 24);
    s.handle_input_bytes(b"\x02w");
    show_tree(&mut s, 120, 24);
    s.handle_input_bytes(b"\x1b[B");
    for width in 2..=22 {
        s.sidebar_width = width;
        let buf = s.compose(120, 24).unwrap().to_ratatui_buffer().unwrap();
        let r = s.hits.tree_rows[1].0;
        assert_eq!(r.width, width - 1);
        assert_eq!(buf[(r.x, r.y)].symbol(), "┃", "width={width}");
        if r.width >= 2 {
            assert_eq!(buf[(r.x + 1, r.y)].symbol(), ">", "width={width}");
        }
        if r.width >= 3 {
            assert_eq!(buf[(r.x + 2, r.y)].symbol(), "┃", "item scope indicator at col 2");
            assert!(
                !s.tree.rows[1].focused,
                "ambiguous focus flags must not invent input focus"
            );
        }
        for x in r.x..r.right() {
            if buf[(x, r.y)].symbol() == "界" {
                assert!(x + 1 < r.right());
                assert_eq!(buf[(x + 1, r.y)].symbol(), " ");
            }
        }
        assert_eq!(buf[(r.right(), r.y)].symbol(), "│");
    }
}

#[test]
fn folded_machine_status_has_the_header_background_on_both_lines() {
    for palette in [Palette::catppuccin(), Palette::catppuccin_latte()] {
        let mut shell = populated_tree_shell();
        shell.config.palette = palette.clone();
        shell.set_endpoint_catalog(&[remote_profile()]);
        show_tree(&mut shell, 120, 40);
        let toggle = shell
            .hits
            .machines
            .iter()
            .find(|h| h.endpoint_id.is_local())
            .unwrap()
            .collapse_toggle;
        shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: toggle.x,
            row: toggle.y,
            modifiers: KeyModifiers::NONE,
        })]);
        let frame = shell.compose(120, 40).unwrap();
        let machine = shell
            .hits
            .machines
            .iter()
            .find(|h| h.endpoint_id.is_local())
            .unwrap()
            .rect;
        let divider = shell.hits.sidebar_divider.x;
        assert_eq!(machine.height, 2);
        assert!(frame_rows(&frame)[machine.y as usize + 1].contains("2 agents · blocked"));
        let buf = frame.to_ratatui_buffer().unwrap();
        for y in machine.y..machine.bottom() {
            for x in machine.x..machine.right() {
                assert_eq!(
                    buf[(x, y)].bg,
                    palette.sidebar_bg,
                    "index machine is not a second input target ({x},{y})"
                );
            }
            assert_eq!(buf[(divider, y)].bg, palette.sidebar_bg);
        }
        present_shell_test_frame(&mut shell, frame);
        shell.handle_input_bytes(b"\x02w");
        let frame = shell.compose(120, 40).unwrap();
        let machine = shell
            .hits
            .machines
            .iter()
            .find(|h| h.endpoint_id.is_local())
            .unwrap()
            .rect;
        assert!(frame_rows(&frame)[machine.y as usize].contains('>'));
        let buf = frame.to_ratatui_buffer().unwrap();
        for y in machine.y..machine.bottom() {
            for x in machine.x..machine.right() {
                assert_eq!(
                    buf[(x, y)].bg,
                    palette.selection_bg,
                    "selected machine cell ({x},{y})"
                );
            }
            assert_eq!(buf[(divider, y)].bg, palette.sidebar_bg);
        }
    }
}

#[test]
fn light_tree_highlighted_text_meets_contrast_floor() {
    use crate::terminal_theme::RgbColor;
    use ratatui::style::Color;
    let rgb = |color| match color {
        Color::Rgb(r, g, b) => RgbColor { r, g, b },
        _ => panic!("expected an explicit theme color, got {color:?}"),
    };
    let mut failures = Vec::new();
    for width in [18, 36] {
        let mut shell = populated_tree_shell();
        shell.config.palette = Palette::catppuccin_latte();
        shell.sidebar_width = width;
        preview_tree(&mut shell, 1);
        let child = shell.hits.tree_rows[1].0;
        let next = shell.hits.tree_rows[2].0;
        for (down, hovered) in [(false, next), (true, child)] {
            if down {
                shell.handle_input_bytes(b"\x1b[B");
                show_tree(&mut shell, 120, 40);
            }
            shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: hovered.x + 2,
                row: hovered.y,
                modifiers: KeyModifiers::NONE,
            })]);
            let buf = shell.compose(120, 40).unwrap().to_ratatui_buffer().unwrap();
            for rect in [child, next] {
                for y in rect.y..rect.bottom() {
                    for x in rect.x..rect.right() {
                        let cell = &buf[(x, y)];
                        if cell.symbol().trim().is_empty() {
                            continue;
                        }
                        let required = if cell.symbol() == "●" { 3.0 } else { 4.5 };
                        let ratio = rgb(cell.fg).contrast_ratio(rgb(cell.bg));
                        if ratio < required {
                            failures.push(format!(
                                "width={width} ({x},{y}) {:?} {ratio:.2}:1 < {required}:1",
                                cell.symbol()
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join(", "));
}

#[test]
fn narrow_tree_separates_a_clipped_name_from_its_blocked_badge() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    snap.agents[1].name = Some("claude-code-long-name".into());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    s.sidebar_width = 18;
    preview_tree(&mut s, 0);
    let frame = s.compose(120, 40).unwrap();
    let side = s.layout(120, 40).sidebar;
    let (x, y) = cell_symbol_position(&frame, side, "!");
    let buf = frame.to_ratatui_buffer().unwrap();
    assert_eq!(
        buf[(x - 1, y)].symbol(),
        " ",
        "the clipped name runs into its badge"
    );
    assert!(frame_rows(&frame)[y as usize].contains("… !"));
}

#[test]
fn builtin_tree_hover_remains_readable_and_distinct_from_focus_and_selection() {
    use crate::terminal_theme::RgbColor;
    use ratatui::style::Color;
    let rgb = |c| match c {
        Color::Rgb(r, g, b) => RgbColor { r, g, b },
        _ => panic!("expected a known RGB color: {c:?}"),
    };
    let mut s = populated_tree_shell();
    preview_tree(&mut s, 1);
    let focus = s.hits.tree_rows[0].0;
    let selected = s.hits.tree_rows[1].0;
    let hover = s.hits.tree_rows[2].0;
    s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: hover.x + 2,
        row: hover.y,
        modifiers: KeyModifiers::NONE,
    })]);
    let mut errors = Vec::new();
    for &name in crate::config::THEME_NAMES {
        let p = Palette::from_name(name).unwrap();
        s.config.palette = p.clone();
        let buf = s.compose(120, 40).unwrap().to_ratatui_buffer().unwrap();
        assert_eq!(buf[(selected.x, selected.y)].symbol(), "┃");
        assert_eq!(buf[(selected.x + 1, selected.y)].symbol(), ">");
        assert_eq!(buf[(focus.x + 1, focus.y)].symbol(), " ");
        if name != "terminal" {
            assert_eq!(buf[(focus.x, focus.y)].bg, p.active_row_bg);
        }
        // Hover changes the background only; it never underlines.
        assert!(!buf[(hover.x + 1, hover.y)]
            .modifier
            .contains(Modifier::UNDERLINED));
        if name == "terminal" {
            assert_ne!(buf[(hover.x, hover.y)].bg, p.sidebar_bg, "terminal hover keeps a background");
            continue;
        }
        let hover_bg = buf[(hover.x, hover.y)].bg;
        if [buf[(focus.x, focus.y)].bg, buf[(selected.x, selected.y)].bg].contains(&hover_bg) {
            errors.push(format!("{name} hover shares focus or selection"));
        }
        if matches!(name, "one-dark" | "tokyo-night") && hover_bg != p.surface1 {
            errors.push(format!("{name} lost its distinct, readable hover color"));
        }
        for (rect, role) in [(focus, "focus"), (selected, "selection"), (hover, "hover")] {
            for y in rect.y..rect.bottom() {
                for x in rect.x..rect.right() {
                    let c = &buf[(x, y)];
                    if c.symbol().trim().is_empty() || matches!(c.symbol(), "●" | "○" | "·") {
                        continue;
                    }
                    let ratio = rgb(c.fg).contrast_ratio(rgb(c.bg));
                    if ratio < 4.5 {
                        errors.push(format!("{name} {role} text {:?} {ratio:.2}:1", c.symbol()));
                        break;
                    }
                }
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("; "));
}

#[test]
fn highlighted_machine_keeps_semantic_badges_and_disabled_label_colors() {
    let rgb = |c| match c {
        ratatui::style::Color::Rgb(r, g, b) => crate::terminal_theme::RgbColor { r, g, b },
        _ => panic!("expected RGB"),
    };
    let mut same_badges = Palette::catppuccin_latte();
    same_badges.green = same_badges.red;
    for mut palette in [
        Palette::catppuccin(),
        Palette::solarized_light(),
        same_badges,
    ] {
        // Contrast is measurable only for an explicit backdrop, not the host’s default.
        palette.sidebar_bg = palette.panel_bg;
        let mut shell = populated_tree_shell();
        shell.config.palette = palette.clone();
        shell.sidebar_width = 36;
        let profile = remote_profile();
        let remote = ClientEndpointId::Ssh(profile.id.clone());
        shell.set_endpoint_catalog(&[profile]);
        shell.set_endpoint_status(&remote, ClientEndpointStatus::Online);
        shell.set_endpoint_snapshot_for_generation(&remote, 7, shell.snapshot.clone().unwrap());
        assert!(shell.activate_endpoint_projection(&remote));
        for (status, auth, text, color) in [
            (ClientEndpointStatus::Online, false, "●", palette.green),
            (
                ClientEndpointStatus::Connecting,
                false,
                "◐ connecting",
                palette.yellow,
            ),
            (
                ClientEndpointStatus::Reconnecting,
                false,
                "◐ reconnecting",
                palette.yellow,
            ),
            (
                ClientEndpointStatus::Attention,
                false,
                "! error",
                palette.red,
            ),
            (ClientEndpointStatus::Attention, true, "! auth", palette.red),
            (
                ClientEndpointStatus::Disabled,
                false,
                "· disabled",
                palette.overlay0,
            ),
        ] {
            shell.set_endpoint_status(&remote, status);
            shell.set_machine_diagnostic(
                &remote,
                if auth {
                    "Permission denied (keyboard-interactive)"
                } else {
                    ""
                }
                .into(),
            );
            for state in ["focused", "hovered", "selected"] {
                let hovered = state == "hovered";
                show_tree(&mut shell, 120, 40);
                let hit = shell
                    .hits
                    .machines
                    .iter()
                    .find(|h| h.endpoint_id == remote)
                    .unwrap();
                let badge = hit.status_badge;
                let (column, row) = if hovered { (badge.x, badge.y) } else { (0, 0) };
                shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::Moved,
                    column,
                    row,
                    modifiers: KeyModifiers::NONE,
                })]);
                if state == "selected" {
                    shell.mode = ClientShellMode::Navigate;
                    shell.start_tree_selector();
                    for _ in 0..shell.tree.rows.len() {
                        if matches!(shell.tree.selected.as_ref().map(|id| &id.target),Some(ClientNavigatorTarget::Machine {endpoint_id}) if endpoint_id == &remote)
                        {
                            break;
                        }
                        shell.move_tree_selector(1);
                    }
                }
                let frame = shell.compose(120, 40).unwrap();
                let current = shell
                    .hits
                    .machines
                    .iter()
                    .find(|h| h.endpoint_id == remote)
                    .unwrap();
                let badge = current.status_badge;
                let body = current.rect;
                let buf = frame.to_ratatui_buffer().unwrap();
                assert_eq!(
                    (badge.x..badge.right())
                        .map(|x| buf[(x, badge.y)].symbol())
                        .collect::<String>(),
                    text
                );
                for x in badge.x..badge.right() {
                    let cell = &buf[(x, badge.y)];
                    if !cell.symbol().trim().is_empty() {
                        if status != ClientEndpointStatus::Disabled
                            || rgb(color).contrast_ratio(rgb(cell.bg)) >= 4.5
                        {
                            assert_eq!(cell.fg, color, "machine status color {status:?} {state}");
                        }
                        if status == ClientEndpointStatus::Disabled {
                            assert_eq!(
                                cell.bg,
                                buf[(body.x, body.y)].bg,
                                "disabled badge should not outshine the active row"
                            );
                        }
                        assert!(
                            rgb(cell.fg).contrast_ratio(rgb(cell.bg))
                                >= if status == ClientEndpointStatus::Online {
                                    3.0
                                } else {
                                    4.5
                                },
                            "unreadable machine badge {status:?} hover={hovered}"
                        );
                    }
                }
                let (name_x, name_y) = cell_symbol_position(&frame, body, "Build");
                assert_eq!(
                    buf[(body.x, body.y)].symbol(),
                    if state == "selected" { ">" } else { " " }
                );
                for x in name_x..name_x + 5 {
                    let cell = &buf[(x, name_y)];
                    let ratio = rgb(cell.fg).contrast_ratio(rgb(cell.bg));
                    assert!(
                        ratio >= 4.5,
                        "machine label {status:?} {state} {ratio:.2}:1"
                    );
                    if status == ClientEndpointStatus::Disabled
                        && rgb(palette.overlay0).contrast_ratio(rgb(cell.bg)) >= 4.5
                    {
                        assert_eq!(
                            cell.fg, palette.overlay0,
                            "keep a readable disabled label dimmed"
                        );
                    }
                }
                if state == "selected" {
                    shell.handle_input_bytes(b"\x1b");
                }
                if hovered
                    && matches!(
                        status,
                        ClientEndpointStatus::Attention | ClientEndpointStatus::Reconnecting
                    )
                {
                    assert!(buf[(badge.x, badge.y)]
                        .modifier
                        .contains(Modifier::REVERSED));
                }
            }
        }
    }
}

#[test]
fn notebook_aligns_renamed_agent_task_and_colored_workspace_in_terminal_cells() {
    for (icon, width) in [("*", 1), ("界", 2)] {
        let mut shell = populated_tree_shell();
        shell.config.tab_look.icons.insert("pi".into(), icon.into());
        shell.config.sidebar_max_width = 60;
        shell.sidebar_width = 52;
        let mut snap = shell.snapshot.clone().unwrap();
        let mut a = agent("builder", AgentStatus::Working, 3);
        a.terminal_title_stripped = Some("packing crates".into());
        snap.agents.push(a);
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        let frame = shell.compose(120, 30).unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        for (pane, name, task, workspace) in [
            ("pane_1", "builder", "packing crates", "alpha-space"),
            ("alpha-child", "alpha-agent", "checking tests", "alpha-space"),
        ] {
            let rect = shell.hits.tree_rows.iter().find(|(_,id)| matches!(&id.target, ClientNavigatorTarget::Pane{pane_id,..} if pane_id == pane)).unwrap().0;
            let y = rect.y;
            let x = (rect.x..rect.right())
                .find(|&x| buf[(x, y)].symbol() == icon)
                .expect("actual CLI icon before alias");
            let name_x = x + width + 1;
            assert_eq!(buf[(name_x - 1, y)].symbol(), " ");
            let starts_with = |row, text: &str| {
                (name_x..rect.right())
                    .map(|x| buf[(x, row)].symbol())
                    .collect::<String>()
                    .starts_with(text)
            };
            assert!(starts_with(y, name) && starts_with(y + 1, task));
            assert!(buf[(name_x, y)].modifier.contains(Modifier::BOLD));
            // Grouped rows drop the workspace line; the group header names it.
            let header = shell.hits.tree_rows.iter().find(|(_,id)| matches!(&id.target, ClientNavigatorTarget::Workspace{workspace_id,..} if workspace_id == "ws_1")).unwrap().0;
            let ws = cell_symbol_position(&frame, header, workspace);
            assert!(buf[ws].modifier.contains(Modifier::BOLD));
            assert_ne!(buf[ws].fg, buf[(name_x, y + 1)].fg);
            assert_ne!(buf[ws].fg, ratatui::style::Color::Reset);
        }
    }
}

#[test]
fn management_tree_uses_sidebar_workspace_colors_for_labels_and_branches() {
    for palette in [Palette::catppuccin(), Palette::catppuccin_latte(), Palette::terminal()] {
        let mut s = populated_tree_shell();
        s.config.palette = palette;
        s.sidebar_width = 40;
        let sidebar = s.compose(120, 40).unwrap();
        let body = s.hits.workspace_body;
        let sidebar_buf = sidebar.to_ratatui_buffer().unwrap();
        let edge = |frame, name| (body.x, cell_symbol_position(frame, body, name).1);
        let alpha_ink = sidebar_buf[edge(&sidebar, "alpha-space")].fg;
        let beta_ink = sidebar_buf[edge(&sidebar, "beta-space")].fg;
        assert_ne!(alpha_ink, beta_ink);
        preview_tree(&mut s, 0);
        // Select the empty workspace, leaving both populated branches normal.
        s.tree.selected = Some(s.tree.rows.iter().find(|row| row.label == "empty-space").unwrap().id.clone());
        let frame = s.compose(120, 40).unwrap();
        let body = s.hits.workspace_body;
        let buf = frame.to_ratatui_buffer().unwrap();
        for (workspace, agent, expected) in [
            ("alpha-space", "alpha-agent", alpha_ink),
            ("beta-space", "review-beta", beta_ink),
        ] {
            let ws = cell_symbol_position(&frame, body, workspace);
            let name = cell_symbol_position(&frame, body, agent);
            // Focus backgrounds may adjust the hue for contrast. The unfocused
            // beta workspace should match the same normal sidebar ink exactly.
            if workspace == "beta-space" {
                assert_eq!(buf[(body.x, ws.1)].fg, expected);
                assert_ne!(buf[ws].fg, expected, "an inactive name is plain text");
            } else {
                assert_eq!(buf[(body.x, ws.1)].fg, buf[ws].fg, "the active name");
            }
            assert_eq!(buf[(body.x, ws.1)].symbol(), "┃");
            assert_eq!(buf[(body.x, name.1)].symbol(), "┃");
            assert_eq!(buf[(body.x, name.1)].fg, buf[(body.x, name.1 + 1)].fg);
            assert_ne!(buf[(body.x, name.1)].fg, buf[name].fg);
        }
        // Folding does not renumber the remaining workspace colors.
        let id = s.tree.rows.iter().find(|row| row.label == "alpha-space").unwrap().id.clone();
        s.tree.folded.insert(id);
        s.tree.dirty = true;
        let folded = s.compose(120, 40).unwrap();
        let buf = folded.to_ratatui_buffer().unwrap();
        assert_eq!(buf[(body.x, cell_symbol_position(&folded, body, "beta-space").1)].fg, beta_ink);
    }
}

#[test]
fn workspace_colors_qualify_endpoints_and_color_disclosure_and_continuation() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    snap.agents.push(agent("second-alpha", AgentStatus::Idle, 1));
    let first = snap.workspaces.remove(0);
    snap.workspaces.push(first);
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    s.set_endpoint_snapshot_for_generation(&remote, 2, s.snapshot.clone().unwrap());
    s.project_tree();
    let ink = |s: &ClientShellState, endpoint: &ClientEndpointId, ws: &str| {
        s.tree.rows.iter().find(|r| matches!(&r.id.target,
            ClientNavigatorTarget::Workspace { endpoint_id, workspace_id }
            if endpoint_id == endpoint && workspace_id == ws)).and_then(|r| r.workspace_ink)
    };
    // Reordering local ws_1 keeps its stable persisted slot (0); remote assigns independently in its own order.
    assert_eq!(ink(&s, &ClientEndpointId::Local, "ws_1"), Some(0));
    assert_eq!(ink(&s, &remote, "ws_1"), Some(2));
    assert_eq!(ink(&s, &remote, "ws_2"), Some(0));
    s.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
    s.project_tree();
    assert_eq!(ink(&s, &remote, "ws_1"), None);
    s.set_endpoint_catalog(&[]);
    s.sidebar_width = 40;
    let sidebar = s.compose(120, 40).unwrap();
    let expected_ink = sidebar.to_ratatui_buffer().unwrap()[cell_symbol_position(
        &sidebar, s.hits.workspace_body, "alpha-space")].fg;
    preview_tree(&mut s, 0);
    s.tree.selected = Some(s.tree.rows.iter().find(|r| r.label == "empty-space").unwrap().id.clone());
    let frame = s.compose(120, 40).unwrap();
    let buf = frame.to_ratatui_buffer().unwrap();
    let body = s.hits.workspace_body;
    let ws = cell_symbol_position(&frame, body, "alpha-space");
    let disclosure = (body.x..ws.0).find(|&x| buf[(x, ws.1)].symbol() == "\u{f07c}").unwrap();
    assert_eq!(buf[(disclosure, ws.1)].fg, buf[ws].fg);
    let focus_area = Rect::new(body.x, 0, body.width, body.y);
    let focus_workspace = cell_symbol_position(&frame, focus_area, "alpha-space");
    assert_eq!(buf[focus_workspace].fg, expected_ink);
    let edge = (body.x, ws.1);
    assert_eq!(buf[edge].symbol(), "┃");
    let continuation = (edge.0, edge.1 + 1);
    assert_eq!(buf[continuation].symbol(), "┃");
    assert_eq!(buf[continuation].fg, buf[(edge.0, edge.1 + 2)].fg);
}

#[test]
fn notebook_palette_filters_only_the_roster_and_never_redirects_input() {
    let mut s = populated_tree_shell();
    show_tree(&mut s, 120, 30);
    for (command, beta) in [("focus workspace", false), ("all workspaces", true)] {
        s.handle_input_bytes(b"\x02p");
        s.handle_input_bytes(command.as_bytes());
        show_tree(&mut s, 120, 30);
        assert!(s
            .hits
            .palette_rows
            .iter()
            .any(|(_, r)| r.label.eq_ignore_ascii_case(command) && r.disabled.is_none()));
        let input = s.handle_input_bytes(b"\r");
        assert!(input.actions.is_empty() && input.requests.is_empty());
        let text = show_tree(&mut s, 120, 30);
        assert!(text.contains("alpha-agent"));
        assert_eq!(text.contains("review-beta"), beta);
        s.handle_input_bytes(b"\x1b");
        let input = s.handle_input_bytes(b"x");
        assert!(
            matches!(input.requests.as_slice(), [ClientMessage::ClientShellPaneInput{pane_id,..}] if pane_id=="pane_1")
        );
        s.handle_input_bytes(b"\x02w");
        assert_eq!(show_tree(&mut s, 120, 30).contains("beta-space"), beta);
        s.handle_input_bytes(b"\x1b");
        show_tree(&mut s, 120, 30);
    }
}

#[test]
fn notebook_workspace_creation_requires_a_confirmed_nonblank_name() {
    let mut s = populated_tree_shell();
    for cancel in [true, false] {
        show_tree(&mut s, 120, 30);
        let out = s.handle_input_bytes(b"\x02N");
        assert!(out.actions.is_empty() && out.requests.is_empty() && s.overlay.is_some());
        s.handle_input_bytes(b"\x03");
        s.handle_input_bytes(b"  ");
        let blank = s.handle_input_bytes(b"\r");
        assert!(blank.actions.is_empty() && blank.requests.is_empty() && s.overlay.is_some());
        if cancel {
            let out = s.handle_input_bytes(b"\x1b");
            assert!(out.actions.is_empty() && out.requests.is_empty() && s.overlay.is_none());
        } else {
            s.handle_input_bytes(b"demo");
            let out = s.handle_input_bytes(b"\r");
            assert!(
                matches!(out.actions.as_slice(), [ClientShellAction::Endpoint{request,..}] if matches!(&request.method,crate::api::schema::Method::WorkspaceCreate(p) if p.label.as_deref()==Some("demo")))
            );
        }
    }
}

#[test]
fn notebook_scope_follows_the_active_endpoint_not_matching_workspace_ids() {
    let mut s = populated_tree_shell();
    s.sidebar_width = 40; // Compare complete labels, not a stock-width ellipsis.
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    let mut snap = s.snapshot.clone().unwrap();
    snap.agents[1].name = Some("remote worker".into());
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    s.set_endpoint_snapshot_for_generation(&remote, 2, snap);
    show_tree(&mut s, 120, 30);
    s.handle_input_bytes(b"\x02pfocus workspace");
    show_tree(&mut s, 120, 30);
    s.handle_input_bytes(b"\r");
    let text = show_tree(&mut s, 120, 30);
    assert!(
        text.contains("All workspaces")
            && text.contains("alpha-agent")
            && !text.contains("remote worker")
    );
    assert!(s.activate_endpoint_projection(&remote));
    let text = show_tree(&mut s, 120, 30);
    assert!(
        !text.contains("All workspaces")
            && text.contains("remote worker")
            && text.contains("alpha-agent")
    );
}

#[test]
fn notebook_review_scoped_machine_keeps_unfold_and_disconnect_evidence() {
    let mut s = populated_tree_shell();
    s.sidebar_width = 40;
    s.set_endpoint_catalog(&[remote_profile()]);
    s.tree.workspace_only = true;
    s.collapsed_endpoints.insert(ClientEndpointId::Local);
    let text = show_tree(&mut s, 120, 40);
    assert!(text.contains("1 agent · blocked"), "{text}");
    let hit = s
        .hits
        .machines
        .iter()
        .find(|h| h.endpoint_id.is_local())
        .expect("active machine can unfold")
        .collapse_toggle;
    s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: hit.x,
        row: hit.y,
        modifiers: KeyModifiers::NONE,
    })]);
    let text = show_tree(&mut s, 120, 40);
    assert!(text.contains("alpha-agent") && !text.contains("review-beta"));
    s.mark_endpoint_disconnected(&ClientEndpointId::Local);
    let text = show_tree(&mut s, 120, 40);
    assert!(
        text.contains("no live agent data") && !text.contains("alpha-agent"),
        "{text}"
    );
}

#[test]
fn notebook_review_scoped_folded_parent_reports_only_linked_workspace_agents() {
    let mut s = populated_tree_shell();
    s.sidebar_width = 40;
    let mut snap = s.snapshot.clone().unwrap();
    for (i, linked) in [(0, false), (1, true)] {
        snap.workspaces[i].worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: linked,
        });
        snap.workspaces[i].focused = linked;
    }
    snap.focused_workspace_id = Some("ws_2".into());
    s.collapsed_groups.insert("repo".into());
    s.tree.workspace_only = true;
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    let text = show_tree(&mut s, 120, 40);
    assert!(
        text.lines()
            .any(|line| line.contains("alpha-space") && line.contains("1·working")),
        "{text}"
    );
    assert!(!text.contains("2·blocked") && !text.contains("alpha-agent"));
    assert!(s.hits.tree_toggles.iter().any(|(_,id)|matches!(&id.target,ClientNavigatorTarget::Workspace{workspace_id,..} if workspace_id=="ws_1")));
}

#[test]
fn notebook_review_narrow_entries_keep_task_and_workspace_under_the_name() {
    let mut s = populated_tree_shell();
    s.sidebar_width = 22;
    let f = s.compose(120, 40).unwrap();
    let row=s.hits.tree_rows.iter().find(|(_,id)|matches!(&id.target,ClientNavigatorTarget::Pane{pane_id,..} if pane_id=="alpha-child")).unwrap().0;
    assert_eq!(row.height, 2);
    let buf = f.to_ratatui_buffer().unwrap();
    let x = (row.x..row.right())
        .find(|&x| buf[(x, row.y)].symbol() == "a")
        .unwrap();
    assert_eq!(buf[(x, row.y + 1)].symbol(), "c");
    // The workspace is named once, by the group header directly above.
    let header = (row.x..row.right()).map(|x| buf[(x, row.y - 1)].symbol()).collect::<String>();
    assert!(header.contains("alpha"), "{header}");
}

fn sidebar_right_click(s: &mut ClientShellState, endpoint: &ClientEndpointId, pane: &str) {
    let rect = s.hits.tree_rows.iter().find(|(_, id)| matches!(&id.target,
        ClientNavigatorTarget::Pane { endpoint_id, pane_id } if endpoint_id == endpoint && pane_id == pane
    )).unwrap().0;
    let out = s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: rect.x + 6,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(out.actions.is_empty() && out.requests.is_empty());
}

#[test]
fn sidebar_menu_renames_unfocused_terminal_without_touching_agent_or_focus() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    snap.panes[2].label = Some("build shell".into());
    snap.panes[2].right_click_passthrough = true;
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    for cancel in [true, false] {
        show_tree(&mut s, 120, 40);
        sidebar_right_click(&mut s, &ClientEndpointId::Local, "pane_3");
        let text = show_tree(&mut s, 120, 40);
        assert!(text.contains("Rename pane") && text.contains("Clear pane name"));
        assert!(text.contains("Use Apollo right-click menu"));
        assert!(!text.contains("Rename agent") && !text.contains("Swap with focused pane"));
        if cancel {
            assert!(s.handle_input_bytes(b"\x1b").actions.is_empty());
            assert!(s.overlay.is_none());
        }
    }
    let row = s.hits.context_menu_rows[0].0;
    s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: row.x,
        row: row.y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(matches!(&s.overlay, Some(ClientShellOverlay::Rename(p)) if p.input.as_str() == "build shell"));
    let out = s.handle_input_bytes(b"\x03tools\r");
    assert!(matches!(out.actions.as_slice(), [ClientShellAction::Endpoint { expected_generation: Some(1), request, .. }]
        if matches!(&request.method,crate::api::schema::Method::PaneRename(p) if p.pane_id == "pane_3" && p.label.as_deref() == Some("tools")) && s.presented_request_current(request)));
    assert_eq!(s.focused_pane_id().as_deref(), Some("pane_1"));
}

#[test]
fn sidebar_menu_rejects_foreign_unpresented_and_reconnected_rows() {
    let mut s = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let snap = s.snapshot.clone().unwrap();
    s.set_endpoint_snapshot_for_generation(&remote, 17, snap.clone());
    let frame = s.compose(120, 50).unwrap();
    sidebar_right_click(&mut s, &ClientEndpointId::Local, "alpha-child");
    assert!(s.overlay.is_none());
    present_shell_test_frame(&mut s, frame);
    sidebar_right_click(&mut s, &remote, "alpha-child");
    assert!(s.overlay.is_none() && s.visible_endpoint_notice.is_some());
    for prompt in [false, true] {
        let mut s = populated_tree_shell();
        show_tree(&mut s, 120, 50);
        sidebar_right_click(&mut s, &ClientEndpointId::Local, "pane_3");
        assert!(matches!(s.overlay, Some(ClientShellOverlay::ContextMenu(_))));
        if prompt {
            s.handle_input_bytes(b"\r");
            assert!(matches!(s.overlay, Some(ClientShellOverlay::Rename(_))));
        }
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 2, snap.clone());
        let out = s.handle_input_bytes(b"\r");
        assert!(out.actions.is_empty() && out.requests.is_empty() && s.overlay.is_none());
    }
}

#[test]
fn sidebar_menu_refuses_swap_after_focus_moves_and_close_after_reconnect() {
    let mut s = populated_tree_shell();
    show_tree(&mut s, 120, 40);
    sidebar_right_click(&mut s, &ClientEndpointId::Local, "alpha-child");
    assert!(matches!(s.overlay, Some(ClientShellOverlay::ContextMenu(_))));
    let mut snap = s.snapshot.clone().unwrap();
    snap.focused_pane_id = Some("alpha-child".into());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    let out = s.handle_input_bytes(b"\x1b[B\x1b[B\r");
    assert!(out.actions.is_empty() && s.overlay.is_none());

    let mut s = populated_tree_shell();
    s.config.confirm_close = true;
    show_tree(&mut s, 120, 40);
    sidebar_right_click(&mut s, &ClientEndpointId::Local, "pane_3");
    let Some(ClientShellOverlay::ContextMenu(menu)) = &s.overlay else { panic!("pane menu") };
    let close = menu.items().len() - 1;
    let mut out = ClientShellInput::default();
    s.activate_context_menu_item(close, &mut out);
    assert!(out.actions.is_empty() && matches!(s.overlay, Some(ClientShellOverlay::ConfirmClose(_))));
    let snap = s.snapshot.clone().unwrap();
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 2, snap);
    s.accept_close_confirmation(&mut out);
    assert!(out.actions.is_empty() && s.overlay.is_none());
}

#[test]
fn sidebar_menu_temporary_tree_precedes_pane_and_pins_both_swap_requests() {
    let mut s = populated_tree_shell();
    s.sidebar_collapsed = true;
    let mut snap = s.snapshot.clone().unwrap();
    snap.panes[0].right_click_passthrough = true;
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    show_tree(&mut s, 120, 40);
    s.handle_input_bytes(b"\x02w");
    show_tree(&mut s, 120, 40);
    for hit in &mut s.hits.panes { hit.mouse_reporting = true; }
    sidebar_right_click(&mut s, &ClientEndpointId::Local, "alpha-child");
    let text = show_tree(&mut s, 120, 40);
    assert!(text.contains("Rename agent") && text.contains("Swap with focused pane"));
    let out = s.handle_input_bytes(b"\x1b[B\x1b[B\r");
    assert_eq!(out.actions.len(), 2);
    for action in &out.actions {
        assert!(matches!(action, ClientShellAction::Endpoint { expected_generation: Some(1), request, .. } if s.presented_request_current(request)));
    }
}

#[test]
fn mixed_notebook_lists_agents_then_each_plain_terminal_once() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    snap.panes[0].label = Some("build shell".into());
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    shell.sidebar_width = 40;
    let frame = shell.compose(120, 32).unwrap();
    let side = shell.layout(120, 32).sidebar;
    let at = |text| cell_symbol_position(&frame, side, text);
    let agents = at("Agents").1;
    let terms = at("Terminals").1;
    assert!(agents < at("alpha-agent").1 && at("review-beta").1 < terms);
    assert!(at("build shell").1 > terms);
    let pane_hit = |pane: &str| {
        let hits: Vec<_> = shell
            .hits
            .tree_rows
            .iter()
            .filter(|(_, id)| {
                matches!(&id.target,
            ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == pane)
            })
            .collect();
        assert_eq!(hits.len(), 1, "duplicate or missing {pane}");
        hits[0].0
    };
    let buf = frame.to_ratatui_buffer().unwrap();
    let agent = pane_hit("alpha-child");
    let terminal = pane_hit("pane_1");
    assert_eq!((agent.height, terminal.height), (2, 2));
    assert!(buf[cell_symbol_position(&frame, agent, "checking tests")]
        .modifier
        .contains(Modifier::DIM | Modifier::ITALIC));
    assert!(buf[at("build shell")].modifier.contains(Modifier::BOLD));
    // Workspace identity is the column-0 edge now that grouped rows drop the workspace line.
    let edge = |rect: Rect| buf[(rect.x, rect.y)].fg;
    assert_eq!(edge(agent), edge(terminal));
    assert_ne!(edge(agent), edge(pane_hit("pane_2")));
    assert_eq!(buf[(terminal.x + 4, terminal.y)].bg, shell.config.palette.active_row_bg);
    assert_eq!(buf[(agent.x + 4, agent.y)].bg, shell.config.palette.sidebar_bg);
    for id in ["pane_2", "pane_3"] {
        pane_hit(id);
    }
}
#[test]
#[ignore = "manual fixed-geometry notebook scaling check"]
fn notebook_fixed_geometry_scale() {
    use std::{hint::black_box, time::Instant};
    for count in [1, 15] {
        let mut shell = populated_tree_shell();
        shell.sidebar_width = 40;
        let mut s = shell.snapshot.clone().unwrap();
        s.panes.truncate(1);
        s.agents.clear();
        for i in 1..count {
            let mut p = s.panes[0].clone();
            p.pane_id = format!("scale-{i}");
            p.focused = false;
            s.panes.push(p);
        }
        for (i, p) in s.panes.iter().enumerate().step_by(2) {
            let mut a = agent(&format!("worker-{i}"), AgentStatus::Idle, 1);
            a.pane_id = p.pane_id.clone();
            a.tab_id = p.tab_id.clone();
            a.workspace_id = p.workspace_id.clone();
            a.focused = p.focused;
            s.agents.push(a);
        }
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, s);
        shell.compose(120, 40).unwrap();
        let before = shell.tree.rebuilds;
        let t = Instant::now();
        for _ in 0..200 {
            black_box(shell.compose(120, 40).unwrap());
        }
        let paint = t.elapsed().as_micros() / 200;
        assert_eq!(shell.tree.rebuilds, before);
        let t = Instant::now();
        for _ in 0..1000 {
            shell.tree.dirty = true;
            shell.project_tree();
            black_box(&shell.tree);
        }
        let project = t.elapsed().as_nanos() / 1000;
        println!("notebook: {count} populated panes, cached frame {paint} us, dirty projection {project} ns");
    }
}

#[test]
fn mixed_notebook_terminal_hit_expires_when_an_agent_takes_the_pane() {
    let mut shell = populated_tree_shell();
    let frame = shell.compose(120, 32).unwrap();
    present_shell_test_frame(&mut shell, frame);
    let id = shell
        .hits
        .tree_rows
        .iter()
        .find(|(_, id)| {
            matches!(&id.target,
        ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_1")
        })
        .unwrap()
        .1
        .clone();
    assert!(id.current(&shell));
    let mut snap = shell.snapshot.clone().unwrap();
    snap.agents.push(agent("new worker", AgentStatus::Idle, 2));
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    assert!(!id.current(&shell));
    let mut out = ClientShellInput::default();
    shell.accept_tree(&id, &mut out);
    assert!(out.requests.is_empty() && out.actions.is_empty());
}

#[test]
fn workspace_pin_menu_focuses_the_selected_workspace_only_after_snapshot() {
    use crate::input::KeybindAction;
    let mut s = populated_tree_shell();
    s.open_workspace_context_menu("ws_2".into(), 0, 0);
    let Some(ClientShellOverlay::ContextMenu(m)) = &s.overlay else {
        panic!("workspace menu")
    };
    let item = m
        .items()
        .iter()
        .position(|i| i.label == "Focus workspace")
        .unwrap();
    let mut out = ClientShellInput::default();
    s.activate_context_menu_item(item, &mut out);
    assert!(
        matches!(out.actions.as_slice(),[ClientShellAction::Endpoint{request,..}] if matches!(&request.method,crate::api::schema::Method::WorkspaceFocus(t) if t.workspace_id=="ws_2"))
    );
    assert!(s.tree.pin.is_none() && s.tree.pending_pin.is_some());
    assert!(s.handle_input_bytes(b"not yet").requests.is_empty());
    let mut snap = s.snapshot.clone().unwrap();
    snap.revision += 1;
    snap.focused_workspace_id = Some("ws_2".into());
    snap.focused_tab_id = Some("tab_2".into());
    snap.focused_pane_id = Some("pane_2".into());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap.clone());
    assert!(s
        .tree
        .pin
        .as_ref()
        .is_some_and(|p| p.workspace_id == "ws_2"));
    for key in [
        KeybindAction::NextWorkspace,
        KeybindAction::PreviousWorkspace,
        KeybindAction::SwitchWorkspace(0),
        KeybindAction::SwitchWorkspace(2),
    ] {
        let mut out = ClientShellInput::default();
        s.record_binding(crate::input::KeybindMatch::Action(key), &mut out);
        assert!(out.actions.is_empty() && out.requests.is_empty());
    }
    s.open_navigator_overlay();
    let Some(ClientShellOverlay::Navigator(n)) = &s.overlay else {
        panic!()
    };
    let rows = render::client_navigator_rows(&s.endpoints, &s.active_endpoint_id, n);
    assert!(rows.iter().any(|r| r.label == "beta-space"));
    assert!(!rows.iter().any(|r| r.label == "alpha-space"));
    snap.workspaces.retain(|w| w.workspace_id != "ws_2");
    snap.revision += 1;
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    assert!(s.tree.pin.is_none());
    assert!(s.visible_endpoint_notice.is_some());
}

#[test]
fn workspace_launch_refuses_missing_and_ambiguous_names_without_focus() {
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    snap.workspaces[0].label = "duplicate".into();
    snap.workspaces[1].label = "duplicate".into();
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    for (selector, why) in [
        ("no such workspace", "No workspace"),
        ("duplicate", "Ambiguous"),
    ] {
        s.set_launch_workspace(selector.into());
        assert!(s
            .resolve_launch_workspace()
            .err()
            .is_some_and(|e| e.contains(why)));
        assert!(s.tree.pin.is_none() && s.tree.pending_pin.is_none());
    }
}

fn begin_test_pin(s: &mut ClientShellState, ws: &str) -> ClientShellInput {
    let target = s.navigation_target(&ClientEndpointId::Local, ws).unwrap();
    let mut out = ClientShellInput::default();
    s.request_workspace_pin(target, &mut out);
    out
}

#[test]
fn workspace_pin_agent_navigation_filters_before_wrapping_and_indexing() {
    use crate::input::KeybindAction::{
        FocusAgent, NextAgent, NextAgentOnly, PreviousAgent, PreviousAgentOnly,
    };

    for multi in [false, true] {
        let mut s = populated_tree_shell();
        let mut snap = s.snapshot.clone().unwrap();
        snap.agents.insert(0, agent("first", AgentStatus::Idle, 1));
        snap.focused_pane_id = Some("alpha-child".into());
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        if multi {
            let profile = remote_profile();
            let remote = ClientEndpointId::Ssh(profile.id.clone());
            s.set_endpoint_catalog(&[profile]);
            s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
            // Deliberately duplicate IDs on another endpoint: the pin is qualified.
            s.set_endpoint_snapshot_for_generation(&remote, 2, s.snapshot.clone().unwrap());
        }
        begin_test_pin(&mut s, "ws_1");
        assert!(s.tree.pin.is_some());
        for (focused, action, expected) in [
            ("alpha-child", NextAgent, "pane_1"),
            ("pane_1", NextAgent, "alpha-child"),
            ("pane_1", PreviousAgent, "alpha-child"),
            ("alpha-child", PreviousAgent, "pane_1"),
            ("alpha-child", NextAgentOnly, "pane_1"),
            ("pane_1", PreviousAgentOnly, "alpha-child"),
            ("pane_1", FocusAgent(1), "alpha-child"),
        ] {
            let mut snap = s.snapshot.clone().unwrap();
            snap.focused_pane_id = Some(focused.into());
            s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
            if multi {
                assert_eq!(
                    s.relative_endpoint_target(action),
                    Some((ClientEndpointId::Local, ClientEndpointFocusTarget::Pane(expected.into())))
                );
            } else {
                assert!(matches!(
                    s.project_binding_method(action),
                    Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == expected
                ));
            }
        }
        assert!(if multi {
            s.relative_endpoint_target(FocusAgent(2)).is_none()
        } else {
            s.project_binding_method(FocusAgent(2)).is_none()
        });
        // Dropping alpha-child from agents leaves it as a plain terminal in ws_1:
        // NextAgent/PreviousAgent step to it (staying inside ws_1), while agent-only stays on pane_1.
        let mut snap = s.snapshot.clone().unwrap();
        snap.agents.retain(|a| a.pane_id != "alpha-child");
        snap.focused_pane_id = Some("pane_1".into());
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        for action in [NextAgent, PreviousAgent] {
            if multi {
                assert_eq!(s.relative_endpoint_target(action), Some((ClientEndpointId::Local,
                    ClientEndpointFocusTarget::Pane("alpha-child".into()))));
            } else {
                assert!(matches!(s.project_binding_method(action),
                    Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == "alpha-child"));
            }
        }
        for action in [NextAgentOnly, PreviousAgentOnly] {
            if multi {
                assert_eq!(s.relative_endpoint_target(action), Some((ClientEndpointId::Local,
                    ClientEndpointFocusTarget::Pane("pane_1".into()))));
            } else {
                assert!(matches!(s.project_binding_method(action),
                    Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == "pane_1"));
            }
        }
        let mut snap = s.snapshot.clone().unwrap();
        snap.agents.retain(|a| a.workspace_id != "ws_1");
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        for action in [NextAgentOnly, PreviousAgentOnly] {
            assert!(if multi {
                s.relative_endpoint_target(action).is_none()
            } else {
                s.project_binding_method(action).is_none()
            });
        }
        let mut snap = s.snapshot.clone().unwrap();
        snap.panes.retain(|p| p.workspace_id != "ws_1");
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        for action in [NextAgent, PreviousAgent] {
            assert!(if multi {
                s.relative_endpoint_target(action).is_none()
            } else {
                s.project_binding_method(action).is_none()
            });
        }
    }
}

#[test]
fn pinned_palette_navigation_keeps_custom_order_and_ignores_offline_endpoints() {
    for multi in [false, true] {
        let mut s = populated_tree_shell();
        let mut snap = s.snapshot.clone().unwrap();
        snap.agents.push(agent("first", AgentStatus::Idle, 1));
        snap.agent_view_label = Some("custom".into());
        snap.agent_order = vec!["alpha-child".into(), "pane_2".into(), "pane_1".into()];
        snap.focused_pane_id = Some("pane_1".into());
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        if multi {
            let profile = remote_profile();
            let remote = ClientEndpointId::Ssh(profile.id.clone());
            s.set_endpoint_catalog(&[profile]);
            s.set_endpoint_snapshot_for_generation(&remote, 2, s.snapshot.clone().unwrap());
            s.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
        }
        begin_test_pin(&mut s, "ws_1");
        show_tree(&mut s, 120, 30);
        s.handle_input_bytes(b"\x02pnext agent");
        show_tree(&mut s, 120, 30);
        let out = s.handle_input_bytes(b"\r");
        if multi {
            assert!(matches!(out.actions.as_slice(), [ClientShellAction::ActivateEndpoint {
                endpoint_id, target: Some(ClientEndpointFocusTarget::Pane(pane_id)), ..
            }] if endpoint_id == &ClientEndpointId::Local && pane_id == "alpha-child"));
        } else {
            assert!(matches!(out.actions.as_slice(), [ClientShellAction::Endpoint { endpoint_id, request, .. }]
                if endpoint_id == &ClientEndpointId::Local
                    && matches!(&request.method, crate::api::schema::Method::PaneFocus(t) if t.pane_id == "alpha-child")));
        }
        assert!(s.tree.pin.is_some());
    }
}

#[test]
fn custom_agent_arrow_bindings_override_defaults_and_preview_shortcuts() {
    let config: Config = toml::from_str(
        "[keys]\nnext_agent = 'prefix+alt+down'\nprevious_agent = ''\nnext_tab = 'prefix+down'\n"
    ).unwrap();
    assert!(config.collect_diagnostics().is_empty());
    let mut s = populated_tree_shell();
    s.config = ClientShellConfig::from_config_for(&config, true);
    assert_eq!(s.config.apollo_command_key(crate::input::ApolloCommand::IndexNext, "prefix+alt+down"), "");
    let key = crate::input::TerminalKey::new(KeyCode::Down, KeyModifiers::NONE);
    assert!(matches!(crate::input::resolve_prefix_binding(&s.config.keybinds.keybinds, &key),
        Some(crate::input::KeybindMatch::Action(crate::input::KeybindAction::NextTab))));
    let key = crate::input::TerminalKey::new(KeyCode::Up, KeyModifiers::NONE);
    assert!(crate::input::resolve_prefix_binding(&s.config.keybinds.keybinds, &key).is_none());
}

#[test]
fn default_agent_arrows_focus_directly_inside_workspace_pin() {
    use crate::input::KeybindAction::{NextAgent, PreviousAgent};
    let config = Config::default();
    let (keys, diagnostics) = config.live_keybinds_with_diagnostics().unwrap();
    assert!(diagnostics.is_empty());
    for (code, action) in [(KeyCode::Up, PreviousAgent), (KeyCode::Down, NextAgent)] {
        assert!(matches!(
            crate::input::resolve_prefix_binding(
                &keys.keybinds,
                &crate::input::TerminalKey::new(code, KeyModifiers::NONE)
            ),
            Some(crate::input::KeybindMatch::Action(actual)) if actual == action
        ));
    }
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    snap.agents.insert(0, agent("first", AgentStatus::Idle, 1));
    snap.focused_pane_id = Some("alpha-child".into());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    begin_test_pin(&mut s, "ws_1");
    show_tree(&mut s, 120, 30);
    let out = s.handle_input_bytes(b"\x02\x1b[B");
    assert!(matches!(out.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, crate::api::schema::Method::PaneFocus(t) if t.pane_id == "pane_1")));
    assert!(s.tree.index_preview.is_none());
}

#[test]
fn workspace_pin_pending_accepts_detach_but_not_keys_paste_or_images() {
    let mut s = populated_tree_shell();
    begin_test_pin(&mut s, "ws_2");
    assert!(s.handle_input_bytes(b"xx").requests.is_empty());
    assert!(s
        .handle_raw_events(vec![RawInputEvent::Paste("test".into())])
        .requests
        .is_empty());
    assert!(s.handle_input_bytes(b"\x02q").detach);
    assert!(s.clipboard_image_target().is_none());
}

#[test]
fn workspace_pin_queue_cancellation_does_not_revive_on_same_target_retry() {
    let mut s = populated_tree_shell();
    let first = begin_test_pin(&mut s, "ws_2");
    let ClientShellAction::Endpoint { request: old, .. } = &first.actions[0] else {
        panic!()
    };
    assert!(s.presented_request_current(old));
    s.clear_workspace_pin();
    assert!(!s.presented_request_current(old));
    let second = begin_test_pin(&mut s, "ws_2");
    let ClientShellAction::Endpoint { request: new, .. } = &second.actions[0] else {
        panic!()
    };
    assert!(!s.presented_request_current(old));
    s.cancel_endpoint_request(&old.id);
    assert!(s.presented_request_current(new));
}

#[test]
fn workspace_pin_disconnect_and_retirement_release_only_the_affected_window() {
    for retire in [false, true] {
        for ws in ["ws_1", "ws_2"] {
            let mut s = populated_tree_shell();
            let mut other = populated_tree_shell();
            begin_test_pin(&mut other, "ws_1");
            let out = begin_test_pin(&mut s, ws);
            if let Some(ClientShellAction::Endpoint {
                boot_id, request, ..
            }) = out.actions.first()
            {
                s.handle_endpoint_result(
                    boot_id,
                    &request.id,
                    Ok(crate::api::schema::ResponseResult::Ok {}),
                );
            }
            if retire {
                s.retire_endpoint(&ClientEndpointId::Local);
            } else {
                s.mark_endpoint_disconnected(&ClientEndpointId::Local);
            }
            assert!(
                s.tree.pin.is_none() && s.tree.pending_pin.is_none(),
                "{ws}, retire={retire}"
            );
            assert!(s.handle_input_bytes(b"\x02q").detach);
            assert!(other.tree.pin.is_some());
            assert!(
                matches!(other.handle_input_bytes(b"y").requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id,.. }] if pane_id == "pane_1")
            );
        }
    }
}

#[test]
fn workspace_pin_success_without_matching_focus_cannot_fence_input_forever() {
    let mut s = populated_tree_shell();
    let out = begin_test_pin(&mut s, "ws_2");
    let ClientShellAction::Endpoint {
        boot_id, request, ..
    } = &out.actions[0]
    else {
        panic!()
    };
    s.handle_endpoint_result(
        boot_id,
        &request.id,
        Ok(crate::api::schema::ResponseResult::Ok {}),
    );
    assert!(s.tree.pin.is_none() && s.tree.pending_pin.is_some());
    let mut snap = s.snapshot.clone().unwrap();
    snap.revision += 1;
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    assert!(s.tree.pending_pin.is_none() && s.tree.pin.is_none());
    assert!(s.visible_endpoint_notice.is_some());
}

#[test]
fn workspace_pin_remote_notification_and_focusing_worktree_stay_scoped() {
    let mut s = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    s.set_endpoint_snapshot_for_generation(&remote, 2, s.snapshot.clone().unwrap());
    begin_test_pin(&mut s, "ws_1");
    s.visible_notification = Some(ClientVisibleNotification {
        endpoint_id: remote,
        event: SemanticNotification {
            kind: SemanticNotificationKind::Custom,
            title: "elsewhere".into(),
            body: None,
            sound: None,
            agent: None,
            workspace_id: Some("ws_1".into()),
            tab_id: Some("tab_1".into()),
            pane_id: Some("pane_1".into()),
            position: None,
        },
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
    });
    let mut out = ClientShellInput::default();
    s.focus_visible_notification(&mut out);
    assert!(out.actions.is_empty() && s.visible_notification.is_some());
    assert!(!s.push_endpoint_method_with_kind(
        crate::api::schema::Method::WorktreeOpen(crate::api::schema::WorktreeOpenParams {
            focus: true,
            ..Default::default()
        }),
        PendingEndpointKind::Generic,
        &mut out
    ));
    assert!(out.actions.is_empty());
}

#[test]
fn workspace_pin_focused_snapshot_retires_preview() {
    let mut s = populated_tree_shell();
    show_tree(&mut s, 120, 30);
    s.handle_input_bytes(b"\x02\x1b[1;3B");
    let preview = s.tree.index_preview.clone().unwrap();
    let ClientNavigatorTarget::Pane { pane_id, .. } = &preview.target else {
        panic!()
    };
    let mut snap = s.snapshot.clone().unwrap();
    let p = snap.panes.iter().find(|p| &p.pane_id == pane_id).unwrap();
    snap.focused_workspace_id = Some(p.workspace_id.clone());
    snap.focused_tab_id = Some(p.tab_id.clone());
    snap.focused_pane_id = Some(p.pane_id.clone());
    snap.revision += 1;
    let mut surf = surface();
    surf.projection_revision = snap.revision;
    surf.panes[0].pane_id = pane_id.clone();
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    s.set_pane_surface(surf);
    show_tree(&mut s, 120, 30);
    assert!(s.tree.index_preview.is_none());
    assert_eq!(s.tree.focus.as_ref().map(|f| &f.id), Some(&preview));
}

#[test]
fn workspace_pin_missing_snapshot_times_out_and_stale_request_stays_cancelled() {
    let mut s = populated_tree_shell();
    let out = begin_test_pin(&mut s, "ws_2");
    let ClientShellAction::Endpoint { request, .. } = &out.actions[0] else {
        panic!()
    };
    s.tick_workspace_pin(std::time::Instant::now() + std::time::Duration::from_secs(90));
    assert!(s.tree.pending_pin.is_none() && !s.presented_request_current(request));
    assert!(s.visible_endpoint_notice.is_some());
}

#[test]
fn workspace_pin_launch_can_detach_before_first_snapshot() {
    let mut s = populated_tree_shell();
    s.set_launch_workspace("ws_2".into());
    assert!(s.handle_input_bytes(b"not yet").requests.is_empty());
    assert!(s.handle_input_bytes(b"\x02q").detach);
}

#[test]
fn workspace_pin_launch_wait_expires_even_without_the_first_snapshot() {
    let mut s = ClientShellState::new(ClientShellConfig::from_config_for(&legacy_shell_config(), true));
    s.set_launch_workspace("ws_2".into());
    assert!(!s.tick_workspace_pin(std::time::Instant::now()));
    assert!(s.tick_workspace_pin(std::time::Instant::now() + std::time::Duration::from_secs(90)));
    assert!(s.launch_workspace.is_none() && s.visible_endpoint_notice.is_some());
}

#[test]
fn workspace_pin_machine_row_does_not_escape_a_committed_pin() {
    let mut s = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    s.set_endpoint_snapshot_for_generation(&remote, 2, s.snapshot.clone().unwrap());
    begin_test_pin(&mut s, "ws_1");
    s.hits.machines.push(MachineHit {
        rect: Rect::new(0, 0, 20, 1),
        status_badge: Rect::default(),
        collapse_toggle: Rect::default(),
        endpoint_id: remote.clone(),
    });
    let mut out = ClientShellInput::default();
    assert!(s.handle_endpoint_machine_click((3, 0), &mut out));
    assert!(out.actions.is_empty());
    s.mark_endpoint_disconnected(&ClientEndpointId::Local);
    assert!(s.activate_endpoint(remote, &mut out));
    assert!(matches!(
        out.actions.as_slice(),
        [ClientShellAction::ActivateEndpoint { .. }]
    ));
}

fn test_detached_agent(
    terminal_id: &str,
    name: &str,
    origin_workspace_id: Option<&str>,
) -> crate::api::schema::DetachedAgentInfo {
    crate::api::schema::DetachedAgentInfo {
        terminal_id: terminal_id.into(),
        name: Some(name.into()),
        native_session_name: None,
        agent: Some("codex".into()),
        display_agent: None,
        title: None,
        agent_status: "working".into(),
        cwd: "/repo".into(),
        origin_workspace_id: origin_workspace_id.map(str::to_owned),
        origin_tab_label: Some("1".into()),
        origin_pane_id: None,
        agent_session: None,
        detached_at_unix_ms: 1234,
    }
}

#[test]
fn remote_detached_agent_right_click_does_not_target_local() {
    let mut s = populated_tree_shell();
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    s.set_endpoint_catalog(&[profile]);
    s.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let mut remote_snap = snapshot();
    remote_snap.boot_id = "remote-boot".into();
    s.install_endpoint_snapshot(
        &remote,
        2,
        crate::protocol::endpoint::EndpointSnapshot {
            core: remote_snap,
            session_facts: Some(crate::protocol::endpoint::SessionFacts {
                hostname: None,
                tab_focus: Default::default(),
                detached_agents: vec![test_detached_agent(
                    "term_remote_bg",
                    "remote-bg",
                    Some("ws_1"),
                )],
                ..Default::default()
            }),
        },
        false,
    );
    show_tree(&mut s, 120, 40);

    let rect = s
        .hits
        .detached_agents
        .iter()
        .find(|(_, endpoint_id, id)| *endpoint_id == remote && id == "term_remote_bg")
        .expect("remote detached agent hit rect")
        .0;
    let right_click = s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(right_click.repaint);
    assert!(right_click.actions.is_empty());
    assert!(s.overlay.is_none());
    assert!(s
        .visible_endpoint_notice
        .as_ref()
        .is_some_and(|notice| notice.body.contains("Switch to that machine")));

    s.visible_endpoint_notice = None;
    let left_click = s.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(left_click.actions.is_empty());
    assert!(s
        .visible_endpoint_notice
        .as_ref()
        .is_some_and(|notice| notice.body.contains("Switch to that machine")));

    s.open_detached_agent_context_menu(remote, "term_remote_bg".into(), 5, 5);
    let mut menu_out = ClientShellInput::default();
    s.activate_context_menu_item(1, &mut menu_out);
    assert!(menu_out.actions.is_empty());
}

#[test]
fn workspace_pin_scopes_detached_agents_in_roster_and_tree() {
    let mut s = populated_tree_shell();
    let snap = s.snapshot.as_deref().unwrap().clone();
    s.install_endpoint_snapshot(
        &ClientEndpointId::Local,
        1,
        crate::protocol::endpoint::EndpointSnapshot {
            core: snap,
            session_facts: Some(crate::protocol::endpoint::SessionFacts {
                hostname: None,
                tab_focus: Default::default(),
                detached_agents: vec![
                    test_detached_agent("term_a", "bg-alpha", Some("ws_1")),
                    test_detached_agent("term_b", "bg-beta", Some("ws_2")),
                    test_detached_agent("term_none", "bg-unscoped", None),
                ],
                ..Default::default()
            }),
        },
        true,
    );
    show_tree(&mut s, 120, 40);
    assert_eq!(s.tree.roster.detached_agents, 3);

    begin_test_pin(&mut s, "ws_1");
    assert!(s.tree.pin.is_some());
    let rendered = show_tree(&mut s, 120, 40);
    assert!(rendered.contains("bg-alpha"));
    assert!(!rendered.contains("bg-beta"));
    assert!(!rendered.contains("bg-unscoped"));

    let roster_detached: Vec<&str> = s
        .tree
        .roster
        .rows
        .iter()
        .filter_map(|row| match row {
            crate::client::shell::tree::RosterEntry::DetachedAgent { terminal_id, .. } => {
                Some(terminal_id.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(roster_detached, vec!["term_a"]);
    assert_eq!(s.tree.roster.detached_agents, 1);

    let tree_detached: Vec<&str> = s
        .tree
        .rows
        .iter()
        .filter_map(|row| match &row.kind {
            crate::client::shell::tree::RowKind::DetachedAgent { terminal_id, .. } => {
                Some(terminal_id.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(tree_detached, vec!["term_a"]);
}

#[test]
fn workspace_pin_scopes_detached_agent_reattach_and_rejects_cross_workspace_focus() {
    let mut s = populated_tree_shell();
    begin_test_pin(&mut s, "ws_1");
    assert!(s.tree.pin.is_some());

    let mut out = ClientShellInput::default();
    s.request_reattach_detached_agent("term_a".into(), &mut out);
    assert!(matches!(
        out.actions.as_slice(),
        [ClientShellAction::Endpoint { request, .. }]
            if matches!(
                &request.method,
                crate::api::schema::Method::AgentReattach(params)
                    if params.target == "term_a"
                        && params.workspace_id.as_deref() == Some("ws_1")
                        && params.focus
            )
    ));

    for target_ws in [None, Some("ws_2".to_owned())] {
        let mut blocked = ClientShellInput::default();
        assert!(!s.push_endpoint_method_with_kind(
            crate::api::schema::Method::AgentReattach(crate::api::schema::AgentReattachParams {
                target: "term_b".into(),
                workspace_id: target_ws,
                tab_id: None,
                tab_label: None,
                split: None,
                focus: true,
            }),
            PendingEndpointKind::Generic,
            &mut blocked,
        ));
        assert!(blocked.actions.is_empty());
    }

    let mut blocked_tab = ClientShellInput::default();
    assert!(!s.push_endpoint_method_with_kind(
        crate::api::schema::Method::AgentReattach(crate::api::schema::AgentReattachParams {
            target: "term_b".into(),
            workspace_id: None,
            tab_id: Some("tab_2".into()),
            tab_label: None,
            split: None,
            focus: true,
        }),
        PendingEndpointKind::Generic,
        &mut blocked_tab,
    ));
    assert!(blocked_tab.actions.is_empty());

    let mut allowed_nofocus = ClientShellInput::default();
    assert!(s.push_endpoint_method_with_kind(
        crate::api::schema::Method::AgentReattach(crate::api::schema::AgentReattachParams {
            target: "term_b".into(),
            workspace_id: Some("ws_2".into()),
            tab_id: None,
            tab_label: None,
            split: None,
            focus: false,
        }),
        PendingEndpointKind::Generic,
        &mut allowed_nofocus,
    ));
    assert_eq!(allowed_nofocus.actions.len(), 1);
}

#[test]
fn prefix_arrows_cycle_agents_and_terminals_skip_folded_and_reveal_target() {
    use crate::input::KeybindAction::{NextAgent, PreviousAgent};

    let mut s = populated_tree_shell();
    // populated_tree_shell has:
    //   ws_1: agent alpha-child, terminal pane_1
    //   ws_2: agent pane_2
    //   ws_3: terminal pane_3
    // Everyday sidebar drawn order: alpha-child, pane_2, pane_1, pane_3.
    show_tree(&mut s, 120, 40);
    let expected_order = ["alpha-child", "pane_2", "pane_1", "pane_3"];
    for (idx, &from) in expected_order.iter().enumerate() {
        let mut snap = s.snapshot.clone().unwrap();
        snap.focused_pane_id = Some(from.into());
        s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        let next_expected = expected_order[(idx + 1) % expected_order.len()];
        let prev_expected = expected_order[(idx + expected_order.len() - 1) % expected_order.len()];
        assert!(
            matches!(
                s.project_binding_method(NextAgent),
                Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == next_expected
            ),
            "NextAgent from {from} should target {next_expected}, got {:?}",
            s.project_binding_method(NextAgent)
        );
        assert!(
            matches!(
                s.project_binding_method(PreviousAgent),
                Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == prev_expected
            ),
            "PreviousAgent from {from} should target {prev_expected}, got {:?}",
            s.project_binding_method(PreviousAgent)
        );
    }

    // Folding ws_2 skips pane_2.
    let ws2_id = s
        .tree
        .rows
        .iter()
        .find(|r| {
            matches!(&r.id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_2")
        })
        .unwrap()
        .id
        .clone();
    let mut out = ClientShellInput::default();
    s.fold_tree(&ws2_id, true, &mut out);
    let mut snap = s.snapshot.clone().unwrap();
    snap.focused_pane_id = Some("alpha-child".into());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    assert!(
        matches!(
            s.project_binding_method(NextAgent),
            Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == "pane_1"
        ),
        "folded ws_2 must be skipped: {:?}",
        s.project_binding_method(NextAgent)
    );

    // Unfold ws_2 and verify offscreen terminal reveal updates workspace_scroll.
    let mut out = ClientShellInput::default();
    s.fold_tree(&ws2_id, false, &mut out);
    let mut snap = s.snapshot.clone().unwrap();
    snap.focused_pane_id = Some("pane_1".into());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    s.workspace_scroll = 0;
    s.compose(120, 10).unwrap();
    assert!(
        !s.hits
            .tree_rows
            .iter()
            .any(|(_, id)| matches!(&id.target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_3")),
        "pane_3 starts offscreen in a short viewport"
    );
    let method = s.endpoint_method_for_action(NextAgent);
    assert!(matches!(
        method,
        Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == "pane_3"
    ));
    s.compose(120, 10).unwrap();
    assert!(
        s.hits
            .tree_rows
            .iter()
            .any(|(_, id)| matches!(&id.target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_3")),
        "cycling to an offscreen terminal must reveal it in workspace_scroll"
    );
}

#[test]
fn agent_only_palette_commands_skip_terminals_are_unbound_and_bindable() {
    use crate::input::KeybindAction::{NextAgentOnly, PreviousAgentOnly};

    // Unbound by default, bindable via [keys].
    let default_keys = Config::default().keybinds();
    assert!(default_keys.next_agent_only.bindings.is_empty());
    assert!(default_keys.previous_agent_only.bindings.is_empty());

    let custom: Config = toml::from_str(
        "[keys]\nnext_agent_only = 'prefix+alt+n'\nprevious_agent_only = 'prefix+alt+p'\n",
    )
    .unwrap();
    assert!(custom.collect_diagnostics().is_empty());
    let kb = custom.keybinds();
    assert!(matches!(
        crate::input::resolve_prefix_binding(
            &kb,
            &crate::input::TerminalKey::new(KeyCode::Char('n'), KeyModifiers::ALT)
        ),
        Some(crate::input::KeybindMatch::Action(NextAgentOnly))
    ));
    assert!(matches!(
        crate::input::resolve_prefix_binding(
            &kb,
            &crate::input::TerminalKey::new(KeyCode::Char('p'), KeyModifiers::ALT)
        ),
        Some(crate::input::KeybindMatch::Action(PreviousAgentOnly))
    ));

    // With agents and terminals present, NextAgentOnly/PreviousAgentOnly skip terminals.
    let mut s = populated_tree_shell();
    let mut snap = s.snapshot.clone().unwrap();
    snap.focused_pane_id = Some("alpha-child".into());
    s.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    assert!(matches!(
        s.project_binding_method(NextAgentOnly),
        Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == "pane_2"
    ));
    assert!(matches!(
        s.project_binding_method(PreviousAgentOnly),
        Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == "pane_2"
    ));

    // Management view follows workspace-grouped order: ws_1 agent, ws_1 terminal, ws_2 agent, ws_3 terminal.
    preview_tree(&mut s, 0);
    assert!(matches!(
        s.project_binding_method(crate::input::KeybindAction::NextAgent),
        Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == "pane_1"
    ));

    // A stale collapsed_endpoints entry on a single healthy online endpoint (where no
    // machine header is rendered) must not hide targets from prefix+Up/Down cycling.
    let mut single = populated_tree_shell();
    single.collapsed_endpoints.insert(ClientEndpointId::Local);
    show_tree(&mut single, 120, 40);
    assert!(matches!(
        single.project_binding_method(crate::input::KeybindAction::NextAgent),
        Some(crate::api::schema::Method::PaneFocus(t)) if t.pane_id == "pane_3"
    ));
}

