use std::io;

pub(crate) const APOLLO_ENV_VAR: &str = "APOLLO_ENV";
pub(crate) const APOLLO_ENV_VALUE: &str = "1";
const NESTED_APOLLO_MESSAGES: [&str; 6] = [
    "inception detected. we need to go deeper... said no one ever.",
    "recursion is a pathway to many abilities some consider to be... unnatural.",
    "you were so preoccupied with whether you could, you didn't stop to think if you should. — dr. malcolm",
    "recursive apolloing is disabled. somewhere, a call stack breathes a sigh of relief.",
    "recursive descent denied. there is, in fact, such a thing as too much apollo.",
    "recursion detected. base case not found. aborting.",
];

mod about;
mod agent_resume;
mod agent_view_eval;
mod api;
mod app;
mod brand;
mod build_info;
mod checksum;
mod cli;
mod client;
mod config;
mod copy_mode;
mod core;
mod detect;
mod engine;
mod events;
mod git_process;
use ghostty_vt as ghostty;
mod import;
mod input;
mod integration;
mod ipc;
mod kitty_graphics;
mod layout;
mod logging;
mod metadata_tokens;
mod noninteractive_process;
mod pane;
use ghostty_vt::pane_graphics_files;
mod persist;
mod place;
mod platform;
mod plugin_command;
mod plugin_installations;
mod plugin_paths;
mod plugin_hooks;
mod plugin_runs;
mod plugin_there;
mod popup_size;
mod protocol;
mod raw_input;
mod remote;
mod render_prof;
mod render_signal;
mod secret;
mod selection;
mod server;
mod session;
mod shared;
mod sound;
mod start_program;
mod terminal;
mod terminal_effects;
mod terminal_modes;
mod terminal_notify;
mod terminal_theme;
mod thread_spawn;
mod ui;
mod version;
mod workspace;
mod worktree;

const DEFAULT_CONFIG: &str = r##"# apollo configuration
# Place this file at ~/.config/apollo/config.toml

# Show first-run notification setup on startup (off by default).
# onboarding = false

# What Apollo writes to its log: "error", "info" or "debug".
# log = "info"

[theme]
# Built-in themes: catppuccin, terminal, tokyo-night, dracula, nord,
#                  gruvbox, one-dark, solarized, kanagawa, rose-pine,
#                  vesper
# name = "gruvbox"

# Follow host terminal light/dark appearance and switch Apollo UI themes.
# Existing manual behavior is unchanged unless this is true.
# auto_switch = false
# dark_name = "catppuccin"
# light_name = "catppuccin-latte"

# Override individual color tokens on top of the base theme.
# Accepts: hex (#rrggbb), named colors, rgb(r,g,b), or panel_bg = "reset"
# [theme.custom]
# accent = "#fabd2f"
# panel_bg = "#141617"
# sidebar_bg = "#141617"
# active_row_bg = "#1d2021"
# selection_bg = "#3c3836"
# surface0 = "#3c3836"
# surface1 = "#32302f"
# surface_dim = "#1d2021"
# overlay0 = "#928374"
# overlay1 = "#d5c4a1"
# text = "#cfbc97"
# subtext0 = "#d5c4a1"
# mauve = "#d3869b"
# green = "#b8bb26"
# yellow = "#fabd2f"
# peach = "#fabd2f"
# red = "#fb4934"
# blue = "#83a598"
# teal = "#8ec07c"

# Layer appearance-specific overrides on top when auto_switch is enabled.
# [theme.custom.light]
# panel_bg = "#eff1f5"
# text = "#4c4f69"
#
# [theme.custom.dark]
# panel_bg = "#1e1e2e"
# text = "#cdd6f4"

[terminal]
# Executable used for new interactive panes.
# Empty means $SHELL, then /bin/sh.
# default_shell = ""

# Startup mode for new interactive pane shells: "auto", "login", or "non_login".
# "auto" uses login shells on macOS and keeps the current behavior elsewhere.
# shell_mode = "auto"

# CWD policy for new panes, tabs, and workspaces when no explicit --cwd is provided.
# Use "follow" to inherit the source pane/workspace, "home" for $HOME,
# "current" for Apollo's process directory, or a fixed path such as "~/Projects".
# new_cwd = "follow"

# Render pane images in Kitty graphics-compatible outer terminals.
# kitty_graphics = true

[keys]
# Prefix key to enter prefix mode (default: "ctrl+q")
# Examples: "ctrl+b", "f12", "esc", "-"
# Action bindings use explicit syntax: "prefix+n" requires the prefix;
# "ctrl+alt+n" is a direct terminal-mode shortcut.
# Accepted key syntax: plain keys, ctrl/shift/alt/cmd/super modifiers, and special keys like enter/tab/esc/left/right/up/down.
# Named punctuation such as minus, comma, ampersand, plus, and backtick is also accepted.
# Most reliable direct bindings are ctrl+letter, function keys, and explicit modified chords.
# alt+..., cmd/super, and punctuation-with-modifiers may depend on your terminal/tmux setup.
# prefix = "ctrl+q"

