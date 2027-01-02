//! What a person types before the pane is there that it is for.
use std::time::{Duration, Instant};

use super::*;
use crate::api::schema::{Method, ResponseResult};

const ANY: &str = "[keys]\nnew_tab = \"ctrl+t\"\nsplit_vertical = \"ctrl+g\"\nnew_workspace = \"ctrl+n\"\n\
                   close_pane = \"ctrl+x\"\nlast_pane = \"ctrl+l\"\n[ui]\nprompt_new_tab_name = false\nconfirm_close = false\n";

/// Longer than keys wait.
const LONG: Duration = Duration::from_secs(11);

/// What went out: a request by its name, or what a pane gets.
#[derive(Debug, PartialEq)]
enum Out {
    Asks(&'static str),
    Types(String, String),
}

struct Window {
    shell: ClientShellState,
    /// The last request.
    request: String,
    made: u32,
}

impl Window {
    fn new() -> Self {
        let config = ClientShellConfig::from_config(&legacy_shell_config_with(ANY));
        let mut shell = ClientShellState::new(config);
        shell.set_snapshot(Box::new(snapshot()));
        shell.set_pane_surface(surface());
        Self {
            shell,
            request: String::new(),
            made: 1,
        }
    }

    fn out(&mut self, out: ClientShellInput) -> Vec<Out> {
        let mut all = Vec::new();
        for action in out.actions {
            if let ClientShellAction::Endpoint { request, .. } = action {
                self.request.clone_from(&request.id);
                all.push(Out::Asks(crate::api::api_method_name(&request.method)));
            }
        }
        for request in out.requests {
            if let ClientMessage::ClientShellPaneInput { pane_id, events } = request {
                let keys = events.iter().map(|event| match event {
                    ClientPaneInputEvent::Paste(text) => format!("<{text}>"),
                    ClientPaneInputEvent::TextCommit(text) => text.clone(),
                    ClientPaneInputEvent::Key { code, .. } => match code {
                        crate::protocol::ClientKeyCode::Char(key) => key.to_string(),
                        crate::protocol::ClientKeyCode::Enter => "\n".into(),
                        other => format!("{other:?}"),
                    },
                    other => format!("{other:?}"),
                });
                all.push(Out::Types(pane_id, keys.collect()));
            }
        }
        all
    }

    fn keys(&mut self, keys: &str) -> Vec<Out> {
        let out = self.shell.handle_input_bytes(keys.as_bytes());
        self.out(out)
    }

    /// What is played after so much time.
    fn later(&mut self, time: Duration) -> Vec<Out> {
        match self.shell.typed_ahead(Instant::now() + time) {
            Some(keys) => {
                let out = self.shell.handle_raw_events(keys);
                self.out(out)
            }
            None => Vec::new(),
        }
    }

    fn now(&mut self) -> Vec<Out> {
        self.later(Duration::ZERO)
    }

    fn answers(&mut self, answer: Result<ResponseResult, ClientShellEndpointError>) {
        let request = self.request.clone();
        self.shell.handle_endpoint_result("boot-1", &request, answer);
    }

    /// The server has made a tab with this pane.
    fn makes(&mut self) -> String {
        self.made += 1;
        let ResponseResult::PaneInfo { mut pane } = pane_scroll_result(0, 0, 1) else {
            panic!("a pane");
        };
        pane.pane_id = format!("pane_{}", self.made);
        let id = pane.pane_id.clone();
        self.answers(Ok(ResponseResult::PaneInfo { pane }));
        id
    }

