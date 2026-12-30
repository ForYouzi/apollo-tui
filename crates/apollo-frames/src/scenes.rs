//! The everyday screens. Each scene starts on a computer of its own.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::frame::Frame;
use crate::host::{Button, HostLook};
use crate::stage::{field, Stage};
use crate::world::World;
use serde_json::json;

pub type Play = fn(&Path) -> Result<Stage, String>;

pub const SCENES: &[(&str, Play)] = &[
    ("start", start),
    ("sidebar", sidebar),
    ("sidebar-left", sidebar_left),
    ("tree", tree),
    ("tabs", tabs),
    ("splits", splits),
    ("borders", borders),
    ("reopen", reopen),
    ("menus", menus),
    ("palette", palette),
    ("dialogs", dialogs),
    ("settings", settings),
    ("copy-mode", copy_mode),
    ("mouse", mouse),
    ("popup", popup),
    ("messages", messages),
    ("narrow", narrow),
    ("light", light),
    ("images", images),
    ("remote", remote),
    ("machines", machines),
    ("keys", keys),
    ("identity", identity),
    ("many", many),
];

/// The scenes that v0.5.8 does not have. Their frames are in `v1.0.0`.
pub const NEW: &[(&str, Play)] = &[("children", children), ("start-agent", start_agent)];

const LOOK: HostLook = HostLook {
    cols: 120,
    rows: 36,
    light: false,
    images: false,
};

/// Today's defaults, except for what would differ between two runs or computers.
const CONFIG: &str = r##"onboarding = false
[update]
version_check = false
manifest_check = false
[terminal]
shell_mode = "non_login"
[remote]
manage_ssh_config = false
[apollo.ui]
tab_bar_left = [{ type = "text", text = "demo", pad = 1, fg = "#141617", bg = "#fabd2f", bold = true }]
"##;

fn open(apollo: &Path, look: HostLook, config: &str) -> Result<Stage, String> {
    let world = World::new(apollo, config)?;
    world.start_core();
    let mut stage = Stage::open(world, look, &[])?;
    stage.see("$")?;
    Ok(stage)
}

struct Pane {
    workspace: String,
    tab: String,
    pane: String,
}

fn created(answer: &serde_json::Value) -> Result<Pane, String> {
    let tab = field(answer, "result.tab.tab_id")?;
    Ok(Pane {
        workspace: field(answer, "result.root_pane.workspace_id")?,
        tab,
        pane: field(answer, "result.root_pane.pane_id")?,
    })
}

fn workspace(stage: &Stage, label: &str, focus: bool) -> Result<Pane, String> {
    let project = stage.world.path("home/project");
    let answer = stage.cli(&[
        "workspace",
        "create",
        "--cwd",
        &project.to_string_lossy(),
        "--label",
        label,
        if focus { "--focus" } else { "--no-focus" },
    ])?;
    let pane = created(&answer)?;
    stage.run(&pane.pane, "echo hello", "hello")?;
    Ok(pane)
}

/// Two workspaces: one with a working agent and a shell, one with an agent that waits.
struct Desk {
    shop: Pane,
    shell: Pane,
    review: Pane,
}

fn desk(stage: &mut Stage) -> Result<Desk, String> {
    let home = field(
        &stage.cli(&["workspace", "list", "--json"])?,
        "result.workspaces.0.workspace_id",
    )?;
    let shop = workspace(stage, "storefront", true)?;
    stage.cli(&["workspace", "close", &home])?;
    stage.agent(&shop.pane, "claude")?;
    stage.becomes(&shop.pane, "working", "Fix the login")?;
    let shell = created(&stage.cli(&[
        "tab",
        "create",
        "--workspace",
        &shop.workspace,
        "--no-focus",
    ])?)?;
    stage.run(&shell.pane, "echo ready", "ready")?;
    let review = workspace(stage, "review", false)?;
    stage.agent(&review.pane, "codex")?;
    stage.becomes(&review.pane, "blocked", "Allow the push?")?;
    stage.cli(&["agent", "rename", &review.pane, "reviewer"])?;
    stage.see("Fix the login")?;
    Ok(Desk {
        shop,
        shell,
        review,
    })
}

fn start(apollo: &Path) -> Result<Stage, String> {
    let first = CONFIG.replace("onboarding = false\n", "");
    let world = World::new(apollo, &format!("onboarding = true\n{first}"))?;
    world.start_core();
    let mut stage = Stage::open(world, LOOK, &[])?;
    stage.frame("welcome", "apollo")?;
    stage.keys("enter")?;
    stage.frame("welcome-next", "")?;
    stage.keys("esc")?;
    stage.frame("after-welcome", "$")?;
    stage.typed("exit")?;
    stage.keys("enter")?;
    stage.frame("last-pane-ended", "")?;
    Ok(stage)
}

