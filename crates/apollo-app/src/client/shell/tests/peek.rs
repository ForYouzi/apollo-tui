//! Looking at an agent that another one started, and what its menu does.
use super::*;
use crate::api::schema::Method;
use crate::protocol::endpoint::{EndpointSnapshot, SessionFacts, Starter};
use crate::protocol::{ClientShellPeek, PeekState};

const CHILD: &str = "t7";

struct Window {
    shell: ClientShellState,
    size: (u16, u16),
    boot: &'static str,
}

impl Window {
    fn new(status: AgentStatus) -> Self {
        let config = ClientShellConfig::from_config(&legacy_shell_config());
        let mut window = Self {
            shell: ClientShellState::new(config),
            size: (120, 36),
            boot: "boot-1",
        };
        window.child_is(status);
        window.draw();
        window
    }

    fn child_is(&mut self, status: AgentStatus) {
        let mut core = snapshot();
        core.boot_id = self.boot.into();
        let mut starter = endpoints::agent("claude", AgentStatus::Working, 1);
        starter.pane_id = "pane_1".into();
        let mut child = endpoints::agent("reviewer", status, 2);
        child.pane_id = CHILD.into();
        child.tab_id = String::new();
        child.focused = false;
        core.agents = vec![starter, child];
        let by = Starter {
            id: "pane_1".into(),
            name: "claude".into(),
        };
        let facts = SessionFacts {
            children: [(CHILD.to_owned(), by)].into(),
            ..Default::default()
        };
        let snapshot = EndpointSnapshot {
            core,
            session_facts: Some(facts),
        };
        self.shell
            .install_endpoint_snapshot(&ClientEndpointId::Local, 1, snapshot, true);
        self.shows(
            match status {
                AgentStatus::Working => PeekState::Working,
                AgentStatus::Blocked => PeekState::Blocked,
                _ => PeekState::Idle,
            },
        );
    }

    /// The picture of the card comes with what the window says about its program.
    fn shows(&mut self, state: PeekState) {
        self.shows_child(CHILD, state);
    }

    fn shows_child(&mut self, child: &str, state: PeekState) {
        let mut shown = surface_with_popup();
        shown.boot_id = self.boot.into();
        let popup = shown.popup.as_mut().unwrap();
        popup.terminal_id = child.into();
        popup.title = "reviewer".into();
        popup.width = Some(crate::protocol::ClientShellPopupSize::Percent(90));
        popup.height = Some(crate::protocol::ClientShellPopupSize::Percent(90));
        popup.peek = Some(ClientShellPeek {
            name: "reviewer".into(),
            agent: Some("pi".into()),
            starter: "claude".into(),
            state,
        });
        self.shell.set_pane_surface(shown);
    }

    fn draw(&mut self) -> String {
        let frame = self.shell.compose(self.size.0, self.size.1).unwrap();
        let text = frame_rows(&frame).join("\n");
        present_shell_test_frame(&mut self.shell, frame);
        text
    }

    fn keys(&mut self, keys: &str) -> ClientShellInput {
        let out = self.shell.handle_input_bytes(keys.as_bytes());
        self.draw();
        out
    }

    /// A right click on the bar of the card.
    fn open_menu(&mut self) {
        let title = self.shell.hits.popup.as_ref().unwrap().rect;
        let click = MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Right),
            column: title.x + 4,
            row: title.y,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        self.shell
            .handle_mouse(click, &mut ClientShellInput::default());
    }

    /// The menu that is open.
    fn menu(&self) -> Vec<String> {
        let Some(ClientShellOverlay::ContextMenu(menu)) = &self.shell.overlay else {
            panic!("no menu");
        };
        menu.items()
            .into_iter()
            .map(|item| item.label.to_string())
            .collect()
    }
}

fn requests(out: ClientShellInput) -> Vec<(String, Method)> {
    let request = |action| match action {
        ClientShellAction::Endpoint { request, .. } => Some((request.id, request.method)),
        _ => None,
    };
    out.actions.into_iter().filter_map(request).collect()
}

/// What the program of the child gets.
fn typed(out: &ClientShellInput) -> usize {
    let for_child = |message: &&ClientMessage| {
        matches!(message, ClientMessage::ClientShellPopupInput { terminal_id, .. } if terminal_id == CHILD)
    };
    out.requests.iter().filter(for_child).count()
}

fn closes(out: ClientShellInput) -> bool {
    matches!(requests(out)[..], [(_, Method::PopupClose(_))])
}

