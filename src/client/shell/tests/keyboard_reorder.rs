use super::*;

const UP: &[u8] = b"\x02\x1b[1;2A";
const DOWN: &[u8] = b"\x02\x1b[1;2B";
type Item<'a> = (&'a str, Option<(&'a str, bool)>);

fn fixture(items: &[Item<'_>], focus: &str, apollo: bool, config: &str) -> ClientShellState {
    let cfg = if config.is_empty() {
        legacy_shell_config()
    } else {
        toml::from_str(config).expect("test config")
    };
    let mut state = ClientShellState::new(ClientShellConfig::from_config_for(&cfg, apollo));
    let mut snap = snapshot();
    let base = snap.workspaces[0].clone();
    snap.workspaces = items
        .iter()
        .enumerate()
        .map(|(i, &(id, tree))| ClientShellWorkspace {
            workspace_id: id.into(),
            focused: id == focus,
            number: i + 1,
            worktree: tree.map(|(key, linked)| ClientShellWorktree {
                key: key.into(),
                label: key.into(),
                is_linked_worktree: linked,
            }),
            ..base.clone()
        })
        .collect();
    snap.focused_workspace_id = Some(focus.into());
    state.set_snapshot(Box::new(snap));
    state
}

fn check_move(state: &mut ClientShellState, key: &[u8], ids: &[&str], before: Option<&str>) {
    let focus = state
        .snapshot
        .as_ref()
        .unwrap()
        .focused_workspace_id
        .clone();
    let out = state.handle_input_bytes(key);
    assert!(out.requests.is_empty());
    let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
        panic!("expected one reorder: {:?}", out.actions)
    };
    let crate::api::schema::Method::WorkspaceMoveBlock(params) = &request.method else {
        panic!("expected identity-based reorder, got {:?}", request.method)
    };
    assert_eq!(params.workspace_ids, ids);
    assert_eq!(params.before_workspace_id.as_deref(), before);
    assert_eq!(state.snapshot.as_ref().unwrap().focused_workspace_id, focus);
    assert_eq!(state.mode, ClientShellMode::Terminal);
}

#[test]
fn keyboard_reorder_moves_one_whole_displayed_group_and_preserves_focus() {
    let ordinary = [("a", None), ("b", None), ("c", None), ("d", None)];
    let mut state = fixture(&ordinary, "b", true, "");
    check_move(&mut state, UP, &["b"], Some("a"));
    check_move(&mut state, DOWN, &["b"], Some("d"));
    check_move(&mut fixture(&ordinary, "c", true, ""), DOWN, &["c"], None);
    let linked = Some(("repo", true));
    let root = Some(("repo", false));
    // The UI draws the group where its first raw member occurs, even if it is a child.
    let child_first = [("child", linked), ("parent", root), ("ordinary", None)];
    check_move(
        &mut fixture(&child_first, "ordinary", true, ""),
        UP,
        &["ordinary"],
        Some("child"),
    );
    let members = [
        ("a", None),
        ("child", linked),
        ("b", None),
        ("parent", root),
        ("duplicate", root),
        ("c", None),
    ];
    let mut collapsed = fixture(&members, "duplicate", true, "");
    collapsed.toggle_collapsed_group(&ClientEndpointId::Local, "repo".into());
    check_move(
        &mut collapsed,
        UP,
        &["child", "parent", "duplicate"],
        Some("a"),
    );
    check_move(
        &mut collapsed,
        DOWN,
        &["child", "parent", "duplicate"],
        Some("c"),
    );
    let no_parent = [("a", None), ("orphan", linked), ("b", None)];
    check_move(
        &mut fixture(&no_parent, "b", true, ""),
        UP,
        &["b"],
        Some("orphan"),
    );
    let no_child = [("first", root), ("a", None), ("second", root)];
    check_move(
        &mut fixture(&no_child, "second", true, ""),
        UP,
        &["second"],
        Some("a"),
    );
}

#[test]
fn keyboard_reorder_child_first_applies_on_server_and_changes_visible_order() {
    let rows = [
        ("child", Some(("repo", true))),
        ("parent", Some(("repo", false))),
        ("ordinary", None),
    ];
    let mut state = fixture(&rows, "ordinary", true, "");
    let mut snap = state.snapshot.as_deref().unwrap().clone();
    let mut server = crate::app::state::AppState::test_new();
    server.workspaces = snap
        .workspaces
        .iter()
        .map(|w| {
            let mut ws = crate::workspace::Workspace::test_new(&w.workspace_id);
            ws.id.clone_from(&w.workspace_id);
            ws
        })
        .collect();
    server.active = Some(2);
    server.selected = 2;
    let out = state.handle_input_bytes(UP);
    let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
        panic!("expected one reorder")
    };
    let crate::api::schema::Method::WorkspaceMoveBlock(p) = &request.method else {
        panic!("expected workspace.move_block")
    };
    assert!(server.move_workspace_block(&p.workspace_ids, p.before_workspace_id.as_deref()));
    assert_eq!(server.workspaces[server.active.unwrap()].id, "ordinary");
    snap.workspaces.sort_by_key(|w| {
        server
            .workspaces
            .iter()
            .position(|v| v.id == w.workspace_id)
            .unwrap()
    });
    let displayed: Vec<_> = render::workspace_entries(&snap, &HashSet::new())
        .into_iter()
        .map(|e| snap.workspaces[e.index].workspace_id.as_str())
        .collect();
    assert_eq!(displayed, ["ordinary", "parent", "child"]);
}

#[test]
fn keyboard_reorder_respects_boundaries_binding_precedence_and_endpoint_capabilities() {
    let items = [("a", None), ("b", None), ("c", Some(("k", true)))];
    for (focus, key, apollo) in [
        ("a", UP, true),
        ("c", UP, true),
        ("gone", DOWN, true),
        ("b", UP, false),
    ] {
        let out = fixture(&items, focus, apollo, "").handle_input_bytes(key);
        assert!(out.requests.is_empty() && out.actions.is_empty());
    }
    let mut last = fixture(&items[..2], "b", true, "");
    assert!(last.handle_input_bytes(DOWN).actions.is_empty());
    let mut bound = fixture(
        &items,
        "b",
        true,
        "[keys]\nprefix = 'ctrl+q'\ndetach = 'prefix+shift+up'",
    );
    assert!(bound.handle_input_bytes(b"\x11\x1b[1;2A").detach);
    let mut limited = fixture(&items, "b", true, "");
    limited.set_endpoint_methods(Some(vec!["workspace.move".into()]));
    assert!(limited.handle_input_bytes(UP).actions.is_empty());
    assert!(limited.visible_endpoint_notice.is_some());
    let mut offline = fixture(&items, "b", true, "");
    offline.set_endpoint_status(&ClientEndpointId::Local, ClientEndpointStatus::Reconnecting);
    assert!(offline.handle_input_bytes(UP).actions.is_empty());
}
