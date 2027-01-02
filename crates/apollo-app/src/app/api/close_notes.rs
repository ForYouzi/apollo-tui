//! What the answer to a close says about programs that one sees on another machine, or of another one.

use apollo_layout::{Pane, Space, Tab};

use crate::api::schema::Method;
use crate::app::App;

impl App {
    /// A sentence for each program that ends elsewhere with this, and for those that run on.
    pub(in crate::app) fn notes_of_close(&self, method: &Method) -> Vec<String> {
        let workspaces: Vec<String> = match method {
            Method::WorkspaceClose(params) => match self.parse_workspace_id(&params.workspace_id) {
                Some(at) if params.close_group => self.state.workspace_group_close_indices(at),
                Some(at) => vec![at],
                None => Vec::new(),
            },
            Method::WorktreeRemove(params) => self.parse_workspace_id(&params.workspace_id).into_iter().collect(),
            _ => Vec::new(),
        }
        .into_iter()
        .map(|at| self.public_workspace_id(at))
        .collect();
        let tab_id = match method {
            Method::TabClose(target) => Some(&target.tab_id),
            Method::TabDetachClose(params) => Some(&params.tab_id),
            _ => None,
        };
        let tab_id = tab_id.and_then(|id| self.parse_tab_id(id)).and_then(|(at, tab)| self.public_tab_id(at, tab));
        let pane_id = match method {
            Method::PaneClose(target) => Some(&target.pane_id),
            _ => None,
        };
        if workspaces.is_empty() && tab_id.is_none() && pane_id.is_none() {
            return Vec::new();
        }
        let Some(shared) = self.layout_for_windows() else { return Vec::new() };
        let layout = shared.layout;
        let elsewhere = self.seen_elsewhere();
        let pane_id = pane_id.map(|id| layout.resolve(id));
        let is_in = |(space, tab, id, _): &(&Space, &Tab, &str, &Pane)| {
            workspaces.contains(&space.id) || tab_id.as_ref() == Some(&tab.id) || pane_id == Some(*id)
        };
        let machine = |core: &str| {
            let mut known = shared.cores.iter();
            known.find(|(_, id)| *id == core).map_or("another machine", |(name, _)| name.as_str()).to_owned()
        };
        let notes = layout.panes().filter(is_in).filter_map(|(_, _, id, pane)| {
            if let Some(shown) = pane.shown() {
                let terminal = pane.terminal.as_deref().map(crate::terminal::TerminalId::of_core);
                let stays = tab_id.is_some() && terminal.is_some_and(|id| elsewhere.contains(&id));
                let (what, is) = if stays { ("runs on", "is") } else { ("ended too", "was") };
                return Some(format!("The program of {id} {what}. It {is} shown on {}.", machine(&shown.core)));
            }
            let shows = pane.shows()?;
            Some(format!("{id} showed a program of {}. That runs on there.", machine(&shows.core)))
        });
        notes.collect()
    }
}

/// The same answer with these sentences, when it worked.
pub(in crate::app) fn with_notes(answer: String, notes: Vec<String>) -> String {
    if notes.is_empty() {
        return answer;
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&answer) else { return answer };
    if let Some(result) = value.get_mut("result").and_then(|result| result.as_object_mut()) {
        result.insert("notes".into(), notes.into());
        return value.to_string();
    }
    answer
}
