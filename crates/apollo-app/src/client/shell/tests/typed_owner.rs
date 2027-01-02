//! What a person types is for one program. Another one never gets it, nor the rest of its line.

use super::by_space::{asks_elsewhere, bar, by_workspace, click, drag, id, lines, made, release, shop, start};
use super::far_input::{notice, Desk, Text, NOT_SENT};
use super::*;
use crate::api::schema::{Method, PaneTarget, ResponseResult, TabTarget};
use crate::protocol::endpoint::EndpointSnapshot;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Another program in this pane of the first workspace.
fn runs_in(facts: &mut EndpointSnapshot, pane: &str, terminal: &str) {
    let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
    let mut value = serde_json::to_value(&*shared.layout).unwrap();
    for tab in value["workspaces"][0]["tabs"].as_array_mut().unwrap() {
        if let Some(pane) = tab["panes"].get_mut(pane) {
            pane["terminal"] = terminal.into();
        }
    }
    shared.layout = Arc::new(apollo_layout::Layout::read(value).unwrap());
}

/// devbox with this pane in front, as a window sees it that goes there.
fn devbox(pane: &str, revision: u64) -> EndpointSnapshot {
    let mut facts = shop()[1].facts();
    facts.core.revision = revision;
    facts.core.focused_pane_id = Some(pane.into());
    let tab = facts.core.panes.iter().find(|one| one.pane_id == pane).map(|one| one.tab_id.clone());
    facts.core.focused_tab_id = tab;
    facts
}

fn picture(pane: &str, revision: u64) -> PaneSurfaceFrame {
    let mut there = surface();
    (there.boot_id, there.projection_revision, there.surface_revision) = ("boot-core-dev".into(), revision, revision);
    there.panes[0].pane_id = pane.into();
    there
}

/// The first picture of devbox is there, and the change goes on.
fn shows_devbox(shell: &mut ClientShellState, pane: &str) {
    shell.install_endpoint_snapshot(&id(1), 1, devbox(pane, 20), false);
    assert!(shell.activate_endpoint_projection(&id(1)));
    shell.set_pane_surface(picture(pane, 20));
    shell.machine_change(true, true, Instant::now());
}

fn told(shell: &mut ClientShellState) -> String {
    notice(shell).expect("a notice")
}

fn goes_nowhere(shell: &mut ClientShellState, keys: &[u8]) {
    let out = shell.handle_input_bytes(keys);
    assert!(out.requests.is_empty(), "{:?}", out.requests);
}

#[test]
fn a_second_start_gets_nothing_of_what_was_typed_for_the_first() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    shell.start_there(start(1, "w1"), &mut ClientShellInput::default());
    goes_nowhere(&mut shell, b"fix the login");
    shell.start_there(start(1, "w1"), &mut ClientShellInput::default());
    assert!(shell.ahead.is_empty());
    goes_nowhere(&mut shell, b" now\r");
    assert!(shell.ahead.is_empty(), "the rest is not for the second one");
    assert!(told(&mut shell).starts_with(NOT_SENT));

    // The same with two tabs here.
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let tab = || {
        let params = serde_json::from_value(serde_json::json!({"focus": true})).unwrap();
        Method::TabCreate(params)
    };
    shell.push_endpoint_method(tab(), &mut ClientShellInput::default());
    goes_nowhere(&mut shell, b"rm x");
    shell.push_endpoint_method(tab(), &mut ClientShellInput::default());
    assert!(shell.ahead.is_empty());
}

