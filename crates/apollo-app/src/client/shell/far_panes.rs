//! Panes of other machines in the tab in front. The engine of the tab knows only their places. The
//! engine of each other machine draws its panes alone, in a picture as large as that of the tab, and
//! this window puts all of them together.
//!
//! In this window such a pane has the id of its place. What is about the place goes to the engine of
//! the tab, and what is about the program to the other one, with the id that the pane has there: see
//! [`about`]. Which program is seen where says the crate `apollo-layout`, from the layouts of all
//! machines.

use std::time::{Duration, Instant};

use apollo_layout::shown_panes;

use super::*;
use crate::api::schema::{Method, PaneInfo, Request, ResponseResult};
use crate::client::endpoint::EndpointRegistry;
use crate::kitty_graphics::surface::{ClientState as Graphics, Occlusion, Visibility};
use crate::kitty_graphics::GraphicsOutput;
use crate::protocol::endpoint::{
    EndpointPanes, EndpointSurfacePlace, EndpointSurfacePlaced, EndpointSurfacePlaces, SEEN_ELSEWHERE_KIND,
    SURFACE_PLACES_CAPABILITY, SURFACE_PLACES_KIND, SURFACE_USED_KIND,
};
use crate::protocol::{
    CellData, ClientClipboardImageTarget, CursorState, PaneSurfacePane, PaneSurfacePatch,
    ServerMessage, SurfaceRect,
};

/// How often an engine hears that the other parts of the tab are used.
const USED_EVERY: Duration = Duration::from_millis(200);

/// What is in the place of a pane without a program of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Content {
    Program { machine: ClientEndpointId, pane: String },
    /// The program went to another place, or is over.
    Moved,
    /// This window does not know that machine, or never saw its layout.
    Unknown,
}

/// A place in the tab in front, as its engine drew it last.
struct Place {
    id: String,
    room: SurfaceRect,
}

/// What an engine was asked for last.
#[derive(Clone, PartialEq)]
struct Asked {
    generation: u64,
    places: EndpointSurfacePlaces,
    window_focused: bool,
}

/// What its programs want of the terminal of this window.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Modes {
    pub(crate) mouse: bool,
    pub(crate) mouse_pixels: bool,
    pub(crate) all_keys: bool,
}

#[derive(Default)]
struct Engine {
    asked: Option<Asked>,
    /// Its last answer to that or to an earlier one, and on which connection.
    placed: Option<(u64, EndpointSurfacePlaced)>,
    /// The last picture. It stays while its machine is away.
    surface: Option<Arc<PaneSurfaceFrame>>,
    /// Which places that picture is for, if the engine said so.
    surface_for: Option<u64>,
    /// The last picture of panes that are not in that one: a person can come back to their tab.
    older: HashMap<String, Arc<PaneSurfaceFrame>>,
    graphics: Graphics,
    modes: Modes,
    /// A person knows that it does not take keys yet.
    told_early: bool,
    /// Which panes it was told to leave out of its tabs, and on which connection.
    told: Option<(u64, Vec<String>)>,
    used_told: Option<Instant>,
}

/// What the layouts of all machines say, and of which ones it is.
#[derive(Default)]
struct Known {
    of: Vec<(ClientEndpointId, *const apollo_layout::Layout, bool)>,
    contents: HashMap<(ClientEndpointId, String), Content>,
    /// The panes that are seen in a tab of another machine.
    elsewhere: HashMap<ClientEndpointId, Vec<String>>,
}

#[derive(Default)]
pub(super) struct FarPanes {
    known: Known,
    places: Vec<Place>,
    engines: HashMap<ClientEndpointId, Engine>,
    /// The engine of the tab has a popup of its own.
    tab_has_popup: bool,
    /// The engine whose popup is over the tab.
    popup_of: Option<ClientEndpointId>,
    /// How often engines were asked for places.
    serial: u64,
    /// The place without a program that a person knows of.
    told_empty: Option<String>,
    /// Requests for panes of the tab that went to other machines.
    routed: HashMap<String, Routed>,
}

/// A pane as its machine names it, and as the tab does.
#[derive(Default)]
struct Routed {
    real: String,
    place: String,
}

#[cfg(test)]
impl ClientShellState {
    /// As if the engine of this machine drew the place in the tab in front.
    pub(super) fn draws_place(&mut self, place: &str, machine: &ClientEndpointId) {
        self.read_far_layouts();
        let (generation, boot_id) = (1, self.endpoint_boot_id(machine).unwrap().to_owned());
        let places = EndpointSurfacePlaces {
            boot_id,
            surface_size: crate::protocol::ClientSurfaceSize { cols: 80, rows: 24 },
            cell_width_px: 0,
            cell_height_px: 0,
            pixel_mouse: false,
            places: Vec::new(),
            serial: 0,
        };
        let room = SurfaceRect { x: 0, y: 0, width: 40, height: 20 };
        let asked = Some(Asked { generation, places, window_focused: true });
        self.far.engines.entry(machine.clone()).or_default().asked = asked;
        self.far.places = vec![Place { id: place.to_owned(), room }];
    }
}

impl Engine {
    /// The picture that has this pane, and the pane in it. Something over the pane, such as the
    /// editor of its history, has its place.
    fn drawn(&self, pane: &str) -> Option<(&Arc<PaneSurfaceFrame>, &PaneSurfacePane)> {
        let now = self.surface.as_ref().and_then(|surface| {
            // In a picture of other places another program can have that room.
            let asked = self.asked.iter().filter(|_| self.is_current()).flat_map(|asked| &asked.places.places);
            let room = asked.into_iter().find(|place| place.pane_id == pane).map(|place| place.rect);
            let is_it = |one: &&PaneSurfacePane| one.pane_id == pane;
            let over = |one: &&PaneSurfacePane| Some(one.rect) == room;
            let found = surface.panes.iter().find(is_it);
            Some((surface, found.or_else(|| surface.panes.iter().find(over))?))
        });
        now.or_else(|| {
            let older = self.older.get(pane)?;
            Some((older, older.panes.iter().find(|one| one.pane_id == pane)?))
        })
    }

