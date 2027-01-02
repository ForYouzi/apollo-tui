//! The palette has a line for everything a person can do.
use super::*;
use crate::api::schema::{Method, PaneMoveDestination};
use crate::client::shell::command_palette::CommandPalette;
use crate::client::shell::machine_box::BoxKey;
use crate::client::shell::state::{ClientContextMenuAction, ClientMobileTarget, ShellHitMap};

/// How a person reaches the same without the menu, the click or the request.
#[derive(Clone, Copy)]
enum Way {
    Line(&'static str),
    /// Why there is no line.
    None(&'static str),
}
use Way::{Line, None as No};

/// The way of each variant or field. It doesn't compile while one is missing.
macro_rules! ways {
    (enum $type:ident { $($name:ident => $way:expr,)* }) => {{
        fn _every(value: &$type) {
            match value { $($type::$name { .. } => {})* }
        }
        vec![$((concat!(stringify!($type), "::", stringify!($name)), $way),)*]
    }};
    (struct $type:ident { $($name:ident => $way:expr,)* }) => {{
        fn _every(value: $type) {
            let $type { $($name: _,)* } = value;
        }
        vec![$((stringify!($name), $way),)*]
    }};
}

const DRAWN: Way = No("it says where something is, and is no button");
const SCROLLING: Way = No("scrolling");
const MOVING: Way = No("moving in a list that is open");
const TYPING: Way = No("typing in what is open");
const CLOSING: Way = No("answering or closing what is open");
const INNER: Way = No("the client does it by itself, or as a part of an action");

fn menus() -> Vec<(&'static str, Way)> {
    ways!(enum ClientContextMenuAction {
        FocusWorkspace => Line("agents_this_workspace"),
        AllWorkspaces => Line("agents_all_workspaces"),
        // The same words for a workspace and a tab.
        Rename => Line("rename_workspace"),
        Close => Line("close_workspace"),
        NewWorktree => Line("new_worktree"),
        OpenWorktree => Line("open_worktree"),
        RemoveWorktree => Line("remove_worktree"),
        ToggleGroup => Line("worktree_group"),
        NewTab => Line("new_tab"),
        StartAgent => Line("start_agent"),
        RenameAgent => Line("rename_agent"),
        Peek => Line("focus_agent"),
        KeepAsTab => Line("keep_agent"),
        SendBack => Line("agent_to_background"),
        Interrupt => Line("interrupt_agent"),
        EndAgent => Line("end_agent"),
        RenameMachine => Line("rename_machine"),
        Heading => No("a line over the next ones, which does nothing"),
        JoinWorkspace => Line("join_workspace"),
        Separate => Line("separate_workspace"),
        GroupByMachine => Line("group_by_machine"),
        GroupByWorkspace => Line("group_by_workspace"),
        SortInOrder => Line("agent_order"),
        SortByPriority => Line("agent_order"),
        RenamePane => Line("rename_pane"),
        ClearPaneName => Line("clear_pane_name"),
        SwapWithFocusedPane => Line("swap_pane"),
        // The same words for a tab and a pane.
        MoveInto => Line("join_tab"),
        SplitRight => Line("split_vertical"),
        SplitDown => Line("split_horizontal"),
        Zoom => Line("zoom"),
        ToggleRightClickPassthrough => Line("pane_right_clicks"),
        ClosePane => Line("close_pane"),
        CloseKeepAgents => Line("close_tab_keep_agents"),
        ReattachDetachedAgent => Line("agent_from_background"),
        StopDetachedAgent => Line("stop_background_agent"),
    })
}

fn clicks() -> Vec<(&'static str, Way)> {
    let mut clicks = ways!(struct ShellHitMap {
        open_workspace_tree => Line("workspace_picker"),
        clear_workspace_pin => Line("agents_all_workspaces"),
        focus_index => DRAWN,
        tree_selected => DRAWN,
        tree_toggles => Line("tree_fold"),
        tree_age_deadline => DRAWN,
        veils => Line("connect_to_remote"),
        veils_change => DRAWN,
        tree_rows => Line("focus_agent"),
        copy_link_surface => DRAWN,
        machines => Line("connect_to_remote"),
        workspaces => Line("switch_workspace"),
        workspace_body => SCROLLING,
        workspace_scrollbar => SCROLLING,
        workspace_scroll_metrics => SCROLLING,
        workspace_max_scroll => SCROLLING,
        tabs => Line("switch_tab"),
        far_tabs => Line("switch_tab"),
        panes => Line("focus_pane_left"),
        panes_of => DRAWN,
        link_covered => DRAWN,
        link_popup => DRAWN,
        popup => TYPING,
        peek_close => CLOSING,
        pane_splits => Line("resize_mode"),
        agents => Line("focus_agent"),
        endpoint_agents => Line("focus_agent"),
        detached_agents => Line("agent_from_background"),
        agent_body => SCROLLING,
        agent_scrollbar => SCROLLING,
        agent_scroll_metrics => SCROLLING,
        agent_max_scroll => SCROLLING,
        agent_sort_toggle => Line("agent_order"),
        list_menu => Line("group_by_workspace"),
        sidebar_divider => Line("sidebar_wider"),
        sidebar_section_divider => No("dragging the line between two lists, which only a mouse can"),
        sidebar_toggle => Line("toggle_sidebar"),
        new_workspace => Line("new_workspace"),
        new_tab => Line("new_tab"),
        tab_scroll_left => SCROLLING,
        tab_scroll_right => SCROLLING,
        mobile_switch => Line("workspace_picker"),
        mobile_close => CLOSING,
        mobile_targets => Line("workspace_picker"),
        mobile_max_scroll => SCROLLING,
        global_launcher => Line("global_menu"),
        notification_toast => Line("open_notification_target"),
        tab_bar_prefix => DRAWN,
        control_mode_on_tab_row => DRAWN,
        global_menu_rows => MOVING,
        context_menu_rows => MOVING,
        overlay_primary => CLOSING,
        overlay_clear => TYPING,
        overlay_cancel => CLOSING,
        palette_link_cover => DRAWN,
        palette_popup => DRAWN,
        palette_selected => MOVING,
        palette_rows => MOVING,
        navigator_popup => DRAWN,
        navigator_search => TYPING,
        navigator_rows => Line("goto"),
        navigator_selected_row => MOVING,
        navigator_scrollbar => SCROLLING,
        navigator_scroll_metrics => SCROLLING,
        worktree_search => TYPING,
        worktree_rows => MOVING,
        machine_box => Line("connect_to_remote"),
        help_popup => DRAWN,
        help_scrollbar => SCROLLING,
        help_scroll_metrics => SCROLLING,
        help_max_scroll => SCROLLING,
        close_list_max_scroll => SCROLLING,
        settings_popup => DRAWN,
        settings_tabs => Line("settings"),
        settings_choices => Line("settings"),
    });
    clicks.extend(ways!(enum BoxKey {
        Accept => Line("connect_to_remote"),
        Edit => Line("rename_machine"),
        NextField => MOVING,
        TurnOff => Line("disconnect_machine"),
        Remove => Line("remove_machine"),
        Update => Line("update_core"),
        Copy => No("it copies what the box says"),
        Back => CLOSING,
    }));
    clicks.extend(ways!(enum ClientMobileTarget {
        Machine => Line("connect_to_remote"),
        NewWorkspace => Line("new_workspace"),
        Workspace => Line("switch_workspace"),
        NewTab => Line("new_tab"),
        Tab => Line("switch_tab"),
        Agent => Line("focus_agent"),
        Menu => Line("global_menu"),
    }));
    clicks
}

/// What a window can ask for: every key, menu and click ends in one of these.
fn request(name: &str) -> Option<Way> {
    Some(match name {
        "agent.detach" => Line("agent_to_background"),
        "agent.find_installed" | "agent.launch" => Line("start_agent"),
        "agent.interrupt" => Line("interrupt_agent"),
        "agent.message" => No("only a script asks for it"),
        "agent.reattach" => Line("agent_from_background"),
        "agent.rename" => Line("rename_agent"),
        "agent.stop" => Line("stop_background_agent"),
        "workspace.add_part" => INNER,
        "client_shell.surface.set" => INNER,
        "command.invoke" => Line("custom"),
        "integration.install" | "integration.list" => Line("settings"),
        "layout.set_split_ratio" => Line("resize_pane_left"),
        "pane.clear" => Line("clear_pane"),
        "pane.close" => Line("close_pane"),
        "pane.copy_motion" | "pane.copy_search" | "pane.selection.read" => Line("copy_mode"),
        "pane.edit_scrollback" => Line("edit_scrollback"),
        "pane.focus" => Line("last_pane"),
        "pane.focus_direction" => Line("focus_pane_left"),
        "pane.input.set" => Line("pane_right_clicks"),
        "pane.link.activate" | "pane.link.resolve" => Line("copy_link"),
        "pane.move" => Line("move_pane_to_new_tab"),
        "pane.path.at" => No("a path is chosen with the pointer"),
        "pane.rename" => Line("rename_pane"),
        "pane.resize" => Line("resize_pane_left"),
        "pane.scroll" => SCROLLING,
        "pane.split" => Line("split_vertical"),
        "pane.step" => Line("move_pane_left"),
        "pane.swap" => Line("swap_pane"),
        "pane.zoom" => Line("zoom"),
        "popup.close" => CLOSING,
        "server.reload_config" => Line("reload_config"),
        "tab.close" => Line("close_tab"),
        "tab.create" => Line("new_tab"),
        "tab.detach_close" => Line("close_tab_keep_agents"),
        "tab.focus" => Line("switch_tab"),
        "tab.join" => Line("join_tab"),
        "tab.move" => Line("move_tab_next"),
        "tab.rename" => Line("rename_tab"),
        "workspace.close" => Line("close_workspace"),
        "workspace.create" => Line("new_workspace"),
        "workspace.focus" => Line("switch_workspace"),
        "workspace.move" | "workspace.move_block" => Line("workspace_later"),
        "workspace.rename" => Line("rename_workspace"),
        "worktree.create" => Line("new_worktree"),
        "worktree.list" | "worktree.open" => Line("open_worktree"),
        "worktree.remove" => Line("remove_worktree"),
        _ => return None,
    })
}

/// The settings under `[keys]` that are no command of their own.
fn other_key(name: &str) -> Option<Way> {
    Some(match name {
        "prefix" => No("it only begins the keys of control mode"),
        "remote_image_paste" => TYPING,
        // A row for each custom command.
        "command" => Line("custom"),
        "indexed" => Line("switch_tab"),
        _ if name.starts_with("navigate_") => MOVING,
        _ => return None,
    })
}

fn detached(id: &str, name: &str) -> crate::api::schema::DetachedAgentInfo {
    serde_json::from_value(serde_json::json!({
        "terminal_id": id, "name": name, "agent": "claude", "agent_status": "working",
        "cwd": "/repo", "detached_at_unix_ms": 0,
    }))
    .unwrap()
}

fn agent(pane: &str, name: &str, status: AgentStatus, seq: u64) -> ClientShellAgent {
    ClientShellAgent {
        pane_id: pane.into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_1".into(),
        name: Some(name.into()),
        display_agent: None,
        agent: Some("claude".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: status,
        state_change_seq: seq,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: false,
    }
}

/// Two panes in a tab, one more tab, one more workspace, and an agent in the background.
fn busy() -> ClientShellSnapshot {
    let mut s = snapshot();
    let mut pane = s.panes[0].clone();
    (pane.pane_id, pane.focused) = ("pane_2".into(), false);
    pane.label = Some("server".into());
    s.panes.push(pane);
    let mut tab = s.tabs[0].clone();
    (tab.tab_id, tab.number, tab.focused) = ("tab_2".into(), 2, false);
    tab.label = "build".into();
    s.tabs.push(tab);
    let mut workspace = s.workspaces[0].clone();
    (workspace.workspace_id, workspace.focused) = ("ws_2".into(), false);
    workspace.label = "店面".into();
    s.workspaces.push(workspace);
    s
}

fn shell(config: &str, core: ClientShellSnapshot) -> ClientShellState {
    let config = legacy_shell_config_with(config);
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&config));
    let facts = crate::protocol::endpoint::SessionFacts {
        detached_agents: vec![detached("t9", "night shift")],
        ..Default::default()
    };
    shell.install_endpoint_snapshot(
        &ClientEndpointId::Local,
        1,
        crate::protocol::endpoint::EndpointSnapshot {
            core,
            session_facts: Some(facts),
        },
        true,
    );
    shell.set_pane_surface(surface());
    shell
}

fn rows(shell: &ClientShellState, search: &str) -> Vec<(String, Option<&'static str>)> {
    let palette = CommandPalette {
        query: TextEditor::new(search, false),
        ..Default::default()
    };
    let rows = shell.palette_rows(&palette).into_iter();
    rows.map(|row| (row.label, row.disabled)).collect()
}

/// Searches, takes the row, and gives the request that goes out.
fn choose(shell: &mut ClientShellState, search: &str) -> Method {
    shell.handle_input_bytes(b"\x02p");
    shell.handle_input_bytes(search.as_bytes());
    let frame = shell.compose(106, 30).unwrap();
    let text = frame_rows(&frame).join("\n");
    present_shell_test_frame(shell, frame);
    let out = shell.handle_input_bytes(b"\r");
    let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
        panic!("{search}: {:?}\n{text}", out.actions);
    };
    assert!(shell.presented_request_current(request), "{search}");
    let method = request.method.clone();
    let done = Ok(crate::api::schema::ResponseResult::Ok {});
    shell.handle_endpoint_result("boot-1", &request.id, done);
    method
}

