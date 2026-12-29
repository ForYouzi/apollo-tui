//! The terminal a person would sit at: a PTY of fixed size, our VT reading what the program draws,
//! and keys and mouse sent the way that program asked for them.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ghostty_vt::{ffi, ColorScheme, KeyEncoder, KeyEvent, MouseEncoder, MouseEvent, Terminal};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

use crate::frame::Frame;

const CELL: (u16, u16) = (10, 20);
/// A screen counts as finished when it did not change for this long.
const STILL: Duration = Duration::from_millis(500);
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy)]
pub struct HostLook {
    pub cols: u16,
    pub rows: u16,
    pub light: bool,
    pub images: bool,
}

type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

pub struct Host {
    terminal: Arc<Mutex<Terminal>>,
    writer: Writer,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    size: (u16, u16),
    held: Option<Button>,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

impl Host {
    pub fn start(command: CommandBuilder, look: HostLook) -> Result<Self, String> {
        let pair = native_pty_system()
            .openpty(pty_size(look.cols, look.rows))
            .map_err(text)?;
        let child = pair.slave.spawn_command(command).map_err(text)?;
        drop(pair.slave);
        let writer: Writer = Arc::new(Mutex::new(pair.master.take_writer().map_err(text)?));

        let vt = |error| format!("terminal: {error:?}");
        let mut terminal = Terminal::new(look.cols, look.rows, 0).map_err(vt)?;
        terminal
            .resize(look.cols, look.rows, CELL.0.into(), CELL.1.into())
            .map_err(vt)?;
        if look.images {
            terminal.enable_kitty_graphics().map_err(vt)?;
        }
        terminal.set_xtversion("apollo-frames").map_err(vt)?;
        terminal.set_color_scheme(Some(if look.light {
            ColorScheme::Light
        } else {
            ColorScheme::Dark
        }));
        // The host's own colors, as the answer to OSC 10, 11 and 12.
        terminal.write(if look.light {
            b"\x1b]10;#202020\x07\x1b]11;#fafafa\x07\x1b]12;#202020\x07"
        } else {
            b"\x1b]10;#e0e0e0\x07\x1b]11;#101010\x07\x1b]12;#e0e0e0\x07"
        });
        let answers = writer.clone();
        terminal
            .set_write_pty_callback(move |bytes| {
                let mut writer = lock(&answers);
                let _ = writer.write_all(bytes);
                let _ = writer.flush();
            })
            .map_err(vt)?;

        let terminal = Arc::new(Mutex::new(terminal));
        let mut reader = pair.master.try_clone_reader().map_err(text)?;
        let screen = terminal.clone();
        std::thread::spawn(move || {
            let mut buffer = [0; 16 * 1024];
            while let Ok(read @ 1..) = reader.read(&mut buffer) {
                lock(&screen).write(&buffer[..read]);
            }
        });
        Ok(Self {
            terminal,
            writer,
            master: pair.master,
            child,
            size: (look.cols, look.rows),
            held: None,
        })
    }

    pub fn screen(&self) -> Result<Frame, String> {
        Frame::read(&lock(&self.terminal)).map_err(|error| format!("cannot read cells: {error:?}"))
    }

