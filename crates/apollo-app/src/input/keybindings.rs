use crossterm::event::KeyCode;

use crate::config::{CustomCommandKeybind, Keybinds};

use super::TerminalKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeybindDispatch {
    Direct,
    Prefix,
}

#[derive(Debug, Clone)]
pub(crate) enum KeybindMatch {
    Action(KeybindAction),
    Command(CustomCommandKeybind),
}

impl KeybindMatch {
    /// Whether a held key repeats this command in control mode: only commands
    /// that move or resize by a step. Repeating a create, close or toggle would
    /// do harm.
    pub(crate) fn repeats_while_held(&self) -> bool {
        use KeybindAction::*;
        matches!(
            self,
            Self::Action(
                PreviousWorkspace
                    | NextWorkspace
                    | PreviousAgent
                    | NextAgent
                    | PreviousAgentOnly
                    | NextAgentOnly
                    | PreviousTab
                    | NextTab
                    | MoveTabPrevious
                    | MoveTabNext
                    | FocusPaneLeft
                    | FocusPaneDown
                    | FocusPaneUp
                    | FocusPaneRight
                    | MovePaneLeft
                    | MovePaneDown
                    | MovePaneUp
                    | MovePaneRight
                    | ResizePaneLeft
                    | ResizePaneDown
                    | ResizePaneUp
                    | ResizePaneRight
                    | CyclePaneNext
                    | CyclePanePrevious
            )
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeybindAction {
    NewWorkspace,
    NewWorktree,
    OpenWorktree,
    RemoveWorktree,
    RenameWorkspace,
    CloseWorkspace,
    SwitchWorkspace(usize),
    SwitchTab(usize),
    FocusAgent(usize),
    WorkspacePicker,
    PreviousWorkspace,
    NextWorkspace,
    PreviousAgent,
    NextAgent,
    PreviousAgentOnly,
    NextAgentOnly,
    NewTab,
    RenameTab,
    PreviousTab,
    NextTab,
    MoveTabPrevious,
    MoveTabNext,
    CloseTab,
    RenamePane,
    FocusPaneLeft,
    FocusPaneDown,
    FocusPaneUp,
    FocusPaneRight,
    MovePaneLeft,
    MovePaneDown,
    MovePaneUp,
    MovePaneRight,
    SplitVertical,
    SplitHorizontal,
    ClosePane,
    EditScrollback,
    ClearPane,
    CopyMode,
    Zoom,
    EnterResizeMode,
    ResizePaneLeft,
    ResizePaneDown,
    ResizePaneUp,
    ResizePaneRight,
    ToggleSidebar,
    CyclePaneNext,
    CyclePanePrevious,
    LastPane,
    Help,
    Settings,
    ReloadConfig,
    OpenNotificationTarget,
    Detach,
    OpenNavigator,
}

pub(crate) fn resolve_direct_binding(
    keybinds: &Keybinds,
    key: &TerminalKey,
) -> Option<KeybindMatch> {
    resolve_exact_binding(keybinds, key, KeybindDispatch::Direct)
}

pub(crate) fn resolve_prefix_binding(
    keybinds: &Keybinds,
    key: &TerminalKey,
) -> Option<KeybindMatch> {
    resolve_exact_binding(keybinds, key, KeybindDispatch::Prefix).or_else(|| {
        generated_character_key(key).and_then(|generated_key| {
            resolve_exact_binding(keybinds, &generated_key, KeybindDispatch::Prefix)
        })
    })
}

/// Ordered exactly as keyboard dispatch: the first effective binding wins.
#[derive(Clone, Copy)]
pub(crate) struct CommandSpec {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub action: KeybindAction,
    pub bindings: fn(&Keybinds) -> &crate::config::ActionKeybinds,
}

#[derive(Clone, Copy)]
pub(crate) struct IndexedSpec {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub action: fn(usize) -> KeybindAction,
    pub bindings: fn(&Keybinds) -> &[crate::config::IndexedKeybind],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApolloCommand {
    Palette,
    RenameAgent,
    StartAgent,
    InterruptAgent,
    KeepAgent,
    EndAgent,
    InspectSidebar,
    WorkspaceMenu,
    TabMenu,
    JoinTab,
    PaneMenu,
    GlobalMenu,
    Earlier,
    Later,
    Narrower,
    Wider,
    ResetWidth,
    AgentOrder,
    GroupBy,
    IndexNext,
    IndexPrevious,
    FoldMachine,
    FoldBranch,
    ExpandBranch,
    CopyLink,
    WhatsNew,
}

pub(crate) struct ApolloSpec {
    pub id: &'static str,
    pub action: ApolloCommand,
    pub group: &'static str,
    pub label: &'static str,
    /// One or more shortcuts, joined by ` / ` as help shows them.
    pub key: &'static str,
    pub context: &'static str,
}

impl ApolloSpec {
    pub(crate) fn matches_prefix(&self, key: &TerminalKey) -> bool {
        self.key
            .split(" / ")
            .filter_map(crate::config::apollo_prefix_combo)
            .any(|combo| crate::config::terminal_key_matches_combo(key, combo))
    }
}

impl ApolloCommand {
    /// See [`KeybindMatch::repeats_while_held`].
    pub(crate) fn repeats_while_held(self) -> bool {
        matches!(
            self,
            Self::Earlier
                | Self::Later
                | Self::Narrower
                | Self::Wider
                | Self::IndexNext
                | Self::IndexPrevious
        )
    }
}

macro_rules! commands {
    ($( $field:ident, $action:ident, $group:literal, $label:literal; )*
     @indexed $( $index:ident, $indexed:ident, $ig:literal, $il:literal; )*
     @apollo $( $id:ident, $extra:ident, $eg:literal, $el:literal, $key:literal, $context:literal; )*) => {
        pub(crate) const COMMANDS: &[CommandSpec] = &[$(CommandSpec { id: stringify!($field), group: $group, label: $label, action: KeybindAction::$action, bindings: |keys| &keys.$field },)*];
        pub(crate) const INDEXED: &[IndexedSpec] = &[$(IndexedSpec { id: stringify!($index), group: $ig, label: $il, action: KeybindAction::$indexed, bindings: |keys| &keys.$index },)*];
        pub(crate) const APOLLO_COMMANDS: &[ApolloSpec] = &[$(ApolloSpec { id: stringify!($id), group: $eg, label: $el, key: $key, context: $context, action: ApolloCommand::$extra },)*];
    };
}

commands! {
    help, Help, "Global", "keybinds";
    settings, Settings, "Global", "settings";
    workspace_picker, WorkspacePicker, "Navigation", "workspace navigation";
    new_workspace, NewWorkspace, "Workspaces", "new workspace";
    new_worktree, NewWorktree, "Workspaces", "new worktree";
    open_worktree, OpenWorktree, "Workspaces", "open worktree";
    remove_worktree, RemoveWorktree, "Workspaces", "delete worktree checkout";
    rename_workspace, RenameWorkspace, "Workspaces", "rename workspace";
    close_workspace, CloseWorkspace, "Workspaces", "close workspace";
    previous_workspace, PreviousWorkspace, "Workspaces", "previous workspace";
    next_workspace, NextWorkspace, "Workspaces", "next workspace";
    previous_agent_only, PreviousAgentOnly, "Agents", "previous agent";
    next_agent_only, NextAgentOnly, "Agents", "next agent";
    previous_agent, PreviousAgent, "Agents", "previous agent or terminal";
    next_agent, NextAgent, "Agents", "next agent or terminal";
    new_tab, NewTab, "Tabs", "new tab";
    rename_tab, RenameTab, "Tabs", "rename tab";
    previous_tab, PreviousTab, "Tabs", "previous tab";
    next_tab, NextTab, "Tabs", "next tab";
    move_tab_previous, MoveTabPrevious, "Tabs", "move tab left";
    move_tab_next, MoveTabNext, "Tabs", "move tab right";
    close_tab, CloseTab, "Tabs", "close tab";
    rename_pane, RenamePane, "Panes", "rename pane";
    edit_scrollback, EditScrollback, "Panes", "edit scrollback";
    clear_pane, ClearPane, "Panes", "clear pane";
    copy_mode, CopyMode, "Panes", "copy mode";
    focus_pane_left, FocusPaneLeft, "Panes", "focus pane left";
    focus_pane_down, FocusPaneDown, "Panes", "focus pane down";
    focus_pane_up, FocusPaneUp, "Panes", "focus pane up";
    focus_pane_right, FocusPaneRight, "Panes", "focus pane right";
    move_pane_left, MovePaneLeft, "Panes", "move pane left";
    move_pane_down, MovePaneDown, "Panes", "move pane down";
    move_pane_up, MovePaneUp, "Panes", "move pane up";
    move_pane_right, MovePaneRight, "Panes", "move pane right";
    last_pane, LastPane, "Panes", "last pane";
    cycle_pane_next, CyclePaneNext, "Panes", "cycle pane next";
    cycle_pane_previous, CyclePanePrevious, "Panes", "cycle pane previous";
    split_vertical, SplitVertical, "Panes", "split vertical";
    split_horizontal, SplitHorizontal, "Panes", "split horizontal";
    close_pane, ClosePane, "Panes", "close pane";
    zoom, Zoom, "Panes", "zoom pane";
    resize_mode, EnterResizeMode, "Panes", "resize mode";
    resize_pane_left, ResizePaneLeft, "Panes", "resize pane left";
    resize_pane_down, ResizePaneDown, "Panes", "resize pane down";
    resize_pane_up, ResizePaneUp, "Panes", "resize pane up";
    resize_pane_right, ResizePaneRight, "Panes", "resize pane right";
    toggle_sidebar, ToggleSidebar, "Sidebar", "toggle sidebar";
    reload_config, ReloadConfig, "Global", "reload config";
    open_notification_target, OpenNotificationTarget, "Global", "open notification target";
    detach, Detach, "Global", "detach";
    goto, OpenNavigator, "Navigation", "session navigator";
    @indexed
    switch_tab, SwitchTab, "Tabs", "switch tab";
    switch_workspace, SwitchWorkspace, "Workspaces", "switch workspace";
    focus_agent, FocusAgent, "Agents", "focus agent";
    @apollo
    command_palette, Palette, "Global", "command palette", "prefix+p", "control mode";
    rename_agent, RenameAgent, "Agents", "Rename agent", "prefix+a", "focused agent";
    start_agent, StartAgent, "Agents", "Start an agent...", "prefix+shift+c", "agents of this machine";
    interrupt_agent, InterruptAgent, "Agents", "Interrupt agent", "prefix+shift+i", "working agent";
    keep_agent, KeepAgent, "Agents", "Keep agent as a tab", "prefix+t", "agent in the card over the tab";
    end_agent, EndAgent, "Agents", "End agent", "prefix+shift+e", "agent in the card over the tab";
    inspect_sidebar, InspectSidebar, "Sidebar", "Inspect sidebar entry", "prefix+i", "selected or focused pane";
    workspace_menu, WorkspaceMenu, "Workspaces", "workspace menu", "prefix+f7", "focused workspace";
    tab_menu, TabMenu, "Tabs", "tab menu", "prefix+f8", "focused tab";
    join_tab, JoinTab, "Tabs", "Move into a tab...", "prefix+shift+t", "focused tab";
    pane_menu, PaneMenu, "Panes", "pane menu", "prefix+f9", "focused pane";
    global_menu, GlobalMenu, "Global", "global menu", "prefix+f10", "connected endpoint";
    workspace_earlier, Earlier, "Workspaces", "move workspace earlier", "prefix+shift+up", "adjacent workspace group";
    workspace_later, Later, "Workspaces", "move workspace later", "prefix+shift+down", "adjacent workspace group";
    sidebar_narrower, Narrower, "Sidebar", "narrow sidebar", "prefix+shift+left / prefix+ctrl+left", "expanded desktop sidebar";
    sidebar_wider, Wider, "Sidebar", "widen sidebar", "prefix+shift+right / prefix+ctrl+right", "expanded desktop sidebar";
    sidebar_reset, ResetWidth, "Sidebar", "restore sidebar width", "prefix+ctrl+home", "manual sidebar width";
    group_by, GroupBy, "Sidebar", "switch grouping", "prefix+m", "list in the sidebar";
    agent_order, AgentOrder, "Agents", "switch agent order", "prefix+f6", "expanded sidebar, no custom agent view";
    index_next, IndexNext, "Agents", "preview next agent", "prefix+alt+down", "expanded agent index";
    index_previous, IndexPrevious, "Agents", "preview previous agent", "prefix+alt+up", "expanded agent index";
    tree_fold, FoldBranch, "Navigation", "fold branch", "Left", "tree selector";
    tree_expand, ExpandBranch, "Navigation", "expand branch", "Right", "tree selector";
    machine_fold, FoldMachine, "Navigation", "machine fold", "Space", "navigator machine header";
    copy_link, CopyLink, "Panes", "open cursor link", "o", "copy mode, visible link";
    whats_new, WhatsNew, "Global", "what's new", "Enter", "global menu, release notes";
}

pub(crate) fn resolve_non_indexed_action(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<KeybindAction> {
    COMMANDS
        .iter()
        .find(|spec| action_matches((spec.bindings)(keybinds), key, dispatch))
        .map(|spec| spec.action)
}

pub(crate) fn resolve_custom_command(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<CustomCommandKeybind> {
    keybinds
        .custom_commands
        .iter()
        .find(|binding| match dispatch {
            KeybindDispatch::Direct => binding.bindings.matches_direct_key(key),
            KeybindDispatch::Prefix => binding.bindings.matches_prefix_key(key),
        })
        .cloned()
}

pub(crate) fn resolve_indexed_action(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<KeybindAction> {
    let actual_modifiers = crate::config::normalize_key_combo((key.code, key.modifiers)).1;

    for exact_modifiers in [true, false] {
        let trigger_matches = |binding: &crate::config::IndexedKeybind| {
            let dispatch_matches = match dispatch {
                KeybindDispatch::Direct => binding.trigger.is_direct(),
                KeybindDispatch::Prefix => binding.trigger.is_prefix(),
            };
            let expected_modifiers = crate::config::normalize_key_combo(binding.trigger.combo()).1;
            dispatch_matches && (actual_modifiers == expected_modifiers) == exact_modifiers
        };

        for spec in INDEXED {
            for binding in (spec.bindings)(keybinds) {
                if trigger_matches(binding) {
                    if let Some(index) = binding.matched_index(key) {
                        return Some((spec.action)(index));
                    }
                }
            }
        }
    }

    None
}

fn resolve_exact_binding(
    keybinds: &Keybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> Option<KeybindMatch> {
    resolve_non_indexed_action(keybinds, key, dispatch)
        .map(KeybindMatch::Action)
        .or_else(|| resolve_custom_command(keybinds, key, dispatch).map(KeybindMatch::Command))
        .or_else(|| resolve_indexed_action(keybinds, key, dispatch).map(KeybindMatch::Action))
}

fn generated_character_key(key: &TerminalKey) -> Option<TerminalKey> {
    let mut characters = key.generated_text.as_deref()?.chars();
    let character = characters.next()?;
    if character.is_control() || characters.next().is_some() {
        return None;
    }
    Some(TerminalKey::new(
        KeyCode::Char(character),
        crossterm::event::KeyModifiers::empty(),
    ))
}

fn action_matches(
    bindings: &crate::config::ActionKeybinds,
    key: &TerminalKey,
    dispatch: KeybindDispatch,
) -> bool {
    match dispatch {
        KeybindDispatch::Direct => bindings.matches_direct_key(key),
        KeybindDispatch::Prefix => bindings.matches_prefix_key(key),
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    #[test]
    fn clear_pane_is_unbound_by_default_and_configurable() {
        assert!(crate::config::Config::default()
            .keybinds()
            .clear_pane
            .bindings
            .is_empty());
        let config: crate::config::Config =
            toml::from_str("[keys]\nclear_pane = [\"super+k\", \"prefix+ctrl+k\"]").unwrap();
        assert!(config.collect_diagnostics().is_empty());
        let keybinds = config.keybinds();
        assert!(matches!(
            resolve_direct_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::SUPER)
            ),
            Some(KeybindMatch::Action(KeybindAction::ClearPane))
        ));
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::CONTROL)
            ),
            Some(KeybindMatch::Action(KeybindAction::ClearPane))
        ));
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::SHIFT)
            ),
            Some(KeybindMatch::Action(KeybindAction::ResizePaneUp))
        ));
        assert!(matches!(
            resolve_prefix_binding(
                &keybinds,
                &TerminalKey::new(KeyCode::Char('k'), KeyModifiers::ALT)
            ),
            Some(KeybindMatch::Action(KeybindAction::MovePaneUp))
        ));
    }

    #[test]
    fn one_shared_resolver_handles_direct_prefix_and_indexed_bindings() {
        let keybinds = Keybinds {
            next_tab: crate::config::ActionKeybinds::direct("ctrl+n"),
            ..Keybinds::default()
        };

        let direct = TerminalKey::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert!(matches!(
            resolve_direct_binding(&keybinds, &direct),
            Some(KeybindMatch::Action(KeybindAction::NextTab))
        ));

        let help = TerminalKey::new(KeyCode::Char('?'), KeyModifiers::empty());
        assert!(matches!(
            resolve_prefix_binding(&keybinds, &help),
            Some(KeybindMatch::Action(KeybindAction::Help))
        ));

        let one = TerminalKey::new(KeyCode::Char('1'), KeyModifiers::empty());
        assert!(matches!(
            resolve_prefix_binding(&keybinds, &one),
            Some(KeybindMatch::Action(KeybindAction::SwitchTab(0)))
        ));
    }

    #[test]
    fn prefix_resolution_uses_shared_generated_character_fallback() {
        let keybinds = Keybinds::default();
        let key = TerminalKey::new(KeyCode::Char('/'), KeyModifiers::SHIFT)
            .with_generated_text(Some("?".to_owned()));

        assert!(matches!(
            resolve_prefix_binding(&keybinds, &key),
            Some(KeybindMatch::Action(KeybindAction::Help))
        ));
    }
}
