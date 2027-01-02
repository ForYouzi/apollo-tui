use std::path::PathBuf;

use crate::api::schema::{
    EventData, EventEnvelope, EventKind, ResponseResult, TabCreateParams, TabDetachCloseParams,
    TabListParams, TabMoveParams, TabRenameParams, TabTarget,
};
use crate::app::{App, Mode};

use super::responses::{encode_error, encode_success};

/// How long closing a tab looks for agents in it. Terminals that core can't list by then go on.
pub(in crate::app) const LOOK_FOR_AGENTS: std::time::Duration = std::time::Duration::from_secs(3);

impl App {
    pub(super) fn handle_tab_list(&mut self, id: String, params: TabListParams) -> String {
        let tabs = if let Some(workspace_id) = params.workspace_id {
            let Some(ws_idx) = self.parse_workspace_id(&workspace_id) else {
                return workspace_not_found(id, &workspace_id);
            };
            let Some(_) = self.state.workspaces.get(ws_idx) else {
                return workspace_not_found(id, &workspace_id);
            };
            self.tab_list_info(ws_idx)
        } else {
            let mut tabs = Vec::new();
            for (ws_idx, ws) in self.state.workspaces.iter().enumerate() {
                for tab_idx in 0..ws.tabs.len() {
                    if let Some(tab) = self.tab_info(ws_idx, tab_idx) {
                        tabs.push(tab);
                    }
                }
            }
            tabs
        };

        encode_success(id, ResponseResult::TabList { tabs })
    }

    pub(super) fn handle_tab_get(&mut self, id: String, target: TabTarget) -> String {
        let Some((ws_idx, tab_idx)) = self.parse_tab_id(&target.tab_id) else {
            return tab_not_found(id, &target.tab_id);
        };
        let Some(tab) = self.tab_info(ws_idx, tab_idx) else {
            return tab_not_found(id, &target.tab_id);
        };

        encode_success(id, ResponseResult::TabInfo { tab })
    }

    pub(super) fn handle_tab_create(&mut self, id: String, params: TabCreateParams) -> String {
        let TabCreateParams {
            workspace_id,
            cwd,
            focus,
            label,
            env,
        } = params;
        let ws_idx = if let Some(workspace_id) = workspace_id {
            let Some(ws_idx) = self.parse_workspace_id(&workspace_id) else {
                return workspace_not_found(id, &workspace_id);
            };
            ws_idx
        } else if let Some(active) = self.state.active {
            active
        } else {
            return encode_error(id, "workspace_not_found", "no active workspace");
        };
        let cwd = cwd.map(PathBuf::from).unwrap_or_else(|| {
            self.resolve_new_terminal_cwd(self.focused_pane_cwd_in_workspace(ws_idx))
        });
        let (rows, cols) = self.state.new_pane_size(crate::ui::NewPanePlacement::Alone);
        let default_shell = self.state.default_shell.clone();
        let scrollback_limit_bytes = self.state.pane_scrollback_limit_bytes;
        let host_terminal_theme = self.state.host_terminal_theme;
        let host_terminal_appearance = self.pane_host_terminal_appearance();
        let extra_env = match super::env::normalize_launch_env(env) {
            Ok(env) => env,
            Err((code, message)) => return encode_error(id, &code, message),
        };
        crate::engine::comes(|coming| coming.name.clone_from(&label));
        let result = self
            .state
            .workspaces
            .get_mut(ws_idx)
            .ok_or_else(|| std::io::Error::other("workspace disappeared"))
            .and_then(|ws| {
                ws.create_tab(
                    rows,
                    cols,
                    cwd,
                    scrollback_limit_bytes,
                    host_terminal_theme,
                    host_terminal_appearance,
                    crate::pane::PaneShellConfig::new(&default_shell, self.state.shell_mode),
                    extra_env,
                )
            });
        match result {
            Ok((tab_idx, terminal, runtime)) => {
                self.terminal_runtimes.insert(terminal.id.clone(), runtime);
                self.state.terminals.insert(terminal.id.clone(), terminal);
                self.state.remove_alias_shadowed_by_new_pane(
                    self.state.workspaces[ws_idx].tabs[tab_idx].root_pane,
                );
                if let Some(label) = label {
                    if let Some(tab) = self
                        .state
                        .workspaces
                        .get_mut(ws_idx)
                        .and_then(|ws| ws.tabs.get_mut(tab_idx))
                    {
                        tab.set_custom_name(label);
                    }
                }
                if focus {
                    self.state.switch_workspace_tab(ws_idx, tab_idx);
                    self.state.mode = Mode::Terminal;
                }
                self.schedule_session_save();
                self.emit_tab_created_events(ws_idx, tab_idx);
                encode_success(
                    id,
                    self.tab_created_result(ws_idx, tab_idx)
                        .expect("new tab should produce a complete create response"),
                )
            }
            Err(err) => encode_error(id, "tab_create_failed", err.to_string()),
        }
    }

