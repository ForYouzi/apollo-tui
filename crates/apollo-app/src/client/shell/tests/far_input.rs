//! Keys, paste and clicks go to the program that the person sees as chosen, or nowhere.

use super::by_space::{
    apart, asks_elsewhere, bar, by_workspace, click, cut, id, lines, made, mixed, release, shop, start,
};
use super::*;
use crate::api::schema::{Method, PaneTarget, ResponseResult};
use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry, EndpointTransport};
use crate::client::{shell_runtime, ClientState};
use crate::protocol::endpoint::{EndpointSurfacePlaced, EndpointSurfacePlaces, SURFACE_PLACES_CAPABILITY, SURFACE_PLACES_KIND};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub(super) const NOT_SENT: &str = "Your keys were not sent";

#[derive(Clone, Default)]
pub(super) struct Wire(Arc<Mutex<Vec<ClientMessage>>>);

impl EndpointTransport for Wire {
    fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
        self.0.lock().unwrap().push(message.clone());
        Ok(())
    }
}

/// A line on which nothing leaves.
pub(super) struct Full;

impl EndpointTransport for Full {
    fn send(&mut self, _: &ClientMessage) -> std::io::Result<()> {
        Err(std::io::ErrorKind::ConnectionAborted.into())
    }
}

impl Wire {
    pub(super) fn took(&self) -> Vec<ClientMessage> {
        std::mem::take(&mut self.0.lock().unwrap())
    }

    /// What its programs got, by their panes.
    pub(super) fn typed(&self) -> Vec<(String, String)> {
        let text = |event: &ClientPaneInputEvent| match event {
            ClientPaneInputEvent::Key { code: crate::protocol::ClientKeyCode::Char(key), .. } => key.to_string(),
            ClientPaneInputEvent::Key { code: crate::protocol::ClientKeyCode::Enter, .. } => "\n".into(),
            ClientPaneInputEvent::Paste(text) => format!("<{text}>"),
            other => format!("{other:?}"),
        };
        let input = |message| match message {
            ClientMessage::ClientShellPaneInput { pane_id, events } => {
                Some((pane_id, events.iter().map(text).collect()))
            }
            ClientMessage::DroppedFiles { text, .. } => Some(("files".into(), text)),
            _ => None,
        };
        self.took().into_iter().filter_map(input).collect()
    }

    /// The places that it was asked for last.
    pub(super) fn places(&self) -> Option<EndpointSurfacePlaces> {
        self.0.lock().unwrap().iter().rev().find_map(|message| match message {
            ClientMessage::EndpointControl { kind, data } if kind == SURFACE_PLACES_KIND => {
                serde_json::from_str(data).ok()
            }
            _ => None,
        })
    }
}

/// The main loop around a window with this computer in front and a line to devbox.
pub(super) struct Desk {
    pub(super) state: ClientState,
    pub(super) endpoints: EndpointRegistry,
    pub(super) here: Wire,
    pub(super) there: Wire,
    /// The places that devbox was asked for last.
    asked: Option<EndpointSurfacePlaces>,
}

impl Desk {
    /// `Orders API` of devbox is alone in the tab in front, and has the focus.
    pub(super) fn new() -> Self {
        let machines = shop();
        let mut shell = by_workspace(&machines);
        mixed(&mut shell, &machines, true);
        let mut tab = surface();
        tab.panes[0].pane_id = "w1:p8".into();
        tab.projection_revision = shell.snapshot.as_ref().unwrap().revision;
        shell.set_pane_surface(tab);
        let mut state = ClientState::test_new();
        state.reported_size = (120, 50);
        state.shell = Some(shell);
        let (here, there) = (Wire::default(), Wire::default());
        let mut endpoints = EndpointRegistry::empty();
        endpoints.insert(id(0), here.clone(), 1, EndpointNegotiation::default(), true);
        assert!(endpoints.set_active(&id(0)));
        endpoints.unfreeze_input();
        let mut desk = Self { state, endpoints, here, there, asked: None };
        desk.connects(desk.there.clone());
        desk
    }

    pub(super) fn shell(&mut self) -> &mut ClientShellState {
        self.state.shell.as_mut().unwrap()
    }

    pub(super) fn connects(&mut self, line: impl EndpointTransport + 'static) {
        let can = EndpointNegotiation::new(Vec::new(), vec![SURFACE_PLACES_CAPABILITY.into()]);
        self.endpoints.insert(id(1), line, 1, can, false);
    }

