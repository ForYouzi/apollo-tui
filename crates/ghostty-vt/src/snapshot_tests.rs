use super::*;

const SCROLLBACK: usize = 1024 * 1024;

fn decode(terminal: &Terminal) -> Terminal {
    Terminal::from_snapshot(&terminal.snapshot().unwrap(), SCROLLBACK).unwrap()
}

/// Everything a program can see of a terminal, and everything Apollo draws.
fn assert_same(decoded: &mut Terminal, original: &mut Terminal) {
    assert_eq!(decoded.cols(), original.cols());
    assert_eq!(decoded.rows(), original.rows());
    assert_eq!(decoded.active_screen(), original.active_screen());
    assert_eq!(decoded.scrollbar(), original.scrollbar());
    assert_eq!(decoded.screen_text_rows(), original.screen_text_rows());

    let end = (
        original.cols().unwrap() - 1,
        original.total_rows().unwrap() as u32 - 1,
    );
    assert_eq!(
        decoded.read_ansi_screen((0, 0), end, false, false),
        original.read_ansi_screen((0, 0), end, false, false)
    );
    for y in 0..original.rows().unwrap().into() {
        for x in 0..original.cols().unwrap() {
            assert_eq!(
                decoded.viewport_hyperlink_uri(x, y),
                original.viewport_hyperlink_uri(x, y),
                "{x},{y}"
            );
        }
    }

    for mode in [1, 7, 25, 1000, 1003, 1004, 1006, 1049, 2004, 2026, 2027] {
        assert_eq!(decoded.mode_get(mode), original.mode_get(mode), "{mode}");
    }
    assert_eq!(
        decoded.mouse_tracking_enabled(),
        original.mouse_tracking_enabled()
    );
    assert_eq!(
        decoded.modify_other_keys_enabled(),
        original.modify_other_keys_enabled()
    );
    assert_eq!(
        decoded.kitty_keyboard_flags(),
        original.kitty_keyboard_flags()
    );

    let mut states = [RenderState::new().unwrap(), RenderState::new().unwrap()];
    states[0].update(decoded).unwrap();
    states[1].update(original).unwrap();
    assert_eq!(states[0].cursor(), states[1].cursor());
    assert_eq!(states[0].colors(), states[1].colors());

    // The rest: tab stops, margins, saved cursors, charsets, title, folder.
    assert!(decoded.snapshot() == original.snapshot());
}

#[test]
fn codec_names_the_version_and_the_commit_core_builds() {
    assert_eq!(
        snapshot_codec(),
        "1-1e5cdb865807abc990181efb8ebfa9122955cce2"
    );
}

#[test]
fn decoded_terminal_reads_the_same() {
    let mut original = Terminal::new(40, 6, SCROLLBACK).unwrap();
    for line in 0..300 {
        original.write(
            format!(
                "\x1b[1;3{}mline {line}\x1b[0m \x1b[48;5;{line}mcolor\x1b[0m \x1b[4:3;38;2;1;2;{}mrgb\x1b[0m \
                 \x1b]8;id={line};https://example.com/{line}\x1b\\link\x1b]8;;\x1b\\ 界 e\u{301} \u{270d}\u{fe0f} {}\r\n",
                line % 8,
                line % 256,
                "wrapped ".repeat(line % 9),
            )
            .as_bytes(),
        );
    }
    // Title, folder, colors, tab stop, margins, saved cursor, modes, keyboard.
    original.write(
        b"\x1b]2;title\x07\x1b]7;file:///tmp\x07\x1b]4;1;#102030\x07\x1b]10;#405060\x07\x1b]12;#708090\x07\
          \x1b[5G\x1bH\x1b[2;5r\x1b[3;7H\x1b7\x1b(0\x1b[?1h\x1b[?2004h\x1b[?1004h\x1b[?1003h\x1b[?1006h\
          \x1b[>4;2m\x1b[>1u\x1b[>5u\x1b[>15u",
    );
    let mut decoded = decode(&original);
    assert_same(&mut decoded, &mut original);

    original.write(
        b"\x1b[?1049h\x1b[2J\x1b[H\x1b[7meditor\x1b[0m \x1b]8;;https://alt.example\x07alt\x1b]8;;\x07\
          \x1b[>3u\x1b[>9u\x1b[4;9H\x1b[5 q\x1b[?25l",
    );
    let mut decoded = decode(&original);
    assert_eq!(decoded.active_screen(), Ok(ActiveScreen::Alternate));
    assert_same(&mut decoded, &mut original);

    // The keyboard modes below the current one, of both screens.
    for (bytes, flags) in [
        (&b""[..], 9),
        (b"\x1b[<u", 3),
        (b"\x1b[<u", 0),
        (b"\x1b[?1049l", 15),
        (b"\x1b[<u", 5),
        (b"\x1b[<u", 1),
        (b"\x1b[<u", 0),
    ] {
        decoded.write(bytes);
        original.write(bytes);
        assert_eq!(decoded.kitty_keyboard_flags(), Ok(flags));
        assert_same(&mut decoded, &mut original);
    }

    // Both go on the same way.
    for bytes in [
        &b"qqq\ttab\r\n\n\n\n\x1b8restored"[..],
        b"\x1bcafter a reset",
    ] {
        decoded.write(bytes);
        original.write(bytes);
        assert_same(&mut decoded, &mut original);
    }
}

