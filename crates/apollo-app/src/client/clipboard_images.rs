use tracing::{debug, error};

#[cfg(windows)]
use crate::protocol::ClientInputEvent;
use crate::protocol::MAX_CLIPBOARD_IMAGE_PAYLOAD;
use crate::protocol::{ClientClipboardImageTarget, ClientMessage};

use super::{write_to_server, ClientError};

pub(super) fn write_remote_image_to_server(
    stream: &mut impl super::ClientMessageSink,
    target: ClientClipboardImageTarget,
    image: crate::platform::ClipboardImage,
) -> Result<(), ClientError> {
    if image.bytes.len() > MAX_CLIPBOARD_IMAGE_PAYLOAD {
        error!(
            "an image is too large to paste: {} bytes, at most {MAX_CLIPBOARD_IMAGE_PAYLOAD}",
            image.bytes.len()
        );
        return Ok(());
    }

    debug!("pasted an image of {} bytes", image.bytes.len());
    write_to_server(
        stream,
        &ClientMessage::ClipboardImage {
            target,
            extension: image.extension.to_owned(),
            data: image.bytes,
        },
    )
    .map_err(ClientError::ConnectionLost)
}

pub(super) fn client_remote_image_paste_key(
    config: &crate::config::Config,
) -> Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)> {
    config.remote_image_paste_key().ok().flatten()
}

/// Whether a program of this machine, which is seen in a tab of another one, needs a copy of what is
/// on this computer.
pub(super) fn takes_files(
    endpoints: &super::endpoint::EndpointRegistry,
    machine: &super::endpoint::ClientEndpointId,
) -> bool {
    !machine.is_local() && endpoints.connection(machine).is_some()
}

/// Sends what is pasted or dropped to the machine of the program that it is for. When nobody gets
/// it, the rest of its line is dropped too.
pub(super) struct ToTarget<'a>(
    pub(super) Option<&'a mut super::shell::ClientShellState>,
    pub(super) &'a mut super::endpoint::EndpointRegistry,
);

impl super::ClientMessageSink for ToTarget<'_> {
    fn send_client_message(&mut self, message: &ClientMessage) -> std::io::Result<()> {
        use super::shell_runtime::{send_far, Sent};
        let Some(shell) = self.0.as_mut() else {
            return self.1.send_client_message(message);
        };
        let (now, mut dropped) = (std::time::Instant::now(), None);
        let sent = send_far(shell, self.1, message.clone(), true, &mut dropped, now);
        if dropped.is_some() {
            shell.line_is_lost(now);
        }
        match sent {
            Sent::Front(message) => {
                if self.1.send(&message) != super::endpoint::EndpointSendOutcome::Sent {
                    shell.not_brought();
                }
            }
            Sent::Far { is_told, .. } => shell.note_told(is_told),
        }
        Ok(())
    }
}

pub(super) fn endpoint_accepts_local_images(
    remote_client_process: bool,
    endpoint_id: &super::endpoint::ClientEndpointId,
    active_surface_available: bool,
) -> bool {
    active_surface_available && (remote_client_process || !endpoint_id.is_local())
}

#[cfg(unix)]
pub(super) fn should_bridge_clipboard_image_paste(
    data: &[u8],
    is_remote_client: bool,
    remote_image_paste_key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
) -> bool {
    if !is_remote_client {
        return false;
    }
    if data == b"\x1b[200~\x1b[201~" {
        return true;
    }

    let Some(remote_image_paste_key) = remote_image_paste_key else {
        return false;
    };

    let events = crate::raw_input::parse_framed_input(data);
    matches!(
        events.as_slice(),
        [crate::raw_input::RawInputEvent::Key(key)]
            if key.kind == crossterm::event::KeyEventKind::Press
                && crate::config::terminal_key_matches_combo(key, remote_image_paste_key)
    )
}

#[cfg(windows)]
pub(super) fn should_bridge_clipboard_image_events(
    events: &[ClientInputEvent],
    is_remote_client: bool,
    remote_image_paste_key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
) -> bool {
    if !is_remote_client {
        return false;
    }
    if matches!(events, [ClientInputEvent::Paste { text }] if text.is_empty()) {
        return true;
    }

    let Some(remote_image_paste_key) = remote_image_paste_key else {
        return false;
    };
    matches!(
        events,
        [event]
            if matches!(
                event.to_raw_input_event(),
                crate::raw_input::RawInputEvent::Key(key)
                    if key.kind == crossterm::event::KeyEventKind::Press
                        && crate::config::terminal_key_matches_combo(
                            &key,
                            remote_image_paste_key,
                        )
            )
    )
}