# Prefix-mode actions
# help = "prefix+?"
# settings = "prefix+shift+s"
# detach = "prefix+d"
# reload_config = "prefix+r"
# open_notification_target = "prefix+shift+o"
# workspace_picker = ["prefix+w", "prefix+s"]
# goto = "prefix+g"
# new_workspace = "prefix+shift+n"
# new_worktree = "prefix+shift+g"
# open_worktree = ""    # optional, unset by default
# remove_worktree = ""  # optional, unset by default; opens confirmation
# rename_workspace = ["prefix+$", "prefix+shift+w"]
# close_workspace = "prefix+shift+d"
# previous_workspace = "" # optional, unset by default
# next_workspace = ""     # optional, unset by default
# previous_agent = "prefix+up"      # previous agent or terminal in sidebar order
# next_agent = "prefix+down"        # next agent or terminal in sidebar order
# previous_agent_only = ""          # optional agent-only cycling, unset by default
# next_agent_only = ""              # optional agent-only cycling, unset by default
# focus_agent = ""        # optional indexed binding, e.g. "prefix+alt+1..9"
# remote_image_paste = "ctrl+v" # only active in apollo --remote; empty disables raw-key image paste
# new_tab = "prefix+c"
# rename_tab = ["prefix+n", "prefix+,"]
# previous_tab = "prefix+left"
# next_tab = "prefix+right"
# move_tab_previous = ""   # optional, e.g. "alt+shift+left" moves the tab toward the front
# move_tab_next = ""       # optional, e.g. "alt+shift+right" moves the tab toward the back
# switch_tab = "prefix+1..9"
# switch_workspace = ""   # optional indexed binding, e.g. "prefix+shift+1..9"
# close_tab = ["prefix+&", "prefix+shift+x"]
# rename_pane = "prefix+shift+p"
# edit_scrollback = "prefix+e"
# clear_pane = ""                  # unbound; e.g. "prefix+ctrl+k"
# focus_pane_left = "prefix+h"
# focus_pane_down = "prefix+j"
# focus_pane_up = "prefix+k"
# focus_pane_right = "prefix+l"
# move_pane_left = "prefix+alt+h"
# move_pane_down = "prefix+alt+j"
# move_pane_up = "prefix+alt+k"
# move_pane_right = "prefix+alt+l"
# cycle_pane_next = "prefix+o"
# cycle_pane_previous = "prefix+shift+tab"
# last_pane = ["prefix+tab", "prefix+;"]
# copy_mode = ["prefix+v", "prefix+["]
# split_vertical = "prefix+|"
# split_horizontal = "prefix+minus"
# close_pane = "prefix+x"
# zoom = "prefix+z"       # legacy alias: fullscreen
# resize_mode = "prefix+shift+r"
# resize_pane_left = "prefix+H"
# resize_pane_down = "prefix+J"
# resize_pane_up = "prefix+K"
# resize_pane_right = "prefix+L"
# toggle_sidebar = "prefix+b"

# Navigate-mode movement. These local shortcuts win while navigate mode is open.
# They are independent from focus_pane_*. Do not include prefix+, esc, enter, tab, or 1..9 here.
# navigate_workspace_up = "up"
# navigate_workspace_down = "down"
# navigate_pane_left = "h"      # left arrow always focuses the pane to the left
# navigate_pane_down = "j"
# navigate_pane_up = "k"
# navigate_pane_right = "l"     # right arrow always focuses the pane to the right

# Custom commands use the same binding syntax.
# type = "shell" runs detached in the background.
# type = "pane" opens a temporary pane and closes it when the command exits.
# type = "popup" opens a session-modal terminal without changing the tab layout.
# Popup width and height accept terminal cells or percentages such as "80%".
# On Windows, command strings run through cmd.exe /d /c. A program without a folder is
# looked for in PATH only: write .\\ before one that is in the folder of the pane.
# [[keys.command]]
# key = "prefix+alt+g"
# type = "popup"
# command = "lazygit"
# width = "80%"
# height = "80%"

# Legacy indexed shortcut config is still parsed for compatibility.
# Prefer switch_tab, switch_workspace, and focus_agent for new configs.
# [keys.indexed]
# tabs = ""       # e.g. "ctrl" makes ctrl+1..9 switch tabs directly
# workspaces = "" # e.g. "ctrl+shift" makes ctrl+shift+1..9 switch workspaces directly
# agents = ""     # e.g. "alt" makes alt+1..9 focus agent rows directly

# Size of new panes while no window is open.
# A window always uses the size of its own terminal.
[server]
# headless_cols = 120
# headless_rows = 40

# [worktrees]
# directory = "~/.apollo/worktrees"

[ui]
# Sidebar width when expanded (columns). A width set with the mouse or keys counts first.
# sidebar_width = 40

# Minimum sidebar width when expanded (columns)
# sidebar_min_width = 18

# Maximum sidebar width when expanded (columns)
# sidebar_max_width = 64

# Start with the sidebar collapsed. Changes take effect on the next launch.
# sidebar_start_collapsed = true

# Collapsed sidebar presentation: "compact" keeps the narrow status rail, "hidden" uses zero width.
# sidebar_collapsed_mode = "hidden"

# Terminal width at or below which Apollo uses the mobile single-column layout.
# Increase this for foldables, tablets, or wide phone terminals.
# mobile_width_threshold = 64

