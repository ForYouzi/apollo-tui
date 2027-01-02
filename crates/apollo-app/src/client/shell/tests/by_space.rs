//! One workspace with parts on several machines, in the list by workspace and in the one by machine.

use super::*;
use crate::config::{AgentPanelSortConfig as Sort, SidebarGroupByConfig as By};
use crate::protocol::endpoint::{EndpointSnapshot, FarAgent, SessionFacts, SharedLayout};
use serde_json::json;

pub(super) const GROUP: &str = "g-4be1c09a7d2f6635";

/// What a machine has: its workspaces, and in each what runs there, one in each tab.
pub(super) struct Machine {
    pub(super) core: &'static str,
    pub(super) spaces: Vec<(&'static str, Option<&'static str>, Vec<Program>)>,
    /// Helpers that somebody on another machine started, and who.
    pub(super) helpers: Vec<(Program, &'static str)>,
}

#[derive(Clone, Copy)]
pub(super) struct Program {
    name: &'static str,
    /// None for a terminal.
    agent: Option<(&'static str, AgentStatus)>,
    minutes: u64,
}

pub(super) fn runs(name: &'static str, cli: &'static str, status: AgentStatus, minutes: u64) -> Program {
    Program { name, agent: Some((cli, status)), minutes }
}

fn terminal(name: &'static str) -> Program {
    Program { name, agent: None, minutes: 0 }
}

impl Machine {
    pub(super) fn facts(&self) -> EndpointSnapshot {
        let mut core = snapshot();
        core.boot_id = if self.core == "core-here" { "boot-1".into() } else { format!("boot-{}", self.core) };
        (core.workspaces, core.tabs, core.panes) = (Vec::new(), Vec::new(), Vec::new());
        let mut facts = SessionFacts::default();
        let mut spaces = Vec::new();
        for (at, (name, group, programs)) in self.spaces.iter().enumerate() {
            let ws = format!("w{}", at + 1);
            let first = at == 0;
            let mut workspace = snapshot().workspaces.remove(0);
            workspace.workspace_id = ws.clone();
            workspace.active_tab_id = format!("{ws}:t1");
            (workspace.number, workspace.focused) = (at + 1, first);
            (workspace.label, workspace.custom_label) = ((*name).into(), true);
            core.workspaces.push(workspace);
            let mut tabs = Vec::new();
            for (n, program) in programs.iter().enumerate() {
                let (tab_id, pane_id) = (format!("{ws}:t{}", n + 1), format!("{ws}:p{}", n + 1));
                let mut tab = snapshot().tabs.remove(0);
                (tab.tab_id, tab.workspace_id) = (tab_id.clone(), ws.clone());
                (tab.number, tab.label) = (n + 1, program.name.into());
                tab.focused = first && n == 0;
                core.tabs.push(tab);
                let mut pane = snapshot().panes.remove(0);
                (pane.pane_id, pane.tab_id) = (pane_id.clone(), tab_id.clone());
                (pane.workspace_id, pane.label) = (ws.clone(), Some(program.name.into()));
                pane.focused = first && n == 0;
                core.panes.push(pane);
                if let Some(mut agent) = program.agent(&pane_id) {
                    (agent.workspace_id, agent.tab_id) = (ws.clone(), tab_id.clone());
                    core.agents.push(agent);
                }
                facts.status_ages_ms.insert(pane_id.clone(), program.minutes * 60_000);
                let terminal = format!("t{}{}", at + 1, n + 1);
                tabs.push(json!({
                    "id": tab_id, "root": pane_id, "layout": {"pane": pane_id},
                    "panes": {pane_id.clone(): {"terminal": terminal, "number": n + 1}},
                }));
            }
            let mark = group.map(|id| json!({"id": id, "name": name, "named_ms": 1}));
            spaces.push(json!({
                "id": ws, "name": name, "cwd": "/repo", "group": mark, "next_tab": 9, "next_pane": 9,
                "tabs": tabs,
            }));
        }
        for (program, starter) in &self.helpers {
            let id = format!("far-{}", program.name);
            facts.status_ages_ms.insert(id.clone(), program.minutes * 60_000);
            let mut agent = program.agent(&id).unwrap();
            (agent.workspace_id, agent.tab_id) = (String::new(), String::new());
            facts.from_far.push(FarAgent { agent, starter: (*starter).into() });
        }
        core.focused_workspace_id = Some("w1".into());
        core.focused_tab_id = Some("w1:t1".into());
        core.focused_pane_id = Some("w1:p1".into());
        let layout = json!({"schema": 1, "next_ws": 9, "workspaces": spaces});
        facts.shared = Some(SharedLayout {
            core: self.core.into(),
            name: String::new(),
            cores: Default::default(),
            ahead_ms: 0,
            layout: std::sync::Arc::new(apollo_layout::Layout::read(layout).unwrap()),
        });
        EndpointSnapshot { core, session_facts: Some(facts) }
    }
}

impl Program {
    fn agent(&self, pane: &str) -> Option<ClientShellAgent> {
        let (cli, status) = self.agent?;
        let mut agent = super::endpoints::agent(self.name, status, 1);
        (agent.pane_id, agent.agent) = (pane.into(), Some(cli.into()));
        agent.focused = false;
        Some(agent)
    }
}

/// The world of the demo: `Shop` on three machines, `Docs` only here.
pub(super) fn shop() -> Vec<Machine> {
    use AgentStatus::{Blocked, Idle, Working};
    vec![
        Machine {
            core: "core-here",
            spaces: vec![
                ("Shop", Some(GROUP), vec![
                    runs("Fix the login", "claude", Working, 12),
                    runs("Cart tests", "codex", Idle, 4),
                ]),
                ("Docs", None, vec![runs("Write the guide", "claude", Idle, 60)]),
            ],
            helpers: Vec::new(),
        },
        Machine {
            core: "core-dev",
            spaces: vec![("Shop", Some(GROUP), vec![
                runs("Orders API", "claude", Blocked, 3),
                terminal("api logs"),
            ])],
            helpers: vec![(runs("Load test", "claude", Working, 2), "core-here/t11")],
        },
        Machine {
            core: "core-gpu",
            spaces: vec![("Shop", Some(GROUP), vec![runs("Rank products", "copilot", Working, 48)])],
            helpers: Vec::new(),
        },
    ]
}

const NAMES: [&str; 2] = ["devbox", "trainer"];

pub(super) fn id(at: usize) -> ClientEndpointId {
    match at {
        0 => ClientEndpointId::Local,
        at => ClientEndpointId::Ssh(crate::client::endpoint::ProfileId::parse(format!("{at:032x}")).unwrap()),
    }
}

pub(super) fn give(shell: &mut ClientShellState, machines: &[Machine]) {
    for (at, machine) in machines.iter().enumerate() {
        shell.set_endpoint_status(&id(at), ClientEndpointStatus::Online);
        shell.install_endpoint_snapshot(&id(at), 1, machine.facts(), at == 0);
    }
}

/// The machines beside this computer, as core has them.
pub(super) fn profiles(machines: &[Machine]) -> Vec<crate::client::endpoint::SavedSshEndpoint> {
    let others = machines[1..].iter().enumerate();
    others
        .map(|(at, _)| {
            let mut profile = super::endpoints::remote_profile();
            let ClientEndpointId::Ssh(id) = id(at + 1) else { unreachable!() };
            (profile.id, profile.label) = (id, NAMES[at].into());
            profile
        })
        .collect()
}

pub(super) fn window(settings: &str, machines: &[Machine]) -> ClientShellState {
    let config = ClientShellConfig::from_config(&super::legacy_shell_config_with(settings));
    let mut shell = starts(config, machines);
    give(&mut shell, machines);
    shell.set_pane_surface(surface());
    shell
}

/// A window that no machine answered yet.
fn starts(config: ClientShellConfig, machines: &[Machine]) -> ClientShellState {
    let mut shell = ClientShellState::new(config);
    shell.sidebar_collapsed = false;
    shell.sidebar_width = 40;
    shell.config.sidebar_width = 40;
    shell.config.sidebar_right = false;
    shell.set_endpoint_catalog(&profiles(machines));
    shell
}

const BY_WORKSPACE: &str = "[apollo.ui]\nsidebar_group_by = \"workspace\"\n";

pub(super) fn by_workspace(machines: &[Machine]) -> ClientShellState {
    window(BY_WORKSPACE, machines)
}

/// One that keeps its things below this path, and that no machine answered yet.
pub(super) fn by_workspace_with(machines: &[Machine], preferences: &std::path::Path) -> ClientShellState {
    let config = ClientShellConfig::from_config(&super::legacy_shell_config_with(BY_WORKSPACE));
    starts(config.with_preferences_path(preferences.into()), machines)
}

/// The lines of the sidebar without the signs of the shapes and icons.
pub(super) fn lines(shell: &mut ClientShellState) -> Vec<String> {
    let frame = shell.compose(120, 50).unwrap();
    let body = shell.hits.workspace_body;
    let buf = frame.to_ratatui_buffer().unwrap();
    present_shell_test_frame(shell, frame);
    (0..body.bottom())
        .map(|y| {
            let cells = (body.x..body.right()).map(|x| buf[(x, y)].symbol());
            cells.collect::<String>().trim_end().to_owned()
        })
        .collect()
}

pub(super) fn cut(shell: &mut ClientShellState, at: usize, minutes: u64) {
    shell.set_endpoint_status(&id(at), ClientEndpointStatus::Reconnecting);
    let since = std::time::Instant::now() - std::time::Duration::from_secs(minutes * 60 + 5);
    shell.endpoints[at].away_since = Some(since);
    shell.tree.dirty = true;
}

/// The same lines without blanks at the ends, empty ones, icons and shapes.
pub(super) fn words(shell: &mut ClientShellState) -> Vec<String> {
    let is_sign = |c: &char| ('\u{e000}'..='\u{f8ff}').contains(c) || *c > '\u{f0000}';
    let clean = |line: String| {
        let text: String = line.chars().map(|c| if is_sign(&c) { ' ' } else { c }).collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    lines(shell).into_iter().map(clean).filter(|line| !line.is_empty()).collect()
}

fn group_by(shell: &mut ClientShellState, by: By) -> ClientShellInput {
    let mut outcome = ClientShellInput::default();
    shell.set_group_by(by, &mut outcome);
    outcome
}

pub(super) fn click(shell: &mut ClientShellState, (column, row): (u16, u16)) -> ClientShellInput {
    shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })])
}