    /// Whether the picture is for the places that it was asked for last.
    fn is_current(&self) -> bool {
        self.surface_for.is_some() && self.surface_for == self.asked.as_ref().map(|asked| asked.places.serial)
    }

    /// For which places a picture with this revision is, if it is known.
    fn places_of(&self, revision: u64) -> Option<u64> {
        let asked = self.asked.as_ref()?.places.serial;
        let (_, placed) = self.placed.as_ref()?;
        (placed.serial == asked && revision > placed.surface_revision).then_some(asked)
    }

    /// Whether this pane gets what is typed for it on that connection.
    fn takes_keys(&self, generation: u64, pane: Option<&str>) -> bool {
        let Some(asked) = self.asked.as_ref().filter(|asked| asked.generation == generation) else {
            return false;
        };
        let Some(pane) = pane else { return true };
        // Its word about these places counts, and not only that it was asked.
        let placed = self.placed.as_ref().filter(|(on, placed)| {
            *on == generation && placed.boot_id == asked.places.boot_id && placed.serial == asked.places.serial
        });
        placed.is_some_and(|(_, placed)| placed.panes.iter().any(|one| one == pane))
            && asked.places.places.iter().any(|place| place.pane_id == pane)
    }

    fn confirms(&self, pane: &str) -> bool {
        self.asked.as_ref().is_some_and(|asked| self.takes_keys(asked.generation, Some(pane)))
    }

    fn take(&mut self, mut surface: PaneSurfaceFrame) {
        self.surface_for = self.places_of(surface.surface_revision);
        self.graphics.set_scope(&format!("far:{}", surface.boot_id));
        self.graphics.set_scene(std::mem::take(&mut surface.graphics));
        for pane in &surface.panes {
            self.older.remove(&pane.pane_id);
        }
        if let Some(last) = self.surface.replace(Arc::new(surface)) {
            let now = self.surface.as_ref().expect("just put");
            for pane in &last.panes {
                if now.panes.iter().all(|one| one.pane_id != pane.pane_id) {
                    self.older.insert(pane.pane_id.clone(), last.clone());
                }
            }
        }
    }
}

/// `drawn` moved into the room that is for it now, with the id of its place.
fn in_room(drawn: &PaneSurfacePane, room: SurfaceRect, place: &PaneSurfacePane) -> PaneSurfacePane {
    let moved = |rect: SurfaceRect| {
        let x = room.x + rect.x.saturating_sub(drawn.rect.x).min(room.width);
        let y = room.y + rect.y.saturating_sub(drawn.rect.y).min(room.height);
        SurfaceRect {
            x,
            y,
            width: rect.width.min(room.x + room.width - x),
            height: rect.height.min(room.y + room.height - y),
        }
    };
    PaneSurfacePane {
        pane_id: place.pane_id.clone(),
        rect: place.rect,
        inner_rect: moved(drawn.inner_rect),
        scrollbar_rect: drawn.scrollbar_rect.map(moved),
        focused: place.focused,
        ..drawn.clone()
    }
}

fn cursor_in(room: SurfaceRect, from: &PaneSurfaceFrame, drawn: &PaneSurfacePane) -> Option<CursorState> {
    let mut cursor = from.frame.cursor.clone()?;
    let (x, y) = (cursor.x.checked_sub(drawn.rect.x)?, cursor.y.checked_sub(drawn.rect.y)?);
    (cursor.x, cursor.y) = (room.x + x, room.y + y);
    (x < room.width && y < room.height).then_some(cursor)
}

/// Copies the cells of a pane into its room. What has no cell there is blank.
fn copy_cells(
    tab: &mut PaneSurfaceFrame,
    room: SurfaceRect,
    from: Option<(&PaneSurfaceFrame, &PaneSurfacePane)>,
) {
    let blank = CellData::from_ratatui_cell(&ratatui::buffer::Cell::default());
    let at = |frame: &FrameData, x: u16, y: u16| {
        (x < frame.width).then_some(usize::from(y) * usize::from(frame.width) + usize::from(x))
    };
    for y in 0..room.height {
        for x in 0..room.width {
            let cell = from.and_then(|(from, drawn)| {
                let inside = x < drawn.rect.width && y < drawn.rect.height;
                let at = at(&from.frame, drawn.rect.x + x, drawn.rect.y + y).filter(|_| inside)?;
                let cell = from.frame.cells.get(at)?;
                let link = cell.hyperlink.and_then(|link| from.frame.hyperlinks.get(link as usize));
                Some((cell, link))
            });
            let (cell, link) = cell.unwrap_or((&blank, None));
            let link = link.map(|link| {
                let links = &mut tab.frame.hyperlinks;
                let known = links.iter().position(|known| known == link);
                known.unwrap_or_else(|| {
                    links.push(link.clone());
                    links.len() - 1
                }) as u32
            });
            let target = at(&tab.frame, room.x + x, room.y + y);
            if let Some(target) = target.and_then(|at| tab.frame.cells.get_mut(at)) {
                target.clone_from(cell);
                target.hyperlink = link;
            }
        }
    }
}

impl FarPanes {
    pub(super) fn content(&self, machine: &ClientEndpointId, place: &str) -> Option<&Content> {
        self.known.contents.get(&(machine.clone(), place.to_owned()))
    }

