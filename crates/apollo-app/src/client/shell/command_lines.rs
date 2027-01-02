//! Palette rows for what otherwise only a menu, a click or a command does. None has a key.
use super::*;
use crate::api::schema::{
    AgentReattachParams, AgentStatus, AgentTarget, PaneInputSetParams, PaneMoveDestination,
    PaneDirection, PaneMoveParams, PaneRenameParams, PaneRightClickTarget, PaneSwapParams, SplitDirection,
    TabJoinParams,
};

/// Other words for a row, which the search finds too.
pub(super) fn other_words(id: &str) -> &'static str {
    match id {
        "connect_to_remote" => "machine ssh host server go to sign in reconnect turn on enable",
        "rename_machine" => "remote server host edit name",
        "add_machine" => "new remote ssh host server",
        "disconnect_machine" => "turn off disable remote server host",
        "remove_machine" => "delete forget remote server host",
        "update_core" => "upgrade machine remote server host apc install newest",
        "last_pane" => "pane before",
        "clear_pane" => "empty terminal",
        "edit_scrollback" => "history editor",
        "copy_mode" => "select text",
        "open_notification_target" => "alert message",
        "newest_alert" => "notification message waiting blocked finished",
        "focus_agent" => "switch to agent",
        "interrupt_agent" => "stop cancel esc",
        "agent_to_background" => "detach keep hide",
        "agent_from_background" => "reattach attach get back",
        "stop_background_agent" => "end kill detached",
        "close_tab_keep_agents" => "background detach",
        "swap_pane" => "exchange",
        "move_tab_to_tab" | "join_tab" => "merge join side by side split",
        "move_pane_left" | "move_pane_down" | "move_pane_up" | "move_pane_right" => "swap arrange",
        "zoom" => "full size maximize",
        "worktree_group" => "fold unfold",
        _ => "",
    }
}

/// What tells two rows with the same id apart.
pub(super) fn target_of(method: &Method) -> Option<&str> {
    match method {
        Method::AgentReattach(params) => Some(&params.target),
        Method::AgentStop(target) => Some(&target.target),
        Method::PaneSwap(params) => params.target_pane_id.as_deref(),
        Method::TabJoin(params) => Some(&params.into_tab_id),
        Method::PaneMove(params) => match &params.destination {
            PaneMoveDestination::Tab { tab_id, .. } => Some(tab_id),
            PaneMoveDestination::NewTab { workspace_id, .. } => workspace_id.as_deref(),
            PaneMoveDestination::NewWorkspace { .. } => None,
        },
        _ => None,
    }
}

impl ClientShellState {
    pub(in crate::client::shell) fn name_of_detached(&self, terminal: &str) -> Option<&str> {
        let facts = self.endpoints.iter().filter_map(|endpoint| endpoint.facts.as_deref());
        let mut agents = facts.flat_map(|facts| &facts.detached_agents);
        agents
            .find(|agent| agent.terminal_id == terminal)
            .map(tree::detached_agent_label)
    }

    /// A row that sends `method`, or says why there is none.
    fn line(
        &self,
        id: &'static str,
        group: &'static str,
        label: impl Into<String>,
        method: Result<Method, &'static str>,
    ) -> PaletteRow {
        let mut row = self.catalog_row(id, group, label.into(), String::new(), PaletteAction::Send);
        match method {
            Ok(method) => {
                row.disabled = (!self.supports_endpoint_method(&method))
                    .then_some("not supported by endpoint");
                row.projected = Some(Box::new(method));
            }
            Err(why) => row.disabled = Some(why),
        }
        row
    }