    fn in_front(&mut self, pane: &str) {
        let mut now = snapshot();
        now.revision = 10 + u64::from(self.made);
        let mut new = now.panes[0].clone();
        new.pane_id = pane.into();
        now.panes.push(new);
        now.focused_pane_id = Some(pane.into());
        self.shell.set_snapshot(Box::new(now));
        let mut surface = surface();
        surface.panes[0].pane_id = pane.into();
        surface.projection_revision = 10 + u64::from(self.made);
        self.shell.set_pane_surface(surface);
    }
}

fn types(pane: &str, text: &str) -> Out {
    Out::Types(pane.into(), text.into())
}

#[test]
fn keys_after_an_opening_key_wait_for_the_new_pane_and_act_in_order() {
    for (key, asks) in [("\x14", "tab.create"), ("\x07", "pane.split"), ("\x0ework\r", "workspace.create")] {
        let mut window = Window::new();
        // Also when they come at once.
        assert_eq!(window.keys(&format!("a{key}l")), [Out::Asks(asks), types("pane_1", "a")]);
        assert_eq!(window.keys("s\r"), []);
        assert_eq!(window.keys("\x1b[200~more\x1b[201~"), []);
        assert_eq!(window.keys("\x18"), [], "Apollo's own keys wait too");
        assert_eq!(window.now(), []);
        let pane = window.makes();
        assert_eq!(window.now(), [], "it is not in front yet");
        window.in_front(&pane);
        assert_eq!(window.now(), [Out::Asks("pane.close"), types(&pane, "ls\n<more>")]);
        assert_eq!(window.keys("x"), [types(&pane, "x")]);
    }
}

#[test]
fn a_key_that_opens_the_next_one_lets_the_rest_wait_again() {
    let mut window = Window::new();
    assert_eq!(window.keys("\x14one\x14two"), [Out::Asks("tab.create")]);
    let first = window.makes();
    window.in_front(&first);
    assert_eq!(window.now(), [Out::Asks("tab.create"), types(&first, "one")]);
    let second = window.makes();
    window.in_front(&second);
    assert_eq!(window.now(), [types(&second, "two")]);
}

#[test]
fn keys_for_a_pane_that_does_not_start_are_dropped_with_the_rest_of_their_line() {
    let mut window = Window::new();
    window.keys("\x14rm -rf ");
    window.answers(Err(ClientShellEndpointError {
        code: Some("layout_not_changed".into()),
        message: "no".into(),
    }));
    assert_eq!(window.now(), []);
    // The old pane gets no half of it, and no Enter alone.
    assert_eq!(window.keys("x\r"), []);
    assert_eq!(window.keys("ls\r"), [types("pane_1", "ls\n")]);

    // It ended at once, so it never comes to the front.
    let mut window = Window::new();
    window.keys("\x14ls\r");
    window.makes();
    assert_eq!(window.later(Duration::from_millis(500)), []);
    assert_eq!(window.later(Duration::from_secs(2)), []);
    assert_eq!(window.keys("ok"), [types("pane_1", "ok")]);
}

#[test]
fn who_goes_elsewhere_drops_the_old_keys_and_types_there_whole() {
    let mut window = Window::new();
    window.keys("\x14half");
    let opened = window.request.clone();
    // A click on another pane, say.
    let target = ClientEndpointFocusTarget::Pane("pane_5".into());
    let actions = window.shell.focus_endpoint_target(target, None);
    let click = ClientShellInput {
        actions,
        ..Default::default()
    };
    assert_eq!(window.out(click), [Out::Asks("pane.focus")]);
    let clicked = std::mem::replace(&mut window.request, opened);
    assert_eq!(window.keys("er\r"), [], "the rest of the old line is not for the new pane either");
    assert!(window.shell.ahead.is_empty());
    assert_eq!(window.keys("ls\r"), [], "not for the old one");
    let new = window.makes();
    window.in_front(&new);
    assert_eq!(window.now(), [], "nor for the new one");
    window.request = clicked;
    window.answers(Ok(ResponseResult::Ok {}));
    window.in_front("pane_5");
    assert_eq!(window.now(), [types("pane_5", "ls\n")]);

    // Also when the first half was dropped before.
    let mut window = Window::new();
    window.keys("\x14half");
    window.answers(Err(ClientShellEndpointError {
        code: Some("layout_not_changed".into()),
        message: "no".into(),
    }));
    let target = ClientEndpointFocusTarget::Pane("pane_1".into());
    window.shell.focus_endpoint_target(target, None);
    assert_eq!(window.keys("er\r"), []);
    assert_eq!(window.keys("ls\r"), [types("pane_1", "ls\n")]);
}

#[test]
fn the_enter_of_a_line_that_was_dropped_runs_nothing_where_the_person_went() {
    let mut window = Window::new();
    window.keys("\x14rm x");
    let target = ClientEndpointFocusTarget::Pane("pane_1".into());
    window.shell.focus_endpoint_target(target, None);
    window.answers(Ok(ResponseResult::Ok {}));
    assert_eq!(window.now(), []);
    let told = window.shell.visible_endpoint_notice.take().unwrap();
    assert_eq!((told.title.as_str(), told.body.as_str()), ("Your keys were not sent", "You went elsewhere."));
    window.shell.ahead = Default::default();

    let mut window = Window::new();
    window.keys("\x14rm x");
    window.answers(Err(ClientShellEndpointError { code: None, message: "no".into() }));
    let target = ClientEndpointFocusTarget::Pane("pane_1".into());
    window.shell.focus_endpoint_target(target, None);
    assert_eq!(window.keys("y\r"), [], "the rest of it runs nothing");
    assert_eq!(window.keys("\r"), [types("pane_1", "\n")], "the next one is meant so");
}

#[test]
fn keys_wait_ten_seconds_at_most_and_then_none_of_them_goes_in() {
    let mut window = Window::new();
    window.keys("\x14ls");
    assert_eq!(window.later(Duration::from_secs(9)), []);
    assert_eq!(window.later(Duration::from_secs(10)), []);
    // From now on keys do what they always do.
    window.shell.pauses();
    assert_eq!(window.keys("ok"), [types("pane_1", "ok")]);
    let pane = window.makes();
    window.in_front(&pane);
    assert_eq!(window.now(), []);
    // The next one waits again.
    assert_eq!(window.keys("\x14now"), [Out::Asks("tab.create")]);
    let pane = window.makes();
    window.in_front(&pane);
    assert_eq!(window.now(), [types(&pane, "now")]);
}

#[test]
fn a_dialog_keeps_its_own_keys() {
    let mut window = Window::new();
    window.keys("\x14ls\r");
    window.shell.overlay = Some(ClientShellOverlay::Onboarding);
    window.keys("\x1b[B");
    let pane = window.makes();
    window.in_front(&pane);
    assert_eq!(window.now(), [], "what waited is not for the dialog");
    window.shell.overlay = None;
    assert_eq!(window.now(), [types(&pane, "ls\n")]);
}

#[test]
fn a_window_that_starts_keeps_the_keys_until_its_first_picture() {
    let config = ClientShellConfig::from_config(&legacy_shell_config_with(ANY));
    let mut window = Window::new();
    window.shell = ClientShellState::new(config);
    window.shell.expects_picture(Instant::now());
    assert_eq!(window.keys("ls\r\x14"), []);
    // What the terminal answers doesn't wait.
    window.keys("\x1b]11;rgb:1111/2222/3333\x1b\\");
    assert!(window.shell.host_theme.background.is_some());
    window.in_front("pane_1");
    assert_eq!(window.now(), [Out::Asks("tab.create"), types("pane_1", "ls\n")]);
}

#[test]
fn a_script_that_opens_a_tab_holds_nothing() {
    let mut window = Window::new();
    window.in_front("pane_9");
    assert_eq!(window.keys("ls"), [types("pane_9", "ls")]);
}

/// Only the shape of the request matters here.
#[test]
fn an_agent_gets_the_keys_only_when_it_was_started() {
    let mut window = Window::new();
    let mut out = ClientShellInput::default();
    let tab = Method::TabCreate(crate::api::schema::TabCreateParams {
        workspace_id: None,
        cwd: None,
        focus: true,
        label: None,
        env: Default::default(),
    });
    let kind = PendingEndpointKind::PlaceForAgent { kind: "claude" };
    window.shell.push_endpoint_method_with_kind(tab, kind, &mut out);
    window.out(out);
    assert_eq!(window.keys("hello\r"), []);
    let ResponseResult::PaneInfo { mut pane } = pane_scroll_result(0, 0, 1) else {
        panic!("a pane");
    };
    pane.pane_id = "pane_7".into();
    let tab = serde_json::json!({
        "tab_id": "tab_2", "workspace_id": "ws_1", "number": 2, "label": "2",
        "focused": true, "pane_count": 1, "agent_status": "unknown",
    });
    let made = ResponseResult::TabCreated {
        tab: serde_json::from_value(tab).unwrap(),
        root_pane: pane,
    };
    let request = window.request.clone();
    let (_, actions) = window.shell.handle_endpoint_result("boot-1", &request, Ok(made));
    let next = ClientShellInput {
        actions,
        ..Default::default()
    };
    assert_eq!(window.out(next), [Out::Asks("agent.launch")]);
    window.in_front("pane_7");
    assert_eq!(window.now(), [], "its shell would run it");
    window.answers(Ok(ResponseResult::Ok {}));
    assert_eq!(window.now(), [types("pane_7", "hello\n")]);
}

#[test]
fn a_window_that_never_gets_a_picture_can_be_left() {
    let config = ClientShellConfig::from_config(&legacy_shell_config_with(ANY));
    let mut shell = ClientShellState::new(config);
    let start = Instant::now().checked_sub(LONG).unwrap();
    shell.expects_picture(start);
    // The first keys in all that time, before any timer.
    let mut out = shell.handle_input_bytes(b"\x02");
    out.detach |= shell.handle_input_bytes(b"q").detach;
    assert!(out.detach, "the prefix is gone");
}

#[test]
fn escape_still_leaves_control_mode_when_nothing_starts() {
    let denied = || {
        Err(ClientShellEndpointError {
            code: Some("denied".into()),
            message: "no".into(),
        })
    };
    let mut window = Window::new();
    assert_eq!(window.keys("\x07"), [Out::Asks("pane.split")]);
    window.shell.mode = ClientShellMode::Prefix;
    assert_eq!(window.keys("\x1b"), []);
    assert_eq!(window.keys("half "), []);
    assert_eq!(window.shell.mode, ClientShellMode::Prefix);
    window.answers(denied());
    assert_eq!(window.now(), []);
    assert_eq!(window.shell.mode, ClientShellMode::Terminal);
    // No command, and no half line either.
    assert_eq!(window.keys("x\r"), []);
    assert_eq!(window.keys("ls"), [types("pane_1", "ls")]);

    // Without it the next key is a command as before.
    window.keys("\x07");
    window.shell.mode = ClientShellMode::Prefix;
    window.keys("7");
    window.answers(denied());
    assert_eq!(window.now(), []);
    window.keys("\x1b");
    assert_eq!(window.shell.mode, ClientShellMode::Terminal);
}

#[test]
fn a_key_that_is_still_down_opens_nothing_more_and_types_nothing() {
    let mut window = Window::new();
    window.keys("\x14");
    let key = crate::input::TerminalKey::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
    let repeat = key.with_kind(crossterm::event::KeyEventKind::Repeat);
    let out = window.shell.handle_raw_events(vec![RawInputEvent::Key(repeat)]);
    assert_eq!(window.out(out), []);
    assert_eq!(window.keys("ls"), []);
    let pane = window.makes();
    window.in_front(&pane);
    assert_eq!(window.now(), [types(&pane, "ls")]);
}