/// A drop on a window that shows another machine: text that may name files of this computer. A
/// terminal gives a drop as pasted text, so what a person pastes counts as one too. Without the
/// marks of a paste it is typing: `/` alone is a full path too.
#[cfg(unix)]
pub(super) fn dropped_text(data: &[u8], is_remote_client: bool) -> Option<String> {
    if !is_remote_client {
        return None;
    }
    let text = std::str::from_utf8(bracketed_paste_payload(data)?).ok()?;
    (!named_paths(text).is_empty()).then(|| text.to_owned())
}

#[cfg(windows)]
pub(super) fn dropped_text_in_events(
    events: &[ClientInputEvent],
    is_remote_client: bool,
) -> Option<String> {
    match events {
        [ClientInputEvent::Paste { text }]
            if is_remote_client && !named_paths(text).is_empty() =>
        {
            Some(text.clone())
        }
        _ => None,
    }
}

/// What a key or a paste brings from this computer to the one of the pane.
#[derive(Debug, PartialEq)]
pub(super) enum Brings {
    /// The picture in the clipboard, if one is there.
    Picture,
    Files(String),
}

/// The same for one key or paste that waited for its pane until now.
pub(super) fn brings(
    shell: &super::shell::ClientShellState,
    event: &crate::raw_input::RawInputEvent,
    key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
) -> Option<(ClientClipboardImageTarget, Brings)> {
    use crate::raw_input::RawInputEvent;
    let what = match event {
        RawInputEvent::Paste(text) if text.is_empty() => Brings::Picture,
        RawInputEvent::Paste(text) if !named_paths(text).is_empty() => Brings::Files(text.clone()),
        RawInputEvent::Key(pressed)
            if pressed.kind == crossterm::event::KeyEventKind::Press
                && key.is_some_and(|key| {
                    crate::config::terminal_key_matches_combo(pressed, key)
                }) =>
        {
            Brings::Picture
        }
        _ => return None,
    };
    Some((shell.clipboard_image_target()?, what))
}

#[cfg(unix)]
fn bracketed_paste_payload(data: &[u8]) -> Option<&[u8]> {
    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";
    data.strip_prefix(START)?.strip_suffix(END)
}

/// What `text` can mean if it is nothing but full paths: one path with everything in it, or the
/// words of a command line. It asks no disk whether they are there.
pub(crate) fn named_paths(text: &str) -> Vec<Vec<String>> {
    let text = text.trim_matches(['\r', '\n', ' ']);
    if text.is_empty() || text.len() > MOST_TEXT || text.contains(['\r', '\n']) {
        return Vec::new();
    }
    let whole = Some(vec![text.to_owned()]);
    let mut readings: Vec<_> = [whole, words(text)].into_iter().flatten().collect();
    readings.dedup();
    readings.retain(|paths| paths.iter().all(|path| may_go(path)));
    readings
}

/// The names of many files at once are not longer.
const MOST_TEXT: usize = 64 * 1024;

/// The words of a command line. `None` while a quote is open.
fn words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match quote {
            Some(open) if ch == open => quote = None,
            None if matches!(ch, '\'' | '"') => {
                quote = Some(ch);
                word.get_or_insert_default();
            }
            None if ch == ' ' => words.extend(word.take()),
            // In Windows it is a part of every path.
            _ if ch == '\\' && cfg!(unix) && quote != Some('\'') => {
                word.get_or_insert_default().push(chars.next().unwrap_or(ch));
            }
            _ => word.get_or_insert_default().push(ch),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// Whether a file with this path may be copied. Hidden files hold keys and passwords, and with a
/// path of the system a person means the one on the other machine.
fn may_go(path: &str) -> bool {
    use std::path::{Component, Path};
    let hidden = |part: Component<'_>| match part {
        Component::Normal(name) => name.to_string_lossy().starts_with('.'),
        Component::ParentDir | Component::CurDir => true,
        _ => false,
    };
    let file = Path::new(path);
    file.is_absolute()
        && !file.components().any(hidden)
        && !is_of_the_system(file)
        && !super::host_links::never_stat(path, cfg!(windows))
}

fn is_of_the_system(path: &std::path::Path) -> bool {
    const UNIX: [&str; 11] = [
        "/bin", "/dev", "/etc", "/Library", "/opt", "/private/etc", "/proc", "/sbin", "/sys",
        "/System", "/usr",
    ];
    const WINDOWS: [&str; 3] = ["windows", "program files", "program files (x86)"];
    if cfg!(windows) {
        let first = path.components().find_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().to_lowercase()),
            _ => None,
        });
        return first.is_some_and(|first| WINDOWS.contains(&first.as_str()));
    }
    UNIX.iter().any(|folder| path.starts_with(folder))
}
