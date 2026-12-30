//! Files that a person drops on a terminal of another machine, or pastes there by their paths.

use std::path::Path;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use bytes::Bytes;
use tracing::error;

use super::{
    apply_client_pane_input_events, apply_client_popup_input_events, paste_payload_for_runtime,
    ClientConnectionMode, HeadlessServer,
};
use crate::client::named_paths;
use crate::core::{typed_at, Core, Moment};
use crate::logging::known;
use crate::place::{place, Kind};
use crate::platform::{read_limited_reader, LimitedRead};
use crate::protocol::{
    ClientClipboardImageTarget as Target, ClientPaneInputEvent, NotifyKind, ServerMessage,
    MAX_CLIPBOARD_IMAGE_PAYLOAD,
};
use crate::server::client_transport::{FilesCopied, ServerEvent};

/// How long the look at files of this computer may take. A folder of a network can hang.
const LOOK: Duration = Duration::from_secs(1);

/// Files on their way. What a person types meanwhile must not come before their paths. When that
/// waited as long as typing may wait, the files are given up.
pub(super) struct Copy {
    id: u64,
    client_id: u64,
    target: Target,
    held: Vec<(Moment, ServerEvent)>,
}

/// What a person typed or dropped, and where.
fn typed(event: &ServerEvent) -> Option<(u64, Target)> {
    let types = |events: &[ClientPaneInputEvent]| {
        let mut events = events.iter();
        events.any(|event| !matches!(event, ClientPaneInputEvent::Mouse { .. }))
    };
    match event {
        ServerEvent::ClientShellPaneInput {
            client_id,
            pane_id,
            events,
        } if types(events) => Some((*client_id, Target::Pane(pane_id.clone()))),
        ServerEvent::ClientShellPopupInput {
            client_id,
            terminal_id,
            events,
        } if types(events) => Some((*client_id, Target::Popup(terminal_id.clone()))),
        ServerEvent::ClientInput { client_id, .. } => Some((*client_id, Target::DirectTerminal)),
        ServerEvent::ClientClipboardImage {
            client_id, target, ..
        }
        | ServerEvent::ClientDroppedFiles {
            client_id, target, ..
        } => Some((*client_id, target.clone())),
        _ => None,
    }
}

impl HeadlessServer {
    /// Keeps what belongs behind files that are still on their way, and gives back the rest.
    pub(super) fn wait_for_files(&mut self, event: ServerEvent) -> Option<ServerEvent> {
        if let ServerEvent::ClientDisconnected { client_id } = event {
            self.copies.retain(|copy| copy.client_id != client_id);
        }
        if self.copies.is_empty() {
            return Some(event);
        }
        let Some((client_id, target)) = typed(&event) else {
            return Some(event);
        };
        let mut copies = self.copies.iter_mut();
        let Some(copy) = copies.find(|copy| copy.client_id == client_id && copy.target == target)
        else {
            return Some(event);
        };
        // It can have waited behind other files before.
        let typed_at = Moment::of_typing();
        copy.held.push((typed_at, event));
        if copy.held.len() == 1 {
            let (id, events) = (copy.id, self.server_event_tx.clone());
            let waits = crate::thread_spawn::spawn_named("apollo-file-wait", move || {
                std::thread::sleep(typed_at.left());
                let _ = events.blocking_send(ServerEvent::ClientFilesLate { id });
            });
            if waits.is_err() {
                self.give_up_files(id);
            }
        }
        None
    }

    pub(super) fn drop_files(&mut self, client_id: u64, target: Target, text: String) -> bool {
        self.copy_files(client_id, target, move |put| copy_named(text, put))
    }

    pub(super) fn paste_picture(
        &mut self,
        client_id: u64,
        target: Target,
        extension: &str,
        data: Vec<u8>,
    ) -> bool {
        let name = format!("clipboard.{extension}");
        self.copy_files(client_id, target, move |put| {
            copy_all([Ok((name, data))], put)
        })
    }

