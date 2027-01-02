//! Effective run rows projected from the live keymap and endpoint identities.
use super::*;

impl ClientShellState {
    pub(in crate::client::shell) fn palette_stamp(
        &self,
        id: &ClientEndpointId,
    ) -> Option<NavigatorStamp> {
        self.navigator_stamp(&ClientNavigatorTarget::Machine {
            endpoint_id: id.clone(),
        })
    }

    pub(super) fn catalog_row(
        &self,
        id: &'static str,
        group: &'static str,
        label: String,
        keys: String,
        action: PaletteAction,
    ) -> PaletteRow {
        let s = self.snapshot.as_deref();
        PaletteRow {
            submission_id: None,
            recent: None,
            id,
            group,
            label,
            keys,
            action,
            workspace: self
                .workspace_action_id()
                .and_then(|id| self.navigation_target(&self.active_endpoint_id, &id)),
            tab: s.and_then(|s| s.focused_tab_id.clone()),
            pane: s.and_then(|s| s.focused_pane_id.clone()),
            endpoint: self.active_endpoint_id.clone(),
            stamp: self.palette_stamp(&self.active_endpoint_id),
            disabled: None,
            rename_target: None,
            projected: None,
            copy_link: None,
        }
    }

    /// The tabs where it can go.
    fn goal_rows(&self, moved: &super::super::tab_place::Moved, query: &str) -> Vec<PaletteRow> {
        let query = query.to_lowercase();
        let far = self.far_tabs_for(moved);
        let own = self.tabs_for(moved).into_iter().map(|(into, workspace)| {
            let name = self.tab_name(&into);
            ((self.active_endpoint_id.clone(), into), name, workspace)
        });
        let tabs = own.chain(far).map(|(into, name, workspace)| {
            let action = PaletteAction::Place { moved: moved.clone(), into };
            let label = format!("{name} · {workspace}");
            self.catalog_row("move_into_tab", "Tabs", label, String::new(), action)
        });
        tabs.filter(|row| query.split_whitespace().all(|word| row.label.to_lowercase().contains(word)))
            .collect()
    }

    /// The workspaces that it can become one with.
    fn join_rows(&self, home: &super::super::joining::Home, query: &str) -> Vec<PaletteRow> {
        let query = query.to_lowercase();
        let all = self.joinable(home).into_iter().map(|other| {
            let label = format!("{} · {}", other.name, other.machines);
            let action = PaletteAction::Join { one: home.clone(), other: other.home };
            let mut row = self.catalog_row("join_workspace", "Workspaces", label, String::new(), action);
            row.disabled = other.why_not;
            row
        });
        all.filter(|row| query.split_whitespace().all(|word| row.label.to_lowercase().contains(word)))
            .collect()
    }

    /// A start on another machine, in the workspace in front.
    fn start_lines(&self) -> Vec<PaletteRow> {
        let home = self.workspace_action_id().map(|id| (self.active_endpoint_id.clone(), id));
        let machines = self.start_machines().into_iter().map(|e| &e.endpoint_id);
        let others = machines.filter(|machine| **machine != self.active_endpoint_id);
        others
            .flat_map(|machine| {
                let word = self.machine_word(machine);
                let terminal = PaletteAction::TerminalOn(super::super::elsewhere::StartThere {
                    machine: machine.clone(),
                    home: home.clone(),
                    agent: None,
                    folder: None,
                    wait: String::new(),
                });
                let agent = PaletteAction::StartOn(machine.clone());
                [
                    ("start_agent", "Agents", format!("Start an agent on {word}..."), agent),
                    ("new_tab", "Tabs", format!("New terminal on {word}"), terminal),
                ]
            })
            .map(|(id, group, label, action)| self.catalog_row(id, group, label, String::new(), action))
            .collect()
    }