pub(super) fn release(shell: &mut ClientShellState, (column, row): (u16, u16)) -> ClientShellInput {
    shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })])
}

pub(super) fn drag(shell: &mut ClientShellState, (column, row): (u16, u16)) -> ClientShellInput {
    shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })])
}

fn row_of(shell: &ClientShellState, name: &str) -> Rect {
    let rows = &shell.tree.roster.rows;
    let pane = rows.iter().filter_map(|row| row.pane()).find(|pane| pane.label == name);
    let id = &pane.unwrap_or_else(|| panic!("no {name}")).id;
    shell.hits.tree_rows.iter().find(|(_, shown)| shown == id).unwrap().0
}

#[test]
fn a_workspace_has_its_agents_helpers_and_terminals_of_all_machines() {
    let mut shell = by_workspace(&shop());
    assert_eq!(
        words(&mut shell),
        [
            "Workspaces ▾ 2",
            "Shop main",
            "▌ Fix the login",
            "▌ Working · 12m",
            "▎ ↳ Load test",
            "▎ Working · 2m devbox",
            "▎ Cart tests",
            "▎ Idle · 4m",
            "▎ Orders API",
            "▎ Needs you · 3m devbox",
            "▎ Rank products",
            "▎ Working · 48m trainer",
            "▎ >_ api logs",
            "▎ Command unavailable devbox",
            "Docs main",
            "▎ Write the guide",
            "▎ Idle · 1h",
            "devbox trainer",
        ]
    );
}

#[test]
fn only_the_mark_joins_workspaces_and_never_the_name() {
    let mut machines = shop();
    machines[1].spaces[0].1 = None;
    let mut shell = by_workspace(&machines);
    let shown = words(&mut shell);
    assert_eq!(shown[0], "Workspaces ▾ 3");
    assert_eq!(shown.iter().filter(|line| *line == "Shop main").count(), 2, "{shown:?}");
}

#[test]
fn by_priority_the_agents_of_all_machines_are_one_list_that_says_the_workspace() {
    let mut shell = by_workspace(&shop());
    shell.config.agent_panel_sort = Sort::Priority;
    let shown = words(&mut shell);
    assert_eq!(shown[..3], ["Agents ▾ 6", "▎ Shop · Orders API", "▎ Needs you · 3m devbox"]);
    assert!(shown.contains(&"▎ Docs · Write the guide".into()), "{shown:?}");
    let starter = shown.iter().position(|line| line.ends_with("Fix the login")).unwrap();
    assert_eq!(shown[starter + 2], "▎ ↳ Load test", "a helper stays below its starter");
    assert_eq!(shown[shown.len() - 5..shown.len() - 3], ["Terminals 1", "Shop main"]);
    // What is out of reach can't be answered.
    cut(&mut shell, 1, 5);
    let shown = words(&mut shell);
    assert!(!shown[1].contains("Orders API"), "{shown:?}");
}

#[test]
fn by_machine_a_joined_workspace_stands_once_and_the_others_say_its_name() {
    let mut shell = window("", &shop());
    assert_eq!(
        words(&mut shell),
        [
            "Agents ▾ Local 3",
            "Shop main",
            "▌ Fix the login",
            "▌ Working · 12m",
            "▎ Cart tests",
            "▎ Idle · 4m",
            "Docs main",
            "▎ Write the guide",
            "▎ Idle · 1h",
            "Agents devbox 2",
            "▎ Orders API",
            "▎ Needs you · 3m Shop",
            "▎ Load test",
            "▎ Working · from Fix the… Shop",
            "Agents trainer 1",
            "▎ Rank products",
            "▎ Working · 48m Shop",
            "Terminals devbox 1",
            "▎ >_ api logs",
            "▎ Command unavailable Shop",
        ]
    );
}

#[test]
fn switching_there_and_back_changes_only_the_view() {
    let mut shell = window("", &shop());
    shell.sidebar_width = 30;
    shell.compose(120, 14).unwrap();
    assert!(shell.hits.workspace_max_scroll > 3);
    shell.workspace_scroll = 3;
    let (mut frame, mut scroll) = (Buffer::empty(Rect::default()), 0);
    for by in [By::Machine, By::Workspace, By::Machine, By::Workspace] {
        let asks = group_by(&mut shell, by);
        assert!(asks.requests.is_empty() && asks.actions.is_empty(), "{:?}", asks.actions);
        let now = shell.compose(120, 14).unwrap().to_ratatui_buffer().unwrap();
        if by == By::Machine && scroll == 2 {
            assert!(frame == now, "the same picture");
            assert_eq!(shell.workspace_scroll, 3);
        }
        if by == By::Machine {
            frame = now;
        } else {
            assert_eq!(shell.workspace_scroll, scroll);
            shell.workspace_scroll = 2;
            scroll = 2;
        }
    }
    assert_eq!(shell.active_endpoint_id, ClientEndpointId::Local);
}

#[test]
fn a_choice_is_kept_and_wins_over_the_setting() {
    let name = format!("apollo-shell-group-by-{}.json", std::process::id());
    let path = std::env::temp_dir().join(name);
    let config = super::legacy_shell_config_with("[apollo.ui]\nsidebar_group_by = \"workspace\"\n");
    let settings = || ClientShellConfig::from_config(&config).with_preferences_path(path.clone());
    let mut shell = ClientShellState::new(settings());
    assert!(shell.groups_by_workspace());
    group_by(&mut shell, By::Machine);
    let mut again = ClientShellState::new(settings());
    assert!(!again.groups_by_workspace(), "a person chose it");
    let loaded = crate::config::LoadedConfig {
        config: super::legacy_shell_config_with("[apollo.ui]\nsidebar_group_by = \"workspace\"\n"),
        diagnostics: Vec::new(),
        invalid_sections: Vec::new(),
    };
    again.apply_reloaded_client_config(Ok(loaded));
    assert!(!again.groups_by_workspace());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn programs_of_a_machine_that_is_away_stay_and_say_what_they_did() {
    let mut shell = by_workspace(&shop());
    let before = words(&mut shell);
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Reconnecting);
    let blink = words(&mut shell);
    assert_eq!(blink.len(), before.len());
    assert!(blink.contains(&"▎ Needs you · 3m devbox ◐".into()), "a short break: {blink:?}");
    cut(&mut shell, 1, 5);
    let shown = words(&mut shell);
    assert_eq!(shown.len(), before.len(), "nothing moves");
    for line in ["▎ Was working · 5m devbox ◐", "▎ Needed you · 5m devbox ◐", "devbox ◐ away trainer"] {
        assert!(shown.contains(&line.into()), "{line}: {shown:?}");
    }
    let asks = {
        let row = row_of(&shell, "Orders API");
        click(&mut shell, (row.x + 6, row.y))
    };
    assert!(asks.requests.is_empty() && asks.actions.is_empty(), "{:?}", asks.actions);
}

#[test]
fn a_click_and_the_keys_follow_the_list() {
    use crate::input::KeybindAction;
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let names = |targets: Vec<(ClientEndpointId, String)>| {
        targets.into_iter().map(|(_, pane)| pane).collect::<Vec<_>>()
    };
    let agents = ["w1:p1", "far-Load test", "w1:p2", "w1:p1", "w1:p1", "w2:p1"];
    assert_eq!(names(shell.sidebar_cycle_targets(false)), agents);
    let all = ["w1:p1", "far-Load test", "w1:p2", "w1:p1", "w1:p1", "w1:p2", "w2:p1"];
    assert_eq!(names(shell.sidebar_cycle_targets(true)), all);
    let next = shell.relative_endpoint_target(KeybindAction::NextAgent);
    assert_eq!(next, Some((id(1), ClientEndpointFocusTarget::Pane("far-Load test".into()))));
    let next = shell.relative_endpoint_target(KeybindAction::FocusAgent(3));
    assert_eq!(next, Some((id(1), ClientEndpointFocusTarget::Pane("w1:p1".into()))));
    let next = shell.relative_endpoint_target(KeybindAction::NextWorkspace);
    let docs = ClientEndpointFocusTarget::Workspace("w2".into());
    assert_eq!(next, Some((ClientEndpointId::Local, docs)), "a joined one counts once");
    for (name, pane) in [("Orders API", "w1:p1"), ("Load test", "far-Load test")] {
        let row = row_of(&shell, name);
        let asks = click(&mut shell, (row.x + 6, row.y));
        let goes = asks.actions.iter().any(|action| matches!(action, ClientShellAction::ActivateEndpoint {
            endpoint_id, target: Some(ClientEndpointFocusTarget::Pane(to)), ..
        } if *endpoint_id == id(1) && to == pane));
        assert!(goes, "{name}: {:?}", asks.actions);
    }
}

#[test]
fn a_workspace_folds_in_this_list_alone() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let heading = shell.tree.roster.spaces.as_ref().unwrap()[0].id.clone();
    let toggle = |shell: &ClientShellState| {
        let of = |(_, id): &&(Rect, super::tree::TreeId)| *id == heading;
        shell.hits.tree_toggles.iter().find(of).unwrap().0
    };
    let at = toggle(&shell);
    click(&mut shell, (at.x, at.y));
    let shown = words(&mut shell);
    assert_eq!(shown[1], "Shop 5·Needs you", "{shown:?}");
    assert_eq!(shown[2], "Docs main");
    group_by(&mut shell, By::Machine);
    assert!(words(&mut shell).contains(&"▌ Fix the login".into()), "open by machine");
    group_by(&mut shell, By::Workspace);
    assert_eq!(words(&mut shell)[2], "Docs main", "still folded");
    let at = toggle(&shell);
    click(&mut shell, (at.x, at.y));
    assert!(words(&mut shell).contains(&"▌ Fix the login".into()));
}

