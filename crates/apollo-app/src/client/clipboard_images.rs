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

/// The files on this computer that a drop on the window names, when it shows another machine.
/// A terminal gives a drop as pasted text, so what a person pastes counts as one too.
#[cfg(unix)]
pub(super) fn dropped_files(data: &[u8], is_remote_client: bool) -> Option<Vec<String>> {
    if !is_remote_client {
        return None;
    }
    let bytes = bracketed_paste_payload(data).unwrap_or(data);
    files_named_in(std::str::from_utf8(bytes).ok()?)
}

#[cfg(windows)]
pub(super) fn dropped_files_in_events(
    events: &[ClientInputEvent],
    is_remote_client: bool,
) -> Option<Vec<String>> {
    match events {
        [ClientInputEvent::Paste { text }] if is_remote_client => files_named_in(text),
        _ => None,
    }
}

#[cfg(unix)]
fn bracketed_paste_payload(data: &[u8]) -> Option<&[u8]> {
    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";
    data.strip_prefix(START)?.strip_suffix(END)
}

/// Every word has to be the full path of a file. A folder is not copied, and its path stays text.
fn files_named_in(text: &str) -> Option<Vec<String>> {
    let text = text.trim_end_matches(['\r', '\n', ' ']);
    if text.is_empty() || text.len() > MOST_TEXT || text.contains(['\r', '\n']) {
        return None;
    }
    let paths = words(text)?;
    let named = |path: &String| {
        let path = std::path::Path::new(path);
        path.is_absolute() && !is_of_the_system(path) && path.is_file()
    };
    paths.iter().all(named).then_some(paths)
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

/// A person who pastes such a path means the one on the other machine.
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
