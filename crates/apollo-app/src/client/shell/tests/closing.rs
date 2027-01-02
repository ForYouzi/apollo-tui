//! A close does what its question showed, no more and no less.

use super::by_space::{by_workspace, cut, dialog, gives, id, lines, shop, Machine};
use super::close_plan::{CloseScope, Keep};
use super::*;
use crate::api::schema::{Method, TabDetachCloseParams, TabTarget, WorkspaceCloseParams};
use apollo_layout::{Intent, Layout, Refused, What};
use serde_json::{json, Value};

type Parts = Vec<(ClientEndpointId, Vec<Intent>)>;

const CORES: [&str; 3] = ["core-here", "core-dev", "core-gpu"];

fn layouts(machines: &[Machine]) -> Vec<Layout> {
    let of = |machine: &Machine| (*machine.facts().session_facts.unwrap().shared.unwrap().layout).clone();
    machines.iter().map(of).collect()
}

/// One sees the program of a pane in this tab of another machine, beside what is there.
fn show(layouts: &mut [Layout], (at, pane): (usize, &str), (there, tab): (usize, &str), number: u64) -> String {
    let view = |core: &str| json!({"core": core, "view": format!("{number:016x}"), "since_ms": 1});
    let edit = |layout: &mut Layout, change: &dyn Fn(&mut Value)| {
        let mut value = serde_json::to_value(&*layout).unwrap();
        let spaces = value["workspaces"].as_array_mut().unwrap().iter_mut();
        spaces.flat_map(|space| space["tabs"].as_array_mut().unwrap()).for_each(change);
        *layout = Layout::read(value).unwrap();
    };
    let space = pane.split(':').next().unwrap();
    edit(&mut layouts[at], &|tab| {
        if let Some(real) = tab["panes"].get_mut(pane) {
            real["shown"] = view(CORES[there]);
            real["shown"]["space"] = json!(space);
        }
    });
    let place = format!("{}:p{}", tab.split(':').next().unwrap(), number + 7);
    edit(&mut layouts[there], &|one| {
        if one["id"] == tab {
            one["panes"][&place] = json!({"app": {"shows": view(CORES[at])}});
            let first = one["layout"].take();
            one["layout"] = json!({"split": "right", "ratio": 0.5, "first": first, "second": {"pane": place}});
        }
    });
    place
}

fn window(machines: &[Machine], layouts: Vec<Layout>) -> ClientShellState {
    let mut shell = by_workspace(machines);
    gives(&mut shell, machines, layouts);
    lines(&mut shell);
    shell
}

/// What the main loop does with the keys.
fn press(shell: &mut ClientShellState, keys: &[u8]) -> Parts {
    let out = shell.handle_input_bytes(keys);
    dispatched(shell, out.actions)
}

fn dispatched(shell: &mut ClientShellState, actions: Vec<ClientShellAction>) -> Parts {
    for action in actions {
        let goes = shell.hold_close(action);
        assert!(goes.is_none(), "{goes:?}");
    }
    shell.layout_writes.take_waiting()
}

fn asks_tab(shell: &mut ClientShellState, tab: &str) -> Vec<String> {
    let mut out = ClientShellInput::default();
    shell.request_tab_close(tab.into(), &mut out);
    assert!(out.actions.is_empty(), "{:?}", out.actions);
    dialog(shell)
}

fn ends(parts: &Parts) -> Vec<(usize, Vec<String>)> {
    let at = |machine: &ClientEndpointId| (0..3).find(|at| id(*at) == *machine).unwrap();
    let named = |intent: &Intent| match intent {
        Intent::Close { named: Some(named), .. } => named.programs.clone(),
        _ => Vec::new(),
    };
    let of = |(machine, intents): &(ClientEndpointId, Vec<Intent>)| {
        let mut all: Vec<_> = intents.iter().flat_map(named).collect();
        all.sort();
        (at(machine), all)
    };
    parts.iter().map(of).collect()
}

fn notice(shell: &ClientShellState) -> (String, String) {
    let notice = shell.visible_endpoint_notice.as_ref().expect("it says why");
    (notice.title.clone(), notice.body.clone())
}

