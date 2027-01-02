//! Where a tab or a pane goes is marked before it goes there.
use super::*;
use crate::api::schema::{Method, PaneDirection, PaneStepParams, TabJoinParams};
use crossterm::event::{MouseButton, MouseEventKind};

const KEYS: &str = "[keys]\nrename_tab = \"\"\n";

fn pane(id: &str, tab: &str, space: &str) -> ClientShellPane {
    let plain = snapshot().panes.remove(0);
    ClientShellPane {
        pane_id: id.into(),
        workspace_id: space.into(),
        tab_id: tab.into(),
        label: Some(format!("name of {id}")),
        focused: false,
        ..plain
    }
}

/// Two panes side by side in the first tab, one in the second, and a workspace with one tab.
fn core(front: &str, revision: u64) -> ClientShellSnapshot {
    let mut s = snapshot();
    s.revision = revision;
    let tab = |id: &str, space: &str, number| ClientShellTab {
        tab_id: id.into(),
        workspace_id: space.into(),
        number,
        focused: id == front,
        ..snapshot().tabs.remove(0)
    };
    s.tabs = vec![tab("tab_1", "ws_1", 1), tab("tab_2", "ws_1", 2), tab("tab_3", "ws_2", 1)];
    s.panes = vec![
        pane("pane_1", "tab_1", "ws_1"),
        pane("pane_2", "tab_1", "ws_1"),
        pane("pane_3", "tab_2", "ws_1"),
        pane("pane_4", "tab_3", "ws_2"),
    ];
    let mut docs = s.workspaces[0].clone();
    (docs.workspace_id, docs.label, docs.focused) = ("ws_2".into(), "Docs".into(), false);
    docs.active_tab_id = "tab_3".into();
    s.workspaces.push(docs);
    s.focused_tab_id = Some(front.into());
    let first = s.panes.iter().find(|pane| pane.tab_id == front).unwrap();
    s.focused_pane_id = Some(first.pane_id.clone());
    s
}

fn draws(shell: &mut ClientShellState, front: &str, revision: u64) -> FrameData {
    shell.set_endpoint_snapshot_for_generation(
        &ClientEndpointId::Local,
        1,
        Box::new(core(front, revision)),
    );
    let size = shell.surface_size(120, 30);
    let mut shown = surface();
    (shown.projection_revision, shown.surface_revision) = (revision, revision);
    let blank = Buffer::empty(Rect::new(0, 0, size.cols, size.rows));
    shown.frame = FrameData::from_ratatui_buffer(&blank, None);
    let of = |id: &str, x: u16, width: u16| {
        let rect = SurfaceRect { x, y: 0, width, height: size.rows };
        let plain = surface().panes.remove(0);
        PaneSurfacePane { pane_id: id.into(), rect, inner_rect: rect, ..plain }
    };
    let half = size.cols / 2;
    shown.panes = match front {
        "tab_1" => vec![of("pane_1", 0, half), of("pane_2", half, size.cols - half)],
        "tab_2" => vec![of("pane_3", 0, size.cols)],
        _ => vec![of("pane_4", 0, size.cols)],
    };
    shell.set_pane_surface(shown);
    compose_shown(shell, 120, 30)
}

fn shell() -> ClientShellState {
    let config = ClientShellConfig::from_config(&legacy_shell_config_with(KEYS));
    let mut shell = ClientShellState::new(config);
    shell.overlay = None;
    draws(&mut shell, "tab_1", 1);
    shell
}

fn asked(outcome: &ClientShellInput) -> Vec<Method> {
    assert!(outcome.requests.is_empty(), "no program gets any of it: {:?}", outcome.requests);
    let methods = outcome.actions.iter().map(|action| match action {
        ClientShellAction::Endpoint { request, .. } => request.method.clone(),
        other => panic!("{other:?}"),
    });
    methods.collect()
}

fn join(tab: &str, into: &str, beside: Option<&str>, side: PaneDirection) -> Method {
    Method::TabJoin(TabJoinParams {
        tab_id: tab.into(),
        into_tab_id: into.into(),
        target_pane_id: beside.map(str::to_owned),
        side,
        focus: true,
    })
}