#[test]
fn a_prompt_is_for_the_program_that_the_answer_names() {
    let begins = || {
        let mut shell = by_workspace(&shop());
        lines(&mut shell);
        let mut out = ClientShellInput::default();
        shell.start_there(start(1, "w1"), &mut out);
        goes_nowhere(&mut shell, b"hello\r");
        let place = asks_elsewhere(&out.actions)[0].1.clone();
        // `made` names terminal t99.
        let (_, actions) = shell.elsewhere_answered(&place, Ok(made("w1:t1", "w1:p1")));
        let launch = asks_elsewhere(&actions)[0].1.clone();
        let (_, actions) = shell.elsewhere_answered(&launch, Ok(ResponseResult::Ok {}));
        let [ClientShellAction::ActivateEndpoint { target, .. }] = &actions[..] else { panic!("{actions:?}") };
        assert_eq!(*target, Some(ClientEndpointFocusTarget::Pane("w1:p1".into())), "its tab can have others");
        shell.goes_to_machine(&id(1), target.as_ref(), Instant::now());
        shell
    };
    for (terminal, gets) in [("t99", true), ("t11", false)] {
        let mut shell = begins();
        let mut there = devbox("w1:p1", 20);
        runs_in(&mut there, "w1:p1", terminal);
        shell.install_endpoint_snapshot(&id(1), 1, there, false);
        assert!(shell.activate_endpoint_projection(&id(1)));
        shell.set_pane_surface(picture("w1:p1", 20));
        shell.machine_change(false, true, Instant::now());
        assert_eq!(shell.typed_ahead(Instant::now()).is_some(), gets, "{terminal}");
        assert_eq!(notice(&mut shell).is_none(), gets);
    }
}

/// The program of a place in front is known again in the middle of a line.
#[test]
fn a_line_that_began_in_an_empty_place_does_not_end_in_a_program() {
    let mut desk = Desk::new();
    let with = |shown: bool, revision: u64| {
        let mut facts = shop()[1].facts();
        facts.core.revision = revision;
        let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
        let mut value = serde_json::to_value(&*shared.layout).unwrap();
        if shown {
            value["workspaces"][0]["tabs"][0]["panes"]["w1:p1"]["shown"] =
                serde_json::json!({"core": "core-here", "view": "0000000000000001", "since_ms": 1, "space": "w1"});
        }
        shared.layout = Arc::new(apollo_layout::Layout::read(value).unwrap());
        facts
    };
    desk.shell().install_endpoint_snapshot(&id(1), 1, with(false, 20), false);
    desk.round();
    desk.types("rm -rf ");
    assert!(desk.told().unwrap().starts_with(NOT_SENT));
    desk.shell().install_endpoint_snapshot(&id(1), 1, with(true, 21), false);
    desk.draws("w1:p1");
    desk.types("x\r");
    assert_eq!(desk.there.typed(), []);
    desk.types("ls\r");
    assert_eq!(desk.there.typed().concat_text(), "ls\n");
}

#[test]
fn a_line_that_was_lost_there_does_not_end_here() {
    let mut desk = Desk::new();
    desk.draws("w1:p1");
    desk.connects(super::far_input::Full);
    desk.types("rm x");
    assert!(desk.told().unwrap().starts_with(NOT_SENT));
    // Something else gives the focus to a pane of this computer.
    let mut here = shop()[0].facts();
    here.core.revision = 60;
    here.core.focused_pane_id = Some("w1:p1".into());
    desk.shell().install_endpoint_snapshot(&id(0), 1, here, true);
    let mut tab = picture("w1:p1", 60);
    tab.boot_id = "boot-1".into();
    desk.shell().set_pane_surface(tab);
    assert_eq!(desk.shell().clipboard_image_target(), None, "a picture or a file is a part of it too");
    desk.types("y\r");
    assert_eq!(desk.here.typed(), []);
    desk.types("ls\r");
    assert_eq!(desk.here.typed().concat_text(), "ls\n");
}

/// The person goes on with the line after a command of the window.
#[test]
fn a_command_of_the_window_does_not_end_a_line_that_was_lost() {
    let mut desk = Desk::new();
    desk.draws("w1:p1");
    desk.connects(super::far_input::Full);
    desk.types("rm x");
    assert!(desk.told().unwrap().starts_with(NOT_SENT));
    desk.types("\x02h\x1b[27u");
    assert_eq!(desk.shell().mode, ClientShellMode::Terminal);
    falls_back_here(&mut desk, 60);
    desk.types("y\r");
    assert_eq!(desk.here.typed(), []);
    assert!(desk.shell().ahead.is_empty(), "it does not wait for the next pane either");
}