#[test]
fn every_key_menu_and_click_has_a_line_in_the_palette() {
    let mut core = busy();
    core.agents
        .push(agent("pane_2", "tests", AgentStatus::Done, 3));
    core.commands.push(crate::protocol::ClientShellCommand {
        command_id: "cmd_1".into(),
        action: crate::protocol::ClientShellCommandAction::Shell,
        binding_label: "prefix+f12".into(),
        binding_labels: vec!["prefix+f12".into()],
        description: Some("yes".into()),
    });
    let own = "[[keys.command]]\nkey = 'prefix+f12'\ntype = 'shell'\ncommand = 'true'\n";
    let shell = shell(own, core);
    let rows = shell.palette_rows(&CommandPalette::default());
    let has = |id: &str| rows.iter().any(|row| row.id == id);

    let mut ways: Vec<(String, Way)> = Vec::new();
    let commands = crate::input::COMMANDS.iter().map(|spec| spec.id);
    let indexed = crate::input::INDEXED.iter().map(|spec| spec.id);
    let apollo = crate::input::APOLLO_COMMANDS.iter().map(|spec| spec.id);
    let own: Vec<_> = commands.chain(indexed).chain(apollo).collect();
    ways.extend(own.iter().map(|id| (id.to_string(), Line(id))));
    let keys: toml::Table =
        toml::from_str(&toml::to_string(&crate::config::KeysConfig::default()).unwrap()).unwrap();
    for name in keys.keys() {
        if !own.contains(&name.as_str()) {
            let way = other_key(name).unwrap_or_else(|| panic!("no line for the key {name}"));
            ways.push((name.clone(), way));
        }
    }
    for operation in Method::OPERATIONS.iter().filter(|known| known.client_shell) {
        let way = request(operation.name);
        let way = way.unwrap_or_else(|| panic!("no line for the request {}", operation.name));
        ways.push((operation.name.to_owned(), way));
    }
    let listed = menus().into_iter().chain(clicks());
    ways.extend(listed.map(|(name, way)| (name.to_owned(), way)));

    assert!(ways.len() > 200, "{}", ways.len());
    let missing: Vec<_> = ways
        .iter()
        .filter(|(_, way)| match way {
            Line(id) => !has(id),
            No(why) => why.is_empty(),
        })
        .map(|(name, _)| name)
        .collect();
    assert!(missing.is_empty(), "no line for {missing:?}");
}

