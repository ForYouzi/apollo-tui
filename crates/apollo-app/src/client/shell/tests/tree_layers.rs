use super::*;
use crate::client::shell::render::sidebar::SidebarIcons;
use ratatui::style::Color;

#[test]
fn sidebar_default_width_is_40_without_overrides_and_still_clamps_on_small_screens() {
    let config = crate::config::Config::default();
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&config));
    shell.set_snapshot(Box::new(snapshot()));
    shell.sidebar_collapsed = false;
    shell.compose(160, 40).unwrap();
    assert_eq!(shell.sidebar_width, 40);
    assert_eq!(shell.layout(160, 40).sidebar.width, 40);
    assert_eq!(shell.config.sidebar_max_width, 64);
    let narrow = shell.layout(30, 20);
    assert!(narrow.sidebar.width < 30);
}

#[test]
fn compact_grouped_items_keep_reveal_and_footer_bounds_in_short_views() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        let mut snap = shell.snapshot.clone().unwrap();
        for i in 0..15 {
            let mut worker = snap.agents[1].clone();
            worker.name = Some(format!("gap-worker-{i}"));
            worker.pane_id = format!("gap-{i}");
            snap.agents.push(worker);
        }
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        if management { preview_tree(&mut shell, 0); }
        shell.compose(120, 12).unwrap();
        assert!(item_row(&shell, "gap-14").is_none());
        shell.reveal_endpoint_agent(&ClientEndpointId::Local, "gap-14", shell.hits.agent_body.height);
        shell.compose(120, 12).unwrap();
        let target = item_row(&shell, "gap-14").expect("compact reveal reaches last item");
        assert_eq!(target.height, 2);
        // Exercise both existing reveal paths, not only reveal_endpoint_agent.
        shell.workspace_scroll = 0;
        if management {
            shell.tree.selected = shell.tree.rows.iter().find(|row| matches!(&row.id.target,
                ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "gap-14")).map(|row| row.id.clone());
            shell.reveal_navigation_workspace = true;
        } else {
            shell.tree.index_preview = None;
            shell.preview_index_agent(true);
        }
        shell.compose(120, 12).unwrap();
        let selected = if management { shell.tree.selected.as_ref() } else { shell.tree.index_preview.as_ref() }.unwrap();
        assert!(shell.hits.tree_rows.iter().any(|(rect, id)| id == selected && rect.height == 2));
        if !management {
            shell.workspace_scroll = 0;
            shell.reveal_navigation_workspace = true;
            shell.compose(120, 12).unwrap();
            let selected = shell.tree.index_preview.as_ref().unwrap();
            assert!(shell.hits.tree_rows.iter().any(|(rect, id)| id == selected && rect.height == 2));
        }
        for height in 1..=13 {
            let buf = shell.compose(120, height).unwrap().to_ratatui_buffer().unwrap();
            let body = shell.hits.workspace_body;
            // The fixed heading above the list names the machine.
            for (hit, _) in shell.hits.tree_rows.iter().filter(|(hit, _)| hit.y >= body.y) {
                assert_eq!(hit.intersection(body), *hit, "management={management}, height={height}");
            }
            if !body.is_empty() {
                for x in body.x..body.right() {
                    assert_eq!(buf[(x, body.bottom())].bg, shell.config.palette.sidebar_bg, "footer contains a card");
                }
            }
        }
    }
}

#[test]
fn section_gap_preserves_sorting_and_endpoint_boundaries() {
    use crate::protocol::endpoint::{EndpointSnapshot, SessionFacts};
    use crate::client::shell::tree::RosterEntry;
    for custom in [false, true] {
        let mut shell = populated_tree_shell();
        shell.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
        let mut snap = shell.snapshot.clone().unwrap();
        snap.agents.push(agent("builder", AgentStatus::Blocked, 9));
        let mut terminal = snap.panes[0].clone();
        terminal.pane_id = "plain-two".into();
        terminal.focused = false;
        snap.panes.push(terminal);
        if custom {
            snap.agent_view_label = Some("manual".into());
            snap.agent_order = vec!["pane_2".into(), "alpha-child".into(), "pane_1".into()];
        }
        let profile = remote_profile();
        let remote = ClientEndpointId::Ssh(profile.id.clone());
        shell.set_endpoint_catalog(&[profile]);
        shell.set_endpoint_status(&remote, ClientEndpointStatus::Online);
        shell.set_endpoint_snapshot_for_generation(&remote, 2, snap.clone());
        shell.install_endpoint_snapshot(&ClientEndpointId::Local, 1, EndpointSnapshot {
            core: *snap,
            session_facts: Some(SessionFacts {
                detached_agents: vec![test_detached_agent("bg-1", "background", Some("ws_1"))],
                ..Default::default()
            }),
        }, true);
        shell.compose(120, 100).unwrap();
        let roster = &shell.tree.roster;
        let mut local_agents = Vec::new();
        let mut saw_detached = false;
        let mut saw_terminals = false;
        for (i, row) in roster.rows.iter().enumerate() {
            let gap = roster.gaps[i];
            if let RosterEntry::Agent(pane, ..) = row {
                if pane.id.target.endpoint().is_local() {
                    if let ClientNavigatorTarget::Pane { pane_id, .. } = &pane.id.target {
                        local_agents.push(pane_id.as_str());
                    }
                }
            }
            saw_detached |= matches!(row, RosterEntry::DetachedAgent { .. });
            saw_terminals |= matches!(row, RosterEntry::Title(title) if title.terminals);
            let siblings = row.pane().zip(roster.rows.get(i + 1).and_then(RosterEntry::pane));
            if let Some((a, b)) = siblings {
                assert_eq!(gap, 0);
                assert_eq!(a.id.target.endpoint(), b.id.target.endpoint());
                if a.workspace == b.workspace {
                    let a = shell.hits.tree_rows.iter().find(|(_, id)| id == &a.id).unwrap().0;
                    let b = shell.hits.tree_rows.iter().find(|(_, id)| id == &b.id).unwrap().0;
                    assert_eq!(b.y, a.bottom());
                }
            } else {
                assert_eq!(gap, u16::from(matches!(roster.rows.get(i + 1), Some(RosterEntry::Title(_)))), "only a section gap before a title");
            }
        }
        assert!(saw_detached && saw_terminals);
        let expected = if custom {
            vec!["pane_2", "alpha-child", "pane_1"]
        } else {
            vec!["alpha-child", "pane_1", "pane_2"]
        };
        assert_eq!(local_agents, expected, "custom={custom}");
        preview_tree(&mut shell, 0);
        shell.compose(120, 100).unwrap();
        assert!(shell.tree.view_gaps(false).iter().all(|gap| *gap == 0));
    }
}

#[test]
fn v024_grouped_agents_and_terminals_are_adjacent_in_both_views() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        let mut snap = shell.snapshot.clone().unwrap();
        snap.agents.push(agent("builder", AgentStatus::Working, 9));
        for id in ["plain-a", "plain-b"] {
            let mut pane = snap.panes[0].clone();
            pane.pane_id = id.into();
            pane.focused = false;
            snap.panes.push(pane);
        }
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        if management { preview_tree(&mut shell, 0); }
        shell.compose(120, 60).unwrap();
        for pair in [["alpha-child", "pane_1"], ["plain-a", "plain-b"]] {
            let mut rects = pair.map(|id| item_row(&shell, id).unwrap());
            rects.sort_by_key(|r| r.y);
            assert_eq!(rects[1].y, rects[0].bottom(), "management={management}, pair={pair:?}");
            assert_eq!((rects[0].height, rects[1].height), (2, 2));
        }
    }
}