    /// Puts the last pictures of all far panes into their rooms in the picture of the tab.
    fn fill(&mut self, tab: &mut PaneSurfaceFrame, machine: &ClientEndpointId) {
        for place in &self.places {
            let Some(pane) = tab.panes.iter().position(|pane| pane.pane_id == place.id) else {
                continue;
            };
            let drawn = match self.content(machine, &place.id) {
                Some(Content::Program { machine, pane }) => {
                    self.engines.get(machine).and_then(|engine| engine.drawn(pane))
                }
                _ => None,
            };
            let is_focused = tab.panes[pane].focused;
            if let Some((from, drawn)) = drawn {
                tab.panes[pane] = in_room(drawn, place.room, &tab.panes[pane]);
                copy_cells(tab, place.room, Some((from, drawn)));
            } else {
                tab.panes[pane].inner_rect = place.room;
                copy_cells(tab, place.room, None);
            }
            if is_focused {
                let cursor = drawn.and_then(|(from, drawn)| cursor_in(place.room, from, drawn));
                tab.frame.cursor = cursor;
            }
        }
        if self.tab_has_popup {
            self.popup_of = None;
            return;
        }
        let mut popups = self.engines.iter().filter(|(_, engine)| engine.asked.is_some());
        let popup = popups.find_map(|(machine, engine)| {
            Some((machine.clone(), engine.surface.as_ref()?.popup.clone()?))
        });
        (self.popup_of, tab.popup) = popup.unzip();
    }

    fn engine_of_popup(&self, terminal: &str) -> Option<&ClientEndpointId> {
        let machine = self.popup_of.as_ref()?;
        let popup = self.engines.get(machine)?.surface.as_ref()?.popup.as_ref()?;
        (popup.terminal_id == terminal).then_some(machine)
    }
}

/// What a request is about.
enum About<'a> {
    /// A tab, a split or a place. It belongs to the machine of the tab.
    Place,
    /// The program in this pane.
    Program(&'a mut String),
    /// An agent, by its pane or its terminal.
    Agent(&'a mut String),
    /// What is over the tab.
    Popup,
}

/// A new request does not compile until it is sorted here: one in the wrong place would do its work
/// on the wrong machine.
fn about(method: &mut Method) -> About<'_> {
    match method {
        Method::PaneScroll(params) => About::Program(&mut params.pane_id),
        Method::PaneClear(params) | Method::PaneEditScrollback(params) => {
            About::Program(&mut params.pane_id)
        }
        Method::PaneSelectionRead(params) => About::Program(&mut params.pane_id),
        Method::PaneCopyMotion(params) => About::Program(&mut params.pane_id),
        Method::PaneCopySearch(params) => About::Program(&mut params.pane_id),
        Method::PaneInputSet(params) => About::Program(&mut params.pane_id),
        Method::PaneLinkActivate(params)
        | Method::PaneLinkResolve(params)
        | Method::PanePathAt(params) => About::Program(&mut params.pane_id),
        Method::PaneRename(params) => About::Program(&mut params.pane_id),
        Method::PaneSendText(params) => About::Program(&mut params.pane_id),
        Method::PaneSendKeys(params) => About::Program(&mut params.pane_id),
        Method::PaneSendInput(params) => About::Program(&mut params.pane_id),
        Method::PaneRead(params) => About::Program(&mut params.pane_id),
        Method::PaneWaitForOutput(params) => About::Program(&mut params.pane_id),
        Method::AgentLaunch(params) => About::Program(&mut params.pane_id),
        Method::PaneReportAgent(params) => About::Program(&mut params.pane_id),
        Method::PaneReportAgentSession(params) => About::Program(&mut params.pane_id),
        Method::PaneReportMetadata(params) => About::Program(&mut params.pane_id),
        Method::PaneClearAgentAuthority(params) => About::Program(&mut params.pane_id),
        Method::PaneReleaseAgent(params) => About::Program(&mut params.pane_id),

        Method::AgentRename(params) => About::Agent(&mut params.target),
        Method::AgentInterrupt(params) | Method::AgentDetach(params) | Method::AgentStop(params) => {
            About::Agent(&mut params.target)
        }
        Method::AgentMessage(params) => About::Agent(&mut params.target),
        Method::AgentGet(params) | Method::AgentExplain(params) | Method::AgentResolve(params) => {
            About::Agent(&mut params.target)
        }
        Method::AgentRead(params) => About::Agent(&mut params.target),
        Method::AgentSendKeys(params) => About::Agent(&mut params.target),
        Method::AgentPrompt(params) => About::Agent(&mut params.target),

        Method::PopupClose(_) => About::Popup,

        // A command is in the settings of one machine, and runs there.
        Method::CommandInvoke(_)
        | Method::PaneSplit(_)
        | Method::PaneSwap(_)
        | Method::PaneMove(_)
        | Method::PaneStep(_)
        | Method::PaneZoom(_)
        | Method::PaneLayout(_)
        | Method::PaneProcessInfo(_)
        // The program is closed before: see `hold_close`.
        | Method::PaneClose(_)
        | Method::PaneNeighbor(_)
        | Method::PaneEdges(_)
        | Method::PaneFocusDirection(_)
        | Method::PaneResize(_)
        | Method::PaneList(_)
        | Method::PaneCurrent(_)
        | Method::PaneGet(_)
        | Method::PaneFocus(_)
        | Method::LayoutExport(_)
        | Method::LayoutApply(_)
        | Method::LayoutSetSplitRatio(_)
        | Method::AgentFocus(_)
        | Method::AgentReattach(_)
        | Method::TabCreate(_)
        | Method::TabList(_)
        | Method::TabGet(_)
        | Method::TabFocus(_)
        | Method::TabRename(_)
        | Method::TabMove(_)
        | Method::TabClose(_)
        | Method::TabJoin(_)
        | Method::TabDetachClose(_)
        | Method::WorkspaceAddPart(_) | Method::WorkspaceCreate(_)
        | Method::WorkspaceList(_)
        | Method::WorkspaceGet(_)
        | Method::WorkspaceFocus(_)
        | Method::WorkspaceRename(_)
        | Method::WorkspaceMove(_)
        | Method::WorkspaceMoveBlock(_)
        | Method::WorkspaceReportMetadata(_)
        | Method::WorkspaceClose(_)
        | Method::WorktreeList(_)
        | Method::WorktreeCreate(_)
        | Method::WorktreeOpen(_)
        | Method::WorktreeRemove(_) => About::Place,

        // About the whole machine, or nothing that a window asks.
        Method::Ping(_)
        | Method::ServerStop(_)
        | Method::ServerReloadConfig(_)
        | Method::NotificationShow(_)
        | Method::ClientWindowTitleSet(_)
        | Method::ClientWindowTitleClear(_)
        | Method::ClientShellSurfaceSet(_)
        | Method::SessionSnapshot(_)
        | Method::AgentList(_)
        | Method::AgentViewSet(_)
        | Method::AgentViewClear(_)
        | Method::AgentStart(_)
        | Method::AgentWait(_)
        | Method::AgentListScoped(_)
        | Method::AgentValidate(_)
        | Method::AgentReportSessionName(_)
        | Method::AgentFindInstalled(_)
        | Method::EventsSubscribe(_)
        | Method::EventsWait(_)
        | Method::IntegrationList(_)
        | Method::IntegrationInstall(_)
        | Method::IntegrationUninstall(_)
        | Method::PluginLink(_)
        | Method::PluginList(_)
        | Method::PluginUnlink(_)
        | Method::PluginEnable(_)
        | Method::PluginDisable(_)
        | Method::PluginActionList(_)
        | Method::PluginActionInvoke(_)
        | Method::PluginLogList(_)
        | Method::PluginPaneOpen(_)
        | Method::PluginPaneFocus(_)
        | Method::PluginPaneClose(_)
        | Method::TeamCreate(_)
        | Method::TeamMembers(_)
        | Method::TeamEnroll(_)
        | Method::TeamRevoke(_)
        | Method::TeamDelete(_)
        | Method::TeamSendLookup(_)
        | Method::TeamSend(_)
        | Method::TeamPoll(_)
        | Method::TeamAck(_) => About::Place,
    }
}