    /// The main loop comes round.
    pub(super) fn round(&mut self) {
        let off = std::sync::atomic::AtomicBool::new(false);
        shell_runtime::sync_far_panes(&mut self.state, &mut self.endpoints, false, &off, &off).unwrap();
        self.asked = self.there.places().or(self.asked.take());
    }

    pub(super) fn types(&mut self, text: &str) {
        let outcome = self.shell().handle_input_bytes(text.as_bytes());
        self.finish(outcome);
    }

    fn finish(&mut self, outcome: ClientShellInput) {
        shell_runtime::finish_client_shell_input(
            &mut self.state,
            outcome,
            None,
            &mut self.endpoints,
            &mut None,
            &mut Default::default(),
            &mut crate::platform::RealPrefixInputSource::default(),
            &mut None,
        )
        .unwrap();
    }

    /// The engine there says that it has the places, and sends the picture of this pane.
    pub(super) fn draws(&mut self, pane: &str) {
        self.draws_at(pane, 0);
    }

    /// The same after so many pictures of other places.
    pub(super) fn draws_at(&mut self, pane: &str, before: u64) {
        self.round();
        let places = self.asked.clone().expect("it is asked");
        let placed = EndpointSurfacePlaced {
            boot_id: places.boot_id.clone(),
            serial: places.serial,
            surface_revision: before,
            panes: places.places.iter().map(|place| place.pane_id.clone()).collect(),
        };
        let mut picture = surface();
        (picture.boot_id, picture.surface_revision) = ("boot-core-dev".into(), before + 1);
        picture.panes[0].pane_id = pane.into();
        (picture.panes[0].rect, picture.panes[0].inner_rect) = (places.places[0].rect, places.places[0].rect);
        self.shell().far_is_placed(&id(1), 1, placed);
        self.shell().receive_far_picture(&id(1), crate::protocol::ServerMessage::PaneSurface(picture));
    }

    /// What waited goes out now.
    pub(super) fn plays(&mut self) {
        let keys = self.shell().typed_ahead(Instant::now()).expect("something waited");
        let outcome = self.shell().handle_raw_events(keys);
        self.finish(outcome);
    }

    pub(super) fn told(&mut self) -> Option<String> {
        notice(self.shell())
    }
}

pub(super) fn notice(shell: &mut ClientShellState) -> Option<String> {
    shell.visible_endpoint_notice.take().map(|notice| format!("{}: {}", notice.title, notice.body))
}

pub(super) fn paste(text: &str) -> Vec<u8> {
    format!("\x1b[200~{text}\x1b[201~").into_bytes()
}

#[test]
fn a_command_for_a_program_on_a_machine_that_went_away_changes_nothing_here() {
    let mut desk = Desk::new();
    desk.round();
    desk.endpoints.disconnect(&id(1));
    desk.round();
    desk.here.took();
    for method in [
        Method::PaneClear(PaneTarget { pane_id: "w1:p8".into() }),
        Method::PaneEditScrollback(PaneTarget { pane_id: "w1:p8".into() }),
    ] {
        let mut out = ClientShellInput::default();
        desk.shell().push_endpoint_method(method, &mut out);
        shell_runtime::dispatch_client_shell_actions(
            out.actions,
            &mut Default::default(),
            &mut desk.endpoints,
            desk.state.shell.as_mut(),
            &mut Vec::new(),
            &mut None,
        )
        .unwrap();
        assert!(desk.here.took().is_empty(), "the pane with that name here is another one");
        assert!(desk.shell().pending_requests.is_empty());
    }
}

#[test]
fn keys_reach_a_program_there_only_when_its_machine_draws_it_and_a_loss_is_said_once() {
    let mut desk = Desk::new();
    desk.draws("w1:p1");
    desk.types("ls\r");
    assert_eq!(desk.there.typed().concat_text(), "ls\n");

    // The machine is there and its line takes nothing.
    desk.connects(Full);
    desk.types("rm x");
    assert!(desk.told().unwrap().starts_with(NOT_SENT));
    desk.connects(desk.there.clone());
    desk.types("\r");
    assert_eq!(desk.there.typed(), []);
}

pub(super) trait Text {
    fn concat_text(&self) -> String;
}

impl Text for Vec<(String, String)> {
    fn concat_text(&self) -> String {
        self.iter().map(|(_, text)| text.as_str()).collect()
    }
}