    /// What one can do with the parts of the workspace in front.
    fn part_lines(&self) -> Vec<PaletteRow> {
        let Some(workspace) = self.workspace_action_id() else {
            return Vec::new();
        };
        let home = (self.active_endpoint_id.clone(), workspace);
        let line = |id, label: String, action| {
            self.catalog_row(id, "Workspaces", label, String::new(), action)
        };
        let join = PaletteAction::Joinable(home.clone());
        let mut rows = vec![line("join_workspace", "Join with another workspace...".into(), join)];
        rows[0].disabled = (self.endpoints.len() < 2).then_some("no other machine");
        let parts = self.other_parts(&home);
        if parts.is_empty() {
            let action = PaletteAction::Separate(home.clone());
            let mut row = line("separate_workspace", "Separate a machine again".into(), action);
            row.disabled = Some("on one machine only");
            rows.push(row);
        }
        rows.extend(parts.into_iter().map(|(part, machine)| {
            let action = PaletteAction::Separate(part);
            line("separate_workspace", format!("Separate {machine} again"), action)
        }));
        let space = self.space_of(&home).filter(|space| space.parts.len() > 1);
        let close = |id, label: String, scope| line(id, label, PaletteAction::CloseSpace(scope));
        if let Some(space) = space {
            use super::super::close_plan::CloseScope;
            let all = format!("Close {} on all machines...", space.name);
            rows.push(close("close_workspace", all, CloseScope::Space(home.clone())));
            rows.extend(space.parts.iter().map(|part| {
                let machine = self.endpoints[part.endpoint].endpoint_id.clone();
                let label = format!("Close on {}...", self.machine_word(&machine));
                let scope = CloseScope::Machine((machine, part.workspace.clone()));
                close("close_on_machine", label, scope)
            }));
        }
        rows
    }