#[test]
fn the_heading_opens_a_menu_with_both_choices() {
    for (by, heading) in [(By::Machine, "Agents ▾"), (By::Workspace, "Workspaces ▾")] {
        let mut shell = window("", &shop());
        group_by(&mut shell, by);
        assert!(words(&mut shell)[0].starts_with(heading));
        let at = shell.hits.list_menu;
        click(&mut shell, (at.x + 3, at.y));
        let text = frame_rows(&shell.compose(120, 50).unwrap()).join("\n");
        for (line, is_on) in [("Machine", by == By::Machine), ("Workspace", by == By::Workspace)] {
            assert_eq!(text.contains(&format!(" {line} ✓")), is_on, "{text}");
        }
        for line in ["Group by", "Sort", "In order ✓", "Priority"] {
            assert!(text.contains(line), "{line}: {text}");
        }
        // The headings are no choices, also for the keys.
        assert_eq!(shell.hits.context_menu_rows.len(), 4);
        let highlighted = |shell: &ClientShellState| match &shell.overlay {
            Some(ClientShellOverlay::ContextMenu(menu)) => menu.highlighted,
            _ => panic!("no menu"),
        };
        for _ in 0..6 {
            shell.handle_input_bytes(b"\x1b[A");
        }
        assert_eq!(highlighted(&shell), 1);
        for to in [2, 4, 5, 5] {
            shell.handle_input_bytes(b"\x1b[B");
            assert_eq!(highlighted(&shell), to);
        }
        for _ in 0..6 {
            shell.handle_input_bytes(b"\x1b[A");
        }
        let other = if by == By::Machine { shell.handle_input_bytes(b"\x1b[B"); By::Workspace } else { By::Machine };
        shell.handle_input_bytes(b"\r");
        assert_eq!(shell.config.sidebar_group_by, other);
        assert!(shell.overlay.is_none());
    }
}

#[test]
fn a_key_switches_directly() {
    let mut shell = window("", &shop());
    shell.handle_input_bytes(b"\x02m");
    assert!(shell.groups_by_workspace());
    shell.handle_input_bytes(b"\x02m");
    assert!(!shell.groups_by_workspace());
}

#[test]
fn chips_end_at_one_edge_and_go_before_the_status_does() {
    let mut shell = by_workspace(&shop());
    cut(&mut shell, 2, 5);
    shell.config.sidebar_min_width = 1;
    for width in 12..=40 {
        shell.sidebar_width = width;
        let shown = lines(&mut shell);
        let body = shell.hits.workspace_body;
        for line in &shown {
            assert!(line.chars().count() <= usize::from(body.width), "{width}: {line}");
        }
        if width >= 20 {
            let needs = shown.iter().find(|line| line.contains("Needs you")).unwrap();
            let was = shown.iter().find(|line| line.contains("Was working")).unwrap();
            assert!(was.contains('◐') || width < 22, "{width}: {was}");
            assert!(needs.contains("devbox") || width < 26, "{width}: {needs}");
            assert!(needs.contains("box") == (width >= 22), "{width}: {needs}");
        }
    }
}

#[test]
fn by_machine_the_chip_of_the_machine_in_front_is_the_bright_one() {
    let fills = |shell: &mut ClientShellState| {
        let buf = shell.compose(120, 50).unwrap().to_ratatui_buffer().unwrap();
        let machines = ["Local", "devbox", "trainer"];
        machines.map(|name| {
            let hit = |hit: &&MachineHit| shell.endpoints.iter().any(|e| {
                e.label == name && e.endpoint_id == hit.endpoint_id
            });
            let rect = shell.hits.machines.iter().find(hit).unwrap().rect;
            buf[(rect.right() - 3, rect.y)].bg
        })
    };
    let mut shell = window("", &shop());
    let bright = shell.config.palette.blue;
    let [local, devbox, trainer] = fills(&mut shell);
    assert_eq!((local, devbox == trainer, devbox != bright), (bright, true, true));
    assert!(shell.activate_endpoint_projection(&id(1)));
    let [local, devbox, trainer] = fills(&mut shell);
    assert_eq!(devbox, bright);
    assert!(local != bright && trainer != bright);
}

/// The tab bar without the signs of shapes and icons; `#` is the sign of another machine.
pub(super) fn bar(shell: &mut ClientShellState) -> String {
    let frame = shell.compose(200, 50).unwrap();
    let y = shell.layout(200, 50).tab_bar.y;
    let first = shell.layout(200, 50).tab_bar.x;
    let buf = frame.to_ratatui_buffer().unwrap();
    present_shell_test_frame(shell, frame);
    let icon = shell.config.sidebar_icons.remote.clone();
    let cells = (first..200).map(|x| buf[(x, y)].symbol().replace(&icon, "#"));
    let is_sign = |c: &char| ('\u{e000}'..='\u{f8ff}').contains(c) || *c > '\u{f0000}';
    let text: String = cells.collect::<String>().chars().map(|c| if is_sign(&c) { ' ' } else { c }).collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_bar_has_the_tabs_of_all_machines_of_the_workspace_with_one_sign() {
    let mut shell = window("", &shop());
    let all = "1 Fix the login 2 Cart tests # 3 Orders API # 4 api logs # 5 Rank products";
    assert!(bar(&mut shell).contains(all), "{}", bar(&mut shell));
    let width = |shell: &ClientShellState| shell.hits.far_tabs.iter().map(|(rect, ..)| rect.width).collect::<Vec<_>>();
    let before = width(&shell);
    // The sign of a lost line has the same width, and nothing moves.
    cut(&mut shell, 1, 5);
    let lost = "1 Fix the login 2 Cart tests ◐ 3 Orders API ◐ 4 api logs # 5 Rank products";
    assert!(bar(&mut shell).contains(lost), "{}", bar(&mut shell));
    assert_eq!(width(&shell), before);
    // A switch of the grouping changes nothing in the bar.
    group_by(&mut shell, By::Workspace);
    assert!(bar(&mut shell).contains(lost));
}

#[test]
fn from_a_part_on_another_machine_the_bar_is_the_same() {
    let mut shell = window("", &shop());
    let here = bar(&mut shell);
    assert!(shell.activate_endpoint_projection(&id(1)));
    let mut there = surface();
    there.boot_id = "boot-core-dev".into();
    there.panes[0].pane_id = "w1:p1".into();
    shell.set_pane_surface(there);
    let on_devbox = bar(&mut shell);
    assert!(on_devbox.contains("1 Fix the login 2 Cart tests # 3 Orders API # 4 api logs # 5 Rank products"), "{here}\n{on_devbox}");
    let (all, front) = shell.bar_targets();
    assert_eq!((all.len(), front), (5, Some(2)));
    assert_eq!(shell.bar_target(crate::input::KeybindAction::PreviousTab), Some((id(0), "w1:t2".into())));
}

#[test]
fn keys_and_clicks_reach_the_tabs_of_every_machine() {
    let goes = |asks: &ClientShellInput, machine: usize, tab: &str| {
        asks.actions.iter().any(|action| match action {
            ClientShellAction::ActivateEndpoint { endpoint_id, target, .. } => {
                *endpoint_id == id(machine) && *target == Some(ClientEndpointFocusTarget::Tab(tab.into()))
            }
            _ => false,
        })
    };
    let mut shell = window("", &shop());
    bar(&mut shell);
    assert!(goes(&shell.handle_input_bytes(b"\x024"), 1, "w1:t2"), "the number in the bar");
    let mut shell = window("", &shop());
    bar(&mut shell);
    assert!(goes(&shell.handle_input_bytes(b"\x02p"), 2, "w1:t1") || shell.overlay.is_some());
    let mut shell = window("", &shop());
    bar(&mut shell);
    let (rect, ..) = shell.hits.far_tabs[0];
    for x in [rect.x + 1, rect.right() - 2] {
        assert!(click(&mut shell, (x, rect.y)).actions.is_empty(), "it can be a drag");
        assert!(goes(&release(&mut shell, (x, rect.y)), 1, "w1:t1"), "also on the sign");
    }
    // Only tabs of one machine change places with each other, so in the bar it stays a click.
    click(&mut shell, (rect.x + 1, rect.y));
    drag(&mut shell, (rect.x + 9, rect.y));
    assert!(goes(&release(&mut shell, (rect.x - 9, rect.y)), 1, "w1:t1"));
    cut(&mut shell, 1, 5);
    bar(&mut shell);
    let (rect, ..) = shell.hits.far_tabs[0];
    click(&mut shell, (rect.x + 1, rect.y));
    assert!(release(&mut shell, (rect.x + 1, rect.y)).actions.is_empty());
}

#[test]
fn a_bar_that_is_too_long_scrolls_over_all_machines() {
    let mut shell = window("", &shop());
    shell.compose(90, 30).unwrap();
    assert!(!shell.hits.tab_scroll_right.is_empty());
    for _ in 0..8 {
        let at = shell.hits.tab_scroll_right;
        click(&mut shell, (at.x + 1, at.y));
        let frame = shell.compose(90, 30).unwrap();
        present_shell_test_frame(&mut shell, frame);
    }
    assert!(shell.hits.far_tabs.iter().any(|(_, machine, _)| *machine == id(2)), "the last one shows");
}

#[test]
fn a_tab_with_a_program_of_another_machine_has_the_sign_and_an_empty_one_is_not_there() {
    let mut machines = shop();
    machines[2].spaces[0].2.truncate(1);
    let mut shell = window("", &machines);
    let view = |core: &str| json!({"core": core, "view": "0000000000000001", "since_ms": 1});
    let change = |shell: &mut ClientShellState, at: usize, change: &dyn Fn(&mut serde_json::Value)| {
        let mut facts = machines[at].facts();
        let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
        let mut value = serde_json::to_value(&*shared.layout).unwrap();
        change(&mut value["workspaces"][0]["tabs"][0]);
        shared.layout = std::sync::Arc::new(apollo_layout::Layout::read(value).unwrap());
        facts.core.revision += 1;
        let revision = facts.core.revision;
        shell.install_endpoint_snapshot(&id(at), 1, facts, at == 0);
        if at == 0 {
            let mut surface = surface();
            surface.projection_revision = revision;
            shell.set_pane_surface(surface);
        }
    };
    change(&mut shell, 0, &|tab| {
        tab["panes"]["w1:p8"] = json!({"app": {"shows": view("core-gpu")}});
        tab["layout"] = json!({"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p8"}});
    });
    change(&mut shell, 2, &|tab| {
        let mut shown = view("core-here");
        shown["space"] = json!("w1");
        tab["panes"]["w1:p1"]["shown"] = shown;
    });
    let shown = bar(&mut shell);
    assert!(shown.contains("# 1 Fix the login 2 Cart tests # 3 Orders API # 4 api logs"), "{shown}");
    assert!(!shown.contains("5 Rank"), "{shown}");
}