#[test]
fn every_line_says_why_it_cannot_run() {
    // Nothing is focused, there is no agent and no other pane.
    let mut core = snapshot();
    (core.focused_pane_id, core.focused_tab_id) = (None, None);
    core.panes.clear();
    let mut shell = shell("", core);
    shell.endpoints[0].facts = None;
    for (line, why) in [
        ("interrupt agent", "no working agent"),
        ("send agent to background", "no agent in focused pane"),
        ("bring back agent", "no agent in background"),
        ("stop background agent", "no agent in background"),
        ("newest alert", "no other agent waits for you"),
        ("move pane new tab", "no focused pane"),
        ("move pane new workspace", "no focused pane"),
        ("exchange", "no other pane in tab"),
        ("clear pane name", "no focused pane"),
        ("right-clicks", "no focused pane"),
        ("collapse worktrees", "workspace has no worktrees"),
    ] {
        let found = rows(&shell, line);
        assert!(!found.is_empty(), "{line}");
        assert!(
            found.iter().all(|(_, disabled)| *disabled == Some(why)),
            "{line}: {found:?}"
        );
    }
}

#[test]
fn a_line_for_a_pane_asks_for_what_it_says() {
    let mut shell = shell("", busy());
    let moved = |method: Method| {
        let Method::PaneMove(params) = method else {
            panic!("{method:?}");
        };
        assert!(params.focus && params.pane_id == "pane_1");
        params.destination
    };
    let tab = moved(choose(&mut shell, "pane to tab build"));
    assert!(matches!(tab, PaneMoveDestination::Tab { tab_id, .. } if tab_id == "tab_2"));
    let new_tab = moved(choose(&mut shell, "pane to new tab"));
    assert!(matches!(
        new_tab,
        PaneMoveDestination::NewTab {
            workspace_id: None,
            ..
        }
    ));
    let workspace = moved(choose(&mut shell, "pane to workspace 店面"));
    assert!(matches!(
        workspace,
        PaneMoveDestination::NewTab { workspace_id: Some(id), .. } if id == "ws_2"
    ));
    let new_workspace = moved(choose(&mut shell, "pane to new workspace"));
    assert!(matches!(
        new_workspace,
        PaneMoveDestination::NewWorkspace { .. }
    ));

    let Method::PaneSwap(swap) = choose(&mut shell, "swap pane with server") else {
        panic!("no swap");
    };
    let ends = [swap.source_pane_id, swap.target_pane_id].map(Option::unwrap);
    assert_eq!(ends, ["pane_1", "pane_2"]);
    let Method::PaneInputSet(input) = choose(&mut shell, "right-clicks to pane") else {
        panic!("no input");
    };
    assert_eq!(
        input.right_click,
        crate::api::schema::PaneRightClickTarget::Pane
    );
    assert_eq!(
        rows(&shell, "clear pane name")[0].1,
        Some("pane has no name")
    );

    // What was used last comes first, and only that destination.
    let first: Vec<_> = rows(&shell, "")
        .into_iter()
        .map(|(label, _)| label)
        .collect();
    assert_eq!(
        first[..2],
        ["Send right-clicks to pane", "Swap pane with · server"]
    );
}