fn sidebar(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    stage.frame("shell", "$")?;
    stage.command("b")?;
    stage.frame("one-shell", "Terminals")?;
    let desk = desk(&mut stage)?;
    stage.frame("agents-and-shell", "blocked")?;
    stage.cli(&["agent", "focus", &desk.review.pane])?;
    stage.frame("blocked-agent-focused", "Allow the push?")?;
    stage.cli(&["tab", "focus", &desk.shell.tab])?;
    stage.frame("shell-focused", "echo ready")?;
    stage.keys("ctrl+q")?;
    stage.keys("alt+down")?;
    stage.frame("preview", "Control Mode")?;
    stage.keys("esc")?;
    stage.keys("ctrl+q")?;
    stage.keys("f6")?;
    stage.keys("esc")?;
    stage.frame("by-priority", "priority")?;
    stage.keys("ctrl+q")?;
    stage.keys("shift+left shift+left shift+left")?;
    stage.keys("esc")?;
    stage.frame("narrower", "Agents")?;
    stage.keys("ctrl+q i")?;
    stage.frame("inspect", "")?;
    stage.keys("esc esc")?;
    stage.world.api(
        "agent.view.set",
        json!({"source": "demo", "label": "waiting",
               "filter": {"op": "eq", "field": "status", "value": "blocked"}}),
    )?;
    stage.frame("custom-view", "waiting")?;
    stage.world.api("agent.view.clear", json!({}))?;
    stage.gone("waiting")?;
    stage.becomes(&desk.review.pane, "idle", "Pushed")?;
    stage.frame("agent-finished", "Pushed")?;
    stage.cli(&["tab", "close", &desk.shop.tab, "--keep-agents"])?;
    stage.frame("background-agent", "BACKGROUND")?;
    Ok(stage)
}

/// An agent that started two others, one of them in the box over the tab.
fn children(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    stage.command("b")?;
    let desk = desk(&mut stage)?;
    let starter = stage.cli(&["pane", "get", &desk.shop.pane])?;
    let starter = field(&starter, "result.pane.terminal_id")?;
    for (name, agent, does) in [
        ("tests", "codex", "Run the login tests"),
        ("docs", "claude", "Describe the login"),
    ] {
        let program = stage.world.path(&format!("home/bin/{agent}"));
        let program = program.to_string_lossy();
        let run = [
            "run", "--bg", "--parent", &starter, "--name", name, &program,
        ];
        stage.world.apc(&run)?;
        stage.see(name)?;
        stage
            .world
            .apc(&["send", name, &format!("working {does}")])?;
        stage.see(does)?;
    }
    stage
        .world
        .apc(&["send", "docs", "idle Describe the login"])?;
    stage.frame("listed", "○ idle")?;
    stage.command("f6")?;
    stage.frame("by-priority", "priority")?;
    stage.command("f6")?;
    stage.gone("priority")?;
    stage.right_click_on("↳")?;
    stage.frame("menu", "Keep as a tab")?;
    stage.keys("esc")?;
    stage.keys("ctrl+q w")?;
    stage.frame("tree", "docs")?;
    stage.keys("esc")?;
    stage.click_on("↳")?;
    stage.frame("peek", "Message to tests")?;
    stage.typed("also run the logout tests")?;
    stage.keys("shift+enter")?;
    stage.typed("and tell me which of them fail")?;
    stage.frame("peek-text", "which of them fail")?;
    stage.keys("ctrl+u backspace ctrl+u")?;
    stage.typed("blocked Allow the download?")?;
    stage.keys("enter")?;
    stage.frame("peek-asks", "Tab to answer with keys")?;
    stage.keys("tab")?;
    stage.frame("peek-keys", "back to the text")?;
    stage.typed("idle Ready")?;
    stage.keys("enter tab")?;
    stage.host.resize(50, 24)?;
    stage.frame("peek-narrow", "its screen")?;
    stage.keys("esc")?;
    stage.gone("its screen")?;
    stage.host.resize(LOOK.cols, LOOK.rows)?;
    stage.see("Describe the login")?;
    stage.right_click_on("↳")?;
    stage.click_on("Keep as a tab")?;
    stage.frame("kept", "#3")?;
    stage.keys("ctrl+q f9")?;
    stage.frame("kept-menu", "Send back to claude")?;
    stage.keys("esc esc")?;
    stage.cli(&["agent", "focus", &desk.shop.pane])?;
    stage
        .world
        .apc(&["send", "docs", "working Read the login page"])?;
    stage.see("Read the login page")?;
    stage.keys("ctrl+q x")?;
    stage.frame("ask-to-close", "is not done and ends too")?;
    stage.keys("esc esc")?;
    stage.gone("ends too")?;
    stage.cli(&["agent", "focus", "tests"])?;
    stage
        .world
        .apc(&["send", "docs", "idle Describe the login"])?;
    stage.see("Describe the login")?;
    stage.cli(&["pane", "close", &desk.shop.pane])?;
    stage.gone("Describe the login")?;
    stage.frame("starter-closed", "tests")?;
    Ok(stage)
}