#[test]
fn what_is_typed_into_a_place_without_a_program_is_said() {
    let mut desk = Desk::new();
    let layout = |facts: &mut crate::protocol::endpoint::EndpointSnapshot| {
        let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
        let mut value = serde_json::to_value(&*shared.layout).unwrap();
        value["workspaces"][0]["tabs"][0]["panes"]["w1:p1"].as_object_mut().unwrap().remove("shown");
        shared.layout = Arc::new(apollo_layout::Layout::read(value).unwrap());
    };
    let mut facts = shop()[1].facts();
    facts.core.revision += 9;
    layout(&mut facts);
    desk.shell().install_endpoint_snapshot(&id(1), 1, facts, false);
    desk.round();
    desk.types("rm x");
    desk.types("\r");
    assert!(desk.told().unwrap().starts_with(NOT_SENT));
    assert_eq!((desk.here.typed(), desk.there.typed()), (Vec::new(), Vec::new()));
}

/// Another program of devbox stands in the same rectangle now, and its picture did not come yet.
#[test]
fn a_rectangle_says_nothing_about_which_program_is_in_it() {
    let mut desk = Desk::new();
    desk.round();
    let asked = desk.there.places().unwrap();
    let picture = |pane: &str, revision: u64| {
        let mut picture = surface();
        (picture.boot_id, picture.surface_revision) = ("boot-core-dev".into(), revision);
        picture.panes[0].pane_id = pane.into();
        (picture.panes[0].rect, picture.panes[0].inner_rect) = (asked.places[0].rect, asked.places[0].rect);
        crate::protocol::ServerMessage::PaneSurface(picture)
    };
    let placed = |places: &EndpointSurfacePlaces, surface_revision| EndpointSurfacePlaced {
        boot_id: places.boot_id.clone(),
        serial: places.serial,
        surface_revision,
        panes: places.places.iter().map(|place| place.pane_id.clone()).collect(),
    };
    desk.shell().far_is_placed(&id(1), 1, placed(&asked, 0));
    desk.shell().receive_far_picture(&id(1), picture("w1:p1", 1));
    desk.types("a");
    assert_eq!(desk.there.typed(), [("w1:p1".into(), "a".into())]);

    let mut facts = shop()[1].facts();
    facts.core.revision += 9;
    let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
    let mut value = serde_json::to_value(&*shared.layout).unwrap();
    value["workspaces"][0]["tabs"][1]["panes"]["w1:p2"]["shown"] =
        json!({"core": "core-here", "view": "0000000000000001", "since_ms": 1, "space": "w1"});
    shared.layout = Arc::new(apollo_layout::Layout::read(value).unwrap());
    desk.shell().install_endpoint_snapshot(&id(1), 1, facts, false);
    desk.round();
    let asked = desk.there.places().unwrap();
    desk.types("b");
    // The last picture of the old places is late.
    desk.shell().receive_far_picture(&id(1), picture("w1:p1", 2));
    desk.types("c");
    assert!(desk.shell().typed_ahead(Instant::now()).is_none());
    assert_eq!(desk.there.typed(), [], "nobody sees the other program yet");
    desk.draws_at("w1:p2", 2);
    desk.plays();
    assert_eq!(desk.there.typed(), [("w1:p2".into(), "bc".into())]);
    // The editor of its history is over it, and the engine said that this picture is for it.
    desk.shell().far_is_placed(&id(1), 1, placed(&asked, 2));
    desk.shell().receive_far_picture(&id(1), picture("w1:p5", 4));
    desk.types("d");
    assert_eq!(desk.there.typed(), [("w1:p5".into(), "d".into())]);
}

