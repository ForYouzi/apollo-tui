use super::*;
use crate::api::schema::{Method, PaneLinkActivateParams, PaneLinkRegion, ResponseResult};
use crate::protocol::SurfaceRect;
use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LinkHoverTarget {
    pane_id: String,
    inner_rect: Rect,
    source_rect: SurfaceRect,
    content_revision: u64,
    offset_from_bottom: Option<u64>,
    row: u16,
    col: u16,
}

impl LinkHoverTarget {
    fn place(&self) -> PaneLinkActivateParams {
        PaneLinkActivateParams {
            pane_id: self.pane_id.clone(),
            viewport_row: self.row,
            col: self.col,
            content_revision: Some(self.content_revision),
            offset_from_bottom: self.offset_from_bottom,
        }
    }

    fn same_content(&self, other: &Self) -> bool {
        self.pane_id == other.pane_id
            && self.inner_rect == other.inner_rect
            && self.source_rect == other.source_rect
            && self.content_revision == other.content_revision
            && self.offset_from_bottom == other.offset_from_bottom
    }
}

pub(super) struct LinkHover {
    target: LinkHoverTarget,
    pub(super) regions: Vec<PaneLinkRegion>,
    asks: Option<Asks>,
}

/// What the endpoint still has to say about a place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asks {
    Url,
    Path,
}

impl Asks {
    fn method(self) -> &'static str {
        match self {
            Self::Url => "pane.link.resolve",
            Self::Path => "pane.path.at",
        }
    }
}

impl ClientShellState {
    pub(super) fn clear_link_hover(&mut self) -> bool {
        self.link_hover
            .take()
            .is_some_and(|hover| !hover.regions.is_empty())
    }

    /// The place in a pane that the pointer is on.
    fn link_hover_target(&self, mouse: MouseEvent) -> Option<LinkHoverTarget> {
        let mut hits = self.hits.panes.iter();
        let hit = hits.find(|hit| contains(hit.inner_rect, (mouse.column, mouse.row)))?;
        let mut panes = self.pane_surface.as_ref()?.panes.iter();
        let pane = panes.find(|pane| pane.pane_id == hit.pane_id)?;
        Some(LinkHoverTarget {
            pane_id: hit.pane_id.clone(),
            inner_rect: hit.inner_rect,
            source_rect: pane.inner_rect,
            content_revision: pane.content_revision,
            offset_from_bottom: pane.scroll.map(|scroll| scroll.offset_from_bottom),
            row: mouse.row.saturating_sub(hit.inner_rect.y),
            col: mouse.column.saturating_sub(hit.inner_rect.x),
        })
    }

    fn link_hover_allowed(&self) -> bool {
        self.config.mouse_capture
            && self.mode == ClientShellMode::Terminal
            && self.overlay.is_none()
            && self.popup_terminal_id.is_none()
            && self.outer_focused != Some(false)
            && self.chrome_drag.is_none()
            && self.pane_mouse_gesture.is_none()
    }

    fn link_hover_target_current(&self, target: &LinkHoverTarget) -> bool {
        self.link_hover_allowed()
            && self.pane_surface.as_ref().is_some_and(|surface| {
                self.snapshot.as_ref().is_some_and(|snapshot| {
                    surface.boot_id == snapshot.boot_id
                        && surface.projection_revision == snapshot.revision
                }) && surface.panes.iter().any(|pane| {
                    pane.pane_id == target.pane_id
                        && pane.inner_rect == target.source_rect
                        && pane.content_revision == target.content_revision
                        && pane.scroll.map(|scroll| scroll.offset_from_bottom)
                            == target.offset_from_bottom
                })
            })
            && self
                .hits
                .panes
                .iter()
                .any(|hit| hit.pane_id == target.pane_id && hit.inner_rect == target.inner_rect)
    }

    pub(super) fn invalidate_link_hover(&mut self) {
        if self
            .link_hover
            .as_ref()
            .is_some_and(|hover| !self.link_hover_target_current(&hover.target))
        {
            self.clear_link_hover();
        }
    }

    pub(super) fn update_link_hover(&mut self, mouse: MouseEvent, outcome: &mut ClientShellInput) {
        if mouse.kind != MouseEventKind::Moved
            || !mouse.modifiers.contains(KeyModifiers::CONTROL)
            || !self.link_hover_allowed()
        {
            outcome.repaint |= self.clear_link_hover();
            return;
        }
        let Some(target) = self.link_hover_target(mouse) else {
            outcome.repaint |= self.clear_link_hover();
            return;
        };
        if !self.link_hover_target_current(&target) || !target.content_revision.is_multiple_of(2) {
            outcome.repaint |= self.clear_link_hover();
            return;
        }
        if self.link_hover.as_ref().is_some_and(|hover| {
            hover.target.same_content(&target)
                && (hover.target == target
                    || hover
                        .regions
                        .iter()
                        .any(|region| region_contains(region, target.col, target.row)))
        }) {
            self.request_link_hover(outcome);
            return;
        }
        outcome.repaint |= self.clear_link_hover();
        let explicit = self.explicit_link_regions(&target);
        let asks = explicit.is_none().then_some(Asks::Url);
        let regions = explicit.unwrap_or_default();
        outcome.repaint |= !regions.is_empty();
        self.link_hover = Some(LinkHover {
            target,
            regions,
            asks,
        });
        self.request_link_hover(outcome);
    }