/// The window was elsewhere in between, and that engine still draws something else.
#[test]
fn an_answer_about_older_places_gives_a_program_no_keys() {
    let mut desk = Desk::new();
    desk.draws("w1:p1");
    falls_back_here(&mut desk, 60);
    desk.round();
    desk.shell().install_endpoint_snapshot(&id(0), 1, mixed_here(61), true);
    let mut tab = picture("w1:p8", 61);
    tab.boot_id = "boot-1".into();
    desk.shell().set_pane_surface(tab);
    desk.round();
    desk.types("ls\r");
    assert_eq!(desk.there.typed(), [], "it did not answer to this yet");
    desk.draws("w1:p1");
    desk.plays();
    assert_eq!(desk.there.typed().concat_text(), "ls\n");
}

/// This computer with the pane of devbox alone in its first tab.
fn mixed_here(revision: u64) -> EndpointSnapshot {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    super::by_space::mixed(&mut shell, &machines, true);
    let mut facts = machines[0].facts();
    let endpoint = &shell.endpoints[0];
    facts.core = (**endpoint.snapshot.as_ref().unwrap()).clone();
    facts.core.revision = revision;
    let layout = endpoint.facts.as_ref().unwrap().shared.as_ref().unwrap().layout.clone();
    facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap().layout = layout;
    facts
}

/// The tab is in front, its far pane is not drawn yet, and then that one ends.
#[test]
fn what_is_typed_before_a_far_pane_is_drawn_is_for_that_one_only() {
    let mut desk = Desk::new();
    falls_back_here(&mut desk, 60);
    let to = Method::TabFocus(TabTarget { tab_id: "w1:t1".into() });
    desk.shell().snapshot.as_mut().unwrap().focused_tab_id = Some("w1:t2".into());
    desk.shell().push_endpoint_method(to, &mut ClientShellInput::default());
    desk.shell().install_endpoint_snapshot(&id(0), 1, mixed_here(61), true);
    let mut tab = picture("w1:p8", 61);
    tab.boot_id = "boot-1".into();
    desk.shell().set_pane_surface(tab);
    desk.types("yes\r");
    assert!(!desk.shell().ahead.is_empty());
    falls_back_here(&mut desk, 62);
    assert!(desk.shell().typed_ahead(Instant::now()).is_none(), "the next pane is another program");
    assert!(desk.shell().ahead.is_empty());
    assert!(desk.told().unwrap().starts_with(NOT_SENT));
}

/// The focus goes to a pane of this computer, and no person did that.
fn falls_back_here(desk: &mut Desk, revision: u64) {
    let mut here = shop()[0].facts();
    here.core.revision = revision;
    here.core.focused_pane_id = Some("w1:p1".into());
    desk.shell().install_endpoint_snapshot(&id(0), 1, here, true);
    let mut tab = picture("w1:p1", revision);
    tab.boot_id = "boot-1".into();
    desk.shell().set_pane_surface(tab);
}

#[test]
fn of_a_second_line_that_is_refused_no_part_arrives_elsewhere_either() {
    let mut desk = Desk::new();
    desk.draws("w1:p1");
    desk.endpoints.disconnect(&id(1));
    desk.shell().set_endpoint_status(&id(1), ClientEndpointStatus::Reconnecting);
    desk.types("one\r");
    assert!(desk.told().unwrap().starts_with(NOT_SENT));
    desk.types("rm -rf ");
    assert_eq!(desk.told(), None, "a person knows it");
    falls_back_here(&mut desk, 60);
    desk.types("x\r");
    assert_eq!(desk.here.typed(), []);
    desk.types("ls\r");
    assert_eq!(desk.here.typed().concat_text(), "ls\n");
}

