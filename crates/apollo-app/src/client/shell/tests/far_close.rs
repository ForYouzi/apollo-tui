//! Closing a tab that shows a program of another machine: only what the question named may end.

use super::by_space::{by_workspace, dialog, gives, id, lines, shop, Machine};
use super::*;
use apollo_layout::{Intent, Layout, Refused};
use serde_json::json;

type Parts = Vec<(ClientEndpointId, Vec<Intent>)>;

fn machines() -> Vec<Machine> {
    let mut machines = shop();
    // Its only tab, so a close asks.
    machines[0].spaces[0].2.truncate(1);
    machines[0].spaces.truncate(1);
    machines[1].spaces[0].1 = None;
    machines[2].spaces[0].1 = None;
    machines
}

/// `Orders API` of devbox is shown beside `Fix the login`, and its program there has this id.
fn layouts(program: &str) -> Vec<Layout> {
    let view = |core: &str| json!({"core": core, "view": "0000000000000001", "since_ms": 1});
    let machines = machines();
    let change = |at: usize, change: &dyn Fn(&mut serde_json::Value)| {
        let shared = machines[at].facts().session_facts.unwrap().shared.unwrap();
        let mut value = serde_json::to_value(&*shared.layout).unwrap();
        change(&mut value["workspaces"][0]["tabs"][0]);
        Layout::read(value).unwrap()
    };
    let here = change(0, &|tab| {
        tab["panes"]["w1:p8"] = json!({"app": {"shows": view("core-dev")}});
        tab["layout"] = json!({"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p8"}});
    });
    let there = change(1, &|tab| {
        let mut shown = view("core-here");
        shown["space"] = json!("w1");
        tab["panes"]["w1:p1"]["shown"] = shown;
        tab["panes"]["w1:p1"]["terminal"] = json!(program);
    });
    vec![here, there, change(2, &|_| {})]
}

fn now_runs(shell: &mut ClientShellState, program: &str) {
    gives(shell, &machines(), layouts(program));
    lines(shell);
}

fn asks_to_close_the_tab() -> ClientShellState {
    let mut shell = by_workspace(&machines());
    now_runs(&mut shell, "t11");
    shell.request_tab_close("w1:t1".into(), &mut ClientShellInput::default());
    assert!(matches!(shell.overlay, Some(ClientShellOverlay::ConfirmClose(_))));
    dialog(&mut shell);
    shell
}

/// What the main loop does with the answer.
fn says_yes(shell: &mut ClientShellState) -> Parts {
    let out = shell.handle_input_bytes(b"\r");
    dispatched(shell, out.actions)
}

fn dispatched(shell: &mut ClientShellState, actions: Vec<ClientShellAction>) -> Parts {
    for action in actions {
        let goes = shell.hold_close(action);
        assert!(goes.is_none(), "nothing goes to the engine of the tab on its own: {goes:?}");
    }
    shell.layout_writes.take_waiting()
}

#[test]
fn another_program_there_since_the_question_is_asked_about_again() {
    let mut shell = asks_to_close_the_tab();
    now_runs(&mut shell, "t99");
    assert!(says_yes(&mut shell).is_empty(), "nothing closes");
    assert!(dialog(&mut shell)[0].starts_with("Close"));
    assert_eq!(shell.visible_endpoint_notice.as_ref().unwrap().title, "Nothing was closed yet");
    assert_eq!(says_yes(&mut shell).len(), 2);
}

#[test]
fn each_engine_gets_what_the_question_named_for_its_machine() {
    let mut shell = asks_to_close_the_tab();
    let out = shell.handle_input_bytes(b"\r");
    // Faster than the window could ask again.
    now_runs(&mut shell, "t99");
    let request = out.actions.iter().find_map(|action| match action {
        ClientShellAction::Endpoint { request, .. } => Some(request.id.clone()),
        _ => None,
    });
    assert!(dispatched(&mut shell, out.actions).is_empty(), "it is looked at again before the first write");
    assert!(!shell.pending_requests.contains_key(&request.unwrap()));
    assert!(matches!(shell.overlay, Some(ClientShellOverlay::ConfirmClose(_))));

    let mut shell = asks_to_close_the_tab();
    let parts = says_yes(&mut shell);
    let [(first, far), (second, own)] = &parts[..] else { panic!("{parts:?}") };
    assert_eq!((first, second), (&id(1), &id(0)), "the program first, then the tab");
    let [here, there, _] = &layouts("t11")[..] else { unreachable!() };
    assert!(there.apply(&far[0]).is_ok() && here.apply(&own[0]).is_ok());
    let [_, other, _] = &layouts("t99")[..] else { unreachable!() };
    assert_eq!(other.apply(&far[0]).unwrap_err(), Refused::Changed);
    let mut value = serde_json::to_value(here).unwrap();
    value["workspaces"][0]["tabs"][0]["panes"]["w1:p1"]["terminal"] = json!("t98");
    let other = Layout::read(value).unwrap();
    assert_eq!(other.apply(&own[0]).unwrap_err(), Refused::Changed, "its own program too");
}

