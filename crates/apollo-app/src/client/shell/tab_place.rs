//! A whole tab goes into another tab, or a pane goes beside another pane. A yellow field marks the
//! place before anything moves, the same for the keys and for the mouse.

use ratatui::layout::Direction;
use ratatui::style::Color;

use super::joining::Home;
use super::layout_writes::{Failed, Then};
use super::*;
use crate::raw_input::RawInputEvent;
use crate::shared::sync::{Clock as _, SystemClock};
use crate::api::schema::{
    Method, PaneDirection, PaneStepParams, PaneTarget, PaneZoomMode, PaneZoomParams, TabJoinParams, TabTarget,
};

/// A tab that is held this long over another one brings that to the front.
const HOLD: std::time::Duration = std::time::Duration::from_millis(500);
/// So long a change to another machine can take.
const ON_THE_WAY: std::time::Duration = std::time::Duration::from_secs(10);
/// Why what is typed meanwhile goes nowhere.
const IN_HAND: &str = "Something was being moved.";
/// What a person hears about a machine that was removed.
pub(super) const GONE: &str = "Its machine is not there any more.";
/// So many rows from the tab bar the field begins, so a shaky hand that sorts tabs joins nothing.
const ROWS_FROM_BAR: u16 = 2;

/// What moves, with the machine that has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Moved {
    Tab(Home),
    Pane(Home),
}

impl Moved {
    fn home(&self) -> &Home {
        match self {
            Self::Tab(home) | Self::Pane(home) => home,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Beside {
    /// The pane with the focus, as soon as the tab is in front.
    Focused,
    Pane(String),
    /// All of the tab. Only a tab goes there.
    Tab,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) moved: Moved,
    pub(super) into: Home,
    pub(super) beside: Beside,
    pub(super) side: PaneDirection,
}

/// A place that the keys choose.
#[derive(Debug)]
pub(super) struct PlaceOverlay {
    pub(super) place: Place,
    /// Where the focus was before the tab came to the front.
    pub(super) back: Option<Home>,
    /// The field was on the screen.
    pub(super) shown: bool,
    /// Since when the window goes to the machine of the tab.
    pub(super) asked: std::time::Instant,
}

/// What the mouse moves, after the first cells.
#[derive(Debug, Default)]
pub(super) struct Dragged {
    pub(super) place: Option<Place>,
    /// The tab below the pointer, and since when.
    pub(super) over: Option<(Home, std::time::Instant)>,
    /// What was in front before another tab was only shown for the drag.
    pub(super) back: Option<Back>,
}

/// To show a tab, its engine has to have it in front. Nothing else may come of that, so all is as it
/// was when the drag ends without a place.
#[derive(Clone, Debug)]
pub(super) struct Back {
    pane: Home,
    previous_pane: Option<String>,
    moved_at: Option<std::time::Instant>,
}

/// What moves while the window changes to another machine.
pub(super) struct Moving {
    overlay: Option<ClientShellOverlay>,
    drag: Option<ClientChromeDrag>,
    row: Option<ClientRowPress>,
}

/// What the field says.
struct Words {
    name: String,
    goes: String,
    note: Option<String>,
}

fn words_of(side: PaneDirection) -> &'static str {
    match side {
        PaneDirection::Left => "at the left of",
        PaneDirection::Right => "at the right of",
        PaneDirection::Up => "above",
        PaneDirection::Down => "below",
    }
}

/// The side of `rect` that is nearest to `point`, each measured in its own length.
fn nearest_side(rect: Rect, point: (u16, u16)) -> PaneDirection {
    let part = |from: u16, to: u16, length: u16| f32::from(to.abs_diff(from)) / f32::from(length.max(1));
    let (right, bottom) = (rect.right().saturating_sub(1), rect.bottom().saturating_sub(1));
    [
        (part(rect.x, point.0, rect.width), PaneDirection::Left),
        (part(right, point.0, rect.width), PaneDirection::Right),
        (part(rect.y, point.1, rect.height), PaneDirection::Up),
        (part(bottom, point.1, rect.height), PaneDirection::Down),
    ]
    .into_iter()
    .min_by(|one, other| one.0.total_cmp(&other.0))
    .map_or(PaneDirection::Right, |(_, side)| side)
}

/// The half of `area` that the new split gives to what moves.
fn half(area: Rect, side: PaneDirection) -> Rect {
    let direction = match side {
        PaneDirection::Left | PaneDirection::Right => Direction::Horizontal,
        PaneDirection::Up | PaneDirection::Down => Direction::Vertical,
    };
    let (first, second) = crate::layout::split_rect(area, direction, 0.5);
    match side {
        PaneDirection::Left | PaneDirection::Up => first,
        PaneDirection::Right | PaneDirection::Down => second,
    }
}

/// A program that is seen in this tab and runs on the machine where the tab goes: its real pane. An
/// engine can't show a program of its own in two places.
fn comes_home(sources: &[apollo_layout::Source], (from, tab): (usize, &str), into: usize) -> Option<String> {
    let mut tabs = sources[from].layout.workspaces.iter().flat_map(|space| &space.tabs);
    let tab = tabs.find(|one| one.id == tab)?;
    let seen = apollo_layout::shown_panes(sources).into_iter();
    let mut here = seen.filter(|((at, _), (there, place))| {
        (*at, *there) == (into, from) && tab.panes.contains_key(place)
    });
    here.next().map(|((_, real), _)| real)
}

impl ClientShellState {
    fn is_here(&self, home: &Home) -> bool {
        home.0 == self.active_endpoint_id
    }

    pub(super) fn snapshot_of(&self, machine: &ClientEndpointId) -> Option<&ClientShellSnapshot> {
        if *machine == self.active_endpoint_id {
            return self.snapshot.as_deref();
        }
        self.endpoints.iter().find(|e| e.endpoint_id == *machine)?.snapshot.as_deref()
    }