#[test]
fn by_machine_what_is_away_stays_below_its_machine() {
    let mut shell = window("", &shop());
    let before = words(&mut shell);
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Reconnecting);
    assert_eq!(words(&mut shell).len(), before.len(), "a short break moves nothing");
    cut(&mut shell, 1, 5);
    let shown = words(&mut shell);
    assert_eq!(shown.len(), before.len());
    for line in ["Agents devbox ◐ 2", "▎ Needed you · 5m Shop", "Terminals devbox ◐ 1", "▎ Away · 5m Shop"] {
        assert!(shown.contains(&line.into()), "{line}: {shown:?}");
    }
    // A person who disconnects it doesn't want to see it.
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Disabled);
    assert!(words(&mut shell).last().unwrap().contains("devbox off"));
}

/// The layout of each machine after what the window wants to write, as the engines would do it.
pub(super) fn written(shell: &mut ClientShellState, machines: &[Machine]) -> Vec<apollo_layout::Layout> {
    let mut layouts: Vec<_> = machines
        .iter()
        .map(|machine| (*machine.facts().session_facts.unwrap().shared.unwrap().layout).clone())
        .collect();
    for (machine, intents) in shell.layout_writes.take_waiting() {
        let at = (0..machines.len()).find(|at| id(*at) == machine).unwrap();
        for intent in &intents {
            layouts[at] = layouts[at].apply(intent).unwrap().layout;
        }
    }
    layouts
}

pub(super) fn gives(shell: &mut ClientShellState, machines: &[Machine], layouts: Vec<apollo_layout::Layout>) {
    for (at, (machine, layout)) in machines.iter().zip(layouts).enumerate() {
        let mut facts = machine.facts();
        facts.core.revision += 1;
        facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap().layout = std::sync::Arc::new(layout);
        let revision = facts.core.revision;
        shell.install_endpoint_snapshot(&id(at), 1, facts, at == 0);
        if at == 0 {
            let mut surface = surface();
            surface.projection_revision = revision;
            shell.set_pane_surface(surface);
        }
    }
}

/// `Shop` here and `shop-api` on devbox, which nobody joined yet.
pub(super) fn apart() -> Vec<Machine> {
    let mut machines = shop();
    for machine in &mut machines {
        for space in &mut machine.spaces {
            space.1 = None;
        }
    }
    machines[1].spaces[0].0 = "shop-api";
    machines
}

#[test]
fn two_workspaces_become_one_with_the_name_of_the_first_and_leave_again() {
    let machines = apart();
    let mut shell = by_workspace(&machines);
    assert_eq!(words(&mut shell)[0], "Workspaces ▾ 4");
    let mut out = ClientShellInput::default();
    let (one, other) = ((id(0), "w1".to_owned()), (id(1), "w1".to_owned()));
    shell.join_spaces(&one, &other, &mut out);
    let layouts = written(&mut shell, &machines);
    let groups: Vec<_> = layouts.iter().map(|layout| layout.workspaces[0].group()).collect();
    assert!(groups[0].is_some() && groups[0].as_ref().map(|g| &g.id) == groups[1].as_ref().map(|g| &g.id));
    assert!(groups[2].is_none(), "the same name joins nothing");
    assert_eq!(layouts[1].workspaces[0].name.as_deref(), Some("Shop"));
    gives(&mut shell, &machines, layouts.clone());
    let shown = words(&mut shell);
    assert_eq!(shown[0], "Workspaces ▾ 3", "{shown:?}");
    assert!(!shown.iter().any(|line| line.contains("shop-api")));
    assert!(shown.contains(&"▎ Orders API".into()));

    // A machine has one part at most.
    let why: Vec<_> = shell.joinable(&one).into_iter().map(|one| (one.name, one.why_not)).collect();
    assert_eq!(why, [("Shop".into(), None), ("Docs".into(), Some("both are on this computer"))]);
    assert_eq!(shell.other_parts(&one), [(other.clone(), "devbox".to_owned())]);
    shell.separate(other, &mut out);
    let parts = shell.layout_writes.take_waiting();
    assert_eq!(parts, [(id(1), vec![apollo_layout::Intent::Group { workspace: "w1".into(), group: None }])]);
}

#[test]
fn the_palette_and_the_menu_lead_to_a_join() {
    let mut shell = by_workspace(&apart());
    lines(&mut shell);
    shell.open_join((id(0), "w1".into()), &mut ClientShellInput::default());
    let text = frame_rows(&shell.compose(120, 50).unwrap()).join("\n");
    for line in ["Join this workspace with", "shop-api · devbox", "Shop · trainer", "both are on this computer"] {
        assert!(text.contains(line), "{line}: {text}");
    }
    let frame = shell.compose(120, 50).unwrap();
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"api");
    let frame = shell.compose(120, 50).unwrap();
    present_shell_test_frame(&mut shell, frame);
    shell.handle_input_bytes(b"\r");
    let mut parts = shell.layout_writes.take_waiting();
    parts.retain(|(_, intents)| !intents.is_empty());
    assert_eq!(parts.iter().map(|(machine, _)| machine.clone()).collect::<Vec<_>>(), [id(0), id(1)]);
    shell.open_workspace_context_menu("w1".into(), 1, 1);
    let Some(ClientShellOverlay::ContextMenu(menu)) = &shell.overlay else { panic!("no menu") };
    let labels: Vec<_> = menu.items().iter().map(|item| item.label.to_string()).collect();
    assert!(labels.contains(&"Join with another workspace...".to_owned()), "{labels:?}");
}

#[test]
fn a_part_that_was_away_gets_the_newest_name_once() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    shell.layout_writes.take_waiting();
    // Somebody renamed the part here while devbox was away.
    let mut layouts = written(&mut shell, &machines);
    let sources: Vec<_> = (0..3).map(|at| apollo_layout::Source {
        core: machines[at].core,
        layout: &layouts[at],
        fresh: at != 1,
        now_ms: 50,
    }).collect();
    let writes = apollo_layout::rename(&sources, GROUP, Some("Store"), 50);
    for (at, intent) in writes {
        layouts[at] = layouts[at].apply(&intent).unwrap().layout;
    }
    assert_eq!(layouts[1].workspaces[0].name.as_deref(), Some("Shop"));
    gives(&mut shell, &machines, layouts.clone());
    assert!(shell.layout_writes.has_news);
    shell.keep_names_equal();
    let parts = shell.layout_writes.take_waiting();
    assert_eq!(parts.len(), 1, "{parts:?}");
    assert_eq!(parts[0].0, id(1));
    for intent in &parts[0].1 {
        layouts[1] = layouts[1].apply(intent).unwrap().layout;
    }
    assert_eq!(layouts[1].workspaces[0].name.as_deref(), Some("Store"));
    gives(&mut shell, &machines, layouts);
    shell.keep_names_equal();
    assert!(shell.layout_writes.take_waiting().is_empty(), "it ends");
}

/// What goes to machines that are not in front, by the names of the methods.
pub(super) fn asks_elsewhere(out: &[ClientShellAction]) -> Vec<(ClientEndpointId, String, crate::api::schema::Method)> {
    let request = |action: &ClientShellAction| match action {
        ClientShellAction::Elsewhere { endpoint_id, request } => {
            Some((endpoint_id.clone(), request.id.clone(), request.method.clone()))
        }
        _ => None,
    };
    out.iter().filter_map(request).collect()
}

pub(super) fn made(tab: &str, pane: &str) -> crate::api::schema::ResponseResult {
    serde_json::from_value(json!({
        "type": "tab_created",
        "tab": {"tab_id": tab, "workspace_id": "w1", "number": 9, "label": "9", "focused": false, "pane_count": 1, "agent_status": "unknown"},
        "root_pane": {"pane_id": pane, "terminal_id": "t99", "workspace_id": "w1", "tab_id": tab, "focused": false, "agent_status": "unknown", "revision": 1},
    }))
    .unwrap()
}

pub(super) fn start(machine: usize, home: &str) -> super::elsewhere::StartThere {
    super::elsewhere::StartThere {
        machine: id(machine),
        home: Some((id(0), home.into())),
        agent: Some(crate::detect::Agent::Claude),
        folder: None,
        wait: String::new(),
    }
}

#[test]
fn a_start_on_a_machine_with_a_part_is_a_tab_there_and_gets_the_keys() {
    use crate::api::schema::Method;
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let mut out = ClientShellInput::default();
    shell.start_there(start(1, "w1"), &mut out);
    let asks = asks_elsewhere(&out.actions);
    let [(machine, request, Method::TabCreate(tab))] = &asks[..] else { panic!("{asks:?}") };
    assert_eq!((machine, tab.workspace_id.as_deref(), tab.focus), (&id(1), Some("w1"), false));
    // Nothing that is typed now is for what is still in front.
    assert!(shell.handle_input_bytes(b"hello\r").requests.is_empty());
    let (_, actions) = shell.elsewhere_answered(request, Ok(made("w1:t9", "w1:p9")));
    let asks = asks_elsewhere(&actions);
    let [(_, request, Method::AgentLaunch(launch))] = &asks[..] else { panic!("{asks:?}") };
    assert_eq!((launch.pane_id.as_str(), launch.kind.as_str()), ("w1:p9", "claude"));
    let started = crate::api::schema::ResponseResult::Ok {};
    let (_, actions) = shell.elsewhere_answered(request, Ok(started));
    let Some(ClientShellAction::ActivateEndpoint { endpoint_id, target, .. }) = actions.last() else {
        panic!("{actions:?}")
    };
    assert_eq!((endpoint_id, target), (&id(1), &Some(ClientEndpointFocusTarget::Tab("w1:t9".into()))));
    let now = std::time::Instant::now();
    shell.goes_to_machine(&id(1), target.as_ref(), now);
    assert!(shell.activate_endpoint_projection(&id(1)));
    shell.machine_change(false, true, now);
    assert_eq!(shell.typed_ahead(now).map(|keys| keys.len()), Some(6), "all of it waited");
}

