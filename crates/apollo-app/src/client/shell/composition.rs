use super::*;

fn restore_mode_bar(
    frame: &mut FrameData,
    bar: Option<Rect>,
    cells: Option<&[crate::protocol::CellData]>,
) {
    let (Some(bar), Some(cells)) = (bar, cells) else {
        return;
    };
    let start = usize::from(bar.y) * usize::from(frame.width) + usize::from(bar.x);
    frame.cells[start..start + usize::from(bar.width)].clone_from_slice(cells);
    if frame
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.y == bar.y)
    {
        frame.cursor = None;
    }
}

impl ClientShellState {
    fn status_area(&self, layout: ClientShellLayout, cols: u16, rows: u16) -> Rect {
        if self.config.sidebar_right && !layout.sidebar.is_empty() {
            Rect::new(layout.pane_surface.x, 0, layout.pane_surface.width, rows)
        } else {
            Rect::new(0, 0, cols, rows)
        }
    }

    /// Paints the config warnings, the lifecycle banner, and the endpoint notice
    /// or toast, one below the other in `area`. Returns the notice or toast, and
    /// every rect.
    fn paint_status_overlays(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        mobile: bool,
    ) -> (Rect, Vec<Rect>) {
        let mut taken = self
            .config_diagnostic
            .as_deref()
            .map(|text| message::draw_diagnostics(buffer, area, text, &self.config))
            .unwrap_or_default();
        let active_lifecycle = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
            .filter(|endpoint| endpoint.status != ClientEndpointStatus::Online)
            // The panes say it themselves.
            .filter(|endpoint| {
                let has_panes = self.pane_surface.as_ref().is_some_and(|tab| !tab.panes.is_empty());
                endpoint.away_since.is_none() || !has_panes
            });
        if let Some(endpoint) = active_lifecycle {
            taken.push(endpoint_notices::render_lifecycle_banner(
                buffer,
                area,
                &endpoint.label,
                endpoint.status,
                &taken,
                &self.config,
            ));
        }
        let raised = !taken.is_empty();
        let toast = match (&self.visible_endpoint_notice, &self.visible_notification) {
            (Some(notice), _) if mobile => endpoint_notices::render_mobile_banner(
                buffer,
                area,
                notice,
                raised,
                &self.config,
            ),
            (Some(notice), _) => {
                endpoint_notices::render_notice(buffer, area, notice, &taken, &self.config)
            }
            (None, Some(notification)) if mobile => {
                notifications::render_mobile_notification_banner(
                    buffer,
                    area,
                    notification,
                    raised,
                    &self.config,
                )
            }
            (None, Some(notification)) => notifications::render_visible_notification(
                buffer,
                area,
                notification,
                &taken,
                &self.config,
            ),
            (None, None) => Rect::default(),
        };
        taken.push(toast);
        (toast, taken)
    }

    /// Whether the control mode pill the tab row drew stays visible in the final
    /// frame: control mode, a drawn pill, and no overlay or error. Messages and
    /// popups stay in the pane area, never on the tab row.
    pub(super) fn prefix_pill_visible(&self, layout: ClientShellLayout) -> bool {
        self.mode == ClientShellMode::Prefix
            && !self.hits.tab_bar_prefix.is_empty()
            && self.overlay.is_none()
            && self.endpoint_error.is_none()
            && layout.mobile_header.is_empty()
    }