/// Where a request goes.
#[derive(Debug, PartialEq)]
pub(crate) enum Way {
    /// To the machine in front.
    Front,
    Far { machine: ClientEndpointId, generation: u64, boot_id: String },
    /// Nobody can do it now, for this reason.
    Nowhere(String),
}

/// What is typed for a far place.
pub(crate) struct FarInput {
    /// The machine, and the pane as that one was asked for it. A popup has none.
    pub(crate) to: Option<(ClientEndpointId, Option<String>)>,
}

impl ClientShellState {
    /// Reads the layouts of all machines when one of them changed. Whether that says something new.
    pub(super) fn read_far_layouts(&mut self) -> bool {
        let machines = self.endpoints.iter().filter_map(|endpoint| {
            let shared = endpoint.facts.as_ref()?.shared.as_ref()?;
            let fresh = endpoint.reach() == ClientEndpointStatus::Online;
            Some((endpoint.endpoint_id.clone(), Arc::as_ptr(&shared.layout), fresh))
        });
        let of: Vec<_> = machines.collect();
        if of == self.far.known.of {
            return false;
        }
        let look = self.look_to_show();
        let sources = look.sources();
        let mut known = Known { of, ..Known::default() };
        for (at, source) in sources.iter().enumerate() {
            for (_, _, id, pane) in source.layout.panes() {
                let Some(shows) = pane.shows() else { continue };
                let there = sources.iter().find(|there| there.core == shows.core);
                // One that is away can have said something else since.
                let content = match there {
                    Some(there) if there.fresh => Content::Moved,
                    _ => Content::Unknown,
                };
                known.contents.insert((look.machine(at).clone(), id.to_owned()), content);
            }
        }
        for ((at, real), (seen_at, place)) in shown_panes(&sources) {
            let machine = look.machine(at).clone();
            known.elsewhere.entry(machine.clone()).or_default().push(real.clone());
            let key = (look.machine(seen_at).clone(), place);
            known.contents.insert(key, Content::Program { machine, pane: real });
        }
        let changed = known.contents != self.far.known.contents;
        // The focus and the names of tabs are those of the programs.
        self.tree.dirty |= changed;
        let over = self.far.known.contents.iter().filter_map(|(place, before)| {
            let Content::Program { machine, pane } = before else { return None };
            let at = (0..sources.len()).find(|at| look.machine(*at) == machine)?;
            let there = sources[at].layout;
            let real = there.resolve(pane);
            let is_over = known.contents.get(place) == Some(&Content::Moved)
                && there.panes().all(|(_, _, id, _)| id != real);
            is_over.then(|| (place.clone(), machine.clone()))
        });
        let over: Vec<_> = over.collect();
        self.far.known = known;
        for (place, of) in &over {
            self.hide_place(place, of);
        }
        for (machine, engine) in &mut self.far.engines {
            let named = self.far.known.elsewhere.get(machine);
            engine.older.retain(|pane, _| named.is_some_and(|named| named.contains(pane)));
        }
        changed
    }

