//! Looking at an agent that another one started, writing to it, and what its menu does.
use super::*;
use crate::api::schema::Method;
use crate::protocol::endpoint::{EndpointSnapshot, SessionFacts, Starter};
use crate::protocol::{ClientShellPeek, PeekMessage, PeekState};

const CHILD: &str = "t7";

struct Window {
    shell: ClientShellState,
    size: (u16, u16),
    boot: &'static str,
}

impl Window {
    fn new(status: AgentStatus) -> Self {
        let config = ClientShellConfig::from_config_for(&legacy_shell_config(), true);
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
            None,
        );
    }

    /// The picture of the box comes with what the window says about its program.
    fn shows(&mut self, state: PeekState, message: Option<PeekMessage>) {
        self.shows_child(CHILD, state, message);
    }

    fn shows_child(&mut self, child: &str, state: PeekState, message: Option<PeekMessage>) {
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
            message,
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

    /// A right click on the title of the box.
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

fn sent(out: ClientShellInput) -> (String, String) {
    match requests(out).pop() {
        Some((id, Method::AgentMessage(message))) => {
            assert_eq!(message.target, CHILD);
            (id, message.text)
        }
        other => panic!("no message: {other:?}"),
    }
}

#[test]
fn the_box_says_who_it_is_and_shows_only_keys_without_the_prefix() {
    let mut window = Window::new(AgentStatus::Working);
    let shown = window.draw();
    assert!(
        shown.contains("reviewer · working · from claude"),
        "{shown}"
    );
    assert!(shown.contains("Message to reviewer"), "{shown}");
    let keys = "↵ send   shift+↵ new line   tab keys to the program";
    assert!(
        shown.contains(keys) && shown.contains("esc close"),
        "{shown}"
    );
    assert!(!shown.contains("prefix"), "{shown}");

    let direct = window.keys("\t");
    assert!(direct.requests.is_empty());
    let shown = window.draw();
    assert!(
        shown.contains("Message to reviewer"),
        "the hint stays: {shown}"
    );
    assert!(
        shown.contains("tab back to the text") && !shown.contains("esc close"),
        "{shown}"
    );
}

#[test]
fn text_begins_where_the_keys_begin() {
    let mut window = Window::new(AgentStatus::Idle);
    window.keys("hello");
    let shown = window.draw();
    let column = |text: &str| {
        let line = shown.lines().find(|line| line.contains(text)).unwrap();
        line[..line.find(text).unwrap()].chars().count()
    };
    assert_eq!(column("hello"), column("↵ send"));
}

#[test]
fn enter_sends_all_lines_and_a_failure_brings_them_back() {
    let mut window = Window::new(AgentStatus::Idle);
    assert!(
        requests(window.keys("\r")).is_empty(),
        "an empty field sends nothing"
    );
    let typed = window.keys("one");
    assert!(typed.requests.is_empty(), "the text is in the field only");
    window.keys("\n");
    window.keys("\x1b[200~two\nthree\x1b[201~");
    let (_, text) = sent(window.keys("\r"));
    assert_eq!(text, "one\ntwo\nthree");
    let message = |failed| {
        Some(PeekMessage {
            number: 4,
            text: "one\ntwo\nthree".into(),
            failed,
        })
    };
    window.shows(PeekState::Idle, message(false));
    let shown = window.draw();
    assert!(
        shown.contains("one two three") && shown.contains("sending…"),
        "{shown}"
    );
    window.keys("four");
    assert!(
        requests(window.keys("\r")).is_empty(),
        "one after the other"
    );

    // It comes back once, however often the picture is drawn.
    for _ in 0..2 {
        window.shows(PeekState::Idle, message(true));
    }
    let (_, text) = sent(window.keys("\r"));
    assert_eq!(text, "one\ntwo\nthree\nfour");
}

#[test]
fn the_box_of_a_program_that_ended_keeps_the_keys_until_one_closes_it() {
    let mut window = Window::new(AgentStatus::Working);
    window.keys("\t");
    window.shows(PeekState::Ended, None);
    let shown = window.draw();
    assert!(shown.contains("reviewer · ended · from claude"), "{shown}");
    assert!(
        shown.contains("esc close") && !shown.contains("send"),
        "{shown}"
    );
    let typed = window.keys("a text\r");
    assert!(typed.requests.is_empty() && typed.actions.is_empty());
    assert!(window.draw().contains("a text"));
    let closed = requests(window.keys("\x1b"));
    assert!(
        matches!(closed[..], [(_, Method::PopupClose(_))]),
        "{closed:?}"
    );

    // A second Escape was meant for the box as well.
    window.shell.set_pane_surface(surface());
    window.draw();
    assert!(window.keys("\x1b").requests.is_empty());
    assert!(
        !window.keys("x").requests.is_empty(),
        "the pane has the keys"
    );
}

#[test]
fn a_program_that_is_no_agent_takes_keys_but_no_text() {
    let mut window = Window::new(AgentStatus::Idle);
    window.shows(PeekState::NoAgent, None);
    assert!(window.draw().contains("No agent runs here now"));
    let typed = window.keys("rm all\r");
    assert!(typed.requests.is_empty() && typed.actions.is_empty());
    window.keys("\t");
    assert!(!window.keys("x").requests.is_empty());
}

#[test]
fn a_key_that_is_held_down_sends_nothing() {
    let mut window = Window::new(AgentStatus::Idle);
    window.keys("not yet");
    let held = |code| {
        let mut key = crate::input::TerminalKey::new(code, crossterm::event::KeyModifiers::NONE);
        key.kind = crossterm::event::KeyEventKind::Repeat;
        crate::raw_input::RawInputEvent::Key(key)
    };
    use crossterm::event::KeyCode;
    let out = window
        .shell
        .handle_raw_events(vec![held(KeyCode::Enter), held(KeyCode::Esc)]);
    assert!(requests(out).is_empty());
    assert!(window.draw().contains("not yet"));
}

#[test]
fn a_question_is_answered_with_keys_before_text_is_sent() {
    let mut window = Window::new(AgentStatus::Blocked);
    assert!(window.draw().contains("Tab to answer with keys"));
    window.keys("yes");
    assert!(requests(window.keys("\r")).is_empty());
    let shown = window.draw();
    assert!(
        shown.contains("yes") && shown.contains("tab to answer with keys"),
        "{shown}"
    );

    window.keys("\t");
    assert!(
        !window.keys("1").requests.is_empty(),
        "the program gets the key"
    );
    window.child_is(AgentStatus::Working);
    window.keys("\t");
    assert_eq!(sent(window.keys("\r")).1, "yes");
}

#[test]
fn escape_closes_the_box_and_the_text_stays() {
    let mut window = Window::new(AgentStatus::Idle);
    window.keys("later");
    let closed = requests(window.keys("\x1b"));
    assert!(
        matches!(closed[..], [(_, Method::PopupClose(_))]),
        "{closed:?}"
    );
    assert!(window.draw().contains("later"));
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
    window.shows_child("t8", PeekState::Idle, None);
    assert!(is_on(&window), "another one");
    window.shell.set_pane_surface(surface());
    assert!(is_on(&window), "a pane");
    window.shows(PeekState::Idle, None);
    assert!(is_on(&window), "an agent without a pane again");
    // Another popup takes the keys, as always.
    window.shell.set_pane_surface(surface_with_popup());
    window.keys("\x1b");
    window.keys("\x02");
    window.shell.set_pane_surface(surface());
    assert!(!is_on(&window));
}

#[test]
fn an_agent_that_is_not_ended_gets_the_keys_again() {
    let mut window = Window::new(AgentStatus::Idle);
    window.open_menu();
    let end = window.menu().iter().position(|item| item == "End").unwrap();
    window.keys(&"\x1b[B".repeat(end));
    window.keys("\r");
    assert!(window.draw().contains("End reviewer?"));
    window.keys("\x1b");
    window.keys("go on");
    assert!(window.draw().contains("go on"));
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
fn every_text_that_did_not_get_there_comes_back() {
    let failed = |number, text: &str| {
        let text = text.to_owned();
        Some(PeekMessage { number, text, failed: true })
    };
    let mut window = Window::new(AgentStatus::Idle);
    window.shows_child("t8", PeekState::Idle, failed(2, "to the second"));
    assert!(window.draw().contains("to the second"));
    window.shows(PeekState::Idle, failed(1, "to the first"));
    assert!(window.draw().contains("to the first"));
    // Whoever counts them begins again after a restart.
    window.keys("\x15");
    window.boot = "boot-2";
    window.child_is(AgentStatus::Idle);
    window.shows(PeekState::Idle, failed(1, "after a restart"));
    assert!(window.draw().contains("after a restart"));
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
fn the_key_to_paste_works_in_the_field() {
    let mut window = Window::new(AgentStatus::Idle);
    let key = crate::input::TerminalKey::new(
        crossterm::event::KeyCode::Char('v'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    let paste = |window: &mut Window| {
        let mut out = ClientShellInput::default();
        let read = || Some("from elsewhere".to_owned());
        window
            .shell
            .handle_modal_paste_shortcut_with(&key, &mut out, read)
    };
    assert!(paste(&mut window));
    assert!(window.draw().contains("from elsewhere"));
    window.keys("\t");
    assert!(!paste(&mut window), "its program gets the key itself");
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
