//! Moves by a rule of the crate `apollo-layout`, which the Apollo app follows too: a whole tab goes
//! into another tab, and a pane goes one step. They change the document itself, as a part of it is
//! not in the state: what only the app shows, such as its files.

use apollo_layout::{Intent, Refused, Side, Split, Spot, What};

use super::responses::{encode_error, encode_success};
use crate::api::schema::{
    Method, PaneDirection, PaneMoveReason, PaneMoveResult, PaneStepParams, Request, ResponseResult,
    TabJoinParams, TabJoinResult,
};
use crate::app::{App, Mode};
use crate::shared::layout::Layout;

fn side(direction: PaneDirection) -> Side {
    match direction {
        PaneDirection::Left => Side::Left,
        PaneDirection::Right => Side::Right,
        PaneDirection::Up => Side::Up,
        PaneDirection::Down => Side::Down,
    }
}

fn split(side: PaneDirection) -> Split {
    match side {
        PaneDirection::Left | PaneDirection::Right => Split::Right,
        PaneDirection::Up | PaneDirection::Down => Split::Down,
    }
}

fn is_before(side: PaneDirection) -> bool {
    matches!(side, PaneDirection::Left | PaneDirection::Up)
}

fn tab_of<'a>(layout: &'a Layout, pane: &str) -> Option<&'a String> {
    let pane = layout.resolve(pane);
    layout.panes().find(|(_, _, id, _)| *id == pane).map(|(_, tab, _, _)| &tab.id)
}

/// The panes in the tab of this one that no window of this program shows.
fn unseen_beside(layout: &Layout, pane: &str) -> Vec<String> {
    let mut tabs = layout.workspaces.iter().flat_map(|space| &space.tabs);
    let tab = tabs.find(|tab| tab.panes.contains_key(pane));
    let panes = tab.into_iter().flat_map(|tab| &tab.panes);
    panes.filter(|(_, pane)| pane.terminal.is_none()).map(|(id, _)| id.clone()).collect()
}

impl App {
    /// The answer to one of these requests, and `None` for any other.
    pub(in crate::app) fn answer_move_by_rule(&mut self, request: &Request) -> Option<String> {
        let id = request.id.clone();
        match &request.method {
            Method::TabJoin(params) => Some(self.join_tab(id, params)),
            Method::PaneStep(params) => Some(self.step_pane(id, params)),
            _ => None,
        }
    }

    fn join_tab(&mut self, id: String, params: &TabJoinParams) -> String {
        // What somebody else did just now counts for which panes and tabs these are.
        let _ = self.change_layout(|_| ());
        let not_found = |id, tab: &str| encode_error(id, "tab_not_found", format!("tab {tab} not found"));
        let Some((ws_idx, tab_idx)) = self.parse_tab_id(&params.tab_id) else {
            return not_found(id, &params.tab_id);
        };
        let Some((into_ws, into_tab)) = self.parse_tab_id(&params.into_tab_id) else {
            return not_found(id, &params.into_tab_id);
        };
        let (Some(tab), Some(into)) =
            (self.public_tab_id(ws_idx, tab_idx), self.public_tab_id(into_ws, into_tab))
        else {
            return not_found(id, &params.tab_id);
        };
        let goal = into.clone();
        let beside = match &params.target_pane_id {
            None => What::Tab(into),
            Some(raw) => {
                let found = self.parse_pane_id(raw).filter(|(ws, pane)| {
                    *ws == into_ws
                        && self.state.workspaces[*ws].find_tab_index_for_pane(*pane) == Some(into_tab)
                });
                let Some(pane) = found.and_then(|(ws, pane)| self.public_pane_id(ws, pane)) else {
                    let said = format!("pane {raw} is not in tab {}", params.into_tab_id);
                    return encode_error(id, "target_pane_not_found", said);
                };
                What::Pane(pane)
            }
        };
        let workspace = self.public_workspace_id(ws_idx);
        let focused = self.state.workspaces[ws_idx].tabs[tab_idx].layout.focused();
        let intent = Intent::MergeTab {
            tab: tab.clone(),
            into: beside,
            split: split(params.side),
            ratio: 0.5,
            before: is_before(params.side),
        };
        let joined = self.change_by_rule(|layout| match &intent {
            // The pane went to another tab meanwhile. This names nothing, so nothing happens.
            Intent::MergeTab { into: What::Pane(pane), .. } if tab_of(layout, pane) != Some(&goal) => {
                Intent::MoveTab { tab: String::new(), at: 0 }
            }
            intent => intent.clone(),
        });
        match joined {
            Err(error) => return encode_error(id, "layout_not_changed", error.to_string()),
            Ok(Err(refused)) => return encode_error(id, "tab_join_refused", refused.to_string()),
            Ok(Ok(_)) => {}
        }

        let Some((ws_idx, tab_idx)) = self.parse_tab_id(&goal) else {
            return encode_error(id, "tab_join_failed", "the tab was closed meanwhile");
        };
        // The pane that had the focus there can be closed by now.
        let layout = &self.state.workspaces[ws_idx].tabs[tab_idx].layout;
        let focused = if layout.pane_ids().contains(&focused) { focused } else { layout.focused() };
        self.state.workspaces[ws_idx].tabs[tab_idx].zoomed = false;
        if params.focus {
            self.state.focus_pane_in_workspace(ws_idx, focused);
            self.state.mode = Mode::Terminal;
        }
        let parts = (
            self.pane_info(ws_idx, focused),
            self.tab_info(ws_idx, tab_idx),
            self.pane_layout_snapshot(ws_idx, tab_idx),
        );
        let (Some(pane), Some(tab_info), Some(layout)) = parts else {
            return encode_error(id, "tab_join_failed", "the tab was closed meanwhile");
        };
        let is_gone = self.parse_workspace_id(&workspace).is_none();
        let join = TabJoinResult {
            previous_tab_id: tab,
            previous_workspace_id: workspace.clone(),
            closed_workspace_id: is_gone.then_some(workspace),
            pane: Box::new(pane),
            tab: tab_info,
            layout: Box::new(layout),
        };
        encode_success(id, ResponseResult::TabJoin { join })
    }