#[test]
fn a_machine_that_comes_back_before_the_yes_is_asked_about() {
    for scope in [CloseScope::Space((id(0), "w1".into())), CloseScope::Workspaces(id(0), vec!["w1".into()], Keep::Nothing)] {
        let machines = shop();
        let mut all = layouts(&machines);
        show(&mut all, (1, "w1:p1"), (0, "w1:t1"), 1);
        let mut shell = window(&machines, all.clone());
        cut(&mut shell, 1, 5);
        lines(&mut shell);
        shell.request_space_close(scope.clone(), &mut ClientShellInput::default());
        let shown = dialog(&mut shell);
        let runs_on = shown.iter().position(|line| line == "Runs on").unwrap();
        assert!(shown[runs_on..].iter().any(|line| line.starts_with("Orders API")), "{shown:?}");

        shell.set_endpoint_status(&id(1), ClientEndpointStatus::Online);
        gives(&mut shell, &machines, all);
        lines(&mut shell);
        let first = press(&mut shell, b"\r");
        if matches!(scope, CloseScope::Space(_)) {
            assert!(first.is_empty(), "the list said that it runs on: {first:?}");
            let shown = dialog(&mut shell);
            assert_eq!(shown[1], "Something changed there. Look again.");
            assert!(!shown.contains(&"Runs on".into()), "{shown:?}");
            assert!(ends(&press(&mut shell, b"\r")).iter().any(|(at, _)| *at == 1));
        } else {
            assert!(ends(&first).iter().all(|(at, _)| *at == 0), "it runs on here too: {first:?}");
        }
    }
}

#[test]
fn a_program_that_one_sees_in_another_tab_outlives_its_old_one() {
    let mut machines = shop();
    // Two programs in the first tab here, and one of them is seen on devbox.
    machines[1].spaces[0].1 = None;
    let mut all = layouts(&machines);
    let mut value = serde_json::to_value(&all[0]).unwrap();
    let second = value["workspaces"][0]["tabs"][1]["panes"]["w1:p2"].clone();
    value["workspaces"][0]["tabs"].as_array_mut().unwrap().remove(1);
    let tab = &mut value["workspaces"][0]["tabs"][0];
    tab["panes"]["w1:p2"] = second;
    tab["layout"] = json!({"split": "right", "ratio": 0.5, "first": {"pane": "w1:p1"}, "second": {"pane": "w1:p2"}});
    all[0] = Layout::read(value).unwrap();
    show(&mut all, (0, "w1:p2"), (1, "w1:t1"), 1);
    let mut shell = window(&machines, all.clone());
    let shown = asks_tab(&mut shell, "w1:t1");
    let runs_on = shown.iter().position(|line| line == "Runs on").unwrap();
    assert!(shown[..runs_on].iter().any(|line| line.starts_with("Fix the login")), "{shown:?}");
    assert!(shown[runs_on + 1].starts_with("Cart tests") && shown[runs_on + 1].contains("in Shop"), "{shown:?}");

    let parts = press(&mut shell, b"\r");
    assert_eq!(ends(&parts), [(0, vec!["t11".to_owned()])]);
    let mut after = all[0].clone();
    for intent in &parts[0].1 {
        after = after.apply(intent).unwrap().layout;
    }
    let pane = after.panes().find(|(.., pane)| pane.has("t12")).expect("it has a tab of its own").3;
    assert!(pane.shown().is_some() && after.panes().all(|(_, tab, ..)| tab.id != "w1:t1"));
    let both = [after, all[1].clone()];
    let sources = both.iter().enumerate().map(|(at, layout)| apollo_layout::Source {
        core: CORES[at],
        layout,
        fresh: true,
        now_ms: 1,
    });
    assert_eq!(apollo_layout::shown_panes(&sources.collect::<Vec<_>>()).len(), 1, "one still sees it there");
}