fn says(frame: &FrameData, text: &str) -> bool {
    frame_rows(frame).iter().any(|row| row.contains(text))
}

fn mouse(shell: &mut ClientShellState, kind: MouseEventKind, (column, row): (u16, u16)) -> ClientShellInput {
    let mut out = ClientShellInput::default();
    let modifiers = crossterm::event::KeyModifiers::empty();
    shell.handle_mouse(MouseEvent { kind, column, row, modifiers }, &mut out);
    out
}

const DOWN: MouseEventKind = MouseEventKind::Down(MouseButton::Left);
const DRAG: MouseEventKind = MouseEventKind::Drag(MouseButton::Left);
const UP: MouseEventKind = MouseEventKind::Up(MouseButton::Left);

fn middle(rect: Rect) -> (u16, u16) {
    (rect.x + rect.width / 2, rect.y + rect.height / 2)
}

fn tab(shell: &ClientShellState, id: &str) -> Rect {
    shell.hits.tabs.iter().find(|(_, tab)| tab == id).unwrap().0
}

fn area(shell: &ClientShellState, id: &str) -> Rect {
    shell.hits.panes.iter().find(|hit| hit.pane_id == id).unwrap().rect
}

/// The cells with the border of the field.
fn field(frame: &FrameData) -> Option<Rect> {
    let rows = frame_rows(frame);
    let yellow = crate::app::state::Palette::catppuccin().yellow;
    let buffer = frame.to_ratatui_buffer().unwrap();
    let corner = |symbol: &str| {
        (0..rows.len() as u16)
            .flat_map(|y| (0..frame.width).map(move |x| (x, y)))
            .find(|at| buffer[*at].symbol() == symbol && buffer[*at].fg == yellow)
    };
    let ((x, y), (right, bottom)) = (corner("┌")?, corner("┘")?);
    Some(Rect::new(x, y, right + 1 - x, bottom + 1 - y))
}

/// The words in the field, in one line.
fn told(frame: &FrameData) -> String {
    let inner = field(frame).unwrap().inner(ratatui::layout::Margin::new(1, 1));
    let rows = frame_rows(frame);
    let rows = rows[inner.y as usize..inner.bottom() as usize].iter();
    let rows = rows.map(|row| row.chars().skip(inner.x as usize).take(inner.width as usize));
    let words = rows.map(|row| row.collect::<String>().trim().to_owned());
    words.filter(|row| !row.is_empty()).collect::<Vec<_>>().join(" ")
}

#[test]
fn the_keys_choose_a_tab_then_a_side_and_then_it_goes() {
    let mut shell = shell();
    shell.handle_input_bytes(b"\x02T");
    let list = compose_shown(&mut shell, 120, 30);
    assert!(says(&list, "Move this tab into"), "{:#?}", frame_rows(&list));
    assert!(says(&list, "Docs"));

    let out = shell.handle_input_bytes(b"\r");
    let [Method::TabFocus(there)] = &asked(&out)[..] else { panic!("{:?}", out.actions) };
    assert_eq!(there.tab_id, "tab_2");
    // Nothing is marked, and Enter does nothing, as long as the other tab is not in front.
    assert_eq!(asked(&shell.handle_input_bytes(b"\r")), []);

    let frame = draws(&mut shell, "tab_2", 2);
    let words = told(&frame);
    assert!(words.contains("goes here, at the right of name of pane_3"), "{words}");
    assert!(words.contains("esc"), "the keys are named: {words}");
    let whole = area(&shell, "pane_3");
    let marked = field(&frame).unwrap();
    assert_eq!((marked.right(), marked.height), (whole.right(), whole.height));
    assert!(marked.width.abs_diff(whole.width / 2) <= 1);

    shell.handle_input_bytes(b"\x1b[A");
    let frame = compose_shown(&mut shell, 120, 30);
    assert!(told(&frame).contains("goes here, above name of pane_3"));
    assert_eq!(field(&frame).unwrap().width, whole.width);
    shell.handle_input_bytes(b"\t");
    assert!(told(&compose_shown(&mut shell, 120, 30)).contains("goes here, above all of this tab"));
    assert_eq!(asked(&shell.handle_input_bytes(b"xy")), [], "other keys do nothing");
    assert_eq!(asked(&shell.handle_input_bytes(b"\r")), [join("tab_1", "tab_2", None, PaneDirection::Up)]);
    assert!(shell.overlay.is_none());
}