#[test]
fn v024_terminals_has_one_blank_noninteractive_row_above() {
    for empty_agents in [false, true] {
        for folded in [false, true] {
            let mut shell = populated_tree_shell();
            if empty_agents {
                let mut snap = shell.snapshot.clone().unwrap();
                snap.agents.clear();
                shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
            }
            shell.compose(120, 60).unwrap();
            if folded {
                let toggle = workspace_toggle(&shell, "ws_1");
                press(&mut shell, toggle.x, toggle.y);
            }
            let frame = shell.compose(120, 60).unwrap();
            let body = shell.hits.workspace_body;
            let (_, heading) = cell_symbol_position(&frame, body, "Terminals");
            let buffer = frame.to_ratatui_buffer().unwrap();
            let blank = heading - 1;
            let line = |y| (body.x..body.right()).map(|x| buffer[(x, y)].symbol()).collect::<String>();
            assert!(line(blank).trim().is_empty(), "empty={empty_agents}, folded={folded}: {}", line(blank));
            assert!(!line(blank - 1).trim().is_empty(), "exactly one blank");
            assert!(!line(heading + 1).trim().is_empty(), "no blank below heading");
            for x in body.x..body.right() { assert_eq!(buffer[(x, blank)].bg, shell.config.palette.sidebar_bg); }
            assert!(shell.hits.tree_rows.iter().all(|(r, _)| blank < r.y || blank >= r.bottom()));
            assert!(shell.hits.tree_toggles.iter().all(|(r, _)| blank < r.y || blank >= r.bottom()));
            assert!(press(&mut shell, body.x + 5, blank).requests.is_empty());
        }
    }
}

#[test]
fn v024_section_separator_scrolls_off_and_terminal_reveal_crosses_it() {
    use crate::client::shell::tree::RosterEntry;
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    for i in 0..15 {
        let mut pane = snap.panes[0].clone();
        pane.pane_id = format!("plain-{i}");
        pane.focused = false;
        snap.panes.push(pane);
    }
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    shell.compose(120, 12).unwrap();
    let heading_index = shell.tree.roster.rows.iter().position(|row| matches!(row, RosterEntry::Title(title) if title.terminals)).unwrap();
    shell.workspace_scroll = heading_index;
    shell.reveal_navigation_workspace = false;
    let frame = shell.compose(120, 12).unwrap();
    let body = shell.hits.workspace_body;
    assert_eq!(shell.workspace_scroll, heading_index);
    assert_eq!(cell_symbol_position(&frame, body, "Terminals").1, body.y);
    shell.workspace_scroll = 0;
    shell.compose(120, 12).unwrap();
    assert!(item_row(&shell, "plain-14").is_none());
    shell.reveal_endpoint_agent(&ClientEndpointId::Local, "plain-14", body.height);
    shell.compose(120, 12).unwrap();
    let rect = item_row(&shell, "plain-14").expect("terminal below section separator is revealed");
    assert_eq!(rect.height, 2);
    assert_eq!(rect.intersection(shell.hits.workspace_body), rect);
}

#[test]
fn v024_width_defaults_to_40_and_preserves_explicit_reload_widths() {
    for (input, expected) in [
        ("", 40),
        ("[ui]\nsidebar_width=56\n", 56),
        ("[ui]\nsidebar_width=28\n", 28),
    ] {
        let config = crate::config::config_with_apollo_for_test(input);
        assert_eq!(config.ui.sidebar_width, expected);
        let mut shell_config = ClientShellConfig::from_config(&config);
        assert_eq!(shell_config.sidebar_width, expected);
        shell_config.apply_live_config(&config, &[], &[]);
        assert_eq!(shell_config.sidebar_width, expected);
    }
}

#[test]
fn v024_workspace_headers_preserve_real_case_and_unicode() {
    for management in [false, true] {
        for label in ["Apollo-Tui", "straße-项目", "ALREADY-UPPER"] {
            let mut shell = populated_tree_shell();
            let mut snap = shell.snapshot.clone().unwrap();
            snap.workspaces[0].label = label.into();
            shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
            if management { preview_tree(&mut shell, 0); }
            let frame = shell.compose(120, 40).unwrap();
            let rect = workspace_header(&shell, "ws_1");
            let buffer = frame.to_ratatui_buffer().unwrap();
            let mut x = rect.x + 4;
            for ch in label.chars() {
                assert_eq!(buffer[(x, rect.y)].symbol(), ch.to_string());
                assert!(buffer[(x, rect.y)].modifier.contains(Modifier::BOLD));
                x += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
            }
            assert_eq!(shell.snapshot.as_ref().unwrap().workspaces[0].label, label);
        }
    }
}

const OPEN: &str = "\u{f07c}";
const CLOSED: &str = "\u{f07b}";
const ASCII: &str = "[apollo.ui.sidebar_icons]\nfolder_open = \"[-]\"\nfolder_closed = \"[+]\"\n";

fn icons_from(overrides: &str) -> SidebarIcons {
    ClientShellConfig::from_config(&legacy_shell_config_with(overrides)).sidebar_icons
}

fn add_empty_workspace(shell: &mut ClientShellState) {
    let mut snap = shell.snapshot.clone().unwrap();
    let mut ws = snap.workspaces[0].clone();
    ws.workspace_id = "ws_4".into();
    ws.label = "bare-space".into();
    ws.focused = false;
    snap.workspaces.push(ws);
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
}

fn workspace_header(shell: &ClientShellState, workspace: &str) -> Rect {
    shell
        .hits
        .tree_rows
        .iter()
        .find(|(_, id)| {
            matches!(&id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == workspace)
        })
        .unwrap_or_else(|| panic!("missing workspace header {workspace}"))
        .0
}

fn item_row(shell: &ClientShellState, pane: &str) -> Option<Rect> {
    shell
        .hits
        .tree_rows
        .iter()
        .find(|(_, id)| {
            matches!(&id.target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == pane)
        })
        .map(|(rect, _)| *rect)
}

fn press(shell: &mut ClientShellState, column: u16, row: u16) -> ClientShellInput {
    shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })])
}

fn workspace_toggle(shell: &ClientShellState, workspace: &str) -> Rect {
    shell
        .hits
        .tree_toggles
        .iter()
        .find(|(_, id)| {
            matches!(&id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == workspace)
        })
        .unwrap_or_else(|| panic!("missing fold toggle for {workspace}"))
        .0
}

fn slants() -> Option<[String; 2]> {
    Some(["\u{e0ba}".into(), "\u{e0bc}".into()])
}

#[test]
fn tree_layers_workspace_header_is_a_pill_on_a_lighter_row() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        shell.config.tab_look.caps = slants();
        if management {
            preview_tree(&mut shell, 0);
            shell.tree.selected = Some(shell.tree.rows.last().unwrap().id.clone());
        }
        let frame = shell.compose(120, 40).unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        let [strip, ..] = shell.tree.highlights.backgrounds();
        let mut fills = Vec::new();
        for (workspace, label) in [("ws_1", "alpha-space"), ("ws_2", "beta-space")] {
            let header = workspace_header(&shell, workspace);
            let row = (header.x..header.right())
                .map(|x| buf[(x, header.y)].symbol())
                .collect::<String>();
            assert!(
                row.starts_with(&format!("\u{e0ba} {OPEN} {label} \u{e0bc}"))
                    && row.ends_with("main  "),
                "management={management}: {row}"
            );
            let fill = buf[(header.x + 1, header.y)].bg;
            let end = header.x + 5 + label.len() as u16;
            for x in header.x + 1..end {
                assert_eq!(buf[(x, header.y)].bg, fill, "{label} {x}");
            }
            for cap in [header.x, end] {
                assert_eq!((buf[(cap, header.y)].fg, buf[(cap, header.y)].bg), (fill, strip));
            }
            assert_eq!(buf[(header.right() - 1, header.y)].bg, strip);
            assert!(buf[(header.x + 4, header.y)].modifier.contains(Modifier::BOLD));
            fills.push(fill);
        }
        assert_eq!(fills[1], {
            // Dimmed: 30% of the workspace color on the panel color.
            let (Color::Rgb(r, g, b), Color::Rgb(br, bg, bb)) =
                (shell.config.palette.green, shell.config.palette.panel_bg)
            else {
                panic!("RGB theme")
            };
            let part = |c: u8, base: u8| {
                (f32::from(base) + (f32::from(c) - f32::from(base)) * 0.3).round() as u8
            };
            Color::Rgb(part(r, br), part(g, bg), part(b, bb))
        });
        assert_ne!(fills[0], fills[1]);
    }
}