/// The process for a machine keeps what is typed while its line is lost, and then it ends.
#[test]
fn a_line_that_was_kept_and_then_lost_does_not_end_elsewhere() {
    let mut desk = Desk::new();
    desk.draws("w1:p1");
    let mut lost = shop()[1].facts();
    lost.core.revision = 40;
    let facts = lost.session_facts.as_mut().unwrap();
    facts.line_lost = true;
    let known = desk.shell().endpoints[1].facts.as_ref().unwrap().shared.clone();
    facts.shared = known;
    desk.shell().install_endpoint_snapshot(&id(1), 1, lost, false);
    desk.types("rm -rf ");
    assert_eq!(desk.there.typed().concat_text(), "rm -rf ", "its process has it");
    desk.shell().set_endpoint_status(&id(1), ClientEndpointStatus::Reconnecting);
    assert!(desk.told().unwrap().starts_with(NOT_SENT));
    falls_back_here(&mut desk, 60);
    desk.types("x\r");
    assert_eq!(desk.here.typed(), []);
    desk.types("ls\r");
    assert_eq!(desk.here.typed().concat_text(), "ls\n");
}

/// The start is slow, and a command with a popup begins after it.
#[test]
fn what_is_typed_for_a_popup_is_not_for_an_older_start() {
    let mut shell = by_workspace(&shop());
    in_front(&mut shell, "w1:t1", "w1:p1", 30);
    let mut out = ClientShellInput::default();
    shell.start_there(start(1, "w1"), &mut out);
    let mut core = shop()[0].facts();
    core.core.revision = 31;
    core.core.commands.push(crate::protocol::ClientShellCommand {
        command_id: "cmd_popup".into(),
        binding_label: "prefix+t".into(),
        binding_labels: vec!["prefix+t".into()],
        action: crate::protocol::ClientShellCommandAction::Popup,
        description: None,
    });
    shell.install_endpoint_snapshot(&id(0), 1, core, true);
    let binding = crate::config::CustomCommandKeybind {
        bindings: crate::config::ActionKeybinds::prefix("t"),
        label: "prefix+t".into(),
        command: "pick".into(),
        action: crate::config::CustomCommandAction::Popup,
        description: None,
        width: None,
        height: None,
    };
    shell.record_binding(crate::input::KeybindMatch::Command(binding), &mut ClientShellInput::default());
    assert!(shell.popup_pending);
    goes_nowhere(&mut shell, b"secret\r");
    let place = asks_elsewhere(&out.actions)[0].1.clone();
    let (_, actions) = shell.elsewhere_answered(&place, Ok(made("w1:t9", "w1:p9")));
    let launch = asks_elsewhere(&actions)[0].1.clone();
    let (_, actions) = shell.elsewhere_answered(&launch, Ok(ResponseResult::Ok {}));
    assert!(actions.is_empty(), "the window stays: {actions:?}");
    let mut shown = surface_with_popup();
    (shown.boot_id, shown.projection_revision, shown.surface_revision) = ("boot-1".into(), 31, 31);
    shown.panes[0].pane_id = "w1:p1".into();
    shell.set_pane_surface(shown);
    let keys = shell.typed_ahead(Instant::now()).expect("the popup is there");
    let out = shell.handle_raw_events(keys);
    let all = out.requests.iter().all(|request| matches!(request, ClientMessage::ClientShellPopupInput { .. }));
    assert!(all && !out.requests.is_empty(), "{:?}", out.requests);
}

