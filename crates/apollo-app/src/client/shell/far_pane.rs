//! A place in the tab in front that shows one pane of another machine. The engine of the tab knows
//! only the place. The engine of the other machine draws that pane alone, in the same cells, and
//! this window puts the two pictures together.
//!
//! In this window the place keeps its own id: what is about the place goes to the engine of the
//! tab, and what is about the program goes to the other one, with the id that the pane has there.

use super::*;
use crate::api::schema::Method;
use crate::client::endpoint::EndpointRegistry;
use crate::kitty_graphics::surface::{ClientState as Graphics, Visibility};
use crate::protocol::endpoint::{
    EndpointSurfacePlace, EndpointSurfacePlaces, SURFACE_PLACES_CAPABILITY, SURFACE_PLACES_KIND,
};
use crate::protocol::{CellData, PaneSurfacePane, PaneSurfacePatch, ServerMessage, SurfaceRect};

/// What the other engine was asked for last.
#[derive(Clone, PartialEq)]
struct Asked {
    endpoint: ClientEndpointId,
    generation: u64,
    resize: ClientMessage,
    places: EndpointSurfacePlaces,
    window_focused: bool,
}

pub(super) struct FarPane {
    place: String,
    machine: String,
    pane: String,
    /// The room in the tab, as the engine of the tab gave it last.
    room: Option<SurfaceRect>,
    asked: Option<Asked>,
    /// The last picture, which stays while its machine is away.
    surface: Option<PaneSurfaceFrame>,
    graphics: Graphics,
    dropped_line: Option<std::time::Instant>,
}

impl FarPane {
    pub(super) fn tried() -> Option<Self> {
        let shown = crate::try_far::shown()?;
        Some(Self {
            place: shown.place.clone(),
            machine: shown.machine.clone(),
            pane: shown.pane.clone(),
            room: None,
            asked: None,
            surface: None,
            graphics: Graphics::new(),
            dropped_line: None,
        })
    }

    fn drawn(&self) -> Option<&PaneSurfacePane> {
        let panes = &self.surface.as_ref()?.panes;
        panes.iter().find(|pane| pane.pane_id == self.pane)
    }

    /// The pane as this window knows it: in its room, under the id of its place.
    fn in_room(&self, drawn: &PaneSurfacePane, place: &PaneSurfacePane) -> PaneSurfacePane {
        let room = self.room.unwrap_or(place.inner_rect);
        let moved = |rect: SurfaceRect| {
            let x = room.x + (rect.x - drawn.rect.x).min(room.width);
            let y = room.y + (rect.y - drawn.rect.y).min(room.height);
            SurfaceRect {
                x,
                y,
                width: rect.width.min(room.x + room.width - x),
                height: rect.height.min(room.y + room.height - y),
            }
        };
        PaneSurfacePane {
            pane_id: self.place.clone(),
            rect: place.rect,
            inner_rect: moved(drawn.inner_rect),
            scrollbar_rect: drawn.scrollbar_rect.map(moved),
            focused: place.focused,
            ..drawn.clone()
        }
    }

    /// Puts the last picture of the pane into its room in the picture of the tab.
    fn fill(&self, tab: &mut PaneSurfaceFrame) {
        let (Some(far), Some(drawn), Some(room)) = (&self.surface, self.drawn(), self.room) else {
            return;
        };
        let Some(place) = tab.panes.iter_mut().find(|pane| pane.pane_id == self.place) else {
            return;
        };
        *place = self.in_room(drawn, place);
        let focused = place.focused;
        let blank = CellData::from_ratatui_cell(&ratatui::buffer::Cell::default());
        for y in 0..room.height {
            for x in 0..room.width {
                let inside = x < drawn.rect.width && y < drawn.rect.height;
                let from = usize::from(drawn.rect.y + y) * usize::from(far.frame.width)
                    + usize::from(drawn.rect.x + x);
                let to = usize::from(room.y + y) * usize::from(tab.frame.width)
                    + usize::from(room.x + x);
                let cell = far.frame.cells.get(from).filter(|_| inside).unwrap_or(&blank);
                let link = cell
                    .hyperlink
                    .and_then(|link| far.frame.hyperlinks.get(link as usize))
                    .map(|link| {
                        let links = &mut tab.frame.hyperlinks;
                        let known = links.iter().position(|known| known == link);
                        known.unwrap_or_else(|| {
                            links.push(link.clone());
                            links.len() - 1
                        }) as u32
                    });
                if let Some(target) = tab.frame.cells.get_mut(to) {
                    target.clone_from(cell);
                    target.hyperlink = link;
                }
            }
        }
        if focused {
            tab.frame.cursor = self.cursor();
        }
    }