#[test]
fn an_engine_that_finds_another_program_leads_to_the_question_again() {
    let mut shell = asks_to_close_the_tab();
    let request = {
        let out = shell.handle_input_bytes(b"\r");
        let request = out.actions.iter().find_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => Some(request.id.clone()),
            _ => None,
        });
        assert_eq!(dispatched(&mut shell, out.actions).len(), 2);
        request.unwrap()
    };
    let failed = super::layout_writes::Failed {
        machine: id(1),
        written: 0,
        is_unknown: false,
        refused: Some(Refused::Changed),
        message: String::new(),
    };
    shell.far_is_closed(&request, Some(failed));
    assert!(!shell.pending_requests.contains_key(&request));
    assert!(matches!(shell.overlay, Some(ClientShellOverlay::ConfirmClose(_))));
    assert_eq!(shell.visible_endpoint_notice.as_ref().unwrap().title, "Nothing was closed yet");
}

#[test]
fn a_close_that_worked_ends_its_request() {
    let mut shell = asks_to_close_the_tab();
    let out = shell.handle_input_bytes(b"\r");
    dispatched(&mut shell, out.actions);
    let request = shell.pending_requests.keys().next().unwrap().clone();
    shell.far_is_closed(&request, None);
    assert!(shell.pending_requests.is_empty());
    assert!(shell.take_written_actions().is_empty(), "the tab is closed with the last write");
    assert!(shell.visible_endpoint_notice.is_none());
}

#[test]
fn a_tab_with_programs_of_two_machines_names_each_with_its_machine() {
    let mut shell = asks_to_close_the_tab();
    let shown = dialog(&mut shell);
    assert!(shown.contains(&"Ends now".into()), "{shown:?}");
    assert!(shown.contains(&"Fix the login Working · 12m".into()), "{shown:?}");
    assert!(shown.contains(&"Orders API Needs you · 3m devbox".into()), "{shown:?}");

    // One of several tabs is asked about too, when it takes something of another machine along.
    let mut machines = machines();
    machines[0].spaces[0].2.push(shop()[0].spaces[0].2.remove(1));
    let mut shell = by_workspace(&machines);
    let mut mixed = layouts("t11");
    let one = machines[0].facts().session_facts.unwrap().shared.unwrap();
    mixed[0].workspaces[0].tabs.push(one.layout.workspaces[0].tabs[1].clone());
    gives(&mut shell, &machines, mixed);
    lines(&mut shell);
    let mut out = ClientShellInput::default();
    shell.request_tab_close("w1:t1".into(), &mut out);
    assert!(out.actions.is_empty());
    let shown = dialog(&mut shell);
    assert_eq!(shown[0], "Close tab? tab Fix the login");
    assert!(shown.contains(&"Orders API Needs you · 3m devbox".into()), "{shown:?}");
}

#[test]
fn a_tab_with_programs_of_this_computer_only_ends_no_other_one_either() {
    let machines = machines();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    shell.request_tab_close("w1:t1".into(), &mut ClientShellInput::default());
    dialog(&mut shell);
    let parts = says_yes(&mut shell);
    let [(machine, intents)] = &parts[..] else { panic!("{parts:?}") };
    assert_eq!(machine, &id(0));
    let layout = &machines[0].facts().session_facts.unwrap().shared.unwrap().layout;
    assert!(layout.apply(&intents[0]).is_ok());
    let mut value = serde_json::to_value(&**layout).unwrap();
    value["workspaces"][0]["tabs"][0]["panes"]["w1:p1"]["terminal"] = json!("t98");
    let other = Layout::read(value).unwrap();
    assert_eq!(other.apply(&intents[0]).unwrap_err(), Refused::Changed);

    // Without a question it is the request, as always.
    let mut out = ClientShellInput::default();
    let mut shell = by_workspace(&shop());
    lines(&mut shell);
    shell.request_tab_close("w1:t2".into(), &mut out);
    assert!(shell.hold_close(out.actions.remove(0)).is_some());
}

/// A request that the window made for the far pane, as it goes to devbox.
fn scrolls(shell: &mut ClientShellState, offset: usize) -> Option<String> {
    let mut out = ClientShellInput::default();
    shell.push_pane_scroll_offset("w1:p8".into(), offset, &mut out);
    routed(shell, out.actions)
}

fn routed(shell: &mut ClientShellState, actions: Vec<ClientShellAction>) -> Option<String> {
    let ClientShellAction::Endpoint { mut request, .. } = actions.into_iter().next()? else { panic!() };
    let way = shell.far_request(&mut request);
    assert!(matches!(&way, crate::client::shell::FarWay::Far { machine, .. } if *machine == id(1)), "{way:?}");
    let crate::api::schema::Method::PaneScroll(params) = &request.method else { panic!() };
    assert_eq!(params.pane_id, "w1:p1", "as devbox names it");
    Some(request.id)
}