#[test]
fn keys_wait_until_the_engine_there_has_their_pane() {
    let mut desk = Desk::new();
    desk.round();
    desk.types("ls\r");
    assert_eq!(desk.there.typed(), [], "only asked");
    desk.draws("w1:p1");
    desk.plays();
    assert_eq!(desk.there.typed().concat_text(), "ls\n");
    assert_eq!(desk.told(), None);

    // It never says so.
    let mut desk = Desk::new();
    desk.round();
    desk.types("rm x");
    let late = Instant::now() + Duration::from_secs(2);
    assert!(desk.shell().typed_ahead(late).is_none());
    assert!(desk.told().unwrap().starts_with(NOT_SENT));
}

#[test]
fn a_click_and_its_keys_are_not_for_another_program_in_that_pane() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    shell.goes_to_machine(&id(1), None, Instant::now());
    shows_devbox(&mut shell, "w1:p1");
    lines(&mut shell);
    let pane = shell.hits.panes[0].inner_rect;
    click(&mut shell, (pane.x + 1, pane.y + 1));
    release(&mut shell, (pane.x + 1, pane.y + 1));
    goes_nowhere(&mut shell, b"yes\r");
    assert!(!shell.ahead.is_empty());
    let mut there = devbox("w1:p1", 21);
    runs_in(&mut there, "w1:p1", "t77");
    shell.install_endpoint_snapshot(&id(1), 1, there, true);
    shell.set_pane_surface(picture("w1:p1", 21));
    lines(&mut shell);
    shell.machine_change(false, true, Instant::now());
    assert!(shell.typed_ahead(Instant::now()).is_none());
    assert!(told(&mut shell).starts_with(NOT_SENT));
}

/// The first picture is there, and the change is not over yet.
#[test]
fn a_shortcut_that_closes_a_pane_is_only_for_the_one_that_had_the_focus() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    shell.goes_to_machine(&id(1), None, Instant::now());
    shows_devbox(&mut shell, "w1:p1");
    shell.handle_input_bytes(b"\x02x");
    assert!(!shell.ahead.is_empty());
    shell.install_endpoint_snapshot(&id(1), 1, devbox("w1:p2", 21), true);
    shell.set_pane_surface(picture("w1:p2", 21));
    shell.machine_change(false, true, Instant::now());
    assert!(shell.typed_ahead(Instant::now()).is_none(), "the next pane is another program");
    assert!(told(&mut shell).starts_with(NOT_SENT));
}

/// Most commands go on while only the focus moves. One that closes something waits for it.
#[test]
fn a_close_right_after_a_step_is_for_where_the_step_leads() {
    let mut shell = by_workspace(&shop());
    in_front(&mut shell, "w1:t1", "w1:p1", 30);
    let to = Method::TabFocus(TabTarget { tab_id: "w1:t2".into() });
    shell.push_endpoint_method(to, &mut ClientShellInput::default());
    let out = shell.handle_input_bytes(b"\x02x");
    assert!(out.actions.is_empty() && shell.overlay.is_none(), "{:?}", out.actions);
    assert_eq!(shell.mode, ClientShellMode::Prefix, "the prefix itself acts at once");
    assert!(!shell.ahead.is_empty());
}

#[test]
fn what_is_typed_for_a_helper_waits_for_its_card() {
    let mut window = super::peek::Window::new(crate::api::schema::AgentStatus::Working);
    let shell = &mut window.shell;
    let mut plain = surface();
    plain.boot_id = "boot-1".into();
    shell.set_pane_surface(plain);
    assert!(shell.peeked().is_none());
    let to = Method::PaneFocus(PaneTarget { pane_id: super::peek::CHILD.into() });
    shell.push_endpoint_method(to, &mut ClientShellInput::default());
    goes_nowhere(shell, b"go on\r");
    assert!(shell.typed_ahead(Instant::now()).is_none());
    window.shows(crate::protocol::PeekState::Idle);
    let keys = window.shell.typed_ahead(Instant::now()).expect("its card is there");
    assert_eq!(keys.len(), 6);
    let out = window.shell.handle_raw_events(keys);
    let all = out.requests.iter().all(|request| matches!(request, ClientMessage::ClientShellPopupInput { .. }));
    assert!(all && !out.requests.is_empty(), "{:?}", out.requests);
}