/// The list of the agents that can be started, and what the menu of one that works has.
fn start_agent(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    let desk = desk(&mut stage)?;
    stage.command("b")?;
    stage.cli(&["tab", "focus", &desk.shell.tab])?;
    stage.see("echo ready")?;
    stage.keys("ctrl+q f8")?;
    stage.frame("tab-menu", "Start an agent...")?;
    stage.click_on("Start an agent...")?;
    stage.frame("list", "3 installed")?;
    stage.typed("open")?;
    stage.frame("not-installed", "opencode")?;
    stage.keys("ctrl+u backspace backspace backspace backspace")?;
    stage.host.resize(50, 24)?;
    stage.frame("list-narrow", "new workspace")?;
    stage.host.resize(LOOK.cols, LOOK.rows)?;
    stage.see("in a new workspace")?;
    stage.typed("codex")?;
    stage.keys("enter")?;
    stage.keys("esc")?;
    stage.frame("started", "codex is ready")?;
    stage.right_click_on("claude")?;
    stage.frame("working-menu", "Interrupt")?;
    stage.keys("esc")?;
    Ok(stage)
}

fn sidebar_left(apollo: &Path) -> Result<Stage, String> {
    let config = format!(
        "{CONFIG}sidebar_side = \"left\"\n[ui]\nsidebar_start_collapsed = false\n\
         sidebar_collapsed_mode = \"compact\"\nsidebar_width = 30\n"
    );
    let mut stage = open(apollo, LOOK, &config)?;
    desk(&mut stage)?;
    stage.frame("left", "blocked")?;
    stage.command("b")?;
    stage.gone("Agents")?;
    stage.frame("compact", "demo")?;
    Ok(stage)
}

fn tree(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    desk(&mut stage)?;
    stage.keys("ctrl+q w")?;
    stage.frame("open", "review")?;
    stage.keys("down")?;
    stage.frame("agent-chosen", ">")?;
    stage.keys("down down left")?;
    stage.frame("folded", ">")?;
    stage.keys("right down")?;
    stage.frame("unfolded", ">")?;
    stage.keys("r")?;
    stage.frame("rename-agent", "reviewer")?;
    stage.keys("esc")?;
    stage.frame("rename-left", "")?;
    Ok(stage)
}

fn tabs(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    let desk = desk(&mut stage)?;
    stage.frame("two", "#2")?;
    stage.cli(&["tab", "rename", &desk.shell.tab, "server"])?;
    stage.frame("named", "server")?;
    stage.keys("ctrl+q")?;
    stage.frame("control-mode", "Control Mode")?;
    stage.keys("c c c c c c c c c")?;
    stage.keys("esc")?;
    stage.frame("many", "#11")?;
    stage.command("3")?;
    stage.frame("third", "#3")?;
    stage.keys("ctrl+q")?;
    stage.keys("right left left")?;
    stage.keys("esc")?;
    stage.frame("second-by-arrows", "echo ready")?;
    stage.keys("ctrl+q ,")?;
    stage.frame("rename", "server")?;
    stage.keys("backspace")?;
    stage.typed("s 表")?;
    stage.keys("enter")?;
    stage.keys("esc")?;
    stage.frame("renamed", "serves 表")?;
    Ok(stage)
}

