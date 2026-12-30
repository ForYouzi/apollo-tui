//! A local snapshot of safe sidebar fields; inspecting never requests pane focus.
use super::*;

#[derive(Debug)]
pub(super) struct Inspection {
    pub lines: Vec<String>,
    pub scroll: u16,
    // Only the allowlisted About snapshot may be copied, never sidebar details.
    pub about: bool,
    pub copy_sent: Option<bool>,
    pub max_scroll: u16,
}

impl ClientShellState {
    pub(super) fn open_about(&mut self) {
        use crate::about::{Report, Runtime};
        let endpoint = self.endpoints.iter().find(|e| {
            e.endpoint_id == self.active_endpoint_id && e.status == ClientEndpointStatus::Online
                && e.snapshot_generation == self.active_snapshot_generation
                && e.snapshot_generation.is_some()
        });
        let mut runtime = Runtime::default();
        let mut connection = "Offline";
        if let Some((e, snap)) = endpoint.and_then(|e| e.snapshot.as_deref().map(|s| (e, s))) {
            connection = if e.endpoint_id.is_local() && self.config.local_process {
                "Local"
            } else {
                "SSH"
            };
            let version = e
                .server_version
                .as_ref()
                .filter(|(g, _)| Some(*g) == e.snapshot_generation);
            runtime = Runtime::connected(version.map(|(_, v)| v.as_str()), version.map(|_| true));
            runtime.workspaces = Some(snap.workspaces.len());
            runtime.tabs = Some(snap.tabs.len());
            runtime.panes = Some(snap.panes.len());
            runtime.active_agents = Some(snap.agents.len());
            runtime.background_agents = e.facts.as_ref().map(|f| f.detached_agents.len());
        }
        let report = Report::new(self.config.update_channel, self.config_diagnostic.is_some(), self.last_composed_size, connection, runtime);
        self.overlay = Some(ClientShellOverlay::Inspection(Inspection {
            lines: report.lines(), scroll: 0, about: true, copy_sent: None, max_scroll: 0,
        }));
    }

    pub(crate) fn clipboard_result(&mut self, sent: bool) -> bool {
        if let Some(ClientShellOverlay::Inspection(view)) = self.overlay.as_mut() {
            if view.about {
                view.copy_sent = Some(sent);
                return true;
            }
        }
        sent && self.show_copy_feedback(std::time::Instant::now())
    }

    pub(super) fn inspect_sidebar_entry(&mut self, out: &mut ClientShellInput) {
        let id = self.tree.selected.as_ref().or(self.tree.index_preview.as_ref())
            .or_else(|| self.tree.focus.as_ref().map(|focus| &focus.id));
        let Some(id) = id.filter(|id| id.current(self)) else { return; };
        let ClientNavigatorTarget::Pane { endpoint_id, pane_id } = &id.target else { return; };
        let Some(endpoint) = self.endpoints.iter().find(|e| &e.endpoint_id == endpoint_id) else { return; };
        if id.detached {
            let Some(agent) = endpoint.facts.as_deref().and_then(|facts| facts.detached_agents.iter().find(|agent| &agent.terminal_id == pane_id)) else { return; };
            let lines = vec!["Sidebar details (snapshot)".into(), String::new(),
                format!("Apollo name: {}", agent.name.as_deref().unwrap_or("Unnamed agent")),
                format!("Native session: {}{}", tree::pane_details::session_name(agent.native_session_name.as_deref()),
                    reported_suffix(tree::pane_details::detached_fallback(agent))),
                format!("Workspace: {}", tree::pane_details::detached_workspace(endpoint, agent)),
                format!("Terminal: {}", agent.terminal_id)];
            self.open_inspection_lines(lines, out);
            return;
        }
        let Some(snapshot) = endpoint.snapshot.as_deref() else { return; };
        let facts = endpoint.facts.as_deref();
        let child = snapshot.agents.iter().find(|a| &a.pane_id == pane_id && !a.has_pane());
        if let Some(agent) = child {
            let workspace = snapshot.workspaces.iter().find(|w| w.workspace_id == agent.workspace_id);
            let starter = families::starter_of(facts, agent).map(|starter| starter.name.as_str());
            let lines = vec!["Sidebar details (snapshot)".into(), String::new(),
                format!("Apollo name: {}", agent.name.as_deref().unwrap_or("Unnamed agent")),
                format!("From: {}", starter.unwrap_or("Unknown")),
                format!("Native session: {}{}", tree::pane_details::native_name(endpoint, pane_id),
                    reported_suffix(tree::pane_details::agent_fallback(endpoint, agent))),
                format!("Workspace: {}", workspace.map_or("Workspace unavailable", |w| w.label.as_str())),
                format!("Terminal: {pane_id}")];
            self.open_inspection_lines(lines, out);
            return;
        }
        let Some(pane) = snapshot.panes.iter().find(|p| &p.pane_id == pane_id) else { return; };
        let workspace = snapshot.workspaces.iter().find(|w| w.workspace_id == pane.workspace_id)
            .map(|w| w.label.as_str()).unwrap_or("Workspace unavailable");
        let agent = snapshot.agents.iter().find(|a| &a.pane_id == pane_id);
        let mut lines = vec!["Sidebar details (snapshot)".to_owned(), String::new()];
        if let Some(agent) = agent {
            lines.push(format!("Apollo name: {}", agent.name.as_deref().unwrap_or("Unnamed agent")));
            lines.push(format!("Native session: {}{}", tree::pane_details::native_name(endpoint, pane_id),
                reported_suffix(tree::pane_details::agent_fallback(endpoint, agent))));
        } else {
            lines.push(format!("Terminal: {}", tree::pane_details::terminal_name(pane)));
            lines.push(tree::TerminalDetail::from_endpoint(endpoint, pane_id).text);
        }
        lines.push(format!("Workspace: {workspace}"));
        lines.push(format!("Pane: {pane_id}"));
        lines.push(format!("Tab: {}", pane.tab_id));
        self.open_inspection_lines(lines, out);
    }