#[test]
fn a_line_for_an_agent_asks_for_what_it_says() {
    let mut core = busy();
    core.agents
        .push(agent("pane_1", "claude", AgentStatus::Working, 1));
    let mut shell = shell("", core);
    let target = |method: Method| match method {
        Method::AgentInterrupt(params) => format!("interrupt {}", params.target),
        Method::AgentDetach(params) => format!("detach {}", params.target),
        Method::AgentStop(params) => format!("stop {}", params.target),
        Method::AgentReattach(params) => format!("reattach {} {}", params.target, params.focus),
        other => panic!("{other:?}"),
    };
    for (search, asked) in [
        ("interrupt agent", "interrupt pane_1"),
        ("agent to background", "detach pane_1"),
        ("bring back night", "reattach t9 true"),
        ("stop background night", "stop t9"),
    ] {
        assert_eq!(target(choose(&mut shell, search)), asked);
    }

    // One that claude started, with a tab that a person gave it.
    let starter = crate::protocol::endpoint::Starter {
        id: "pane_2".into(),
        name: "boss".into(),
    };
    let kept = crate::protocol::endpoint::KeptAgent {
        terminal: "t3".into(),
        starter,
    };
    let facts = shell.endpoints[0].facts.as_mut().unwrap();
    std::sync::Arc::make_mut(facts)
        .kept
        .insert("pane_1".into(), kept);
    assert_eq!(rows(&shell, "send back")[0].0, "Send back to boss");
}