#[test]
fn the_bar_says_who_it_is_how_it_is_and_what_closes_it() {
    let mut window = Window::new(AgentStatus::Working);
    let shown = window.draw();
    let bar = shown.lines().find(|line| line.contains(" ✕ ")).unwrap();
    for text in ["reviewer", "Working · ", "ctrl+b x close"] {
        assert!(bar.contains(text), "{text}: {shown}");
    }
    window.shows(PeekState::Blocked);
    assert!(window.draw().contains("Needs you"));
    window.shows(PeekState::Ended);
    let shown = window.draw();
    assert!(shown.contains("Ended") && shown.contains("esc close"), "{shown}");
}

#[test]
fn a_narrow_bar_keeps_the_sign_and_the_name() {
    let mut window = Window::new(AgentStatus::Working);
    for (width, all) in [(60, true), (34, false), (20, false)] {
        window.size = (width, 20);
        window.shows(PeekState::Working);
        let shown = window.draw();
        let bar = shown.lines().find(|line| line.contains(" ✕ ")).expect(&shown);
        assert!(bar.contains("rev"), "{width}: {shown}");
        assert_eq!(bar.contains("close"), all, "{width}: {shown}");
    }
}

#[test]
fn every_key_and_all_text_is_for_the_program() {
    for status in [AgentStatus::Idle, AgentStatus::Working, AgentStatus::Blocked] {
        let mut window = Window::new(status);
        for keys in ["a", "\r", "\t", "\x1b", "\x1b[200~two\nlines\x1b[201~"] {
            let out = window.keys(keys);
            assert_eq!(typed(&out), 1, "{keys:?}");
            assert!(requests(out).is_empty(), "{keys:?}");
        }
    }
    let mut window = Window::new(AgentStatus::Idle);
    window.shows(PeekState::NoAgent);
    assert_eq!(typed(&window.keys("x")), 1, "a shell takes keys too");
}

#[test]
fn a_program_that_ended_gets_nothing_and_escape_closes_the_card() {
    for state in [PeekState::Ended, PeekState::HasTab] {
        let mut window = Window::new(AgentStatus::Working);
        window.shows(state);
        let out = window.keys("a text\r");
        assert!(out.requests.is_empty() && out.actions.is_empty());
        assert!(closes(window.keys("\x1b")));

        // A second Escape was meant for the card as well.
        window.shell.set_pane_surface(surface());
        window.draw();
        assert!(window.keys("\x1b").requests.is_empty());
        assert!(!window.keys("x").requests.is_empty(), "the pane has the keys");
    }
}

#[test]
fn a_click_on_the_sign_or_behind_the_card_closes_it() {
    let mut window = Window::new(AgentStatus::Working);
    window.draw();
    let hits = &window.shell.hits;
    let (sign, card) = (hits.peek_close, hits.popup.clone().unwrap());
    let click = |window: &mut Window, column, row| {
        let mut out = ClientShellInput::default();
        let kind = MouseEventKind::Down(crossterm::event::MouseButton::Left);
        let modifiers = crossterm::event::KeyModifiers::NONE;
        window.shell.handle_mouse(MouseEvent { kind, column, row, modifiers }, &mut out);
        out
    };
    assert!(closes(click(&mut window, sign.x + 1, sign.y)));
    assert!(closes(click(&mut window, card.rect.x - 1, card.rect.y + 3)));
    let inside = click(&mut window, card.inner_rect.x, card.inner_rect.y);
    assert!(requests(inside).is_empty());
    let bar = click(&mut window, card.rect.x + 2, card.rect.y);
    assert!(requests(bar).is_empty());
}

#[test]
fn the_panes_behind_the_card_lose_color_and_keep_their_place() {
    let mut window = Window::new(AgentStatus::Working);
    let with = window.shell.compose(120, 36).unwrap();
    window.shell.set_pane_surface(surface());
    let without = window.shell.compose(120, 36).unwrap();
    let area = window.shell.layout(120, 36).pane_surface;
    let at = usize::from(area.y) * usize::from(with.width) + usize::from(area.x);
    let (dimmed, plain) = (&with.cells[at], &without.cells[at]);
    assert_eq!(dimmed.symbol, plain.symbol);
    assert_ne!((dimmed.fg, dimmed.modifier), (plain.fg, plain.modifier));
    // The sidebar can be used meanwhile.
    let title = |frame: &FrameData| (frame.cells[2].symbol.clone(), frame.cells[2].fg);
    assert_eq!(title(&with), title(&without));
}

#[test]
fn the_title_of_the_box_has_the_menu_of_the_entry() {
    let mut window = Window::new(AgentStatus::Working);
    window.open_menu();
    let all = ["Peek", "Rename agent", "Keep as a tab", "Interrupt", "End"];
    assert_eq!(window.menu(), all);
    window.shell.overlay = None;

    window.child_is(AgentStatus::Idle);
    window.draw();
    window.open_menu();
    assert!(
        !window.menu().contains(&"Interrupt".to_owned()),
        "it does nothing now"
    );
}