# Capture mouse input for Apollo's mouse UI.
# Set false to let the terminal handle normal clicks, such as Cmd-clicking URLs.
# Pane apps like lazygit and btop can still receive mouse when they request it.
# mouse_capture = true

# Automatically copy text selected with the mouse.
# Set false to retain drag or double-click word selection until Ctrl+C,
# or Cmd+C when the host forwards it, copies and clears it.
# copy_on_select = true

# Host cursor policy: "auto", "native", or "drawn".
# "auto" draws Apollo's own cursor on native Windows builds and WSL to avoid ConPTY cursor flicker, and uses the native terminal cursor elsewhere.
# "native" always uses the outer terminal cursor. "drawn" always draws Apollo's cursor as terminal cell content.
# host_cursor = "auto"

# Optional modifier that forwards right-click hold/drag gestures to pane apps instead of opening Apollo's pane menu.
# Empty/off disables this. Shift is intentionally unsupported because terminals commonly reserve Shift+mouse.
# right_click_passthrough_modifier = ""

# Force a full redraw when the outer terminal regains focus.
# Set false to reduce visible flashing when switching back to Apollo.
# Trade-off: rare host terminal surface corruption may persist until the next full redraw.
# redraw_on_focus_gained = true

# Pane scrollback lines to scroll per mouse wheel notch.
# mouse_scroll_lines = 3

# Ask for confirmation before closing a workspace
# confirm_close = true

# Ask for a tab name before creating a new tab.
# Set false to create tabs immediately with generated names.
# prompt_new_tab_name = false

# Draw borders around split panes.
# "auto" draws them only for split panes, "always" also frames a lone pane
# (only while pane_outer_borders is enabled), "off" disables them.
# Legacy booleans still parse: true = "auto", false = "off".
# pane_borders = "auto"

# Draw borders along the outside edge of the pane area.
# Disable for tmux-style internal splitters without an outside frame.
# pane_outer_borders = false

# Draw interactive scrollbars beside terminal panes.
# Set false to reclaim the scrollbar column and keep it out of terminal-native selections.
# pane_scrollbars = true

# Keep split panes visually separated instead of sharing divider borders.
# pane_gaps = false

# Show detected/reported agent labels in split pane borders when no manual pane name is set.
# show_agent_labels_on_pane_borders = false

# Hide the tab row when a workspace has exactly one tab.
# New tabs can still be created with the configured keybinding.
# hide_tab_bar_when_single_tab = false

# Desktop tab row placement: "top" or "bottom".
# tab_bar_position = "bottom"

# Ordered status entries at the right edge of the desktop tab bar.
# Supported types: zoom, hostname, datetime, text, and command.
# When you set it, it takes the place of tab_bar_right in [apollo.ui].
# On another machine, hostname, datetime and command entries are those of that machine.
# tab_bar_right = [{ type = "zoom" }, { type = "datetime", format = "%H:%M" }]
# tab_bar_right_separator = " "

# Title Apollo writes to the terminal it runs in, which is what window managers
# show in title, tab, and group bars. Tokens are {hostname}, {workspace}, {tab},
# {pane}, and {terminal_title}; {{ and }} are literal braces.
# {hostname} names the machine that the panes run on, also for another machine.
# Set to "" to leave the outer terminal title alone.
# window_title = "{hostname}: {workspace}"

# Agent panel ordering: "spaces" (grouped by space) or "priority" (attention queue).
# "workspaces" is accepted as an alias for "spaces".
# agent_panel_sort = "spaces"

# Agent status indicators: "dots" preserves the compact color marks; "symbols" uses
# distinct static glyphs for blocked, working, done, idle, and unknown states.
# status_indicators = "dots"

# Accent color for highlights, borders, and navigation UI.
# Accepts: hex (#89b4fa), named colors (cyan, blue, magenta), or rgb(r,g,b)
# accent = "cyan"

# Agent rows of the list that is shown while no machine can be reached. The sidebar does not use them.
# Built-ins are state_icon, state_text, status, status_time, machine, workspace, tab,
# pane, agent, terminal_title, and terminal_title_stripped.
# Custom values reported through pane metadata use a $name token.
# A token occurrence may be styled with { token = "workspace", fg = "#89b4fa", bold = true, dim = false }.
# Omitted style fields preserve the contextual default.
# [ui.sidebar.agents]
# Blank rows between agent entries. Set to 1 to restore the previous spacing.
# row_gap = 0
# rows = [["agent"], ["status", "workspace", "machine", "status_time"]]
# Optional canonical agent IDs replace the default rows for matching agents.
# [ui.sidebar.agents.rows_by_agent]
# claude = [["state_icon", "machine", "workspace", "tab"], ["terminal_title_stripped"], ["agent"]]

# Expanded space rows. Built-ins are state_icon, state_text, workspace, branch, and git_status.
# Custom values reported through workspace metadata use a $name token, for example $jj_status.
# Inline token styles accept strict #RGB/#RRGGBB foregrounds plus bold and dim booleans.
# [ui.sidebar.spaces]
# Blank rows between space entries. Set to 1 to restore the previous spacing.
# row_gap = 0
# rows = [["state_icon", "workspace"], ["branch", "git_status"]]

# Background notification popup delivery
[ui.toast]
# off = disable pop-up notifications
# apollo = show in-app toasts
# terminal = ask the outer terminal to show a desktop notification
# system = ask the OS notification service directly
# delivery = "off"
# delay_seconds = 1