#[test]
fn every_agent_without_a_pane_has_a_line_for_its_name() {
    let mut core = busy();
    let mut started = agent("t3", "tests", AgentStatus::Working, 1);
    started.tab_id.clear();
    core.agents.push(started);
    let rows = rows(&shell("", core), "rename agent ·");
    let names: Vec<_> = rows.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(
        names,
        ["Rename agent · tests", "Rename agent · night shift"]
    );
}

#[test]
fn the_newest_alert_is_the_last_agent_that_waits_and_is_not_on_screen() {
    let mut core = busy();
    core.agents = vec![
        agent("pane_1", "here", AgentStatus::Blocked, 9),
        agent("pane_2", "waits", AgentStatus::Blocked, 5),
        agent("pane_3", "works", AgentStatus::Working, 7),
        agent("pane_4", "done", AgentStatus::Done, 4),
    ];
    for id in ["pane_3", "pane_4"] {
        let mut pane = core.panes[1].clone();
        pane.pane_id = id.into();
        core.panes.push(pane);
    }
    let mut shell = shell("", core);
    assert_eq!(
        rows(&shell, "newest alert"),
        [("Go to newest alert".to_owned(), None)]
    );
    let Method::PaneFocus(target) = choose(&mut shell, "newest alert") else {
        panic!("no focus");
    };
    assert_eq!(target.pane_id, "pane_2");
}

