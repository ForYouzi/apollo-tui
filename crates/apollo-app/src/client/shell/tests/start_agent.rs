//! Starting an agent from the list of those that the machine has.
use super::*;
use crate::api::schema::{Method, ResponseResult};
use crate::protocol::endpoint::{EndpointSnapshot, InstalledAgents, SessionFacts};

struct Window {
    shell: ClientShellState,
    size: (u16, u16),
}

impl Window {
    fn new() -> Self {
        let config = ClientShellConfig::from_config_for(&legacy_shell_config(), true);
        let mut window = Self {
            shell: ClientShellState::new(config),
            size: (106, 30),
        };
        window.answer(None);
        window.shell.set_pane_surface(surface());
        window
    }

    fn answer(&mut self, installed_agents: Option<InstalledAgents>) {
        let core = snapshot();
        let facts = SessionFacts {
            installed_agents,
            ..Default::default()
        };
        let snapshot = EndpointSnapshot {
            core,
            session_facts: Some(facts),
        };
        self.shell
            .install_endpoint_snapshot(&ClientEndpointId::Local, 1, snapshot, true);
    }

    fn finds(&mut self, names: &[&str]) {
        let names = names.iter().map(|name| (*name).to_owned()).collect();
        self.answer(Some(InstalledAgents::Found(names)));
    }

    fn draw(&mut self) -> String {
        let frame = self.shell.compose(self.size.0, self.size.1).unwrap();
        let text = frame_rows(&frame).join("\n");
        present_shell_test_frame(&mut self.shell, frame);
        text
    }

    /// The requests that these keys lead to, after which the picture is drawn again.
    fn keys(&mut self, keys: &str) -> Vec<Method> {
        let out = self.shell.handle_input_bytes(keys.as_bytes());
        assert!(out.requests.is_empty(), "keys reached a pane: {keys:?}");
        self.draw();
        methods(out.actions)
    }

    fn open(&mut self) -> Vec<Method> {
        self.draw();
        self.keys("\x02C")
    }
}

fn methods(actions: Vec<ClientShellAction>) -> Vec<Method> {
    let method = |action| match action {
        ClientShellAction::Endpoint { request, .. } => Some(request.method),
        _ => None,
    };
    actions.into_iter().filter_map(method).collect()
}

#[test]
fn the_list_asks_the_machine_and_shows_the_installed_agents_first() {
    let mut window = Window::new();
    assert!(matches!(window.open()[..], [Method::AgentFindInstalled(_)]));
    let asked = window.draw();
    assert!(
        asked.contains("Looking for the agents on this machine…"),
        "{asked}"
    );
    assert!(!asked.contains("start in a new tab"), "{asked}");
    assert!(
        window.keys("\r").is_empty(),
        "there is nothing to start yet"
    );

    window.finds(&["pi", "claude"]);
    let list = window.draw();
    let at = |text: &str| {
        list.find(text)
            .unwrap_or_else(|| panic!("no {text:?} in\n{list}"))
    };
    assert!(at("2 installed") < at("INSTALLED"));
    assert!(at("Claude Code") < at("Pi "), "{list}");
    assert!(at("Pi ") < at("NOT INSTALLED"));
    assert!(at("NOT INSTALLED") < at("Codex"));
    assert!(
        list.contains("↵ start in a new tab   ^W in a new workspace"),
        "{list}"
    );
    assert!(!list.contains("prefix"), "{list}");

    window.answer(Some(InstalledAgents::Unknown));
    let unknown = window.draw();
    assert!(
        unknown.contains("did not say which agents it finds"),
        "{unknown}"
    );
}

#[test]
fn an_agent_starts_in_the_tab_that_is_made_for_it() {
    let mut window = Window::new();
    window.finds(&["claude", "codex"]);
    window.open();
    window.keys("\x1b[B");
    let made = window.shell.handle_input_bytes(b"\r");
    assert!(window.shell.overlay.is_none());
    let [ClientShellAction::Endpoint { request, .. }] = &made.actions[..] else {
        panic!("one request: {:?}", made.actions);
    };
    let Method::TabCreate(tab) = &request.method else {
        panic!("a new tab: {:?}", request.method);
    };
    assert_eq!(tab.workspace_id.as_deref(), Some("ws_1"));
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
    let (_, next) = window
        .shell
        .handle_endpoint_result("boot-1", &request.id, Ok(made));
    let next = methods(next);
    let [Method::AgentLaunch(launch)] = &next[..] else {
        panic!("the agent starts there: {next:?}");
    };
    assert_eq!(
        (launch.pane_id.as_str(), launch.kind.as_str()),
        ("pane_7", "codex")
    );
}

#[test]
fn a_new_workspace_has_the_folder_of_the_current_one() {
    let mut window = Window::new();
    window.finds(&["claude"]);
    window.open();
    let made = window.keys("\x17");
    let [Method::WorkspaceCreate(workspace)] = &made[..] else {
        panic!("a new workspace: {made:?}");
    };
    assert_eq!(workspace.source_workspace_id.as_deref(), Some("ws_1"));
    assert_eq!(workspace.cwd.as_deref(), Some("/repo"));
}

#[test]
fn only_installed_agents_can_be_chosen() {
    let mut window = Window::new();
    window.finds(&["claude"]);
    window.open();
    window.keys("codex");
    let list = window.draw();
    assert!(
        list.contains("NOT INSTALLED") && !list.contains("Claude Code"),
        "{list}"
    );
    assert!(!list.contains("start in a new tab"), "{list}");
    assert!(window.keys("\r").is_empty());
    assert!(window.shell.overlay.is_some());
    window.keys("\x1b");
    assert!(window.shell.overlay.is_none());
}

#[test]
fn a_narrow_window_uses_short_words() {
    let mut window = Window::new();
    window.size = (50, 26);
    window.finds(&["claude"]);
    window.open();
    let list = window.draw();
    assert!(list.contains("↵ new tab   ^W new workspace"), "{list}");
}