/// The only tab here is mixed, and its workspace has a worktree made from it.
fn with_a_group() -> ClientShellState {
    let mut machines = shop();
    machines[0].spaces[0].2.truncate(1);
    machines[0].spaces[0].1 = None;
    let mut all = layouts(&machines);
    show(&mut all, (1, "w1:p1"), (0, "w1:t1"), 1);
    let mut shell = window(&machines, all.clone());
    let mut facts = machines[0].facts();
    facts.core.revision += 9;
    facts.session_facts.as_mut().unwrap().shared.as_mut().unwrap().layout = Arc::new(all[0].clone());
    for (at, workspace) in facts.core.workspaces.iter_mut().enumerate() {
        workspace.worktree = Some(crate::protocol::ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: at > 0,
        });
    }
    let mut surface = surface();
    surface.projection_revision = facts.core.revision;
    shell.install_endpoint_snapshot(&id(0), 1, facts, true);
    shell.set_pane_surface(surface);
    lines(&mut shell);
    shell
}

#[test]
fn nothing_ends_before_the_question_about_a_worktree_group() {
    let detach = TabDetachCloseParams { tab_id: "w1:t1".into(), all_panes: false, close_group: false };
    for method in [Method::TabClose(TabTarget { tab_id: "w1:t1".into() }), Method::TabDetachClose(detach)] {
        let mut shell = with_a_group();
        let mut out = ClientShellInput::default();
        shell.push_endpoint_method(method.clone(), &mut out);
        assert!(dispatched(&mut shell, out.actions).is_empty(), "nothing is written");
        let shown = dialog(&mut shell);
        assert!(shown[0].starts_with("Close worktree group"), "{shown:?}");
        assert!(shown.iter().any(|line| line.starts_with("Write the guide")), "the other one too: {shown:?}");
        let runs_on = shown.iter().position(|line| line == "Runs on").unwrap();
        assert!(shown[runs_on..].iter().any(|line| line.starts_with("Orders API")), "{shown:?}");
        let parts = press(&mut shell, b"\r");
        assert!(parts.iter().all(|(machine, _)| *machine == id(0)), "{parts:?}");
        let closes = |intent: &Intent| matches!(intent, Intent::Close { what: What::Workspace(_), .. });
        assert_eq!(parts[0].1.iter().filter(|intent| closes(intent)).count(), 2, "{parts:?}");
    }
}

#[test]
fn with_a_machine_that_is_away_only_the_view_goes() {
    let machines = shop();
    let mut all = layouts(&machines);
    show(&mut all, (1, "w1:p1"), (0, "w1:t1"), 1);
    let mut shell = window(&machines, all);
    cut(&mut shell, 1, 5);
    lines(&mut shell);
    let shown = asks_tab(&mut shell, "w1:t1");
    let runs_on = shown.iter().position(|line| line == "Runs on").unwrap();
    assert!(shown[runs_on + 1].starts_with("Orders API"), "{shown:?}");
    assert_eq!(ends(&press(&mut shell, b"\r")), [(0, vec!["t11".to_owned()])]);
}

#[test]
fn a_tab_with_something_that_nobody_can_name_stays() {
    let machines = shop();
    let mut all = layouts(&machines);
    show(&mut all, (1, "w1:p1"), (0, "w1:t1"), 1);
    let mut shell = window(&machines, all);
    shell.retire_endpoint(&id(1));
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Connecting);
    lines(&mut shell);
    let mut out = ClientShellInput::default();
    shell.request_tab_close("w1:t1".into(), &mut out);
    assert!(shell.overlay.is_none() && out.actions.is_empty());
    let (title, why) = notice(&shell);
    assert_eq!(title, "Nothing was closed");
    assert!(why.contains("did not answer yet"), "{why}");
    // Also when a request comes by another way.
    shell.push_endpoint_method(Method::TabClose(TabTarget { tab_id: "w1:t1".into() }), &mut out);
    assert!(dispatched(&mut shell, out.actions).is_empty());

    // A person turned it off: nothing waits for it, and its program is in the list.
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Disabled);
    lines(&mut shell);
    let shown = asks_tab(&mut shell, "w1:t1");
    assert!(shown.contains(&">_ A program its machine is not in your list".into()), "{shown:?}");
}