fn splits(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    let shop = workspace(&stage, "storefront", true)?;
    stage.command("|")?;
    stage.frame("side-by-side", "│")?;
    stage.command("-")?;
    stage.typed("echo third")?;
    stage.keys("enter")?;
    stage.frame("three", "echo third")?;
    stage.command("h")?;
    stage.frame("left-focused", "echo hello")?;
    stage.command("alt+l")?;
    stage.frame("swapped", "echo hello")?;
    stage.keys("ctrl+q")?;
    stage.keys("L L J")?;
    stage.keys("esc")?;
    stage.frame("resized", "echo hello")?;
    stage.keys("ctrl+q")?;
    stage.keys("shift+r")?;
    stage.frame("resize-mode", "")?;
    stage.keys("h h esc")?;
    stage.frame("resize-mode-left", "echo hello")?;
    stage.command("z")?;
    stage.frame("zoom", "ZOOM")?;
    stage.command("z")?;
    stage.gone("ZOOM")?;
    stage.command("o")?;
    stage.typed("printf '\\033[31mred\\033[m \\033[1;4mbold\\033[m \\033[7minverse\\033[m \\033[48;5;20mblue\\033[m\\n'")?;
    stage.keys("enter")?;
    stage.frame("colors", "inverse")?;
    stage.keys("ctrl+q x")?;
    stage.keys("esc")?;
    stage.frame("closed", "echo hello")?;
    stage.cli(&["pane", "rename", &shop.pane, "main"])?;
    stage.frame("pane-named", "echo hello")?;
    Ok(stage)
}

fn borders(apollo: &Path) -> Result<Stage, String> {
    let config = format!(
        "{CONFIG}[ui]\npane_outer_borders = true\npane_gaps = true\npane_borders = \"always\"\n\
         show_agent_labels_on_pane_borders = true\ntab_bar_position = \"top\"\n\
         status_indicators = \"symbols\"\n"
    );
    let mut stage = open(apollo, LOOK, &config)?;
    let desk = desk(&mut stage)?;
    stage.frame("one", "#2")?;
    stage.command("|")?;
    stage.frame("two", "claude")?;
    stage.cli(&["agent", "rename", &desk.shop.pane, "builder"])?;
    stage.frame("agent-named", "")?;
    stage.cli(&["agent", "rename", &desk.shop.pane, "--clear"])?;
    stage.cli(&["pane", "rename", &desk.shop.pane, "left side"])?;
    stage.frame("pane-named", "left side")?;
    stage.command("b")?;
    stage.frame("with-sidebar", "Agents")?;
    Ok(stage)
}

fn reopen(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    let desk = desk(&mut stage)?;
    stage.cli(&["tab", "focus", &desk.shell.tab])?;
    stage.run(
        &desk.shell.pane,
        "i=0; while [ $i -lt 60 ]; do i=$((i+1)); printf \"\\033[3$((i%8))mline $i\\033[m\\n\"; done",
        "line 60",
    )?;
    stage.command("|")?;
    stage.command("b")?;
    stage.frame("before", "line 60")?;
    stage.keys("ctrl+q d")?;
    stage.reopen(&[])?;
    stage.frame("after-detach", "line 60")?;
    stage.command("h")?;
    stage.host.wheel(Button::WheelUp, (10, 10), "")?;
    stage.frame("history", "line 5")?;
    stage.keys("ctrl+q d")?;
    // Every program ends here, as when the computer restarts.
    stage.world.stop_core();
    stage.world.start_core();
    stage.reopen(&[])?;
    stage.frame("after-restart", "storefront")?;
    Ok(stage)
}

fn menus(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    desk(&mut stage)?;
    stage.command("b")?;
    for (key, name) in [
        ("f7", "workspace"),
        ("f8", "tab"),
        ("f9", "pane"),
        ("f10", "global"),
    ] {
        stage.keys("ctrl+q")?;
        stage.keys(key)?;
        stage.frame(name, "")?;
        stage.keys("down")?;
        stage.frame(&format!("{name}-second"), "")?;
        stage.keys("esc esc")?;
    }
    stage.right_click_on("reviewer")?;
    stage.frame("agent-by-mouse", "Rename agent")?;
    stage.keys("esc")?;
    stage.right_click_on("review ")?;
    stage.frame("workspace-by-mouse", "")?;
    Ok(stage)
}

fn palette(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    desk(&mut stage)?;
    stage.keys("ctrl+q p")?;
    stage.frame("all", "Command palette")?;
    stage.typed("rename")?;
    stage.frame("rename", "Rename")?;
    stage.keys("down")?;
    stage.frame("second", "Rename")?;
    stage.keys("esc")?;
    stage.typed("no such thing")?;
    stage.frame("nothing", "no such thing")?;
    stage.keys("esc esc")?;
    stage.keys("ctrl+q ?")?;
    stage.frame("help", "press / to filter")?;
    stage.typed("/zoom")?;
    stage.frame("help-filter", "zoom")?;
    stage.keys("esc esc esc")?;
    stage.keys("ctrl+q g")?;
    stage.frame("go-to", "Go to")?;
    stage.typed("/rev")?;
    stage.frame("go-to-filter", "review")?;
    stage.keys("enter")?;
    stage.frame("went", "Allow the push?")?;
    Ok(stage)
}