    fn request_link_hover(&mut self, outcome: &mut ClientShellInput) {
        if self
            .pending_requests
            .values()
            .any(|pending| {
                matches!(
                    pending.kind,
                    PendingEndpointKind::PaneLinkResolve { .. }
                        | PendingEndpointKind::PanePathAt { click: None, .. }
                )
            })
        {
            return;
        }
        let Some((hover, asks)) = self.link_hover.as_ref().and_then(|hover| Some((hover, hover.asks?)))
        else {
            return;
        };
        if !self.link_hover_target_current(&hover.target) {
            return;
        }
        let target = hover.target.clone();
        // Hover is optional and speculative: do not probe unadvertised methods or show notices.
        if !self.endpoint_is_online(&self.active_endpoint_id)
            || !self
                .endpoints
                .iter()
                .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
                .and_then(|endpoint| endpoint.methods.as_ref())
                .is_some_and(|methods| methods.iter().any(|method| method == asks.method()))
        {
            if let Some(hover) = self.link_hover.as_mut() {
                hover.asks = None;
            }
            return;
        }
        let place = target.place();
        let (method, kind) = match asks {
            Asks::Url => (
                Method::PaneLinkResolve(place),
                PendingEndpointKind::PaneLinkResolve { target },
            ),
            Asks::Path => (
                Method::PanePathAt(place),
                PendingEndpointKind::PanePathAt { target, click: None },
            ),
        };
        self.push_endpoint_method_with_kind(method, kind, outcome);
    }

    /// Paths of this computer are links for its terminal. Those of another machine open there.
    fn follows_paths(&self, pane_id: &str) -> bool {
        self.config.path_links && !self.panes_are_local() && !self.pane_is_a_remote_shell(pane_id)
    }

    /// Asks for the path under a click that hit no web link. Without one the program gets `click`.
    pub(super) fn click_path(
        &mut self,
        pane_id: &str,
        click: &[crossterm::event::MouseEvent],
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !self.follows_paths(pane_id) || !self.supports_endpoint_method_name(Asks::Path.method()) {
            return false;
        }
        let Some(target) = click
            .first()
            .and_then(|mouse| self.link_hover_target(*mouse))
            .filter(|target| target.pane_id == pane_id)
        else {
            return false;
        };
        self.push_endpoint_method_with_kind(
            Method::PanePathAt(target.place()),
            PendingEndpointKind::PanePathAt {
                target,
                click: Some(click.to_vec()),
            },
            outcome,
        )
    }

    /// A path that is there opens in a new tab, in its folder.
    pub(super) fn complete_path_click(
        &mut self,
        target: &LinkHoverTarget,
        click: Vec<MouseEvent>,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        let released = click
            .iter()
            .any(|event| event.kind == MouseEventKind::Up(crossterm::event::MouseButton::Left));
        let folder = match result {
            Ok(ResponseResult::PanePathFound { folder, .. }) => folder,
            Ok(_) => None,
            Err(error)
                if matches!(
                    error.code.as_deref(),
                    Some("stale_content" | "stale_target" | "endpoint_cancelled")
                ) =>
            {
                self.url_click_consumes_until_up = !released;
                return (false, Vec::new());
            }
            Err(_) => None,
        };
        let Some(folder) = folder else {
            let replays = self.link_hover_allowed()
                && self.hits.panes.iter().any(|hit| {
                    hit.pane_id == target.pane_id && hit.inner_rect == target.inner_rect
                });
            if !replays {
                self.url_click_consumes_until_up = !released;
                return (false, Vec::new());
            }
            return (false, vec![ClientShellAction::ReplayMouse(click)]);
        };
        self.url_click_consumes_until_up = !released;
        let mut outcome = ClientShellInput::default();
        let workspace_id = self.snapshot.as_ref().and_then(|snapshot| {
            let pane = snapshot.panes.iter().find(|pane| pane.pane_id == target.pane_id)?;
            Some(pane.workspace_id.clone())
        });
        self.push_endpoint_method(
            Method::TabCreate(crate::api::schema::TabCreateParams {
                workspace_id,
                cwd: Some(folder),
                focus: true,
                label: None,
                env: Default::default(),
            }),
            &mut outcome,
        );
        (outcome.repaint, outcome.actions)
    }