#[test]
fn nothing_closes_while_the_machine_of_the_tab_is_away() {
    let machines = shop();
    let mut all = layouts(&machines);
    show(&mut all, (1, "w1:p1"), (0, "w1:t1"), 1);
    let mut shell = window(&machines, all.clone());
    asks_tab(&mut shell, "w1:t1");
    // Its engine runs on, and the line of that to core is lost.
    let mut facts = machines[0].facts();
    facts.core.revision += 9;
    let known = facts.session_facts.as_mut().unwrap();
    known.shared.as_mut().unwrap().layout = Arc::new(all[0].clone());
    known.line_lost = true;
    shell.install_endpoint_snapshot(&id(0), 1, facts, true);
    assert!(press(&mut shell, b"\r").is_empty(), "nothing ends on devbox either");
    assert!(shell.overlay.is_none());
    assert!(notice(&shell).1.contains("this computer is away"), "{:?}", notice(&shell));
}

#[test]
fn a_refused_close_asks_only_where_it_was_asked() {
    let machines = shop();
    let mut all = layouts(&machines);
    show(&mut all, (1, "w1:p1"), (0, "w1:t1"), 1);
    let mut shell = window(&machines, all);
    asks_tab(&mut shell, "w1:t1");
    let out = shell.handle_input_bytes(b"\r");
    let request = shell.pending_requests.keys().next().unwrap().clone();
    assert!(!dispatched(&mut shell, out.actions).is_empty());
    shell.activate_endpoint_projection(&id(1));
    let failed = super::layout_writes::Failed {
        machine: id(1),
        written: 0,
        is_unknown: false,
        refused: Some(Refused::Changed),
        message: String::new(),
    };
    shell.far_is_closed(&request, Some(failed));
    assert!(shell.overlay.is_none(), "devbox has a tab with this id too");
    assert_eq!(notice(&shell).0, "Not closed");
}

#[test]
fn what_is_still_starting_is_in_the_list() {
    let machines = shop();
    let mut all = layouts(&machines);
    let begin = |op: &str, to, argv: &[&str]| Intent::Begin {
        op: op.into(),
        content: Box::new(apollo_layout::Pane {
            argv: Some(argv.iter().map(|one| (*one).to_owned()).collect()),
            ..Default::default()
        }),
        to,
        by: apollo_layout::Writer::here("core-here"),
        now_ms: 1,
    };
    let tab = apollo_layout::Spot::NewTab {
        workspace: "w1".into(),
        name: None,
        automatic: false,
        asked_for: None,
        at: None,
    };
    let beside = apollo_layout::Spot::Beside {
        pane: "w1:p1".into(),
        split: apollo_layout::Split::Right,
        ratio: 0.5,
        before: false,
    };
    all[0] = all[0].apply(&begin("op-1", beside, &["/bin/claude", "my secret"])).unwrap().layout;
    all[1] = all[1].apply(&begin("op-2", tab, &["/opt/bin/htop"])).unwrap().layout;
    let mut shell = window(&machines, all.clone());
    let shown = asks_tab(&mut shell, "w1:t1");
    assert!(shown.contains(&"claude starts right now".into()), "{shown:?}");
    assert!(!shown.iter().any(|line| line.contains("secret")), "{shown:?}");
    press(&mut shell, b"\x1b");
    let space = CloseScope::Space((id(0), "w1".into()));
    shell.request_space_close(space, &mut ClientShellInput::default());
    let shown = dialog(&mut shell);
    assert!(shown.contains(&">_ htop starts right now devbox".into()), "{shown:?}");
    let parts = press(&mut shell, b"\r");
    for (machine, intents) in &parts {
        let at = (0..3).find(|at| id(*at) == *machine).unwrap();
        assert!(all[at].apply(&intents[0]).is_ok(), "{intents:?}");
    }
}