fn dialogs(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    stage
        .world
        .git("home/project", &["init", "-q", "-b", "main"])?;
    stage.world.git("home/project", &["add", "-A"])?;
    stage
        .world
        .git("home/project", &["commit", "-qm", "start"])?;
    desk(&mut stage)?;
    stage.command("b")?;
    for (keys, name) in [
        ("N", "new-workspace"),
        ("$", "rename-workspace"),
        ("P", "rename-pane"),
        ("a", "rename-agent"),
        ("D", "close-workspace"),
    ] {
        stage.keys("ctrl+q")?;
        stage.keys(keys)?;
        stage.frame(name, "")?;
        stage.keys("esc esc")?;
    }
    stage.keys("ctrl+q")?;
    stage.keys("G")?;
    stage.see("new worktree")?;
    // The suggested name is random.
    stage.keys("ctrl+u")?;
    stage.typed("topic")?;
    stage.frame("new-worktree", "topic")?;
    stage.keys("esc esc")?;
    stage.keys("ctrl+q")?;
    stage.keys("o x")?;
    stage.frame("close-pane-asks", "")?;
    stage.keys("esc esc")?;
    stage.frame("back", "main")?;
    Ok(stage)
}

fn settings(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    stage.keys("ctrl+q S")?;
    stage.frame("first", "")?;
    for section in 2..=6 {
        stage.keys("tab")?;
        stage.frame(&format!("section-{section}"), "")?;
    }
    stage.keys("down")?;
    stage.frame("down", "")?;
    stage.keys("esc esc")?;
    stage.frame("closed", "$")?;
    Ok(stage)
}

fn copy_mode(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    let shop = workspace(&stage, "storefront", true)?;
    stage.run(
        &shop.pane,
        "i=0; while [ $i -lt 90 ]; do i=$((i+1)); echo \"line $i of the log\"; done",
        "line 90 of the log",
    )?;
    stage.keys("ctrl+q v")?;
    stage.frame("open", "line 90")?;
    stage.keys("k k k v b b")?;
    stage.frame("selected", "line 90")?;
    stage.keys("esc")?;
    stage.keys("ctrl+u g")?;
    stage.frame("scrolled", "")?;
    stage.typed("?line 4")?;
    stage.frame("search", "line 4")?;
    stage.keys("enter n n")?;
    stage.frame("found", "line 4")?;
    stage.keys("V j y")?;
    stage.frame("copied", "")?;
    Ok(stage)
}

fn mouse(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    let desk = desk(&mut stage)?;
    stage.command("b")?;
    stage.click_on("#2")?;
    stage.frame("tab", "echo ready")?;
    stage.run(
        &desk.shell.pane,
        "i=0; while [ $i -lt 90 ]; do i=$((i+1)); echo \"line $i https://example.invalid/$i\"; done",
        "line 90 ",
    )?;
    stage.see("line 90 ")?;
    for _ in 0..5 {
        stage.host.wheel(Button::WheelUp, (20, 10), "")?;
    }
    stage.frame("wheel", "line 5")?;
    let from = stage.at("line 60 ")?;
    stage.drag(from, (from.0 + 12, from.1 + 2))?;
    stage.frame("selection", "line 60 ")?;
    // The shell gets this Escape too, and dash, the `sh` of Ubuntu, shows it: it takes it back.
    stage.keys("esc ctrl+u")?;
    let link = stage.at("https://example.invalid/62")?;
    stage.host.mouse_move((link.0 + 3, link.1), "ctrl")?;
    stage.frame("link-with-ctrl", "line 62 ")?;
    stage.click_on("reviewer")?;
    stage.frame("agent-row", "Allow the push?")?;
    stage.click_on("storefront")?;
    stage.frame("workspace-row", "storefront")?;
    // The border of the sidebar is the same sign, and is there before the split.
    let sidebar = stage.at("│")?;
    stage.command("|")?;
    let split = |frame: &Frame| frame.find("│").filter(|at| at.0 < sidebar.0);
    let shown = stage.host.wait("split", |frame| split(frame).is_some())?;
    let split = split(&shown).ok_or("the split moved")?;
    stage.drag((split.0, 12), (split.0 - 10, 12))?;
    stage.frame("split-dragged", "│")?;
    stage.right_click_on("$")?;
    stage.frame("pane-menu", "")?;
    Ok(stage)
}