#[test]
fn the_first_start_on_a_machine_asks_for_the_folder_and_makes_the_part() {
    use crate::api::schema::Method;
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    let mut out = ClientShellInput::default();
    shell.start_there(start(2, "w2"), &mut out);
    assert!(out.actions.is_empty(), "nothing starts yet");
    let text = frame_rows(&shell.compose(120, 50).unwrap()).join("\n");
    for line in ["Start Claude Code on trainer in Docs", "Folder  /repo", "Docs is then on trainer too."] {
        assert!(text.contains(line), "{line}: {text}");
    }
    shell.handle_input_bytes(b"/web\r");
    assert!(shell.overlay.is_none());
    // The workspace here gets its mark first, with the name that is shown.
    let layouts = written(&mut shell, &machines);
    let group = layouts[0].workspaces[1].group().unwrap();
    assert_eq!(group.name.as_deref(), Some("Docs"));
    let begun = super::elsewhere::StartThere { folder: Some("/repo/web".into()), ..start(2, "w2") };
    let actions = shell.part_is_marked(begun, Ok(Some(group.clone())));
    let asks = asks_elsewhere(&actions);
    let [(machine, request, Method::WorkspaceAddPart(part))] = &asks[..] else { panic!("{asks:?}") };
    assert_eq!(*machine, id(2));
    assert_eq!((&part.group_id, part.name.as_deref(), part.cwd.as_str()), (&group.id, Some("Docs"), "/repo/web"));
    // A folder that is not there: the question comes again and says so. Nothing else changed.
    let refused = ClientShellEndpointError {
        code: Some("folder_not_found".into()),
        message: "There is no folder /repo/web".into(),
    };
    let (repaint, actions) = shell.elsewhere_answered(request, Err(refused));
    assert!(repaint && actions.is_empty());
    let text = frame_rows(&shell.compose(120, 50).unwrap()).join("\n");
    assert!(text.contains("There is no folder /repo/web") && text.contains("Folder  /repo/web"), "{text}");
    shell.handle_input_bytes(b"\x1b");
    assert!(shell.overlay.is_none());
}

#[test]
fn a_start_that_loses_its_machine_says_so_and_drops_what_was_typed() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let mut out = ClientShellInput::default();
    shell.start_there(start(1, "w1"), &mut out);
    shell.handle_input_bytes(b"rm x\r");
    let request = asks_elsewhere(&out.actions)[0].1.clone();
    assert!(shell.cancel_endpoint_request(&request));
    let notice = shell.visible_endpoint_notice.as_ref().unwrap();
    assert_eq!(notice.title, "Claude Code did not start on devbox");
    assert_eq!(notice.body, "devbox went away meanwhile. Your keys were not sent.");
    assert!(shell.typed_ahead(std::time::Instant::now()).is_none());
}

#[test]
fn the_box_chooses_the_machine_with_the_arrows_and_the_mouse() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let mut out = ClientShellInput::default();
    shell.open_start_agent(None, &mut out);
    let text = frame_rows(&shell.compose(120, 50).unwrap()).join("\n");
    assert!(text.contains("on  Local   devbox   trainer"), "{text}");
    let chosen = |shell: &ClientShellState| match &shell.overlay {
        Some(ClientShellOverlay::StartAgent(view)) => view.machine.clone(),
        _ => panic!("no box"),
    };
    let asks = shell.handle_input_bytes(b"\x1b[C");
    assert_eq!(chosen(&shell), id(1));
    assert_eq!(asks_elsewhere(&asks.actions)[0].0, id(1), "its agents are looked up");
    shell.handle_input_bytes(b"\x1b[D\x1b[D");
    assert_eq!(chosen(&shell), id(2), "round");
    shell.compose(120, 50).unwrap();
    let hit = |hit: &&(Rect, crate::client::shell::machine_box::BoxHit)| {
        hit.1 == crate::client::shell::machine_box::BoxHit::Start(crate::client::shell::start_agent::StartHit::Machine(1))
    };
    let rect = shell.hits.machine_box.iter().find(hit).unwrap().0;
    click(&mut shell, (rect.x + 1, rect.y));
    assert_eq!(chosen(&shell), id(1));
    // A machine that is away is not there to choose.
    cut(&mut shell, 1, 1);
    let text = frame_rows(&shell.compose(120, 50).unwrap()).join("\n");
    assert!(text.contains("on  Local   trainer"), "{text}");
}

/// The dialog in front, line by line, without icons and shapes.
pub(super) fn dialog(shell: &mut ClientShellState) -> Vec<String> {
    let frame = shell.compose(120, 50).unwrap();
    let text: Vec<Vec<String>> = {
        let buf = frame.to_ratatui_buffer().unwrap();
        (0..50).map(|y| (0..120).map(|x| buf[(x, y)].symbol().to_owned()).collect()).collect()
    };
    present_shell_test_frame(shell, frame);
    let top = text.iter().position(|row| row.contains(&"┌".into())).expect("a dialog");
    let at = |sign: &str| text[top].iter().position(|cell| cell == sign).unwrap();
    let (left, right) = (at("┌"), at("┐"));
    let is_sign = |c: &char| ('\u{e000}'..='\u{f8ff}').contains(c) || *c > '\u{f0000}';
    let rows = text[top + 1..].iter().take_while(|row| row[left] == "│");
    let clean = |row: &Vec<String>| {
        let inside = row[left + 1..right].concat();
        let text: String = inside.chars().map(|c| if is_sign(&c) { ' ' } else { c }).collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    rows.map(clean).filter(|line| !line.is_empty()).collect()
}

fn scope(whole: bool, machine: usize) -> super::close_plan::CloseScope {
    use super::close_plan::CloseScope::{Machine, Space};
    let home = (id(machine), "w1".to_owned());
    if whole { Space(home) } else { Machine(home) }
}

#[test]
fn a_close_names_every_program_and_closes_each_part_on_its_machine() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    shell.request_workspace_close("w1".into(), None, &mut ClientShellInput::default());
    assert_eq!(
        dialog(&mut shell),
        [
            "Close workspace? Shop, on 3 machines",
            "Ends now",
            "Fix the login Working · 12m",
            "Cart tests Idle · 4m",
            "Orders API Needs you · 3m devbox",
            ">_ api logs devbox",
            "Rank products Working · 48m trainer",
            "Load test Working · 2m devbox",
            "↵ close esc cancel",
        ]
    );
    shell.handle_input_bytes(b"\r");
    assert!(shell.overlay.is_none());
    let layouts = written(&mut shell, &machines);
    let left: Vec<Vec<_>> = layouts.iter().map(|one| one.workspaces.iter().map(|space| &space.id[..]).collect()).collect();
    assert_eq!(left, [vec!["w2"], vec![], vec![]]);
    assert_eq!(layouts[0].closing.len(), 2, "both programs here end");
}

#[test]
fn what_is_away_runs_on_and_a_helper_there_ends_later() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    cut(&mut shell, 1, 5);
    lines(&mut shell);
    shell.request_workspace_close("w1".into(), None, &mut ClientShellInput::default());
    assert_eq!(
        dialog(&mut shell),
        [
            "Close workspace? Shop, on 3 machines",
            "Ends now",
            "Fix the login Working · 12m",
            "Cart tests Idle · 4m",
            "Rank products Working · 48m trainer",
            "Ends when devbox is back",
            "Load test started by Fix the login devbox ◐",
            "Runs on",
            "Orders API Needed you devbox ◐",
            ">_ api logs Away devbox ◐",
            "↵ close on this computer and trainer esc cancel",
        ]
    );
    shell.handle_input_bytes(b"\r");
    let parts = shell.layout_writes.take_waiting();
    let machines: Vec<_> = parts.iter().map(|(machine, _)| machine.clone()).collect();
    assert_eq!(machines, [id(0), id(2)], "nothing is written for later");
}

#[test]
fn something_new_since_the_question_is_asked_about_again() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    shell.request_space_close(scope(true, 0), &mut ClientShellInput::default());
    let mut more = shop();
    more[1].spaces[0].2.push(runs("Deploy", "claude", AgentStatus::Working, 0));
    give(&mut shell, &more);
    shell.set_pane_surface(surface());
    lines(&mut shell);
    shell.handle_input_bytes(b"\r");
    assert!(shell.layout_writes.take_waiting().is_empty(), "nothing closes");
    let shown = dialog(&mut shell);
    assert_eq!(shown[1], "Something changed there. Look again.");
    assert!(shown.iter().any(|line| line.starts_with("Deploy")), "{shown:?}");
    shell.handle_input_bytes(b"\r");
    assert_eq!(shell.layout_writes.take_waiting().len(), 3);

    // Faster than the window could see: the engine of devbox refuses, and the question comes again.
    let mut shell = by_workspace(&more);
    lines(&mut shell);
    let failed = super::layout_writes::Failed {
        machine: id(1),
        written: 0,
        is_unknown: false,
        refused: Some(apollo_layout::Refused::Changed),
        message: String::new(),
    };
    shell.space_is_closed(scope(true, 0), failed);
    assert_eq!(dialog(&mut shell)[1], "Something changed there. Look again.");
}

#[test]
fn what_was_named_and_what_is_there_by_then_must_be_the_same_for_the_engine_too() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    shell.config.confirm_close = false;
    shell.request_space_close(scope(true, 0), &mut ClientShellInput::default());
    assert!(shell.overlay.is_none(), "nobody wants questions");
    let parts = shell.layout_writes.take_waiting();
    let mut more = shop();
    more[1].spaces[0].2.push(terminal("new"));
    let layout = more[1].facts().session_facts.unwrap().shared.unwrap().layout;
    let (_, intents) = parts.iter().find(|(machine, _)| *machine == id(1)).unwrap();
    assert_eq!(layout.apply(&intents[0]).unwrap_err(), apollo_layout::Refused::Changed);
}