[ui.toast.apollo]
# position = "top-left"

[ui.toast.clipboard]
# enabled = true
# position = "top-left"

# Play sounds when agents change state in background workspaces
[ui.sound]
# enabled = true
# Optional custom mp3 sound files. Relative paths are resolved from this config file's directory.
# path = "sounds/notification.mp3"   # one mp3 file for all sound notifications
# done_path = "sounds/done.mp3"      # overrides only finished notifications
# request_path = "sounds/request.mp3" # overrides only needs-attention notifications

# Per-agent overrides: default | on | off
# By default, droid is muted.
# [ui.sound.agents]
# droid = "off"

[session]
# Resume supported AI-agent panes into their native conversation sessions after
# a restart of the computer or of apollo-core. For most agents their hook has to tell the
# conversation: apollo integration install <agent>.
# resume_agents_on_restore = true

[experimental]
# Allow launching apollo from inside an apollo-managed pane.
# allow_nested = false
# While prefix mode is active, temporarily switch the host input source to
# an ASCII-capable mode so prefix commands register even when an IME is
# active, then restore the previous input source when prefix mode exits. On
# macOS this selects the ASCII-capable keyboard layout; on Windows it toggles
# a Korean IME between Hangul and English (other IME languages are left
# unchanged). macOS and Windows only; best-effort. Default: false.
# switch_ascii_input_source_in_prefix = false
# Expose the focused pane's cursor to the outer terminal so macOS input
# methods keep tracking the candidate window when TUIs paint their own
# cursor (Claude Code, pi, codex). Trade-off: extra cursor visible for
# apps that hide it without painting a replacement (vim normal mode, etc.).
# reveal_hidden_cursor_for_cjk_ime = false
# Optional allow-list: only reveal for focused panes whose detected agent
# matches one of these names. Empty means apply to any focused pane.
# If the list contains no valid names, the reveal does not apply.
# Accepted: pi, claude, codex, gemini, cursor, devin, cline, opencode,
# copilot, kimi, kiro, droid, amp, grok, hermes, kilo, qodercli, qoder, qwen,
# qwen-code, letta, letta-code, maki.
# cjk_ime_agents = []
# Cursor shape rendered when reveal_hidden_cursor_for_cjk_ime is true.
# Values: block, steady_block (default), underline, steady_underline, bar, steady_bar.
# cjk_ime_cursor_shape = "steady_block"

[advanced]
# Maximum scrollback buffer size in bytes retained per pane terminal.
# Matches Ghostty's default scrollback-limit behavior.
# scrollback_limit_bytes = 10000000

# More about how the window looks.
# [apollo.ui]
# command_palette_key = "prefix+p"
# rename_agent_key = "prefix+a"
# sidebar_side = "right"
# host_hyperlinks = "always"
# host_cwd = "osc7"
# link_detect = "urls_and_paths"
# tab_label = " {icon} {name}{zoom} "
# tab_zoom_text = " ZOOM"
# tab_caps = ["", ""]
# tab_separator = ""
# tab_bar_new_tab_button = false
# sidebar_group_by = "machine"
# tab_bar_left = [{ type = "session", pad = 1, fg = "#141617", bg = "#fabd2f", bold = true }]
# tab_bar_right = [{ type = "datetime", format = "%H:%M", pad = 1, fg = "#d5c4a1", bg = "#141617" }]

# Sidebar glyph overrides; an omitted key keeps the built-in glyph.
# [apollo.ui.sidebar_icons]
# folder_open = "[-]"
# folder_closed = "[+]"
# terminal = ">_"
# local = "@"
# remote = "#"

# Tab icon overrides; an omitted key keeps the built-in icon.
# [apollo.ui.tab_icons]
# claude = ""
# copilot = ""
# default = ""

# [apollo.ui.tab_style.active]
# fg = "#141617"
# bg = "#83a598"
# bold = true

# [apollo.ui.tab_style.inactive]
# fg = "#d5c4a1"
# bg = "#504945"

# [apollo.ui.tab_style.activity]
# fg = "#ffa598"
# bg = "#504945"
# bold = true

# [apollo.ui.tab_style.bell]
# fg = "#141617"
# bg = "#fb4934"
# bold = true
"##;

// Bundled at build time so the printed skill always matches this binary's release.
const SKILL: &str = include_str!("../../../skills/apollo/SKILL.md");

fn should_block_nested(config: &config::Config) -> bool {
    should_block_nested_for_env(config, std::env::var(APOLLO_ENV_VAR).ok().as_deref())
}

fn should_block_nested_for_env(config: &config::Config, apollo_env: Option<&str>) -> bool {
    !config.experimental.allow_nested && apollo_env == Some(APOLLO_ENV_VALUE)
}

fn random_nested_message() -> &'static str {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as usize)
        .unwrap_or(0);
    let index = (nanos ^ (std::process::id() as usize)) % NESTED_APOLLO_MESSAGES.len();
    NESTED_APOLLO_MESSAGES[index]
}