    /// Waits until `ready` holds for the screen.
    pub fn wait(&mut self, what: &str, ready: impl Fn(&Frame) -> bool) -> Result<Frame, String> {
        let end = Instant::now() + PATIENCE;
        loop {
            let frame = self.screen()?;
            if ready(&frame) {
                return Ok(frame);
            }
            if Instant::now() > end {
                return Err(format!("no {what} on the screen:\n{}", frame.text()));
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(format!(
                    "the program ended ({status:?}) before {what}:\n{}",
                    frame.text()
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The screen once nothing on it moves any more.
    pub fn still(&mut self) -> Result<Frame, String> {
        let end = Instant::now() + PATIENCE;
        let mut frame = self.screen()?;
        let mut since = Instant::now();
        while since.elapsed() < STILL {
            std::thread::sleep(Duration::from_millis(25));
            let now = self.screen()?;
            if now != frame {
                frame = now;
                since = Instant::now();
            }
            if Instant::now() > end {
                return Err(format!("the screen never rests:\n{}", frame.text()));
            }
        }
        Ok(frame)
    }

    pub fn wait_for_end(&mut self) -> Result<(), String> {
        let end = Instant::now() + PATIENCE;
        while !matches!(self.child.try_wait(), Ok(Some(_))) {
            if Instant::now() > end {
                return Err(format!("still open:\n{}", self.screen()?.text()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    pub fn write(&self, bytes: &[u8]) -> Result<(), String> {
        let mut writer = lock(&self.writer);
        writer.write_all(bytes).map_err(text)?;
        writer.flush().map_err(text)
    }

    /// Presses and releases one key, such as `ctrl+q`, `shift+left` or `?`.
    pub fn key(&self, name: &str) -> Result<(), String> {
        for action in [
            ffi::GhosttyKeyAction_GHOSTTY_KEY_ACTION_PRESS,
            ffi::GhosttyKeyAction_GHOSTTY_KEY_ACTION_RELEASE,
        ] {
            let event = key_event(name, action)?;
            let bytes = encode_key(&lock(&self.terminal), &event)?;
            self.write(&bytes)?;
        }
        Ok(())
    }

    /// Text as a paste, bracketed when the program asked for it.
    pub fn paste(&self, text: &str) -> Result<(), String> {
        const BRACKETED_PASTE: u16 = 2004;
        let bracketed = lock(&self.terminal)
            .mode_get(BRACKETED_PASTE)
            .unwrap_or(false);
        let bytes = if bracketed {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text.to_owned()
        };
        self.write(bytes.as_bytes())
    }

    pub fn mouse_down(&mut self, button: Button, at: (u16, u16), mods: &str) -> Result<(), String> {
        self.held = Some(button);
        self.mouse(
            ffi::GhosttyMouseAction_GHOSTTY_MOUSE_ACTION_PRESS,
            Some(button),
            at,
            mods,
        )
    }

    pub fn mouse_up(&mut self, at: (u16, u16), mods: &str) -> Result<(), String> {
        let button = self.held.take();
        self.mouse(
            ffi::GhosttyMouseAction_GHOSTTY_MOUSE_ACTION_RELEASE,
            button,
            at,
            mods,
        )
    }

    pub fn mouse_move(&self, at: (u16, u16), mods: &str) -> Result<(), String> {
        self.mouse(
            ffi::GhosttyMouseAction_GHOSTTY_MOUSE_ACTION_MOTION,
            self.held,
            at,
            mods,
        )
    }

    pub fn wheel(&self, button: Button, at: (u16, u16), mods: &str) -> Result<(), String> {
        self.mouse(
            ffi::GhosttyMouseAction_GHOSTTY_MOUSE_ACTION_PRESS,
            Some(button),
            at,
            mods,
        )
    }

    fn mouse(
        &self,
        action: ffi::GhosttyMouseAction,
        button: Option<Button>,
        at: (u16, u16),
        mods: &str,
    ) -> Result<(), String> {
        let error = |e| format!("{e:?}");
        let mut event = MouseEvent::new().map_err(error)?;
        event.set_action(action);
        match button {
            Some(button) => event.set_button(match button {
                Button::Left => ffi::GhosttyMouseButton_GHOSTTY_MOUSE_BUTTON_LEFT,
                Button::Right => ffi::GhosttyMouseButton_GHOSTTY_MOUSE_BUTTON_RIGHT,
                Button::Middle => ffi::GhosttyMouseButton_GHOSTTY_MOUSE_BUTTON_MIDDLE,
                Button::WheelUp => ffi::GhosttyMouseButton_GHOSTTY_MOUSE_BUTTON_FOUR,
                Button::WheelDown => ffi::GhosttyMouseButton_GHOSTTY_MOUSE_BUTTON_FIVE,
            }),
            None => event.clear_button(),
        }
        event.set_mods(modifiers(mods)?);
        let middle = |cell: u16, size: u16| f32::from(cell * size + size / 2);
        event.set_position(middle(at.0, CELL.0), middle(at.1, CELL.1));
        let bytes = {
            let terminal = lock(&self.terminal);
            let mut encoder = MouseEncoder::new().map_err(error)?;
            encoder.set_from_terminal(&terminal);
            encoder.set_size(
                u32::from(self.size.0 * CELL.0),
                u32::from(self.size.1 * CELL.1),
                CELL.0.into(),
                CELL.1.into(),
            );
            encoder.encode(&event).map_err(error)?
        };
        self.write(&bytes)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), String> {
        lock(&self.terminal)
            .resize(cols, rows, CELL.0.into(), CELL.1.into())
            .map_err(|error| format!("{error:?}"))?;
        self.size = (cols, rows);
        self.master.resize(pty_size(cols, rows)).map_err(text)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn encode_key(terminal: &Terminal, event: &KeyEvent) -> Result<Vec<u8>, String> {
    let error = |error| format!("{error:?}");
    let mut encoder = KeyEncoder::new().map_err(error)?;
    encoder.set_from_terminal(terminal);
    // Option is Alt on every system, so that all of them send the same.
    encoder.set_macos_option_as_alt(true);
    encoder.encode(event).map_err(error)
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols,
        rows,
        pixel_width: cols * CELL.0,
        pixel_height: rows * CELL.1,
    }
}

fn modifiers(names: &str) -> Result<u16, String> {
    names
        .split('+')
        .filter(|name| !name.is_empty())
        .try_fold(0, |mods, name| {
            Ok(mods
                | match name {
                    "shift" => ffi::GHOSTTY_MODS_SHIFT,
                    "ctrl" => ffi::GHOSTTY_MODS_CTRL,
                    "alt" => ffi::GHOSTTY_MODS_ALT,
                    "super" => ffi::GHOSTTY_MODS_SUPER,
                    _ => return Err(format!("no modifier {name}")),
                } as u16)
        })
}

/// Characters typed with shift on a US keyboard, and the key they are on.
const SHIFTED: [(char, char); 21] = [
    ('!', '1'),
    ('@', '2'),
    ('#', '3'),
    ('$', '4'),
    ('%', '5'),
    ('^', '6'),
    ('&', '7'),
    ('*', '8'),
    ('(', '9'),
    (')', '0'),
    ('_', '-'),
    ('+', '='),
    ('{', '['),
    ('}', ']'),
    ('|', '\\'),
    (':', ';'),
    ('"', '\''),
    ('<', ','),
    ('>', '.'),
    ('?', '/'),
    ('~', '`'),
];

fn key_event(name: &str, action: ffi::GhosttyKeyAction) -> Result<KeyEvent, String> {
    // `+` alone is a key; elsewhere it joins modifiers.
    let (mods, key) = match name.rsplit_once('+') {
        Some((mods, key)) if !key.is_empty() => (mods, key),
        _ => ("", name),
    };
    let mut mods = modifiers(mods)?;
    let mut event = KeyEvent::new().map_err(|error| format!("{error:?}"))?;
    event.set_action(action);
    let mut chars = key.chars();
    if let (Some(typed), None) = (chars.next(), chars.next()) {
        let shifted = SHIFTED.iter().find(|(c, _)| *c == typed);
        let shift = shifted.is_some() || typed.is_ascii_uppercase();
        let base = shifted.map_or(typed.to_ascii_lowercase(), |(_, base)| *base);
        if shift {
            mods |= ffi::GHOSTTY_MODS_SHIFT as u16;
        }
        if mods & ffi::GHOSTTY_MODS_SHIFT as u16 != 0 {
            event.set_consumed_mods(ffi::GHOSTTY_MODS_SHIFT as u16);
        }
        let text = if mods & ffi::GHOSTTY_MODS_SHIFT as u16 != 0 {
            typed.to_ascii_uppercase()
        } else {
            typed
        };
        event.set_key(character_key(base));
        event.set_utf8(&text.to_string());
        event.set_unshifted_codepoint(base.into());
    } else {
        event.set_key(named_key(key).ok_or_else(|| format!("no key {key}"))?);
        if key == "space" {
            event.set_utf8(" ");
            event.set_unshifted_codepoint(' '.into());
        }
    }
    event.set_mods(mods);
    Ok(event)
}

fn character_key(base: char) -> ffi::GhosttyKey {
    match base {
        'a'..='z' => ffi::GhosttyKey_GHOSTTY_KEY_A + (base as u8 - b'a') as ffi::GhosttyKey,
        '0'..='9' => ffi::GhosttyKey_GHOSTTY_KEY_DIGIT_0 + (base as u8 - b'0') as ffi::GhosttyKey,
        ' ' => ffi::GhosttyKey_GHOSTTY_KEY_SPACE,
        '`' => ffi::GhosttyKey_GHOSTTY_KEY_BACKQUOTE,
        '\\' => ffi::GhosttyKey_GHOSTTY_KEY_BACKSLASH,
        '[' => ffi::GhosttyKey_GHOSTTY_KEY_BRACKET_LEFT,
        ']' => ffi::GhosttyKey_GHOSTTY_KEY_BRACKET_RIGHT,
        ',' => ffi::GhosttyKey_GHOSTTY_KEY_COMMA,
        '=' => ffi::GhosttyKey_GHOSTTY_KEY_EQUAL,
        '-' => ffi::GhosttyKey_GHOSTTY_KEY_MINUS,
        '.' => ffi::GhosttyKey_GHOSTTY_KEY_PERIOD,
        '\'' => ffi::GhosttyKey_GHOSTTY_KEY_QUOTE,
        ';' => ffi::GhosttyKey_GHOSTTY_KEY_SEMICOLON,
        '/' => ffi::GhosttyKey_GHOSTTY_KEY_SLASH,
        _ => ffi::GhosttyKey_GHOSTTY_KEY_UNIDENTIFIED,
    }
}

fn named_key(name: &str) -> Option<ffi::GhosttyKey> {
    Some(match name {
        "space" => ffi::GhosttyKey_GHOSTTY_KEY_SPACE,
        "enter" => ffi::GhosttyKey_GHOSTTY_KEY_ENTER,
        "tab" => ffi::GhosttyKey_GHOSTTY_KEY_TAB,
        "esc" => ffi::GhosttyKey_GHOSTTY_KEY_ESCAPE,
        "backspace" => ffi::GhosttyKey_GHOSTTY_KEY_BACKSPACE,
        "delete" => ffi::GhosttyKey_GHOSTTY_KEY_DELETE,
        "insert" => ffi::GhosttyKey_GHOSTTY_KEY_INSERT,
        "home" => ffi::GhosttyKey_GHOSTTY_KEY_HOME,
        "end" => ffi::GhosttyKey_GHOSTTY_KEY_END,
        "pageup" => ffi::GhosttyKey_GHOSTTY_KEY_PAGE_UP,
        "pagedown" => ffi::GhosttyKey_GHOSTTY_KEY_PAGE_DOWN,
        "up" => ffi::GhosttyKey_GHOSTTY_KEY_ARROW_UP,
        "down" => ffi::GhosttyKey_GHOSTTY_KEY_ARROW_DOWN,
        "left" => ffi::GhosttyKey_GHOSTTY_KEY_ARROW_LEFT,
        "right" => ffi::GhosttyKey_GHOSTTY_KEY_ARROW_RIGHT,
        _ => {
            let number: ffi::GhosttyKey = name.strip_prefix('f')?.parse().ok()?;
            (1..=12)
                .contains(&number)
                .then(|| ffi::GhosttyKey_GHOSTTY_KEY_F1 + number - 1)?
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy(name: &str) -> Vec<u8> {
        let event = key_event(name, ffi::GhosttyKeyAction_GHOSTTY_KEY_ACTION_PRESS).unwrap();
        encode_key(&Terminal::new(10, 2, 0).unwrap(), &event).unwrap()
    }

    #[test]
    fn keys_are_what_a_plain_terminal_sends() {
        for (name, bytes) in [
            ("a", "a"),
            ("A", "A"),
            ("|", "|"),
            ("+", "+"),
            ("space", " "),
            ("ctrl+q", "\x11"),
            ("alt+h", "\x1bh"),
            ("up", "\x1b[A"),
            ("shift+left", "\x1b[1;2D"),
            ("f10", "\x1b[21~"),
            ("enter", "\r"),
            ("esc", "\x1b"),
        ] {
            assert_eq!(legacy(name), bytes.as_bytes(), "{name}");
        }
        assert!(key_event("f13", 1).is_err() && key_event("hyper+a", 1).is_err());
    }
}