#[test]
fn escape_goes_back_to_the_pane_from_before() {
    let mut shell = shell();
    shell.handle_input_bytes(b"\x02T");
    compose_shown(&mut shell, 120, 30);
    shell.handle_input_bytes(b"\r");
    draws(&mut shell, "tab_2", 2);
    let out = shell.handle_input_bytes(b"\x1b[27u");
    let [Method::PaneFocus(back)] = &asked(&out)[..] else { panic!("{:?}", out.actions) };
    assert_eq!(back.pane_id, "pane_1");
    assert_eq!(field(&draws(&mut shell, "tab_1", 3)), None);
}

#[test]
fn the_field_says_that_a_workspace_closes_with_its_last_tab() {
    let mut shell = shell();
    draws(&mut shell, "tab_3", 2);
    let moved = crate::client::shell::tab_place::Moved::Tab((ClientEndpointId::Local, "tab_3".into()));
    shell.open_place(moved, (ClientEndpointId::Local, "tab_1".into()), &mut ClientShellInput::default());
    let frame = draws(&mut shell, "tab_1", 3);
    let words = told(&frame);
    assert!(words.contains("Docs closes, as this is its last tab"), "{words}");
}

#[test]
fn a_tab_is_dropped_at_the_side_of_a_pane_that_is_nearest() {
    let mut shell = shell();
    let (from, left) = (middle(tab(&shell, "tab_2")), area(&shell, "pane_1"));
    mouse(&mut shell, DOWN, from);
    let at = (left.x + 3, left.y + left.height / 2);
    assert_eq!(asked(&mouse(&mut shell, DRAG, at)), []);
    let frame = compose_shown(&mut shell, 120, 30);
    let marked = field(&frame).unwrap();
    assert_eq!((marked.x, marked.y, marked.height), (left.x, left.y, left.height));
    assert!(marked.width.abs_diff(left.width / 2) <= 1, "{marked:?} of {left:?}");
    assert!(told(&frame).contains("goes here, at the left of name of pane_1"));
    let went = asked(&mouse(&mut shell, UP, at));
    assert_eq!(went, [join("tab_2", "tab_1", Some("pane_1"), PaneDirection::Left)]);
    assert_eq!(field(&compose_shown(&mut shell, 120, 30)), None);
}

#[test]
fn a_shaky_hand_that_sorts_tabs_joins_nothing() {
    let mut shell = shell();
    let (from, first) = (middle(tab(&shell, "tab_2")), tab(&shell, "tab_1"));
    mouse(&mut shell, DOWN, from);
    // One row off is still the bar, as the click on a tab was before.
    mouse(&mut shell, DRAG, (from.0, from.1 + 1));
    assert_eq!(field(&compose_shown(&mut shell, 120, 30)), None);
    mouse(&mut shell, DRAG, (first.x, first.y));
    let went = asked(&mouse(&mut shell, UP, (first.x, first.y)));
    assert!(matches!(&went[..], [Method::TabMove(to)] if to.tab_id == "tab_2" && to.insert_index == 0));

    mouse(&mut shell, DOWN, from);
    mouse(&mut shell, DRAG, (from.0, from.1 + 1));
    let went = asked(&mouse(&mut shell, UP, (from.0, from.1 + 1)));
    assert!(matches!(&went[..], [Method::TabFocus(to)] if to.tab_id == "tab_2"));
}