    fn has_moved(&self, moved: &Moved) -> bool {
        let snapshot = self.snapshot_of(&moved.home().0);
        snapshot.is_some_and(|s| match moved {
            Moved::Tab((_, id)) => s.tabs.iter().any(|tab| tab.tab_id == *id),
            Moved::Pane((_, id)) => s.panes.iter().any(|pane| pane.pane_id == *id),
        })
    }

    fn can_move(&self, moved: &Moved) -> bool {
        if !self.is_here(moved.home()) {
            // Its own engine only writes the layout.
            return true;
        }
        self.supports_endpoint_method_name(match moved {
            Moved::Tab(_) => "tab.join",
            Moved::Pane(_) => "pane.step",
        })
    }

    pub(super) fn tab_name(&self, tab_id: &str) -> String {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return "Tab".into();
        };
        let tab = snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id);
        tab.map_or_else(|| "Tab".into(), |tab| self.config.tab_look.name(tab, snapshot))
    }

    pub(super) fn pane_name(&self, pane_id: &str) -> String {
        let endpoint = self.endpoints.iter().find(|e| e.endpoint_id == self.active_endpoint_id);
        let facts = endpoint.and_then(|endpoint| endpoint.facts.as_deref());
        let Some(snapshot) = self.snapshot.as_deref() else {
            return pane_id.to_owned();
        };
        let names = tree::names_of(facts, pane_id).map(|names| names.short.as_str());
        let pane = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id);
        let agent = snapshot.agents.iter().find(|agent| agent.pane_id == pane_id);
        names
            .or_else(|| pane?.label.as_deref())
            .or_else(|| agent.map(tree::agent_label))
            .unwrap_or(pane_id)
            .to_owned()
    }

    fn name_of(&self, moved: &Moved) -> String {
        let (machine, id) = moved.home();
        if *machine == self.active_endpoint_id {
            return match moved {
                Moved::Tab(_) => self.tab_name(id),
                Moved::Pane(_) => self.pane_name(id),
            };
        }
        let endpoint = self.endpoints.iter().find(|e| e.endpoint_id == *machine);
        let Some((endpoint, snapshot)) = endpoint.and_then(|e| Some((e, e.snapshot.as_deref()?))) else {
            return id.clone();
        };
        match moved {
            Moved::Tab(_) => {
                let tab = snapshot.tabs.iter().find(|tab| tab.tab_id == *id);
                tab.map_or_else(|| "Tab".into(), |tab| tab_look::tab_title(tab, snapshot).1)
            }
            Moved::Pane(_) => {
                let agent = snapshot.agents.iter().find(|agent| agent.pane_id == *id);
                let facts = endpoint.facts.as_deref();
                let agent = agent.map(|agent| tree::short_name(facts, agent).to_owned());
                let pane = || snapshot.panes.iter().find(|pane| pane.pane_id == *id);
                agent
                    .or_else(|| pane().map(|pane| tree::terminal_name(endpoint, pane)))
                    .unwrap_or_else(|| id.clone())
            }
        }
    }

    /// The tabs of other machines where it can go: which, their names, and where they are. Those of
    /// the workspace in front come first.
    pub(super) fn far_tabs_for(&self, moved: &Moved) -> Vec<(Home, String, String)> {
        let front = self.snapshot.as_deref().and_then(|s| s.focused_workspace_id.clone());
        let front = front.map(|id| (self.active_endpoint_id.clone(), id));
        let front = front.and_then(|home| self.space_of(&home)).map(|space| space.key.clone());
        let empty = space_tabs::empty_tabs(&self.endpoints);
        let mut tabs = Vec::new();
        for (at, endpoint) in self.endpoints.iter().enumerate() {
            let is_reached = endpoint.reach() == ClientEndpointStatus::Online;
            if endpoint.endpoint_id == self.active_endpoint_id || !is_reached {
                continue;
            }
            let Some(snapshot) = endpoint.snapshot.as_deref() else { continue };
            for tab in &snapshot.tabs {
                let home = (endpoint.endpoint_id.clone(), tab.tab_id.clone());
                if *moved == Moved::Tab(home.clone()) || empty.contains(&(at, tab.tab_id.clone())) {
                    continue;
                }
                let space = self.tree.spaces.of_part(at, &tab.workspace_id);
                let is_front = space.is_some() && space.map(|space| &space.key) == front.as_ref();
                let named = space.map_or("", |space| space.name.as_str());
                let place = format!("{named} · {}", endpoint.label);
                tabs.push((!is_front, home, tab_look::tab_title(tab, snapshot).1, place));
            }
        }
        tabs.sort_by_key(|(is_other, ..)| *is_other);
        tabs.into_iter().map(|(_, home, name, place)| (home, name, place)).collect()
    }

    /// The tabs where it can go, those of its workspace first.
    pub(super) fn tabs_for(&self, moved: &Moved) -> Vec<(String, String)> {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return Vec::new();
        };
        if !self.is_here(moved.home()) {
            return Vec::new();
        }
        let (own, workspace) = match moved {
            Moved::Tab((_, id)) => {
                let tab = snapshot.tabs.iter().find(|tab| tab.tab_id == *id);
                (None, tab.map(|tab| &tab.workspace_id))
            }
            Moved::Pane((_, id)) => {
                let pane = snapshot.panes.iter().find(|pane| pane.pane_id == *id);
                (pane.map(|pane| &pane.tab_id), pane.map(|pane| &pane.workspace_id))
            }
        };
        let Some(workspace) = workspace else {
            return Vec::new();
        };
        let empty = space_tabs::empty_tabs(&self.endpoints);
        let here = self.endpoints.iter().position(|e| e.endpoint_id == self.active_endpoint_id);
        let mut tabs = snapshot.tabs.iter().collect::<Vec<_>>();
        tabs.retain(|tab| here.is_none_or(|here| !empty.contains(&(here, tab.tab_id.clone()))));
        tabs.retain(|tab| match moved {
            Moved::Tab((_, id)) => tab.tab_id != *id,
            Moved::Pane(_) => {
                let panes = snapshot.panes.iter().filter(|pane| pane.tab_id == tab.tab_id);
                own != Some(&tab.tab_id) || panes.count() > 1
            }
        });
        tabs.sort_by_key(|tab| (tab.workspace_id != *workspace, own != Some(&tab.tab_id)));
        let label = |id: &str| {
            let mut all = snapshot.workspaces.iter();
            let space = all.find(|space| space.workspace_id == id);
            space.map_or_else(String::new, |space| space.label.clone())
        };
        tabs.iter().map(|tab| (tab.tab_id.clone(), label(&tab.workspace_id))).collect()
    }

    /// The list of tabs for it, where a search finds one of many.
    pub(super) fn open_goals(&mut self, moved: Moved, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if !self.can_move(&moved) {
            self.say_why_not("This machine has an older Apollo that can't do this");
            return;
        }
        if self.tabs_for(&moved).is_empty() && self.far_tabs_for(&moved).is_empty() {
            self.say_why_not("There is no other tab");
            return;
        }
        self.navigator_frame.reset_selection();
        self.overlay = Some(ClientShellOverlay::CommandPalette(CommandPalette {
            goal: Some(command_palette::Goal::Move(moved)),
            ..Default::default()
        }));
    }

    /// Shows the tab with the place marked at the right of its pane with the focus.
    pub(super) fn open_place(&mut self, moved: Moved, into: Home, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        if !self.is_here(&into) {
            let back = snapshot.focused_pane_id.clone().map(|id| (self.active_endpoint_id.clone(), id));
            let target = ClientEndpointFocusTarget::Tab(into.1.clone());
            if self.focus_or_activate(into.0.clone(), target, outcome) {
                self.mark_place(moved, into, back);
            }
            return;
        }
        let into = into.1;
        let changes = snapshot.focused_tab_id.as_deref() != Some(into.as_str());
        let back = snapshot.focused_pane_id.clone().filter(|_| changes);
        let back = back.map(|id| (self.active_endpoint_id.clone(), id));
        let is_zoomed = snapshot.tabs.iter().any(|tab| tab.tab_id == into && tab.zoomed);
        let mut panes = snapshot.panes.iter().filter(|pane| is_zoomed && pane.tab_id == into);
        let zoomed = panes.next().map(|pane| pane.pane_id.clone());
        if changes {
            let target = TabTarget { tab_id: into.clone() };
            self.push_endpoint_method(Method::TabFocus(target), outcome);
        }
        if let Some(pane_id) = zoomed {
            // Every pane of it can be chosen.
            let zoom = PaneZoomParams { pane_id: Some(pane_id), mode: PaneZoomMode::Off };
            self.push_endpoint_method(Method::PaneZoom(zoom), outcome);
        }
        let into = (self.active_endpoint_id.clone(), into);
        self.mark_place(moved, into, back);
    }

    fn mark_place(&mut self, moved: Moved, into: Home, back: Option<Home>) {
        let place = Place { moved, into, beside: Beside::Focused, side: PaneDirection::Right };
        let asked = std::time::Instant::now();
        let overlay = PlaceOverlay { place, back, shown: false, asked };
        self.overlay = Some(ClientShellOverlay::Place(overlay));
    }

    pub(super) fn say_why_not(&mut self, why: &str) {
        self.push_endpoint_notice(ClientEndpointNoticeKind::Rejected, "not_moved", why, "");
    }

    /// The panes beside which it can go, in the order of the tab.
    fn panes_for(&self, place: &Place) -> Vec<String> {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return Vec::new();
        };
        let panes = snapshot.panes.iter().filter(|pane| pane.tab_id == place.into.1);
        let here = &self.active_endpoint_id;
        let panes = panes.filter(|pane| {
            !matches!(&place.moved, Moved::Pane((of, id)) if of == here && *id == pane.pane_id)
        });
        panes.map(|pane| pane.pane_id.clone()).collect()
    }

    /// The same place with the name of its pane, as soon as its tab is in front.
    fn settled(&self, place: &Place) -> Option<Place> {
        let snapshot = self.snapshot.as_deref()?;
        if !self.is_here(&place.into) || snapshot.focused_tab_id.as_ref() != Some(&place.into.1) {
            return None;
        }
        if !self.has_moved(&place.moved) {
            return None;
        }
        let panes = self.panes_for(place);
        let focused = snapshot.focused_pane_id.as_ref();
        let beside = match &place.beside {
            Beside::Tab => Beside::Tab,
            Beside::Pane(id) if panes.contains(id) => place.beside.clone(),
            _ => {
                let pane = focused.filter(|id| panes.contains(id)).or(panes.first())?;
                Beside::Pane(pane.clone())
            }
        };
        Some(Place { beside, ..place.clone() })
    }

    /// The cells that it gets. None while its tab is not in front.
    fn place_rect(&self, place: &Place) -> Option<Rect> {
        let place = self.settled(place)?;
        let mut panes = self.hits.panes.iter().filter(|hit| !hit.popup);
        let area = match &place.beside {
            Beside::Pane(id) => panes.find(|hit| hit.pane_id == *id)?.rect,
            _ => panes.map(|hit| hit.rect).reduce(|one, other| one.union(other))?,
        };
        Some(half(area, place.side))
    }

    /// Somebody else can close what moves, or the tab, or go to another one. Then there is no place
    /// any more, and the keys are for the program again.
    pub(super) fn look_at_place(&mut self) {
        let Some(ClientShellOverlay::Place(overlay)) = self.overlay.as_ref() else {
            return;
        };
        let is_on_the_way = !self.is_here(&overlay.place.into)
            && !overlay.shown
            && self.goes_elsewhere()
            && overlay.asked.elapsed() < ON_THE_WAY;
        // The change begins right after the choice.
        if is_on_the_way || overlay.asked.elapsed() < HOLD && !self.is_here(&overlay.place.into) {
            return;
        }
        let snapshot = self.snapshot.as_deref().filter(|_| self.is_here(&overlay.place.into));
        let into = &overlay.place.into.1;
        let has_tab = snapshot.is_some_and(|s| s.tabs.iter().any(|tab| tab.tab_id == *into));
        let is_there = has_tab && self.has_moved(&overlay.place.moved);
        let is_marked = self.settled(&overlay.place).is_some();
        if !is_there || (overlay.shown && !is_marked) {
            self.overlay = None;
            self.say_why_not("The place is not there any more");
            return;
        }
        if let Some(ClientShellOverlay::Place(overlay)) = self.overlay.as_mut() {
            overlay.shown |= is_marked;
        }
    }

    /// The place that is marked now, and whether keys choose it.
    pub(super) fn marked_place(&self) -> Option<(&Place, bool)> {
        if let Some(ClientShellOverlay::Place(overlay)) = self.overlay.as_ref() {
            return Some((&overlay.place, true));
        }
        match self.chrome_drag.as_ref()? {
            ClientChromeDrag::Tab { dragged, .. } | ClientChromeDrag::Pane { dragged, .. } => {
                Some((dragged.place.as_ref()?, false))
            }
            _ => None,
        }
    }

    fn words(&self, place: &Place) -> Option<Words> {
        let snapshot = self.snapshot.as_deref()?;
        let name = self.name_of(&place.moved);
        let beside = match &place.beside {
            Beside::Pane(id) => self.pane_name(id),
            _ => "all of this tab".into(),
        };
        let goal = snapshot.tabs.iter().find(|tab| tab.tab_id == place.into.1)?;
        let count = |id: &str| snapshot.tabs.iter().filter(|tab| tab.workspace_id == id).count();
        // What is shown here keeps its own workspace on its machine.
        let space = match &place.moved {
            moved if !self.is_here(moved.home()) => None,
            Moved::Tab((_, id)) => snapshot.tabs.iter().find(|tab| tab.tab_id == *id).map(|tab| &tab.workspace_id),
            Moved::Pane((_, id)) => {
                let pane = snapshot.panes.iter().find(|pane| pane.pane_id == *id)?;
                let alone = snapshot.panes.iter().filter(|other| other.tab_id == pane.tab_id).count() == 1;
                alone.then_some(&pane.workspace_id)
            }
        };
        let space = space.filter(|id| **id != goal.workspace_id && count(id) == 1);
        let note = space.and_then(|id| {
            let space = snapshot.workspaces.iter().find(|space| space.workspace_id == *id)?;
            Some(format!("{} closes, as this is its last tab", space.label))
        });
        Some(Words { name, goes: format!("goes here, {} {beside}", words_of(place.side)), note })
    }

    /// Draws the field and returns its cells, which hide what is below them.
    pub(super) fn draw_place(&self, buffer: &mut Buffer) -> Option<Rect> {
        let (place, by_keys) = self.marked_place()?;
        let place = self.settled(place)?;
        let rect = self.place_rect(&place)?.intersection(buffer.area);
        let words = self.words(&place)?;
        draw_field(buffer, rect, &words, by_keys, &self.config.palette);
        if let Moved::Tab((machine, id)) = &place.moved {
            let mut own = self.hits.tabs.iter().filter(|_| *machine == self.active_endpoint_id);
            let own = own.find(|(_, tab)| tab == id).map(|(rect, _)| rect);
            let mut far = self.hits.far_tabs.iter();
            let far = far.find(|(_, of, tab)| of == machine && tab == id).map(|(rect, ..)| rect);
            if let Some(tab) = own.or(far) {
                let style = Style::default().fg(self.config.palette.yellow);
                buffer.set_style(tab.intersection(buffer.area), style.add_modifier(Modifier::BOLD));
            }
        }
        Some(rect)
    }

    pub(super) fn place_key(&mut self, key: &crate::input::TerminalKey, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::Place(overlay)) = self.overlay.as_ref() else {
            return;
        };
        let place = overlay.place.clone();
        outcome.repaint = true;
        let mut next = self.settled(&place).unwrap_or(place);
        match key.code {
            KeyCode::Esc => return self.leave_place(outcome),
            KeyCode::Enter => return self.accept_place(outcome),
            KeyCode::Left | KeyCode::Char('h') => next.side = PaneDirection::Left,
            KeyCode::Right | KeyCode::Char('l') => next.side = PaneDirection::Right,
            KeyCode::Up | KeyCode::Char('k') => next.side = PaneDirection::Up,
            KeyCode::Down | KeyCode::Char('j') => next.side = PaneDirection::Down,
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('o') => {
                next.beside = self.other_beside(&next, key.code == KeyCode::BackTab);
            }
            _ => return,
        }
        if let Some(ClientShellOverlay::Place(overlay)) = self.overlay.as_mut() {
            overlay.place = next;
        }
    }

    /// The next pane of the tab; after the last one all of the tab, when a tab goes there.
    fn other_beside(&self, place: &Place, backwards: bool) -> Beside {
        let mut all = self.panes_for(place).into_iter().map(Beside::Pane).collect::<Vec<_>>();
        if matches!(place.moved, Moved::Tab(_)) {
            all.push(Beside::Tab);
        }
        if all.is_empty() {
            return place.beside.clone();
        }
        let at = all.iter().position(|one| *one == place.beside).unwrap_or(0);
        let step = if backwards { all.len() - 1 } else { 1 };
        all.swap_remove((at + step) % all.len())
    }

    fn leave_place(&mut self, outcome: &mut ClientShellInput) {
        if let Some(ClientShellOverlay::Place(overlay)) = self.overlay.take() {
            if let Some((machine, pane)) = overlay.back {
                if machine == self.active_endpoint_id {
                    self.push_endpoint_method(Method::PaneFocus(PaneTarget { pane_id: pane }), outcome);
                } else {
                    self.focus_or_activate(machine, ClientEndpointFocusTarget::Pane(pane), outcome);
                }
            }
        }
    }

    fn accept_place(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::Place(overlay)) = self.overlay.as_ref() else {
            return;
        };
        // Nothing goes to a place that nobody saw.
        let Some(place) = self.settled(&overlay.place).filter(|place| self.place_rect(place).is_some())
        else {
            return;
        };
        self.overlay = None;
        self.put(place, outcome);
    }

    pub(super) fn place_mouse(&mut self, mouse: crossterm::event::MouseEvent, outcome: &mut ClientShellInput) {
        use crossterm::event::{MouseButton, MouseEventKind};
        if mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        let Some(ClientShellOverlay::Place(overlay)) = self.overlay.as_ref() else {
            return;
        };
        outcome.repaint = true;
        let point = (mouse.column, mouse.row);
        if self.place_rect(&overlay.place).is_some_and(|rect| super::contains(rect, point)) {
            return self.accept_place(outcome);
        }
        match self.place_at(&overlay.place.moved, point) {
            Some(place) => {
                if let Some(ClientShellOverlay::Place(overlay)) = self.overlay.as_mut() {
                    overlay.place = place;
                }
            }
            None => self.leave_place(outcome),
        }
    }

    /// The place below the pointer, in the tab in front.
    pub(super) fn place_at(&self, moved: &Moved, point: (u16, u16)) -> Option<Place> {
        let snapshot = self.snapshot.as_deref()?;
        let into = snapshot.focused_tab_id.clone()?;
        let into = (self.active_endpoint_id.clone(), into);
        let goes_into_itself = matches!(moved, Moved::Tab(home) if *home == into);
        if goes_into_itself || !self.can_move(moved) {
            return None;
        }
        if self.popup_terminal_id.is_some() {
            // A card or a popup is in front of the panes.
            return None;
        }
        let bar = self.hits.tabs.first().map(|(rect, _)| rect.y);
        if matches!(moved, Moved::Tab(_)) && bar.is_some_and(|row| row.abs_diff(point.1) < ROWS_FROM_BAR) {
            return None;
        }
        let mut panes = self.hits.panes.iter().filter(|hit| !hit.popup);
        let hit = panes.find(|hit| super::contains(hit.rect, point))?;
        if matches!(moved, Moved::Pane((of, id)) if *of == into.0 && *id == hit.pane_id) {
            return None;
        }
        let side = nearest_side(hit.rect, point);
        let beside = Beside::Pane(hit.pane_id.clone());
        Some(Place { moved: moved.clone(), into, beside, side })
    }

    /// The pointer moved with a tab or a pane. Says whether the picture changes.
    pub(super) fn drag_over(&mut self, moved: &Moved, point: (u16, u16), now: std::time::Instant) -> bool {
        let place = self.place_at(moved, point);
        let tab = self.hits.tabs.iter().find(|(rect, _)| super::contains(*rect, point));
        let tab = tab.map(|(_, id)| (self.active_endpoint_id.clone(), id.clone()));
        let tab = tab.or_else(|| self.far_tab_at(point));
        let tab = tab.filter(|home| !matches!(moved, Moved::Tab(own) if own == home));
        let Some(
            ClientChromeDrag::Tab { dragged, .. } | ClientChromeDrag::Pane { dragged, .. },
        ) = self.chrome_drag.as_mut()
        else {
            return false;
        };
        if dragged.over.as_ref().map(|(id, _)| id) != tab.as_ref() {
            dragged.over = tab.map(|id| (id, now));
        }
        let changed = dragged.place != place;
        dragged.place = place;
        changed
    }

    /// A tab that is held over another one brings that to the front.
    pub(super) fn tick_held_tab(&mut self, now: std::time::Instant, outcome: &mut ClientShellInput) {
        // What the person waits for comes first.
        if self.types_ahead() {
            return;
        }
        let moved_at = self.moved_at;
        let back = self.looked_at_id().map(|pane| Back {
            pane: (self.active_endpoint_id.clone(), pane),
            previous_pane: self.previous_pane_id.clone(),
            moved_at,
        });
        let Some(
            ClientChromeDrag::Tab { dragged, .. } | ClientChromeDrag::Pane { dragged, .. },
        ) = self.chrome_drag.as_mut()
        else {
            return;
        };
        if dragged.over.as_ref().is_none_or(|(_, since)| now.duration_since(*since) < HOLD) {
            return;
        }
        let Some((home, _)) = dragged.over.take() else {
            return;
        };
        let begun = dragged.back.take();
        let is_far = home.0 != self.active_endpoint_id;
        let front = self.snapshot.as_deref().and_then(|snapshot| snapshot.focused_tab_id.as_deref());
        let is_shown = match is_far {
            true => self.endpoint_is_online(&home.0),
            false => front != Some(home.1.as_str()),
        };
        if let Some(
            ClientChromeDrag::Tab { dragged, .. } | ClientChromeDrag::Pane { dragged, .. },
        ) = self.chrome_drag.as_mut()
        {
            dragged.back = begun.or(back.filter(|_| is_shown));
        }
        if !is_shown {
            return;
        }
        if is_far {
            // The drag goes on there.
            self.focus_far_tab(home, outcome);
        } else {
            self.push_endpoint_method(Method::TabFocus(TabTarget { tab_id: home.1 }), outcome);
        }
        self.moved_at = moved_at;
    }

    /// The drag is over and nothing was put anywhere.
    pub(super) fn go_back(&mut self, back: Option<Back>, outcome: &mut ClientShellInput) {
        let Some(Back { pane: (machine, pane), previous_pane, moved_at }) = back else { return };
        self.focus_or_activate(machine.clone(), ClientEndpointFocusTarget::Pane(pane.clone()), outcome);
        self.moved_at = moved_at;
        self.goes_back = Some(((machine, pane), previous_pane));
    }

    /// The pane that had the focus before this one. A tab that is only shown for a drag is none.
    pub(super) fn note_previous_pane(&mut self, previous: String, now: Option<&String>) {
        if self.drags_a_program() {
            return;
        }
        match self.goes_back.take() {
            Some(((_, pane), previous)) if now == Some(&pane) => self.previous_pane_id = previous,
            _ => self.previous_pane_id = Some(previous),
        }
    }

    /// A drop on a pane. Says whether it was one.
    pub(super) fn drop_at(
        &mut self,
        moved: &Moved,
        point: (u16, u16),
        back: Option<Back>,
        outcome: &mut ClientShellInput,
    ) -> bool {
        outcome.repaint = true;
        if let Some(place) = self.place_at(moved, point) {
            if let Some(Back { pane: (machine, pane), .. }) = back {
                self.previous_pane_id = (machine == self.active_endpoint_id).then_some(pane);
            }
            self.put(place, outcome);
            return true;
        }
        self.go_back(back, outcome);
        let snapshot = self.snapshot.as_deref();
        let own = matches!(moved, Moved::Tab((machine, id)) if *machine == self.active_endpoint_id
            && snapshot.and_then(|s| s.focused_tab_id.as_ref()) == Some(id));
        if own && self.hits.panes.iter().any(|hit| super::contains(hit.inner_rect, point)) {
            self.say_why_not("Hold it over another tab first: a tab can't go into itself");
        }
        false
    }

    pub(super) fn put(&mut self, place: Place, outcome: &mut ClientShellInput) {
        if self.put_over_machines(&place, outcome) {
            return;
        }
        let Place { moved, into: (_, into), beside, side } = place;
        let beside = match beside {
            Beside::Pane(id) => Some(id),
            _ => None,
        };
        let method = match moved {
            Moved::Tab((_, tab_id)) => Method::TabJoin(TabJoinParams {
                tab_id,
                into_tab_id: into,
                target_pane_id: beside,
                side,
                focus: true,
            }),
            Moved::Pane((_, pane_id)) => Method::PaneStep(PaneStepParams {
                pane_id: Some(pane_id),
                direction: side,
                beside_pane_id: beside,
                focus: true,
            }),
        };
        self.push_endpoint_method(method, outcome);
    }

    /// A move that more than one layout says. Gives false for one that the engine in front does alone.
    fn put_over_machines(&mut self, place: &Place, outcome: &mut ClientShellInput) -> bool {
        use apollo_layout::{show, show_tab, shown_panes, unshow, Intent, Split, Spot, What};
        let homes = [&place.into.0, &place.moved.home().0];
        // The engine in front knows only its own ids. Another machine can have the same ones.
        let is_here = homes.iter().all(|machine| **machine == self.active_endpoint_id);
        let is_away = |machine: &&&ClientEndpointId| {
            let mut all = self.endpoints.iter();
            all.any(|one| one.endpoint_id == ***machine && one.reach() != ClientEndpointStatus::Online)
        };
        if let Some(away) = homes.iter().find(is_away) {
            let word = self.machine_word(away);
            self.say_not_done("Not moved", &format!("{word} is away."));
            self.choice_refused();
            return true;
        }
        let look = self.look_at_layouts();
        let sources = look.sources();
        let (into, from) = match (look.at(homes[0]), look.at(homes[1])) {
            (Some(into), Some(from)) if is_here || into != from => (into, from),
            _ if is_here => return false,
            _ => {
                let unknown = homes.iter().find(|machine| look.at(machine).is_none());
                let old = unknown.filter(|machine| self.endpoints.iter().any(|one| one.endpoint_id == ***machine));
                let why = match old {
                    Some(old) => format!("{} has an older Apollo that can't do this.", self.machine_word(old)),
                    None => GONE.to_owned(),
                };
                self.say_not_done("Not moved", &why);
                return true;
            }
        };
        let split = match place.side {
            PaneDirection::Left | PaneDirection::Right => Split::Right,
            PaneDirection::Up | PaneDirection::Down => Split::Down,
        };
        let before = matches!(place.side, PaneDirection::Left | PaneDirection::Up);
        let random = SystemClock.random();
        let writes = match &place.moved {
            Moved::Tab(_) if into == from => return false,
            Moved::Tab((_, tab)) => {
                if let Some(pane) = comes_home(&sources, (from, tab), into) {
                    let (name, label) = (self.name_of(&Moved::Pane((homes[0].clone(), pane))), self.endpoint_label(homes[0]));
                    let why = format!("{name} in this tab runs on {label} itself. Move its pane there first.");
                    self.say_not_done("Not moved", &why);
                    return true;
                }
                let goal = match &place.beside {
                    Beside::Pane(pane) => What::Pane(pane.clone()),
                    _ => What::Tab(place.into.1.clone()),
                };
                show_tab(&sources, (from, tab), (into, goal), (split, 0.5, before), random)
            }
            Moved::Pane((_, pane)) => {
                let Beside::Pane(beside) = &place.beside else { return false };
                let seen = shown_panes(&sources);
                let to = Spot::Beside { pane: beside.clone(), split, ratio: 0.5, before };
                // One that shows a program moves as it is in the layout that has it.
                let is_place = seen.iter().any(|(_, seen)| *seen == (from, pane.clone()));
                let is_elsewhere = seen.iter().any(|(real, _)| *real == (from, pane.clone()));
                match (into == from, is_elsewhere) {
                    (true, false) => return false,
                    // Back to its own machine: it is seen in its real pane again, and that one moves.
                    (true, true) => unshow(&sources, (from, pane)).map(|mut writes| {
                        writes.insert(1, (into, Intent::MovePane { pane: pane.clone(), to }));
                        writes
                    }),
                    (false, _) => {
                        let real = seen.iter().find(|(_, seen)| *seen == (from, pane.clone()));
                        let (at, real) = match real.filter(|_| is_place) {
                            Some((real, _)) => real.clone(),
                            None => (from, pane.clone()),
                        };
                        if at == into {
                            unshow(&sources, (at, &real)).map(|mut writes| {
                                writes.insert(1, (into, Intent::MovePane { pane: real, to }));
                                writes
                            })
                        } else {
                            show(&sources, (at, &real), (into, to), random)
                        }
                    }
                }
            }
        };
        match writes {
            Ok(writes) => {
                // Those next to each other for one layout are one write; their order counts.
                let mut parts: Vec<(ClientEndpointId, Vec<Intent>)> = Vec::new();
                for (at, intent) in writes {
                    let machine = look.machine(at);
                    match parts.last_mut().filter(|(last, _)| last == machine) {
                        Some((_, intents)) => intents.push(intent),
                        None => parts.push((machine.clone(), vec![intent])),
                    }
                }
                let wait = self.waits_for_move();
                self.write_layouts(parts, Then::Moved(place.into.0.clone(), wait));
            }
            Err(refused) => {
                self.say_not_done("Not moved", &refused.to_string());
                self.choice_refused();
            }
        }
        outcome.repaint = true;
        true
    }

    /// The focus goes along, or a line says why nothing moved.
    pub(super) fn is_moved(
        &mut self,
        into: &ClientEndpointId,
        wait: &str,
        result: Result<Option<String>, Failed>,
    ) -> Vec<ClientShellAction> {
        let mut outcome = ClientShellInput::default();
        match result {
            // Who went elsewhere meanwhile stays there.
            Ok(Some(_)) if !self.still_waits(wait) => {}
            Ok(Some(pane_id)) if *into == self.active_endpoint_id => {
                self.focus_moved(wait, pane_id, &mut outcome);
            }
            Ok(_) => drop(self.wait_failed(wait, "It did not say where it is.")),
            // It is where it was. A place that nobody fills goes away by itself.
            Err(failed) => {
                let unsent = self.wait_failed(wait, &failed.message);
                self.say_not_done_and("Not moved", &failed.message, unsent);
            }
        }
        outcome.actions
    }

    /// This machine is gone, or another core answers for it: what its ids meant is not there any more.
    /// So nothing that a person began with them goes on.
    pub(super) fn drop_moves_of(&mut self, machine: &ClientEndpointId, why: &str) {
        let is_of = |place: &Place| place.into.0 == *machine || place.moved.home().0 == *machine;
        let is_chosen = match &self.overlay {
            Some(ClientShellOverlay::Place(one)) => is_of(&one.place),
            Some(ClientShellOverlay::CommandPalette(palette)) => match &palette.goal {
                Some(command_palette::Goal::Move(moved)) => moved.home().0 == *machine,
                Some(command_palette::Goal::Join(home)) => home.0 == *machine,
                None => false,
            },
            _ => false,
        };
        let is_dragged = match &self.chrome_drag {
            Some(
                ClientChromeDrag::Tab { machine: of, dragged, .. } | ClientChromeDrag::Pane { machine: of, dragged, .. },
            ) => {
                // A tab that is held over another one is about that one too.
                let is_over = dragged.over.as_ref().is_some_and(|(home, _)| home.0 == *machine);
                of == machine || is_over || dragged.place.as_ref().is_some_and(is_of)
            }
            _ => false,
        };
        if is_chosen {
            self.overlay = None;
        }
        // The button can still be down. Without the press it begins no drag again, and chooses nothing.
        if is_dragged {
            self.end_drag(&mut ClientShellInput::default());
        }
        self.tab_press.take_if(|press| press.machine == *machine);
        self.row_press.take_if(|press| press.machine == *machine);
        if is_chosen || is_dragged {
            self.say_not_done("Not moved", why);
        }
    }

    fn focus_moved(&mut self, wait: &str, pane_id: String, outcome: &mut ClientShellInput) {
        self.move_goes_on(wait, &pane_id);
        let focus = Method::PaneFocus(PaneTarget { pane_id });
        if !self.push_endpoint_method_with_kind(focus, PendingEndpointKind::Generic, outcome) {
            self.wait_failed(wait, "It can't get the focus.");
        }
    }

    /// What a hand or a key moves goes along when another machine comes to the front.
    pub(super) fn take_moving(&mut self) -> Moving {
        let overlay = match &self.overlay {
            Some(ClientShellOverlay::Place(_)) => self.overlay.take(),
            _ => None,
        };
        let drag = self.chrome_drag.take_if(|drag| {
            matches!(drag, ClientChromeDrag::Tab { .. } | ClientChromeDrag::Pane { .. })
        });
        Moving { overlay, drag, row: self.row_press.take() }
    }

    pub(super) fn moves_on(&mut self, moving: Moving) {
        let Moving { overlay, mut drag, row } = moving;
        if let Some(ClientChromeDrag::Tab { dragged, .. } | ClientChromeDrag::Pane { dragged, .. }) = &mut drag {
            *dragged = Dragged { back: dragged.back.take(), ..Dragged::default() };
        }
        if overlay.is_some() && self.overlay.is_none() {
            self.overlay = overlay;
        }
        self.chrome_drag = drag;
        self.row_press = row;
    }

    /// Text that comes at once, such as a paste, is for no program while a place is marked. It ends
    /// a drag, as a key does.
    pub(super) fn place_takes_text(&mut self, event: &RawInputEvent, outcome: &mut ClientShellInput) -> bool {
        let takes = matches!(self.overlay, Some(ClientShellOverlay::Place(_))) || self.end_drag(outcome);
        if takes {
            self.drop_typed(event, IN_HAND);
        }
        takes
    }

    /// Whether a tab or a pane is at the pointer.
    pub(super) fn drags_a_program(&self) -> bool {
        let drag = self.chrome_drag.as_ref();
        matches!(drag, Some(ClientChromeDrag::Tab { .. } | ClientChromeDrag::Pane { .. }))
    }

    fn end_drag(&mut self, outcome: &mut ClientShellInput) -> bool {
        if !self.drags_a_program() {
            return false;
        }
        let back = match self.chrome_drag.take() {
            Some(ClientChromeDrag::Tab { dragged, .. } | ClientChromeDrag::Pane { dragged, .. }) => dragged.back,
            _ => None,
        };
        (self.tab_press, self.row_press) = (None, None);
        self.go_back(back, outcome);
        true
    }

    /// Any key ends a drag of a tab or a pane, and `Esc` is only for that. Another one begins a line
    /// that nobody gets.
    pub(super) fn key_ends_drag(&mut self, key: &crate::input::TerminalKey, outcome: &mut ClientShellInput) -> bool {
        if matches!(key.code, KeyCode::Modifier(_)) || !self.end_drag(outcome) {
            return false;
        }
        if key.code != KeyCode::Esc {
            self.drop_typed(&RawInputEvent::Key(key.clone()), IN_HAND);
        }
        true
    }
}