#[test]
fn a_prompt_for_an_agent_there_waits_until_that_agent_started() {
    let begins = |shell: &mut ClientShellState| {
        let mut out = ClientShellInput::default();
        shell.start_there(start(1, "w1"), &mut out);
        assert!(shell.handle_input_bytes(b"hello").requests.is_empty());
        let place = asks_elsewhere(&out.actions)[0].1.clone();
        let (_, actions) = shell.elsewhere_answered(&place, Ok(made("w1:t9", "w1:p9")));
        let asks = asks_elsewhere(&actions);
        let [(_, launch, Method::AgentLaunch(_))] = &asks[..] else { panic!("{asks:?}") };
        assert_eq!(actions.len(), 1, "the window goes there once the agent runs");
        launch.clone()
    };
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let launch = begins(&mut shell);
    let (_, actions) = shell.elsewhere_answered(&launch, Ok(ResponseResult::Ok {}));
    let [ClientShellAction::ActivateEndpoint { target, .. }] = &actions[..] else { panic!("{actions:?}") };
    assert_eq!(*target, Some(ClientEndpointFocusTarget::Pane("w1:p9".into())));

    // It does not start: its shell gets nothing of it, and neither does what is in front.
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let launch = begins(&mut shell);
    let failed = ClientShellEndpointError { code: None, message: "There is no claude.".into() };
    let (_, actions) = shell.elsewhere_answered(&launch, Err(failed));
    assert!(actions.is_empty(), "{actions:?}");
    assert!(shell.typed_ahead(Instant::now()).is_none());
    let told = notice(&mut shell).unwrap();
    for part in ["Claude Code did not start on devbox", "There is no claude.", "not sent"] {
        assert!(told.contains(part), "{told}");
    }
    assert!(shell.handle_input_bytes(b"\r").requests.is_empty(), "the rest of that line");
}

#[test]
fn what_is_typed_for_a_start_never_goes_to_a_tab_that_is_chosen_meanwhile() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let mut out = ClientShellInput::default();
    shell.start_there(start(1, "w1"), &mut out);
    assert!(shell.handle_input_bytes(b"rm x").requests.is_empty());
    let now = Instant::now();
    let other = ClientEndpointFocusTarget::Tab("w1:t2".into());
    shell.goes_to_machine(&id(1), Some(&other), now);
    assert!(shell.activate_endpoint_projection(&id(1)));
    shell.machine_change(false, true, now);
    assert!(shell.typed_ahead(now).is_none());
    assert!(notice(&mut shell).unwrap().starts_with(NOT_SENT));
    // It is there now, and the person is elsewhere.
    let place = asks_elsewhere(&out.actions)[0].1.clone();
    let (_, actions) = shell.elsewhere_answered(&place, Ok(made("w1:t9", "w1:p9")));
    let launch = asks_elsewhere(&actions)[0].1.clone();
    assert!(shell.elsewhere_answered(&launch, Ok(ResponseResult::Ok {})).1.is_empty());
}

#[test]
fn what_follows_a_click_on_a_tab_that_is_away_goes_nowhere() {
    let mut shell = by_workspace(&shop());
    cut(&mut shell, 1, 5);
    bar(&mut shell);
    let (tab, ..) = shell.hits.far_tabs[0];
    click(&mut shell, (tab.x + 1, tab.y));
    assert!(release(&mut shell, (tab.x + 1, tab.y)).actions.is_empty());
    assert!(shell.handle_input_bytes(&paste("rm x")).requests.is_empty(), "the old program is still in front");
    assert!(notice(&mut shell).unwrap().starts_with(NOT_SENT));
    assert!(shell.handle_input_bytes(b"\r").requests.is_empty());
    assert!(!shell.handle_input_bytes(b"ls").requests.is_empty(), "the next line is for what is in front");

    // Commands are for the window, and go on.
    click(&mut shell, (tab.x + 1, tab.y));
    release(&mut shell, (tab.x + 1, tab.y));
    shell.handle_input_bytes(b"\x02");
    assert_eq!(shell.mode, ClientShellMode::Prefix);
}

