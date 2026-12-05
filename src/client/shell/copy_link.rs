//! Keyboard counterpart of Ctrl-click. Uses the same server lookup and host URL policy,
//! but never replays mouse input or acts on a reply for a different copy cursor.
use super::*;
use crate::api::schema::{Method, PaneLinkActivateParams, PaneTextPoint, ResponseResult};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CopyLinkTarget {
    params: PaneLinkActivateParams,
    cursor: PaneTextPoint,
    rect: Rect,
    endpoint: ClientEndpointId,
    generation: Option<u64>,
    copy_session: u64,
}

impl ClientShellState {
    fn copy_link_target(&self) -> Option<CopyLinkTarget> {
        self.copy_link_target_below(None)
    }

    /// The palette may use its own covered cell, but not a cell obscured by other chrome.
    pub(super) fn palette_copy_link_target(&self) -> Option<CopyLinkTarget> {
        self.copy_link_target_below(self.hits.palette_link_cover)
    }

    fn copy_link_target_below(&self, palette_cover: Option<usize>) -> Option<CopyLinkTarget> {
        let copy = self.copy_mode.as_ref()?;
        let snapshot = self.snapshot.as_ref()?;
        let surface = self.pane_surface.as_ref()?;
        if self.mode != ClientShellMode::Copy
            || (self.overlay.is_some()
                && !(palette_cover.is_some()
                    && matches!(self.overlay, Some(ClientShellOverlay::CommandPalette(_)))))
            || self.popup_pending
            || surface.popup.is_some()
            || self.outer_focused == Some(false)
            || copy.search_prompt.is_some()
            || self.pending_pane_surface.is_some()
            || self.pane_surface_generation != self.active_snapshot_generation
            || self.hits.copy_link_surface != Some(surface.surface_revision)
            || surface.boot_id != snapshot.boot_id
            || surface.projection_revision != snapshot.revision
            || snapshot.focused_pane_id.as_deref() != Some(copy.pane_id.as_str())
            || !self.endpoint_is_online(&self.active_endpoint_id)
            || self.copy_operation_in_flight
            || !self.copy_operation_queue.is_empty()
            || self.pane_scroll_targets.contains_key(&copy.pane_id)
            || self.pane_scroll_in_flight.contains_key(&copy.pane_id)
        {
            return None;
        }
        let pane = surface
            .panes
            .iter()
            .find(|p| p.pane_id == copy.pane_id && p.focused)?;
        let hit = self
            .hits
            .panes
            .iter()
            .find(|hit| !hit.popup && hit.pane_id == copy.pane_id)?;
        if !super::composition::client_copy_surface_coherent(Some(copy), hit)
            || copy.content_revision != pane.content_revision
            || !pane.content_revision.is_multiple_of(2)
            || (pane.inner_rect.width, pane.inner_rect.height) != copy.geometry
            || pane.alternate_screen_active != copy.alternate_screen_active
        {
            return None;
        }
        let scroll = pane.scroll?;
        if scroll.offset_from_bottom != copy.offset_from_bottom as u64
            || scroll.max_offset_from_bottom != copy.max_offset_from_bottom as u64
        {
            return None;
        }
        let top = scroll
            .max_offset_from_bottom
            .checked_sub(scroll.offset_from_bottom)?;
        let row = u16::try_from(u64::from(copy.cursor.row).checked_sub(top)?).ok()?;
        let col = copy.cursor.col;
        let point = (
            hit.inner_rect.x.checked_add(col)?,
            hit.inner_rect.y.checked_add(row)?,
        );
        let (cols, rows) = self.last_composed_size?;
        if row >= hit.inner_rect.height
            || col >= hit.inner_rect.width
            || point.0 >= cols
            || point.1 >= rows
            || self
                .hits
                .link_covered
                .iter()
                .enumerate()
                .any(|(i, r)| Some(i) != palette_cover && r.contains(point.into()))
        {
            return None;
        }
        Some(CopyLinkTarget {
            params: PaneLinkActivateParams {
                pane_id: copy.pane_id.clone(),
                viewport_row: row,
                col,
                content_revision: Some(pane.content_revision),
                offset_from_bottom: Some(scroll.offset_from_bottom),
            },
            cursor: copy.cursor,
            rect: hit.inner_rect,
            endpoint: self.active_endpoint_id.clone(),
            generation: self.active_snapshot_generation,
            copy_session: self.copy_session_generation,
        })
    }

    pub(super) fn open_copy_link(&mut self, out: &mut ClientShellInput) {
        if self
            .pending_requests
            .values()
            .any(|p| matches!(p.kind, PendingEndpointKind::CopyLink(_)))
        {
            return;
        }
        let Some(target) = self.copy_link_target() else {
            return;
        };
        self.request_copy_link(target, out);
    }

    pub(super) fn request_copy_link(&mut self, target: CopyLinkTarget, out: &mut ClientShellInput) {
        self.push_endpoint_method_with_kind(
            Method::PaneLinkActivate(target.params.clone()),
            PendingEndpointKind::CopyLink(target),
            out,
        );
    }

    pub(super) fn complete_copy_link(
        &mut self,
        target: CopyLinkTarget,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        self.complete_displayed_copy_link(target, result, false)
    }

    pub(super) fn complete_displayed_copy_link(
        &mut self,
        target: CopyLinkTarget,
        result: Result<ResponseResult, ClientShellEndpointError>,
        palette: bool,
    ) -> (bool, Vec<ClientShellAction>) {
        let current = if palette {
            self.palette_copy_link_target()
        } else {
            self.copy_link_target()
        };
        if current.as_ref() != Some(&target) {
            return (false, Vec::new());
        }
        // An in-flight request already suppresses duplicates. Latch only if
        // activation succeeded, so a stale frame or failed lookup can be retried.
        let actions = match result {
            Ok(ResponseResult::PaneLinkActivated { handled: true, .. }) => Vec::new(),
            Ok(ResponseResult::PaneLinkActivated {
                url: Some(url),
                handled: false,
            }) if crate::app::actions::safe_web_url(&url).is_some()
                && !url.chars().any(|c| c.is_control() || c.is_whitespace()) =>
            {
                vec![ClientShellAction::OpenSafeWebUrl(url)]
            }
            Ok(ResponseResult::PaneLinkActivated { .. }) => {
                self.set_endpoint_error("No web link at the copy cursor");
                return (true, Vec::new());
            }
            Ok(_) => {
                self.set_endpoint_error("endpoint returned an unexpected link result");
                return (true, Vec::new());
            }
            Err(_) => return (true, Vec::new()),
        };
        if let Some(copy) = self.copy_mode.as_mut() {
            copy.link_open_latched = true;
        }
        (false, actions)
    }
}