    /// The engine of the tab drew it: notes the rooms, before the other pictures come into it.
    pub(super) fn note_far_rooms(&mut self, tab: &PaneSurfaceFrame) {
        self.read_far_layouts();
        let active = &self.active_endpoint_id;
        let far = tab.panes.iter().filter(|pane| self.far.content(active, &pane.pane_id).is_some());
        let places = far.map(|pane| Place { id: pane.pane_id.clone(), room: pane.inner_rect }).collect();
        self.far.places = places;
        self.far.tab_has_popup = tab.popup.is_some();
    }

    pub(super) fn fill_far_rooms(&mut self, tab: &mut PaneSurfaceFrame) {
        if self.far.places.is_empty() {
            return;
        }
        let active = self.active_endpoint_id.clone();
        self.far.fill(tab, &active);
    }

    /// The far pane with the focus decides about the cursor.
    pub(super) fn far_cursor(&self) -> Option<Option<CursorState>> {
        let tab = self.pane_surface.as_ref()?;
        let focused = tab.panes.iter().find(|pane| pane.focused)?;
        self.far.places.iter().any(|place| place.id == focused.pane_id).then(|| tab.frame.cursor.clone())
    }

    /// Whether a popup of the engine of the tab is open. That of another one is over the tab too.
    pub(super) fn tab_has_popup(&self) -> bool {
        match self.far.places.is_empty() {
            true => self.pane_surface.as_ref().is_some_and(|tab| tab.popup.is_some()),
            false => self.far.tab_has_popup,
        }
    }

    /// Asks the engines for what this window has room for, when that changed. Also says whether the
    /// screen has to be drawn again.
    pub(crate) fn ask_for_far_panes(
        &mut self,
        endpoints: &EndpointRegistry,
        handing_over: bool,
        resize: impl Fn(&Self) -> ClientMessage,
    ) -> (Vec<(ClientEndpointId, ClientMessage)>, bool) {
        let changed = self.read_far_layouts();
        let mut messages = self.tell_seen_elsewhere(endpoints);
        // During a change each engine is asked for a whole tab, or for nothing.
        if handing_over {
            for engine in self.far.engines.values_mut() {
                engine.asked = None;
            }
            return (messages, false);
        }
        let Some(tab) = self.pane_surface.as_ref() else {
            // The rooms come with the next picture of the tab.
            return (messages, false);
        };
        let mut wanted: HashMap<ClientEndpointId, Asked> = HashMap::new();
        for place in &self.far.places {
            let Some(Content::Program { machine, pane }) =
                self.far.content(&self.active_endpoint_id, &place.id)
            else {
                continue;
            };
            let Some(connection) = endpoints.connection(machine).filter(|connection| {
                connection.negotiation.supports_capability(SURFACE_PLACES_CAPABILITY)
                    && *machine != self.active_endpoint_id
            }) else {
                continue;
            };
            let generation = connection.generation;
            let Some((boot_id, _)) = self.endpoint_snapshot_identity(machine, generation) else {
                continue;
            };
            let ClientMessage::ClientShellResize {
                cell_width_px,
                cell_height_px,
                surface_size,
                pixel_mouse,
            } = resize(self)
            else {
                continue;
            };
            let asked = wanted.entry(machine.clone()).or_insert_with(|| Asked {
                generation,
                places: EndpointSurfacePlaces {
                    boot_id: boot_id.to_owned(),
                    surface_size,
                    cell_width_px,
                    cell_height_px,
                    pixel_mouse,
                    places: Vec::new(),
                    serial: 0,
                },
                window_focused: self.host_focus_baseline(),
            });
            let drawn = tab.panes.iter().find(|pane| pane.pane_id == place.id);
            asked.places.places.push(EndpointSurfacePlace {
                pane_id: pane.clone(),
                rect: place.room,
                focused: drawn.is_some_and(|pane| pane.focused),
            });
        }
        let gone: Vec<_> = self.far.engines.iter().filter(|(machine, engine)| {
            engine.asked.is_some() && !wanted.contains_key(machine)
        }).map(|(machine, _)| machine.clone()).collect();
        for machine in gone {
            let engine = self.far.engines.get_mut(&machine).expect("just seen");
            let asked = engine.asked.take().expect("just seen");
            engine.modes = Modes::default();
            if endpoints.accepts(&machine, asked.generation) && machine != self.active_endpoint_id {
                let none = EndpointSurfacePlaces { places: Vec::new(), ..asked.places };
                messages.push((machine, control(SURFACE_PLACES_KIND, &none)));
            }
        }
        for (machine, mut wanted) in wanted {
            let engine = self.far.engines.entry(machine.clone()).or_default();
            let before = engine.asked.as_ref().filter(|asked| asked.generation == wanted.generation);
            wanted.places.serial = before.map_or(0, |before| before.places.serial);
            if before.is_none_or(|before| before.places != wanted.places) {
                self.far.serial += 1;
                wanted.places.serial = self.far.serial;
                messages.push((machine.clone(), control(SURFACE_PLACES_KIND, &wanted.places)));
            }
            if before.is_none_or(|before| before.window_focused != wanted.window_focused) {
                let focused = wanted.window_focused;
                messages.push((machine, ClientMessage::ClientShellFocus { focused }));
            }
            if engine.asked.as_ref() != Some(&wanted) {
                engine.asked = Some(wanted);
            }
        }
        let redraw = changed && !self.far.places.is_empty() && self.show_far_pictures();
        (messages, redraw)
    }