    pub(super) fn handle_tab_focus(&mut self, id: String, target: TabTarget) -> String {
        let Some((ws_idx, tab_idx)) = self.parse_tab_id(&target.tab_id) else {
            return tab_not_found(id, &target.tab_id);
        };
        self.state.switch_workspace_tab(ws_idx, tab_idx);
        let tab = self.tab_info(ws_idx, tab_idx).unwrap();

        encode_success(id, ResponseResult::TabInfo { tab })
    }

    pub(super) fn handle_tab_rename(&mut self, id: String, params: TabRenameParams) -> String {
        let Some((ws_idx, tab_idx)) = self.parse_tab_id(&params.tab_id) else {
            return tab_not_found(id, &params.tab_id);
        };
        let Some(tab) = self
            .state
            .workspaces
            .get_mut(ws_idx)
            .and_then(|ws| ws.tabs.get_mut(tab_idx))
        else {
            return tab_not_found(id, &params.tab_id);
        };
        tab.set_custom_name(params.label.clone());
        self.schedule_session_save();
        self.emit_event(EventEnvelope {
            event: EventKind::TabRenamed,
            data: EventData::TabRenamed {
                tab_id: self.public_tab_id(ws_idx, tab_idx).unwrap(),
                workspace_id: self.public_workspace_id(ws_idx),
                label: params.label,
            },
        });
        let tab = self.tab_info(ws_idx, tab_idx).unwrap();

        encode_success(id, ResponseResult::TabInfo { tab })
    }

    pub(super) fn handle_tab_move(&mut self, id: String, params: TabMoveParams) -> String {
        let Some((ws_idx, tab_idx)) = self.parse_tab_id(&params.tab_id) else {
            return tab_not_found(id, &params.tab_id);
        };
        let Some(ws) = self.state.workspaces.get(ws_idx) else {
            return tab_not_found(id, &params.tab_id);
        };
        if params.insert_index > ws.tabs.len() {
            return encode_error(
                id,
                "tab_move_failed",
                format!("insert_index {} is out of bounds", params.insert_index),
            );
        }

        let tab_id = self
            .public_tab_id(ws_idx, tab_idx)
            .unwrap_or_else(|| crate::workspace::public_tab_id_for_number(&ws.id, tab_idx + 1));
        let workspace_id = self.public_workspace_id(ws_idx);
        let insert_index = params.insert_index;
        let moved = self
            .state
            .workspaces
            .get_mut(ws_idx)
            .is_some_and(|ws| ws.move_tab(tab_idx, insert_index));
        let tabs = self.tab_list_info(ws_idx);
        if moved {
            self.schedule_session_save();
            self.emit_event(EventEnvelope {
                event: EventKind::TabMoved,
                data: EventData::TabMoved {
                    tab_id,
                    workspace_id,
                    insert_index,
                    tabs: tabs.clone(),
                },
            });
        }

        encode_success(id, ResponseResult::TabList { tabs })
    }