fn shows_far_pane() -> ClientShellState {
    let mut shell = by_workspace(&machines());
    now_runs(&mut shell, "t11");
    shell.draws_place("w1:p8", &id(1));
    shell
}

#[test]
fn the_last_place_of_a_fast_drag_is_reached_in_a_far_pane_too() {
    let mut shell = shows_far_pane();
    let first = scrolls(&mut shell, 5).unwrap();
    assert!(scrolls(&mut shell, 9).is_none(), "one after the other");
    let pane = serde_json::from_value(json!({
        "pane_id": "w1:p1", "terminal_id": "t11", "workspace_id": "w1", "tab_id": "w1:t1",
        "focused": false, "agent_status": "idle", "revision": 1,
    }));
    let answer = crate::api::schema::ResponseResult::PaneInfo { pane: pane.unwrap() };
    // The person can be in another tab by then.
    shell.draws_place("w1:p1", &id(1));
    let (_, next) = shell.request_answered(&id(1), "boot-core-dev", &first, Ok(answer));
    assert!(shell.endpoint_error.is_none(), "{:?}", shell.endpoint_error);
    assert!(routed(&mut shell, next).is_some(), "the last offset goes out");
}

#[test]
fn a_far_pane_scrolls_again_after_a_request_got_no_answer() {
    let mut shell = shows_far_pane();
    let first = scrolls(&mut shell, 5).unwrap();
    let late = ClientShellEndpointError { code: Some("endpoint_timeout".into()), message: String::new() };
    shell.request_answered(&id(1), "boot-core-dev", &first, Err(late));
    assert!(shell.pending_requests.is_empty());
    assert!(scrolls(&mut shell, 7).is_some());
}

/// `Shop` on three machines, and what is being started in its part on devbox.
fn shop_with(starts: &[&str]) -> Vec<Layout> {
    let all = shop().into_iter().map(|machine| {
        let shared = machine.facts().session_facts.unwrap().shared.unwrap();
        (*shared.layout).clone()
    });
    let mut all: Vec<_> = all.collect();
    for op in starts {
        let begin = Intent::Begin {
            op: (*op).into(),
            content: Box::default(),
            to: apollo_layout::Spot::NewTab {
                workspace: "w1".into(),
                name: None,
                automatic: false,
                asked_for: None,
                at: None,
            },
            by: apollo_layout::Writer::here("core-dev"),
            now_ms: 1,
        };
        all[1] = all[1].apply(&begin).unwrap().layout;
    }
    all
}

fn asks_to_close_shop(starts: &[&str]) -> ClientShellState {
    let mut shell = by_workspace(&shop());
    gives(&mut shell, &shop(), shop_with(starts));
    lines(&mut shell);
    let all = super::close_plan::CloseScope::Space((id(0), "w1".into()));
    shell.request_space_close(all, &mut ClientShellInput::default());
    assert!(dialog(&mut shell)[0].starts_with("Close workspace? Shop"));
    shell
}

/// What devbox is asked to write.
fn for_devbox(shell: &mut ClientShellState) -> Option<Vec<Intent>> {
    let parts = shell.layout_writes.take_waiting();
    parts.into_iter().find(|(machine, _)| *machine == id(1)).map(|(_, intents)| intents)
}

#[test]
fn a_start_that_began_while_the_workspace_question_was_open_is_asked_about() {
    let mut shell = asks_to_close_shop(&[]);
    gives(&mut shell, &shop(), shop_with(&["op-1"]));
    lines(&mut shell);
    shell.handle_input_bytes(b"\r");
    assert!(shell.layout_writes.take_waiting().is_empty(), "nothing closes");
    let again = dialog(&mut shell);
    assert_eq!(again[1], "Something changed there. Look again.", "{again:?}");

    // Now the person knows it. What begins after that is not in this yes.
    shell.handle_input_bytes(b"\r");
    let closes = for_devbox(&mut shell).unwrap();
    assert!(shop_with(&["op-1"])[1].apply(&closes[0]).is_ok());
    assert!(shop_with(&[])[1].apply(&closes[0]).is_ok(), "it can be there by now, or gone");
    let later = shop_with(&["op-1", "op-2"]);
    assert_eq!(later[1].apply(&closes[0]).unwrap_err(), Refused::Changed);
}

#[test]
fn a_start_that_did_not_happen_is_asked_about_too() {
    let mut shell = asks_to_close_shop(&["op-1"]);
    gives(&mut shell, &shop(), shop_with(&[]));
    lines(&mut shell);
    shell.handle_input_bytes(b"\r");
    assert!(for_devbox(&mut shell).is_none(), "the list had one more");
    dialog(&mut shell);
    shell.handle_input_bytes(b"\r");
    let closes = for_devbox(&mut shell).unwrap();
    let Intent::Close { named: Some(named), .. } = &closes[0] else { panic!("{closes:?}") };
    let mut programs = named.programs.clone();
    programs.sort();
    assert_eq!(programs, ["t11", "t12"]);
    assert!(named.starts.iter().all(|op| op == "op-1"), "{:?}", named.starts);
}
