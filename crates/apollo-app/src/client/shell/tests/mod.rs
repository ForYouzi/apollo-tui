use super::*;
use crate::api::schema::AgentStatus;
use crate::protocol::{
    ClientShellAgent, ClientShellPane, ClientShellTab, ClientShellWorktree, PaneSurfacePane,
    PaneSurfaceSplit, PaneSurfaceSplitDirection, SurfaceRect,
};
use crossterm::event::MouseEvent;
mod text_editing;

/// Stable explicit settings for interaction/geometry regressions written before
/// the managed defaults. Fresh-default behavior has dedicated shipped_defaults tests.
const LEGACY_SHELL_SETTINGS: &str = r#"
onboarding = true
[theme]
name = "catppuccin"
[ui]
sidebar_start_collapsed = false
sidebar_collapsed_mode = "compact"
prompt_new_tab_name = true
pane_outer_borders = true
pane_gaps = true
tab_bar_position = "top"
tab_bar_right = []
[keys]
prefix = "ctrl+b"
settings = "prefix+s"
rename_workspace = "prefix+shift+w"
workspace_picker = "prefix+w"
detach = "prefix+q"
reload_config = "prefix+shift+r"
open_notification_target = "prefix+o"
rename_tab = "prefix+shift+t"
previous_tab = "prefix+p"
next_tab = "prefix+n"
close_tab = "prefix+shift+x"
copy_mode = "prefix+["
swap_pane_left = "prefix+shift+h"
swap_pane_down = "prefix+shift+j"
swap_pane_up = "prefix+shift+k"
swap_pane_right = "prefix+shift+l"
cycle_pane_next = "prefix+tab"
last_pane = []
split_vertical = "prefix+v"
resize_mode = "prefix+r"
resize_pane_left = []
resize_pane_down = []
resize_pane_up = []
resize_pane_right = []
"#;

pub(super) fn legacy_shell_config() -> Config {
    legacy_shell_config_with("")
}

pub(super) fn legacy_shell_config_with(overrides: &str) -> Config {
    fn merge(base: &mut toml::Value, extra: toml::Value) {
        if let (Some(base), Some(extra)) = (base.as_table_mut(), extra.as_table()) {
            for (key, value) in extra {
                if let Some(previous) = base.get_mut(key) { merge(previous, value.clone()); }
                else { base.insert(key.clone(), value.clone()); }
            }
        } else { *base = extra; }
    }
    let mut document: toml::Value = toml::from_str(LEGACY_SHELL_SETTINGS).unwrap();
    let extra: toml::Value = toml::from_str(overrides).unwrap();
    merge(&mut document, extra.clone());
    let mut config = crate::config::config_with_apollo_for_test(&toml::to_string(&document).unwrap());
    // Reset new client presentation defaults, then preserve explicit test overrides below.
    let explicit_ui = config.apollo.ui.clone();
    config.apollo.ui.host_hyperlinks = crate::config::HostHyperlinksConfig::WithoutMouseCapture;
    config.apollo.ui.link_detect = crate::config::LinkDetectConfig::Off;
    config.apollo.ui.host_cwd = crate::config::HostCwdConfig::Off;
    config.apollo.ui.tab_label = None;
    config.apollo.ui.tab_caps = None;
    config.apollo.ui.tab_bar_new_tab_button = true;
    config.apollo.ui.tab_icons.clear();
    config.apollo.ui.tab_bar_left.clear();
    config.apollo.ui.tab_bar_right = None;
    config.apollo.ui.tab_style.active = Default::default();
    config.apollo.ui.tab_style.inactive = Default::default();
    config.apollo.ui.tab_style.activity = Default::default();
    config.apollo.ui.tab_style.bell = Default::default();
    if let Some(ui) = extra.get("apollo").and_then(|v| v.get("ui")).and_then(toml::Value::as_table) {
        macro_rules! keep { ($($field:ident),*) => { $(if ui.contains_key(stringify!($field)) { config.apollo.ui.$field = explicit_ui.$field.clone(); })* }; }
        keep!(host_hyperlinks, link_detect, host_cwd, tab_label, tab_caps, tab_bar_new_tab_button, tab_icons, tab_bar_left, tab_bar_right, tab_style);
    }
    config
}

/// The apollo config dot-configs install.sh generates (`apollo_tui_generate`).
pub(super) const DOT_CONFIGS_APOLLO: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/dot_configs_apollo.toml"
));

/// An agent without anything special.
pub(super) fn plain_agent() -> ClientShellAgent {
    endpoints::agent("agent", AgentStatus::Idle, 1)
}

