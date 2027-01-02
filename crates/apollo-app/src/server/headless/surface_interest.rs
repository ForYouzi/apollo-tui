use super::*;
use crate::protocol::endpoint::{
    EndpointLayoutWrite, EndpointLayoutWritten, EndpointSurfacePlaced, EndpointSurfacePlaces,
    LAYOUT_WRITTEN_KIND, SURFACE_PLACED_KIND,
};
use crate::server::client_transport::Together;

impl HeadlessServer {
    /// A tab of this window has panes of several machines, and some of them are here.
    pub(super) fn show_together(&mut self, client_id: u64, what: Together) -> bool {
        let client = self.clients.get(&client_id);
        if !client.is_some_and(ClientConnection::is_shell_client) {
            return false;
        }
        match what {
            Together::Places(wanted) => {
                wanted.boot_id == self.client_shell_boot_id && self.set_places(client_id, wanted)
            }
            Together::SeenElsewhere(wanted) => {
                if wanted.boot_id != self.client_shell_boot_id {
                    return false;
                }
                let panes = wanted.panes.iter();
                let panes = panes.filter_map(|id| Some(self.app.parse_pane_id(id)?.1)).collect();
                self.app.state.seen_elsewhere = panes;
                let changed = self.app.leave_out_panes();
                if changed {
                    self.apply_shell_tab_geometry(client_id);
                }
                changed
            }
            Together::Used => {
                if !client.is_some_and(|client| client.shell_surface_active) {
                    return false;
                }
                self.app.note_window_use();
                self.promote_client_to_foreground(client_id) | self.claim_shell_tab_geometry(client_id)
            }
            Together::Write(wanted) => self.write_layout(client_id, wanted),
        }
    }