#[test]
fn tree_layers_only_the_section_with_the_focus_has_a_bright_pill() {
    let mut shell = populated_tree_shell();
    let headers = |shell: &mut ClientShellState| {
        let buf = shell.compose(120, 40).unwrap().to_ratatui_buffer().unwrap();
        shell
            .hits
            .tree_rows
            .iter()
            .filter(|(_, id)| matches!(&id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_1"))
            .map(|(rect, _)| buf[(rect.x + 1, rect.y)].bg)
            .collect::<Vec<_>>()
    };
    // `alpha-space` has an agent and a terminal; the terminal has the focus.
    let bright = shell.config.palette.mauve;
    let [agents, terminals] = headers(&mut shell)[..] else { panic!("two headers") };
    assert_ne!(agents, bright);
    assert_eq!(terminals, bright);
    focus_pane(&mut shell, 1, "alpha-child");
    let [agents, terminals] = headers(&mut shell)[..] else { panic!("two headers") };
    assert_eq!(agents, bright);
    assert_ne!(terminals, bright);
}

#[test]
fn tree_layers_the_active_entry_has_a_tint_and_a_wide_edge_in_both_views() {
    for management in [false, true] {
        for right in [true, false] {
            let mut shell = populated_tree_shell();
            shell.config.sidebar_right = right;
            shell.sidebar_width = 40;
            focus_pane(&mut shell, 1, "alpha-child");
            if management {
                preview_tree(&mut shell, 0);
                shell.tree.selected = Some(shell.tree.rows.last().unwrap().id.clone());
            }
            let frame = shell.compose(120, 40).unwrap();
            let buf = frame.to_ratatui_buffer().unwrap();
            let context = format!("management={management} right={right}");
            let tint = shell.tree.highlights.active_background();
            let row = item_row(&shell, "alpha-child").unwrap();
            assert_eq!(row.height, 2);
            for y in row.y..row.bottom() {
                for x in row.x..row.right() {
                    assert_eq!(buf[(x, y)].bg, tint, "{context} {x},{y}");
                }
                let edge = &buf[(row.x, y)];
                assert_eq!((edge.symbol(), edge.fg), ("▌", shell.config.palette.mauve), "{context}");
            }
            assert_eq!(cell_symbol_position(&frame, row, "alpha-agent"), (row.x + 5, row.y));
            assert_eq!(cell_symbol_position(&frame, row, "Needs you · ≥0m"), (row.x + 5, row.y + 1));
            if row.right() < buf.area.right() {
                assert_ne!(buf[(row.right(), row.y)].bg, tint, "{context}");
            }
        }
    }
}

#[test]
fn an_idle_agent_is_quiet_until_it_is_selected() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    for agent in &mut snap.agents {
        agent.agent_status = AgentStatus::Idle;
    }
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    let look = |shell: &mut ClientShellState| {
        let frame = shell.compose(120, 40).unwrap();
        let row = item_row(shell, "alpha-child").unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        ["alpha-agent", "Idle"].map(|text| buf[cell_symbol_position(&frame, row, text)].fg)
    };
    let palette = shell.config.palette.clone();
    let [name, word] = look(&mut shell);
    assert_ne!(name, palette.text);
    assert_ne!(word, palette.green, "green is for what is done or works");
    focus_pane(&mut shell, 1, "alpha-child");
    assert_eq!(look(&mut shell)[0], palette.text);
}

#[test]
fn times_draw_the_screen_again_at_most_twice_a_minute() {
    let mut shell = populated_tree_shell();
    // Their minutes are full 5 and 20 seconds from now.
    shell.endpoints[0].facts = None;
    let ages = [("alpha-child".to_owned(), 55_000), ("pane_2".to_owned(), 40_000)].into();
    let now = std::time::Instant::now();
    shell.tree.times.get_mut(&ClientEndpointId::Local).unwrap().told(&ages, now);
    shell.tree.dirty = true;
    shell.compose(120, 40).unwrap();
    let after = |seconds| now + std::time::Duration::from_secs(seconds);
    assert!(!shell.tick_tree_age(after(4)));
    // What a pane printed draws them too, and puts nothing off.
    shell.compose(120, 40).unwrap();
    assert!(shell.tick_tree_age(after(6)));
    shell.compose(120, 40).unwrap();
    assert!(!shell.tick_tree_age(after(34)), "the other one waits for the next half minute");
    assert!(shell.tick_tree_age(after(37)));
}

#[test]
fn by_priority_a_child_says_its_workspace_only_when_nobody_above_does() {
    use crate::protocol::endpoint::{SessionFacts, Starter};
    let mut shell = populated_tree_shell();
    shell.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    let mut second = |starter: &str| {
        let starter = Starter { id: starter.into(), name: "it".into() };
        shell.endpoints[0].facts = Some(std::sync::Arc::new(SessionFacts {
            children: [("pane_2".to_owned(), starter)].into(),
            ..Default::default()
        }));
        shell.tree.dirty = true;
        let frame = shell.compose(140, 40).unwrap();
        let rect = item_row(&shell, "pane_2").unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        (rect.x..rect.right()).map(|x| buf[(x, rect.y + 1)].symbol()).collect::<String>()
    };
    assert!(!second("alpha-child").contains("beta"), "its starter is above it");
    assert!(second("a-shell").contains("beta"), "a shell is not in the list of agents");
}

#[test]
fn a_rename_box_starts_only_with_a_name_that_a_person_gave() {
    use crate::api::schema::Method;
    for given in [false, true] {
        let mut shell = populated_tree_shell();
        let mut snap = shell.snapshot.clone().unwrap();
        let focused = snap.focused_tab_id.clone().unwrap();
        let tab = snap.tabs.iter_mut().find(|tab| tab.tab_id == focused).unwrap();
        (tab.label, tab.custom_label) = ("Fix the login".into(), given);
        let mine = snap.focused_workspace_id.clone().unwrap();
        let space = snap.workspaces.iter_mut().find(|space| space.workspace_id == mine).unwrap();
        (space.label, space.custom_label) = ("storefront".into(), given);
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        type Open = fn(&mut ClientShellState);
        let boxes: [(Open, &str); 2] = [
            (ClientShellState::open_rename_tab_overlay, "Fix the login"),
            (ClientShellState::open_rename_workspace_overlay, "storefront"),
        ];
        for (open, name) in boxes {
            open(&mut shell);
            let Some(ClientShellOverlay::Rename(rename)) = &shell.overlay else {
                panic!("no box");
            };
            assert_eq!(rename.input.trim(), if given { name } else { "" });
            let saved = shell.handle_input_bytes(b"\r");
            assert_eq!(saved.actions.is_empty(), !given, "Enter alone gives no name");
            // The same words from a person are a name of their own.
            open(&mut shell);
            shell.handle_input_bytes(&[0x15]);
            shell.handle_input_bytes(name.as_bytes());
            let saved = shell.handle_input_bytes(b"\r");
            let [ClientShellAction::Endpoint { request, .. }] = &saved.actions[..] else {
                panic!("{name} was not given");
            };
            match &request.method {
                Method::TabRename(params) => assert_eq!(params.label, name),
                Method::WorkspaceRename(params) => assert_eq!(params.label, name),
                other => panic!("{other:?}"),
            }
        }
    }
}

#[test]
fn by_priority_the_workspace_stands_in_front_or_behind_the_status() {
    use crate::api::schema::ShownNames;
    let names = |agent: &str, short: &str, given| ShownNames { agent: agent.into(), short: short.into(), given };
    let mut shell = populated_tree_shell();
    shell.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    shell.endpoints[0].facts = Some(std::sync::Arc::new(crate::protocol::endpoint::SessionFacts {
        names: [
            ("alpha-child".to_owned(), names("alpha-space · Command palette styles", "Command palette styles", false)),
            ("pane_2".to_owned(), names("App dev", "App dev", true)),
        ]
        .into(),
        ..Default::default()
    }));
    shell.tree.dirty = true;
    let row = |shell: &mut ClientShellState, width: u16, pane: &str| {
        shell.config.sidebar_max_width = 64;
        shell.sidebar_width = width;
        let frame = shell.compose(140, 40).unwrap();
        let rect = item_row(shell, pane).unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        [rect.y, rect.y + 1].map(|y| {
            let text: String = (rect.x..rect.right()).map(|x| buf[(x, y)].symbol()).collect();
            text.trim_end().chars().skip(5).collect::<String>()
        })
    };
    assert_eq!(row(&mut shell, 56, "alpha-child"), ["alpha-space · Command palette styles", "Needs you · ≥0m"]);
    assert_eq!(row(&mut shell, 28, "alpha-child"), ["alp… · Command pale…", "Needs you · ≥0m"]);
    assert_eq!(row(&mut shell, 56, "pane_2"), ["App dev", "Working · beta-space · ≥0m"]);
    assert_eq!(row(&mut shell, 28, "pane_2"), ["App dev", "Working · bet… · ≥0m"]);
    shell.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Spaces;
    assert_eq!(row(&mut shell, 56, "alpha-child"), ["Command palette styles", "Needs you · ≥0m"]);
    assert_eq!(row(&mut shell, 56, "pane_2"), ["App dev", "Working · ≥0m"]);
}

#[test]
fn tree_layers_folder_cell_is_the_fold_toggle_and_closes_the_folder() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        if management {
            preview_tree(&mut shell, 0);
        } else {
            show_tree(&mut shell, 120, 40);
        }
        let header = workspace_header(&shell, "ws_1");
        let toggle = workspace_toggle(&shell, "ws_1");
        assert_eq!(toggle, Rect::new(header.x + 2, header.y, 1, 1));
        press(&mut shell, toggle.x, toggle.y);
        show_tree(&mut shell, 120, 40);
        let buf = shell.compose(120, 40).unwrap().to_ratatui_buffer().unwrap();
        let header = workspace_header(&shell, "ws_1");
        assert_eq!(
            buf[(header.x + 2, header.y)].symbol(),
            CLOSED,
            "management={management}"
        );
        assert!(
            item_row(&shell, "alpha-child").is_none(),
            "folded workspace hides its items, management={management}"
        );
    }
}

