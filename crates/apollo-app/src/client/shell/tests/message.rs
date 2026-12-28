use super::*;
use crate::terminal_theme::RgbColor;

const KINDS: [MessageKind; 9] = [
    MessageKind::Copied,
    MessageKind::NeedsAttention,
    MessageKind::Finished,
    MessageKind::Update,
    MessageKind::Info,
    MessageKind::Warning,
    MessageKind::Error,
    MessageKind::Waiting,
    MessageKind::Off,
];

fn config(caps: bool) -> ClientShellConfig {
    let mut config = ClientShellConfig::from_config(&Config::default());
    config.tab_look.caps = caps.then(|| ["\u{e0ba}".into(), "\u{e0bc}".into()]);
    config
}

/// A buffer full of pane text on a color of its own.
fn panes(width: u16, height: u16) -> Buffer {
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::filled(area, ratatui::buffer::Cell::new("x"));
    buffer.set_style(area, Style::default().bg(Color::Rgb(1, 2, 3)));
    buffer
}

fn row(buffer: &Buffer, rect: Rect, y: u16) -> String {
    (rect.x..rect.right()).map(|x| buffer[(x, y)].symbol()).collect()
}

#[test]
fn a_message_is_a_solid_slanted_block_that_leaves_the_text_beside_it() {
    let config = config(true);
    let mut buffer = panes(40, 6);
    let area = buffer.area;
    let message = Message { kind: MessageKind::Copied, title: "copied", body: "" };
    let rect = message.draw(&mut buffer, area, Place::top_left(0), &config);
    assert_eq!(rect, Rect::new(0, 0, 14, 1));
    assert_eq!(row(&buffer, rect, 0), "\u{e0ba}  \u{f00c} copied  \u{e0bc}");
    let green = config.palette.green;
    for x in rect.x + 1..rect.right() - 1 {
        assert_eq!(buffer[(x, 0)].bg, green);
    }
    for x in [rect.x, rect.right() - 1] {
        let end = &buffer[(x, 0)];
        assert_eq!((end.fg, end.bg), (green, Color::Rgb(1, 2, 3)), "the pane shows beside the end");
    }

    let mut buffer = panes(40, 6);
    let message = Message { kind: MessageKind::Error, title: "offline", body: "timed out" };
    let place = Place { side: Side::Left, bottom: true, offset: 1 };
    let rect = message.draw(&mut buffer, area, place, &config);
    assert_eq!(rect, Rect::new(0, 3, 17, 2));
    assert_eq!(row(&buffer, rect, 3), "x\u{e0ba} \u{f071} offline    \u{e0bc}");
    assert_eq!(row(&buffer, rect, 4), "\u{e0ba}    timed out \u{e0bc} x".replace("\u{e0bc} x", "\u{e0bc}x"));
    assert!(buffer[(5, 3)].modifier.contains(Modifier::BOLD));
    assert!(buffer[(5, 4)].modifier.contains(Modifier::ITALIC));
}

#[test]
fn without_tab_caps_the_ends_are_straight_and_the_marks_are_plain() {
    let config = config(false);
    for kind in KINDS {
        for body in ["", "second"] {
            let mut buffer = panes(40, 4);
            let area = buffer.area;
            let message = Message { kind, title: "title", body };
            let rect = message.draw(&mut buffer, area, Place::top_left(0), &config);
            for y in rect.y..rect.bottom() {
                for x in rect.x..rect.right() {
                    let cell = &buffer[(x, y)];
                    assert_eq!(cell.bg, kind.color(&config.palette));
                    assert!(!cell.symbol().chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c)));
                }
            }
        }
    }
}

#[test]
fn every_kind_is_readable_in_every_theme() {
    let rgb = |color| match color {
        Color::Rgb(r, g, b) => Some(RgbColor { r, g, b }),
        _ => None,
    };
    for &name in crate::config::THEME_NAMES {
        let palette = Palette::from_name(name).unwrap();
        for kind in KINDS {
            let message = Message { kind, title: "", body: "" };
            let (fill, ink, dim) = message.colors(&palette);
            for text in [ink, dim] {
                if let (Some(text), Some(fill)) = (rgb(text), rgb(fill)) {
                    let ratio = text.contrast_ratio(fill);
                    assert!(ratio >= 4.5, "{name} {kind:?}: {ratio:.1}");
                }
            }
        }
    }
}