    fn compose_unavailable(&mut self, cols: u16, rows: u16) -> FrameData {
        let session = self.active_session().to_owned();
        let layout = self.layout(cols, rows);
        let mut buffer = Buffer::empty(Rect::new(0, 0, cols, rows));
        buffer.set_style(
            buffer.area,
            Style::default()
                .fg(self.config.palette.text)
                .bg(self.config.palette.panel_bg),
        );
        self.hits = ShellHitMap::default();
        let sidebar = if layout.sidebar.width > 0 {
            layout.sidebar
        } else {
            Rect::new(0, 1, cols, rows.saturating_sub(2))
        };
        let valid_navigation_target = !self.tree_selecting()
            && self.mode == ClientShellMode::Navigate
            && self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|target| self.navigation_target_valid(target));
        let pending_workspace_highlight =
            self.pending_workspace_highlight.as_ref().filter(|pending| {
                self.mode != ClientShellMode::Navigate
                    && pending.target.endpoint_id == self.active_endpoint_id
                    && self.navigation_target_valid(&pending.target)
            });
        // A resize invalidates pane geometry, not the healthy Local workspace chrome.
        let local_online = self.snapshot.is_some()
            && self.endpoints.len() == 1
            && !self.sidebar_collapsed
            && layout.sidebar.width > 0
            && self.endpoint_status(&self.active_endpoint_id) == Some(ClientEndpointStatus::Online);
        let mut render_state = render::ShellRenderState {
            tree: &self.tree,
            tree_selector: self.tree_selecting(),
            input_to_pane: false,
            now: self
                .last_composed_at
                .unwrap_or_else(std::time::Instant::now),
            machine_diagnostics: &self.machine_diagnostics,
            endpoints: &self.endpoints,
            active_endpoint_id: &self.active_endpoint_id,
            collapsed_endpoints: &self.collapsed_endpoints,
            collapsed_groups: &self.collapsed_groups,
            remote_collapsed_groups: &self.remote_collapsed_groups,
            workspace_scroll: &mut self.workspace_scroll,
            agent_scroll: &mut self.agent_scroll,
            tab_scroll: &mut self.tab_scroll,
            tab_bar: &self.tab_bar,
            reveal_focused_workspace: &mut self.reveal_focused_workspace,
            reveal_focused_tab: &mut self.reveal_focused_tab,
            sidebar_collapsed: false,
            sidebar_section_split: self.sidebar_section_split,
            tab_drag_insert_index: None,
            selected_workspace_id: self
                .navigate_workspace_id
                .as_ref()
                .filter(|_| valid_navigation_target)
                .or_else(|| pending_workspace_highlight.map(|pending| &pending.target)),
            reveal_navigation_workspace: &mut self.reveal_navigation_workspace,
            workspace_drop_indicator_row: None,
            pills: super::pills::PillContext {
                session: &session,
                prefix: self.mode == ClientShellMode::Prefix,
                hint: self.overlay.is_none(),
                session_cells: super::pills::SESSION_MAX_CELLS,
                now: self.pill_clock,
                zoomed: false,
            },
        };
        if render_state.tree_selector || (!self.sidebar_collapsed && !layout.sidebar.is_empty()) {
            render_state.draw_tree(
                &mut buffer,
                sidebar,
                self.snapshot.as_deref(),
                &self.config,
                &mut self.hits,
            );
        } else {
            super::endpoint_sidebar::render_expanded(
                &mut buffer,
                sidebar,
                self.config.sidebar_right && !layout.sidebar.is_empty(),
                self.snapshot.as_deref(),
                &self.config,
                &mut render_state,
                &mut self.hits,
            );
        }
        if !self.config.mouse_capture {
            self.hits = ShellHitMap::default();
        }
        let message = self.endpoint_error.clone().unwrap_or_else(|| {
            let status = self
                .endpoint_status(&self.active_endpoint_id)
                .unwrap_or(ClientEndpointStatus::Connecting);
            let (_, label, _) = endpoint_status_presentation(status, &self.config.palette);
            format!(
                "{}: {label}. Select a connected machine.",
                self.active_endpoint_label()
            )
        });
        let message_area = if layout.sidebar.width > 0 {
            layout.pane_surface
        } else {
            Rect::new(0, 0, cols, 1)
        };
        if !local_online || self.endpoint_error.is_some() {
            render::put_text(
                &mut buffer,
                message_area.x,
                message_area.y,
                message_area.width,
                &message,
                Style::default().fg(self.config.palette.overlay0),
            );
        }
        let status_area = self.status_area(layout, cols, rows);
        let mode_bar = render::render_mode_bar(
            &mut buffer,
            status_area,
            self.mode,
            self.control_mode_used,
            None,
            self.endpoint_error.as_deref(),
            &self.config,
            self.tree_selecting(),
        );
        if let Some(notice) = &self.visible_endpoint_notice {
            // The status line above and the mode bar below stay readable.
            let panes = layout.pane_surface;
            let top = panes.y.max(message_area.y + 1);
            let bottom = mode_bar.map_or(rows, |bar| bar.y).min(panes.bottom());
            let area = Rect::new(panes.x, top, panes.width, bottom.saturating_sub(top));
            self.hits.notification_toast = if layout.mobile_header.is_empty() {
                endpoint_notices::render_notice(&mut buffer, area, notice, &[], &self.config)
            } else {
                endpoint_notices::render_mobile_banner(
                    &mut buffer,
                    area,
                    notice,
                    false,
                    &self.config,
                )
            };
        }
        // A retired rename still owns the draft and keyboard input. Show its reason
        // and cancel control even before the replacement's first pane surface. The
        // machine box is how to reach a machine at all.
        let cursor = match &self.overlay {
            Some(ClientShellOverlay::Machine(view)) => {
                let shown = self.shown_in_box(view);
                render::render_machine_overlay(&mut buffer, view, &shown, &self.config.palette)
                    .and_then(|rendered| {
                        self.hits.machine_box = rendered.machine_box;
                        rendered.cursor
                    })
            }
            Some(ClientShellOverlay::Rename(prompt))
                if matches!(prompt.target, ClientRenameTarget::Agent(_)) =>
            {
                render::render_rename_overlay(&mut buffer, prompt, &self.config.palette).and_then(
                    |r| {
                        self.hits.overlay_primary = r.primary;
                        self.hits.overlay_clear = r.clear;
                        self.hits.overlay_cancel = r.cancel;
                        r.cursor
                    },
                )
            }
            _ => None,
        };
        FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, cursor, &[])
    }

    pub(crate) fn compose(
        &mut self,
        cols: u16,
        rows: u16,
    ) -> Option<crate::client::frame_output::ComposedFrame> {
        self.look_at_place();
        let navigator_frame = self.begin_navigator_frame();
        self.last_composed_at = Some(std::time::Instant::now());
        self.selection_repaint_deadline = None;
        let session = self.active_session().to_owned();
        if self.last_composed_size != Some((cols, rows))
            && (self.mode == ClientShellMode::Navigate || self.tree.index_preview.is_some())
        {
            self.reveal_navigation_workspace = true;
            self.reveal_mobile_workspace = true;
        }
        self.last_composed_size = Some((cols, rows));
        let selector = self.tree_selecting();
        self.tree.deadline = None;
        let has_list = !self.sidebar_collapsed && !self.layout(cols, rows).sidebar.is_empty();
        // The bar has the tabs of all machines also without the list.
        if selector || has_list || self.endpoints.len() > 1 {
            self.project_tree();
        }
        let valid_navigation_target = !self.tree_selecting()
            && self.mode == ClientShellMode::Navigate
            && self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|target| self.navigation_target_valid(target));
        let pending_workspace_highlight =
            self.pending_workspace_highlight.as_ref().filter(|pending| {
                self.mode != ClientShellMode::Navigate
                    && pending.target.endpoint_id == self.active_endpoint_id
                    && self.navigation_target_valid(&pending.target)
            });
        if self.snapshot.is_none() || self.pane_surface.is_none() {
            let mut f = crate::client::frame_output::ComposedFrame::from(
                self.compose_unavailable(cols, rows),
            );
            f.navigator_frame = navigator_frame;
            return Some(f);
        }
        let snapshot = self.snapshot.as_deref()?;
        // Do not compose a retained surface while waiting for its matching snapshot or
        // connection generation.
        if self.pending_pane_surface.is_some()
            || self.pane_surface_generation != self.active_snapshot_generation
        {
            return None;
        }
        let surface = self.pane_surface.as_ref()?;
        if snapshot.revision != surface.projection_revision {
            return None;
        }
        let layout = self.layout(cols, rows);
        if self.last_tab_bar_width != Some(layout.tab_bar.width) {
            self.last_tab_bar_width = Some(layout.tab_bar.width);
            self.reveal_focused_tab = true;
        }
        let status_widths = render::tab_bar_status_widths(
            snapshot,
            &self.config,
            &session,
            self.mode == ClientShellMode::Prefix,
        );
        if self.last_tab_bar_status_widths != Some(status_widths) {
            self.last_tab_bar_status_widths = Some(status_widths);
            self.reveal_focused_tab = true;
        }
        let focused_tab_zoomed = snapshot
            .tabs
            .iter()
            .find(|tab| Some(&tab.tab_id) == snapshot.focused_tab_id.as_ref())
            .is_some_and(|tab| tab.zoomed);
        let tab_drag_insert_index = match &self.chrome_drag {
            Some(ClientChromeDrag::Tab { insert_index, .. }) => *insert_index,
            _ => None,
        };
        let workspace_drop_indicator_row = match &self.chrome_drag {
            Some(ClientChromeDrag::Workspace { target, .. }) => {
                target.as_ref().map(|(_, row)| *row)
            }
            _ => None,
        };
        let mut buffer = Buffer::empty(Rect::new(0, 0, cols, rows));
        self.hits = render::render_shell(
            &mut buffer,
            layout,
            snapshot,
            &self.config,
            render::ShellRenderState {
                tree: &self.tree,
                tree_selector: self.tree_selecting(),
                // Control mode acts on the focused pane, so its row stays marked.
                input_to_pane: matches!(
                    self.mode,
                    ClientShellMode::Terminal | ClientShellMode::Prefix
                ) && self.overlay.is_none()
                    && !self.popup_pending
                    && (self.popup_terminal_id.is_none() || self.peeked().is_some()),
                now: self
                    .last_composed_at
                    .unwrap_or_else(std::time::Instant::now),
                machine_diagnostics: &self.machine_diagnostics,
                endpoints: &self.endpoints,
                active_endpoint_id: &self.active_endpoint_id,
                collapsed_endpoints: &self.collapsed_endpoints,
                collapsed_groups: &self.collapsed_groups,
                remote_collapsed_groups: &self.remote_collapsed_groups,
                workspace_scroll: &mut self.workspace_scroll,
                agent_scroll: &mut self.agent_scroll,
                tab_scroll: &mut self.tab_scroll,
                tab_bar: &self.tab_bar,
                reveal_focused_workspace: &mut self.reveal_focused_workspace,
                reveal_focused_tab: &mut self.reveal_focused_tab,
                sidebar_collapsed: self.sidebar_collapsed,
                sidebar_section_split: self.sidebar_section_split,
                tab_drag_insert_index,
                selected_workspace_id: self
                    .navigate_workspace_id
                    .as_ref()
                    .filter(|_| valid_navigation_target)
                    .or_else(|| pending_workspace_highlight.map(|pending| &pending.target)),
                reveal_navigation_workspace: &mut self.reveal_navigation_workspace,
                workspace_drop_indicator_row,
                pills: super::pills::PillContext {
                    session: &session,
                    prefix: self.mode == ClientShellMode::Prefix,
                hint: self.overlay.is_none(),
                session_cells: super::pills::SESSION_MAX_CELLS,
                    now: self.pill_clock,
                    zoomed: focused_tab_zoomed,
                },
            },
        );
        self.hits.panes_of = Some(self.active_endpoint_id.clone());
        self.hits.panes = surface
            .panes
            .iter()
            .map(|pane| PaneHit {
                rect: Rect::new(
                    layout.pane_surface.x.saturating_add(pane.rect.x),
                    layout.pane_surface.y.saturating_add(pane.rect.y),
                    pane.rect.width,
                    pane.rect.height,
                ),
                inner_rect: Rect::new(
                    layout.pane_surface.x.saturating_add(pane.inner_rect.x),
                    layout.pane_surface.y.saturating_add(pane.inner_rect.y),
                    pane.inner_rect.width,
                    pane.inner_rect.height,
                ),
                scrollbar_rect: pane.scrollbar_rect.map(|rect| {
                    Rect::new(
                        layout.pane_surface.x.saturating_add(rect.x),
                        layout.pane_surface.y.saturating_add(rect.y),
                        rect.width,
                        rect.height,
                    )
                }),
                scroll: pane.scroll.map(|metrics| crate::pane::ScrollMetrics {
                    offset_from_bottom: usize::try_from(metrics.offset_from_bottom)
                        .unwrap_or(usize::MAX),
                    max_offset_from_bottom: usize::try_from(metrics.max_offset_from_bottom)
                        .unwrap_or(usize::MAX),
                    viewport_rows: usize::try_from(metrics.viewport_rows).unwrap_or(usize::MAX),
                }),
                pane_id: pane.pane_id.clone(),
                popup: false,
                mouse_reporting: pane.mouse_reporting,
                sgr_pixel_mouse: pane.sgr_pixel_mouse,
                pixel_width: pane.pixel_width,
                pixel_height: pane.pixel_height,
            })
            .collect();
        let topology_signature = pane_surface_topology_signature(surface);
        self.hits.pane_splits = surface
            .splits
            .iter()
            .map(|split| PaneSplitHit {
                direction: split.direction,
                pos: match split.direction {
                    crate::protocol::PaneSurfaceSplitDirection::Horizontal => {
                        layout.pane_surface.x.saturating_add(split.pos)
                    }
                    crate::protocol::PaneSurfaceSplitDirection::Vertical => {
                        layout.pane_surface.y.saturating_add(split.pos)
                    }
                },
                area: Rect::new(
                    layout.pane_surface.x.saturating_add(split.area.x),
                    layout.pane_surface.y.saturating_add(split.area.y),
                    split.area.width,
                    split.area.height,
                ),
                hit_rect: Rect::new(
                    layout.pane_surface.x.saturating_add(split.hit_rect.x),
                    layout.pane_surface.y.saturating_add(split.hit_rect.y),
                    split.hit_rect.width,
                    split.hit_rect.height,
                ),
                path: split.path.clone(),
                topology_signature,
            })
            .collect();
        if !self.config.mouse_capture {
            self.hits.pane_splits.clear();
        }
        let mode_bar_area = if layout.mobile_header.is_empty()
            && self.config.tab_bar_position == TabBarPositionConfig::Bottom
            && !layout.tab_bar.is_empty()
        {
            layout.tab_bar
        } else {
            layout.pane_surface
        };
        let temporary_tree =
            selector && (self.sidebar_collapsed || !layout.mobile_header.is_empty());
        let mobile_navigate_panel = (temporary_tree || !layout.mobile_header.is_empty())
            && self.mode == ClientShellMode::Navigate
            && self.endpoint_error.is_none();
        // A drawn control mode pill replaces the mode bar, so the tab row
        // stays usable; only when nothing painted later covers it (G6).
        let prefix_on_tab_row = self.prefix_pill_visible(layout);
        self.hits.control_mode_on_tab_row = prefix_on_tab_row;
        let mode_bar = if mobile_navigate_panel || self.overlay.is_some() || prefix_on_tab_row {
            None
        } else {
            render::render_mode_bar(
                &mut buffer,
                mode_bar_area,
                self.mode,
                self.control_mode_used,
                self.copy_mode.as_ref(),
                self.endpoint_error.as_deref(),
                &self.config,
                selector,
            )
        };
        if mode_bar == Some(layout.tab_bar) {
            self.hits.tabs.clear();
            self.hits.far_tabs.clear();
            self.hits.new_tab = Rect::default();
            self.hits.tab_scroll_left = Rect::default();
            self.hits.tab_scroll_right = Rect::default();
        }
        let mut frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
        let mode_bar_cells = mode_bar.map(|bar| {
            let start = usize::from(bar.y) * usize::from(frame.width) + usize::from(bar.x);
            frame.cells[start..start + usize::from(bar.width)].to_vec()
        });
        blit_pane_surface(&mut frame, &surface.frame, layout.pane_surface);
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        if self.has_far_chrome() {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            let drawn = self.draw_far_chrome(&mut composed);
            let cursor = cursor.filter(|_| !drawn.hides_cursor);
            self.hits.veils = drawn.veils;
            self.hits.veils_change = drawn.next;
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        let mut occlusion = crate::kitty_graphics::surface::Occlusion::default();
        let has_selection = self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.is_visible());
        let has_search = self
            .copy_mode
            .as_ref()
            .is_some_and(|copy_mode| !copy_mode.search_matches.is_empty());
        if has_selection || has_search {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            for hit in &self.hits.panes {
                let copy_surface_coherent =
                    client_copy_surface_coherent(self.copy_mode.as_ref(), hit);
                if copy_surface_coherent {
                    render_client_copy_search_highlights(
                        &mut composed,
                        self.copy_mode.as_ref(),
                        hit,
                        &self.config.palette,
                        false,
                        &mut occlusion,
                    );
                }
                let selection_is_stale_copy_projection = !copy_surface_coherent
                    && self.copy_mode.as_ref().is_some_and(|copy_mode| {
                        copy_mode.pane_id == hit.pane_id
                            && self
                                .selection
                                .as_ref()
                                .is_some_and(|selection| selection.pane_id == hit.pane_id)
                    });
                if !selection_is_stale_copy_projection {
                    if let Some(selection) =
                        self.selection.as_ref().filter(|s| s.pane_id == hit.pane_id)
                    {
                        for rect in selection.visible_rects(hit.inner_rect, hit.scroll) {
                            occlusion.cover(rect);
                        }
                    }
                    crate::ui::render_selection_highlight(
                        self.selection.as_ref(),
                        &mut composed,
                        &hit.pane_id,
                        hit.inner_rect,
                        hit.scroll,
                        &self.config.palette,
                        crate::terminal_theme::TerminalTheme {
                            background: self.host_theme.background,
                            ..Default::default()
                        },
                    );
                }
                if copy_surface_coherent {
                    render_client_copy_search_highlights(
                        &mut composed,
                        self.copy_mode.as_ref(),
                        hit,
                        &self.config.palette,
                        true,
                        &mut occlusion,
                    );
                }
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        self.render_link_hover(&mut frame, &mut occlusion);
        if self.mode == ClientShellMode::Copy {
            frame.cursor = None;
            if let Some(copy_mode) = self.copy_mode.as_ref() {
                if let Some(hit) = self.hits.panes.iter().find(|hit| {
                    hit.pane_id == copy_mode.pane_id
                        && client_copy_surface_coherent(Some(copy_mode), hit)
                }) {
                    let viewport_top = copy_mode
                        .max_offset_from_bottom
                        .saturating_sub(copy_mode.offset_from_bottom)
                        .min(u32::MAX as usize) as u32;
                    let viewport_row = copy_mode.cursor.row.saturating_sub(viewport_top);
                    let x = hit.inner_rect.x.saturating_add(copy_mode.cursor.col);
                    let y = hit.inner_rect.y.saturating_add(viewport_row as u16);
                    if viewport_row < u32::from(hit.inner_rect.height)
                        && copy_mode.cursor.col < hit.inner_rect.width
                        && x < frame.width
                        && y < frame.height
                    {
                        let mut composed = frame.to_ratatui_buffer()?;
                        occlusion.cover(Rect::new(x, y, 1, 1));
                        composed[(x, y)].set_style(
                            Style::default()
                                .fg(match self.config.palette.panel_bg {
                                    ratatui::style::Color::Reset => self.config.palette.surface_dim,
                                    color => color,
                                })
                                .bg(self.config.palette.accent)
                                .add_modifier(Modifier::BOLD),
                        );
                        frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
                    } else {
                        frame.cursor = None;
                    }
                }
            }
        }
        if self.peeked().is_some() {
            let cursor = frame.cursor.take();
            let mut composed = frame.to_ratatui_buffer()?;
            peek::dim(&mut composed, layout.pane_surface, &self.config.palette, &self.host_theme);
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        // Everything covered from here on is chrome drawn over pane text.
        let link_chrome_mark = occlusion.mark();
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        self.hits.notification_toast = Rect::default();
        let has_config_diagnostic = self.config_diagnostic.is_some();
        let active_lifecycle = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
            .filter(|endpoint| endpoint.status != ClientEndpointStatus::Online)
            .map(|endpoint| (endpoint.label.clone(), endpoint.status));
        let mobile = !layout.mobile_header.is_empty();
        // A sidebar that opens over the panes takes their room for messages.
        let drawer = (temporary_tree
            && !mobile
            && self.mode == ClientShellMode::Navigate
            && self.overlay.is_none())
        .then(|| {
            let tabs = self.focused_tab_count();
            let layout = self.config.layout(cols, rows, false, tabs, self.sidebar_width);
            layout.sidebar
        });
        let mut message_area = layout.pane_surface;
        if let Some(drawer) = drawer {
            let (mut left, mut right) = (message_area.x, message_area.right());
            if self.config.sidebar_right {
                right = right.min(drawer.x);
            } else {
                left = left.max(drawer.right());
            }
            message_area.x = left.min(right);
            message_area.width = right.saturating_sub(left);
        }
        self.hits.popup = None;
        // A message stays in front of a card, which stays open for long. Another popup hides it.
        let messages_last = self.peeked().is_some();
        for messages in [!messages_last, messages_last] {
            if messages {
                let mut taken = Vec::new();
                if has_config_diagnostic
                    || active_lifecycle.is_some()
                    || self.visible_endpoint_notice.is_some()
                    || self.visible_notification.is_some()
                {
                    let cursor = frame.cursor.clone();
                    let mut composed = frame.to_ratatui_buffer()?;
                    let (toast, rects) = self.paint_status_overlays(&mut composed, message_area, mobile);
                    self.hits.notification_toast = toast;
                    taken = rects;
                    taken.iter().for_each(|rect| occlusion.cover(*rect));
                    frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
                }
                if let Some(feedback) = self.copy_feedback.as_ref() {
                    let cursor = frame.cursor.clone();
                    let mut composed = frame.to_ratatui_buffer()?;
                    let position = self.config.clipboard_toast_position;
                    let copied = message::Message {
                        kind: message::MessageKind::Copied,
                        title: &feedback.message,
                        body: "",
                    };
                    let place = message::Place::clipboard(position, 0);
                    let place = copied.beside(message_area, place, &taken);
                    occlusion.cover(copied.draw(&mut composed, message_area, place, &self.config));
                    frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
                }
                continue;
            }
            if let Some(popup) = surface.popup.as_deref() {
                    let width = popup.width.map(client_popup_size);
                    let height = popup.height.map(client_popup_size);
                    if let Some(geometry) =
                        crate::popup_size::resolve_popup_geometry(width, height, layout.pane_surface)
                    {
                        let geometry = match self.peeked() {
                            Some(_) => geometry.as_card(),
                            None => geometry,
                        };
                        occlusion.start_popup(geometry.outer);
                        if self.hits.notification_toast.intersects(geometry.outer) {
                            self.hits.notification_toast = Rect::default();
                        }
                        self.hits.link_popup = Some((
                            occlusion.regions_since(link_chrome_mark).len(),
                            geometry.inner,
                        ));
                        let mut composed = frame.to_ratatui_buffer()?;
                        let block = ratatui::widgets::Block::default()
                            .borders(ratatui::widgets::Borders::ALL)
                            .border_style(ratatui::style::Style::default().fg(self.config.palette.accent))
                            .title(popup.title.clone())
                            .style(ratatui::style::Style::default().bg(self.config.palette.panel_bg));
                        ratatui::widgets::Widget::render(
                            ratatui::widgets::Clear,
                            geometry.outer,
                            &mut composed,
                        );
                        ratatui::widgets::Widget::render(block, geometry.outer, &mut composed);
                        if let Some(bar) = self.peek_bar() {
                            let now = self.last_composed_at.unwrap_or_else(std::time::Instant::now);
                            let (close, next) = bar.draw(&mut composed, geometry.outer, &self.config, now);
                            self.hits.peek_close = close;
                            let ticks = [self.hits.tree_age_deadline, next];
                            self.hits.tree_age_deadline = ticks.into_iter().flatten().min();
                        }
                        frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
                        blit_pane_surface(&mut frame, &popup.frame, geometry.inner);
                        self.hits.popup = Some(PaneHit {
                            rect: geometry.outer,
                            inner_rect: geometry.inner,
                            scrollbar_rect: None,
                            scroll: None,
                            pane_id: popup.terminal_id.clone(),
                            popup: true,
                            mouse_reporting: popup.mouse_reporting,
                            sgr_pixel_mouse: popup.sgr_pixel_mouse,
                            pixel_width: popup.pixel_width,
                            pixel_height: popup.pixel_height,
                        });
                    }
                }
        }
        if (temporary_tree || !layout.mobile_header.is_empty())
            && self.mode == ClientShellMode::Navigate
            && self.overlay.is_none()
        {
            let mut composed = frame.to_ratatui_buffer()?;
            occlusion.cover(composed.area);
            if temporary_tree {
                let area = drawer.unwrap_or(composed.area);
                ratatui::widgets::Widget::render(ratatui::widgets::Clear, area, &mut composed);
                self.hits.workspaces.clear();
                self.hits.agents.clear();
                self.hits.machines.clear();
                self.hits.endpoint_agents.clear();
                self.hits.detached_agents.clear();
                tree_render::TreeView {
                    tree: &self.tree,
                    endpoints: &self.endpoints,
                    diagnostics: &self.machine_diagnostics,
                    active: Some(snapshot),
                    selecting: true,
                    input_to_pane: false,
                    reveal: std::mem::take(&mut self.reveal_navigation_workspace),
                    now: self
                        .last_composed_at
                        .unwrap_or_else(std::time::Instant::now),
                    icons: &self.config.sidebar_icons,
                }
                .draw(
                    &mut composed,
                    area,
                    &self.config,
                    &mut self.workspace_scroll,
                    &mut self.hits,
                );
            } else {
                super::mobile::render_mobile_switcher(
                    &mut composed,
                    Rect::new(0, 0, cols, rows),
                    snapshot,
                    &self.endpoints,
                    &self.active_endpoint_id,
                    &self.config,
                    self.navigate_workspace_id
                        .as_ref()
                        .filter(|_| valid_navigation_target),
                    &mut self.mobile_switcher_scroll,
                    &mut self.reveal_mobile_workspace,
                    &mut self.hits,
                );
            }
            if mobile {
                // The whole screen is covered now, with any message below it.
                self.hits.notification_toast = Rect::default();
            }
            if let Some((label, status)) = active_lifecycle.as_ref().filter(|_| mobile) {
                let _ = endpoint_notices::render_lifecycle_banner(
                    &mut composed,
                    Rect::new(0, 2, cols, rows.saturating_sub(2)),
                    label,
                    *status,
                    &[],
                    &self.config,
                );
            }
            if let Some(notice) = self.visible_endpoint_notice.as_ref().filter(|_| mobile) {
                self.hits.notification_toast = endpoint_notices::render_mobile_banner(
                    &mut composed,
                    layout.pane_surface,
                    notice,
                    active_lifecycle.is_some(),
                    &self.config,
                );
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
            self.hits.panes.clear();
            self.hits.pane_splits.clear();
            self.hits.popup = None;
        }
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        if let Some(bar) = mode_bar {
            occlusion.cover(bar);
        }
        let (mut about_max_scroll, mut close_max_scroll) = (None, None);
        if self.marked_place().is_some() {
            let mut composed = frame.to_ratatui_buffer()?;
            if let Some(field) = self.draw_place(&mut composed) {
                occlusion.cover(field);
                frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
            }
        }
        let overlay = self.overlay.as_ref();
        if let Some(overlay) = overlay.filter(|one| !matches!(one, ClientShellOverlay::Place(_))) {
            let mut composed = frame.to_ratatui_buffer()?;
            let cursor = if let ClientShellOverlay::ContextMenu(menu) = overlay {
                let rendered =
                    render::render_context_menu(&mut composed, menu, &self.config.palette)?;
                occlusion.cover(rendered.area);
                self.hits.context_menu_rows = rendered.menu_rows;
                None
            } else if let ClientShellOverlay::CommandPalette(palette) = overlay {
                if self.mode == ClientShellMode::Copy {
                    self.hits.copy_link_surface = Some(surface.surface_revision);
                    self.hits.link_covered = occlusion.regions_since(link_chrome_mark).to_vec();
                    self.hits.palette_link_cover = Some(self.hits.link_covered.len());
                }
                let rows = self.palette_rows(palette);
                let rendered = render::render_command_palette(
                    &mut composed,
                    palette,
                    rows,
                    &mut self.hits,
                    &self.config.palette,
                );
                occlusion.cover(rendered.area);
                rendered.cursor
            } else if let ClientShellOverlay::Machine(view) = overlay {
                let shown = self.shown_in_box(view);
                let rendered = render::render_machine_overlay(
                    &mut composed,
                    view,
                    &shown,
                    &self.config.palette,
                )?;
                occlusion.cover(rendered.area);
                self.hits.machine_box = rendered.machine_box;
                rendered.cursor
            } else if let ClientShellOverlay::StartAgent(view) = overlay {
                let programs = self.programs_in(view);
                let machines = self.start_machines();
                let machines = machines.iter().map(|e| (e.label.clone(), e.endpoint_id == view.machine));
                let machines: Vec<_> = machines.collect();
                let rendered = render::render_start_agent_overlay(
                    &mut composed,
                    view,
                    (programs, &machines),
                    &self.config.palette,
                )?;
                occlusion.cover(rendered.area);
                self.hits.machine_box = rendered.machine_box;
                rendered.cursor
            } else if let ClientShellOverlay::GlobalMenu(menu) = overlay {
                let rendered = render::render_global_menu(
                    &mut composed,
                    self.hits.global_launcher,
                    menu,
                    snapshot,
                    &self.config.palette,
                )?;
                occlusion.cover(rendered.area);
                self.hits.global_menu_rows = rendered.menu_rows;
                None
            } else {
                let rendered = render::render_client_overlay(
                    &mut composed,
                    overlay,
                    snapshot,
                    &self.endpoints,
                    &self.active_endpoint_id,
                    &self.config,
                )?;
                occlusion.cover(rendered.area);
                self.hits.overlay_primary = rendered.primary;
                self.hits.overlay_clear = rendered.clear;
                self.hits.overlay_cancel = rendered.cancel;
                self.hits.navigator_popup = rendered.navigator_popup;
                self.hits.navigator_search = rendered.navigator_search;
                self.hits.navigator_rows = rendered.navigator_rows;
                self.hits.navigator_selected_row = rendered.navigator_selected_row;
                self.hits.navigator_scrollbar = rendered.navigator_scrollbar;
                self.hits.navigator_scroll_metrics = rendered.navigator_scroll_metrics;
                self.hits.worktree_search = rendered.worktree_search;
                self.hits.worktree_rows = rendered.worktree_rows;
                self.hits.help_popup = rendered.help_popup;
                self.hits.help_scrollbar = rendered.help_scrollbar;
                self.hits.help_scroll_metrics = rendered.help_scroll_metrics;
                self.hits.help_max_scroll = rendered.help_max_scroll;
                close_max_scroll = rendered.close_list_max_scroll;
                about_max_scroll = rendered.about_max_scroll;
                self.hits.settings_popup = rendered.settings_popup;
                self.hits.settings_tabs = rendered.settings_tabs;
                self.hits.settings_choices = rendered.settings_choices;
                rendered.cursor
            };
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        if let (Some(ClientShellOverlay::Inspection(view)), Some(max)) = (self.overlay.as_mut(), about_max_scroll) {
            view.max_scroll = max;
            view.scroll = view.scroll.min(max);
        }
        if let (Some(ClientShellOverlay::ConfirmClose(confirm)), Some(max)) = (self.overlay.as_mut(), close_max_scroll) {
            self.hits.close_list_max_scroll = max;
            if let Some(list) = confirm.space.as_mut().or(confirm.list.as_mut()) {
                list.scroll = list.scroll.min(max);
                list.is_read |= list.scroll == max;
            }
        }
        if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
            help.scroll = help.scroll.min(self.hits.help_max_scroll);
        }
        if self.endpoint_status(&self.active_endpoint_id) != Some(ClientEndpointStatus::Online) {
            frame.cursor = None;
            self.hits.panes.clear();
            self.hits.pane_splits.clear();
            self.hits.popup = None;
        }
        self.hits.copy_link_surface =
            (self.mode == ClientShellMode::Copy).then_some(surface.surface_revision);
        self.hits.link_covered = occlusion.regions_since(link_chrome_mark).to_vec();
        if self.hits.popup.is_none() {
            self.hits.link_popup = None;
        }
        let graphics = self.compose_graphics(layout, &occlusion);
        if self.overlay.is_none() {
            self.tree.deadline = self.next_tree_tick();
        }
        Some(crate::client::frame_output::ComposedFrame {
            frame,
            graphics,
            navigator_frame,
        })
    }
}

pub(super) fn client_copy_surface_coherent(
    copy_mode: Option<&ClientCopyModeState>,
    hit: &PaneHit,
) -> bool {
    copy_mode
        .filter(|copy_mode| copy_mode.pane_id == hit.pane_id)
        .is_none_or(|copy_mode| {
            copy_mode.geometry == (hit.inner_rect.width, hit.inner_rect.height)
                && hit.scroll.is_some_and(|scroll| {
                    scroll.offset_from_bottom == copy_mode.offset_from_bottom
                        && scroll.max_offset_from_bottom == copy_mode.max_offset_from_bottom
                })
        })
}

fn render_client_copy_search_highlights(
    buffer: &mut Buffer,
    copy_mode: Option<&ClientCopyModeState>,
    hit: &PaneHit,
    palette: &Palette,
    current_only: bool,
    occlusion: &mut crate::kitty_graphics::surface::Occlusion,
) {
    let Some(copy_mode) = copy_mode.filter(|copy_mode| copy_mode.pane_id == hit.pane_id) else {
        return;
    };
    if hit.inner_rect.is_empty() {
        return;
    }
    let top = copy_mode
        .max_offset_from_bottom
        .saturating_sub(copy_mode.offset_from_bottom)
        .min(u32::MAX as usize) as u32;
    let bottom = top.saturating_add(u32::from(hit.inner_rect.height.saturating_sub(1)));
    let style = if current_only {
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.text).bg(palette.surface1)
    };
    for (index, text_match) in copy_mode.search_matches.iter().enumerate() {
        if (copy_mode.search_current == Some(index)) != current_only
            || text_match.end.row < top
            || text_match.start.row > bottom
        {
            continue;
        }
        let start_row = text_match.start.row.max(top);
        let end_row = text_match.end.row.min(bottom);
        for absolute_row in start_row..=end_row {
            let viewport_row = absolute_row.saturating_sub(top) as u16;
            let start_col = if absolute_row == text_match.start.row {
                text_match.start.col
            } else {
                0
            };
            let end_col = if absolute_row == text_match.end.row {
                text_match.end.col
            } else {
                hit.inner_rect.width.saturating_sub(1)
            };
            let end_col = end_col.min(hit.inner_rect.width.saturating_sub(1));
            occlusion.cover(Rect::new(
                hit.inner_rect.x.saturating_add(start_col),
                hit.inner_rect.y.saturating_add(viewport_row),
                end_col.saturating_add(1).saturating_sub(start_col),
                1,
            ));
            for col in start_col..=end_col {
                buffer[(
                    hit.inner_rect.x.saturating_add(col),
                    hit.inner_rect.y.saturating_add(viewport_row),
                )]
                    .set_style(style);
            }
        }
    }
}

fn client_popup_size(size: crate::protocol::ClientShellPopupSize) -> crate::popup_size::PopupSize {
    match size {
        crate::protocol::ClientShellPopupSize::Cells(cells) => {
            crate::popup_size::PopupSize::Cells(cells)
        }
        crate::protocol::ClientShellPopupSize::Percent(percent) => {
            crate::popup_size::PopupSize::Percent(percent)
        }
    }
}