#[test]
fn by_machine_only_what_runs_there_ends_and_a_mixed_tab_stays() {
    let machines = shop();
    let mut shell = window("", &machines);
    let view = |core: &str| json!({"core": core, "view": "0000000000000001", "since_ms": 1});
    // `Orders API` is shown beside `Fix the login`, in a tab of this computer.
    let changed = |at: usize, change: &dyn Fn(&mut serde_json::Value)| {
        let shared = machines[at].facts().session_facts.unwrap().shared.unwrap();
        let mut value = serde_json::to_value(&*shared.layout).unwrap();
        change(&mut value["workspaces"][0]["tabs"][0]);
        apollo_layout::Layout::read(value).unwrap()
    };
    let here = changed(0, &|tab| {
        tab["panes"]["w1:p8"] = json!({"app": {"shows": view("core-dev")}});
        tab["layout"] = json!({"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p8"}});
    });
    let there = changed(1, &|tab| {
        let mut shown = view("core-here");
        shown["space"] = json!("w1");
        tab["panes"]["w1:p1"]["shown"] = shown;
    });
    let third = changed(2, &|_| {});
    gives(&mut shell, &machines, vec![here.clone(), there.clone(), third]);
    lines(&mut shell);
    shell.request_space_close(scope(false, 1), &mut ClientShellInput::default());
    let shown = dialog(&mut shell);
    assert_eq!(shown[0], "Close on devbox? what runs there for Shop");
    assert_eq!(shown[2..4], ["Orders API Needs you · 3m devbox", ">_ api logs devbox"]);
    assert!(!shown.iter().any(|line| line.starts_with("Fix the login")), "{shown:?}");
    assert!(shown.contains(&"The tab Fix the login stays, with what else is in it.".into()), "{shown:?}");
    shell.handle_input_bytes(b"\r");
    let parts = shell.layout_writes.take_waiting();
    let [(first, closes), (second, hides)] = &parts[..] else { panic!("{parts:?}") };
    assert_eq!((first, second), (&id(1), &id(0)), "the programs first, then their places");
    let mut after = there;
    for intent in closes {
        after = after.apply(intent).unwrap().layout;
    }
    assert!(after.workspaces.is_empty() && after.closing.len() == 2);
    let after = here.apply(&hides[0]).unwrap().layout;
    assert_eq!(after.workspaces[0].tabs[0].layout.panes(), ["w1:p1"]);

    // The heading of a joined workspace stands for its machine in this list.
    shell.open_workspace_context_menu("w1".into(), 1, 1);
    let Some(ClientShellOverlay::ContextMenu(menu)) = &shell.overlay else { panic!("no menu") };
    let labels: Vec<_> = menu.items().iter().map(|item| item.label.to_string()).collect();
    assert!(labels.contains(&"Close on this computer...".to_owned()), "{labels:?}");
}

#[test]
fn a_workspace_on_one_machine_asks_again_too_when_something_started_meanwhile() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    let close = |out: &ClientShellInput| out.actions.iter().any(|action| matches!(action, ClientShellAction::Endpoint { request, .. }
        if matches!(request.method, crate::api::schema::Method::WorkspaceClose(_))));
    shell.request_workspace_close("w2".into(), None, &mut ClientShellInput::default());
    let mut more = shop();
    more[0].spaces[1].2.push(runs("Deploy", "claude", AgentStatus::Working, 0));
    give(&mut shell, &more);
    shell.set_pane_surface(surface());
    lines(&mut shell);
    assert!(!close(&shell.handle_input_bytes(b"\r")));
    assert!(matches!(shell.overlay, Some(ClientShellOverlay::ConfirmClose(_))));
    assert_eq!(shell.visible_endpoint_notice.as_ref().unwrap().title, "Nothing was closed yet");
    assert!(!close(&shell.handle_input_bytes(b"\r")), "nobody saw the new list yet");
    assert!(dialog(&mut shell).iter().any(|line| line.starts_with("Deploy")));
    assert!(close(&shell.handle_input_bytes(b"\r")));
}

/// What every machine shows after the writes, by the real panes: where each is seen.
pub(super) fn seen_in(machines: &[Machine], layouts: &[apollo_layout::Layout]) -> Vec<((usize, String), (usize, String))> {
    let sources: Vec<_> = layouts.iter().zip(machines).map(|(layout, machine)| apollo_layout::Source {
        core: machine.core,
        layout,
        fresh: true,
        now_ms: 10,
    }).collect();
    apollo_layout::shown_panes(&sources)
}

#[test]
fn a_tab_of_another_machine_that_is_dropped_on_a_pane_is_shown_beside_it() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    let mut big = surface();
    big.panes[0].pane_id = "w1:p1".into();
    shell.set_pane_surface(big);
    bar(&mut shell);
    let (tab, ..) = shell.hits.far_tabs[2].clone();
    let pane = shell.hits.panes[0].rect;
    click(&mut shell, (tab.x + 4, tab.y));
    let point = (pane.right() - 1, pane.y + pane.height / 2);
    drag(&mut shell, point);
    drag(&mut shell, point);
    let (place, by_keys) = shell.marked_place().expect("the field");
    assert_eq!((&place.moved, by_keys), (&crate::client::shell::tab_place::Moved::Tab((id(2), "w1:t1".into())), false));
    release(&mut shell, point);
    let before: Vec<_> = machines.iter().map(|m| (*m.facts().session_facts.unwrap().shared.unwrap().layout).clone()).collect();
    let after = written(&mut shell, &machines);
    let seen = seen_in(&machines, &after);
    let [((2, real), (0, place))] = &seen[..] else { panic!("{seen:?}") };
    assert_eq!(real, "w1:p1");
    assert_eq!(after[0].workspaces[0].tabs[0].layout.panes(), ["w1:p1", place]);
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(before.terminals(), after.terminals(), "no program ends or starts");
        assert!(after.closing.is_empty());
    }

    // Back to its own machine: one layout says where it is, and no place is left over.
    gives(&mut shell, &machines, after.clone());
    let home = crate::client::shell::tab_place::Place {
        moved: crate::client::shell::tab_place::Moved::Pane((id(2), "w1:p1".into())),
        into: (id(1), "w1:t2".into()),
        beside: crate::client::shell::tab_place::Beside::Pane("w1:p2".into()),
        side: crate::api::schema::PaneDirection::Up,
    };
    shell.put(home, &mut ClientShellInput::default());
    let mut layouts = after;
    for (machine, intents) in shell.layout_writes.take_waiting() {
        let at = (0..3).find(|at| id(*at) == machine).unwrap();
        for intent in &intents {
            layouts[at] = layouts[at].apply(intent).unwrap().layout;
        }
        assert_eq!(seen_in(&machines, &layouts).len(), 1, "after every write it is seen in one place");
    }
    let seen = seen_in(&machines, &layouts);
    assert_eq!((seen[0].0.0, seen[0].1.0), (2, 1));
    assert_eq!(layouts[0].workspaces[0].tabs[0].layout.panes(), ["w1:p1"]);
    let tree = layouts[1].workspaces[0].tabs[1].layout.panes();
    assert_eq!((tree.len(), tree[1]), (2, "w1:p2"), "above");
}

#[test]
fn the_keys_reach_a_tab_of_another_machine_and_the_place_waits_for_it() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    let moved = crate::client::shell::tab_place::Moved::Tab((id(0), "w1:t2".into()));
    let goals = shell.far_tabs_for(&moved);
    let names: Vec<_> = goals.iter().map(|(_, name, place)| format!("{name} | {place}")).collect();
    assert_eq!(names, ["Orders API | Shop · devbox", "api logs | Shop · devbox", "Rank products | Shop · trainer"]);
    let mut out = ClientShellInput::default();
    shell.open_place(moved, (id(1), "w1:t1".into()), &mut out);
    let goes = out.actions.iter().any(|action| matches!(action, ClientShellAction::ActivateEndpoint { endpoint_id, .. } if *endpoint_id == id(1)));
    assert!(goes);
    shell.goes_to_machine(&id(1), None, std::time::Instant::now());
    lines(&mut shell);
    assert!(matches!(shell.overlay, Some(ClientShellOverlay::Place(_))), "it waits");
    assert!(shell.activate_endpoint_projection(&id(1)));
    let mut there = surface();
    there.boot_id = "boot-core-dev".into();
    there.panes[0].pane_id = "w1:p1".into();
    shell.set_pane_surface(there);
    shell.machine_change(false, true, std::time::Instant::now());
    lines(&mut shell);
    shell.handle_input_bytes(b"\x1b[B");
    lines(&mut shell);
    shell.handle_input_bytes(b"\r");
    let after = written(&mut shell, &machines);
    let seen = seen_in(&machines, &after);
    assert_eq!((seen.len(), seen[0].0.clone(), seen[0].1.0), (1, (0, "w1:p2".to_owned()), 1), "{seen:?}");
}

#[test]
fn a_move_to_a_machine_that_is_away_says_so_and_changes_nothing() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    cut(&mut shell, 2, 1);
    let place = crate::client::shell::tab_place::Place {
        moved: crate::client::shell::tab_place::Moved::Tab((id(2), "w1:t1".into())),
        into: (id(0), "w1:t1".into()),
        beside: crate::client::shell::tab_place::Beside::Tab,
        side: crate::api::schema::PaneDirection::Right,
    };
    shell.put(place, &mut ClientShellInput::default());
    assert!(shell.layout_writes.take_waiting().is_empty());
    let notice = shell.visible_endpoint_notice.as_ref().unwrap();
    assert_eq!((notice.title.as_str(), notice.body.as_str()), ("Not moved", "trainer is away."));
}

