use super::message::{Message, MessageKind, Place};
use super::*;

fn message(notice: &ClientVisibleEndpointNotice) -> Message<'_> {
    Message {
        kind: MessageKind::of_notice(notice.key.kind),
        title: &notice.title,
        body: &notice.body,
    }
}

pub(super) fn render_mobile_banner(
    buffer: &mut Buffer,
    area: Rect,
    notice: &ClientVisibleEndpointNotice,
    offset_for_warning: bool,
    config: &ClientShellConfig,
) -> Rect {
    message(notice).draw_banner(buffer, area, u16::from(offset_for_warning), config)
}

pub(super) fn render_lifecycle_banner(
    buffer: &mut Buffer,
    area: Rect,
    label: &str,
    status: ClientEndpointStatus,
    taken: &[Rect],
    config: &ClientShellConfig,
) -> Rect {
    if status == ClientEndpointStatus::Online {
        return Rect::default();
    }
    let (_, state, _) = endpoint_status_presentation(status, &config.palette);
    let title = format!("{label} · {state}");
    let kind = MessageKind::of_status(status);
    let message = Message { kind, title: &title, body: "" };
    let place = message.beside(area, Place::top_left(0), taken);
    message.draw(buffer, area, place, config)
}

pub(super) fn render_notice(
    buffer: &mut Buffer,
    area: Rect,
    notice: &ClientVisibleEndpointNotice,
    taken: &[Rect],
    config: &ClientShellConfig,
) -> Rect {
    let message = message(notice);
    let place = message.beside(area, Place::top_left(0), taken);
    message.draw(buffer, area, place, config)
}