#[test]
fn tree_layers_icon_overrides_keep_built_in_defaults_for_omitted_keys() {
    let defaults = icons_from("");
    assert_eq!(
        (
            defaults.folder_open.as_str(),
            defaults.folder_closed.as_str(),
            defaults.terminal.as_str()
        ),
        (OPEN, CLOSED, ">_"),
        "no config entries still draw every icon"
    );
    let partial = icons_from("[apollo.ui.sidebar_icons]\nfolder_closed = \"[+]\"\n");
    assert_eq!(partial.folder_closed, "[+]");
    assert_eq!(
        partial.folder_open, OPEN,
        "an omitted key keeps its default"
    );
    assert_eq!(partial.terminal, ">_");
    let mut live = ClientShellConfig::from_config(&legacy_shell_config());
    live.apply_live_config(&legacy_shell_config_with(ASCII), &[], &[]);
    assert_eq!(
        live.sidebar_icons,
        icons_from(ASCII),
        "live reload matches startup"
    );
    live.apply_live_config(&legacy_shell_config(), &[], &[]);
    assert_eq!(
        live.sidebar_icons, defaults,
        "removing the table restores defaults"
    );
}

#[test]
fn tree_layers_text_folder_override_measures_its_width_for_hit_and_name() {
    let mut shell = populated_tree_shell();
    shell.config.sidebar_icons = icons_from(ASCII);
    show_tree(&mut shell, 120, 40);
    let header = workspace_header(&shell, "ws_1");
    let frame = shell.compose(120, 40).unwrap();
    assert_eq!(
        cell_symbol_position(&frame, header, "[-] alpha-space"),
        (header.x + 2, header.y)
    );
    show_tree(&mut shell, 120, 40);
    let toggle = workspace_toggle(&shell, "ws_1");
    assert_eq!(
        toggle,
        Rect::new(header.x + 2, header.y, 3, 1),
        "hit covers the whole marker"
    );
    press(&mut shell, toggle.x + 2, toggle.y);
    let frame = shell.compose(120, 40).unwrap();
    let header = workspace_header(&shell, "ws_1");
    assert_eq!(
        cell_symbol_position(&frame, header, "[+] alpha-space"),
        (header.x + 2, header.y)
    );
    let text = sidebar_only(&frame_rows(&frame).join("\n"), shell.hits.workspace_body);
    assert!(!text.contains('▾') && !text.contains('▸'), "{text}");
}

#[test]
fn tree_layers_empty_folder_override_draws_nothing_and_has_no_mouse_toggle() {
    let mut shell = populated_tree_shell();
    shell.config.sidebar_icons =
        icons_from("[apollo.ui.sidebar_icons]\nfolder_open = \"\"\nfolder_closed = \"\"\n");
    preview_tree(&mut shell, 0);
    let frame = shell.compose(120, 40).unwrap();
    let header = workspace_header(&shell, "ws_1");
    assert_eq!(
        cell_symbol_position(&frame, header, "alpha-space"),
        (header.x + 2, header.y)
    );
    assert!(!shell.hits.tree_toggles.iter().any(|(_, id)| {
        matches!(&id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_1")
    }));
}

#[test]
fn tree_layers_terminal_icon_override_replaces_the_default_mark() {
    let mut shell = populated_tree_shell();
    shell.config.sidebar_icons = icons_from("[apollo.ui.sidebar_icons]\nterminal = \"$\"\n");
    let buf = shell.compose(120, 40).unwrap().to_ratatui_buffer().unwrap();
    let row = item_row(&shell, "pane_1").unwrap();
    assert_eq!(buf[(row.x + 3, row.y)].symbol(), "$");
}

#[test]
fn tree_layers_workspace_without_items_keeps_a_folder_but_no_fold_target() {
    for (overrides, glyph) in [("", OPEN), (ASCII, "[-]")] {
        let mut shell = populated_tree_shell();
        add_empty_workspace(&mut shell);
        shell.config.sidebar_icons = icons_from(overrides);
        preview_tree(&mut shell, 0);
        let frame = shell.compose(120, 40).unwrap();
        let header = workspace_header(&shell, "ws_4");
        assert_eq!(
            cell_symbol_position(&frame, header, glyph),
            (header.x + 2, header.y),
            "{glyph}"
        );
        assert!(cell_symbol_position(&frame, header, "bare-space").0 > header.x + 2);
        assert!(!shell.hits.tree_toggles.iter().any(|(_, id)| {
            matches!(&id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_4")
        }));
    }
}

#[test]
fn tree_layers_entries_are_cards_with_a_thin_edge() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        if management {
            preview_tree(&mut shell, 0);
        }
        let frame = shell.compose(120, 40).unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        let [_, card, ..] = shell.tree.highlights.backgrounds();
        for pane in ["alpha-child", "pane_2"] {
            let row = item_row(&shell, pane).unwrap();
            assert_eq!(row.height, 2, "{pane} management={management}");
            for y in row.y..row.bottom() {
                for (x, symbol) in (row.x..row.x + 3).zip(["▎", " ", " "]) {
                    assert_eq!(buf[(x, y)].symbol(), symbol, "{pane} management={management}");
                }
                for x in row.x..row.right() {
                    assert_eq!(buf[(x, y)].bg, card, "{pane} management={management}");
                }
            }
            assert_ne!(buf[(row.x + 3, row.y)].symbol(), " ", "the icon starts at column 3");
        }
        let agent = item_row(&shell, "alpha-child").unwrap();
        let name = cell_symbol_position(&frame, agent, "alpha-agent");
        assert_eq!(name, (agent.x + 5, agent.y));
        let blocked = cell_symbol_position(&frame, agent, "Needs you");
        assert_ne!(buf[blocked].fg, buf[name].fg, "status keeps its own color");
    }
}