#[test]
fn a_kept_helper_gets_its_tab_in_the_workspace_of_its_starter() {
    use crate::api::schema::Method;
    let keep = |machines: &[Machine]| {
        let mut shell = by_workspace(machines);
        lines(&mut shell);
        shell.goes_to_machine(&id(1), None, std::time::Instant::now());
        assert!(shell.activate_endpoint_projection(&id(1)));
        lines(&mut shell);
        let helper = machines[1].facts().session_facts.unwrap().from_far[0].agent.pane_id.clone();
        let mut out = ClientShellInput::default();
        shell.keep_child(helper.clone(), &mut out);
        let asked = out.actions.iter().find_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => match &request.method {
                Method::AgentReattach(params) => Some(params.workspace_id.clone()),
                _ => None,
            },
            _ => None,
        });
        (shell, helper, asked.expect("the request"))
    };
    let machines = shop();
    let (mut shell, _, part) = keep(&machines);
    assert_eq!(part.as_deref(), Some("w1"), "the part that is there");
    shell.join_kept(std::time::Instant::now());
    assert!(shell.layout_writes.take_waiting().is_empty());

    // Without a part there: a workspace of its own, which gets the mark as soon as it is there.
    let mut machines = shop();
    machines[1].spaces.clear();
    machines[1].spaces.push(("Tools", None, vec![terminal("logs")]));
    let (mut shell, helper, part) = keep(&machines);
    assert_eq!(part, None);
    shell.join_kept(std::time::Instant::now());
    assert!(shell.layout_writes.take_waiting().is_empty(), "not there yet");
    let mut layouts: Vec<_> = machines
        .iter()
        .map(|machine| (*machine.facts().session_facts.unwrap().shared.unwrap().layout).clone())
        .collect();
    let mut made = layouts[1].workspaces[0].clone();
    made.id = "w2".into();
    made.name = None;
    for pane in made.tabs[0].panes.values_mut() {
        pane.terminal = Some(helper.clone());
    }
    layouts[1].workspaces.push(made);
    gives(&mut shell, &machines, layouts);
    shell.join_kept(std::time::Instant::now());
    let parts = shell.layout_writes.take_waiting();
    assert!(parts.iter().any(|(machine, _)| *machine == id(1)), "{parts:?}");
    shell.join_kept(std::time::Instant::now());
    assert!(shell.layout_writes.take_waiting().is_empty(), "once");
}

/// The start really leaves: nothing else on that machine has to happen first.
#[test]
fn a_start_on_another_machine_is_sent_at_once() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry};
    type Sent = std::sync::Arc<std::sync::Mutex<Vec<crate::protocol::ClientMessage>>>;
    struct Capture(Sent);
    impl crate::client::endpoint::EndpointTransport for Capture {
        fn send(&mut self, message: &crate::protocol::ClientMessage) -> std::io::Result<()> {
            self.0.lock().unwrap().push(message.clone());
            Ok(())
        }
    }
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    let (here, there) = (Sent::default(), Sent::default());
    let mut endpoints = EndpointRegistry::empty();
    endpoints.insert(id(0), Capture(here.clone()), 1, EndpointNegotiation::default(), true);
    endpoints.insert(id(1), Capture(there.clone()), 1, EndpointNegotiation::default(), false);
    assert!(endpoints.set_active(&id(0)));
    let mut out = ClientShellInput::default();
    let start = super::elsewhere::StartThere {
        machine: id(1),
        home: Some((id(0), "w1".into())),
        agent: None,
        folder: None,
        wait: String::new(),
    };
    shell.start_there(start, &mut out);
    crate::client::shell_runtime::dispatch_client_shell_actions(
        out.actions,
        &mut Default::default(),
        &mut endpoints,
        Some(&mut shell),
        &mut Vec::new(),
        &mut None,
    )
    .unwrap();
    assert!(here.lock().unwrap().is_empty());
    let there = there.lock().unwrap();
    let [crate::protocol::ClientMessage::ClientShellEndpointRequest { request, .. }] = &there[..] else {
        panic!("{there:?}");
    };
    assert!(request.contains("tab.create"), "{request}");
}

/// `Orders API` of devbox stands beside `Fix the login`, or alone in that tab, and has the focus.
pub(super) fn mixed(shell: &mut ClientShellState, machines: &[Machine], alone: bool) {
    let view = |core: &str| json!({"core": core, "view": "0000000000000001", "since_ms": 1});
    for (at, machine) in machines.iter().enumerate() {
        let mut facts = machine.facts();
        facts.core.revision += 5;
        let revision = facts.core.revision;
        let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
        let mut value = serde_json::to_value(&*shared.layout).unwrap();
        let tab = &mut value["workspaces"][0]["tabs"][0];
        match at {
            0 => {
                tab["panes"]["w1:p8"] = json!({"app": {"shows": view("core-dev")}});
                let both = json!({"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p8"}});
                tab["layout"] = if alone { json!({"pane": "w1:p8"}) } else { both };
                if alone {
                    tab["panes"].as_object_mut().unwrap().remove("w1:p1");
                }
                let mut pane = facts.core.panes[0].clone();
                pane.pane_id = "w1:p8".into();
                facts.core.focused_pane_id = Some("w1:p8".into());
                if alone {
                    facts.core.agents.retain(|agent| agent.pane_id != "w1:p1");
                    facts.core.panes.retain(|pane| pane.pane_id != "w1:p1");
                    for tab in &mut facts.core.tabs {
                        (tab.label, tab.custom_label) = (tab.number.to_string(), false);
                    }
                }
                facts.core.panes.push(pane);
            }
            1 => {
                let mut shown = view("core-here");
                shown["space"] = json!("w1");
                tab["panes"]["w1:p1"]["shown"] = shown;
            }
            _ => {}
        }
        shared.layout = std::sync::Arc::new(apollo_layout::Layout::read(value).unwrap());
        shell.install_endpoint_snapshot(&id(at), 1, facts, at == 0);
        if at == 0 {
            let mut surface = surface();
            surface.projection_revision = revision;
            shell.set_pane_surface(surface);
        }
    }
    assert!(shell.read_far_layouts());
}

#[test]
fn a_pane_of_another_machine_has_the_focus_as_that_program() {
    for settings in ["", "[apollo.ui]\nsidebar_group_by = \"workspace\"\n"] {
        let machines = shop();
        let mut shell = window(settings, &machines);
        mixed(&mut shell, &machines, false);
        lines(&mut shell);
        let focus = shell.tree.focus.as_ref().unwrap();
        assert_eq!((focus.id.target.endpoint(), focus.name.as_str()), (&id(1), "Orders API"), "{settings}");
        let row = row_of(&shell, "Orders API");
        assert!(row.height > 0);
        let rows = &shell.tree.roster.rows;
        let focused: Vec<_> = rows.iter().filter_map(|row| row.pane()).filter(|pane| pane.focused).collect();
        assert_eq!(focused.len(), 1, "{settings}");
        let terminals = rows.iter().filter(|row| matches!(row, crate::client::shell::tree::RosterEntry::Terminal(..)));
        assert_eq!(terminals.count(), 1, "the place is no terminal of its own");
        assert_eq!(focused[0].label, "Orders API");
    }
}

#[test]
fn keys_right_after_a_step_to_a_pane_of_another_machine_wait_for_the_focus() {
    use crate::api::schema::{Method, PaneTarget};
    let machines = shop();
    let mut shell = by_workspace(&machines);
    mixed(&mut shell, &machines, false);
    lines(&mut shell);
    let mut out = ClientShellInput::default();
    let to = |pane: &str| Method::PaneFocus(PaneTarget { pane_id: pane.into() });
    shell.push_endpoint_method(to("w1:p8"), &mut out);
    assert!(!shell.types_ahead(), "it has the focus already");
    shell.push_endpoint_method(to("w1:p1"), &mut out);
    assert!(shell.types_ahead());
    let typed = shell.handle_input_bytes(b"rm -r build\r");
    assert!(typed.requests.is_empty() && typed.actions.is_empty(), "nothing goes to devbox");
    // The focus can go to such a pane by any way, so every change holds the keys.
    for to in [
        to("w1:p2"),
        Method::TabFocus(crate::api::schema::TabTarget { tab_id: "w1:t2".into() }),
        Method::WorkspaceFocus(crate::api::schema::WorkspaceTarget { workspace_id: "w2".into() }),
    ] {
        let mut shell = by_workspace(&machines);
        lines(&mut shell);
        shell.push_endpoint_method(to.clone(), &mut out);
        assert!(shell.types_ahead(), "{to:?}");
    }
}

#[test]
fn a_tab_with_only_a_program_of_another_machine_has_its_name() {
    let machines = shop();
    let mut shell = window("", &machines);
    mixed(&mut shell, &machines, true);
    let shown = bar(&mut shell);
    assert!(shown.contains("Orders API") && !shown.contains("Tab"), "{shown}");
    // Its own tab on devbox has nothing to see.
    let goals = shell.far_tabs_for(&crate::client::shell::tab_place::Moved::Tab((id(0), "w1:t2".into())));
    let goals: Vec<_> = goals.iter().map(|(home, ..)| home.clone()).collect();
    assert_eq!(goals, [(id(1), "w1:t2".into()), (id(2), "w1:t1".into())]);
}

#[test]
fn a_helper_of_a_helper_on_another_machine_stands_below_it() {
    let mut machines = shop();
    machines[1].helpers.push((runs("Read the log", "claude", AgentStatus::Working, 1), "core-dev/t21"));
    let first = machines[1].facts().session_facts.unwrap().from_far[0].agent.pane_id.clone();
    machines[1].helpers[1].1 = Box::leak(format!("core-dev/{first}").into_boxed_str());
    let mut shell = by_workspace(&machines);
    let shown = words(&mut shell);
    assert!(!shown.iter().any(|line| line.contains("starter closed")), "{shown:?}");
    let at = |name: &str| shown.iter().position(|line| line.contains(name)).unwrap();
    assert!(at("Fix the login") < at("Load test") && at("Load test") < at("Read the log"), "{shown:?}");
    assert!(at("Read the log") < at("Cart tests"), "{shown:?}");
}

#[test]
fn closing_a_pane_says_what_ends_on_other_machines() {
    let machines = shop();
    let close = |shell: &mut ClientShellState| {
        lines(shell);
        let out = shell.handle_input_bytes(b"\x02x");
        assert!(out.actions.is_empty(), "{:?}", out.actions);
        dialog(shell)
    };
    let mut shell = by_workspace(&machines);
    let shown = close(&mut shell);
    assert_eq!(shown[..3], ["Close pane? tab Fix the login", "Ends now", "Fix the login Working · 12m"], "{shown:?}");
    assert!(shown.contains(&"Load test Working · 2m devbox".into()), "{shown:?}");

    // It started one more meanwhile: the person did not say yes to that.
    let mut more = shop();
    more[1].helpers.push((runs("Smoke test", "claude", AgentStatus::Working, 0), "core-here/t11"));
    give(&mut shell, &more);
    shell.set_pane_surface(surface());
    lines(&mut shell);
    assert!(shell.handle_input_bytes(b"\r").actions.is_empty());
    let shown = dialog(&mut shell);
    assert!(shown.contains(&"Something changed there. Look again.".into()), "{shown:?}");
    assert!(shown.iter().any(|line| line.starts_with("Smoke test Working")), "{shown:?}");
    assert!(!shell.handle_input_bytes(b"\r").actions.is_empty());

    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    cut(&mut shell, 1, 5);
    let shown = close(&mut shell);
    assert!(shown.contains(&"Ends when devbox is back".into()), "{shown:?}");
    assert!(shown.iter().any(|line| line.starts_with("Load test started by Fix the login")), "{shown:?}");
}