#[test]
fn a_tab_held_over_another_one_brings_that_to_the_front_and_goes_into_it() {
    let mut shell = shell();
    let (from, over) = (middle(tab(&shell, "tab_1")), middle(tab(&shell, "tab_2")));
    mouse(&mut shell, DOWN, from);
    let pane = middle(area(&shell, "pane_2"));
    mouse(&mut shell, DRAG, pane);
    assert_eq!(field(&compose_shown(&mut shell, 120, 30)), None, "a tab can't go into itself");
    mouse(&mut shell, DRAG, over);
    let now = std::time::Instant::now();
    assert_eq!(asked(&shell.tick_selection_autoscroll(now)), []);
    let later = now + std::time::Duration::from_millis(600);
    let went = asked(&shell.tick_selection_autoscroll(later));
    assert!(matches!(&went[..], [Method::TabFocus(to)] if to.tab_id == "tab_2"));
    assert_eq!(asked(&shell.tick_selection_autoscroll(later)), [], "once");

    draws(&mut shell, "tab_2", 2);
    let whole = area(&shell, "pane_3");
    let at = (whole.x + whole.width / 2, whole.bottom() - 2);
    mouse(&mut shell, DRAG, at);
    let went = asked(&mouse(&mut shell, UP, at));
    assert_eq!(went, [join("tab_1", "tab_2", Some("pane_3"), PaneDirection::Down)]);
}

#[test]
fn a_tab_dropped_on_its_own_pane_stays_and_says_why() {
    let mut shell = shell();
    let (from, at) = (middle(tab(&shell, "tab_1")), middle(area(&shell, "pane_2")));
    mouse(&mut shell, DOWN, from);
    mouse(&mut shell, DRAG, at);
    assert_eq!(asked(&mouse(&mut shell, UP, at)), []);
    let notice = shell.visible_endpoint_notice.as_ref().unwrap();
    assert!(notice.title.contains("a tab can't go into itself"), "{}", notice.title);
}