#[test]
fn keys_right_after_a_move_wait_for_what_moved() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    let place = crate::client::shell::tab_place::Place {
        moved: crate::client::shell::tab_place::Moved::Pane((id(1), "w1:p1".into())),
        into: (id(0), "w1:t1".into()),
        beside: crate::client::shell::tab_place::Beside::Pane("w1:p1".into()),
        side: crate::api::schema::PaneDirection::Right,
    };
    shell.put(place.clone(), &mut ClientShellInput::default());
    assert!(shell.handle_input_bytes(b"ls\r").requests.is_empty(), "the focus goes along");
    let then = shell.layout_writes.take_then();
    let done = |shell: &mut ClientShellState, then, pane: Result<Option<String>, _>| {
        let crate::client::shell::layout_writes::Then::Moved(into, wait) = then else { panic!("{then:?}") };
        shell.is_moved(&into, &wait, pane)
    };
    let actions = done(&mut shell, then, Ok(Some("w1:p2".into())));
    let [ClientShellAction::Endpoint { request, .. }] = &actions[..] else { panic!("{actions:?}") };
    assert!(matches!(&request.method, Method::PaneFocus(target) if target.pane_id == "w1:p2"));
    assert!(shell.typed_ahead(Instant::now()).is_none(), "it has no focus yet");
    shell.handle_endpoint_result("boot-core-here", &request.id, Ok(ResponseResult::Ok {}));
    let mut core = machines[0].facts();
    (core.core.revision, core.core.focused_pane_id) = (50, Some("w1:p2".into()));
    shell.install_endpoint_snapshot(&id(0), 1, core, true);
    let mut tab = surface();
    (tab.projection_revision, tab.surface_revision) = (50, 50);
    tab.panes[0].pane_id = "w1:p2".into();
    shell.set_pane_surface(tab);
    assert_eq!(shell.typed_ahead(Instant::now()).map(|keys| keys.len()), Some(3));

    // Who goes elsewhere meanwhile stays there.
    shell.put(place.clone(), &mut ClientShellInput::default());
    let then = shell.layout_writes.take_then();
    let other = Method::TabFocus(crate::api::schema::TabTarget { tab_id: "w1:t2".into() });
    shell.push_endpoint_method(other, &mut ClientShellInput::default());
    assert!(done(&mut shell, then, Ok(Some("w1:p8".into()))).is_empty());

    // One that is refused: nobody gets them.
    cut(&mut shell, 1, 1);
    shell.put(place, &mut ClientShellInput::default());
    assert!(shell.handle_input_bytes(b"ls\r").requests.is_empty());
}

#[test]
fn keys_right_after_a_join_on_one_machine_wait_for_it_too() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let place = crate::client::shell::tab_place::Place {
        moved: crate::client::shell::tab_place::Moved::Tab((id(0), "w1:t2".into())),
        into: (id(0), "w1:t1".into()),
        beside: crate::client::shell::tab_place::Beside::Tab,
        side: crate::api::schema::PaneDirection::Right,
    };
    let mut out = ClientShellInput::default();
    shell.put(place, &mut out);
    assert!(matches!(&out.actions[..], [ClientShellAction::Endpoint { request, .. }] if matches!(request.method, Method::TabJoin(_))));
    assert!(shell.handle_input_bytes(b"ls\r").requests.is_empty());
}

/// Keys and clicks can come in one write.
#[test]
fn keys_in_the_same_write_as_the_click_on_a_tab_here_wait_for_it() {
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    let mut out = ClientShellInput::default();
    let target = ClientEndpointFocusTarget::Tab("w1:t2".into());
    shell.focus_or_activate(id(0), target.clone(), &mut out);
    shell.note_machine_change(&out.actions);
    assert!(shell.handle_input_bytes(b"ls\r").requests.is_empty());
    // The main loop goes there, and the keys are still for it.
    let actions = shell.focus_endpoint_target(target, None);
    assert_eq!(actions.len(), 1);
    shell.machine_change(false, true, Instant::now());
    assert!(shell.typed_ahead(Instant::now()).is_none());
    assert!(!shell.ahead.is_empty() && notice(&mut shell).is_none());
}

/// The program of the first tab here stands in a tab of another workspace on devbox.
#[test]
fn a_number_is_for_the_tab_with_that_number_in_the_bar() {
    use crate::input::KeybindAction;
    let machines = apart();
    let mut shell = by_workspace(&machines);
    let view = |core: &str| json!({"core": core, "view": "0000000000000001", "since_ms": 1});
    for (at, machine) in machines.iter().enumerate().take(2) {
        let mut facts = machine.facts();
        facts.core.revision += 5;
        let shared = facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap();
        let mut value = serde_json::to_value(&*shared.layout).unwrap();
        let tab = &mut value["workspaces"][0]["tabs"][0];
        if at == 0 {
            let mut shown = view("core-dev");
            shown["space"] = json!("w1");
            tab["panes"]["w1:p1"]["shown"] = shown;
            facts.core.focused_tab_id = Some("w1:t2".into());
            facts.core.focused_pane_id = Some("w1:p2".into());
        } else {
            tab["panes"]["w1:p8"] = json!({"app": {"shows": view("core-here")}});
            tab["layout"] = json!({"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p8"}});
        }
        shared.layout = Arc::new(apollo_layout::Layout::read(value).unwrap());
        let revision = facts.core.revision;
        shell.install_endpoint_snapshot(&id(at), 1, facts, at == 0);
        if at == 0 {
            shell.set_pane_surface(PaneSurfaceFrame { projection_revision: revision, ..surface() });
        }
    }
    bar(&mut shell);
    assert!(!shell.has_far_tabs());
    let (shown, front) = shell.bar_targets();
    assert_eq!((shown, front), (vec![(id(0), "w1:t2".into())], Some(0)));
    let mut goes = |action| {
        let mut out = ClientShellInput::default();
        assert!(shell.handle_endpoint_navigation(action, &mut out), "{action:?} is for the bar");
        out.actions.into_iter().find_map(|action| match action {
            ClientShellAction::ActivateEndpoint { target, .. } => target,
            _ => None,
        })
    };
    let only = Some(ClientEndpointFocusTarget::Tab("w1:t2".into()));
    assert_eq!(goes(KeybindAction::SwitchTab(0)), only);
    assert_eq!(goes(KeybindAction::NextTab), only);
    assert_eq!(goes(KeybindAction::SwitchTab(1)), None, "there is no second one");
}

