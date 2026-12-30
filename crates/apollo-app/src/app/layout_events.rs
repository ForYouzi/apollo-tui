use super::App;
use crate::api::schema::{EventData, EventEnvelope, EventKind};
use crate::shared::events::LayoutEvent;

impl App {
    /// Send the events that a layout change means, as subscribers know them.
    /// The state must have the newer layout.
    #[allow(dead_code)] // Used by its tests until windows run on apollo-core.
    pub(crate) fn emit_layout_events(&mut self, events: &[LayoutEvent]) {
        for event in events {
            if let Some(event) = self.layout_event(event) {
                self.emit_event(event);
            }
        }
    }

    fn layout_event(&self, event: &LayoutEvent) -> Option<EventEnvelope> {
        let workspace = |id: &str| Some(self.workspace_info(self.parse_workspace_id(id)?));
        let tab = |id: &str| {
            let (ws_idx, tab_idx) = self.parse_tab_id(id)?;
            self.tab_info(ws_idx, tab_idx)
        };
        let pane = |id: &str| {
            let (ws_idx, pane_id) = self.parse_pane_id(id)?;
            self.pane_info(ws_idx, pane_id)
        };
        let workspaces = || {
            (0..self.state.workspaces.len())
                .map(|index| self.workspace_info(index))
                .collect::<Vec<_>>()
        };
        let (event, data) = match event {
            LayoutEvent::PaneClosed { pane, workspace } => (
                EventKind::PaneClosed,
                EventData::PaneClosed {
                    pane_id: pane.clone(),
                    workspace_id: workspace.clone(),
                },
            ),
            LayoutEvent::TabClosed { tab, workspace } => (
                EventKind::TabClosed,
                EventData::TabClosed {
                    tab_id: tab.clone(),
                    workspace_id: workspace.clone(),
                },
            ),
            LayoutEvent::WorkspaceClosed { workspace } => (
                EventKind::WorkspaceClosed,
                EventData::WorkspaceClosed {
                    workspace_id: workspace.clone(),
                    workspace: None,
                },
            ),
            LayoutEvent::WorkspaceCreated { workspace: id } => (
                EventKind::WorkspaceCreated,
                EventData::WorkspaceCreated {
                    workspace: workspace(id)?,
                },
            ),
            LayoutEvent::TabCreated { tab: id } => {
                (EventKind::TabCreated, EventData::TabCreated { tab: tab(id)? })
            }
            LayoutEvent::PaneCreated { pane: id } => (
                EventKind::PaneCreated,
                EventData::PaneCreated { pane: pane(id)? },
            ),
            LayoutEvent::PaneMoved {
                previous_pane,
                previous_workspace,
                previous_tab,
                pane: id,
                created_workspace,
                created_tab,
                closed_workspace,
                closed_tab,
            } => (
                EventKind::PaneMoved,
                EventData::PaneMoved {
                    previous_pane_id: previous_pane.clone(),
                    previous_workspace_id: previous_workspace.clone(),
                    previous_tab_id: previous_tab.clone(),
                    pane: Box::new(pane(id)?),
                    created_workspace: created_workspace.as_deref().and_then(workspace),
                    created_tab: created_tab.as_deref().and_then(tab),
                    closed_workspace_id: closed_workspace.clone(),
                    closed_tab_id: closed_tab.clone(),
                },
            ),
            LayoutEvent::PaneUpdated { pane: id } => (
                EventKind::PaneUpdated,
                EventData::PaneUpdated { pane: pane(id)? },
            ),
            LayoutEvent::WorkspaceRenamed { workspace: id } => (
                EventKind::WorkspaceRenamed,
                EventData::WorkspaceRenamed {
                    workspace_id: id.clone(),
                    label: workspace(id)?.label,
                },
            ),
            LayoutEvent::WorkspaceUpdated { workspace: id } => (
                EventKind::WorkspaceUpdated,
                EventData::WorkspaceUpdated {
                    workspace: workspace(id)?,
                },
            ),
            LayoutEvent::TabRenamed { tab: id } => {
                let tab = tab(id)?;
                (
                    EventKind::TabRenamed,
                    EventData::TabRenamed {
                        tab_id: tab.tab_id,
                        workspace_id: tab.workspace_id,
                        label: tab.label,
                    },
                )
            }
            LayoutEvent::WorkspaceMoved {
                workspace,
                insert_index,
            } => (
                EventKind::WorkspaceMoved,
                EventData::WorkspaceMoved {
                    workspace_id: workspace.clone(),
                    insert_index: *insert_index,
                    workspaces: workspaces(),
                },
            ),
            LayoutEvent::WorkspaceReordered { workspaces: ids } => (
                EventKind::WorkspaceReordered,
                EventData::WorkspaceReordered {
                    workspace_ids: ids.clone(),
                    before_workspace_id: None,
                    workspaces: workspaces(),
                },
            ),
            LayoutEvent::TabMoved {
                tab: id,
                insert_index,
            } => {
                let (ws_idx, _) = self.parse_tab_id(id)?;
                let tabs = (0..self.state.workspaces[ws_idx].tabs.len())
                    .filter_map(|tab_idx| self.tab_info(ws_idx, tab_idx))
                    .collect();
                (
                    EventKind::TabMoved,
                    EventData::TabMoved {
                        tab_id: id.clone(),
                        workspace_id: self.public_workspace_id(ws_idx),
                        insert_index: *insert_index,
                        tabs,
                    },
                )
            }
            LayoutEvent::LayoutUpdated { tab: id } => {
                let (ws_idx, tab_idx) = self.parse_tab_id(id)?;
                (
                    EventKind::LayoutUpdated,
                    EventData::LayoutUpdated {
                        layout: self.pane_layout_snapshot(ws_idx, tab_idx)?,
                    },
                )
            }
        };
        Some(EventEnvelope { event, data })
    }
}