    pub(super) fn handle_tab_close(&mut self, id: String, target: TabTarget) -> String {
        let Some((ws_idx, tab_idx)) = self.parse_tab_id(&target.tab_id) else {
            return tab_not_found(id, &target.tab_id);
        };
        let Some(tab_id) = self.public_tab_id(ws_idx, tab_idx) else {
            return tab_not_found(id, &target.tab_id);
        };
        if let Some(seen) = self.seen_of_mixed_tab(ws_idx, tab_idx) {
            return match self.close_seen_panes(&id, ws_idx, &seen) {
                Ok(()) => encode_success(id, ResponseResult::Ok {}),
                Err(answer) => answer,
            };
        }
        let workspace_id = self.public_workspace_id(ws_idx);
        let Some(ws) = self.state.workspaces.get(ws_idx) else {
            return tab_not_found(id, &target.tab_id);
        };
        let closes_workspace = ws.tabs.len() <= 1;
        let terminal_ids = self.state.terminal_ids_for_tab(ws_idx, tab_idx);
        let pane_ids = ws
            .tabs
            .get(tab_idx)
            .map(|tab| tab.layout.pane_ids())
            .unwrap_or_default();

        if closes_workspace {
            if self.state.confirm_implicit_worktree_group_close(ws_idx) {
                return encode_error(
                    id,
                    "confirmation_required",
                    "closing this tab would close a worktree group",
                );
            }
            let workspace = self.workspace_info(ws_idx);
            self.state.closed_whole.insert(tab_id.clone());
            self.state.selected = ws_idx;
            self.state.close_selected_workspace();
            self.state.remove_plugin_pane_records(pane_ids);
            self.shutdown_detached_terminal_runtimes();
            self.emit_event(EventEnvelope {
                event: EventKind::TabClosed,
                data: EventData::TabClosed {
                    tab_id,
                    workspace_id: workspace_id.clone(),
                },
            });
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceClosed,
                data: EventData::WorkspaceClosed {
                    workspace_id,
                    workspace: Some(workspace),
                },
            });
            return encode_success(id, ResponseResult::Ok {});
        }

        self.state.closed_whole.insert(tab_id.clone());
        let Some(ws) = self.state.workspaces.get_mut(ws_idx) else {
            return tab_not_found(id, &target.tab_id);
        };
        if !ws.close_tab(tab_idx) {
            return encode_error(
                id,
                "tab_close_failed",
                format!("tab {} could not be closed", target.tab_id),
            );
        }
        self.state.remove_plugin_pane_records(pane_ids);
        self.state.remove_unattached_terminal_ids(terminal_ids);
        self.shutdown_detached_terminal_runtimes();
        self.schedule_session_save();
        self.emit_event(EventEnvelope {
            event: EventKind::TabClosed,
            data: EventData::TabClosed {
                tab_id,
                workspace_id,
            },
        });

        encode_success(id, ResponseResult::Ok {})
    }

    /// The panes of a tab that one sees in it, when others of it are seen on another machine.
    fn seen_of_mixed_tab(&self, ws_idx: usize, tab_idx: usize) -> Option<Vec<crate::layout::PaneId>> {
        let elsewhere = self.seen_elsewhere();
        let tab = self.state.workspaces.get(ws_idx)?.tabs.get(tab_idx)?;
        let all = tab.layout.pane_ids();
        let is_seen = |id: &crate::layout::PaneId| {
            tab.panes.get(id).is_none_or(|pane| !elsewhere.contains(&pane.attached_terminal_id))
        };
        let seen: Vec<_> = all.iter().copied().filter(is_seen).collect();
        (seen.len() < all.len()).then_some(seen)
    }

    /// The tab stays for the others, and is in no bar.
    fn close_seen_panes(&mut self, id: &str, ws_idx: usize, seen: &[crate::layout::PaneId]) -> Result<(), String> {
        if seen.is_empty() {
            let text = "all programs of this tab are shown on another machine; close them there";
            return Err(encode_error(id.to_owned(), "shown_elsewhere", text));
        }
        for pane in seen {
            if let Some(pane_id) = self.public_pane_id(ws_idx, *pane) {
                self.close_pane(id.to_owned(), &crate::api::schema::PaneTarget { pane_id })?;
            }
        }
        Ok(())
    }

    pub(super) fn handle_tab_detach_close(
        &mut self,
        id: String,
        params: TabDetachCloseParams,
    ) -> String {
        let Some((ws_idx, tab_idx)) = self.parse_tab_id(&params.tab_id) else {
            return tab_not_found(id, &params.tab_id);
        };
        let Some(tab_id) = self.public_tab_id(ws_idx, tab_idx) else {
            return tab_not_found(id, &params.tab_id);
        };
        let workspace_id = self.public_workspace_id(ws_idx);
        let Some(ws) = self.state.workspaces.get(ws_idx) else {
            return tab_not_found(id, &params.tab_id);
        };
        let seen = self.seen_of_mixed_tab(ws_idx, tab_idx);
        let closes_workspace = ws.tabs.len() <= 1 && seen.is_none();
        let terminal_ids = self.state.terminal_ids_for_tab(ws_idx, tab_idx);
        let pane_ids = seen.clone().unwrap_or_else(|| {
            ws.tabs.get(tab_idx).map(|tab| tab.layout.pane_ids()).unwrap_or_default()
        });

        let close_indices = if closes_workspace {
            if params.close_group {
                self.state.workspace_group_close_indices(ws_idx)
            } else {
                self.state.workspace_close_indices(ws_idx)
            }
        } else {
            Vec::new()
        };

        if closes_workspace
            && !params.close_group
            && self.state.confirm_implicit_worktree_group_close(ws_idx)
        {
            return encode_error(
                id,
                "confirmation_required",
                "closing this tab would close a worktree group",
            );
        }

        let candidate_panes: Vec<(usize, Option<String>, crate::layout::PaneId)> =
            if closes_workspace {
                close_indices
                    .iter()
                    .flat_map(|&idx| {
                        self.state
                            .workspaces
                            .get(idx)
                            .into_iter()
                            .flat_map(move |target_ws| {
                                target_ws.tabs.iter().flat_map(move |tab| {
                                    let custom_label = tab.custom_name.clone();
                                    tab.layout
                                        .pane_ids()
                                        .into_iter()
                                        .map(move |pane_id| (idx, custom_label.clone(), pane_id))
                                })
                            })
                    })
                    .collect()
            } else {
                let custom_label = self
                    .state
                    .workspaces
                    .get(ws_idx)
                    .and_then(|target_ws| target_ws.tabs.get(tab_idx))
                    .and_then(|tab| tab.custom_name.clone());
                pane_ids
                    .iter()
                    .copied()
                    .map(|pane_id| (ws_idx, custom_label.clone(), pane_id))
                    .collect()
            };

        let until = std::time::Instant::now() + LOOK_FOR_AGENTS;
        let detached_at_unix_ms = crate::app::agents::current_unix_ms();
        let mut newly_detached = Vec::new();
        for (target_ws_idx, origin_tab_label, pane_id) in candidate_panes {
            let Some(pane_state) = self
                .state
                .workspaces
                .get(target_ws_idx)
                .and_then(|ws| ws.pane_state(pane_id))
            else {
                continue;
            };
            let terminal_id = pane_state.attached_terminal_id.clone();
            let seen = pane_state.seen;
            let was = self.state.kind_of_pane(pane_id, pane_state);
            let should_detach = params.all_panes || self.has_to_go_on(&terminal_id, until);
            if should_detach {
                let origin_public_pane_id = self.public_pane_id(target_ws_idx, pane_id);
                let origin_workspace_id = self.public_workspace_id(target_ws_idx);
                let mut origin_public_pane_id_aliases: Vec<String> = self
                    .state
                    .public_pane_id_aliases
                    .iter()
                    .filter(|(alias, &aliased_pane)| {
                        aliased_pane == pane_id
                            && Some(alias.as_str()) != origin_public_pane_id.as_deref()
                    })
                    .map(|(alias, _)| alias.clone())
                    .collect();
                origin_public_pane_id_aliases.sort();
                origin_public_pane_id_aliases.dedup();
                let detached = crate::app::state::DetachedTerminalState {
                    terminal_id,
                    pane_id,
                    origin_public_pane_id,
                    origin_public_pane_id_aliases,
                    origin_workspace_id: Some(origin_workspace_id),
                    origin_tab_label,
                    seen,
                    detached_at_unix_ms,
                    was,
                };
                newly_detached.push(detached);
            }
        }

        // It can be an agent, and nobody knows yet.
        self.state.keeps_starts = true;
        for detached in &newly_detached {
            self.state.detached_terminals.push(detached.clone());
        }

        let detached_agents = newly_detached
            .iter()
            .filter_map(|detached| self.detached_agent_info(detached))
            .collect();

        if closes_workspace {
            let closed_workspaces = close_indices
                .iter()
                .map(|index| {
                    (
                        self.public_workspace_id(*index),
                        self.workspace_info(*index),
                    )
                })
                .collect::<Vec<_>>();
            let mut removed_pane_ids = pane_ids;
            for &idx in &close_indices {
                if idx != ws_idx {
                    removed_pane_ids.extend(self.state.pane_ids_for_workspace(idx));
                }
            }
            self.state.clear_removed_pane_references(removed_pane_ids);
            self.state.closed_whole.insert(tab_id.clone());
            let closed = closed_workspaces.iter().map(|(id, _)| id.clone());
            self.state.closed_whole.extend(closed);
            self.state.selected = ws_idx;
            self.state.close_workspaces(close_indices);
            self.shutdown_detached_terminal_runtimes();
            self.schedule_session_save();
            self.emit_event(EventEnvelope {
                event: EventKind::TabClosed,
                data: EventData::TabClosed {
                    tab_id,
                    workspace_id,
                },
            });
            for (closed_workspace_id, closed_workspace) in closed_workspaces {
                self.emit_event(EventEnvelope {
                    event: EventKind::WorkspaceClosed,
                    data: EventData::WorkspaceClosed {
                        workspace_id: closed_workspace_id,
                        workspace: Some(closed_workspace),
                    },
                });
            }
            return encode_success(id, ResponseResult::TabDetached { detached_agents });
        }

        if let Some(seen) = seen {
            return match self.close_seen_panes(&id, ws_idx, &seen) {
                Ok(()) => encode_success(id, ResponseResult::TabDetached { detached_agents }),
                Err(answer) => answer,
            };
        }
        self.state.closed_whole.insert(tab_id.clone());
        let Some(ws) = self.state.workspaces.get_mut(ws_idx) else {
            return tab_not_found(id, &params.tab_id);
        };
        if !ws.close_tab(tab_idx) {
            for detached in &newly_detached {
                self.state
                    .detached_terminals
                    .retain(|entry| entry.terminal_id != detached.terminal_id);
            }
            return encode_error(
                id,
                "tab_close_failed",
                format!("tab {} could not be closed", params.tab_id),
            );
        }
        self.state.clear_removed_pane_references(pane_ids);
        self.state.remove_unattached_terminal_ids(terminal_ids);
        self.shutdown_detached_terminal_runtimes();
        self.state.mark_session_dirty();
        self.schedule_session_save();
        self.emit_event(EventEnvelope {
            event: EventKind::TabClosed,
            data: EventData::TabClosed {
                tab_id,
                workspace_id,
            },
        });

        encode_success(id, ResponseResult::TabDetached { detached_agents })
    }

    fn tab_list_info(&self, ws_idx: usize) -> Vec<crate::api::schema::TabInfo> {
        self.state
            .workspaces
            .get(ws_idx)
            .map(|ws| {
                (0..ws.tabs.len())
                    .filter_map(|idx| self.tab_info(ws_idx, idx))
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn workspace_not_found(id: String, workspace_id: &str) -> String {
    encode_error(
        id,
        "workspace_not_found",
        format!("workspace {workspace_id} not found"),
    )
}

fn tab_not_found(id: String, tab_id: &str) -> String {
    encode_error(id, "tab_not_found", format!("tab {tab_id} not found"))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{exiting_test_command, shutdown_test_runtimes};
    use super::*;
    use crate::{
        api::schema::SuccessResponse,
        config::{Config, ShellModeConfig},
        workspace::Workspace,
    };

    #[test]
    fn api_tab_close_last_tab_closes_workspace_and_emits_both_events() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            api_rx,
            event_hub.clone(),
        );
        app.state.workspaces = vec![Workspace::test_new("tabs")];
        app.state.active = Some(0);
        app.state.selected = 0;
        let tab_id = app.public_tab_id(0, 0).unwrap();
        let workspace_id = app.public_workspace_id(0);

        let response = app.handle_tab_close(
            "req".into(),
            TabTarget {
                tab_id: tab_id.clone(),
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(success.result, ResponseResult::Ok {});
        assert!(app.state.workspaces.is_empty());
        assert!(app.state.active.is_none());
        let events = event_hub.events_after(0);
        assert_eq!(
            events
                .iter()
                .map(|(_, event)| event.event)
                .collect::<Vec<_>>(),
            [EventKind::TabClosed, EventKind::WorkspaceClosed]
        );
        assert!(matches!(
            &events[0].1.data,
            EventData::TabClosed {
                tab_id: closed_tab_id,
                workspace_id: closed_workspace_id,
            } if closed_tab_id == &tab_id && closed_workspace_id == &workspace_id
        ));
        assert!(matches!(
            &events[1].1.data,
            EventData::WorkspaceClosed {
                workspace_id: closed_workspace_id,
                workspace: Some(workspace),
            } if closed_workspace_id == &workspace_id
                && workspace.workspace_id == workspace_id
        ));
    }

    #[test]
    fn api_tab_move_reorders_tabs_in_target_workspace() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            api_rx,
            event_hub.clone(),
        );
        let mut workspace = Workspace::test_new("tabs");
        workspace.test_add_tab(Some("two"));
        workspace.test_add_tab(Some("three"));
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.selected = 0;
        let moved_root = app.state.workspaces[0].tabs[0].root_pane;
        let moved_id = app.public_tab_id(0, 0).unwrap();

        let response = app.handle_tab_move(
            "req".into(),
            TabMoveParams {
                tab_id: moved_id.clone(),
                insert_index: 3,
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::TabList { tabs } = success.result else {
            panic!("expected tab list");
        };
        assert_eq!(app.state.workspaces[0].tabs[2].root_pane, moved_root);
        assert_eq!(tabs[2].tab_id, app.public_tab_id(0, 2).unwrap());
        let events = event_hub.events_after(0);
        assert!(events.iter().any(|(_, event)| {
            matches!(
                &event.data,
                EventData::TabMoved {
                    tab_id,
                    workspace_id,
                    insert_index: 3,
                    tabs,
                } if tab_id == &moved_id
                    && workspace_id == &app.public_workspace_id(0)
                    && tabs[2].tab_id == moved_id
            )
        }));
    }

    #[tokio::test]
    async fn tab_create_follows_cached_focused_pane_cwd_without_runtime() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            api_rx,
            event_hub,
        );
        app.state.default_shell = exiting_test_command().into();
        app.state.shell_mode = ShellModeConfig::NonLogin;
        let workspace = Workspace::test_new("tabs");
        let focused_pane = workspace.tabs[0].root_pane;
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.ensure_test_terminals();
        let cached_cwd = std::env::temp_dir();
        let terminal_id = app.state.workspaces[0]
            .terminal_id(focused_pane)
            .cloned()
            .unwrap();
        app.state.terminals.get_mut(&terminal_id).unwrap().cwd = cached_cwd.clone();

        let response = app.handle_tab_create(
            "req".into(),
            TabCreateParams {
                workspace_id: None,
                cwd: None,
                focus: false,
                label: None,
                env: Default::default(),
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert!(matches!(success.result, ResponseResult::TabCreated { .. }));
        let created = &app.state.workspaces[0].tabs[1];
        let created_terminal_id = created.terminal_id(created.root_pane).unwrap();
        let created_cwd = &app.state.terminals.get(created_terminal_id).unwrap().cwd;
        assert_eq!(
            crate::worktree::canonical_or_original(created_cwd),
            crate::worktree::canonical_or_original(&cached_cwd)
        );
        shutdown_test_runtimes(&mut app);
    }

    #[test]
    fn api_tab_detach_close_keeps_agents_and_shuts_down_plain_shells() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            api_rx,
            event_hub.clone(),
        );
        let mut workspace = Workspace::test_new("tabs");
        let agent_pane = workspace.tabs[0].root_pane;
        let shell_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
        workspace.test_add_tab(Some("second"));
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.ensure_test_terminals();

        let agent_term_id = app.state.workspaces[0]
            .terminal_id(agent_pane)
            .cloned()
            .unwrap();
        let shell_term_id = app.state.workspaces[0]
            .terminal_id(shell_pane)
            .cloned()
            .unwrap();
        let agent_public_pane = app.public_pane_id(0, agent_pane).unwrap();
        {
            let term = app.state.terminals.get_mut(&agent_term_id).unwrap();
            term.set_detected_state(
                Some(crate::detect::Agent::Claude),
                crate::detect::AgentState::Working,
            );
            term.set_agent_name("bg-worker".into());
        }
        let tab_id = app.public_tab_id(0, 0).unwrap();

        let response = app.handle_tab_detach_close(
            "req".into(),
            TabDetachCloseParams {
                tab_id: tab_id.clone(),
                all_panes: false,
                close_group: false,
            },
        );
        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::TabDetached { detached_agents } = success.result else {
            panic!("expected TabDetached, got {:?}", success.result);
        };
        assert_eq!(detached_agents.len(), 1);
        assert_eq!(detached_agents[0].terminal_id, agent_term_id.to_string());
        assert_eq!(detached_agents[0].name.as_deref(), Some("bg-worker"));
        assert_eq!(
            detached_agents[0].origin_pane_id.as_deref(),
            Some(agent_public_pane.as_str())
        );
        assert_eq!(detached_agents[0].agent_status, "working");
        assert!(app.state.terminals.contains_key(&agent_term_id));
        assert!(!app.state.terminals.contains_key(&shell_term_id));
        assert_eq!(app.state.detached_terminals.len(), 1);
        assert_eq!(app.state.workspaces[0].tabs.len(), 1);
        app.state.assert_invariants_for_test();
    }

    #[test]
    fn api_tab_detach_close_last_tab_closes_workspace_and_keeps_detached_agent() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            api_rx,
            event_hub.clone(),
        );
        app.state.workspaces = vec![Workspace::test_new("only")];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.ensure_test_terminals();
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let term_id = app.state.workspaces[0]
            .terminal_id(pane_id)
            .cloned()
            .unwrap();
        app.state
            .terminals
            .get_mut(&term_id)
            .unwrap()
            .set_detected_state(
                Some(crate::detect::Agent::Codex),
                crate::detect::AgentState::Idle,
            );
        let tab_id = app.public_tab_id(0, 0).unwrap();

        let response = app.handle_tab_detach_close(
            "req".into(),
            TabDetachCloseParams {
                tab_id,
                all_panes: false,
                close_group: false,
            },
        );
        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::TabDetached { detached_agents } = success.result else {
            panic!("expected TabDetached");
        };
        assert_eq!(detached_agents.len(), 1);
        assert!(app.state.workspaces.is_empty());
        assert!(app.state.active.is_none());
        assert_eq!(app.state.detached_terminals.len(), 1);
        assert!(app.state.terminals.contains_key(&term_id));
        app.state.assert_invariants_for_test();
        let events = event_hub.events_after(0);
        assert_eq!(
            events
                .iter()
                .map(|(_, event)| event.event)
                .collect::<Vec<_>>(),
            [EventKind::TabClosed, EventKind::WorkspaceClosed]
        );
    }

    #[test]
    fn api_tab_detach_close_worktree_parent_requires_close_group_confirmation() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            api_rx,
            event_hub.clone(),
        );
        let mut parent = Workspace::test_new("parent");
        parent.worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "repo-key".into(),
            label: "apollo".into(),
            repo_root: "/repo/apollo".into(),
            checkout_path: "/repo/apollo".into(),
            is_linked_worktree: false,
        });
        let mut child = Workspace::test_new("child");
        child.worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "repo-key".into(),
            label: "apollo".into(),
            repo_root: "/repo/apollo".into(),
            checkout_path: "/repo/apollo-child".into(),
            is_linked_worktree: true,
        });
        app.state.workspaces = vec![parent, child];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.confirm_close = true;
        app.state.ensure_test_terminals();

        let agent_pane = app.state.workspaces[0].tabs[0].root_pane;
        let agent_term_id = app.state.workspaces[0]
            .terminal_id(agent_pane)
            .cloned()
            .unwrap();
        let child_pane = app.state.workspaces[1].tabs[0].root_pane;
        let child_shell_pane =
            app.state.workspaces[1].test_split(ratatui::layout::Direction::Horizontal);
        app.state.ensure_test_terminals();
        let child_agent_term_id = app.state.workspaces[1]
            .terminal_id(child_pane)
            .cloned()
            .unwrap();
        let child_shell_term_id = app.state.workspaces[1]
            .terminal_id(child_shell_pane)
            .cloned()
            .unwrap();
        {
            let term = app.state.terminals.get_mut(&agent_term_id).unwrap();
            term.set_detected_state(
                Some(crate::detect::Agent::Claude),
                crate::detect::AgentState::Working,
            );
            term.set_agent_name("wt-agent".into());
        }
        {
            let term = app.state.terminals.get_mut(&child_agent_term_id).unwrap();
            term.set_detected_state(
                Some(crate::detect::Agent::Codex),
                crate::detect::AgentState::Working,
            );
            term.set_agent_name("wt-child-agent".into());
        }
        let parent_id = app.public_workspace_id(0);
        let child_id = app.public_workspace_id(1);
        let tab_id = app.public_tab_id(0, 0).unwrap();

        let blocked = app.handle_tab_detach_close(
            "req-confirm".into(),
            TabDetachCloseParams {
                tab_id: tab_id.clone(),
                all_panes: false,
                close_group: false,
            },
        );
        let error: crate::api::schema::ErrorResponse = serde_json::from_str(&blocked).unwrap();
        assert_eq!(error.error.code, "confirmation_required");
        assert_eq!(app.state.workspaces.len(), 2);
        assert!(app.state.detached_terminals.is_empty());
        assert!(event_hub.events_after(0).is_empty());

        let confirmed = app.handle_tab_detach_close(
            "req-group".into(),
            TabDetachCloseParams {
                tab_id,
                all_panes: false,
                close_group: true,
            },
        );
        let success: SuccessResponse = serde_json::from_str(&confirmed).unwrap();
        let ResponseResult::TabDetached { detached_agents } = success.result else {
            panic!("expected TabDetached");
        };
        assert_eq!(detached_agents.len(), 2);
        assert_eq!(detached_agents[0].terminal_id, agent_term_id.to_string());
        assert_eq!(detached_agents[0].name.as_deref(), Some("wt-agent"));
        assert_eq!(
            detached_agents[1].terminal_id,
            child_agent_term_id.to_string()
        );
        assert_eq!(detached_agents[1].name.as_deref(), Some("wt-child-agent"));
        assert_eq!(
            detached_agents[1].origin_workspace_id.as_deref(),
            Some(child_id.as_str())
        );
        // What the app has in it is not put back.
        assert!(app.state.closed_whole.contains(&child_id));
        assert!(app.state.workspaces.is_empty());
        assert_eq!(app.state.detached_terminals.len(), 2);
        assert!(app.state.terminals.contains_key(&agent_term_id));
        assert!(app.state.terminals.contains_key(&child_agent_term_id));
        assert!(!app.state.terminals.contains_key(&child_shell_term_id));
        app.state.assert_invariants_for_test();

        let events = event_hub.events_after(0);
        assert_eq!(
            events
                .iter()
                .map(|(_, event)| event.event)
                .collect::<Vec<_>>(),
            [
                EventKind::TabClosed,
                EventKind::WorkspaceClosed,
                EventKind::WorkspaceClosed,
            ]
        );
        let closed_ws_ids: Vec<_> = events
            .iter()
            .filter_map(|(_, event)| match &event.data {
                EventData::WorkspaceClosed { workspace_id, .. } => Some(workspace_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(closed_ws_ids, vec![parent_id, child_id]);
    }
}