    /// Each engine gives the room of panes that are seen elsewhere to their neighbours.
    fn tell_seen_elsewhere(
        &mut self,
        endpoints: &EndpointRegistry,
    ) -> Vec<(ClientEndpointId, ClientMessage)> {
        let mut messages = Vec::new();
        for endpoint in &self.endpoints {
            let id = &endpoint.endpoint_id;
            let Some(connection) = endpoints.connection(id) else { continue };
            let generation = connection.generation;
            if !connection.negotiation.supports_capability(SURFACE_PLACES_CAPABILITY)
                || endpoint.snapshot_generation != Some(generation)
            {
                continue;
            }
            let Some(boot_id) = endpoint.snapshot.as_ref().map(|one| one.boot_id.clone()) else {
                continue;
            };
            let panes = self.far.known.elsewhere.get(id).cloned().unwrap_or_default();
            let told = self.far.engines.get(id).and_then(|engine| engine.told.as_ref());
            let now = (generation, panes);
            if told == Some(&now) || told.is_none_or(|told| told.0 != generation) && now.1.is_empty() {
                continue;
            }
            let said = EndpointPanes { boot_id, panes: now.1.clone() };
            messages.push((id.clone(), control(SEEN_ELSEWHERE_KIND, &said)));
            self.far.engines.entry(id.clone()).or_default().told = Some(now);
        }
        messages
    }

    /// A person used one part of the tab: the other engines give their part the size of this window.
    pub(crate) fn tell_tab_used(
        &mut self,
        by: &ClientEndpointId,
        now: Instant,
    ) -> Vec<(ClientEndpointId, ClientMessage)> {
        let active = self.active_endpoint_id.clone();
        let mut parts: Vec<_> = self.far_machines();
        if parts.is_empty() {
            return Vec::new();
        }
        parts.push(active);
        let mut messages = Vec::new();
        for machine in parts.into_iter().filter(|machine| machine != by) {
            let engine = self.far.engines.entry(machine.clone()).or_default();
            if engine.used_told.is_none_or(|told| now.duration_since(told) >= USED_EVERY) {
                engine.used_told = Some(now);
                let used = ClientMessage::EndpointControl {
                    kind: SURFACE_USED_KIND.into(),
                    data: String::new(),
                };
                messages.push((machine, used));
            }
        }
        messages
    }

    /// The machines that draw a far pane of the tab in front now.
    pub(crate) fn far_machines(&self) -> Vec<ClientEndpointId> {
        let asked = self.far.engines.iter().filter(|(_, engine)| engine.asked.is_some());
        asked.map(|(machine, _)| machine.clone()).collect()
    }

    pub(crate) fn draws_far_panes(&self, machine: &ClientEndpointId, generation: u64) -> bool {
        let asked = self.far.engines.get(machine).and_then(|engine| engine.asked.as_ref());
        asked.is_some_and(|asked| asked.generation == generation)
    }

    /// What the programs of all far panes want of the terminal.
    pub(crate) fn far_modes(&self) -> Modes {
        let drawn = self.far.engines.values().filter(|engine| engine.asked.is_some());
        drawn.fold(Modes::default(), |all, engine| Modes {
            mouse: all.mouse || engine.modes.mouse,
            mouse_pixels: all.mouse_pixels || engine.modes.mouse_pixels,
            all_keys: all.all_keys || engine.modes.all_keys,
        })
    }

    pub(crate) fn note_far_modes(&mut self, machine: &ClientEndpointId, note: impl FnOnce(&mut Modes)) {
        if let Some(engine) = self.far.engines.get_mut(machine) {
            note(&mut engine.modes);
        }
    }

    /// The next picture of one of them. `None` when the screen stays as it is.
    pub(crate) fn receive_far_picture(
        &mut self,
        machine: &ClientEndpointId,
        message: ServerMessage,
    ) -> Option<ClientPaneSurfacePatchOutcome> {
        match message {
            ServerMessage::PaneSurface(surface) => {
                let engine = self.far.engines.get_mut(machine)?;
                let asked = engine.asked.as_ref()?;
                // Something over a pane has another id, and its room only.
                let is_for_them = engine.places_of(surface.surface_revision).is_some();
                let is_asked = |pane: &PaneSurfacePane| {
                    let mut places = asked.places.places.iter();
                    places.any(|place| place.pane_id == pane.pane_id || is_for_them && place.rect == pane.rect)
                };
                // A late picture of a whole tab there has splits, or other panes.
                if asked.places.boot_id != surface.boot_id
                    || !surface.splits.is_empty()
                    || !surface.panes.iter().all(is_asked)
                {
                    return None;
                }
                self.acknowledge_far_agents(machine, &surface);
                self.far.engines.get_mut(machine)?.take(surface);
                self.show_far_pictures().then_some(ClientPaneSurfacePatchOutcome::Applied(None))
            }
            ServerMessage::PaneSurfacePatch(patch) => self.receive_far_patch(machine, patch),
            _ => None,
        }
    }

    /// The engine says which pictures are for the places that it was asked for.
    pub(crate) fn far_is_placed(&mut self, machine: &ClientEndpointId, generation: u64, placed: EndpointSurfacePlaced) {
        let Some(engine) = self.far.engines.get_mut(machine) else { return };
        let is_last = engine.asked.as_ref().is_some_and(|asked| {
            asked.generation == generation
                && asked.places.boot_id == placed.boot_id
                && asked.places.serial == placed.serial
        });
        if is_last {
            engine.placed = Some((generation, placed));
        }
    }

    /// Whether the engine of a far program in this pane of the tab said that it has it. Nobody waits for
    /// one that is away.
    pub(super) fn is_confirmed_there(&self, place: &str) -> bool {
        let Some(Content::Program { machine, pane }) = self.far_content(place) else { return true };
        let mut all = self.endpoints.iter();
        let is_away = !all.any(|one| one.endpoint_id == *machine && one.reach() == ClientEndpointStatus::Online);
        is_away || self.far.engines.get(machine).is_some_and(|engine| engine.confirms(pane))
    }