    fn open_inspection_lines(&mut self, mut lines: Vec<String>, out: &mut ClientShellInput) {
        // Presentation data is not executable terminal input; remove controls even from old peers.
        for line in &mut lines {
            *line = line.chars().filter(|c| !c.is_control() && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).take(4096).collect();
        }
        self.overlay = Some(ClientShellOverlay::Inspection(Inspection { lines, scroll: 0, about: false, copy_sent: None, max_scroll: 4096 }));
        out.repaint = true;
    }
}

fn reported_suffix(fallback: Option<&str>) -> String {
    fallback.map_or_else(String::new, |name| format!(" · reported: {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v022_inspection_handles_detached_and_missing_command_metadata() {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        let snapshot = super::super::tests::snapshot();
        let mut facts = crate::protocol::endpoint::SessionFacts::default();
        facts.terminal_commands.insert("pane_1".into(), crate::api::schema::TerminalCommandInfo {
            state: crate::api::schema::TerminalCommandStatus::Running, executable: None, elapsed_ms: 10,
        });
        facts.detached_agents.push(crate::api::schema::DetachedAgentInfo {
            terminal_id: "detached-one".into(), name: Some("Background agent".into()), agent: Some("claude".into()),
            display_agent: None, title: None, agent_status: "working".into(), cwd: "/repo".into(),
            origin_workspace_id: Some("ws_1".into()), origin_tab_label: None, origin_pane_id: None,
            agent_session: None, native_session_name: Some("Native background".into()), detached_at_unix_ms: 0,
        });
        shell.install_endpoint_snapshot(&ClientEndpointId::Local, 1, crate::protocol::endpoint::EndpointSnapshot { core: snapshot, session_facts: Some(facts) }, true);
        shell.sidebar_collapsed = false;
        let _ = shell.compose(110, 30);
        let mut out = ClientShellInput::default();
        shell.inspect_sidebar_entry(&mut out);
        let Some(ClientShellOverlay::Inspection(view)) = shell.overlay.as_ref() else { panic!("terminal inspection"); };
        assert!(view.lines.iter().any(|line| line == "Command unavailable"));
        shell.overlay = None;
        shell.tree.index_preview = Some(tree::TreeId::detached_agent(&shell.endpoints[0], "detached-one"));
        shell.inspect_sidebar_entry(&mut out);
        let Some(ClientShellOverlay::Inspection(view)) = shell.overlay.as_ref() else { panic!("detached inspection"); };
        assert!(view.lines.iter().any(|line| line.contains("Native background")));
        assert!(out.actions.is_empty());
    }

    #[test]
    fn inspection_keeps_native_session_and_notes_the_reported_fallback() {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        let mut snapshot = super::super::tests::snapshot();
        snapshot.agents.push(crate::protocol::ClientShellAgent {
            pane_id: "pane_1".into(), workspace_id: "ws_1".into(), tab_id: "tab_1".into(),
            name: Some("builder".into()), display_agent: None, agent: Some("claude".into()),
            title: Some("Fix login".into()), terminal_title: None, terminal_title_stripped: None,
            agent_status: crate::api::schema::AgentStatus::Working, state_change_seq: 1,
            state_labels: Vec::new(), tokens: Vec::new(), focused: true,
        });
        let mut facts = crate::protocol::endpoint::SessionFacts::default();
        facts.detached_agents.push(crate::api::schema::DetachedAgentInfo {
            terminal_id: "detached-one".into(), name: Some("Background agent".into()), agent: Some("claude".into()),
            display_agent: None, title: Some("Reported bg".into()), agent_status: "working".into(), cwd: "/repo".into(),
            origin_workspace_id: Some("ws_1".into()), origin_tab_label: None, origin_pane_id: None,
            agent_session: None, native_session_name: None, detached_at_unix_ms: 0,
        });
        shell.install_endpoint_snapshot(&ClientEndpointId::Local, 1, crate::protocol::endpoint::EndpointSnapshot { core: snapshot, session_facts: Some(facts) }, true);
        shell.sidebar_collapsed = false;
        let _ = shell.compose(110, 30);
        let mut out = ClientShellInput::default();
        shell.inspect_sidebar_entry(&mut out);
        let Some(ClientShellOverlay::Inspection(view)) = shell.overlay.as_ref() else { panic!("agent inspection"); };
        assert!(view.lines.iter().any(|line| line == "Native session: Session name unavailable · reported: Fix login"), "{:?}", view.lines);
        shell.overlay = None;
        shell.tree.index_preview = Some(tree::TreeId::detached_agent(&shell.endpoints[0], "detached-one"));
        shell.inspect_sidebar_entry(&mut out);
        let Some(ClientShellOverlay::Inspection(view)) = shell.overlay.as_ref() else { panic!("detached inspection"); };
        assert!(view.lines.iter().any(|line| line == "Native session: Session name unavailable · reported: Reported bg"), "{:?}", view.lines);
    }

    #[test]
    fn inspection_native_name_wins_over_reported_title_without_suffix() {
        for (native, expected) in [(Some("Native"), "Native"), (Some(""), "Unnamed session")] {
            let mut shell = ClientShellState::new(ClientShellConfig::from_config(
                &crate::config::Config::default(),
            ));
            let mut snapshot = super::super::tests::snapshot();
            snapshot.agents.push(crate::protocol::ClientShellAgent {
                pane_id: "pane_1".into(), workspace_id: "ws_1".into(), tab_id: "tab_1".into(),
                name: Some("builder".into()), display_agent: None, agent: Some("claude".into()),
                title: Some("Fix login".into()), terminal_title: None, terminal_title_stripped: None,
                agent_status: crate::api::schema::AgentStatus::Working, state_change_seq: 1,
                state_labels: Vec::new(), tokens: Vec::new(), focused: true,
            });
            let mut facts = crate::protocol::endpoint::SessionFacts::default();
            facts.agent_details.insert("pane_1".into(), crate::api::schema::AgentDetails { native_name: native.map(str::to_owned) });
            facts.detached_agents.push(crate::api::schema::DetachedAgentInfo {
                terminal_id: "detached-one".into(), name: Some("Background agent".into()), agent: Some("claude".into()),
                display_agent: None, title: Some("Reported bg".into()), agent_status: "working".into(), cwd: "/repo".into(),
                origin_workspace_id: Some("ws_1".into()), origin_tab_label: None, origin_pane_id: None,
                agent_session: None, native_session_name: native.map(str::to_owned), detached_at_unix_ms: 0,
            });
            shell.install_endpoint_snapshot(&ClientEndpointId::Local, 1, crate::protocol::endpoint::EndpointSnapshot { core: snapshot, session_facts: Some(facts) }, true);
            shell.sidebar_collapsed = false;
            let _ = shell.compose(110, 30);
            let mut out = ClientShellInput::default();
            shell.inspect_sidebar_entry(&mut out);
            let Some(ClientShellOverlay::Inspection(view)) = shell.overlay.as_ref() else { panic!("agent inspection"); };
            let native_line = format!("Native session: {expected}");
            assert!(view.lines.contains(&native_line), "{:?}", view.lines);
            assert!(!view.lines.iter().any(|line| line.contains("· reported:")), "{:?}", view.lines);
            shell.overlay = None;
            shell.tree.index_preview = Some(tree::TreeId::detached_agent(&shell.endpoints[0], "detached-one"));
            shell.inspect_sidebar_entry(&mut out);
            let Some(ClientShellOverlay::Inspection(view)) = shell.overlay.as_ref() else { panic!("detached inspection"); };
            assert!(view.lines.contains(&native_line), "{:?}", view.lines);
            assert!(!view.lines.iter().any(|line| line.contains("· reported:")), "{:?}", view.lines);
        }
    }

    #[test]
    fn v022_inspection_shows_safe_full_fields_without_redirecting_input() {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        let mut snapshot = super::super::tests::snapshot();
        snapshot.panes[0].label = Some("A long terminal name for safe inspection".into());
        shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 1, Box::new(snapshot));
        shell.sidebar_collapsed = false;
        let _ = shell.compose(110, 30);
        let before = shell.snapshot.as_ref().unwrap().focused_pane_id.clone();
        let mut out = ClientShellInput::default();
        shell.inspect_sidebar_entry(&mut out);
        assert!(out.actions.is_empty());
        assert_eq!(shell.snapshot.as_ref().unwrap().focused_pane_id, before);
        let Some(ClientShellOverlay::Inspection(view)) = shell.overlay.as_ref() else { panic!("inspection overlay"); };
        assert!(view.lines.iter().any(|line| line.contains("A long terminal name for safe inspection")));
        assert!(view.lines.iter().any(|line| line == "Command unavailable"));
    }
}
