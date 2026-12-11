use super::*;

fn temp_root(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("apollo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn sidebar_memory_loads_from_the_preferences_sibling_file() {
    let root = temp_root("sidebar-memory-load");
    std::fs::write(
        root.join("prefs.apollo-sidebar.json"),
        br#"{"folded_workspaces":["local\tws_1"]}"#,
    )
    .unwrap();
    let shell = ClientShellState::new(
        ClientShellConfig::from_config_for(&legacy_shell_config(), true)
            .with_preferences_path(root.join("prefs.json")),
    );
    assert!(shell.workspace_folded(&ClientEndpointId::Local, "ws_1"));
    assert!(!shell.workspace_folded(&ClientEndpointId::Local, "ws_2"));
    assert!(!shell.workspace_folded(&ClientEndpointId::Ssh(crate::client::endpoint::ProfileId::generate()), "ws_1"));
    std::fs::write(root.join("prefs.apollo-sidebar.json"), b"\0garbage").unwrap();
    let shell = ClientShellState::new(
        ClientShellConfig::from_config_for(&legacy_shell_config(), true)
            .with_preferences_path(root.join("prefs.json")),
    );
    assert!(!shell.workspace_folded(&ClientEndpointId::Local, "ws_1"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sidebar_memory_folding_a_workspace_row_is_persisted() {
    let root = temp_root("sidebar-memory-fold");
    let path = root.join("prefs.apollo-sidebar.json");
    let mut shell = populated_tree_shell();
    shell.config.preferences_path = Some(root.join("prefs.json"));
    shell.compose(120, 40).unwrap();
    let id = shell
        .tree
        .rows
        .iter()
        .find(|row| row.label == "alpha-space")
        .unwrap()
        .id
        .clone();
    let mut out = ClientShellInput::default();
    shell.fold_tree(&id, true, &mut out);
    assert!(shell.tree.folded.contains(&id), "tree folds stay in sync");
    assert!(shell.workspace_folded(&ClientEndpointId::Local, "ws_1"));
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("local\\tws_1"), "{saved}");

    shell.compose(120, 40).unwrap();
    let mut out = ClientShellInput::default();
    shell.fold_tree(&id, false, &mut out);
    assert!(!shell.workspace_folded(&ClientEndpointId::Local, "ws_1"));
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["folded_workspaces"], serde_json::json!([]));
    assert!(saved["workspace_inks"]["local\tws_1"].is_object());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sidebar_memory_preserves_offline_endpoint_entries_when_local_updates() {
    let root = temp_root("sidebar-memory-offline");
    let prefs = root.join("prefs.json");
    let mut shell = populated_tree_shell();
    shell.config.preferences_path = Some(prefs.clone());
    let profile = remote_profile();
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    shell.set_endpoint_catalog(&[profile]);
    shell.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    shell.set_endpoint_snapshot_for_generation(&remote, 2, shell.snapshot.clone().unwrap());
    let remote_ws1 = shell.sidebar_memory.workspace_ink(&remote.storage_key(), "ws_1");
    assert!(remote_ws1.is_some());

    // Remote disconnects; local updates must not evict remote's saved slots.
    shell.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
    let mut snap = shell.snapshot.clone().unwrap();
    snap.workspaces.retain(|w| w.workspace_id == "ws_1");
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 2, snap);
    assert_eq!(
        shell.sidebar_memory.workspace_ink(&remote.storage_key(), "ws_1"),
        remote_ws1
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sidebar_memory_solo_folded_workspace_can_unfold_after_gaining_linked_worktree() {
    let root = temp_root("sidebar-memory-solo-to-group");
    let prefs = root.join("prefs.json");
    let mut shell = populated_tree_shell();
    shell.config.preferences_path = Some(prefs.clone());
    shell.compose(120, 40).unwrap();

    // Fold ws_1 while it has no linked worktree (persists in sidebar_memory).
    let ws1_id = shell
        .tree
        .rows
        .iter()
        .find(|r| {
            matches!(&r.id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_1")
        })
        .unwrap()
        .id
        .clone();
    let mut out = ClientShellInput::default();
    shell.fold_tree(&ws1_id, true, &mut out);
    assert!(shell.workspace_folded(&ClientEndpointId::Local, "ws_1"));

    // ws_1 now gains a linked worktree sharing repo key "repo".
    let mut snap = shell.snapshot.clone().unwrap();
    snap.workspaces[0].worktree = Some(ClientShellWorktree {
        key: "repo".into(),
        label: "repo".into(),
        is_linked_worktree: false,
    });
    snap.workspaces[1].worktree = Some(ClientShellWorktree {
        key: "repo".into(),
        label: "repo".into(),
        is_linked_worktree: true,
    });
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, snap.clone());
    shell.compose(120, 40).unwrap();

    // ws_1 is folded (due to saved solo fold); unfolding must clear both group and solo fold state.
    let ws1_row_id = shell
        .tree
        .rows
        .iter()
        .find(|r| {
            matches!(&r.id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_1")
        })
        .unwrap()
        .id
        .clone();
    let mut out = ClientShellInput::default();
    shell.fold_tree(&ws1_row_id, false, &mut out);
    shell.compose(120, 40).unwrap();
    assert!(!shell.collapsed_groups.contains("repo"));
    assert!(!shell.workspace_folded(&ClientEndpointId::Local, "ws_1"));
    assert!(!shell.tree.folded.contains(&ws1_row_id));
    let ws1_row = shell
        .tree
        .rows
        .iter()
        .find(|r| {
            matches!(&r.id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_1")
        })
        .unwrap();
    assert_eq!(ws1_row.folded, Some(false), "ws_1 must unfold cleanly");

    // Verify persistence across reload too.
    let mut reloaded = ClientShellState::new(
        ClientShellConfig::from_config_for(&legacy_shell_config(), true)
            .with_preferences_path(prefs),
    );
    reloaded.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 2, snap);
    reloaded.set_pane_surface(surface());
    reloaded.compose(120, 40).unwrap();
    assert!(!reloaded.workspace_folded(&ClientEndpointId::Local, "ws_1"));
    assert!(!reloaded.collapsed_groups.contains("repo"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sidebar_memory_transient_store_failure_keeps_dirty_flag_for_retry() {
    let root = temp_root("sidebar-memory-retry");
    let blocker = root.join("not-a-dir");
    std::fs::write(&blocker, b"file").unwrap();
    let mut shell = populated_tree_shell();
    shell.config.preferences_path = Some(blocker.join("prefs.json"));
    shell.compose(120, 40).unwrap();
    let id = shell
        .tree
        .rows
        .iter()
        .find(|row| row.label == "alpha-space")
        .unwrap()
        .id
        .clone();
    let mut out = ClientShellInput::default();
    shell.fold_tree(&id, true, &mut out);
    assert!(shell.endpoint_error.is_some(), "store error surfaces");

    // Once the path becomes writable, a retry persists the pending change.
    let valid_prefs = root.join("ok").join("prefs.json");
    shell.config.preferences_path = Some(valid_prefs.clone());
    shell.endpoint_error = None;
    let mut retry_out = ClientShellInput::default();
    shell.persist_sidebar_memory(&mut retry_out);
    assert!(shell.endpoint_error.is_none(), "{:?}", shell.endpoint_error);
    let saved = std::fs::read_to_string(valid_prefs.with_extension("apollo-sidebar.json")).unwrap();
    assert!(saved.contains("local\\tws_1"), "{saved}");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sidebar_memory_preserves_colors_and_folds_across_reorder_close_and_restart() {
    let root = temp_root("sidebar-memory-restart");
    let prefs = root.join("prefs.json");

    let mut shell = ClientShellState::new(
        ClientShellConfig::from_config_for(&legacy_shell_config(), true)
            .with_preferences_path(prefs.clone()),
    );
    shell.sidebar_collapsed = false;
    shell.sidebar_width = 40;
    shell.config.sidebar_width = 40;
    let base_snap = populated_tree_shell().snapshot.unwrap();
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, base_snap.clone());
    shell.set_pane_surface(surface());
    shell.compose(120, 40).unwrap();

    let ws_ink = |s: &ClientShellState, ws: &str| {
        s.tree
            .rows
            .iter()
            .find(|r| {
                matches!(&r.id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == ws)
            })
            .and_then(|r| r.workspace_ink)
    };
    let pane_ink = |s: &ClientShellState, pane: &str| {
        s.tree
            .rows
            .iter()
            .find(|r| {
                matches!(&r.id.target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == pane)
            })
            .and_then(|r| r.item_ink)
    };

    let orig_ws = (
        ws_ink(&shell, "ws_1").unwrap(),
        ws_ink(&shell, "ws_2").unwrap(),
        ws_ink(&shell, "ws_3").unwrap(),
    );
    let orig_panes = (
        pane_ink(&shell, "alpha-child").unwrap(),
        pane_ink(&shell, "pane_1").unwrap(),
    );
    assert_ne!(orig_panes.0, orig_panes.1);

    // Fold ws_2 and persist.
    let ws2_id = shell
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
    shell.fold_tree(&ws2_id, true, &mut out);

    // Restart client & server with new boot_id and reordered workspaces/agents.
    let mut restarted_snap = base_snap;
    restarted_snap.boot_id = "boot-after-restart".into();
    restarted_snap.workspaces.reverse();
    restarted_snap.agents.reverse();
    let mut reloaded = ClientShellState::new(
        ClientShellConfig::from_config_for(&legacy_shell_config(), true)
            .with_preferences_path(prefs),
    );
    reloaded.sidebar_collapsed = false;
    reloaded.sidebar_width = 40;
    reloaded.config.sidebar_width = 40;
    reloaded.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 2, restarted_snap);
    reloaded.set_pane_surface(surface());
    reloaded.compose(120, 40).unwrap();

    assert_eq!(ws_ink(&reloaded, "ws_1"), Some(orig_ws.0));
    assert_eq!(ws_ink(&reloaded, "ws_2"), Some(orig_ws.1));
    assert_eq!(ws_ink(&reloaded, "ws_3"), Some(orig_ws.2));
    assert_eq!(pane_ink(&reloaded, "alpha-child"), Some(orig_panes.0));
    assert_eq!(pane_ink(&reloaded, "pane_1"), Some(orig_panes.1));
    // ws_2 remains folded across restart in both management and everyday views.
    let ws2_row = reloaded
        .tree
        .rows
        .iter()
        .find(|r| {
            matches!(&r.id.target, ClientNavigatorTarget::Workspace { workspace_id, .. } if workspace_id == "ws_2")
        })
        .unwrap();
    assert_eq!(ws2_row.folded, Some(true));
    assert!(
        pane_ink(&reloaded, "pane_2").is_none(),
        "folded ws_2 hides its items after restart"
    );
    std::fs::remove_dir_all(root).unwrap();
}
