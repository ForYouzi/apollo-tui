//! Looking at an agent that another one started, writing to it, and what its menu does.
use super::*;
use crate::api::schema::Method;
use crate::protocol::endpoint::{EndpointSnapshot, SessionFacts, Starter};
use crate::protocol::{ClientShellPeek, PeekMessage, PeekState};

const CHILD: &str = "t7";

struct Window {
    shell: ClientShellState,
    size: (u16, u16),
}

impl Window {
    fn new(status: AgentStatus) -> Self {
        let config = ClientShellConfig::from_config_for(&legacy_shell_config(), true);
        let mut window = Self {
            shell: ClientShellState::new(config),
            size: (120, 36),
        };
        window.child_is(status);
        window.draw();
        window
    }

    fn child_is(&mut self, status: AgentStatus) {
        let mut core = snapshot();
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
        let mut shown = surface_with_popup();
        let popup = shown.popup.as_mut().unwrap();
        popup.terminal_id = CHILD.into();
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
    let title = window.shell.hits.popup.as_ref().unwrap().rect;
    let click = MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Right),
        column: title.x + 4,
        row: title.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    window
        .shell
        .handle_mouse(click, &mut ClientShellInput::default());
    let all = ["Peek", "Rename agent", "Keep as a tab", "Interrupt", "End"];
    assert_eq!(window.menu(), all);
    window.shell.overlay = None;

    window.child_is(AgentStatus::Idle);
    window.draw();
    window
        .shell
        .handle_mouse(click, &mut ClientShellInput::default());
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