#[test]
fn decoded_terminal_has_our_settings() {
    let mut other = Terminal::new(20, 4, 10 * SCROLLBACK).unwrap();
    let color = |r, g, b| ffi::GhosttyColorRgb { r, g, b };
    let palette = [color(9, 9, 9); 256];
    for (option, value) in [
        (
            ffi::GhosttyTerminalOption_GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND,
            &[color(255, 255, 255)][..],
        ),
        (
            ffi::GhosttyTerminalOption_GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND,
            &[color(40, 44, 52)],
        ),
        (
            ffi::GhosttyTerminalOption_GHOSTTY_TERMINAL_OPT_COLOR_CURSOR,
            &[color(255, 255, 255)],
        ),
        (
            ffi::GhosttyTerminalOption_GHOSTTY_TERMINAL_OPT_COLOR_PALETTE,
            &palette,
        ),
    ] {
        unsafe { ffi::ghostty_terminal_set(other.raw, option, value.as_ptr().cast()) }
            .into_result()
            .unwrap();
    }
    other.write(b"\x1b]4;1;#102030\x07\x1b]12;#708090\x07\x1b[?2027l");

    let mut terminal = decode(&other);
    assert_eq!(terminal.max_scrollback(), SCROLLBACK);
    // The program's colors stay. The other terminal's defaults do not.
    assert_eq!(terminal.effective_foreground_color(), Ok(None));
    assert_eq!(
        terminal.effective_cursor_color(),
        Ok(Some(color(0x70, 0x80, 0x90).into()))
    );
    assert_eq!(terminal.default_palette(), Ok(default_palette()));
    let mut state = RenderState::new().unwrap();
    state.update(&terminal).unwrap();
    let mut colors = default_palette();
    colors[1] = color(0x10, 0x20, 0x30).into();
    assert_eq!(state.colors().unwrap().palette, colors);

    let replies = Arc::new(Mutex::new(Vec::<u8>::new()));
    let sink = replies.clone();
    terminal
        .set_write_pty_callback(move |bytes| sink.lock().unwrap().extend_from_slice(bytes))
        .unwrap();
    let ask = |terminal: &mut Terminal, bytes: &[u8]| {
        terminal.write(bytes);
        String::from_utf8(mem::take(&mut *replies.lock().unwrap())).unwrap()
    };
    assert_eq!(ask(&mut terminal, b"\x1b[18t"), "");
    terminal.resize(20, 4, 8, 16).unwrap();
    assert_eq!(ask(&mut terminal, b"\x1b[18t"), "\x1b[8;4;20t");
    assert_eq!(ask(&mut terminal, b"\x1b[?996n"), "");
    terminal.set_color_scheme(Some(ColorScheme::Dark));
    assert_eq!(ask(&mut terminal, b"\x1b[?996n"), "\x1b[?997;1n");
    assert_eq!(
        ask(&mut terminal, b"\x1bP+q544e\x1b\\"),
        "\x1bP1+r544E=787465726D2D323536636F6C6F72\x1b\\"
    );

    let image = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
    assert_eq!(ask(&mut terminal, image), "");
    terminal.enable_kitty_graphics().unwrap();
    assert_eq!(ask(&mut terminal, image), "\x1b_Gi=31;OK\x1b\\");

    terminal.write(b"\x07\x1b]7;file:///tmp\x07\x1b]52;c;aGk=\x07");
    assert_eq!(terminal.take_bell_count(), 1);
    assert_eq!(terminal.take_pwd_changes(), [b"file:///tmp".to_vec()]);
    assert_eq!(terminal.take_clipboard_writes(), [b"hi".to_vec()]);

    assert_eq!(terminal.mode_get(MODE_GRAPHEME_CLUSTER), Ok(false));
    terminal.write(b"\x1bc");
    assert_eq!(terminal.mode_get(MODE_GRAPHEME_CLUSTER), Ok(true));

    let mut fresh = Terminal::new(20, 4, SCROLLBACK).unwrap();
    for terminal in [&mut terminal, &mut fresh] {
        for line in 0..20_000 {
            terminal.write(format!("{line}\r\n").as_bytes());
        }
    }
    assert_eq!(terminal.scrollback_rows(), fresh.scrollback_rows());
}

#[test]
fn broken_snapshots_are_refused() {
    let mut terminal = Terminal::new(20, 4, SCROLLBACK).unwrap();
    terminal.write(b"text");
    let bytes = terminal.snapshot().unwrap();
    let mut other_version = bytes.clone();
    other_version[8] += 1;
    let mut damaged = bytes.clone();
    damaged[40] ^= 1;
    for bytes in [&bytes[..bytes.len() - 1], &[], &other_version, &damaged] {
        assert!(Terminal::from_snapshot(bytes, SCROLLBACK).is_err());
    }

    terminal.write(b"\x1b[");
    assert!(terminal.snapshot().is_err());
}