    /// The same, and whether the picture of it is the one of its program now.
    pub(super) fn is_drawn_there(&self, place: &str) -> bool {
        let Some(Content::Program { machine, .. }) = self.far_content(place) else { return true };
        let mut all = self.endpoints.iter();
        let is_away = !all.any(|one| one.endpoint_id == *machine && one.reach() == ClientEndpointStatus::Online);
        is_away
            || self.is_confirmed_there(place) && self.far.engines.get(machine).is_some_and(Engine::is_current)
    }

    fn show_far_pictures(&mut self) -> bool {
        let Some(tab) = self.pane_surface.clone() else {
            return false;
        };
        self.install_pane_surface(tab, true, false);
        true
    }

    fn receive_far_patch(
        &mut self,
        machine: &ClientEndpointId,
        mut patch: PaneSurfacePatch,
    ) -> Option<ClientPaneSurfacePatchOutcome> {
        let surface = Arc::make_mut(self.far.engines.get_mut(machine)?.surface.as_mut()?);
        if patch.boot_id != surface.boot_id
            || patch.projection_revision != surface.projection_revision
            || patch.base_surface_revision != surface.surface_revision
            || !surface_patch::apply_patch_to_surface(surface, &patch)
        {
            return None;
        }
        let tab = self.pane_surface.as_ref()?;
        let engine = self.far.engines.get(machine)?;
        let mut cursor = tab.frame.cursor.clone();
        let mut panes = Vec::new();
        let mut is_as_drawn = true;
        for place in &self.far.places {
            let Some(Content::Program { machine: of, pane }) =
                self.far.content(&self.active_endpoint_id, &place.id)
            else {
                continue;
            };
            if of != machine {
                continue;
            }
            let Some((from, drawn)) = engine.drawn(pane) else { continue };
            let Some(now) = tab.panes.iter().find(|one| one.pane_id == place.id) else { continue };
            is_as_drawn &= drawn.rect == place.room;
            if now.focused {
                cursor = cursor_in(place.room, from, drawn);
            }
            if patch.panes.iter().any(|one| one.pane_id == drawn.pane_id) {
                panes.push(in_room(drawn, place.room, now));
            }
        }
        if !is_as_drawn {
            return self.show_far_pictures().then_some(ClientPaneSurfacePatchOutcome::Applied(None));
        }
        // The same cells in both pictures, so the patch fits into that of the tab as it is.
        (patch.panes, patch.cursor) = (panes, cursor);
        patch.surface_revision = tab.surface_revision;
        Some(self.show_patch(patch))
    }

    /// What a person sees in a far pane is not news any more.
    fn acknowledge_far_agents(&mut self, machine: &ClientEndpointId, surface: &PaneSurfaceFrame) {
        let focused = self.outer_focused;
        let Some(endpoint) = self.endpoints.iter_mut().find(|one| one.endpoint_id == *machine) else {
            return;
        };
        let Some(snapshot) = endpoint.snapshot.as_deref_mut() else { return };
        self.tree.dirty |= endpoint.agent_presentation.acknowledge_surface(snapshot, surface, focused);
    }

    pub(super) fn compose_far_graphics(
        &mut self,
        visibility: Visibility,
        origin: (u16, u16),
        popup_origin: Option<(u16, u16)>,
        occlusion: &Occlusion,
        output: &mut GraphicsOutput,
    ) {
        let machines: Vec<_> = self.far.engines.keys().cloned().collect();
        for machine in machines {
            let fits = {
                let engine = &self.far.engines[&machine];
                let places = self.far.places.iter().filter(|place| {
                    matches!(
                        self.far.content(&self.active_endpoint_id, &place.id),
                        Some(Content::Program { machine: of, pane }) if *of == machine
                            && engine.surface.as_ref().is_some_and(|now| {
                                now.panes.iter().any(|one| one.pane_id == *pane && one.rect == place.room)
                            })
                    )
                });
                // Each picture is where its engine put it, so all panes have to be there.
                let panes = engine.surface.as_ref().map_or(0, |surface| surface.panes.len());
                panes > 0 && places.count() == panes
            };
            let popup_origin = popup_origin.filter(|_| self.far.popup_of.as_ref() == Some(&machine));
            let engine = self.far.engines.get_mut(&machine).expect("one of them");
            output.extend(engine.graphics.encode_output(
                if fits { visibility } else { Visibility::Hidden },
                origin,
                popup_origin,
                self.graphics_cell_size,
                occlusion,
            ));
        }
    }

    /// The far program in this place of the tab in front, and its machine. Something over it, such
    /// as the editor of its history, gets what is typed.
    pub(super) fn far_target(&self, place: &str) -> Option<(ClientEndpointId, String)> {
        match self.far.content(&self.active_endpoint_id, place)? {
            Content::Program { machine, pane } => {
                let engine = self.far.engines.get(machine);
                let drawn = engine.and_then(|engine| engine.drawn(pane)).map(|(_, one)| &one.pane_id);
                Some((machine.clone(), drawn.unwrap_or(pane).clone()))
            }
            Content::Moved | Content::Unknown => None,
        }
    }

    /// What is in this pane of the tab in front, if it is a place for a far program.
    pub(super) fn far_content(&self, place: &str) -> Option<&Content> {
        self.far.content(&self.active_endpoint_id, place)
    }