#[test]
fn keys_after_a_step_wait_for_the_pane_that_the_answer_names() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    mixed(&mut shell, &machines, false);
    lines(&mut shell);
    let step = Method::PaneFocusDirection(crate::api::schema::PaneFocusDirectionParams {
        pane_id: Some("w1:p8".into()),
        direction: crate::api::schema::PaneDirection::Left,
    });
    let mut out = ClientShellInput::default();
    shell.push_endpoint_method(step, &mut out);
    shell.handle_input_bytes(b"ls\r");
    let [ClientShellAction::Endpoint { request, .. }] = &out.actions[..] else { panic!() };
    let answer: ResponseResult = serde_json::from_value(json!({
        "type": "pane_focus_direction",
        "focus": {
            "changed": true, "source_pane_id": "w1:p8", "focused_pane_id": "w1:p1",
            "layout": {
                "workspace_id": "w1", "tab_id": "w1:t1", "zoomed": false, "focused_pane_id": "w1:p1",
                "area": {"x": 0, "y": 0, "width": 9, "height": 9}, "panes": [], "splits": [],
            },
        },
    }))
    .unwrap();
    shell.handle_endpoint_result("boot-core-here", &request.id, Ok(answer));
    let late = Instant::now() + std::time::Duration::from_millis(500);
    assert!(shell.typed_ahead(late).is_none(), "the picture is still the old one");
    assert!(!shell.ahead.is_empty());
    let late = Instant::now() + std::time::Duration::from_secs(2);
    assert!(shell.typed_ahead(late).is_none());
    assert!(shell.ahead.is_empty() && notice(&mut shell).unwrap().starts_with(NOT_SENT));
}

#[test]
fn what_is_pasted_during_a_drag_is_said_and_its_enter_goes_nowhere() {
    let mut shell = by_workspace(&shop());
    let mut big = surface();
    big.panes[0].pane_id = "w1:p1".into();
    shell.set_pane_surface(big);
    bar(&mut shell);
    let drags = |shell: &mut ClientShellState| {
        bar(shell);
        let (tab, ..) = shell.hits.far_tabs[2].clone();
        let pane = shell.hits.panes[0].rect;
        click(shell, (tab.x + 4, tab.y));
        for _ in 0..2 {
            let kind = crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left);
            let (column, row) = (pane.right() - 1, pane.y + pane.height / 2);
            let modifiers = KeyModifiers::NONE;
            shell.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent { kind, column, row, modifiers })]);
        }
        assert!(shell.marked_place().is_some());
    };
    drags(&mut shell);
    assert_eq!(shell.clipboard_image_target(), None, "no picture or file goes past the drag");
    assert!(shell.handle_input_bytes(&paste("rm x")).requests.is_empty());
    assert!(shell.marked_place().is_none());
    assert!(notice(&mut shell).unwrap().starts_with(NOT_SENT));
    assert!(shell.handle_input_bytes(b"\r").requests.is_empty());
    assert!(!shell.handle_input_bytes(b"ls").requests.is_empty());

    // Esc is only for the drag, and no line.
    drags(&mut shell);
    shell.handle_input_bytes(b"\x1b[27u");
    assert!(shell.marked_place().is_none() && notice(&mut shell).is_none());
    assert!(!shell.handle_input_bytes(b"ls").requests.is_empty());
}