/// Notes what the log would get.
#[derive(Clone, Default)]
struct Log(Arc<std::sync::Mutex<String>>);

impl tracing::field::Visit for Log {
    fn record_debug(&mut self, _: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.lock().unwrap().push_str(&format!("{value:?}\n"));
    }
}

impl tracing::Subscriber for Log {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn the_log_says_how_many_keys_were_dropped_and_nothing_of_what_a_machine_said() {
    let log = Log::default();
    tracing::subscriber::with_default(log.clone(), || {
        let mut shell = by_workspace(&shop());
        lines(&mut shell);
        let mut out = ClientShellInput::default();
        shell.start_there(start(1, "w1"), &mut out);
        goes_nowhere(&mut shell, b"hello");
        let place = asks_elsewhere(&out.actions)[0].1.clone();
        let message = "There is no folder /home/me/secret-client".to_owned();
        let code = Some("folder_not_found".to_owned());
        shell.elsewhere_answered(&place, Err(ClientShellEndpointError { code, message }));
        shell.typed_ahead(Instant::now());
    });
    let log = log.0.lock().unwrap();
    assert!(log.contains("dropped 5 early keys"), "{log}");
    assert!(!log.contains("secret"), "{log}");
}

/// What a tab that is dragged over another one brings to the front.
fn hovers(shell: &mut ClientShellState) -> ClientShellInput {
    bar(shell);
    let (from, over) = (shell.hits.tabs[0].0, shell.hits.tabs[1].0);
    click(shell, (from.x + 2, from.y));
    drag(shell, (from.x + 2, from.y + 6));
    drag(shell, (over.x + 2, over.y));
    shell.tick_selection_autoscroll(Instant::now() + Duration::from_millis(600))
}

fn in_front(shell: &mut ClientShellState, tab: &str, pane: &str, revision: u64) {
    let mut here = shop()[0].facts();
    here.core.revision = revision;
    (here.core.focused_tab_id, here.core.focused_pane_id) = (Some(tab.into()), Some(pane.into()));
    shell.install_endpoint_snapshot(&id(0), 1, here, true);
    let mut shown = picture(pane, revision);
    shown.boot_id = "boot-1".into();
    shell.set_pane_surface(shown);
    shell.machine_change(false, true, Instant::now());
    shell.typed_ahead(Instant::now() + Duration::from_secs(2));
    bar(shell);
}

fn goes_to(out: &ClientShellInput, pane: &str) -> bool {
    out.actions.iter().any(|action| match action {
        ClientShellAction::ActivateEndpoint { target, .. } => {
            *target == Some(ClientEndpointFocusTarget::Pane(pane.into()))
        }
        _ => false,
    })
}

#[test]
fn a_tab_that_only_hovers_changes_nothing() {
    // Something starts: the hover does not end the wait for it.
    let mut shell = by_workspace(&shop());
    in_front(&mut shell, "w1:t1", "w1:p1", 30);
    let params = serde_json::from_value(serde_json::json!({"focus": true})).unwrap();
    shell.push_endpoint_method(Method::TabCreate(params), &mut ClientShellInput::default());
    goes_nowhere(&mut shell, b"hello");
    assert!(hovers(&mut shell).actions.is_empty());
    assert!(!shell.ahead.is_empty());

    // Each end that is no drop on a pane goes back to the pane from before.
    let last = Some("w1:p7".to_owned());
    for end in ["\x1b[27u", "x", "beside"] {
        let mut shell = by_workspace(&shop());
        in_front(&mut shell, "w1:t1", "w1:p1", 30);
        shell.previous_pane_id.clone_from(&last);
        let moved_at = shell.moved_at;
        assert_eq!(hovers(&mut shell).actions.len(), 1, "the other tab is shown");
        in_front(&mut shell, "w1:t2", "w1:p2", 31);
        let out = match end {
            "beside" => release(&mut shell, (1, 49)),
            key => shell.handle_input_bytes(key.as_bytes()),
        };
        assert!(out.requests.is_empty(), "{end:?}");
        assert!(goes_to(&out, "w1:p1"), "{end:?}: {:?}", out.actions);
        assert_eq!(notice(&mut shell).is_some(), end == "x", "{end:?}");
        in_front(&mut shell, "w1:t1", "w1:p1", 32);
        assert_eq!((&shell.previous_pane_id, shell.moved_at), (&last, moved_at), "{end:?}");
    }
}

/// The drag goes on while the window shows the other machine.
#[test]
fn a_drag_over_a_tab_of_another_machine_comes_back_too() {
    let mut shell = by_workspace(&shop());
    in_front(&mut shell, "w1:t1", "w1:p1", 30);
    let last = Some("w1:p7".to_owned());
    shell.previous_pane_id.clone_from(&last);
    let (from, (over, ..)) = (shell.hits.tabs[0].0, shell.hits.far_tabs[0].clone());
    click(&mut shell, (from.x + 2, from.y));
    drag(&mut shell, (from.x + 2, from.y + 6));
    drag(&mut shell, (over.x + 2, over.y));
    let out = shell.tick_selection_autoscroll(Instant::now() + Duration::from_millis(600));
    let [ClientShellAction::ActivateEndpoint { endpoint_id, target, .. }] = &out.actions[..] else { panic!() };
    assert_eq!(*endpoint_id, id(1));
    shell.goes_to_machine(&id(1), target.as_ref(), Instant::now());
    shows_devbox(&mut shell, "w1:p1");
    shell.machine_change(false, true, Instant::now());
    assert!(shell.drags_a_program());
    let out = shell.handle_input_bytes(b"\x1b[27u");
    let goes_home = out.actions.iter().any(|action| {
        matches!(action, ClientShellAction::ActivateEndpoint { endpoint_id, .. } if *endpoint_id == id(0))
    });
    assert!(goes_home && goes_to(&out, "w1:p1"), "{:?}", out.actions);
    shell.goes_to_machine(&id(0), None, Instant::now());
    assert!(shell.activate_endpoint_projection(&id(0)));
    assert_eq!(shell.previous_pane_id, last, "the last pane is still that one");
}

#[test]
fn what_is_typed_before_the_hover_is_drawn_goes_nowhere() {
    let mut shell = by_workspace(&shop());
    in_front(&mut shell, "w1:t1", "w1:p1", 30);
    hovers(&mut shell);
    goes_nowhere(&mut shell, b"rm x\r");
    assert!(shell.ahead.is_empty() && !shell.drags_a_program());
    assert!(told(&mut shell).starts_with(NOT_SENT));
}

#[test]
fn a_tab_that_is_not_drawn_after_a_second_gets_nothing() {
    let mut shell = by_workspace(&shop());
    in_front(&mut shell, "w1:t1", "w1:p1", 30);
    let mut out = ClientShellInput::default();
    shell.push_endpoint_method(Method::TabFocus(TabTarget { tab_id: "w1:t2".into() }), &mut out);
    goes_nowhere(&mut shell, b"rm x");
    let [ClientShellAction::Endpoint { request, .. }] = &out.actions[..] else { panic!() };
    shell.handle_endpoint_result("boot-1", &request.id, Ok(ResponseResult::Ok {}));
    let mut here = shop()[0].facts();
    here.core.revision = 31;
    (here.core.focused_tab_id, here.core.focused_pane_id) = (Some("w1:t2".into()), Some("w1:p2".into()));
    shell.install_endpoint_snapshot(&id(0), 1, here, true);
    let late = Instant::now() + Duration::from_secs(2);
    assert!(shell.typed_ahead(late).is_none(), "its picture never came");
    assert!(shell.ahead.is_empty());
    assert!(told(&mut shell).starts_with(NOT_SENT));
}