#[test]
fn the_keys_of_the_commands_reach_the_agent_in_the_box() {
    let mut window = Window::new(AgentStatus::Working);
    let stopped = requests(window.keys("\x02I"));
    let [(_, Method::AgentInterrupt(target))] = &stopped[..] else {
        panic!("an interrupt: {stopped:?}");
    };
    assert_eq!(target.target, CHILD);
    let kept = requests(window.keys("\x02t"));
    let [(_, Method::AgentReattach(place))] = &kept[..] else {
        panic!("its own tab: {kept:?}");
    };
    assert_eq!(place.target, CHILD);
    let closed = requests(window.keys("\x02x"));
    assert!(
        matches!(closed[..], [(_, Method::PopupClose(_))]),
        "{closed:?}"
    );
    window.keys("\x02E");
    assert!(window.draw().contains("End reviewer?"));
}

#[test]
fn control_mode_stays_on_from_one_agent_to_the_next() {
    let mut window = Window::new(AgentStatus::Idle);
    let is_on = |window: &Window| window.shell.mode == ClientShellMode::Prefix;
    window.keys("\x02");
    window.shows_child("t8", PeekState::Idle);
    assert!(is_on(&window), "another one");
    window.shell.set_pane_surface(surface());
    assert!(is_on(&window), "a pane");
    window.shows(PeekState::Idle);
    assert!(is_on(&window), "an agent without a pane again");
    // Another popup takes the keys, as always.
    window.shell.set_pane_surface(surface_with_popup());
    window.keys("\x1b");
    window.keys("\x02");
    window.shell.set_pane_surface(surface());
    assert!(!is_on(&window));
}

#[test]
fn what_works_on_a_pane_does_not_begin_behind_the_box() {
    for key in ["[", "r"] {
        let mut window = Window::new(AgentStatus::Idle);
        window.keys("\x02");
        window.keys(key);
        let mode = window.shell.mode;
        assert_eq!(mode, ClientShellMode::Prefix, "{key}");
        assert!(window.draw().contains("over the tab"), "{key}");
    }
}

#[test]
fn a_kept_agent_gets_its_tab_in_the_workspace_that_is_shown_alone() {
    let mut window = Window::new(AgentStatus::Idle);
    let workspace = window.shell.snapshot.as_ref().unwrap().workspaces[0].workspace_id.clone();
    window.shell.tree.pin = window
        .shell
        .navigation_target(&ClientEndpointId::Local, &workspace);
    let kept = requests(window.keys("\x02t"));
    let [(_, Method::AgentReattach(place))] = &kept[..] else {
        panic!("its own tab: {kept:?}");
    };
    assert_eq!(place.workspace_id.as_ref(), Some(&workspace));
}

#[test]
fn the_next_agent_is_the_next_in_the_list_also_in_the_background() {
    let mut window = Window::new(AgentStatus::Idle);
    let mut core = window.shell.snapshot.as_deref().unwrap().clone();
    let mut boss = core.agents[1].clone();
    (boss.pane_id, boss.name) = ("t9".into(), Some("below boss".into()));
    // Its workspace is closed.
    boss.workspace_id = "gone".into();
    core.agents.insert(0, boss);
    let mut plain = core.panes[0].clone();
    (plain.pane_id, plain.focused) = ("pane_2".into(), false);
    core.panes.push(plain);
    let detached = serde_json::json!({
        "terminal_id": "t5", "name": "boss", "agent": "claude", "agent_status": "idle",
        "cwd": "/repo", "detached_at_unix_ms": 0,
    });
    let by = |id: &str| Starter { id: id.into(), name: "someone".into() };
    let facts = SessionFacts {
        children: [
            (CHILD.to_owned(), by("pane_1")),
            ("t9".to_owned(), by("t5")),
        ]
        .into(),
        detached_agents: vec![serde_json::from_value(detached).unwrap()],
        ..Default::default()
    };
    for workspace in ["gone".to_owned(), core.workspaces[0].workspace_id.clone()] {
        core.agents[0].workspace_id = workspace;
        core.revision += 1;
        let snapshot = EndpointSnapshot {
            core: core.clone(),
            session_facts: Some(facts.clone()),
        };
        window
            .shell
            .install_endpoint_snapshot(&ClientEndpointId::Local, 1, snapshot, true);
        let next = window.shell.sidebar_cycle_targets(true).into_iter();
        let next: Vec<_> = next.map(|(_, id)| id).collect();
        assert_eq!(next, ["pane_1", CHILD, "pane_2", "t9"]);
    }
}