    /// Input for a far place: names its pane as the machine of the program does.
    pub(crate) fn far_input(&self, request: &mut ClientMessage) -> Option<FarInput> {
        let (pane, terminal) = match request {
            ClientMessage::ClientShellPaneInput { pane_id, .. }
            | ClientMessage::ClipboardImage { target: ClientClipboardImageTarget::Pane(pane_id), .. }
            | ClientMessage::DroppedFiles { target: ClientClipboardImageTarget::Pane(pane_id), .. } => {
                (Some(pane_id), None)
            }
            ClientMessage::ClientShellPopupInput { terminal_id, .. }
            | ClientMessage::ClipboardImage { target: ClientClipboardImageTarget::Popup(terminal_id), .. }
            | ClientMessage::DroppedFiles { target: ClientClipboardImageTarget::Popup(terminal_id), .. } => {
                (None, Some(terminal_id))
            }
            _ => return None,
        };
        let to = match (pane, terminal) {
            (Some(pane), _) => match self.far_content(pane)? {
                Content::Program { pane: asked, .. } => {
                    let asked = asked.clone();
                    let (machine, there) = self.far_target(pane)?;
                    *pane = there;
                    Some((machine, Some(asked)))
                }
                Content::Moved | Content::Unknown => None,
            },
            (_, terminal) => Some((self.far.engine_of_popup(terminal?)?.clone(), None)),
        };
        Some(FarInput { to })
    }

    /// Whether that program gets what is typed now.
    pub(crate) fn far_takes_keys(&self, machine: &ClientEndpointId, generation: u64, pane: Option<&str>) -> bool {
        self.far.engines.get(machine).is_some_and(|engine| engine.takes_keys(generation, pane))
    }

    /// Says once that a machine with a line does not take keys yet.
    pub(crate) fn far_is_early(&mut self, machine: &ClientEndpointId, is_early: bool) -> bool {
        let engine = self.far.engines.entry(machine.clone()).or_default();
        if std::mem::replace(&mut engine.told_early, is_early) || !is_early {
            return false;
        }
        let why = format!("{} is not ready yet.", self.endpoint_label(machine));
        self.say_not_sent(&why)
    }

    /// Says once that there is no program in the place with the focus.
    pub(crate) fn far_is_empty(&mut self) -> bool {
        let place = self.focused_pane_id();
        if self.far.told_empty == place {
            return false;
        }
        self.far.told_empty = place;
        self.say_not_sent("There is no program here now.")
    }

    /// The machine of the far program that gets what is pasted or dropped there.
    pub(crate) fn far_machine_of(
        &self,
        target: Option<&ClientClipboardImageTarget>,
    ) -> Option<ClientEndpointId> {
        match target? {
            ClientClipboardImageTarget::Pane(pane) => Some(self.far_target(pane)?.0),
            ClientClipboardImageTarget::Popup(terminal) => self.far.engine_of_popup(terminal).cloned(),
            ClientClipboardImageTarget::DirectTerminal => None,
        }
    }

    /// The answer to a request, or that there is none. Gives whether the screen has to be drawn again,
    /// and what comes next.
    pub(crate) fn request_answered(
        &mut self,
        machine: &ClientEndpointId,
        boot_id: &str,
        request: &str,
        mut result: Result<ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        if self.is_elsewhere(request) {
            return self.elsewhere_answered(request, result);
        }
        if let Some(Routed { real, place }) = self.far.routed.remove(request) {
            // It was asked for a pane of the tab, and the answer is for that one too.
            if let Ok(
                ResponseResult::PaneSelection { pane_id, .. }
                | ResponseResult::PaneCopyMotion { pane_id, .. }
                | ResponseResult::PaneCopySearch { pane_id, .. }
                | ResponseResult::PaneInfo { pane: PaneInfo { pane_id, .. } },
            ) = &mut result
            {
                if *pane_id == real {
                    *pane_id = place;
                }
            }
            let boot_id = self.pending_requests.get(request).map(|pending| pending.boot_id.clone());
            return boot_id.map_or((false, Vec::new()), |boot_id| {
                self.handle_endpoint_result(&boot_id, request, result)
            });
        }
        if self.endpoint_is_active(machine) {
            return self.handle_endpoint_result(boot_id, request, result);
        }
        (self.cancel_endpoint_request(request), Vec::new())
    }

    /// Where a request goes. One about a far program names it as its machine does, but only when it
    /// goes there: the same name is another program here.
    pub(crate) fn far_request(&mut self, request: &mut Request) -> Way {
        let (machine, name) = match about(&mut request.method) {
            About::Place => return Way::Front,
            About::Popup => match &self.far.popup_of {
                Some(machine) => (machine.clone(), None),
                None => return Way::Front,
            },
            About::Program(pane) | About::Agent(pane) => match self.far.content(&self.active_endpoint_id, pane) {
                None => return Way::Front,
                Some(Content::Program { machine, pane: there }) => (machine.clone(), Some((pane, there.clone()))),
                Some(Content::Moved | Content::Unknown) => {
                    return Way::Nowhere("There is no program here now.".into());
                }
            },
        };
        let Some(asked) = self.far.engines.get(&machine).and_then(|engine| engine.asked.as_ref()) else {
            return Way::Nowhere(format!("{} can't be reached now.", self.endpoint_label(&machine)));
        };
        let (generation, boot_id) = (asked.generation, asked.places.boot_id.clone());
        let routed = name.map_or_else(Routed::default, |(pane, real)| {
            Routed { place: std::mem::replace(pane, real.clone()), real }
        });
        self.far.routed.retain(|id, _| self.pending_requests.contains_key(id));
        self.far.routed.insert(request.id.clone(), routed);
        Way::Far { machine, generation, boot_id }
    }
}

pub(super) fn control(kind: &str, data: &impl serde::Serialize) -> ClientMessage {
    ClientMessage::EndpointControl {
        kind: kind.into(),
        data: serde_json::to_string(data).unwrap_or_default(),
    }
}
