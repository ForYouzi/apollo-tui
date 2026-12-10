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
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("ws_1"), "{saved}");
    std::fs::remove_dir_all(root).unwrap();
}