#[test]
fn tree_layers_collapsed_worktree_group_hides_unfocused_linked_child_items_in_both_views() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        let mut snap = shell.snapshot.clone().unwrap();
        snap.workspaces[0].worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: false,
        });
        snap.workspaces[0].focused = true;
        snap.workspaces[1].worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: true,
        });
        snap.workspaces[1].focused = false;
        snap.focused_workspace_id = Some("ws_1".into());
        shell.collapsed_groups.insert("repo".into());
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        if management {
            preview_tree(&mut shell, 0);
        }
        let frame = shell.compose(120, 40).unwrap();
        let text = sidebar_only(&frame_rows(&frame).join("\n"), shell.hits.workspace_body);
        assert!(
            text.contains("alpha-space"),
            "folded parent header stays visible, management={management}: {text}"
        );
        assert!(
            !text.contains("beta-space"),
            "unfocused linked child header stays hidden, management={management}: {text}"
        );
        assert!(
            item_row(&shell, "pane_2").is_none() && !text.contains("review-beta"),
            "collapsed worktree group must hide unfocused linked child rows, management={management}: {text}"
        );
    }
}

#[test]
fn tree_layers_hover_changes_background_without_underline() {
    let mut shell = populated_tree_shell();
    preview_tree(&mut shell, 0);
    let row = item_row(&shell, "alpha-child").unwrap();
    let other = item_row(&shell, "pane_2").unwrap();
    shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: row.x + 6,
        row: row.y,
        modifiers: KeyModifiers::NONE,
    })]);
    let buf = shell.compose(120, 40).unwrap().to_ratatui_buffer().unwrap();
    for y in row.y..row.bottom() {
        for x in row.x..row.right() {
            assert!(
                !buf[(x, y)].modifier.contains(Modifier::UNDERLINED),
                "hover underlined ({x},{y})"
            );
        }
    }
    assert_ne!(
        buf[(row.x + 6, row.y)].bg,
        buf[(other.x + 6, other.y)].bg,
        "hover changes the background"
    );
}

#[test]
fn tree_layers_spaces_list_parent_has_leading_folder_and_no_triangle() {
    let mut projected = snapshot();
    projected.workspaces[0].worktree = Some(ClientShellWorktree {
        key: "repo".into(),
        label: "repo".into(),
        is_linked_worktree: false,
    });
    let mut child = projected.workspaces[0].clone();
    child.workspace_id = "ws_child".into();
    child.label = "feature".into();
    child.focused = false;
    child.worktree.as_mut().unwrap().is_linked_worktree = true;
    projected.workspaces.push(child);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&legacy_shell_config()));
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    for (nerd, open, closed) in [(true, OPEN, CLOSED), (false, "[-]", "[+]")] {
        state.config.sidebar_icons = if nerd {
            SidebarIcons::default()
        } else {
            icons_from(ASCII)
        };
        state.collapsed_groups.clear();
        let buf = compose_list(&mut state, 106, 24)
            .to_ratatui_buffer()
            .unwrap();
        let hit = state
            .hits
            .workspaces
            .iter()
            .find(|hit| hit.workspace_id == "ws_1")
            .unwrap();
        let (toggle, key) = hit.group_toggle.clone().expect("parent group toggle");
        // A space stands two cells under its machine.
        let rect = Rect::new(
            hit.rect.x + 2,
            hit.rect.y,
            hit.rect.width - 2,
            hit.rect.height,
        );
        assert_eq!(key, "repo");
        let width = open.chars().count() as u16;
        assert_eq!(toggle, Rect::new(rect.x, rect.y, width, 1));
        let row = |buf: &ratatui::buffer::Buffer| {
            (rect.x..rect.right())
                .map(|x| buf[(x, rect.y)].symbol())
                .collect::<String>()
        };
        let text = row(&buf);
        assert!(text.starts_with(open), "nerd={nerd}: {text}");
        assert!(
            text.contains("client-shell"),
            "the folder never covers the name: {text}"
        );
        assert!(
            !text.contains('▾') && !text.contains('▸'),
            "no triangle: {text}"
        );
        press(&mut state, toggle.x + width - 1, toggle.y);
        assert!(state.collapsed_groups.contains("repo"));
        let buf = compose_list(&mut state, 106, 24)
            .to_ratatui_buffer()
            .unwrap();
        let text = row(&buf);
        assert!(text.starts_with(closed), "nerd={nerd}: {text}");
        assert!(
            !text.contains('▾') && !text.contains('▸'),
            "no triangle: {text}"
        );
    }
}

/// Moves the focus of `populated_tree_shell` to `pane` in workspace `number`.
fn focus_pane(shell: &mut ClientShellState, number: usize, pane: &str) {
    let mut snap = shell.snapshot.clone().unwrap();
    let (workspace, tab) = (format!("ws_{number}"), format!("tab_{number}"));
    for item in &mut snap.workspaces {
        item.focused = item.workspace_id == workspace;
    }
    for item in &mut snap.tabs {
        item.focused = item.tab_id == tab;
    }
    for item in &mut snap.panes {
        item.focused = item.pane_id == pane;
    }
    for item in &mut snap.agents {
        item.focused = item.pane_id == pane;
    }
    snap.focused_workspace_id = Some(workspace);
    snap.focused_tab_id = Some(tab);
    snap.focused_pane_id = Some(pane.into());
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
}

#[test]
fn only_the_active_entry_and_its_workspace_are_bright() {
    for palette in [
        Palette::catppuccin(),
        Palette::catppuccin_latte(),
        Palette::terminal(),
    ] {
        for management in [false, true] {
            let mut shell = populated_tree_shell();
            shell.config.palette = palette.clone();
            let names = [
                ("alpha-space", "alpha-agent", 1, "alpha-child", palette.mauve),
                ("beta-space", "review-beta", 2, "pane_2", palette.green),
            ];
            for (active, &(_, _, number, pane, _)) in names.iter().enumerate() {
                focus_pane(&mut shell, number, pane);
                if management {
                    // Moving the focus closes this view.
                    preview_tree(&mut shell, 0);
                    // Keep the keyboard selection off the rows under test.
                    let empty = shell.tree.rows.iter().find(|row| row.label == "empty-space");
                    shell.tree.selected = Some(empty.unwrap().id.clone());
                }
                let frame = shell.compose(120, 40).unwrap();
                let buf = frame.to_ratatui_buffer().unwrap();
                let body = shell.hits.workspace_body;
                let [_, card, ..] = shell.tree.highlights.backgrounds();
                for (at, (workspace, agent, _, _, color)) in names.iter().enumerate() {
                    let context = format!("{agent}, active {active}, management {management}");
                    let workspace = &buf[cell_symbol_position(&frame, body, workspace)];
                    let agent = &buf[cell_symbol_position(&frame, body, agent)];
                    assert!(workspace.modifier.contains(Modifier::BOLD), "{context}");
                    assert!(agent.modifier.contains(Modifier::BOLD), "{context}");
                    if at == active {
                        assert_eq!((workspace.bg, agent.bg), (*color, shell.tree.highlights.active_background()), "{context}");
                    } else {
                        assert_ne!(workspace.bg, *color, "{context}");
                        assert_eq!((agent.fg, agent.bg), (palette.text, card), "{context}");
                    }
                }
                // The pinned box names the same agent and workspace.
                let pin = Rect::new(body.x, 0, body.width, body.y);
                if management {
                    assert!(pin.height > 2, "the box is on screen");
                    let (workspace, agent, ..) = names[active];
                    cell_symbol_position(&frame, pin, agent);
                    cell_symbol_position(&frame, pin, workspace);
                }
            }
        }
    }
}