#[test]
fn a_pane_goes_by_its_row_and_a_click_on_the_row_does_what_it_did() {
    let mut shell = shell();
    let row = |shell: &ClientShellState| {
        let mut rows = shell.hits.tree_rows.iter();
        let (rect, _) = rows
            .find(|(_, id)| matches!(&id.target, ClientNavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_2"))
            .unwrap();
        (rect.x + 4, rect.y)
    };
    let from = row(&shell);
    let went = asked(&mouse(&mut shell, DOWN, from));
    assert!(matches!(&went[..], [Method::PaneFocus(to)] if to.pane_id == "pane_2"));
    assert_eq!(asked(&mouse(&mut shell, DRAG, (from.0 + 1, from.1))), []);
    assert_eq!(asked(&mouse(&mut shell, UP, (from.0 + 1, from.1))), []);

    compose_shown(&mut shell, 120, 30);
    let target = area(&shell, "pane_1");
    let at = (target.x + target.width / 2, target.y + 1);
    mouse(&mut shell, DOWN, from);
    mouse(&mut shell, DRAG, at);
    assert!(told(&compose_shown(&mut shell, 120, 30)).contains("above name of pane_1"));
    let step = PaneStepParams {
        pane_id: Some("pane_2".into()),
        direction: PaneDirection::Up,
        beside_pane_id: Some("pane_1".into()),
        focus: true,
    };
    assert_eq!(asked(&mouse(&mut shell, UP, at)), [Method::PaneStep(step)]);
}

#[test]
fn a_key_ends_the_drag_and_reaches_no_program() {
    for (key, next) in [(&b"\x1b[27u"[..], &b"y"[..]), (b"x", b"y\rls")] {
        let mut shell = shell();
        let (from, at) = (middle(tab(&shell, "tab_2")), middle(area(&shell, "pane_2")));
        mouse(&mut shell, DOWN, from);
        mouse(&mut shell, DRAG, at);
        assert!(shell.marked_place().is_some());
        assert_eq!(asked(&shell.handle_input_bytes(key)), []);
        assert_eq!(field(&compose_shown(&mut shell, 120, 30)), None);
        assert_eq!(asked(&mouse(&mut shell, UP, at)), []);
        let told = shell.visible_endpoint_notice.is_some();
        assert_eq!(told, key == b"x", "Esc is only for the drag");
        let typed = shell.handle_input_bytes(next).requests;
        let [ClientMessage::ClientShellPaneInput { events, .. }] = &typed[..] else { panic!("{typed:?}") };
        assert_eq!(events.len(), if told { 2 } else { 1 }, "the next line is for the program");
    }
}

#[test]
fn the_keys_of_a_pane_move_it_one_step_and_an_edge_is_said() {
    use crate::api::schema::ResponseResult;
    let mut shell = shell();
    let out = shell.handle_input_bytes(b"\x02L");
    let step = PaneStepParams {
        pane_id: Some("pane_1".into()),
        direction: PaneDirection::Right,
        beside_pane_id: None,
        focus: false,
    };
    assert_eq!(asked(&out), [Method::PaneStep(step)]);
    let [ClientShellAction::Endpoint { request, .. }] = &out.actions[..] else { unreachable!() };
    let answer: ResponseResult = serde_json::from_value(serde_json::json!({
        "type": "pane_move",
        "move_result": {
            "changed": false, "reason": "edge", "previous_pane_id": "pane_1",
            "previous_workspace_id": "ws_1", "previous_tab_id": "tab_1", "focused_pane_id": "pane_1",
            "pane": {
                "pane_id": "pane_1", "terminal_id": "t1", "workspace_id": "ws_1", "tab_id": "tab_1",
                "focused": true, "agent_status": "unknown", "revision": 1,
            },
            "target_layout": {
                "workspace_id": "ws_1", "tab_id": "tab_1", "zoomed": false, "focused_pane_id": "pane_1",
                "area": {"x": 0, "y": 0, "width": 9, "height": 9}, "panes": [], "splits": [],
            },
        },
    }))
    .unwrap();
    shell.handle_endpoint_result("boot-1", &request.id, Ok(answer));
    assert_eq!(shell.visible_endpoint_notice.as_ref().unwrap().title, "Already at the right");
}

/// The place for the first tab in the second one, which is in front.
fn placing() -> ClientShellState {
    let mut shell = shell();
    let moved = crate::client::shell::tab_place::Moved::Tab((ClientEndpointId::Local, "tab_1".into()));
    shell.open_place(moved, (ClientEndpointId::Local, "tab_2".into()), &mut ClientShellInput::default());
    draws(&mut shell, "tab_2", 2);
    shell
}

#[test]
fn what_is_pasted_while_a_place_is_marked_goes_nowhere() {
    let paste = b"\x1b[200~rm x\n\x1b[201~";
    let mut shell = placing();
    shell.popup_terminal_id = Some("t9".into());
    assert_eq!(asked(&shell.handle_input_bytes(paste)), []);
    assert!(shell.overlay.is_some());

    let mut shell = self::shell();
    let (from, at) = (middle(tab(&shell, "tab_2")), middle(area(&shell, "pane_2")));
    mouse(&mut shell, DOWN, from);
    mouse(&mut shell, DRAG, at);
    assert_eq!(asked(&shell.handle_input_bytes(paste)), []);
    assert!(shell.marked_place().is_none(), "it ended the drag");
}

#[test]
fn the_place_goes_when_its_tab_does() {
    let mut shell = placing();
    let mut without = core("tab_2", 3);
    without.tabs.remove(0);
    without.panes.drain(..2);
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(without));
    let mut shown = shell.pane_surface.clone().unwrap();
    (shown.projection_revision, shown.surface_revision) = (3, 3);
    shell.set_pane_surface(shown);
    compose_shown(&mut shell, 120, 30);
    assert!(shell.overlay.is_none());
    assert!(!shell.handle_input_bytes(b"y").requests.is_empty(), "keys are for the program again");
}

#[test]
fn a_zoomed_tab_shows_all_its_panes_before_one_is_chosen() {
    let mut shell = shell();
    let mut zoomed = core("tab_2", 2);
    zoomed.tabs[0].zoomed = true;
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(zoomed));
    let mut out = ClientShellInput::default();
    let moved = crate::client::shell::tab_place::Moved::Tab((ClientEndpointId::Local, "tab_2".into()));
    shell.open_place(moved, (ClientEndpointId::Local, "tab_1".into()), &mut out);
    let went = asked(&out);
    let [Method::TabFocus(_), Method::PaneZoom(zoom)] = &went[..] else { panic!("{went:?}") };
    assert_eq!(zoom.mode, crate::api::schema::PaneZoomMode::Off);
    assert_eq!(zoom.pane_id.as_deref(), Some("pane_1"));
}