    pub(in crate::client::shell) fn palette_rows(
        &self,
        palette: &CommandPalette,
    ) -> Vec<PaletteRow> {
        let Some(s) = self.snapshot.as_deref() else {
            return Vec::new();
        };
        match &palette.goal {
            Some(Goal::Move(moved)) => return self.goal_rows(moved, &palette.query),
            Some(Goal::Join(home)) => return self.join_rows(home, &palette.query),
            None => {}
        }
        let keys = &self.config.keybinds.keybinds;
        let mut rows = Vec::new();
        for spec in crate::input::COMMANDS {
            use KeybindAction::*;
            let mut row = self.catalog_row(
                spec.id,
                spec.group,
                spec.label.into(),
                self.config.catalog_keys(spec.action, (spec.bindings)(keys)),
                PaletteAction::Binding(spec.action),
            );
            let relative = self.multi_endpoint_active()
                && matches!(
                    spec.action,
                    PreviousWorkspace
                        | NextWorkspace
                        | NextAgent
                        | PreviousAgent
                        | NextAgentOnly
                        | PreviousAgentOnly
                );
            let dest = if relative {
                self.relative_endpoint_target(spec.action)
            } else if spec.action == OpenNotificationTarget {
                self.visible_notification.as_ref().and_then(|n| {
                    Some((
                        n.endpoint_id.clone(),
                        ClientEndpointFocusTarget::Pane(n.event.pane_id.clone()?),
                    ))
                })
            } else {
                None
            };
            if relative || spec.action == OpenNotificationTarget {
                if let Some((endpoint, target)) = dest {
                    row.endpoint = endpoint;
                    row.stamp = self.palette_stamp(&row.endpoint);
                    row.disabled = (!row.stamp.as_ref().is_some_and(|stamp| {
                        self.navigator_activation_current(&row.endpoint, Some(&target), stamp)
                    }))
                    .then_some("target unavailable");
                    row.action = PaletteAction::Focus(target);
                } else {
                    row.disabled = Some(if spec.action == OpenNotificationTarget {
                        "no visible notification"
                    } else {
                        "no available target"
                    });
                }
                rows.push(row);
                continue;
            }
            // Direct method projections are pure; the normal dispatcher owns the associated UI effects.
            row.projected = self.project_binding_method(spec.action).map(Box::new);
            let method = match spec.action {
                RenameWorkspace => Some("workspace.rename"),
                CloseWorkspace => Some("workspace.close"),
                NewWorkspace => Some("workspace.create"),
                NewTab => Some("tab.create"),
                RenameTab => Some("tab.rename"),
                RenamePane => Some("pane.rename"),
                CloseTab => Some("tab.close"),
                ClosePane => Some("pane.close"),
                ReloadConfig => Some("server.reload_config"),
                NewWorktree => Some("worktree.create"),
                OpenWorktree => Some("worktree.open"),
                RemoveWorktree => Some("worktree.remove"),
                _ => row.projected.as_deref().map(crate::api::api_method_name),
            };
            let workspace = row.workspace.as_ref().and_then(|t| {
                s.workspaces
                    .iter()
                    .find(|w| w.workspace_id == t.workspace_id)
            });
            let linked = workspace
                .and_then(|w| w.worktree.as_ref())
                .is_some_and(|w| w.is_linked_worktree);
            row.disabled = match spec.action {
                RenameWorkspace | CloseWorkspace
                    if workspace.is_none() || self.workspace_preview_action_blocked() =>
                {
                    Some("select an available workspace")
                }
                NewWorktree | OpenWorktree if linked => Some("requires a repository parent"),
                RemoveWorktree if !linked => Some("requires a linked worktree"),
                NewWorktree | OpenWorktree | RemoveWorktree if workspace.is_none() => {
                    Some("select an available workspace")
                }
                RenameTab | CloseTab if row.tab.is_none() => Some("no focused tab"),
                RenamePane | ClosePane if row.pane.is_none() => Some("no focused pane"),
                NewWorktree | OpenWorktree | RemoveWorktree
                    if !self.supports_endpoint_method_name("worktree.list") =>
                {
                    Some("not supported by endpoint")
                }
                _ if method.is_some_and(|m| !self.supports_endpoint_method_name(m)) => {
                    Some("not supported by endpoint")
                }
                LastPane if row.projected.is_none() => Some("no previous pane"),
                MoveTabPrevious | MoveTabNext if row.projected.is_none() => Some("no other tab"),
                PreviousAgent | NextAgent | PreviousAgentOnly | NextAgentOnly
                    if row.projected.is_none() =>
                {
                    Some("no available target")
                }
                _ => None,
            };
            rows.push(row);
        }
        for spec in crate::input::INDEXED {
            let effective = self.config.effective_indexed_bindings(spec);
            let mut add = |index: usize,
                           endpoint: &ClientEndpointId,
                           target: ClientEndpointFocusTarget,
                           name: &str| {
                let bindings=effective.iter().filter(|b|matches!(b.trigger.combo().0,KeyCode::Char(d) if d.to_digit(10).is_some_and(|n| n as usize==index+1))).map(|b|b.label.as_str()).collect::<Vec<_>>().join(" / ");
                let mut row = self.catalog_row(
                    spec.id,
                    spec.group,
                    format!("{} · {}", spec.label, name),
                    bindings,
                    PaletteAction::Focus(target.clone()),
                );
                row.endpoint = endpoint.clone();
                row.stamp = self.palette_stamp(endpoint);
                row.disabled = (!row.stamp.as_ref().is_some_and(|stamp| {
                    self.navigator_activation_current(endpoint, Some(&target), stamp)
                }))
                .then_some("target unavailable");
                rows.push(row);
            };
            match (spec.action)(0) {
                KeybindAction::SwitchTab(_) => {
                    for (index, t) in s
                        .tabs
                        .iter()
                        .filter(|t| Some(&t.workspace_id) == s.focused_workspace_id.as_ref())
                        .enumerate()
                    {
                        add(
                            index,
                            &self.active_endpoint_id,
                            ClientEndpointFocusTarget::Tab(t.tab_id.clone()),
                            &t.label,
                        );
                    }
                }
                KeybindAction::SwitchWorkspace(_) => {
                    for (index, entry) in self.navigation_workspace_entries(s).iter().enumerate() {
                        let w = &s.workspaces[entry.index];
                        add(
                            index,
                            &self.active_endpoint_id,
                            ClientEndpointFocusTarget::Workspace(w.workspace_id.clone()),
                            &w.label,
                        );
                    }
                }
                KeybindAction::FocusAgent(_) => {
                    for (index, a) in aggregate_navigation::aggregate_agent_rows(
                        &self.endpoints,
                        &self.active_endpoint_id,
                        self.config.agent_panel_sort,
                    )
                    .into_iter()
                    .filter(|a| !a.endpoint.stale())
                    .enumerate()
                    {
                        let name = tree::full_name(a.endpoint.facts, a.agent);
                        let below = (a.depth > 0).then(|| format!("{} {name}", families::SIGN));
                        add(
                            index,
                            a.endpoint.endpoint_id,
                            ClientEndpointFocusTarget::Pane(a.agent.pane_id.clone()),
                            below.as_deref().unwrap_or(name),
                        );
                    }
                }
                _ => unreachable!("indexed declaration"),
            }
        }
        for binding in &keys.custom_commands {
            let Some(chips) = self.config.effective_custom_keys(binding) else {
                continue;
            };
            let manifest = self.resolve_manifest_command(binding);
            let mut row = self.catalog_row(
                "custom",
                "Custom",
                binding
                    .description
                    .clone()
                    .unwrap_or_else(|| "custom command".into()),
                chips,
                PaletteAction::Custom {
                    id: manifest.map_or_else(String::new, |m| m.command_id.clone()),
                    kind: binding.action.into(),
                },
            );
            row.disabled = if manifest.is_none() {
                Some("no unique endpoint command")
            } else if !self.supports_endpoint_method_name("command.invoke") {
                Some("not supported by endpoint")
            } else {
                None
            };
            rows.push(row);
        }
        for spec in crate::input::APOLLO_COMMANDS {
            use ApolloCommand::*;
            let mut row = self.catalog_row(
                spec.id,
                spec.group,
                spec.label.into(),
                self.config.apollo_command_key(spec.action, spec.key),
                PaletteAction::Apollo(spec.action),
            );
            let desktop = self.last_composed_size.is_some_and(|(cols, rows)| {
                !self.sidebar_collapsed && cols > self.config.mobile_width_threshold && rows > 0
            });
            let width_change = |code| {
                self.last_composed_size.and_then(|(cols, rows)| {
                    self.adjusted_sidebar_width(code, cols, self.layout(cols, rows).sidebar.width)
                })
            };
            row.disabled = match spec.action {
                Palette => Some("already open"),
                FoldBranch | ExpandBranch => {
                    if let Some(r) = self
                        .tree_catalog_branch(false)
                        .filter(|r| r.folded == Some(spec.action == ExpandBranch))
                    {
                        row.action = PaletteAction::TreeFold {
                            target: r.id.clone(),
                            fold: spec.action == FoldBranch,
                        };
                        None
                    } else {
                        Some("no visible focused branch in that state")
                    }
                }
                FoldMachine => {
                    if let Some((r, fold)) = self
                        .tree_catalog_branch(true)
                        .and_then(|r| Some((r, !r.folded?)))
                    {
                        row.action = PaletteAction::TreeFold {
                            target: r.id.clone(),
                            fold,
                        };
                        None
                    } else {
                        Some("no visible active machine header")
                    }
                }
                StartAgent => None,
                InterruptAgent if self.working_agent().is_none() => Some("no working agent"),
                InterruptAgent => None,
                KeepAgent | EndAgent if self.peeked().is_none() => Some(spec.context),
                KeepAgent | EndAgent => None,
                RenameAgent => match self
                    .agent_rename_target(&row.endpoint, &self.looked_at_id().unwrap_or_default())
                {
                    Ok(target) => {
                        row.rename_target = Some(Box::new(target));
                        None
                    }
                    Err(reason) => Some(reason),
                },
                CopyLink
                    if self.mode == ClientShellMode::Copy
                        && !self.supports_endpoint_method_name("pane.link.activate") =>
                {
                    Some("not supported by endpoint")
                }
                CopyLink => {
                    row.copy_link = self.palette_copy_link_target().map(Box::new);
                    (row.copy_link.is_none()
                        || self.copy_mode.as_ref().is_some_and(|c| c.link_open_latched)
                        || self
                            .pending_requests
                            .values()
                            .any(|p| matches!(p.kind, PendingEndpointKind::CopyLink(_))))
                    .then_some(spec.context)
                }
                WhatsNew => Some("no release notes available"),
                IndexNext | IndexPrevious
                    if !desktop
                        || !self.hits.focus_index
                        || !self
                            .tree
                            .roster
                            .rows
                            .iter()
                            .any(|r| matches!(r,tree::RosterEntry::Agent(p,..) if !p.focused)) =>
                {
                    Some("no other agent in the index")
                }
                Narrower | Wider | ResetWidth | AgentOrder if !desktop => Some(spec.context),
                Narrower if width_change(KeyCode::Left).is_none() => Some("minimum width"),
                Wider if width_change(KeyCode::Right).is_none() => Some("maximum width"),
                AgentOrder if s.agent_view_label.is_some() => Some(spec.context),
                ResetWidth if !self.sidebar_width_manual => Some(spec.context),
                Earlier | Later => {
                    row.projected =
                        workspace_navigation::adjacent_workspace_move(s, spec.action == Earlier)
                            .map(|p| Box::new(Method::WorkspaceMoveBlock(p)));
                    if row.projected.is_none() {
                        Some(spec.context)
                    } else if !self.supports_endpoint_method_name("workspace.move_block") {
                        Some("not supported by endpoint")
                    } else {
                        None
                    }
                }
                WorkspaceMenu if row.workspace.is_none() => Some(spec.context),
                TabMenu if row.tab.is_none() => Some(spec.context),
                JoinTab if s.tabs.len() < 2 => Some("no other tab"),
                JoinTab if !self.supports_endpoint_method_name("tab.join") => {
                    Some("not supported by endpoint")
                }
                PaneMenu if row.pane.is_none() => Some(spec.context),
                _ => None,
            };
            rows.push(row);
        }
        rows.push(self.catalog_row(
            "about",
            "Help",
            "About Apollo".into(),
            String::new(),
            PaletteAction::About,
        ));
        rows.extend(self.start_lines());
        rows.extend(self.part_lines());
        for (by, id, label) in [
            (crate::config::SidebarGroupByConfig::Machine, "group_by_machine", "Group by machine"),
            (crate::config::SidebarGroupByConfig::Workspace, "group_by_workspace", "Group by workspace"),
        ] {
            let action = PaletteAction::GroupBy(by);
            let mut row = self.catalog_row(id, "Sidebar", label.into(), String::new(), action);
            let is_on = self.config.sidebar_group_by == by;
            row.disabled = is_on.then_some("already selected");
            rows.push(row);
        }
        for (only, id, label) in [
            (true, "agents_this_workspace", "Focus workspace"),
            (false, "agents_all_workspaces", "All workspaces"),
        ] {
            let mut row = self.catalog_row(
                id,
                "Agents",
                label.into(),
                String::new(),
                PaletteAction::WorkspaceScope(only),
            );
            row.disabled = ((self.tree.pin.is_some() || self.tree.workspace_only) == only)
                .then_some("already selected");
            rows.push(row);
        }
        {
            let mut row = self.catalog_row(
                "close_tab_keep_agents",
                "Tabs",
                "Close tab (keep agents)".into(),
                String::new(),
                PaletteAction::TabDetachClose,
            );
            // What runs on another machine is known there.
            let is_far = |pane: &str| self.far.content(&self.active_endpoint_id, pane).is_some();
            let tab_has_agent = row.tab.as_deref().is_some_and(|tab_id| {
                s.agents.iter().any(|agent| agent.tab_id == tab_id)
                    || s.panes.iter().any(|pane| pane.tab_id == tab_id && is_far(&pane.pane_id))
            });
            row.disabled = if row.tab.is_none() {
                Some("no focused tab")
            } else if !self.supports_endpoint_method_name("tab.detach_close") {
                Some("not supported by endpoint")
            } else if !tab_has_agent {
                Some("no agent in focused tab")
            } else {
                None
            };
            rows.push(row);
        }
        let named = self.remote_search(&palette.query);
        let mut remote = self.catalog_row(
            "connect_to_remote",
            "Machines",
            "Connect to remote".into(),
            String::new(),
            // A machine's name or address goes into the list as its search.
            PaletteAction::Remote(named.clone().unwrap_or_default()),
        );
        // It works on machines, not on what is focused in the active one.
        (remote.workspace, remote.tab, remote.pane, remote.stamp) = (None, None, None, None);
        remote.disabled = self.remote_unavailable();
        rows.push(remote.clone());
        rows.extend(self.machine_lines(&remote));
        rows.extend(self.unbound_lines(s));
        if palette.query.is_empty() {
            for row in &mut rows {
                if row.stamp.is_some() {
                    row.recent = self.palette_recents.position(
                        &row.endpoint.storage_key(),
                        row.id,
                        row.recent_target(),
                    );
                }
            }
            rows.sort_by_key(|r| r.recent.unwrap_or(usize::MAX));
        }
        let query = palette.query.to_lowercase();
        rows.retain(|r| {
            let also = super::lines::other_words(r.id);
            let fields = format!("{} {} {} {also}", r.group, r.label, r.keys).to_lowercase();
            // Every row names a mode, so the shown keys count only when asked for.
            let named = |mode: &str| query.contains(&mode.to_lowercase());
            query.split_whitespace().all(|w| fields.contains(w))
                || (named(super::pills::CONTROL_MODE) || named(crate::input::NORMAL_MODE))
                    && r.key_chips().join(" ").to_lowercase().contains(query.trim())
        });
        if named.is_some() && rows.iter().all(|row| row.id != remote.id) {
            rows.push(remote);
        }
        rows
    }
}