fn present_shell_test_frame(
    shell: &mut ClientShellState,
    frame: crate::client::frame_output::ComposedFrame,
) {
    let mut client = crate::client::state::ClientState::test_new();
    std::mem::swap(shell, client.shell.as_mut().unwrap());
    assert!(client.try_present_frame_to(&mut Vec::new(), frame));
    std::mem::swap(shell, client.shell.as_mut().unwrap());
}

/// Composes a frame and shows it: the tree takes a click only for a row that was shown.
fn compose_shown(state: &mut ClientShellState, cols: u16, rows: u16) -> FrameData {
    let frame = state.compose(cols, rows).expect("composed frame");
    let shown = frame.frame.clone();
    present_shell_test_frame(state, frame);
    shown
}

/// The whole tree, as `prefix+w` shows it: also spaces without agents and terminals.
fn compose_tree(state: &mut ClientShellState, cols: u16, rows: u16) -> FrameData {
    if !state.tree_selecting() {
        state.handle_input_bytes(b"\x02w");
    }
    compose_shown(state, cols, rows)
}

/// The list of machines, spaces and agents. It fills the window while the
/// sidebar is hidden and the machine has no terminals to show.
fn compose_list(state: &mut ClientShellState, cols: u16, rows: u16) -> FrameData {
    state.sidebar_collapsed = true;
    state.config.sidebar_collapsed_mode = SidebarCollapsedModeConfig::Hidden;
    state.pane_surface = None;
    state.compose(cols, rows).expect("composed list").frame
}

pub(super) fn snapshot() -> ClientShellSnapshot {
    ClientShellSnapshot {
        boot_id: "boot-1".into(),
        revision: 1,
        config_diagnostic: None,
        product_announcement: None,
        update_available: None,
        update_install_command: "apollo update".into(),
        server_keybindings_toml: None,
        latest_release_notes_available: false,
        integration_updates_available: false,
        worktree_directory: "/tmp/apollo-worktrees".into(),
        release_notes: None,
        focused_workspace_id: Some("ws_1".into()),
        focused_tab_id: Some("tab_1".into()),
        focused_pane_id: Some("pane_1".into()),
        tab_bar_right: Vec::new(),
        tab_bar_right_separator: " ".into(),
        agent_view_label: None,
        agent_order: Vec::new(),
        workspaces: vec![ClientShellWorkspace {
            workspace_id: "ws_1".into(),
            active_tab_id: "tab_1".into(),
            new_workspace_cwd: "/repo".into(),
            number: 1,
            label: "client-shell".into(),
            custom_label: false,
            branch: Some("main".into()),
            git_ahead_behind: None,
            tokens: Vec::new(),
            worktree: None,
            focused: true,
            agent_status: AgentStatus::Idle,
        }],
        tabs: vec![ClientShellTab {
            tab_id: "tab_1".into(),
            workspace_id: "ws_1".into(),
            number: 1,
            label: "1".into(),
            custom_label: false,
            zoomed: false,
            focused: true,
            agent_status: AgentStatus::Idle,
        }],
        panes: vec![ClientShellPane {
            pane_id: "pane_1".into(),
            workspace_id: "ws_1".into(),
            tab_id: "tab_1".into(),
            label: None,
            cwd: Some("/repo".into()),
            foreground_cwd: Some("/repo".into()),
            focused: true,
            right_click_passthrough: false,
        }],
        agents: Vec::new(),
        commands: Vec::new(),
    }
}

fn worktree_list_result(open_workspace_id: Option<&str>) -> crate::api::schema::ResponseResult {
    crate::api::schema::ResponseResult::WorktreeList {
        source: crate::api::schema::WorktreeSourceInfo {
            repo_key: "repo-key".into(),
            repo_name: "repo".into(),
            repo_root: "/repo".into(),
            source_checkout_path: "/repo".into(),
            source_workspace_id: Some("ws_1".into()),
        },
        worktrees: vec![crate::api::schema::WorktreeInfo {
            path: "/repo-feature".into(),
            branch: Some("feature".into()),
            is_bare: false,
            is_detached: false,
            is_prunable: false,
            is_linked_worktree: true,
            open_workspace_id: open_workspace_id.map(str::to_owned),
            label: "repo".into(),
        }],
    }
}