#[test]
fn preview_and_hover_leave_names_uncolored() {
    let mut shell = populated_tree_shell();
    focus_pane(&mut shell, 1, "alpha-child");
    shell.compose(120, 40).unwrap();
    let row = item_row(&shell, "pane_2").unwrap();
    let id = shell
        .hits
        .tree_rows
        .iter()
        .find(|(rect, _)| *rect == row)
        .unwrap()
        .1
        .clone();
    for preview in [false, true] {
        shell.tree.hover = (!preview).then(|| id.clone());
        shell.tree.index_preview = preview.then(|| id.clone());
        let frame = shell.compose(120, 40).unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        let cell = cell_symbol_position(&frame, row, "review-beta");
        assert_eq!(buf[cell].fg, shell.config.palette.text, "preview {preview}");
        let [.., selected, hovered] = shell.tree.highlights.backgrounds();
        assert_eq!(buf[cell].bg, if preview { selected } else { hovered });
    }
}

/// Local, an online machine with the focused agent, and three that list nothing.
fn shell_with_machines() -> (ClientShellState, ClientEndpointId) {
    let mut shell = populated_tree_shell();
    shell.config.tab_look.caps = slants();
    shell.config.sidebar_max_width = 80;
    shell.sidebar_width = 40;
    let profile = |n: u8, label: &str| {
        let mut profile = remote_profile();
        profile.id = ProfileId::parse(format!("{n:032x}")).unwrap();
        profile.label = label.into();
        profile
    };
    let profiles = [
        profile(1, "build-host"),
        profile(2, "lab"),
        profile(3, "gpu-box"),
        profile(4, "old-mac"),
    ];
    shell.set_endpoint_catalog(&profiles);
    let id = |n: usize| ClientEndpointId::Ssh(profiles[n].id.clone());
    let mut remote = shell.snapshot.clone().unwrap();
    remote.boot_id = "remote-boot".into();
    remote.workspaces.truncate(2);
    remote.tabs.truncate(2);
    remote.panes.retain(|pane| pane.pane_id != "pane_3");
    shell.set_endpoint_status(&id(0), ClientEndpointStatus::Online);
    shell.set_endpoint_snapshot_for_generation(&id(0), 7, remote);
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Reconnecting);
    shell.set_endpoint_status(&id(2), ClientEndpointStatus::Attention);
    shell.set_machine_diagnostic(&id(2), "Permission denied (publickey)".into());
    shell.set_endpoint_status(&id(3), ClientEndpointStatus::Disabled);
    (shell, id(0))
}