    /// `remote` is the line for the list of all machines: they work on the same thing.
    pub(super) fn machine_lines(&self, remote: &PaletteRow) -> Vec<PaletteRow> {
        let line = |id, label: &str, action, disabled: Option<&'static str>| {
            let mut row = remote.clone();
            (row.id, row.label, row.action) = (id, label.to_owned(), action);
            row.disabled = row.disabled.or(disabled);
            row
        };
        let ask = |id, ask: Ask, none| {
            let disabled = self.machines_for(ask).is_empty().then_some(none);
            line(id, ask.title(), PaletteAction::Machine(ask), disabled)
        };
        vec![
            ask("rename_machine", Ask::Rename, "no saved machine"),
            line(
                "add_machine",
                "Add machine",
                PaletteAction::AddMachine,
                None,
            ),
            ask("disconnect_machine", Ask::TurnOff, "no machine is on"),
            ask("remove_machine", Ask::Remove, "no saved machine"),
            ask("update_core", Ask::Update, "no machine"),
        ]
    }

    pub(super) fn unbound_lines(&self, s: &ClientShellSnapshot) -> Vec<PaletteRow> {
        let mut rows = self.agent_lines(s);
        rows.extend(self.join_lines(s));
        rows.extend(self.pane_lines(s));
        rows.push(self.worktree_group_line(s));
        rows
    }

    fn agent_lines(&self, s: &ClientShellSnapshot) -> Vec<PaletteRow> {
        const GROUP: &str = "Agents";
        let pane = s.focused_pane_id.as_deref();
        let agent = s
            .agents
            .iter()
            .find(|agent| Some(agent.pane_id.as_str()) == pane);
        let focused = || -> Result<AgentTarget, &'static str> {
            let agent = agent.ok_or("no agent in focused pane")?;
            Ok(AgentTarget {
                target: agent.pane_id.clone(),
            })
        };
        let facts = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
            .and_then(|endpoint| endpoint.facts.as_deref());
        // One that another agent started goes back under that one.
        let kept = facts
            .zip(pane)
            .and_then(|(facts, pane)| facts.kept.get(pane));
        let away = kept.map_or_else(
            || "Send agent to background".to_owned(),
            |kept| format!("Send back to {}", kept.starter.name),
        );
        let mut rows = vec![
            self.newest_alert_line(pane),
            self.line(
                "agent_to_background",
                GROUP,
                away,
                focused().map(Method::AgentDetach),
            ),
        ];

        let detached = facts.map_or(&[][..], |facts| &facts.detached_agents);
        for (id, label) in [
            ("agent_from_background", "Bring back agent"),
            ("stop_background_agent", "Stop background agent"),
        ] {
            if detached.is_empty() {
                rows.push(self.line(id, GROUP, label, Err("no agent in background")));
            }
            for agent in detached {
                let name = tree::detached_agent_label(agent);
                let target = agent.terminal_id.clone();
                let method = if id == "stop_background_agent" {
                    Method::AgentStop(AgentTarget { target })
                } else {
                    self.reattach_method(target)
                };
                let mut row = self.line(id, GROUP, format!("{label} · {name}"), Ok(method));
                // It works on that agent, whatever is focused.
                (row.tab, row.pane) = (None, None);
                rows.push(row);
            }
        }

        // The line for the focused agent does not reach those without a pane.
        let far = facts.iter().flat_map(|facts| &facts.from_far).map(|far| &far.agent);
        let started = s.agents.iter().filter(|agent| !agent.has_pane()).chain(far);
        let started = started.map(|agent| {
            (&agent.pane_id, tree::full_name(facts, agent))
        });
        let detached = detached.iter();
        let detached = detached.map(|agent| (&agent.terminal_id, tree::detached_agent_label(agent)));
        for (id, name) in started.chain(detached) {
            let mut row = self.catalog_row(
                "rename_agent_without_pane",
                GROUP,
                format!("Rename agent · {name}"),
                String::new(),
                PaletteAction::RenameAgent(id.clone()),
            );
            (row.tab, row.pane) = (None, None);
            row.disabled = self.agent_rename_target(&row.endpoint, id).err();
            rows.push(row);
        }
        rows
    }

    /// The agent that needs a person, or finished unseen, last.
    fn newest_alert_line(&self, focused: Option<&str>) -> PaletteRow {
        let newest = aggregate_navigation::aggregate_agent_rows(
            &self.endpoints,
            &self.active_endpoint_id,
            self.config.agent_panel_sort,
        )
        .into_iter()
        .filter(|row| {
            matches!(
                row.agent.agent_status,
                AgentStatus::Blocked | AgentStatus::Done
            ) && !row.endpoint.stale()
                && !(row.endpoint.endpoint_id == &self.active_endpoint_id
                    && Some(row.agent.pane_id.as_str()) == focused)
        })
        .max_by_key(|row| row.recency);
        let mut row = self.line(
            "newest_alert",
            "Agents",
            "Go to newest alert",
            Err("no other agent waits for you"),
        );
        if let Some(newest) = newest {
            let target = ClientEndpointFocusTarget::Pane(newest.agent.pane_id.clone());
            row.endpoint = newest.endpoint.endpoint_id.clone();
            row.stamp = self.palette_stamp(&row.endpoint);
            let current = row.stamp.as_ref().is_some_and(|stamp| {
                self.navigator_activation_current(&row.endpoint, Some(&target), stamp)
            });
            row.disabled = (!current).then_some("target unavailable");
            row.action = PaletteAction::Focus(target);
        }
        row
    }

    fn join_lines(&self, s: &ClientShellSnapshot) -> Vec<PaletteRow> {
        let Some(tab_id) = s.focused_tab_id.clone() else {
            return Vec::new();
        };
        let tabs = self.tabs_for(&super::super::tab_place::Moved::Tab((self.active_endpoint_id.clone(), tab_id.clone())));
        let row = |(into, workspace): (String, String)| {
            let same = s.workspaces.iter().any(|space| {
                Some(&space.workspace_id) == s.focused_workspace_id.as_ref() && space.label == workspace
            });
            let name = self.tab_name(&into);
            let of = if same { String::new() } else { format!(" · {workspace}") };
            let method = Method::TabJoin(TabJoinParams {
                tab_id: tab_id.clone(),
                into_tab_id: into,
                target_pane_id: None,
                side: PaneDirection::Right,
                focus: true,
            });
            self.line("move_tab_to_tab", "Tabs", format!("Move tab to tab · {name}{of}"), Ok(method))
        };
        tabs.into_iter().map(row).collect()
    }

    fn pane_lines(&self, s: &ClientShellSnapshot) -> Vec<PaletteRow> {
        let active = self.endpoints.iter().find(|e| e.endpoint_id == self.active_endpoint_id);
        let facts = active.and_then(|endpoint| endpoint.facts.as_deref());
        const GROUP: &str = "Panes";
        const NONE: &str = "no focused pane";
        let pane = s.focused_pane_id.as_deref().and_then(|id| {
            let mut panes = s.panes.iter();
            panes.find(|pane| pane.pane_id == id)
        });
        let of_pane = |make: &dyn Fn(String) -> Method| {
            pane.map(|pane| make(pane.pane_id.clone())).ok_or(NONE)
        };
        let to = |destination: PaneMoveDestination| {
            of_pane(&|pane_id| {
                Method::PaneMove(PaneMoveParams {
                    pane_id,
                    destination: destination.clone(),
                    focus: true,
                })
            })
        };
        let alone = |same: &dyn Fn(&crate::protocol::ClientShellPane) -> bool| {
            s.panes.iter().filter(|pane| same(pane)).count() == 1
        };
        let only_in_tab = pane.is_some_and(|pane| alone(&|other| other.tab_id == pane.tab_id));
        let only_in_workspace =
            pane.is_some_and(|pane| alone(&|other| other.workspace_id == pane.workspace_id));

        let mut rows = Vec::new();
        let tabs = s.tabs.iter().filter(|tab| {
            pane.is_some_and(|pane| {
                tab.workspace_id == pane.workspace_id && tab.tab_id != pane.tab_id
            })
        });
        for tab in tabs {
            let destination = PaneMoveDestination::Tab {
                tab_id: tab.tab_id.clone(),
                target_pane_id: None,
                split: SplitDirection::Right,
                ratio: None,
            };
            let label = format!("Move pane to tab · {}", tab.label);
            rows.push(self.line("move_pane_to_tab", GROUP, label, to(destination)));
        }
        let mut place = self.line("move_pane_place", GROUP, "Move pane...", Err(NONE));
        if let Some(pane) = pane {
            let moved = super::super::tab_place::Moved::Pane((
                self.active_endpoint_id.clone(),
                pane.pane_id.clone(),
            ));
            let alone = s.tabs.len() == 1 && only_in_tab && self.far_tabs_for(&moved).is_empty();
            place.action = PaletteAction::Goals(moved);
            place.disabled = if alone { Some("no other pane or tab") } else { None };
        }
        rows.push(place);
        let new_tab = to(PaneMoveDestination::NewTab {
            workspace_id: None,
            label: None,
        });
        rows.push(self.line(
            "move_pane_to_new_tab",
            GROUP,
            "Move pane to new tab",
            new_tab.and_then(|method| (!only_in_tab).then_some(method).ok_or("only pane in tab")),
        ));
        let workspaces = s.workspaces.iter().filter(|workspace| {
            pane.is_some_and(|pane| workspace.workspace_id != pane.workspace_id)
        });
        for workspace in workspaces {
            let destination = PaneMoveDestination::NewTab {
                workspace_id: Some(workspace.workspace_id.clone()),
                label: None,
            };
            let label = format!("Move pane to workspace · {}", workspace.label);
            rows.push(self.line("move_pane_to_workspace", GROUP, label, to(destination)));
        }
        let new_workspace = to(PaneMoveDestination::NewWorkspace {
            label: None,
            tab_label: None,
        });
        rows.push(self.line(
            "move_pane_to_new_workspace",
            GROUP,
            "Move pane to new workspace",
            new_workspace.and_then(|method| {
                (!only_in_workspace)
                    .then_some(method)
                    .ok_or("only pane in workspace")
            }),
        ));

        if only_in_tab || pane.is_none() {
            rows.push(self.line("swap_pane", GROUP, "Swap pane", Err("no other pane in tab")));
        }
        let others = s.panes.iter().filter(|other| {
            pane.is_some_and(|pane| other.tab_id == pane.tab_id && other.pane_id != pane.pane_id)
        });
        for other in others {
            let agent = s.agents.iter().find(|agent| agent.pane_id == other.pane_id);
            let names = tree::names_of(facts, &other.pane_id).map(|names| names.short.as_str());
            let name = names
                .or(other.label.as_deref())
                .or_else(|| agent.map(tree::agent_label))
                .unwrap_or(&other.pane_id);
            let method = of_pane(&|pane_id| {
                Method::PaneSwap(PaneSwapParams {
                    pane_id: None,
                    direction: None,
                    source_pane_id: Some(pane_id),
                    target_pane_id: Some(other.pane_id.clone()),
                })
            });
            rows.push(self.line(
                "swap_pane",
                GROUP,
                format!("Swap pane with · {name}"),
                method,
            ));
        }

        let named = pane.is_some_and(|pane| pane.label.is_some());
        let unnamed = of_pane(&|pane_id| {
            Method::PaneRename(PaneRenameParams {
                pane_id,
                label: None,
            })
        });
        rows.push(self.line(
            "clear_pane_name",
            GROUP,
            "Clear pane name",
            unnamed.and_then(|method| named.then_some(method).ok_or("pane has no name")),
        ));
        let passes = pane.is_some_and(|pane| pane.right_click_passthrough);
        rows.push(self.line(
            "pane_right_clicks",
            GROUP,
            if passes {
                "Use Apollo right-click menu"
            } else {
                "Send right-clicks to pane"
            },
            of_pane(&|pane_id| {
                Method::PaneInputSet(PaneInputSetParams {
                    pane_id,
                    right_click: if passes {
                        PaneRightClickTarget::Apollo
                    } else {
                        PaneRightClickTarget::Pane
                    },
                })
            }),
        ));
        rows
    }

    fn worktree_group_line(&self, s: &ClientShellSnapshot) -> PaletteRow {
        let mut row = self.line(
            "worktree_group",
            "Workspaces",
            "Collapse worktrees",
            Err("workspace has no worktrees"),
        );
        let group = row
            .workspace
            .as_ref()
            .and_then(|target| {
                let mut workspaces = s.workspaces.iter();
                workspaces.find(|workspace| workspace.workspace_id == target.workspace_id)
            })
            .and_then(|workspace| self.worktree_group(s, workspace));
        if let Some((key, collapsed)) = group {
            if collapsed {
                row.label = "Expand worktrees".into();
            }
            row.disabled = None;
            row.action = PaletteAction::FoldWorktrees {
                key,
                fold: !collapsed,
            };
        }
        row
    }

    /// The group of a workspace that has worktrees below it, and whether they are folded away.
    pub(in crate::client::shell) fn worktree_group(
        &self,
        s: &ClientShellSnapshot,
        workspace: &crate::protocol::ClientShellWorkspace,
    ) -> Option<(String, bool)> {
        let parent = workspace.worktree.as_ref()?;
        let has_children = !parent.is_linked_worktree
            && s.workspaces.iter().any(|other| {
                other
                    .worktree
                    .as_ref()
                    .is_some_and(|other| other.key == parent.key && other.is_linked_worktree)
            });
        has_children.then(|| {
            let collapsed = self.group_is_collapsed(&self.active_endpoint_id, &parent.key);
            (parent.key.clone(), collapsed)
        })
    }

    /// Brings an agent from the background into the workspace that this window shows alone, or
    /// back to its own.
    pub(in crate::client::shell) fn reattach_method(&self, target: String) -> Method {
        let workspace_id = self
            .tree
            .pin
            .as_ref()
            .filter(|pin| pin.endpoint_id == self.active_endpoint_id)
            .map(|pin| pin.workspace_id.clone())
            .or_else(|| self.part_for_helper(&target).1);
        Method::AgentReattach(AgentReattachParams {
            target,
            workspace_id,
            tab_id: None,
            tab_label: None,
            split: None,
            focus: true,
        })
    }
}