    /// `copy` runs beside the window. It gets what puts one file beside the terminal.
    fn copy_files(
        &mut self,
        client_id: u64,
        target: Target,
        copy: impl FnOnce(Put<'_>) -> FilesCopied + Send + 'static,
    ) -> bool {
        let Some(terminal) = self.clipboard_image_terminal(client_id, &target) else {
            return false;
        };
        let id = self.expect_files(client_id, target);
        let events = self.server_event_tx.clone();
        let core = crate::core::active().map(std::sync::Arc::as_ref);
        let started = crate::thread_spawn::spawn_named("apollo-file-copy", move || {
            let copied = copy(&|name, data| put(core, &terminal, name, data));
            let _ = events.blocking_send(ServerEvent::ClientFilesCopied { id, copied });
        });
        if let Err(err) = started {
            error!("a file was not copied to a pane: {}", known(&err));
            let failed = vec![err.to_string()];
            let copied = FilesCopied {
                failed,
                ..FilesCopied::default()
            };
            self.finish_files(id, copied);
        }
        false
    }

    /// From here on what a person types there waits.
    pub(super) fn expect_files(&mut self, client_id: u64, target: Target) -> u64 {
        self.last_copy += 1;
        self.copies.push(Copy {
            id: self.last_copy,
            client_id,
            target,
            held: Vec::new(),
        });
        self.last_copy
    }

    pub(super) fn finish_files(&mut self, id: u64, copied: FilesCopied) -> bool {
        let Some(at) = self.copies.iter().position(|copy| copy.id == id) else {
            return false;
        };
        let copy = self.copies.remove(at);
        let pasted = copied.text.is_empty()
            || self.paste_behind_files(copy.client_id, &copy.target, copied.text);
        let mut failed = copied.failed;
        if !pasted && !copied.names.is_empty() {
            failed.push(format!(
                "{} was copied, but its terminal is gone",
                copied.names.join(", ")
            ));
        }
        let names = if pasted { copied.names } else { Vec::new() };
        self.tell_files(copy.client_id, names, failed);
        self.type_held(copy.client_id, copy.held);
        true
    }

    /// The person typed on and waited long enough.
    pub(super) fn give_up_files(&mut self, id: u64) -> bool {
        let Some(at) = self.copies.iter().position(|copy| copy.id == id) else {
            return false;
        };
        let copy = self.copies.remove(at);
        let reason = "the copy took too long, so nothing was pasted".to_owned();
        self.tell_files(copy.client_id, Vec::new(), vec![reason]);
        self.type_held(copy.client_id, copy.held);
        true
    }

    /// All goes where the person typed or dropped it. Another machine, another tab or a popup can be
    /// in front by now.
    fn type_held(&mut self, client_id: u64, held: Vec<(Moment, ServerEvent)>) {
        for (moment, event) in held {
            typed_at(moment, || {
                // The files that were dropped before it can be on their way only now.
                let Some(event) = self.wait_for_files(event) else {
                    return;
                };
                let Some((_, target)) = typed(&event) else {
                    return;
                };
                match event {
                    ServerEvent::ClientDroppedFiles { text, .. } => {
                        self.drop_files(client_id, target, text);
                    }
                    ServerEvent::ClientClipboardImage {
                        extension, data, ..
                    } => {
                        self.paste_picture(client_id, target, &extension, data);
                    }
                    ServerEvent::ClientShellPaneInput { events, .. }
                    | ServerEvent::ClientShellPopupInput { events, .. }
                        if !self.is_in_front(client_id, &target) =>
                    {
                        self.type_into(&target, &events);
                    }
                    event => {
                        self.handle_server_event(event);
                    }
                }
            });
        }
    }

    fn is_in_front(&self, client_id: u64, target: &Target) -> bool {
        self.may_paste(client_id, target)
            && match target {
                Target::DirectTerminal => true,
                Target::Pane(pane_id) => {
                    let pane = self.app.parse_pane_id(pane_id);
                    pane.is_some_and(|(workspace, pane)| {
                        self.shell_client_views_pane(client_id, workspace, pane)
                    })
                }
                Target::Popup(_) => self.shows_popup(client_id),
            }
    }

    /// Types into a pane or a popup, wherever the person is. Whether it is there.
    fn type_into(&self, target: &Target, events: &[ClientPaneInputEvent]) -> bool {
        match target {
            Target::DirectTerminal => false,
            Target::Pane(pane_id) => self
                .runtime_of_pane(pane_id)
                .is_some_and(|runtime| apply_client_pane_input_events(runtime, events).is_ok()),
            Target::Popup(terminal_id) => {
                let popup = self.app.state.popup_pane.as_ref();
                popup
                    .filter(|popup| popup.terminal_id.as_str() == terminal_id)
                    .and_then(|popup| self.app.terminal_runtimes.get(&popup.terminal_id))
                    .is_some_and(|runtime| {
                        apply_client_popup_input_events(runtime, events).is_ok()
                    })
            }
        }
    }

    fn runtime_of_pane(&self, pane_id: &str) -> Option<&crate::terminal::TerminalRuntime> {
        let (workspace, pane) = self.app.parse_pane_id(pane_id)?;
        let runtimes = &self.app.terminal_runtimes;
        let state = &self.app.state;
        state.runtime_for_pane_in_workspace(runtimes, workspace, pane)
    }

    /// Whether the text is in the terminal where the person dropped the files. Another tab can be
    /// in front by now.
    pub(super) fn paste_behind_files(
        &mut self,
        client_id: u64,
        target: &Target,
        text: String,
    ) -> bool {
        let paste = [ClientPaneInputEvent::Paste(text)];
        let [ClientPaneInputEvent::Paste(text)] = &paste else {
            return false;
        };
        let typed = match target {
            Target::DirectTerminal => {
                let Some(ClientConnectionMode::TerminalAttach { terminal_id }) =
                    self.clients.get(&client_id).map(|client| &client.mode)
                else {
                    return false;
                };
                let Some(runtime) = self.runtime_for_terminal_id_string(terminal_id) else {
                    return false;
                };
                let bytes = Bytes::from(paste_payload_for_runtime(runtime, text));
                runtime.try_send_bytes(bytes).is_ok()
            }
            Target::Pane(_) | Target::Popup(_) => self.type_into(target, &paste),
        };
        if !typed {
            error!("the path of a file did not reach its pane");
        }
        typed
    }

    fn tell_files(&mut self, client_id: u64, names: Vec<String>, failed: Vec<String>) {
        if names.is_empty() && failed.is_empty() {
            return;
        }
        let is_shell = self
            .clients
            .get(&client_id)
            .is_some_and(|client| matches!(client.mode, ClientConnectionMode::ClientShell));
        let message = if is_shell {
            ServerMessage::FilesCopied { names, failed }
        } else {
            ServerMessage::Notify {
                kind: NotifyKind::Toast,
                message: if failed.is_empty() {
                    format!("copied {}", names.join(", "))
                } else {
                    "Not copied".to_owned()
                },
                body: (!failed.is_empty()).then(|| failed.join("; ")),
            }
        };
        self.send_to_client(client_id, message);
    }
}

/// Puts one file beside the terminal and gives its path there, or says why not.
type Put<'a> = &'a dyn Fn(&str, &[u8]) -> Result<String, String>;

fn put(core: Option<&Core>, terminal: &str, name: &str, data: &[u8]) -> Result<String, String> {
    let Some(core) = core else {
        return Err(format!("{name} was not copied: apollo-core is away"));
    };
    crate::core::put(core, terminal, name, data).map_err(|err| {
        error!("a file was not copied to a pane: {}", known(&err));
        format!("{name} was not copied: {err}")
    })
}

/// Copies the files that `text` names. It stays text when one of them is no file here, or when the
/// other machine has that path too: then the person means the one there.
fn copy_named(text: String, put: Put<'_>) -> FilesCopied {
    let paths = files_here(&text);
    let is_there = |path: &String| {
        // What is no file and no folder there, or can't be looked at, is nothing a person means.
        !matches!(place().stat(Path::new(path)), Ok(None | Some(Kind::Other)))
    };
    if paths.is_empty() || paths.iter().any(is_there) {
        return FilesCopied {
            text,
            ..FilesCopied::default()
        };
    }
    copy_all(paths.iter().map(|path| read(Path::new(path))), put)
}

fn copy_all(
    files: impl IntoIterator<Item = Result<(String, Vec<u8>), String>>,
    put: Put<'_>,
) -> FilesCopied {
    let mut copied = FilesCopied::default();
    let mut paths = Vec::new();
    for file in files {
        match file.and_then(|(name, data)| Ok((put(&name, &data)?, name))) {
            Ok((path, name)) => {
                paths.push(path);
                copied.names.push(name);
            }
            Err(reason) => copied.failed.push(reason),
        }
    }
    copied.text = paths.join(" ");
    copied
}

/// The first reading of `text` in which every path is a file of this computer.
fn files_here(text: &str) -> Vec<String> {
    let readings = named_paths(text);
    let (told, look) = std::sync::mpsc::channel();
    let looks = crate::thread_spawn::spawn_named("apollo-file-look", move || {
        let is_file = |path: &String| Path::new(path).is_file();
        let mut readings = readings.into_iter();
        let _ = told.send(readings.find(|paths| paths.iter().all(is_file)));
    });
    if looks.is_err() {
        return Vec::new();
    }
    match look.recv_timeout(LOOK) {
        Ok(paths) => paths.unwrap_or_default(),
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => Vec::new(),
    }
}

fn read(path: &Path) -> Result<(String, Vec<u8>), String> {
    let name = path.file_name().unwrap_or_default();
    let name = name.to_string_lossy().into_owned();
    let read = std::fs::File::open(path)
        .and_then(|file| read_limited_reader(file, MAX_CLIPBOARD_IMAGE_PAYLOAD));
    match read {
        Ok(LimitedRead::Complete(data)) => Ok((name, data)),
        Ok(LimitedRead::Empty) => Ok((name, Vec::new())),
        Ok(LimitedRead::Oversized) => {
            let most = MAX_CLIPBOARD_IMAGE_PAYLOAD / 1024 / 1024;
            Err(format!(
                "{name} was not copied: a file can have at most {most} MiB"
            ))
        }
        Err(err) => Err(format!("{name} was not copied: {err}")),
    }
}