fn sidebar_lines(shell: &mut ClientShellState, height: u16) -> Vec<String> {
    let frame = shell.compose(120, height).unwrap();
    let body = shell.hits.workspace_body;
    let buf = frame.to_ratatui_buffer().unwrap();
    (0..height - 1)
        .map(|y| {
            (body.x..body.right())
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

#[test]
fn titles_name_each_machine_and_the_others_share_one_row() {
    let (mut shell, _) = shell_with_machines();
    let lines = sidebar_lines(&mut shell, 60);
    let titles: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("  Agents") || line.starts_with("  Terminals"))
        .collect();
    let shown: Vec<_> = titles
        .iter()
        .map(|(_, line)| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        shown,
        [
            "Agents ▾ \u{e0ba} \u{f109} Local \u{e0bc} 2",
            "Agents \u{e0ba} \u{f233} build-host \u{e0bc} 2",
            "Terminals \u{e0ba} \u{f109} Local \u{e0bc} 2",
            "Terminals \u{e0ba} \u{f233} build-host \u{e0bc} 1",
        ]
    );
    for (y, line) in &titles[1..] {
        assert_eq!(lines[y - 1], "", "one blank row before {line}");
        assert_ne!(lines[y - 2], "");
        assert!(lines[y + 1].contains("-space"), "a workspace follows {line}");
    }
    let last = lines.iter().rposition(|line| !line.is_empty()).unwrap();
    assert_eq!(lines[last], "  \u{f233} lab ◐  gpu-box !  old-mac off");
    assert_eq!(lines[last - 1], "");
    // Every machine can still be clicked: titles, and names on the last row.
    let labels = ["Local", "build-host", "lab", "gpu-box", "old-mac"];
    for (endpoint, label) in shell.endpoints.clone().iter().zip(labels) {
        assert_eq!(endpoint.label, label);
        let hit = shell.hits.machines.iter().find(|hit| hit.endpoint_id == endpoint.endpoint_id);
        let rect = hit.unwrap_or_else(|| panic!("{label} has no hit")).rect;
        let text: String = lines[rect.y as usize]
            .chars()
            .skip((rect.x - shell.hits.workspace_body.x) as usize)
            .take(rect.width as usize)
            .collect();
        assert!(text.contains(label), "{label}: {text}");
        assert!(shell.hits.tree_rows.iter().any(|(row, _)| *row == rect), "{label}");
    }
}

#[test]
fn a_narrow_title_drops_its_count_before_it_cuts_the_machine_name() {
    let (mut shell, _) = shell_with_machines();
    for (width, count) in [(40, true), (32, false)] {
        shell.sidebar_width = width;
        let lines = sidebar_lines(&mut shell, 60);
        let title = |word: &str| {
            let mut titles = lines.iter().filter(|line| line.starts_with(word));
            titles.find(|line| line.contains("build-host")).cloned().expect("whole name")
        };
        assert_eq!(title("  Terminals").ends_with(" 1"), count, "{width}");
    }
}

#[test]
fn this_computer_is_named_also_when_it_is_the_only_machine() {
    let mut shell = populated_tree_shell();
    shell.config.tab_look.caps = slants();
    let lines = sidebar_lines(&mut shell, 40);
    let icon = shell.config.sidebar_icons.local.clone();
    let pill = format!("\u{e0ba} {icon} Local \u{e0bc}");
    assert!(lines[0].starts_with(&format!("  Agents ▾ {pill}")) && lines[0].ends_with(" 2"), "{}", lines[0]);
    assert!(lines.iter().any(|line| line.starts_with(&format!("  Terminals {pill}"))), "{lines:?}");
    preview_tree(&mut shell, 0);
    let lines = sidebar_lines(&mut shell, 40);
    assert!(lines.iter().any(|line| line.starts_with(&pill)), "{lines:?}");
}

#[test]
fn a_few_offline_machines_have_words_and_many_say_how_many_more() {
    let (mut shell, _) = shell_with_machines();
    let last = |shell: &mut ClientShellState| {
        let lines = sidebar_lines(shell, 60);
        lines.into_iter().rev().find(|line| !line.is_empty()).unwrap()
    };
    shell.sidebar_width = 60;
    assert_eq!(last(&mut shell), "  \u{f233} lab ◐ reconnecting  gpu-box ! auth  old-mac off");
    shell.sidebar_width = 30;
    assert_eq!(last(&mut shell), "  \u{f233} lab ◐  gpu-box !  +1");
    for width in 1..=40 {
        for right in [false, true] {
            shell.config.sidebar_min_width = 1;
            shell.config.sidebar_right = right;
            shell.sidebar_width = width;
            for height in [1, 2, 3, 6, 12, 60] {
                shell.compose(120, height);
                let sidebar = shell.layout(120, height).sidebar;
                for hit in &shell.hits.machines {
                    for rect in [hit.rect, hit.status_badge, hit.collapse_toggle] {
                        let inside = rect.is_empty() || sidebar.intersection(rect) == rect;
                        assert!(inside, "{width}x{height}: {rect:?} outside {sidebar:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_folded_machine_keeps_one_title_with_its_urgency() {
    let (mut shell, remote) = shell_with_machines();
    show_tree(&mut shell, 120, 60);
    let toggle = shell
        .hits
        .machines
        .iter()
        .find(|hit| hit.endpoint_id == remote)
        .unwrap()
        .collapse_toggle;
    assert!(!toggle.is_empty());
    let out = press(&mut shell, toggle.x, toggle.y);
    assert!(out.actions.is_empty(), "folding does not switch machines");
    let lines = sidebar_lines(&mut shell, 60);
    let titles: Vec<_> = lines.iter().filter(|line| line.contains("build-host")).collect();
    let [title] = titles[..] else { panic!("one title: {titles:?}") };
    assert!(title.contains("Agents") && title.contains("▸ build-host"), "{title}");
    assert!(title.ends_with("2·Needs you"), "{title}");
    shell.sidebar_width = 34;
    let lines = sidebar_lines(&mut shell, 60);
    let title = lines.iter().find(|line| line.contains("▸ build-host")).unwrap();
    assert!(title.ends_with(" 2 !"), "a mark replaces the word: {title}");
    shell.sidebar_width = 40;
    show_tree(&mut shell, 120, 60);
    let toggle = shell
        .hits
        .machines
        .iter()
        .find(|hit| hit.endpoint_id == remote)
        .unwrap()
        .collapse_toggle;
    press(&mut shell, toggle.x, toggle.y);
    let lines = sidebar_lines(&mut shell, 60);
    assert_eq!(lines.iter().filter(|line| line.contains("build-host")).count(), 2);
    // The name goes to the machine instead.
    show_tree(&mut shell, 120, 60);
    let out = press(&mut shell, toggle.right() + 2, toggle.y);
    assert!(
        matches!(out.actions.as_slice(), [ClientShellAction::ActivateEndpoint { endpoint_id, .. }] if endpoint_id == &remote),
        "{:?}",
        out.actions
    );
}

#[test]
fn the_fixed_heading_names_the_machine_at_the_top_of_the_list() {
    let (mut shell, _) = shell_with_machines();
    let mut seen = Vec::new();
    shell.compose(120, 14).unwrap();
    for start in 0..=shell.hits.workspace_max_scroll {
        shell.workspace_scroll = start;
        let lines = sidebar_lines(&mut shell, 14);
        let title = |line: &str| {
            let words: Vec<_> = line.split_whitespace().collect();
            (words.len() > 4 && words[1] == "▾").then(|| format!("{} {}", words[0], words[4]))
        };
        let heading = title(&lines[0]).unwrap();
        if seen.last() != Some(&heading) {
            seen.push(heading);
        }
    }
    let all = ["Agents Local", "Agents build-host", "Terminals Local", "Terminals build-host"];
    assert_eq!(seen, all[..seen.len()], "in list order");
    assert!(seen.len() >= 3, "{seen:?}");
}

#[test]
fn the_workspaces_view_names_machines_in_the_same_pills() {
    let (mut shell, remote) = shell_with_machines();
    preview_tree(&mut shell, 0);
    let lines = sidebar_lines(&mut shell, 60);
    let row = |label: &str| lines.iter().find(|line| line.contains(&format!(" {label} "))).unwrap();
    assert!(row("build-host").starts_with("\u{e0ba} \u{f233} build-host \u{e0bc}"));
    assert!(row("build-host").ends_with('●'));
    assert!(row("lab").ends_with("◐ reconnecting"));
    assert!(row("gpu-box").ends_with("! auth"));
    assert!(row("old-mac").ends_with("off"));
    let id = shell.tree.rows.iter().find(|row| row.label == "build-host").unwrap().id.clone();
    assert_eq!(id.target.endpoint(), &remote);
    shell.tree.selected = Some(id);
    let lines = sidebar_lines(&mut shell, 60);
    assert!(lines.iter().any(|line| line.starts_with("\u{e0ba}>\u{f233} build-host \u{e0bc}")));
}

/// Cells outside the sidebar must look the same whatever the sidebar shows.
#[test]
fn indented_rows_stay_inside_every_narrow_sidebar() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    for (index, linked) in [(0, false), (1, true)] {
        snap.workspaces[index].worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: linked,
        });
    }
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    shell.config.tab_look.caps = slants();
    shell.config.sidebar_min_width = 1;
    shell.config.sidebar_right = false;
    for width in 1..=40 {
        shell.sidebar_width = width;
        for height in [3, 9, 40] {
            let Some(frame) = shell.compose(120, height) else { continue };
            let buf = frame.to_ratatui_buffer().unwrap();
            for y in 0..height - 1 {
                let cell = &buf[(width + 1, y)];
                assert!(!cell.symbol().contains('\u{e0bc}'), "{width}x{height}");
                assert_ne!(cell.bg, shell.config.palette.green, "{width}x{height}");
            }
        }
    }
    shell.sidebar_width = 40;
    preview_tree(&mut shell, 1);
    let child = shell.tree.rows.iter().find(|row| row.label == "beta-space").unwrap();
    shell.tree.selected = Some(child.id.clone());
    let lines = sidebar_lines(&mut shell, 40);
    assert!(
        lines.iter().any(|line| line.starts_with(&format!("  \u{e0ba}>{OPEN} beta-space \u{e0bc}"))),
        "the marker sits in the indented pill: {lines:?}"
    );
}

#[test]
fn a_pinned_workspace_keeps_its_button_beside_the_machine_title() {
    for mouse in [true, false] {
        for width in 14..=60 {
            let (mut shell, _) = shell_with_machines();
            shell.config.mouse_capture = mouse;
            shell.config.sidebar_min_width = 1;
            shell.sidebar_width = width;
            begin_test_pin(&mut shell, "ws_1");
            shell.compose(120, 40).unwrap();
            if shell.tree.pin.is_none() {
                continue;
            }
            let lines = sidebar_lines(&mut shell, 40);
            if width >= 24 {
                assert!(lines[0].ends_with("All workspaces"), "{width} {mouse}: {}", lines[0]);
            }
            let button = shell.hits.clear_workspace_pin;
            for hit in &shell.hits.machines {
                assert!(!hit.rect.intersects(button), "{width}: {:?} {button:?}", hit.rect);
            }
        }
    }
}

#[test]
fn priority_order_is_not_broken_by_folded_workspaces_of_another_machine() {
    let (mut shell, remote) = shell_with_machines();
    shell.config.agent_panel_sort = crate::config::AgentPanelSortConfig::Priority;
    let mut local = shell.snapshot.clone().unwrap();
    for agent in &mut local.agents {
        agent.agent_status = AgentStatus::Idle;
    }
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, local);
    shell.project_tree();
    let folded = shell
        .tree
        .rows
        .iter()
        .find(|row| row.label == "beta-space" && row.id.target.endpoint().is_local())
        .unwrap()
        .id
        .clone();
    shell.fold_tree(&folded, true, &mut ClientShellInput::default());
    let lines = sidebar_lines(&mut shell, 60);
    let titles: Vec<_> = lines.iter().filter(|line| line.starts_with("  Agents")).collect();
    assert_eq!(titles.len(), 2, "{titles:?}");
    assert!(titles[0].contains("build-host") && titles[1].contains("Local"), "{titles:?}");
    let at = |text: &str| lines.iter().position(|line| line.contains(text)).unwrap();
    assert!(at("Needs you") < at("\u{f07b} beta-space"), "urgent agents stay first");
    assert!(shell.endpoints.iter().any(|endpoint| endpoint.endpoint_id == remote));
}

#[test]
fn a_header_never_covers_its_branch_or_summary() {
    let mut shell = populated_tree_shell();
    let mut snap = shell.snapshot.clone().unwrap();
    snap.workspaces[0].label = "a-very-long-workspace-name".into();
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    shell.config.sidebar_min_width = 1;
    for caps in [slants(), None] {
        shell.config.tab_look.caps = caps.clone();
        for folded in [false, true] {
            shell.project_tree();
            let id = shell.tree.rows[1].id.clone();
            shell.fold_tree(&id, folded, &mut ClientShellInput::default());
            for width in 16..=48 {
                shell.sidebar_width = width;
                let frame = shell.compose(120, 40).unwrap();
                let buf = frame.to_ratatui_buffer().unwrap();
                let header = workspace_header(&shell, "ws_1");
                let line = (header.x..header.right())
                    .map(|x| buf[(x, header.y)].symbol())
                    .collect::<String>();
                let end = line.trim_end();
                let context = format!("{width} caps={} {line:?}", caps.is_some());
                if folded {
                    let tail: String = "1·Needs you".chars().rev().collect();
                    let shown: String = end.chars().rev().collect();
                    assert!(shown.starts_with(&tail), "{context}");
                }
                if folded || end.ends_with("main") {
                    let start = header.x + end.chars().count() as u16 - if folded { 9 } else { 4 };
                    let row_bg = buf[(header.right() - 1, header.y)].bg;
                    let last = header.x + end.chars().count() as u16 - 1;
                    assert_eq!(buf[(start, header.y)].bg, buf[(last, header.y)].bg, "{context}");
                    if width > 24 {
                        assert_eq!(buf[(start, header.y)].bg, row_bg, "{context}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_list_without_agents_says_so_in_the_title() {
    let (mut shell, remote) = shell_with_machines();
    for id in [ClientEndpointId::Local, remote] {
        let endpoint = shell.endpoints.iter().find(|e| e.endpoint_id == id).unwrap();
        let mut snap = endpoint.snapshot.clone().unwrap();
        snap.agents.clear();
        let generation = if id.is_local() { 1 } else { 7 };
        shell.set_endpoint_snapshot_for_generation(&id, generation, snap);
    }
    let lines = sidebar_lines(&mut shell, 60);
    assert!(lines[0].starts_with("  Agents") && lines[0].ends_with("0 live"), "{}", lines[0]);
    assert!(lines[1].contains("No agents"));
    assert!(lines[3].contains("Terminals") && lines[3].contains("Local"), "{lines:?}");
}

#[test]
fn an_empty_or_offline_computer_on_its_own_keeps_its_name() {
    let mut shell = populated_tree_shell();
    shell.config.tab_look.caps = slants();
    let icons = shell.config.sidebar_icons.clone();
    let pill = format!("\u{e0ba} {} Local \u{e0bc}", icons.local);
    let mut snap = shell.snapshot.clone().unwrap();
    snap.agents.clear();
    snap.panes.clear();
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    let lines = sidebar_lines(&mut shell, 40);
    let shown: Vec<_> = lines.iter().filter(|line| !line.is_empty()).collect();
    assert_eq!(shown.len(), 4, "{lines:?}");
    assert!(shown[0].starts_with(&format!("  Agents ▾ {pill}")) && shown[0].ends_with(" 0"), "{lines:?}");
    assert!(shown[1].contains("No agents"));
    assert!(shown[2].starts_with(&format!("  Terminals {pill}")) && shown[2].ends_with(" 0"), "{lines:?}");
    assert!(shown[3].contains("No terminals"));

    // Folded, one title is enough.
    show_tree(&mut shell, 120, 40);
    let toggle = shell.hits.machines[0].collapse_toggle;
    press(&mut shell, toggle.x, toggle.y);
    let lines = sidebar_lines(&mut shell, 40);
    assert_eq!(lines.iter().filter(|line| line.contains("▸ Local")).count(), 1, "{lines:?}");
    assert!(!lines.iter().any(|line| line.contains("No ")), "{lines:?}");

    shell.mark_endpoint_disconnected(&ClientEndpointId::Local);
    let text = sidebar_lines(&mut shell, 40).join("\n");
    assert!(text.contains(&format!("{} Local", icons.local)), "{text}");
    assert!(text.contains("no live agent data") && !text.contains(&icons.remote), "{text}");
}

#[test]
fn a_focused_workspace_without_entries_still_names_its_machine() {
    let (mut shell, _) = shell_with_machines();
    let mut snap = shell.snapshot.clone().unwrap();
    snap.agents.clear();
    snap.panes.clear();
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
    shell.tree.pin = shell.navigation_target(&ClientEndpointId::Local, "ws_1");
    assert!(shell.tree.pin.is_some());
    shell.tree.dirty = true;
    let lines = sidebar_lines(&mut shell, 40);
    let shown: Vec<_> = lines.iter().filter(|line| !line.is_empty()).collect();
    assert_eq!(shown.len(), 4, "{lines:?}");
    assert!(shown[0].contains("Agents") && shown[0].contains(" Local "), "{lines:?}");
    assert!(shown[1].contains("No agents"));
    assert!(shown[2].contains("Terminals") && shown[2].contains(" Local "), "{lines:?}");
    assert!(shown[3].contains("No terminals"));
}

#[test]
fn a_wide_first_machine_still_leaves_room_for_the_number_of_others() {
    let (mut shell, _) = shell_with_machines();
    let index = shell.endpoints.iter().position(|endpoint| endpoint.label == "lab").unwrap();
    shell.endpoints[index].label = "a-machine-with-a-very-long-name".into();
    shell.tree.dirty = true;
    for width in 26..=40 {
        shell.sidebar_width = width;
        let lines = sidebar_lines(&mut shell, 60);
        let last = lines.iter().rev().find(|line| !line.is_empty()).unwrap();
        assert!(last.contains('◐') && last.contains("+2"), "{width}: {last}");
    }
    shell.config.sidebar_min_width = 1;
    shell.sidebar_width = 8;
    let lines = sidebar_lines(&mut shell, 60);
    let last = lines.iter().rev().find(|line| !line.is_empty()).unwrap();
    assert!(last.ends_with("+3"), "no room for a name: {last:?}");
}

#[test]
fn machine_icons_can_be_replaced_or_hidden() {
    let icons = icons_from("[apollo.ui.sidebar_icons]\nlocal = \"@\"\nremote = \"\"\n");
    assert_eq!((icons.local.as_str(), icons.remote.as_str()), ("@", ""));
    assert_eq!(icons.folder_open, SidebarIcons::default().folder_open);
    let mut live = ClientShellConfig::from_config(&legacy_shell_config());
    let both = "[apollo.ui.sidebar_icons]\nlocal = \"@\"\nremote = \"\"\n";
    live.apply_live_config(&legacy_shell_config_with(both), &[], &[]);
    assert_eq!(live.sidebar_icons, icons, "live reload matches startup");
    let (mut shell, remote) = shell_with_machines();
    shell.config.sidebar_icons = icons;
    let lines = sidebar_lines(&mut shell, 60);
    assert!(lines.iter().any(|line| line.contains("\u{e0ba} @ Local \u{e0bc}")));
    assert!(lines.iter().any(|line| line.contains("\u{e0ba} build-host \u{e0bc}")));
    // A folded machine shows its own mark, so the name needs room for that one.
    shell.collapsed_endpoints.insert(remote);
    shell.tree.dirty = true;
    for width in 32..=44 {
        shell.sidebar_width = width;
        let lines = sidebar_lines(&mut shell, 60);
        assert!(lines.iter().any(|line| line.contains("▸ build-host")), "{width}: {lines:?}");
    }
}
