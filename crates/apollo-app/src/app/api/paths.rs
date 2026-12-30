//! The path under the pointer, on the machine where the pane is.

use std::sync::mpsc::Sender;

use super::responses::{encode_error, encode_success};
use crate::api::schema::{PaneLinkActivateParams, ResponseResult};
use crate::app::App;
use crate::client::host_links::{never_stat, path_in_word};
use crate::ghostty::LinkTarget;
use crate::place::{place, Kind};

fn range(word: &str, clicked: usize) -> Option<std::ops::Range<usize>> {
    path_in_word(word, clicked, place().facts().is_windows())
}

impl App {
    /// Answers when the machine said whether the path is there.
    pub(crate) fn handle_pane_path_at(
        &mut self,
        id: String,
        params: &PaneLinkActivateParams,
        respond_to: Sender<String>,
    ) {
        let read = self.read_checked_pane_link(&id, params, "path", |runtime, col, row| {
            let word = match runtime.link_target_at(col, row)? {
                LinkTarget::Text { text, clicked_byte } => {
                    text.get(range(&text, clicked_byte)?)?.to_owned()
                }
                LinkTarget::Uri(_) => return None,
            };
            Some((word, runtime.link_regions_at(col, row, range)))
        });
        let nothing = |id| {
            let (regions, folder) = (Vec::new(), None);
            encode_success(id, ResponseResult::PanePathFound { regions, folder })
        };
        let (pane, found) = match read {
            Ok((pane, Some(found))) => (pane, found),
            Ok((_, None)) => return drop(respond_to.send(nothing(id))),
            Err(error) => return drop(respond_to.send(error)),
        };
        let (word, regions) = found;
        let place = place();
        let mut path = place.expand_home(&word);
        if !place.is_absolute(&path) {
            let folder = self
                .parse_pane_id(&params.pane_id)
                .and_then(|(workspace, _)| self.launch_cwd_for_pane_in_workspace(workspace, pane));
            path = place.join(&folder.unwrap_or_default(), &path.to_string_lossy());
        }
        let windows = place.facts().is_windows();
        if !place.is_absolute(&path) || never_stat(&path.to_string_lossy(), windows) {
            return drop(respond_to.send(nothing(id)));
        }
        let unanswered = (id.clone(), respond_to.clone());
        let asked = crate::thread_spawn::spawn_named("apollo-path-look", move || {
            let folder = match place.stat(&path) {
                Ok(Some(Kind::Folder)) => Some(path),
                Ok(Some(_)) => place.parent(&path),
                Ok(None) | Err(_) => None,
            };
            let _ = respond_to.send(match folder {
                Some(folder) => {
                    let folder = Some(folder.to_string_lossy().into_owned());
                    encode_success(id, ResponseResult::PanePathFound { regions, folder })
                }
                None => nothing(id),
            });
        });
        if let Err(err) = asked {
            let (id, respond_to) = unanswered;
            let _ = respond_to.send(encode_error(id, "path_unknown", err.to_string()));
        }
    }
}