    fn write_layout(&mut self, client_id: u64, wanted: EndpointLayoutWrite) -> bool {
        // An answer would say that nothing was written, and the last server can have done it.
        if wanted.boot_id != self.client_shell_boot_id {
            return false;
        }
        let result = self.app.write_layout(&wanted.intents, &wanted.only_in, wanted.keep_agents);
        let is_written = result.is_ok();
        let layout = self.app.layout_for_windows().filter(|_| is_written && wanted.intents.is_empty());
        let (made, error) = match result {
            Ok(made) => (made, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let written = EndpointLayoutWritten { boot_id: wanted.boot_id, id: wanted.id, made, layout, error };
        let data = serde_json::to_string(&written).unwrap_or_default();
        self.send_to_client(
            client_id,
            ServerMessage::EndpointControl { kind: LAYOUT_WRITTEN_KIND.into(), data },
        );
        is_written
    }

    /// Says which pictures are for these places. One of other places can be on its way, and the same
    /// room had another program then.
    fn tell_placed(&mut self, client_id: u64, wanted: &EndpointSurfacePlaces) {
        let Some(client) = self.clients.get(&client_id) else { return };
        let known = wanted.places.iter().map(|place| &place.pane_id);
        let known = known.filter(|pane| self.app.parse_pane_id(pane).is_some());
        let placed = EndpointSurfacePlaced {
            boot_id: wanted.boot_id.clone(),
            serial: wanted.serial,
            surface_revision: client.render_state.surface_revision(),
            panes: known.cloned().collect(),
        };
        let data = serde_json::to_string(&placed).unwrap_or_default();
        let kind = SURFACE_PLACED_KIND.into();
        self.send_to_client(client_id, ServerMessage::EndpointControl { kind, data });
    }

    /// Draws only these panes from now on, each in the room that the client has for it, and gives
    /// them that size. Which tab is in front here stays as it is.
    fn set_places(&mut self, client_id: u64, wanted: EndpointSurfacePlaces) -> bool {
        let place = |place: &crate::protocol::endpoint::EndpointSurfacePlace| {
            let (_, pane) = self.app.parse_pane_id(&place.pane_id)?;
            let rect = place.rect;
            Some(crate::ui::PlacedPane {
                asked: pane,
                pane,
                rect: Rect::new(rect.x, rect.y, rect.width, rect.height),
                focused: place.focused,
            })
        };
        let places: Vec<_> = wanted.places.iter().filter_map(place).collect();
        self.tell_placed(client_id, &wanted);
        if places.is_empty() {
            if std::mem::take(&mut self.app.state.places).is_empty() {
                return false;
            }
            return self.set_client_shell_surface_active(client_id, false).is_some();
        }
        if let Some(client) = self.clients.get_mut(&client_id) {
            let size = wanted.surface_size;
            client.terminal_size = (size.cols, size.rows);
            let cell = crate::kitty_graphics::HostCellSize {
                width_px: wanted.cell_width_px,
                height_px: wanted.cell_height_px,
            };
            if cell.is_known() {
                client.cell_size = cell;
            }
            client.pixel_mouse = wanted.pixel_mouse && cell.is_known();
        }
        let focus = |server: &Self| {
            let client = server.clients.get(&client_id)?;
            (client.is_active_shell_client() && client.outer_terminal_focus == Some(true))
                .then(|| server.shell_focus_target(client_id))
                .flatten()
        };
        let before = focus(self);
        let placed_before = !self.app.state.places.is_empty();
        self.app.state.places = places;
        self.app.show_overlays_in_places();
        if !placed_before {
            // The next picture is another one, also when this client saw a whole tab until now.
            self.set_client_shell_surface_active(client_id, true);
            return true;
        }
        let after = focus(self);
        if before != after {
            if let Some(target) = &before {
                self.send_shell_focus_target(target, crate::ghostty::FocusEvent::Lost);
            }
            if let Some(target) = &after {
                self.send_shell_focus_target(target, crate::ghostty::FocusEvent::Gained);
            }
        }
        self.apply_shell_tab_geometry(client_id);
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.request_repaint();
        }
        true
    }

    /// Apply a client-shell surface lease and return the resulting projection floor.
    ///
    /// Every `active: true` request advances the floor, even if the server already considered
    /// the connection active. That makes a new client activation epoch distinguishable from a
    /// delayed same-boot PaneSurface that was prepared for an earlier epoch.
    pub(super) fn set_client_shell_surface_active(
        &mut self,
        client_id: u64,
        active: bool,
    ) -> Option<(bool, u64)> {
        let focus_before = self.shell_focus_targets();
        let focused_tabs_before = self.focused_shell_tabs();
        let (changed, projection_revision) = {
            let client = self.clients.get_mut(&client_id)?;
            if !client.is_shell_client() {
                return None;
            }
            let changed = client.shell_surface_active != active;
            if active {
                client.shell_projection_revision =
                    client.shell_projection_revision.saturating_add(1);
                // Force the next control snapshot to carry this new floor instead of reusing a
                // same-boot cached snapshot from the prior surface epoch.
                client.shell_snapshot = None;
            }
            if !changed && !active {
                return Some((false, client.shell_projection_revision));
            }
            client.shell_surface_active = active;
            client.request_repaint();
            client.shell_graphics_delivery = Default::default();
            // The client drops target effects while its old source frame is frozen. Reset the
            // dedupe state whenever a viewer is (re)activated so the post-commit replay can
            // produce mouse/keyboard modes and graphics even when runtime demand is unchanged.
            if active {
                client.host_mouse_capture_active = None;
                client.host_sgr_pixels_active = None;
                client.host_keyboard_report_all_active = None;
            }
            client.clear_deferred_render();
            if !active {
                if let Some(writer) = &client.writer {
                    writer.discard_pending_render();
                }
            }
            (changed, client.shell_projection_revision)
        };
        let held_inputs = (!active && changed).then(|| {
            self.clients
                .get_mut(&client_id)
                .expect("checked client")
                .drain_shell_held_inputs()
        });

        if let Some(held_inputs) = held_inputs {
            self.release_client_shell_inputs(held_inputs);
            self.retire_native_graphics_for_client(client_id);
        }
        if changed {
            self.finish_shell_location_reconciliation(focus_before, &focused_tabs_before);
        }

        if active {
            self.promote_client_to_foreground(client_id);
            // Do not emit/cache a title during a frozen target activation. A committed client
            // explicitly requests the bounded replay after its coherent frame is visible.
            self.sent_window_title = None;
            self.resize_shared_runtime_to_effective_size();
            let focused_viewer_already_owns_tab = self
                .shell_tab_id_for_client(client_id)
                .is_some_and(|tab_id| {
                    self.clients.iter().any(|(&other_id, client)| {
                        other_id != client_id
                            && client.is_active_shell_client()
                            && client.outer_terminal_focus == Some(true)
                            && self.shell_tab_id_for_client(other_id).as_deref()
                                == Some(tab_id.as_str())
                    })
                });
            if !focused_viewer_already_owns_tab {
                self.claim_shell_tab_geometry(client_id);
            }
        } else {
            self.tab_geometry_controllers
                .retain(|_, controller_id| *controller_id != client_id);
            if self.foreground_client_id == Some(client_id) {
                self.promote_latest_remaining_client();
                self.resize_shared_runtime_to_effective_size();
            } else {
                self.sync_foreground_client_state();
            }
            self.reapply_controlled_shell_tab_geometry();
        }
        Some((changed || active, projection_revision))
    }
}