    fn cursor(&self) -> Option<crate::protocol::CursorState> {
        let (drawn, room) = (self.drawn()?, self.room?);
        let mut cursor = self.surface.as_ref()?.frame.cursor.clone()?;
        let (x, y) = (cursor.x.checked_sub(drawn.rect.x)?, cursor.y.checked_sub(drawn.rect.y)?);
        (cursor.x, cursor.y) = (room.x + x, room.y + y);
        (x < room.width && y < room.height).then_some(cursor)
    }
}

/// The pane that a request is about, when it is about the program in it and not about its place.
fn program_of(method: &mut Method) -> Option<&mut String> {
    Some(match method {
        Method::PaneScroll(params) => &mut params.pane_id,
        Method::PaneSelectionRead(params) => &mut params.pane_id,
        Method::PaneCopyMotion(params) => &mut params.pane_id,
        Method::PaneCopySearch(params) => &mut params.pane_id,
        Method::PaneClear(params) => &mut params.pane_id,
        _ => return None,
    })
}

impl ClientShellState {
    fn place_in_front(&self, far: &FarPane) -> Option<&PaneSurfacePane> {
        let panes = &self.pane_surface.as_ref()?.panes;
        panes.iter().find(|pane| pane.pane_id == far.place)
    }

    /// The engine of the tab drew it: notes the room, before the other picture comes into it.
    pub(super) fn note_far_room(&mut self, tab: &PaneSurfaceFrame) {
        if let Some(far) = self.far.as_mut() {
            let place = tab.panes.iter().find(|pane| pane.pane_id == far.place);
            far.room = place.map(|place| place.inner_rect);
        }
    }

    pub(super) fn fill_far_room(&self, tab: &mut PaneSurfaceFrame) {
        if let Some(far) = &self.far {
            far.fill(tab);
        }
    }

    /// Whether the far pane has the keys now, and its cursor.
    pub(super) fn far_cursor(&self) -> Option<Option<crate::protocol::CursorState>> {
        let far = self.far.as_ref()?;
        self.place_in_front(far)?.focused.then(|| far.cursor())
    }

    /// Asks the other engine for what this window has room for, when that changed.
    pub(crate) fn ask_for_far_pane(
        &mut self,
        endpoints: &EndpointRegistry,
        handing_over: bool,
        resize: impl FnOnce(&Self) -> ClientMessage,
    ) -> Vec<(ClientEndpointId, ClientMessage)> {
        let Some(far) = self.far.as_ref() else {
            return Vec::new();
        };
        // Then the surface of the other machine belongs to the whole tab there.
        if handing_over || !endpoints.active_id().is_local() {
            self.far.as_mut().expect("checked").asked = None;
            return Vec::new();
        }
        // The room comes with the next picture of the tab.
        if self.pane_surface.is_none() {
            return Vec::new();
        }
        let endpoint = self.endpoints.iter().find(|one| one.label == far.machine);
        let connected = endpoint.and_then(|endpoint| {
            let id = &endpoint.endpoint_id;
            let connection = endpoints.connection(id)?;
            let (boot_id, _) = self.endpoint_snapshot_identity(id, connection.generation)?;
            connection
                .negotiation
                .supports_capability(SURFACE_PLACES_CAPABILITY)
                .then(|| (id.clone(), connection.generation, boot_id.to_owned()))
        });
        let wanted = connected.map(|(endpoint, generation, boot_id)| {
            let place = self.place_in_front(far).zip(far.room);
            let places = place.map(|(place, rect)| EndpointSurfacePlace {
                pane_id: far.pane.clone(),
                rect,
                focused: place.focused,
            });
            Asked {
                endpoint,
                generation,
                resize: resize(self),
                places: EndpointSurfacePlaces {
                    boot_id,
                    places: places.into_iter().collect(),
                },
                window_focused: self.host_focus_baseline(),
            }
        });
        if wanted == far.asked {
            return Vec::new();
        }
        let before = far.asked.clone();
        let mut messages = Vec::new();
        if let Some(wanted) = &wanted {
            let before = before.filter(|before| before.generation == wanted.generation);
            let none = wanted.places.places.is_empty();
            if none && before.is_none() {
                return Vec::new();
            }
            let resized = before.as_ref().map(|before| &before.resize) != Some(&wanted.resize);
            if resized {
                messages.push(wanted.resize.clone());
            }
            let moved = before.as_ref().map(|before| &before.places) != Some(&wanted.places);
            if resized || moved {
                messages.push(ClientMessage::EndpointControl {
                    kind: SURFACE_PLACES_KIND.into(),
                    data: serde_json::to_string(&wanted.places).unwrap_or_default(),
                });
            }
            if before.as_ref().map(|before| before.window_focused) != Some(wanted.window_focused) {
                messages.push(ClientMessage::ClientShellFocus {
                    focused: wanted.window_focused,
                });
            }
        }
        let to = wanted.as_ref().map(|wanted| wanted.endpoint.clone());
        let far = self.far.as_mut().expect("checked");
        far.asked = wanted.filter(|wanted| !wanted.places.places.is_empty());
        let to = to.into_iter().cycle();
        to.zip(messages).collect()
    }