#[test]
fn a_list_that_is_longer_than_the_window_is_read_to_its_end_first() {
    let mut machines = shop();
    let one = machines[0].spaces[0].2[0];
    machines[0].spaces[0].2.extend(std::iter::repeat_n(one, 25));
    let mut shell = by_workspace(&machines);
    let text = |shell: &mut ClientShellState| {
        let frame = shell.compose(110, 24).unwrap();
        let text = frame_rows(&frame).join("\n");
        present_shell_test_frame(shell, frame);
        text
    };
    text(&mut shell);
    shell.request_space_close(CloseScope::Space((id(0), "w1".into())), &mut ClientShellInput::default());
    let first = text(&mut shell);
    assert!(first.contains("more. Read them all before you say yes.") && first.contains("↓ more"), "{first}");
    assert!(!first.contains("↵ close"), "{first}");
    assert!(press(&mut shell, b"\r").is_empty(), "it goes on in the list");
    assert!(shell.overlay.is_some() && text(&mut shell) != first);
    for _ in 0..40 {
        press(&mut shell, b"j");
        text(&mut shell);
    }
    let last = text(&mut shell);
    assert!(last.contains("↵ close") && last.contains("Rank products"), "{last}");
    // One that was read can be read again.
    press(&mut shell, b"k");
    assert!(text(&mut shell).contains("↵ close"));
    assert_eq!(press(&mut shell, b"\r").len(), 3);
}

#[test]
fn a_program_that_is_only_shown_in_a_workspace_goes_home_when_that_closes() {
    let mut machines = shop();
    for machine in &mut machines {
        machine.spaces[0].1 = None;
    }
    let mut all = layouts(&machines);
    show(&mut all, (1, "w1:p1"), (0, "w1:t1"), 1);
    let mut shell = window(&machines, all.clone());
    shell.request_workspace_close("w1".into(), None, &mut ClientShellInput::default());
    let shown = dialog(&mut shell);
    let runs_on = shown.iter().position(|line| line == "Runs on").unwrap();
    assert!(shown[runs_on + 1].starts_with("Orders API") && shown[runs_on + 1].contains("goes back"), "{shown:?}");
    let parts = press(&mut shell, b"\r");
    assert_eq!(ends(&parts), [(0, vec!["t11".to_owned(), "t12".to_owned()])]);

    // And one of it that is seen elsewhere ends, with a word about where.
    let mut all = layouts(&machines);
    show(&mut all, (0, "w1:p2"), (1, "w1:t1"), 1);
    let mut shell = window(&machines, all);
    shell.request_workspace_close("w1".into(), None, &mut ClientShellInput::default());
    let shown = dialog(&mut shell);
    assert!(shown.contains(&"Cart tests Idle · 4m · in Shop".into()), "{shown:?}");
}

#[test]
fn a_close_that_waits_ends_with_the_line() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    let what = What::Pane("w1:p1".into());
    let part = vec![(id(1), vec![super::close_plan::close(what, vec!["t11".into()], Vec::new())])];
    shell.write_closes(part, Keep::Nothing, super::layout_writes::Then::SpaceClosed(CloseScope::Machine((id(1), "w1".into()))));
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Reconnecting);
    shell.set_endpoint_status(&id(1), ClientEndpointStatus::Online);
    let endpoints = crate::client::endpoint::EndpointRegistry::empty();
    let (messages, _) = shell.send_layout_writes(&endpoints, std::time::Instant::now());
    assert!(messages.is_empty());
    assert!(notice(&shell).1.contains("went away meanwhile"), "{:?}", notice(&shell));
}

#[test]
fn a_tab_whose_agents_go_on_says_what_ends_on_which_machine() {
    let machines = shop();
    let mut all = layouts(&machines);
    show(&mut all, (1, "w1:p2"), (0, "w1:t1"), 1);
    let mut shell = window(&machines, all);
    shell.request_tab_detach_close("w1:t1".into(), &mut ClientShellInput::default());
    let shown = dialog(&mut shell);
    assert_eq!(shown[0], "Close tab (keep agents)? tab Fix the login");
    let runs_on = shown.iter().position(|line| line == "Runs on").unwrap();
    assert!(shown[..runs_on].iter().any(|line| line.contains("api logs")), "{shown:?}");
    assert!(shown[runs_on + 1].starts_with("Fix the login"), "{shown:?}");
    let parts = press(&mut shell, b"\r");
    assert_eq!(ends(&parts), [(1, vec!["t12".to_owned()]), (0, vec!["t11".to_owned()])], "the engines spare agents");
}