fn exit_if_nested_disabled(config: &config::Config) {
    if should_block_nested(config) {
        eprintln!("\x1b[1merror:\x1b[0m nested apollo is disabled by default.");
        eprintln!("see configuration if you want to enable it.");
        eprintln!();
        eprintln!("\x1b[2m\"{}\"\x1b[0m", random_nested_message());
        std::process::exit(1);
    }
}

/// Whether this is a terminal of the Apollo app. It names itself as our own panes do, but those
/// have `APOLLO_ENV` too.
fn is_in_the_app(variable: impl Fn(&str) -> Option<String>) -> bool {
    let version = variable("TERM_PROGRAM_VERSION");
    variable("TERM_PROGRAM").as_deref() == Some("kitty")
        && version.is_some_and(|version| version.starts_with("apollo "))
        && variable("APC_TERMINAL_ID").is_some_and(|id| !id.is_empty())
        && variable(APOLLO_ENV_VAR).is_none()
}

/// Two programs with the same layout, one inside the other, would give its panes two sizes.
fn exit_if_in_the_app() {
    if is_in_the_app(|name| std::env::var(name).ok()) {
        eprintln!("Can't open Apollo TUI in the Apollo app. Open it in another terminal.");
        std::process::exit(1);
    }
}

fn args_as_utf8<I>(args: I) -> Result<Vec<String>, String>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    args.into_iter()
        .enumerate()
        .map(|(index, arg)| {
            arg.into_string()
                .map_err(|_| format!("argument {index} is not valid UTF-8"))
        })
        .collect()
}

fn finish_cli(outcome: io::Result<cli::CommandOutcome>) -> io::Result<()> {
    match outcome {
        Ok(cli::CommandOutcome::Handled(code)) => std::process::exit(code),
        Ok(cli::CommandOutcome::NotCli) => Ok(()),
        // As a returned error, it would be printed as Rust writes it, with its quotes escaped.
        Err(err) if core::CoreError::inside(&err).is_some() => {
            eprintln!("{}: {err}", env!("CARGO_BIN_NAME"));
            std::process::exit(1);
        }
        Err(err) => Err(err),
    }
}

/// Only top-level launch arguments reach here, never a subcommand's --workspace flag.
fn launch_workspace(args: &[String]) -> Result<Option<String>, &'static str> {
    let raw = match args {
        [flag, value] if flag == "--workspace" && !value.starts_with('-') => Some(value.as_str()),
        [flag] if flag.starts_with("--workspace=") => flag.strip_prefix("--workspace="),
        _ if args
            .iter()
            .any(|a| a == "--workspace" || a.starts_with("--workspace=")) =>
        {
            return Err("usage: apollo --workspace <name-or-id>")
        }
        _ => None,
    };
    if raw.is_some_and(|x| x.trim().is_empty()) {
        return Err("--workspace needs a nonblank name or ID");
    }
    Ok(raw.map(str::to_owned))
}

