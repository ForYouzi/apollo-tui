use super::*;
use crate::client::shell::render::sidebar::SidebarIcons;
use ratatui::style::Color;

#[test]
fn sidebar_default_width_is_56_without_overrides_and_still_clamps_on_small_screens() {
    if !crate::brand::IS_APOLLO {
        return;
    }
    let config = crate::config::Config::default();
    let mut shell = ClientShellState::new(ClientShellConfig::from_config_for(&config, true));
    shell.set_snapshot(Box::new(snapshot()));
    shell.sidebar_collapsed = false;
    shell.compose(160, 40).unwrap();
    assert_eq!(shell.sidebar_width, 56);
    assert_eq!(shell.layout(160, 40).sidebar.width, 56);
    assert_eq!(shell.config.sidebar_max_width, 64);
    let narrow = shell.layout(30, 20);
    assert!(narrow.sidebar.width < 30);
}

const OPEN: &str = "\u{f07c}";
const CLOSED: &str = "\u{f07b}";
const ASCII: &str = "[apollo.ui.sidebar_icons]\nfolder_open = \"[-]\"\nfolder_closed = \"[+]\"\n";

fn icons_from(overrides: &str) -> SidebarIcons {
    ClientShellConfig::from_config_for(&legacy_shell_config_with(overrides), true).sidebar_icons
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

#[test]
fn tree_layers_workspace_header_has_heavy_edge_folder_and_upper_case_name() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        if management {
            preview_tree(&mut shell, 0);
        }
        let frame = shell.compose(120, 40).unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        let header = workspace_header(&shell, "ws_1");
        let edge = &buf[(header.x, header.y)];
        assert_eq!(edge.symbol(), "┃", "management={management}");
        assert_eq!(buf[(header.x + 2, header.y)].symbol(), OPEN);
        assert_eq!(buf[(header.x + 3, header.y)].symbol(), " ");
        let name = cell_symbol_position(&frame, header, "ALPHA-SPACE");
        assert_eq!(name, (header.x + 4, header.y), "management={management}");
        assert!(buf[name].modifier.contains(Modifier::BOLD));
        assert_eq!(
            buf[name].fg, edge.fg,
            "name and edge share the workspace ink"
        );
        let row = (header.x..header.right())
            .map(|x| buf[(x, header.y)].symbol())
            .collect::<String>();
        assert!(
            !row.contains("alpha-space") && !row.contains('▾') && !row.contains('▸'),
            "{row}"
        );
    }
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
    let mut live = ClientShellConfig::from_config_for(&legacy_shell_config(), true);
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
        cell_symbol_position(&frame, header, "[-] ALPHA-SPACE"),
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
        cell_symbol_position(&frame, header, "[+] ALPHA-SPACE"),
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
        cell_symbol_position(&frame, header, "ALPHA-SPACE"),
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
    assert_eq!(buf[(row.x + 4, row.y)].symbol(), "$");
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
        assert!(cell_symbol_position(&frame, header, "BARE-SPACE").0 > header.x + 2);
        assert!(!shell.hits.tree_toggles.iter().any(|(_, id)| {
            matches!(&id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_4")
        }));
    }
}

#[test]
fn tree_layers_grouped_items_are_two_lines_with_inner_item_edge() {
    for management in [false, true] {
        let mut shell = populated_tree_shell();
        if management {
            preview_tree(&mut shell, 0);
        }
        let frame = shell.compose(120, 40).unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        for pane in ["alpha-child", "pane_1"] {
            let row = item_row(&shell, pane).unwrap();
            assert_eq!(row.height, 2, "{pane} management={management}");
            let item = buf[(row.x + 3, row.y)].fg;
            for y in row.y..row.bottom() {
                assert_eq!(buf[(row.x, y)].symbol(), "┃", "workspace edge {pane}");
                assert_eq!(buf[(row.x + 3, y)].symbol(), "┃", "item edge {pane}");
                assert_eq!(buf[(row.x + 3, y)].fg, item);
            }
            assert_ne!(
                item,
                buf[(row.x, row.y)].fg,
                "item edge is not the workspace ink"
            );
            assert_ne!(
                buf[(row.x + 4, row.y)].symbol(),
                " ",
                "icon starts at column 4"
            );
            assert_eq!(buf[(row.x + 2, row.y + 1)].symbol(), " ");
        }
        let agent = item_row(&shell, "alpha-child").unwrap();
        let name = cell_symbol_position(&frame, agent, "alpha-agent");
        assert_eq!(name, (agent.x + 6, agent.y));
        assert_eq!(
            buf[name].fg,
            buf[(agent.x + 3, agent.y)].fg,
            "name uses item color"
        );
        let blocked = cell_symbol_position(&frame, agent, "blocked");
        assert_ne!(buf[blocked].fg, buf[name].fg, "status keeps its own color");
        let focused = item_row(&shell, "pane_1").unwrap();
        assert!(
            ["▎", "·"].contains(&buf[(focused.x + 2, focused.y)].symbol()),
            "focus marker stays at column 2"
        );
    }
}

#[test]
fn tree_layers_items_in_one_workspace_get_distinct_colors_never_the_workspace_or_status_ink() {
    for palette in [Palette::catppuccin(), Palette::terminal()] {
        let mut shell = populated_tree_shell();
        let mut snap = shell.snapshot.clone().unwrap();
        let mut pane = snap.panes[0].clone();
        pane.pane_id = "alpha-two".into();
        pane.focused = false;
        snap.panes.push(pane);
        let mut two = agent("alpha-two", AgentStatus::Idle, 5);
        two.pane_id = "alpha-two".into();
        two.focused = false;
        snap.agents.push(two);
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap);
        shell.config.palette = palette.clone();
        let buf = shell.compose(120, 40).unwrap().to_ratatui_buffer().unwrap();
        let first = item_row(&shell, "alpha-child").unwrap();
        let second = item_row(&shell, "alpha-two").unwrap();
        let a = buf[(first.x + 3, first.y)].fg;
        let b = buf[(second.x + 3, second.y)].fg;
        let workspace = buf[(first.x, first.y)].fg;
        assert_ne!(a, b, "items in one workspace differ");
        assert_ne!(a, workspace);
        assert_ne!(b, workspace);
        if palette == Palette::terminal() {
            for taken in [
                Color::Gray,
                Color::Green,
                Color::Yellow,
                Color::Cyan,
                Color::LightRed,
            ] {
                assert!(
                    a != taken && b != taken,
                    "{a:?}/{b:?} collides with {taken:?}"
                );
            }
        }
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
    let mut state = ClientShellState::new(ClientShellConfig::from_config_for(
        &legacy_shell_config(),
        false,
    ));
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    for (nerd, open, closed) in [(true, OPEN, CLOSED), (false, "[-]", "[+]")] {
        state.config.sidebar_icons = if nerd {
            SidebarIcons::default()
        } else {
            icons_from(ASCII)
        };
        state.collapsed_groups.clear();
        let buf = state.compose(106, 24).unwrap().to_ratatui_buffer().unwrap();
        let hit = state
            .hits
            .workspaces
            .iter()
            .find(|hit| hit.workspace_id == "ws_1")
            .unwrap();
        let (toggle, key) = hit.group_toggle.clone().expect("parent group toggle");
        let rect = hit.rect;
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
        let buf = state.compose(106, 24).unwrap().to_ratatui_buffer().unwrap();
        let text = row(&buf);
        assert!(text.starts_with(closed), "nerd={nerd}: {text}");
        assert!(
            !text.contains('▾') && !text.contains('▸'),
            "no triangle: {text}"
        );
    }
}