fn popup(apollo: &Path) -> Result<Stage, String> {
    let config = format!(
        "{CONFIG}[[keys.command]]\nkey = \"prefix+alt+g\"\ntype = \"popup\"\n\
         command = \"echo in the popup; cat\"\nwidth = \"60%\"\nheight = \"50%\"\n\
         [[keys.command]]\nkey = \"prefix+alt+t\"\ntype = \"pane\"\n\
         command = \"echo in the pane; cat\"\n"
    );
    let mut stage = open(apollo, LOOK, &config)?;
    desk(&mut stage)?;
    stage.keys("ctrl+q")?;
    stage.keys("alt+g")?;
    stage.frame("open", "in the popup")?;
    stage.typed("typed")?;
    stage.frame("typed", "typed")?;
    stage.keys("enter ctrl+d")?;
    stage.gone("in the popup")?;
    stage.frame("closed", "Fix the login")?;
    stage.keys("ctrl+q")?;
    stage.keys("alt+t")?;
    stage.frame("pane", "in the pane")?;
    Ok(stage)
}

fn messages(apollo: &Path) -> Result<Stage, String> {
    let config = format!("{CONFIG}[ui.toast]\ndelivery = \"apollo\"\n");
    let mut stage = open(apollo, LOOK, &config)?;
    let desk = desk(&mut stage)?;
    stage.cli(&[
        "notification",
        "show",
        "Build finished",
        "--body",
        "3 tests",
    ])?;
    stage.frame("from-a-script", "Build finished")?;
    stage.gone("Build finished")?;
    stage.gone("needs attention")?;
    stage.becomes(&desk.review.pane, "working", "Pushing")?;
    stage.becomes(&desk.review.pane, "blocked", "Allow it?")?;
    stage.frame("needs-you", "needs")?;
    stage.becomes(&desk.review.pane, "working", "Pushing on")?;
    stage.becomes(&desk.review.pane, "idle", "All done")?;
    stage.frame("finished", "finished")?;
    stage.gone("finished")?;
    stage.world.configure("", "[ui\n")?;
    stage.keys("ctrl+q r")?;
    stage.keys("esc")?;
    stage.frame("broken-config", "config")?;
    Ok(stage)
}

fn narrow(apollo: &Path) -> Result<Stage, String> {
    let look = HostLook {
        cols: 50,
        rows: 24,
        ..LOOK
    };
    let mut stage = open(apollo, look, CONFIG)?;
    desk(&mut stage)?;
    stage.frame("pane", "Fix the login")?;
    stage.keys("ctrl+q")?;
    stage.frame("control-mode", "")?;
    stage.keys("w")?;
    stage.frame("switcher", "review")?;
    stage.keys("esc")?;
    stage.keys("ctrl+q p")?;
    stage.frame("palette", "")?;
    stage.keys("esc esc")?;
    stage.host.resize(120, 36)?;
    stage.frame("wide-again", "")?;
    Ok(stage)
}

fn light(apollo: &Path) -> Result<Stage, String> {
    let config = format!(
        "{CONFIG}[theme]\nauto_switch = true\ndark_name = \"catppuccin\"\n\
         light_name = \"catppuccin-latte\"\n"
    );
    let light = HostLook {
        light: true,
        ..LOOK
    };
    let mut stage = open(apollo, light, &config)?;
    desk(&mut stage)?;
    stage.command("b")?;
    stage.frame("light", "Agents")?;
    stage.keys("ctrl+q p")?;
    stage.frame("light-palette", "Command palette")?;
    stage.keys("esc esc")?;
    Ok(stage)
}

/// A picture of 2 by 2 pixels over 12 by 6 cells.
const PICTURE: &str = r"printf '\033_Ga=T,f=24,s=2,v=2,c=12,r=6,i=7,q=2;/wAAAP8AAAD///8A\033\\'";

fn images(apollo: &Path) -> Result<Stage, String> {
    let look = HostLook {
        images: true,
        ..LOOK
    };
    let mut stage = open(apollo, look, CONFIG)?;
    let shop = workspace(&stage, "storefront", true)?;
    stage.run(&shop.pane, &format!("{PICTURE}; echo; echo below"), "below")?;
    stage
        .host
        .wait("the picture", |frame| frame.encode().contains("\nimage "))?;
    stage.frame("shown", "below")?;
    stage.run(&shop.pane, "echo 1; echo 2; echo 3", "3")?;
    stage.command("|")?;
    stage.frame("beside-a-split", "│")?;
    stage.keys("ctrl+q p")?;
    stage.frame("under-the-palette", "Command palette")?;
    stage.keys("esc esc")?;
    stage.command("c")?;
    stage.frame("other-tab", "#2")?;
    stage.command("1")?;
    stage.frame("back", "below")?;
    Ok(stage)
}