fn main() -> io::Result<()> {
    #[cfg(windows)]
    platform::look_only_in_path();
    // First: `ssh` passes its question as an argument, which is not a command.
    #[cfg(unix)]
    if let Some(code) = remote::run_if_askpass_helper() {
        std::process::exit(code);
    }
    let raw_args: Vec<String> = match args_as_utf8(std::env::args_os()) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!("run 'apollo --help' for usage");
            std::process::exit(2);
        }
    };
    logging::start(&raw_args);
    #[cfg(windows)]
    if let Some(result) = platform::maybe_activate_desktop_notification(&raw_args) {
        return result;
    }
    if let Some(outcome) = cli::maybe_run_machine(&raw_args) {
        return finish_cli(outcome);
    }
    let args = match session::configure_from_args(&raw_args) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}");
            if let Some(hint) = import::rename_hint(&raw_args) {
                eprintln!("{hint}");
                std::process::exit(2);
            }
            eprintln!("run 'apollo --help' for usage");
            std::process::exit(2);
        }
    };
    let (args, remote_launch) = match remote::extract_remote_args(&args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!("run 'apollo --help' for usage");
            std::process::exit(2);
        }
    };

    if remote_launch.is_some()
        && args.get(1).is_some()
        && !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "--help" | "-h" | "--version" | "-V" | "--default-config" | "--skill"
            )
        })
    {
        eprintln!("error: --remote can only be used with the default launch command");
        eprintln!("run 'apollo --help' for usage");
        std::process::exit(2);
    }

    let command = args.get(1..).unwrap_or_default();
    if let Some(notice) = brand::update_notice(command) {
        // Even help for these legacy commands must never enter the updater.
        if !cli::print_requested_help(&args)? {
            platform::begin_cli_output();
            println!("{notice}");
        }
        return Ok(());
    }

    finish_cli(cli::maybe_run(&args))?;

    // Subcommands and flags (no TUI, no logging needed)
    if args.get(1).map(|s| s.as_str()) == Some("remote-client-bridge") {
        if let Err(err) = remote::run_remote_client_bridge(&args[2..]) {
            // The other computer shows this line. A returned error would escape its quotes.
            eprintln!("{}: {err}", env!("CARGO_BIN_NAME"));
            std::process::exit(1);
        }
        return Ok(());
    }

    // Hidden client mode: connect to an existing server's client socket.
    if args.get(1).map(|s| s.as_str()) == Some("client") {
        exit_if_in_the_app();
        let loaded_config = config::Config::load();
        exit_if_nested_disabled(&loaded_config.config);
        logging::started();
        return client::run_client(None);
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        platform::begin_cli_output();
        println!("apollo — terminal workspace manager for AI coding agents");
        println!();
        println!("Usage: apollo [--workspace <name-or-id>] [options]");
        println!("       apollo --session <name> [options]");
        println!("       apollo --machine <label-or-id> <command>");
        println!("       apollo --remote <ssh-target> [--session <name>]");
        println!("       apollo session attach <name>");
        println!("       apollo completion zsh");
        println!("       apollo update");
        println!("       apollo machine <subcommand> ...");
        println!("       apollo server stop");
        println!("       apollo server reload-config");
        println!("       apollo api <subcommand> ...");
        println!("       apollo completion <shell>");
        println!("       apollo config <subcommand> ...");
        println!("       apollo workspace <subcommand> ...");
        println!("       apollo worktree <subcommand> ...");
        println!("       apollo tab <subcommand> ...");
        println!("       apollo notification <subcommand> ...");
        println!("       apollo agent <subcommand> ...");
        println!("       apollo pane <subcommand> ...");
        println!("       apollo session <subcommand> ...");
        println!("       apollo integration <subcommand> ...");
        println!("       apollo import [--from <old-session>] [--check]");
        println!();
        println!("Common commands:");
        for (command, description) in [
            ("apollo", "Launch or attach to the persistent session"),
            ("apollo about [--json]", "Show version and system diagnostics"),
            (
                "apollo status [server|client]",
                "Show local client and running server status",
            ),
            (
                "apollo update",
                "Print the installer command; do not install anything",
            ),
            (
                "apollo completion zsh",
                "Generate shell completions for zsh",
            ),
            ("apollo server stop", "End what Apollo runs in apollo-core"),
            (
                "apollo server reload-config",
                "Read config.toml again in every window",
            ),
            (
                "apollo config reset-keys",
                "Back up config.toml and remove custom keybindings",
            ),
            ("apollo machine <subcommand>", "Manage saved SSH machines"),
            (
                "apollo api <subcommand>",
                "Call the JSON API, or show its schema",
            ),
            (
                "apollo workspace <subcommand>",
                "Create, list and change workspaces",
            ),
            (
                "apollo worktree <subcommand>",
                "Create, open and remove git worktrees",
            ),
            ("apollo tab <subcommand>", "Create, list and change tabs"),
            (
                "apollo notification <subcommand>",
                "Show a notification",
            ),
            (
                "apollo agent <subcommand>",
                "Start, prompt, read and name agents",
            ),
            (
                "apollo pane <subcommand>",
                "Split, read and type into panes",
            ),
            (
                "apollo session <subcommand>",
                "Manage named persistent sessions",
            ),
            (
                "apollo import",
                "Make the workspaces of the old server again on apollo-core",
            ),
            (
                "apollo integration <subcommand>",
                "Manage built-in agent integrations",
            ),
        ] {
            println!("  {command:<32} {description}");
        }
        println!();
        println!("Advanced commands:");
        println!(
            "  {:<32} Start apollo-core without a window",
            "apollo server"
        );
        println!();
        println!("Options:");
        println!("  --session <name>    Use or create a named persistent session");
        println!("  --machine <label-or-id>  Run an API command on a saved SSH machine");
        println!("  --remote <target>   Open the apollo-core of another machine through SSH");
        println!("  --remote-keybindings <local|server>");
        println!("                      Keybindings for --remote app attach (default: local)");
        println!("  --default-config    Print default configuration and exit");
        println!("  --skill             Print the agent skill file and exit");
        println!("  --version, -V       Print version and exit");
        println!("  --help, -h          Show this help");
        println!();
        println!("Config: {}", config::config_path().display());
        println!("Logs:   {}", logging::path().display());
        println!("Env:    APOLLO_CONFIG_PATH overrides config file path");
        println!("Home:   https://github.com/apollo-dev-tools/apollo-tui");
        println!();
        println!("{}", cli::AGENT_HELP_FOOTER);
        return Ok(());
    }

    if args.iter().any(|a| a == "--version" || a == "-V") {
        platform::begin_cli_output();
        println!("{}", brand::version_line());
        return Ok(());
    }

    if args.iter().any(|a| a == "--default-config") {
        platform::begin_cli_output();
        print!("{DEFAULT_CONFIG}");
        return Ok(());
    }

    if args.iter().any(|a| a == "--skill") {
        platform::begin_cli_output();
        print!("{SKILL}");
        return Ok(());
    }

    let launch_workspace = match launch_workspace(&args[1..]) {
        Ok(w) => w,
        Err(reason) => {
            eprintln!("{reason}");
            std::process::exit(2);
        }
    };
    if launch_workspace.is_some() && remote_launch.is_some() {
        eprintln!("--workspace is for a local TUI window");
        std::process::exit(2);
    }
    // Reject unknown flags
    let known_flags = [
        "--session",
        "--machine",
        "--remote",
        "--remote-keybindings",
        "--version",
        "-V",
        "--default-config",
        "--skill",
        "--help",
        "-h",
    ];
    for arg in args[1..].iter().filter(|_| launch_workspace.is_none()) {
        let arg_name = arg.split_once('=').map(|(name, _)| name).unwrap_or(arg);
        if arg.starts_with('-') && !known_flags.contains(&arg_name) {
            eprintln!("unknown option: {arg}");
            eprintln!("run 'apollo --help' for usage");
            std::process::exit(2);
        }
        if !arg.starts_with('-')
            && ![
                "server",
                "client",
                "remote-client-bridge",
                "update",
                "status",
                "config",
                "machine",
                "workspace",
                "worktree",
                "pane",
                "session",
                "integration",
            ]
            .contains(&arg.as_str())
        {
            eprintln!("unknown command: {arg}");
            eprintln!("run 'apollo --help' for usage");
            std::process::exit(2);
        }
    }

    exit_if_in_the_app();
    if let Some(remote_launch) = remote_launch {
        logging::started();
        if let Err(err) = remote::run_remote(remote_launch) {
            tracing::error!("ended: {}", logging::known(&err));
            eprintln!("error: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }

    let loaded_config = config::Config::load();
    exit_if_nested_disabled(&loaded_config.config);

    logging::started();
    if let Err(err) = open_window(launch_workspace) {
        tracing::error!("ended: {}", logging::known(&err));
        eprintln!("{}: {err}", env!("CARGO_BIN_NAME"));
        std::process::exit(1);
    }
    Ok(())
}

/// Runs the state on core inside this process, and shows it in this terminal.
fn open_window(workspace: Option<String>) -> io::Result<()> {
    // Before core starts: without a size there is nothing to show.
    platform::terminal_grid_size().map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("cannot attach without a usable terminal: {err}; run inside a terminal"),
        )
    })?;
    import::tell_about_old_server(&core::connect()?);
    engine::start(engine::Role::Window)?;
    client::run_client(workspace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_workspace_requires_one_exact_name_or_id() {
        let parse =
            |v: &[&str]| launch_workspace(&v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(parse(&[]), Ok(None));
        assert_eq!(
            parse(&["--workspace", "Build team"]),
            Ok(Some("Build team".into()))
        );
        assert_eq!(parse(&["--workspace=w1"]), Ok(Some("w1".into())));
        for args in [
            vec!["--workspace"],
            vec!["--workspace="],
            vec!["--workspace", "  "],
            vec!["--workspace=a", "--workspace=b"],
        ] {
            assert!(parse(&args).is_err());
        }
    }

    #[test]
    fn shipped_default_config_text_matches_managed_values_and_effective_defaults() {
        let printed = config::config_with_apollo_for_test(DEFAULT_CONFIG);
        let managed = config::config_with_apollo_for_test(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/dot_configs_apollo.toml"
        )));
        for expected in [config::Config::default(), managed] {
            assert_eq!(printed.onboarding, expected.onboarding);
            assert_eq!(printed.prefix_keys(), expected.prefix_keys());
            assert_eq!(
                format!("{:?}", printed.keybinds()),
                format!("{:?}", expected.keybinds())
            );
            assert_eq!(
                format!("{:?}", printed.theme),
                format!("{:?}", expected.theme)
            );
            assert_eq!(format!("{:?}", printed.ui), format!("{:?}", expected.ui));
            assert_eq!(printed.apollo.ui, expected.apollo.ui);
        }
        assert!(printed.collect_diagnostics().is_empty());
        assert!(printed.apollo.ui.diagnostics().is_empty());
    }

    /// What a person sees when nothing in the text is a comment any more. Prose is left out.
    fn shipped_settings() -> toml::Table {
        let is_setting = |line: &str| {
            let name = line.split(" = ").next().unwrap_or_default();
            let is_name = !name.is_empty()
                && name.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
                });
            let value = line.get(name.len() + 3..).unwrap_or_default();
            let is_value = value.starts_with(['"', '[', '-']) || value.starts_with("true")
                || value.starts_with("false") || value.starts_with(|c: char| c.is_ascii_digit());
            // `type = "popup" opens ...` explains the keys of a command.
            is_name && is_value && name != "type"
        };
        let text: String = DEFAULT_CONFIG
            .lines()
            .map(|line| line.trim_start_matches('#').trim_start())
            .filter(|line| (line.starts_with('[') && line.ends_with(']')) || is_setting(line))
            .map(|line| format!("{line}\n"))
            .collect();
        toml::from_str(&text).unwrap_or_else(|error| panic!("{error}\n{text}"))
    }

    fn take(table: &mut toml::Table, path: &str) -> Option<toml::Value> {
        match path.split_once('.') {
            None => table.remove(path),
            Some((first, rest)) => take(table.get_mut(first)?.as_table_mut()?, rest),
        }
    }

    /// Every setting on its own, with its table around it.
    fn each_setting(table: &toml::Table) -> Vec<(String, toml::Table)> {
        let mut found = Vec::new();
        for (name, value) in table {
            let alone = |value| toml::Table::from_iter([(name.clone(), value)]);
            match value.as_table() {
                // Without its name, a theme brings its own colors.
                Some(inner) if name != "theme" => found.extend(
                    each_setting(inner)
                        .into_iter()
                        .map(|(path, one)| (format!("{name}.{path}"), alone(one.into()))),
                ),
                _ => found.push((name.clone(), alone(value.clone()))),
            }
        }
        found
    }

    #[test]
    fn every_setting_in_the_default_config_shows_its_default() {
        // These show how to write something that has no default.
        const EXAMPLES: [&str; 10] = [
            "theme.dark_name",
            "theme.light_name",
            "theme.custom.light",
            "theme.custom.dark",
            "keys.command",
            "ui.sidebar.agents.rows_by_agent",
            "ui.sound.path",
            "ui.sound.done_path",
            "ui.sound.request_path",
            "apollo.ui.sidebar_icons",
        ];
        let mut settings = shipped_settings();
        for example in EXAMPLES {
            assert!(take(&mut settings, example).is_some(), "{example} is not shown any more");
        }
        let said = |mut config: config::Config| {
            // These are unset, and count as what is shown.
            config.terminal.kitty_graphics = Some(config.kitty_graphics_enabled());
            config.ui.mouse_scroll_lines =
                std::num::NonZeroUsize::new(config.ui.mouse_scroll_lines());
            // The setting of the same name in `[ui]` takes these away.
            let pills = config::Config::default().apollo.ui.tab_bar_right;
            config.apollo.ui.tab_bar_right = config.apollo.ui.tab_bar_right.or(pills);
            format!(
                "{:?}",
                (
                    (config.onboarding, &config.log, &config.theme, &config.terminal),
                    (&config.session, &config.server, &config.update, &config.ui),
                    (&config.worktrees, &config.advanced, &config.experimental, &config.remote),
                    (config.prefix_keys(), config.keybinds(), &config.apollo),
                )
            )
        };
        let default = said(config::Config::default());
        let mistakes = config::mistakes_for_test(&settings.to_string());
        assert!(mistakes.is_empty(), "{mistakes:?}");
        let settings = each_setting(&settings);
        assert!(settings.len() > 130, "only {} settings", settings.len());
        let wrong: Vec<_> = settings
            .iter()
            .filter(|(_, one)| {
                said(config::config_with_apollo_for_test(&one.to_string())) != default
            })
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(wrong, [""; 0], "the shown default is another one than the real one");
    }

    #[test]
    fn default_config_lists_ui_accent_before_nested_tables() {
        let accent_marker = "# accent = \"cyan\"";
        assert_eq!(DEFAULT_CONFIG.matches(accent_marker).count(), 1);

        let accent = DEFAULT_CONFIG.find(accent_marker).unwrap();
        let sidebar = DEFAULT_CONFIG.find("# [ui.sidebar.agents]").unwrap();

        assert!(accent < sidebar);
    }

    #[test]
    fn nested_apollo_blocks_when_env_is_set() {
        let config = config::Config::default();
        assert!(should_block_nested_for_env(&config, Some(APOLLO_ENV_VALUE)));
    }

    #[test]
    fn nested_apollo_does_not_block_when_allowed() {
        let config: config::Config =
            toml::from_str("[experimental]\nallow_nested = true\n").unwrap();
        assert!(!should_block_nested_for_env(
            &config,
            Some(APOLLO_ENV_VALUE)
        ));
    }

    #[test]
    fn nested_apollo_does_not_block_without_env() {
        let config = config::Config::default();
        assert!(!should_block_nested_for_env(&config, None));
    }

    #[test]
    fn a_pane_of_our_own_is_no_terminal_of_the_app() {
        let is_in = |own: Option<&str>, version: &str| {
            is_in_the_app(|name| match name {
                "TERM_PROGRAM" => Some("kitty".to_owned()),
                "TERM_PROGRAM_VERSION" => Some(version.to_owned()),
                "APC_TERMINAL_ID" => Some("t1".to_owned()),
                APOLLO_ENV_VAR => own.map(str::to_owned),
                _ => None,
            })
        };
        assert!(is_in(None, "apollo 1.1.0"));
        assert!(!is_in(Some(APOLLO_ENV_VALUE), "apollo 1.1.0"));
        assert!(!is_in(None, "0.42.0"));
    }

    #[test]
    fn random_nested_message_comes_from_known_set() {
        let message = random_nested_message();
        assert!(NESTED_APOLLO_MESSAGES.contains(&message));
    }

    #[test]
    fn nested_message_strings_no_longer_repeat_apollo_prefix() {
        assert!(NESTED_APOLLO_MESSAGES
            .iter()
            .all(|message| !message.starts_with("apollo:")));
    }

    #[cfg(unix)]
    fn invalid_utf8_arg() -> std::ffi::OsString {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(vec![0xff])
    }

    #[cfg(windows)]
    fn invalid_utf8_arg() -> std::ffi::OsString {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[0xd800])
    }

    #[test]
    fn args_as_utf8_passes_through_valid_arguments() {
        let args = ["apollo", "pane", "get", "pane-1"].map(std::ffi::OsString::from);
        assert_eq!(
            args_as_utf8(args).unwrap(),
            ["apollo", "pane", "get", "pane-1"]
        );
    }

    #[test]
    fn args_as_utf8_reports_the_offending_argument_instead_of_panicking() {
        let args = vec![
            std::ffi::OsString::from("apollo"),
            std::ffi::OsString::from("pane"),
            invalid_utf8_arg(),
        ];
        assert_eq!(
            args_as_utf8(args).unwrap_err(),
            "argument 2 is not valid UTF-8"
        );
    }
}