    /// Whether this connection draws the far pane now.
    pub(crate) fn draws_far_pane(&self, endpoint: &ClientEndpointId, generation: u64) -> bool {
        let asked = self.far.as_ref().and_then(|far| far.asked.as_ref());
        asked.is_some_and(|asked| asked.endpoint == *endpoint && asked.generation == generation)
    }

    pub(crate) fn far_endpoint(&self) -> Option<&ClientEndpointId> {
        Some(&self.far.as_ref()?.asked.as_ref()?.endpoint)
    }

    /// The next picture of it. `None` when the screen stays as it is.
    pub(crate) fn receive_far_message(
        &mut self,
        message: ServerMessage,
    ) -> Option<ClientPaneSurfacePatchOutcome> {
        let far = self.far.as_mut()?;
        match message {
            ServerMessage::PaneSurface(mut surface) => {
                let boot = far.asked.as_ref().map(|asked| &asked.places.boot_id);
                // A late picture of a whole tab there.
                if boot != Some(&surface.boot_id)
                    || surface.panes.len() != 1
                    || surface.panes[0].pane_id != far.pane
                {
                    return None;
                }
                far.graphics.set_scope(&format!("far:{}", surface.boot_id));
                far.graphics.set_scene(std::mem::take(&mut surface.graphics));
                far.surface = Some(surface);
                self.show_far_picture()
            }
            ServerMessage::PaneSurfacePatch(patch) => self.receive_far_patch(patch),
            _ => None,
        }
    }

    fn show_far_picture(&mut self) -> Option<ClientPaneSurfacePatchOutcome> {
        let tab = self.pane_surface.clone()?;
        self.place_in_front(self.far.as_ref()?)?;
        self.install_pane_surface(tab, true, false);
        Some(ClientPaneSurfacePatchOutcome::Applied(None))
    }

    fn receive_far_patch(
        &mut self,
        mut patch: PaneSurfacePatch,
    ) -> Option<ClientPaneSurfacePatchOutcome> {
        let far = self.far.as_mut()?;
        let surface = far.surface.as_mut()?;
        if patch.boot_id != surface.boot_id
            || patch.projection_revision != surface.projection_revision
            || patch.base_surface_revision != surface.surface_revision
            || !surface_patch::apply_patch_to_surface(surface, &patch)
        {
            return None;
        }
        let far = self.far.as_ref()?;
        let place = self.place_in_front(far)?;
        let drawn = far.drawn()?;
        if Some(drawn.rect) != far.room {
            return self.show_far_picture();
        }
        // The same cells in both pictures, so the patch fits into that of the tab as it is.
        let tab = self.pane_surface.as_ref()?;
        patch.panes = vec![far.in_room(drawn, place)];
        patch.surface_revision = tab.surface_revision;
        patch.cursor = if place.focused {
            far.cursor()
        } else {
            tab.frame.cursor.clone()
        };
        Some(self.show_patch(patch))
    }

    pub(super) fn compose_far_graphics(
        &mut self,
        visibility: Visibility,
        origin: (u16, u16),
        occlusion: &crate::kitty_graphics::surface::Occlusion,
    ) -> Option<crate::kitty_graphics::GraphicsOutput> {
        let far = self.far.as_ref()?;
        let fits = self.place_in_front(far).is_some() && far.drawn().map(|pane| pane.rect) == far.room;
        let visibility = if fits { visibility } else { Visibility::Hidden };
        let far = self.far.as_mut()?;
        Some(far.graphics.encode_output(
            visibility,
            origin,
            None,
            self.graphics_cell_size,
            occlusion,
        ))
    }

    /// Input for the far pane, with its machine and what was dropped of the last line there.
    pub(crate) fn far_input(
        &mut self,
        request: &mut ClientMessage,
    ) -> Option<(Option<ClientEndpointId>, &mut Option<std::time::Instant>)> {
        let far = self.far.as_mut()?;
        let ClientMessage::ClientShellPaneInput { pane_id, .. } = request else {
            return None;
        };
        if *pane_id != far.place {
            return None;
        }
        pane_id.clone_from(&far.pane);
        let to = far.asked.as_ref().map(|asked| asked.endpoint.clone());
        Some((to, &mut far.dropped_line))
    }

    /// Where a request about the program in the far pane goes: machine, connection and its engine.
    pub(crate) fn far_request(
        &self,
        request: &mut crate::api::schema::Request,
    ) -> Option<(ClientEndpointId, u64, String)> {
        let far = self.far.as_ref()?;
        let pane = program_of(&mut request.method).filter(|pane| **pane == far.place)?;
        let asked = far.asked.as_ref()?;
        pane.clone_from(&far.pane);
        Some((asked.endpoint.clone(), asked.generation, asked.places.boot_id.clone()))
    }
}