fn draw_field(b: &mut Buffer, rect: Rect, words: &Words, by_keys: bool, p: &Palette) {
    if rect.is_empty() {
        return;
    }
    let bg = match p.panel_bg {
        color @ Color::Rgb(..) => tree_render::mix(color, p.yellow, 0.12),
        _ => p.panel_bg,
    };
    let base = Style::default().fg(p.text).bg(bg);
    for y in rect.top()..rect.bottom() {
        for x in rect.left()..rect.right() {
            b[(x, y)].reset();
            b[(x, y)].set_style(base);
        }
    }
    let inner = if rect.width >= 4 && rect.height >= 3 {
        use ratatui::widgets::{Block, Widget};
        let block = Block::bordered().border_style(Style::default().fg(p.yellow).bg(bg));
        let inner = block.inner(rect);
        block.render(rect, b);
        inner
    } else {
        // Too small for a border: the field itself is the mark.
        b.set_style(rect, on_yellow(p));
        rect
    };
    let style = |color: Color| if inner == rect { on_yellow(p) } else { Style::default().fg(color).bg(bg) };
    let center = |b: &mut Buffer, y: u16, text: &str, style: Style| {
        let room = inner.width.saturating_sub(if inner.width > 8 { 2 } else { 0 });
        let text = crate::ui::truncate_end(text, usize::from(room));
        let width = render::display_width(&text);
        render::put_text(b, inner.x + inner.width.saturating_sub(width) / 2, y, width, &text, style);
    };
    let bold = style(p.text).add_modifier(Modifier::BOLD);
    if inner.height < 2 {
        center(b, inner.y, &format!("{} {}", words.name, words.goes), bold);
        return;
    }
    let room = usize::from(inner.width.saturating_sub(2)).max(1);
    let goes = render::wrap_words(&words.goes, room);
    let note = words.note.as_deref().map(|note| render::wrap_words(note, room));
    let mut lines = vec![(words.name.clone(), bold)];
    lines.extend(goes.into_iter().map(|line| (line, style(p.subtext0))));
    lines.extend(note.into_iter().flatten().map(|line| (line, style(p.yellow))));
    // The keys have the last rows when all fits.
    let count = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let has_keys = by_keys && inner.height >= count.saturating_add(4);
    let y = inner.y + inner.height.saturating_sub(count) / 2;
    for (y, (line, style)) in (y..inner.bottom()).zip(&lines) {
        center(b, y, line, *style);
    }
    if !has_keys {
        return;
    }
    let long = [("← → ↑ ↓", " side   "), ("tab", " other pane   "), ("↵", " put it here   "), ("esc", " cancel")];
    let short = [("←→↑↓ tab", " where  "), ("↵", " here  "), ("esc", "")];
    let cells = |parts: &[(&str, &str)]| {
        parts.iter().map(|(key, does)| render::display_width(key) + render::display_width(does)).sum::<u16>()
    };
    let parts: &[(&str, &str)] = if cells(&long) + 2 <= inner.width { &long } else { &short };
    let width = cells(parts);
    if width > inner.width {
        return;
    }
    let (mut x, y) = (inner.x + (inner.width - width) / 2, inner.bottom() - 2);
    for (key, does) in parts {
        x = render::put_segment(b, x, y, inner.right(), key, style(p.yellow).add_modifier(Modifier::BOLD));
        x = render::put_segment(b, x, y, inner.right(), does, style(p.text));
    }
}

fn on_yellow(p: &Palette) -> Style {
    Style::default().fg(Color::Black).bg(p.yellow)
}