fn surface() -> PaneSurfaceFrame {
    let surface_buffer = Buffer::with_lines(["LIVE", "PANE"]);
    PaneSurfaceFrame {
        boot_id: "boot-1".into(),
        projection_revision: 1,
        surface_revision: 1,
        frame: FrameData::from_ratatui_buffer_with_hyperlinks(
            &surface_buffer,
            Some(crate::protocol::CursorState {
                x: 1,
                y: 1,
                visible: true,
                shape: 2,
            }),
            &[],
        ),
        panes: vec![PaneSurfacePane {
            pane_id: "pane_1".into(),
            content_revision: 0,
            rect: SurfaceRect {
                x: 0,
                y: 0,
                width: 4,
                height: 2,
            },
            inner_rect: SurfaceRect {
                x: 0,
                y: 0,
                width: 4,
                height: 2,
            },
            scrollbar_rect: None,
            scroll: None,
            focused: true,
            mouse_reporting: false,
            sgr_pixel_mouse: false,
            alternate_screen_active: false,
            pixel_width: 0,
            pixel_height: 0,
        }],
        splits: Vec::new(),
        popup: None,
        graphics: crate::protocol::SurfaceGraphicsScene::default(),
    }
}

fn frame_rows(frame: &FrameData) -> Vec<String> {
    frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol.as_str()).collect())
        .collect()
}

/// Absolute cell position of `needle` inside `area`, for style assertions.
fn cell_symbol_position(frame: &FrameData, area: Rect, needle: &str) -> (u16, u16) {
    let rows = frame_rows(frame);
    for y in area.y..area.bottom().min(frame.height) {
        let row = &rows[y as usize];
        let slice = row
            .chars()
            .skip(area.x as usize)
            .take(area.width as usize)
            .collect::<String>();
        if let Some(byte) = slice.find(needle) {
            let column = slice[..byte].chars().count() as u16 + area.x;
            return (column, y);
        }
    }
    let visible = (area.y..area.bottom().min(frame.height))
        .map(|y| {
            rows[y as usize]
                .chars()
                .skip(area.x as usize)
                .take(area.width as usize)
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    panic!("symbol {needle:?} not found in {area:?}: {visible:?}");
}

fn pane_scroll_result(
    offset_from_bottom: u64,
    max_offset_from_bottom: u64,
    viewport_rows: u64,
) -> crate::api::schema::ResponseResult {
    crate::api::schema::ResponseResult::PaneInfo {
        pane: crate::api::schema::PaneInfo {
            pane_id: "pane_1".into(),
            terminal_id: "terminal_1".into(),
            workspace_id: "ws_1".into(),
            tab_id: "tab_1".into(),
            focused: true,
            cwd: None,
            foreground_cwd: None,
            restore_error: None,
            label: None,
            agent: None,
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            display_agent: None,
            agent_status: crate::api::schema::AgentStatus::Unknown,
            state_labels: HashMap::new(),
            tokens: HashMap::new(),
            agent_session: None,
            scroll: Some(crate::api::schema::PaneScrollInfo {
                offset_from_bottom,
                max_offset_from_bottom,
                viewport_rows,
            }),
            revision: 0,
        },
    }
}

fn copy_search_result(
    matches: Vec<crate::api::schema::PaneTextRange>,
    current: Option<u32>,
) -> crate::api::schema::ResponseResult {
    let total = matches.len() as u64;
    crate::api::schema::ResponseResult::PaneCopySearch {
        pane_id: "pane_1".into(),
        content_revision: 0,
        matches,
        total,
        current,
        current_global: current.map(u64::from),
    }
}

fn surface_with_popup() -> PaneSurfaceFrame {
    let mut surface = surface();
    let popup_buffer = Buffer::with_lines(["popup-live", "", ""]);
    surface.popup = Some(Box::new(crate::protocol::ClientShellPopupSurface {
        terminal_id: "terminal-popup".into(),
        title: "popup title".into(),
        width: Some(crate::protocol::ClientShellPopupSize::Cells(12)),
        height: Some(crate::protocol::ClientShellPopupSize::Cells(5)),
        frame: FrameData::from_ratatui_buffer_with_hyperlinks(
            &popup_buffer,
            Some(crate::protocol::CursorState {
                x: 2,
                y: 1,
                visible: true,
                shape: 1,
            }),
            &[],
        ),
        mouse_reporting: true,
        sgr_pixel_mouse: false,
        pixel_width: 0,
        pixel_height: 0,
        peek: None,
    }));
    surface
}

mod agents_worktrees_notifications;
mod settings_file;
mod chrome_context;
mod close_pane;
mod close_tab;
mod control_mode;
mod command_lines;
mod command_palette;
mod copy;
mod endpoint_requests;
mod endpoints;
mod graphics;
mod host_links;
mod input_conformance;
#[path = "input.rs"]
mod input_domain;
mod keybindings_settings;
mod keyboard_context;
mod keyboard_display;
mod keyboard_link;
mod keyboard_reorder;
mod link_hover;
mod machines;
mod mobile;
mod mouse_selection;
mod peek;
mod popup_focus_projection;
mod start_agent;
mod startup_overlays;
mod tab_golden;
mod tab_look;
mod typing_ahead;