fn remote(apollo: &Path) -> Result<Stage, String> {
    let mut world = World::new(apollo, CONFIG)?;
    world.add_remote()?;
    let mut stage = Stage::open(world, LOOK, &["--remote", "demo-host"])?;
    stage.frame("attached", "demo-host$")?;
    stage.typed("echo https://example.invalid/remote")?;
    stage.keys("enter")?;
    stage.frame("typed", "remote")?;
    stage.command("b")?;
    stage.frame("sidebar", "Terminals")?;
    Ok(stage)
}

fn machines(apollo: &Path) -> Result<Stage, String> {
    let mut world = World::new(apollo, CONFIG)?;
    world.add_remote()?;
    world.start_core();
    let mut stage = Stage::open(world, LOOK, &[])?;
    stage.see("$")?;
    desk(&mut stage)?;
    stage.command("b")?;
    stage.keys("ctrl+q p")?;
    stage.typed("connect to")?;
    stage.keys("enter")?;
    stage.frame("list-empty", "")?;
    stage.keys("enter")?;
    stage.frame("form", "Host")?;
    stage.keys("esc esc esc esc")?;
    stage.cli(&["machine", "add", "demo-host", "--label", "office"])?;
    // Its name comes first, its terminal once it is connected.
    stage.frame("two", ">_ remote")?;
    stage.click_on("office")?;
    stage.frame("on-the-other", "demo-host$")?;
    stage.keys("ctrl+q w")?;
    stage.frame("tree", "office")?;
    stage.keys("esc")?;
    stage.keys("ctrl+q p")?;
    stage.typed("connect to")?;
    stage.keys("enter")?;
    stage.frame("list", "office")?;
    stage.keys("esc esc esc")?;
    let saved = stage.cli(&["machine", "list", "--json"])?.to_string();
    let id = regex::Regex::new("[0-9a-f]{32}")
        .ok()
        .and_then(|id| id.find(&saved).map(|id| id.as_str().to_owned()))
        .ok_or_else(|| format!("no machine in {saved}"))?;
    stage.cli(&["machine", "disable", &id])?;
    stage.gone("demo-host$")?;
    stage.frame("one-off", "Local")?;
    Ok(stage)
}

const PLAIN: [&str; 26] = [
    "a",
    "A",
    "?",
    "space",
    "enter",
    "tab",
    "esc",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
    "f1",
    "f2",
    "f3",
    "f4",
    "f5",
    "f10",
    "f12",
    "'",
];
const WITH_MODIFIERS: [&str; 24] = [
    "ctrl+a",
    "ctrl+c",
    "ctrl+space",
    "ctrl+/",
    "ctrl+enter",
    "ctrl+left",
    "ctrl+f5",
    "ctrl+tab",
    "shift+tab",
    "shift+enter",
    "shift+up",
    "shift+home",
    "shift+space",
    "alt+a",
    "alt+A",
    "alt+enter",
    "alt+backspace",
    "alt+left",
    "alt+.",
    "ctrl+alt+a",
    "ctrl+shift+a",
    "ctrl+shift+right",
    "ctrl+backspace",
    "super+a",
];

/// The bytes a program in a pane receives for each key, click and paste, in every mode it can
/// ask for.
fn keys(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    for (name, modes) in [
        ("plain", ""),
        ("application", r"\033[?1h\033="),
        ("kitty-1", r"\033[>1u"),
        ("kitty-all", r"\033[>31u"),
        ("modify-other-keys", r"\033[>4;2m"),
    ] {
        let mut listener = Listener::start(&mut stage, name, modes)?;
        for key in PLAIN.iter().chain(&WITH_MODIFIERS) {
            stage.host.key(key)?;
            listener.note(key)?;
        }
        listener.stop(&mut stage)?;
    }
    for (name, modes) in [
        ("mouse-off", ""),
        ("mouse-clicks", r"\033[?1000h\033[?1006h"),
        (
            "mouse-drag",
            r"\033[?1002h\033[?1006h\033[?2004h\033[?1004h",
        ),
        ("mouse-all-pixels", r"\033[?1003h\033[?1016h"),
        ("mouse-old", r"\033[?1000h"),
        ("other-screen", r"\033[?1049h"),
    ] {
        let mut listener = Listener::start(&mut stage, name, modes)?;
        let (from, to) = ((10, 5), (14, 7));
        stage.host.mouse_move(from, "")?;
        listener.note("move")?;
        stage.host.mouse_down(Button::Left, from, "")?;
        listener.note("left down")?;
        stage.host.mouse_move(to, "")?;
        listener.note("drag")?;
        stage.host.mouse_up(to, "")?;
        listener.note("left up")?;
        stage.host.mouse_down(Button::Middle, from, "ctrl")?;
        stage.host.mouse_up(from, "ctrl")?;
        listener.note("ctrl+middle click")?;
        stage.host.wheel(Button::WheelUp, from, "")?;
        listener.note("wheel up")?;
        stage.host.wheel(Button::WheelDown, from, "")?;
        listener.note("wheel down")?;
        stage.host.paste("two\nlines")?;
        listener.note("paste")?;
        stage.host.write(b"\x1b[O")?;
        listener.note("focus lost")?;
        stage.host.write(b"\x1b[I")?;
        listener.note("focus back")?;
        listener.stop(&mut stage)?;
    }
    Ok(stage)
}