#[test]
fn messages_stay_inside_every_small_area() {
    let title = "界 a rather long title";
    for caps in [true, false] {
        let config = config(caps);
        for width in 1..=36 {
            for height in 1..=3 {
                for body in ["", "with 界 a second line"] {
                    for side in [Side::Left, Side::Center, Side::Right] {
                        for bottom in [false, true] {
                            let mut buffer = panes(40, 6);
                            let area = Rect::new(2, 1, width, height);
                            let message = Message { kind: MessageKind::Info, title, body };
                            let place = Place { side, bottom, offset: 2 };
                            let rect = message.draw(&mut buffer, area, place, &config);
                            assert_eq!(rect.intersection(area), rect);
                            for (x, y) in (0..6).flat_map(|y| (0..40).map(move |x| (x, y))) {
                                if !rect.contains((x, y).into()) {
                                    assert_eq!(buffer[(x, y)].symbol(), "x", "{width}x{height}");
                                }
                            }
                            if width >= 6 {
                                let text = row(&buffer, rect, rect.y);
                                assert!(text.contains('界') || text.contains('…'), "{text}");
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_banner_fills_one_row_in_the_color_of_its_kind() {
    let config = config(true);
    let mut buffer = panes(30, 5);
    let area = buffer.area;
    let message = Message { kind: MessageKind::Finished, title: "pi done", body: "tab 1" };
    let rect = message.draw_banner(&mut buffer, area, 1, &config);
    assert_eq!(rect, Rect::new(0, 3, 30, 1));
    assert_eq!(row(&buffer, rect, 3).trim_end(), " \u{f058} pi done · tab 1");
    for x in 0..30 {
        assert_eq!(buffer[(x, 3)].bg, config.palette.blue);
    }
    assert_eq!(row(&buffer, rect, 4), "x".repeat(30));
}

#[test]
fn config_warnings_take_one_row_each() {
    let config = config(true);
    let mut buffer = panes(40, 5);
    let area = buffer.area;
    let covered = draw_diagnostics(&mut buffer, area, "first\n\nsecond", &config);
    assert_eq!(covered, [Rect::new(0, 0, 13, 1), Rect::new(0, 1, 14, 1)]);
    assert_eq!(buffer[(6, 0)].bg, config.palette.yellow);
    assert!(row(&buffer, covered[1], 1).contains("second"));
}

#[test]
fn every_event_notice_and_state_has_its_kind() {
    use MessageKind as Kind;
    let events = [
        (SemanticNotificationKind::NeedsAttention, Kind::NeedsAttention),
        (SemanticNotificationKind::Finished, Kind::Finished),
        (SemanticNotificationKind::UpdateInstalled, Kind::Update),
        (SemanticNotificationKind::Custom, Kind::Info),
    ];
    for (event, kind) in events {
        assert_eq!(Kind::of_event(event), kind);
    }
    assert_eq!(Kind::of_notice(ClientEndpointNoticeKind::Rejected), Kind::Error);
    assert_eq!(Kind::of_notice(ClientEndpointNoticeKind::Timeout), Kind::Warning);
    assert_eq!(Kind::of_status(ClientEndpointStatus::Reconnecting), Kind::Waiting);
    assert_eq!(Kind::of_status(ClientEndpointStatus::Attention), Kind::Error);
}

#[test]
fn messages_in_one_corner_stack_instead_of_covering_each_other() {
    let area = Rect::new(0, 1, 60, 20);
    let one = Message { kind: MessageKind::Warning, title: "config warning", body: "" };
    let two = Message { kind: MessageKind::Error, title: "offline", body: "timed out" };
    let three = Message { kind: MessageKind::Copied, title: "copied", body: "" };
    for (start, rows) in [
        (Place::top_left(0), [1, 2, 4]),
        (Place { side: Side::Left, bottom: true, offset: 0 }, [20, 18, 17]),
    ] {
        let mut taken = Vec::new();
        for message in [&one, &two, &three] {
            let place = message.beside(area, start, &taken);
            taken.push(message.rect(area, place));
        }
        assert_eq!(taken.iter().map(|rect| rect.y).collect::<Vec<_>>(), rows);
    }
    let right = Place { side: Side::Right, bottom: false, offset: 0 };
    let taken = [one.rect(area, Place::top_left(0))];
    assert_eq!(three.beside(area, right, &taken).offset, 0, "another corner stays free");
}

#[test]
fn messages_start_in_the_top_left_corner_of_the_panes() {
    let config = Config::default();
    assert_eq!(config.ui.toast.apollo.position, crate::config::ToastApolloPosition::TopLeft);
    assert_eq!(config.ui.toast.clipboard.position, crate::config::ToastClipboardPosition::TopLeft);
}

#[test]
fn hidden_caps_give_banners_plain_marks_too() {
    let mut config = config(true);
    config.tab_look.caps = Some([String::new(), String::new()]);
    let mut buffer = panes(30, 3);
    let area = buffer.area;
    let message = Message { kind: MessageKind::Finished, title: "done", body: "" };
    let rect = message.draw_banner(&mut buffer, area, 0, &config);
    assert!(row(&buffer, rect, rect.y).starts_with(" ● done"));
}

#[test]
fn a_banner_never_leaves_the_buffer() {
    let config = config(true);
    let message = Message { kind: MessageKind::Error, title: "offline", body: "why" };
    for area in [
        Rect::new(0, 0, 60, 9),
        Rect::new(28, 0, 9, 3),
        Rect::new(40, 9, 5, 5),
        Rect::new(0, 2, 30, 1),
    ] {
        for above in [0, 1, 7, u16::MAX] {
            let mut buffer = panes(30, 3);
            let rect = message.draw_banner(&mut buffer, area, above, &config);
            let inside = rect.intersection(buffer.area).intersection(area) == rect;
            assert!(rect.is_empty() || inside, "{area:?} {above}: {rect:?}");
        }
    }
}

#[test]
fn a_kind_without_a_known_color_has_straight_ends() {
    let mut config = config(true);
    config.palette.overlay0 = Color::Reset;
    let mut buffer = panes(30, 3);
    let area = buffer.area;
    let message = Message { kind: MessageKind::Off, title: "off", body: "" };
    let rect = message.draw(&mut buffer, area, Place::top_left(0), &config);
    assert_eq!(row(&buffer, rect, 0), "   · off   ");
}

#[test]
fn control_characters_take_the_room_they_are_drawn_with() {
    let config = config(true);
    let message = Message { kind: MessageKind::Info, title: "a\tb\tc", body: "x\ty" };
    let mut buffer = panes(40, 3);
    let area = buffer.area;
    let rect = message.draw(&mut buffer, area, Place::top_left(0), &config);
    assert!(row(&buffer, rect, 0).contains("a b c") && row(&buffer, rect, 1).contains("x y"));
    let mut buffer = panes(40, 3);
    let rect = message.draw_banner(&mut buffer, area, 0, &config);
    assert!(row(&buffer, rect, rect.y).contains("a b c · x y"));
}