    fn step_pane(&mut self, id: String, params: &PaneStepParams) -> String {
        let _ = self.change_layout(|_| ());
        let place = match &params.pane_id {
            Some(raw) => self.parse_pane_id(raw),
            None => self.state.active.and_then(|at| {
                Some((at, self.state.workspaces.get(at)?.active_tab()?.layout.focused()))
            }),
        };
        let place = place.and_then(|(ws, pane)| {
            let tab = self.state.workspaces[ws].find_tab_index_for_pane(pane)?;
            Some((ws, tab, pane, self.public_pane_id(ws, pane)?, self.public_tab_id(ws, tab)?))
        });
        let Some((ws_idx, tab_idx, pane, pane_id, tab_id)) = place else {
            return encode_error(id, "pane_not_found", "pane not found");
        };
        let workspace = self.public_workspace_id(ws_idx);
        let beside = match &params.beside_pane_id {
            None => None,
            Some(raw) => {
                let found = self.parse_pane_id(raw).filter(|(_, other)| *other != pane);
                let Some(other) = found.and_then(|(ws, other)| self.public_pane_id(ws, other)) else {
                    let said = format!("there is no other pane {raw}");
                    return encode_error(id, "target_pane_not_found", said);
                };
                Some(other)
            }
        };
        let to = side(params.direction);
        let is_alone = self.state.workspaces[ws_idx].tabs[tab_idx].layout.pane_count() == 1;
        let moved = if is_alone && beside.is_none() {
            Ok(Err(Refused::Edge))
        } else {
            self.change_by_rule(|layout| match &beside {
                Some(beside) => Intent::MovePane {
                    pane: pane_id.clone(),
                    to: Spot::Beside {
                        pane: beside.clone(),
                        split: split(params.direction),
                        ratio: 0.5,
                        before: is_before(params.direction),
                    },
                },
                None => Intent::StepPane {
                    pane: pane_id.clone(),
                    to,
                    unseen: unseen_beside(layout, layout.resolve(&pane_id)),
                },
            })
        };
        let reason = match moved {
            Err(error) => return encode_error(id, "layout_not_changed", error.to_string()),
            Ok(Err(Refused::Edge)) => {
                Some(if is_alone { PaneMoveReason::OnlyPane } else { PaneMoveReason::Edge })
            }
            Ok(Err(refused)) => return encode_error(id, "pane_not_found", refused.to_string()),
            Ok(Ok(_)) => None,
        };

        let mut places = self.state.workspaces.iter().enumerate();
        let place = places.find_map(|(at, ws)| Some((at, ws.find_tab_index_for_pane(pane)?)));
        let Some((ws_idx, tab_idx)) = place else {
            return encode_error(id, "pane_not_found", "the pane was closed meanwhile");
        };
        if reason.is_none() {
            // Nobody would see the move.
            self.state.workspaces[ws_idx].tabs[tab_idx].zoomed = false;
            if params.focus {
                self.state.focus_pane_in_workspace(ws_idx, pane);
                self.state.mode = Mode::Terminal;
            }
        }
        let (Some(info), Some(layout)) =
            (self.pane_info(ws_idx, pane), self.pane_layout_snapshot(ws_idx, tab_idx))
        else {
            return encode_error(id, "pane_not_found", "the pane was closed meanwhile");
        };
        let move_result = PaneMoveResult {
            changed: reason.is_none(),
            reason,
            previous_pane_id: pane_id,
            closed_workspace_id: self.parse_workspace_id(&workspace).is_none().then(|| workspace.clone()),
            closed_tab_id: self.parse_tab_id(&tab_id).is_none().then(|| tab_id.clone()),
            previous_workspace_id: workspace,
            previous_tab_id: tab_id,
            focused_pane_id: layout.focused_pane_id.clone(),
            pane: Box::new(info),
            source_layout: None,
            target_layout: Box::new(layout),
            created_workspace: None,
            created_tab: None,
        };
        encode_success(id, ResponseResult::PaneMove { move_result })
    }
}