/// A program in a tab of its own that keeps what it receives in a file.
struct Listener {
    name: &'static str,
    file: std::path::PathBuf,
    seen: usize,
    notes: String,
    tab: String,
}

impl Listener {
    fn start(stage: &mut Stage, name: &'static str, modes: &str) -> Result<Self, String> {
        let file = stage.world.path(&format!("run/{name}"));
        let tab = created(&stage.cli(&["tab", "create", "--focus"])?)?;
        stage.run(
            &tab.pane,
            &format!("~/bin/keys {} '{modes}'", file.display()),
            "listening",
        )?;
        stage.see("listening")?;
        stage.host.still()?;
        let mut listener = Self {
            name,
            file,
            seen: 0,
            notes: String::new(),
            tab: tab.tab,
        };
        listener.note("(start)")?;
        Ok(listener)
    }

    /// Adds what came since the last note.
    fn note(&mut self, what: &str) -> Result<(), String> {
        let mut size = self.seen;
        let mut quiet = 0;
        while quiet < 6 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let now = std::fs::metadata(&self.file).map_or(0, |file| file.len() as usize);
            quiet = if now == size { quiet + 1 } else { 0 };
            size = now;
        }
        let bytes = std::fs::read(&self.file).unwrap_or_default();
        self.notes += &format!("{what:<20}[{}]\n", bytes[self.seen..].escape_ascii());
        self.seen = bytes.len();
        Ok(())
    }

    fn stop(self, stage: &mut Stage) -> Result<(), String> {
        stage.record(self.name, self.notes);
        stage.cli(&["tab", "close", &self.tab]).map(drop)
    }
}

/// What a program learns about its terminal.
fn identity(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    let file = stage.world.path("run/environment");
    let shop = workspace(&stage, "storefront", true)?;
    stage.run(
        &shop.pane,
        &format!(
            "env | grep -E '^(TERM|COLORTERM|TERM_|PI_|APOLLO|FISH|fish)' | grep -v ^APOLLO_TEST_ | LC_ALL=C sort > {}; echo written",
            file.display()
        ),
        "written",
    )?;
    let environment = std::fs::read_to_string(&file).map_err(|error| error.to_string())?;
    stage.record("environment", environment);
    for (name, question) in [
        ("xtversion", r"\033[>q"),
        ("attributes", r"\033[c\033[>c"),
        ("colors", r"\033]10;?\007\033]11;?\007\033]4;1;?\007"),
        ("modes", r"\033[?2026$p\033[?2027$p\033[?996n\033[?u"),
        ("size", r"\033[14t\033[16t\033[18t"),
        ("images", r"\033_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\033\\"),
    ] {
        let listener = Listener::start(&mut stage, name, question)?;
        listener.stop(&mut stage)?;
    }
    Ok(stage)
}

/// Twenty shells one after the other: each has its prompt, and nothing else.
fn many(apollo: &Path) -> Result<Stage, String> {
    let mut stage = open(apollo, LOOK, CONFIG)?;
    let mut seen = String::new();
    for number in 1..=20 {
        let tab = created(&stage.cli(&["tab", "create", "--focus"])?)?;
        let end = Instant::now() + Duration::from_secs(5);
        let text = loop {
            let text = stage
                .world
                .output(&["pane", "read", &tab.pane, "--source", "visible"])?;
            if text.contains('$') || Instant::now() > end {
                break text;
            }
        };
        seen.push_str(&format!("{number}: {:?}\n", text.trim_end()));
    }
    stage.record("prompts", seen);
    Ok(stage)
}