#[test]
fn the_worktrees_of_a_workspace_fold_from_the_palette() {
    let mut core = busy();
    for (workspace, linked) in core.workspaces.iter_mut().zip([false, true]) {
        workspace.worktree = Some(crate::protocol::ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: linked,
        });
    }
    let mut shell = shell("", core);
    let folded =
        |shell: &ClientShellState| shell.group_is_collapsed(&ClientEndpointId::Local, "repo");
    for (line, then) in [("collapse worktrees", true), ("expand worktrees", false)] {
        assert_eq!(folded(&shell), !then);
        shell.handle_input_bytes(b"\x02p");
        shell.handle_input_bytes(line.as_bytes());
        let frame = shell.compose(106, 30).unwrap();
        present_shell_test_frame(&mut shell, frame);
        shell.handle_input_bytes(b"\r");
        assert_eq!(folded(&shell), then, "{line}");
    }
}

#[test]
fn the_search_finds_a_line_by_the_words_people_use() {
    let shell = shell("", busy());
    for (words, line) in [
        ("empty terminal", "clear pane"),
        ("pane before", "last pane"),
        ("history editor", "edit scrollback"),
        ("reattach", "Bring back agent · night shift"),
        ("esc stop", "Interrupt agent"),
    ] {
        let found = rows(&shell, words);
        assert!(
            found.iter().any(|(label, _)| label == line),
            "{words}: {found:?}"
        );
    }
}