    pub(super) fn complete_link_hover(
        &mut self,
        target: LinkHoverTarget,
        result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        let cancelled = result
            .as_ref()
            .err()
            .is_some_and(|error| error.code.as_deref() == Some("endpoint_cancelled"));
        let mut outcome = ClientShellInput::default();
        if self.link_hover_target_current(&target)
            && self
                .link_hover
                .as_ref()
                .is_some_and(|hover| hover.target == target)
        {
            let was_url = matches!(result, Ok(ResponseResult::PaneLinkResolved { .. }));
            let regions = match result {
                Ok(
                    ResponseResult::PaneLinkResolved { regions }
                    | ResponseResult::PanePathFound { regions, .. },
                )
                    if regions.len() <= usize::from(target.inner_rect.height)
                        && regions.iter().all(|region| {
                            region.row < target.inner_rect.height
                                && region.start_col <= region.end_col
                                && region.end_col < target.inner_rect.width
                        })
                        && regions
                            .iter()
                            .any(|region| region_contains(region, target.col, target.row)) =>
                {
                    regions
                }
                _ => Vec::new(),
            };
            outcome.repaint = !regions.is_empty();
            self.link_hover = Some(LinkHover {
                asks: (was_url && regions.is_empty() && self.follows_paths(&target.pane_id))
                    .then_some(Asks::Path),
                target,
                regions,
            });
        }
        if !cancelled {
            self.request_link_hover(&mut outcome);
        }
        (outcome.repaint, outcome.actions)
    }

    fn explicit_link_regions(&self, target: &LinkHoverTarget) -> Option<Vec<PaneLinkRegion>> {
        let surface = self.pane_surface.as_ref()?;
        let rect = target.source_rect;
        let cell = |col: u16, row: u16| {
            let x = usize::from(rect.x) + usize::from(col);
            let y = usize::from(rect.y) + usize::from(row);
            if x >= usize::from(surface.frame.width) || y >= usize::from(surface.frame.height) {
                return None;
            }
            surface
                .frame
                .cells
                .get(y * usize::from(surface.frame.width) + x)
        };
        let hyperlink_at = |col: u16, row: u16| {
            let current = cell(col, row)?;
            current.hyperlink.or_else(|| {
                // Rendered wide-cell spacers may not carry their own OSC 8 metadata.
                if col == 0 || !current.symbol.trim().is_empty() {
                    return None;
                }
                let previous = cell(col - 1, row)?;
                (previous.symbol.width() == 2)
                    .then_some(previous.hyperlink)
                    .flatten()
            })
        };
        let hyperlink = hyperlink_at(target.col, target.row)?;
        let uri = surface.frame.hyperlinks.get(hyperlink as usize)?;
        if crate::app::actions::safe_web_url(uri).is_none() {
            return Some(Vec::new());
        }
        let width = usize::from(rect.width);
        if width == 0 {
            return Some(Vec::new());
        }
        let clicked = usize::from(target.row) * width + usize::from(target.col);
        let mut start = clicked;
        let mut end = clicked;
        let matches = |index: usize| {
            hyperlink_at((index % width) as u16, (index / width) as u16) == Some(hyperlink)
        };
        // Frame IDs identify destinations, not OSC 8 runs. Adjacent cells with
        // the same destination form one hover region, including across rows.
        let mut remaining = 8191usize;
        while start > 0 && matches(start - 1) {
            if remaining == 0 {
                return Some(Vec::new());
            }
            remaining -= 1;
            start -= 1;
        }
        while end + 1 < width * usize::from(rect.height) && matches(end + 1) {
            if remaining == 0 {
                return Some(Vec::new());
            }
            remaining -= 1;
            end += 1;
        }
        let regions = (start / width..=end / width)
            .map(|row| PaneLinkRegion {
                row: row as u16,
                start_col: if row == start / width {
                    (start % width) as u16
                } else {
                    0
                },
                end_col: if row == end / width {
                    (end % width) as u16
                } else {
                    rect.width - 1
                },
            })
            .collect();
        Some(regions)
    }

    pub(super) fn link_hover_blocks_patch(
        &self,
        patch: &crate::protocol::PaneSurfacePatch,
    ) -> bool {
        self.link_hover.as_ref().is_some_and(|hover| {
            !hover.regions.is_empty()
                && patch
                    .panes
                    .iter()
                    .any(|pane| pane.pane_id == hover.target.pane_id)
        })
    }

    pub(super) fn render_link_hover(
        &self,
        frame: &mut FrameData,
        occlusion: &mut crate::kitty_graphics::surface::Occlusion,
    ) {
        let Some(hover) = self
            .link_hover
            .as_ref()
            .filter(|hover| self.link_hover_target_current(&hover.target))
        else {
            return;
        };
        let rect = hover.target.inner_rect;
        for region in &hover.regions {
            let row = rect.y.saturating_add(region.row);
            if row >= frame.height {
                continue;
            }
            occlusion.cover(
                Rect::new(
                    rect.x.saturating_add(region.start_col),
                    row,
                    region
                        .end_col
                        .saturating_sub(region.start_col)
                        .saturating_add(1),
                    1,
                )
                .intersection(Rect::new(0, 0, frame.width, frame.height)),
            );
            for col in region.start_col..=region.end_col {
                let col = rect.x.saturating_add(col);
                if col >= frame.width {
                    continue;
                }
                if let Some(cell) = frame
                    .cells
                    .get_mut(usize::from(row) * usize::from(frame.width) + usize::from(col))
                {
                    cell.modifier |= Modifier::UNDERLINED.bits();
                }
            }
        }
    }
}

fn region_contains(region: &PaneLinkRegion, col: u16, row: u16) -> bool {
    region.row == row && col >= region.start_col && col <= region.end_col
}