#[test]
fn a_person_stays_in_the_workspace_when_its_part_in_front_is_closed() {
    let goes = |others: &dyn Fn(&mut Vec<Machine>), close: bool| {
        let mut machines = shop();
        others(&mut machines);
        machines[1].spaces.push(("Tools", None, vec![terminal("logs")]));
        let mut shell = by_workspace(&machines);
        shell.stay_in_space(std::time::Instant::now());
        shell.goes_to_machine(&id(1), None, std::time::Instant::now());
        assert!(shell.activate_endpoint_projection(&id(1)));
        // No layout changes when a person only goes there.
        shell.note_front_space(std::time::Instant::now());
        let mut facts = machines[1].facts();
        facts.core.revision += 1;
        facts.core.focused_workspace_id = Some("w2".into());
        if close {
            let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
            let mut layout = (*shared.layout).clone();
            layout.workspaces.remove(0);
            shared.layout = std::sync::Arc::new(layout);
            facts.core.workspaces.remove(0);
        }
        shell.install_endpoint_snapshot(&id(1), 1, facts, true);
        shell.stay_in_space(std::time::Instant::now());
        let to = shell.layout_writes.actions.iter().find_map(|action| match action {
            ClientShellAction::ActivateEndpoint { endpoint_id, target, .. } => {
                Some((endpoint_id.clone(), target.clone()))
            }
            _ => None,
        });
        shell.stay_in_space(std::time::Instant::now());
        assert!(shell.layout_writes.actions.len() < 2, "once");
        to
    };
    let first = Some((id(0), Some(ClientEndpointFocusTarget::Workspace("w1".into()))));
    assert_eq!(goes(&|_| {}, true), first);
    assert_eq!(goes(&|_| {}, false), None, "a person who goes elsewhere gets there");
    let alone = |machines: &mut Vec<Machine>| {
        for at in [0, 2] {
            machines[at].spaces[0].1 = None;
        }
    };
    assert_eq!(goes(&alone, true), None);
}

#[test]
fn a_chip_has_its_ground_in_a_row() {
    let machines = shop();
    for (settings, name) in [("", "Shop"), ("[apollo.ui]\nsidebar_group_by = \"workspace\"\n", "devbox")] {
        let mut shell = window(settings, &machines);
        let frame = shell.compose(120, 50).unwrap();
        let buf = frame.to_ratatui_buffer().unwrap();
        present_shell_test_frame(&mut shell, frame);
        let row = row_of(&shell, "Orders API");
        let cells: Vec<_> = (row.x..row.right()).map(|x| &buf[(x, row.y + 1)]).collect();
        let text: String = cells.iter().map(|cell| cell.symbol()).collect();
        let at = text.chars().position(|c| c == name.chars().next().unwrap()).unwrap();
        let chip = &cells[text.chars().count().min(cells.len()) - name.len() - 3..];
        let grounds: std::collections::HashSet<_> = chip.iter().map(|cell| cell.bg).collect();
        assert!(grounds.len() > 1, "{name} at {at}: {text:?} {grounds:?}");
    }
}

#[test]
fn a_helper_of_another_machine_opens_its_card_and_has_its_menu() {
    let machines = shop();
    let press = |shell: &mut ClientShellState, button: MouseButton| {
        let row = row_of(shell, "Load test");
        let event = |kind| RawInputEvent::Mouse(MouseEvent { kind, column: row.x + 9, row: row.y, modifiers: KeyModifiers::NONE });
        shell.handle_raw_events(vec![event(MouseEventKind::Down(button)), event(MouseEventKind::Up(button))])
    };
    for settings in ["", "[apollo.ui]\nsidebar_group_by = \"workspace\"\n"] {
        for button in [MouseButton::Left, MouseButton::Right] {
            let mut shell = window(settings, &machines);
            lines(&mut shell);
            let out = press(&mut shell, button);
            let [ClientShellAction::ActivateEndpoint { endpoint_id, target, expected }] = &out.actions[..] else {
                panic!("{button:?}: {:?}", out.actions);
            };
            assert_eq!(*endpoint_id, id(1));
            let helper = machines[1].facts().session_facts.unwrap().from_far[0].agent.pane_id.clone();
            assert_eq!(*target, Some(ClientEndpointFocusTarget::Pane(helper)));
            let is_current = |stamp| shell.navigator_activation_current(endpoint_id, target.as_ref(), stamp);
            assert!(expected.as_ref().is_none_or(is_current));
        }
        // With its machine in front.
        let mut shell = window(settings, &machines);
        shell.goes_to_machine(&id(1), None, std::time::Instant::now());
        assert!(shell.activate_endpoint_projection(&id(1)));
        let mut there = surface();
        there.boot_id = "boot-core-dev".into();
        shell.set_pane_surface(there);
        lines(&mut shell);
        press(&mut shell, MouseButton::Right);
        let Some(ClientShellOverlay::ContextMenu(menu)) = &shell.overlay else { panic!("no menu, {settings}") };
        let labels: Vec<_> = menu.items().iter().map(|item| item.label.to_string()).collect();
        assert!(labels.iter().any(|label| label.to_lowercase().contains("keep")), "{labels:?}");
    }
}

/// The other workspace comes in front before the layout says that the part is gone, or after it.
#[test]
fn the_layout_and_the_next_workspace_can_come_in_any_order() {
    for layout_first in [true, false] {
        let mut machines = shop();
        machines[1].spaces.push(("Tools", None, vec![terminal("logs")]));
        let mut shell = by_workspace(&machines);
        shell.goes_to_machine(&id(1), None, std::time::Instant::now());
        assert!(shell.activate_endpoint_projection(&id(1)));
        let now = std::time::Instant::now();
        shell.note_front_space(now);
        let mut tell = |gone: bool, next: bool, revision: u64| {
            let mut facts = machines[1].facts();
            facts.core.revision += revision;
            if next {
                facts.core.focused_workspace_id = Some("w2".into());
            }
            if gone {
                let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
                let mut layout = (*shared.layout).clone();
                layout.workspaces.remove(0);
                shared.layout = std::sync::Arc::new(layout);
            }
            shell.install_endpoint_snapshot(&id(1), 1, facts, true);
            match gone {
                true => shell.stay_in_space(now),
                false => shell.note_front_space(now),
            }
        };
        tell(layout_first, !layout_first, 1);
        tell(true, true, 2);
        let goes = shell.layout_writes.actions.iter().filter(|action| {
            matches!(action, ClientShellAction::ActivateEndpoint { endpoint_id, .. } if *endpoint_id == id(0))
        });
        assert_eq!(goes.count(), 1, "layout first: {layout_first}");
    }
}

#[test]
fn a_terminal_of_a_workspace_on_an_away_machine_says_so_by_machine() {
    let mut machines = shop();
    machines[1].spaces = vec![("Tools", None, vec![terminal("logs")])];
    let mut shell = window("", &machines);
    lines(&mut shell);
    cut(&mut shell, 1, 5);
    let shown = words(&mut shell);
    assert!(shown.contains(&"▎ Away · 5m".into()), "{shown:?}");
}

/// Core on another computer says a starter here by a name, not by the id of the core here.
#[test]
fn a_starter_is_known_by_the_name_that_the_core_there_has_for_its_machine() {
    let world = |starter: &'static str, names: [&str; 3], known: &[(&str, &str)]| {
        let mut machines = shop();
        machines[1].helpers[0].1 = starter;
        let mut shell = by_workspace(&machines);
        for (at, machine) in machines.iter().enumerate() {
            let mut facts = machine.facts();
            facts.core.revision += 1;
            let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
            shared.name = names[at].into();
            if at == 1 {
                shared.cores = known.iter().map(|(name, id)| ((*name).into(), (*id).into())).collect();
            }
            let revision = facts.core.revision;
            shell.install_endpoint_snapshot(&id(at), 1, facts, at == 0);
            if at == 0 {
                let mut surface = surface();
                surface.projection_revision = revision;
                shell.set_pane_surface(surface);
            }
        }
        let shown = words(&mut shell);
        let out = shell.handle_input_bytes(b"\x02x");
        (shown, out.actions.is_empty() && dialog(&mut shell).iter().any(|line| line.starts_with("Load test")))
    };
    let stands_below = |shown: &[String]| {
        let starter = shown.iter().position(|line| line.contains("Fix the login")).unwrap();
        shown[starter + 2].contains("↳ Load test")
    };
    // What the computer here calls itself, as core writes it.
    let (shown, asks) = world("anna-s-mac.local/t11", ["Anna's Mac.local", "devbox", "trainer"], &[]);
    assert!(stands_below(&shown) && asks, "{shown:?}");
    // The name that the core there gave it comes first.
    let (shown, asks) = world("trainer/t11", ["Hawk", "devbox", "trainer"], &[("trainer", "core-here")]);
    assert!(stands_below(&shown) && asks, "{shown:?}");
    // It is on the other one with that name, or on a machine that nobody here knows.
    for (starter, known) in [("trainer/t11", &[][..]), ("x/t11", &[][..]), ("x/t11", &[("x", "core-away")][..])] {
        let (shown, asks) = world(starter, ["Hawk", "devbox", "trainer"], known);
        assert!(!stands_below(&shown) && !asks, "{starter}: {shown:?}");
    }
    // Two have the name, and both have such an agent: nobody can know, so the question says it.
    let twice = {
        let mut machines = shop();
        machines[1].helpers[0].1 = "hawk/t11";
        machines
    };
    let here = twice[0].facts().session_facts.unwrap().shared.unwrap().layout;
    let there = twice[2].facts().session_facts.unwrap().shared.unwrap().layout;
    assert!(here.terminals().contains("t11") && there.terminals().contains("t11"));
    let (shown, asks) = world("hawk/t11", ["hawk", "devbox", "Hawk"], &[]);
    assert!(shown.iter().any(|line| line.contains("starter un")), "{shown:?}");
    assert!(asks, "it never ends without a word");
}