/// Three agents below the one in the pane, and one that lives on when that one ends.
fn family(window: &mut Window, status: [AgentStatus; 4]) {
    let mut core = window.shell.snapshot.as_deref().unwrap().clone();
    let one = core.agents[1].clone();
    core.agents.truncate(1);
    let ids = ["t3", "t4", "t5", "t6"];
    core.agents.extend(ids.iter().zip(status).map(|(id, status)| {
        let mut agent = one.clone();
        (agent.pane_id, agent.agent_status) = (id.to_string(), status);
        agent
    }));
    core.revision += 1;
    let by = |id: &str| Starter {
        id: id.into(),
        name: "someone".into(),
    };
    let below = [("t3", "pane_1"), ("t4", "t3"), ("t5", "t4"), ("t6", "pane_1")];
    let facts = SessionFacts {
        children: below.map(|(id, starter)| (id.to_owned(), by(starter))).into(),
        going_on: vec!["t6".into()],
        ..Default::default()
    };
    let revision = core.revision;
    let snapshot = EndpointSnapshot {
        core,
        session_facts: Some(facts),
    };
    window
        .shell
        .install_endpoint_snapshot(&ClientEndpointId::Local, 1, snapshot, true);
    let mut shown = surface();
    shown.projection_revision = revision;
    window.shell.set_pane_surface(shown);
    // The box closed long ago.
    window.shell.late_close = Default::default();
    window.draw();
}

#[test]
fn closing_asks_while_agents_that_were_started_there_are_not_done() {
    use AgentStatus::{Blocked, Done, Idle, Unknown, Working};
    let one = Some("1 agent started here is not done and ends too.");
    let three = Some("3 agents started here are not done and end too.");
    for (status, says) in [
        ([Idle, Idle, Working, Idle], one),
        ([Blocked, Idle, Done, Idle], one),
        ([Working, Blocked, Working, Idle], three),
        ([Idle, Done, Unknown, Idle], None),
        // It goes on in the background.
        ([Idle, Idle, Idle, Working], None),
    ] {
        let mut window = Window::new(Idle);
        // Another tab, so that nothing else asks.
        let mut core = window.shell.snapshot.as_deref().unwrap().clone();
        let mut tab = core.tabs[0].clone();
        (tab.tab_id, tab.focused) = ("tab_2".into(), false);
        core.tabs.push(tab);
        core.revision += 1;
        window.shell.snapshot = Some(Box::new(core));
        family(&mut window, status);
        for (key, title) in [("x", "Close pane?"), ("X", "Close tab?")] {
            window.keys("\x1b");
            window.keys("\x02");
            let asked = requests(window.keys(key));
            let shown = window.draw();
            let Some(says) = says else {
                assert_eq!(asked.len(), 1, "{key} {status:?}: {shown}");
                continue;
            };
            assert!(asked.is_empty(), "{key} {status:?}: {asked:?}");
            assert!(shown.contains(title) && shown.contains(says), "{shown}");
            let closed = requests(window.keys("\r"));
            assert_eq!(closed.len(), 1, "one question is enough: {closed:?}");
            family(&mut window, status);
        }
    }
}

#[test]
fn a_question_that_comes_anyway_says_it_too() {
    use AgentStatus::{Idle, Working};
    let mut window = Window::new(Idle);
    family(&mut window, [Idle, Working, Idle, Idle]);
    // The only tab: its workspace closes with it.
    window.keys("\x02");
    assert!(requests(window.keys("x")).is_empty());
    let shown = window.draw();
    let says = "1 agent started here is not done and ends too.";
    assert!(shown.contains("Close workspace?") && shown.contains(says), "{shown}");
    assert!(shown.contains("1 pane"), "{shown}");
    let closed = requests(window.keys("\r"));
    assert!(matches!(closed[..], [(_, Method::PaneClose(_))]), "{closed:?}");

    let mut window = Window::new(Idle);
    family(&mut window, [Idle, Working, Idle, Idle]);
    window
        .shell
        .ask_to_end_agent("t3".into(), &mut ClientShellInput::default());
    let shown = window.draw();
    assert!(shown.contains("End reviewer?") && shown.contains(says), "{shown}");
}

#[test]
fn a_question_of_the_agent_in_the_box_is_no_news() {
    let mut window = Window::new(AgentStatus::Blocked);
    window.shell.config.toast_delivery = crate::config::ToastDelivery::Apollo;
    window.shell.config.toast_delay_seconds = 0;
    let asks = |child: &str| crate::protocol::SemanticNotification {
        kind: crate::protocol::SemanticNotificationKind::NeedsAttention,
        title: "reviewer needs you".into(),
        body: Some("shop · 1".into()),
        sound: None,
        agent: None,
        workspace_id: None,
        tab_id: None,
        pane_id: Some(child.into()),
        position: None,
    };
    let now = std::time::Instant::now();
    let local = ClientEndpointId::Local;
    window.shell.receive_notification(&local, asks(CHILD), now);
    assert!(window.shell.visible_notification.is_none());
    window.shell.receive_notification(&local, asks("t8"), now);
    assert!(window.shell.visible_notification.is_some());
}