#[test]
fn a_workspace_of_one_machine_is_closed_by_name_too() {
    let machines = shop();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    shell.request_workspace_close("w2".into(), None, &mut ClientShellInput::default());
    assert!(matches!(shell.overlay, Some(ClientShellOverlay::ConfirmClose(_))));
    assert_eq!(ends(&press(&mut shell, b"\r")), [(0, vec!["t21".to_owned()])]);
    // A program that came in the last moment is not in that.
    let layout = &layouts(&machines)[0];
    let what = What::Workspace("w2".into());
    assert!(layout.apply(&super::close_plan::close(what, Vec::new(), Vec::new())).is_err());
    // Without questions it is the request, as always.
    let mut out = ClientShellInput::default();
    let close = WorkspaceCloseParams { workspace_id: "w2".into(), close_group: false };
    shell.push_endpoint_method(Method::WorkspaceClose(close), &mut out);
    assert!(shell.hold_close(out.actions.remove(0)).is_some());
}

#[test]
fn another_name_kind_or_place_of_the_same_program_is_a_new_question() {
    let machines = shop();
    let all = layouts(&machines);
    let scope = || CloseScope::Space((id(0), "w1".into()));
    let change = |change: &dyn Fn(&mut Vec<Machine>, &mut Vec<Layout>)| {
        let mut shell = window(&machines, all.clone());
        shell.request_space_close(scope(), &mut ClientShellInput::default());
        dialog(&mut shell);
        let (mut machines, mut all) = (shop(), all.clone());
        change(&mut machines, &mut all);
        gives(&mut shell, &machines, all);
        lines(&mut shell);
        press(&mut shell, b"\r").is_empty()
    };
    assert!(!change(&|_, _| ()), "the same again");
    let shell_to_agent = |machines: &mut Vec<Machine>, _: &mut Vec<Layout>| {
        let agent = machines[0].spaces[0].2[0];
        machines[1].spaces[0].2[1] = agent;
    };
    assert!(change(&shell_to_agent), "an agent runs in that shell now");
    assert!(change(&|_, all| {
        let mut three = std::mem::take(all);
        show(&mut three, (1, "w1:p1"), (0, "w2:t1"), 1);
        *all = three;
    }));
}

#[test]
fn what_is_still_starting_goes_on_with_the_agents() {
    let machines = shop();
    let mut all = layouts(&machines);
    let begin = Intent::Begin {
        op: "op-1".into(),
        content: Box::default(),
        to: apollo_layout::Spot::Beside {
            pane: "w1:p1".into(),
            split: apollo_layout::Split::Right,
            ratio: 0.5,
            before: false,
        },
        by: apollo_layout::Writer::here("core-here"),
        now_ms: 1,
    };
    all[0] = all[0].apply(&begin).unwrap().layout;
    let mut shell = window(&machines, all);
    shell.request_tab_detach_close("w1:t1".into(), &mut ClientShellInput::default());
    let shown = dialog(&mut shell);
    let runs_on = shown.iter().position(|line| line == "Runs on").unwrap();
    assert!(shown[runs_on..].contains(&">_ A new terminal starts right now".into()), "{shown:?}");
    // The engine does the rest: see `sparing`.
    let out = shell.handle_input_bytes(b"\r");
    assert!(!dispatched(&mut shell, out.actions).is_empty(), "not by the request, which ends it");
}

#[test]
fn the_last_tab_of_a_part_names_its_programs() {
    let mut machines = shop();
    machines[0].spaces[0].2.truncate(1);
    machines[1].helpers.clear();
    let mut shell = by_workspace(&machines);
    lines(&mut shell);
    let shown = asks_tab(&mut shell, "w1:t1");
    assert!(shown[0].starts_with("Close tab?") && shown.contains(&"Fix the login Working · 12m".into()), "{shown:?}");
}
