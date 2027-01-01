use super::*;
use crate::client::shell::machine_box::{BoxHit, MachineBox, Shown, Stage, LAUNCHES};
use crate::client::shell::machine_form::{Form, HOST, LABELS, NAME, PORT, USER};
use crate::client::shell::machine_list::ListRow;
use crate::client::shell::start_agent::{Programs, StartAgent, StartHit};
use crate::detect::Agent;
use crate::protocol::CursorState;
use crate::remote::QuestionKind;
use crate::ui::truncate_end;

const WIDTH: u16 = 76;
/// The list keeps one height, so it does not jump while a person types.
const LIST_HEIGHT: u16 = 20;
/// Columns of the form: the field, and the hint beside it when there is room.
const FIELD_AT: u16 = 7;
const FIELD_WIDTH: u16 = 30;
const HINT_WIDTH: u16 = 24;

/// One line of the box. Every text is cut to the width it is given.
#[derive(Default)]
struct Row {
    /// Column, text and style, drawn in this order.
    texts: Vec<(u16, String, Style)>,
    /// Aligned to the right edge.
    right: Option<(String, Style)>,
    /// Columns with their own background.
    fill: Option<(u16, u16)>,
    /// The column of the `▌` that marks the selected row or field.
    mark: Option<u16>,
    cursor: Option<u16>,
    hit: Option<BoxHit>,
    /// More places to click, by their column and width.
    hits: Vec<(u16, u16, BoxHit)>,
}

impl Row {
    fn text(text: impl Into<String>, style: Style) -> Self {
        Self {
            texts: vec![(0, text.into(), style)],
            ..Self::default()
        }
    }

    fn is_gap(&self) -> bool {
        self.texts.is_empty() && self.fill.is_none()
    }
}

struct Looks {
    base: Style,
    bold: Style,
    quiet: Style,
    faint: Style,
    accent: Style,
    red: Style,
    green: Style,
}

impl Looks {
    fn new(p: &Palette) -> Self {
        let base = Style::default().fg(p.text).bg(p.panel_bg);
        Self {
            base,
            bold: base.add_modifier(Modifier::BOLD),
            quiet: base.fg(p.subtext0),
            faint: base.fg(p.overlay0),
            accent: base.fg(p.accent).add_modifier(Modifier::BOLD),
            red: base.fg(p.red),
            green: base.fg(p.green),
        }
    }
}

/// Breaks `text` into lines of at most `width` cells, at spaces where it can.
fn wrap(text: &str, width: u16) -> Vec<String> {
    let width = usize::from(width.max(1));
    let cells = |text: &str| usize::from(display_width(text));
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut rest = line;
        while cells(rest) > width {
            let mut end = 0;
            let mut used = 0;
            for (at, ch) in rest.char_indices() {
                used += cells(ch.encode_utf8(&mut [0; 4]));
                if used > width && at > 0 {
                    break;
                }
                end = at + ch.len_utf8();
            }
            let space = rest[..end].rfind(' ').filter(|&at| at > 0);
            let cut = if rest[end..].starts_with(' ') {
                end
            } else {
                space.unwrap_or(end)
            };
            lines.push(rest[..cut].to_owned());
            rest = rest[cut..].trim_start_matches(' ');
        }
        lines.push(rest.to_owned());
    }
    lines
}

fn list_row(row: &ListRow, name_width: u16, width: u16, selected: bool, looks: &Looks) -> Row {
    let state_width = display_width(&row.state);
    let gap = if state_width > 0 { 2 } else { 0 };
    // The state comes first, then the name; the address gets what is left.
    let room = width.saturating_sub(2 + state_width + gap);
    let address_at = 2 + name_width + 2;
    let address_room = (room + 2).saturating_sub(address_at);
    let addressed = !row.address.is_empty() && address_room >= 8;
    let name_room = if addressed { name_width } else { room };
    let mut texts = vec![
        (0, row.glyph.to_owned(), looks.bold.fg(row.color)),
        (2, truncate_end(&row.name, usize::from(name_room)), looks.bold),
    ];
    if addressed {
        let address = truncate_end(&row.address, usize::from(address_room));
        texts.push((address_at, address, looks.quiet));
    }
    // A colored state is hard to read on the selection's background.
    let state = if selected {
        looks.bold
    } else {
        looks.base.fg(row.color)
    };
    Row {
        texts,
        right: Some((row.state.clone(), state)),
        fill: selected.then_some((0, width)),
        mark: selected.then_some(0),
        hit: Some(BoxHit::Row(row.choice.clone())),
        ..Row::default()
    }
}

/// The rows of the list and the line of the selected one.
fn list_rows(view: &MachineBox, shown: &Shown, width: u16, looks: &Looks) -> (Vec<Row>, usize) {
    use crate::client::shell::machine_list::Choice;
    let mut rows = Vec::new();
    let mut selected = 0;
    let section = |row: &ListRow| match row.choice {
        Choice::Saved(_) => "SAVED",
        Choice::Host(_) => "FROM YOUR SSH FILES",
        _ => "",
    };
    // Addresses line up behind the longest name, unless that is very long.
    let name_width = shown
        .rows
        .iter()
        .filter(|row| !row.address.is_empty())
        .map(|row| display_width(&row.name))
        .max()
        .unwrap_or_default()
        .min(width * 2 / 5);
    let mut last = "";
    for (index, row) in shown.rows.iter().enumerate() {
        let title = section(row);
        if title != last {
            if !rows.is_empty() {
                rows.push(Row::default());
            }
            if !title.is_empty() {
                rows.push(Row::text(title, looks.faint.add_modifier(Modifier::BOLD)));
            }
            last = title;
        }
        if index == shown.selected {
            selected = rows.len();
        }
        rows.push(list_row(row, name_width, width, index == shown.selected, looks));
    }
    if view.query.is_empty() && shown.rows.len() <= 1 {
        rows.push(Row::default());
        for line in wrap("Your machines will be listed here. Apollo connects with your own ssh.", width) {
            rows.push(Row::text(line, looks.quiet));
        }
    }
    (rows, selected)
}

/// The rows of the form and the line of the active field.
fn form_rows(form: &Form, shown: &Shown, width: u16, looks: &Looks) -> (Vec<Row>, usize) {
    let mistake = shown
        .filled
        .as_ref()
        .and_then(|checked| form.shown_mistake(checked));
    let filled = shown.filled.as_ref().and_then(|checked| checked.as_ref().ok());
    let beside = width >= FIELD_AT + FIELD_WIDTH + 2 + HINT_WIDTH;
    let field_width = if beside {
        FIELD_WIDTH
    } else {
        width.saturating_sub(FIELD_AT)
    };
    let defaults = form.defaults();
    let host = filled.map_or_else(
        || form.fields[HOST].trim().to_owned(),
        |filled| filled.address.host.clone(),
    );
    let mut rows = Vec::new();
    let mut active = 0;
    for (index, label) in LABELS.iter().enumerate() {
        let editor = &form.fields[index];
        let on = form.on == index;
        let empty = match index {
            USER => defaults.map(|defaults| defaults.user.clone()),
            PORT => Some(defaults.map_or(22, |defaults| defaults.port).to_string()),
            NAME if form.edited.is_none() => Some(host.clone()),
            _ => None,
        };
        let empty = empty.filter(|_| editor.is_empty());
        let hint = match index {
            _ if mistake.is_some_and(|(field, _)| field == index) => {
                let reason = mistake.map_or("", |(_, reason)| reason);
                Some((reason.to_owned(), looks.red))
            }
            HOST if editor.is_empty() => {
                Some(("or paste an ssh command".to_owned(), looks.faint))
            }
            USER => Some(match defaults {
                Some(defaults) if editor.trim().is_empty() || editor.trim() == defaults.user => {
                    ("from your SSH settings".to_owned(), looks.faint)
                }
                Some(defaults) => (format!("SSH would use {}", defaults.user), looks.faint),
                None => ("empty: SSH decides".to_owned(), looks.faint),
            }),
            NAME => Some(("shown in the sidebar".to_owned(), looks.faint)),
            _ => None,
        };
        let style = if on { looks.bold } else { looks.base };
        let (text, cursor) = editor.viewport(field_width.saturating_sub(2));
        let mut texts = vec![(0, (*label).to_owned(), if on { looks.bold } else { looks.quiet })];
        texts.push(match empty {
            // Readable on the active field's background too.
            Some(empty) => {
                let style = if on { looks.quiet } else { looks.faint };
                let empty = truncate_end(&empty, usize::from(field_width.saturating_sub(2)));
                (FIELD_AT + 1, empty, style.add_modifier(Modifier::ITALIC))
            }
            None => (FIELD_AT + 1, text.to_owned(), style),
        });
        if beside {
            if let Some((hint, style)) = &hint {
                let at = FIELD_AT + field_width + 2;
                let hint = truncate_end(hint, usize::from(width - at));
                texts.push((at, hint, *style));
            }
        }
        if on {
            active = rows.len();
        }
        rows.push(Row {
            texts,
            fill: on.then_some((FIELD_AT, field_width)),
            mark: on.then_some(FIELD_AT),
            cursor: on.then_some(FIELD_AT + 1 + cursor),
            hit: Some(BoxHit::Field(index)),
            ..Row::default()
        });
        if let (false, true, Some((hint, style))) = (beside, on, hint) {
            for line in wrap(&hint, field_width.saturating_sub(1)) {
                let texts = vec![(FIELD_AT + 1, line, style)];
                rows.push(Row {
                    texts,
                    ..Row::default()
                });
            }
        }
    }
    let Some(filled) = filled else {
        // The same height, so the box does not jump while a field is wrong.
        rows.extend([Row::default(), Row::text(" ", looks.base)]);
        return (rows, active);
    };
    let address = &filled.address;
    let user = address.user.as_ref().map(|user| format!("{user}@"));
    let port = address.port.map(|port| format!("-p {port} "));
    let command = format!(
        "ssh {}{}{}",
        port.unwrap_or_default(),
        user.unwrap_or_default(),
        address.host
    );
    rows.push(Row::default());
    let room = usize::from(width.saturating_sub(2));
    rows.push(Row {
        texts: vec![
            (0, "$".into(), looks.faint),
            (2, truncate_end(&command, room), looks.base.fg(looks.green.fg.unwrap_or_default())),
        ],
        ..Row::default()
    });
    if let Some(edited) = form.edited.as_ref().filter(|_| form.moves(filled)) {
        let note = format!("{} stays as it is until this works.", edited.label);
        for line in wrap(&note, width) {
            rows.push(Row::text(line, looks.quiet));
        }
    }
    (rows, active)
}

fn step_rows(view: &MachineBox, width: u16, looks: &Looks) -> Vec<Row> {
    let Some(progress) = &view.progress else {
        return Vec::new();
    };
    let failed = matches!(view.stage, Stage::Failed { .. });
    let done = matches!(view.stage, Stage::Ready { .. });
    let running = matches!(view.stage, Stage::Working(_) | Stage::Connecting(_));
    let row = |(step, text): (_, String)| {
        let (glyph, mark, style) = if done || step < progress.at {
            ("✓", looks.green, looks.quiet)
        } else if step > progress.at {
            ("·", looks.faint, looks.faint)
        } else if failed {
            ("✗", looks.red, looks.bold)
        } else {
            ("›", looks.accent, looks.bold)
        };
        let dots = if running && step == progress.at { "…" } else { "" };
        let text = truncate_end(&format!("{text}{dots}"), usize::from(width.saturating_sub(2)));
        Row {
            texts: vec![(0, glyph.into(), mark), (2, text, style)],
            ..Row::default()
        }
    };
    progress.steps().into_iter().map(row).collect()
}

/// The rows of every other screen and the line that must stay visible.
fn setup_rows(view: &MachineBox, width: u16, looks: &Looks) -> (Vec<Row>, usize) {
    let mut rows = match view.stage {
        Stage::Ready { .. } => Vec::new(),
        _ => step_rows(view, width, looks),
    };
    if !rows.is_empty() {
        rows.push(Row::default());
    }
    let mut say = |text: &str, style: Style| {
        rows.extend(wrap(text, width).into_iter().map(|line| Row::text(line, style)));
    };
    match &view.stage {
        Stage::Working(text) => say(text, looks.accent),
        Stage::Connecting(_) if view.progress.is_none() => say("Connecting…", looks.accent),
        Stage::Question {
            kind, text, again, ..
        } => {
            if *kind == QuestionKind::Trust {
                say("You have not connected to this machine before.", looks.bold);
                // The keys ask the question instead of `(yes/no/[fingerprint])?`.
                let shown = text.lines().filter(|line| !line.contains("(yes/no"));
                say(&shown.collect::<Vec<_>>().join("\n"), looks.base);
            } else {
                say(text, looks.base);
            }
            if *again {
                say("That was not right. Try again.", looks.red);
            }
        }
        Stage::Missing { command, .. } => {
            say("Apollo is not installed there yet. This runs on that machine:", looks.base);
            say(command, looks.bold);
        }
        Stage::Ready { .. } => say("Start something there:", looks.quiet),
        Stage::ConfirmRemove(_) => {
            say("It leaves the list. Its agents keep running there.", looks.base);
        }
        Stage::ConfirmUpdate(_) => {
            say("Programs go on; connections drop for a moment.", looks.base);
        }
        Stage::Failed { message, hint } => {
            say(message, looks.red);
            if let Some(hint) = hint {
                say(hint, looks.base);
            }
        }
        Stage::List | Stage::Form | Stage::Connecting(_) => {}
    }
    if let (true, Stage::Question { answer, .. }) = (view.takes_secret(), &view.stage) {
        let mask = answer.chars().min(usize::from(width.saturating_sub(2)));
        rows.push(Row {
            texts: vec![(1, "•".repeat(mask), looks.base)],
            fill: Some((0, width)),
            cursor: Some(1 + mask as u16),
            ..Row::default()
        });
    }
    let mut focus = rows.len().saturating_sub(1);
    if let Stage::Ready { selected, .. } = view.stage {
        focus = rows.len() + selected;
        rows.extend(LAUNCHES.iter().enumerate().map(|(index, agent)| Row {
            texts: vec![(2, agent.map_or("Just a terminal", Agent::name).to_owned(), looks.bold)],
            fill: (index == selected).then_some((0, width)),
            mark: (index == selected).then_some(0),
            hit: Some(BoxHit::Launch(index)),
            ..Row::default()
        }));
    }
    while rows.last().is_some_and(Row::is_gap) {
        rows.pop();
    }
    (rows, focus)
}

/// The space beside the text of a box, and how wide the text is.
fn columns(b: &Buffer) -> (u16, u16) {
    // Two cells between frame and text, for the selection bar; fewer when narrow.
    let outer = WIDTH.min(b.area.width.saturating_sub(4));
    let pad = if outer >= 48 { 2 } else { 1 };
    (pad, outer.saturating_sub(2 + 2 * pad).max(1))
}

/// The line in which a person types what to look for.
fn search_row(query: &TextEditor, hint: &str, width: u16, looks: &Looks) -> Row {
    let (text, cursor) = query.viewport(width.saturating_sub(2));
    let mut texts = vec![(0, "›".to_owned(), looks.accent)];
    texts.push(if query.is_empty() {
        (2, hint.to_owned(), looks.faint)
    } else {
        (2, text.to_owned(), looks.base)
    });
    Row {
        texts,
        cursor: Some(2 + cursor),
        ..Row::default()
    }
}

/// The column of the folder in its question.
const FOLDER_AT: u16 = 8;

/// The machines where it can start, with the chosen one marked.
fn machines_row(machines: &[(String, bool)], width: u16, looks: &Looks, p: &Palette) -> Row {
    let mut row = Row::text("on", looks.quiet);
    let chosen = machines.iter().position(|(_, on)| *on).unwrap_or(0);
    let cells = |at: usize| display_width(&machines[at].0) + 3;
    // The chosen one always shows.
    let mut first = 0;
    while first < chosen && 3 + (first..=chosen).map(cells).sum::<u16>() > width {
        first += 1;
    }
    let mut x = 3;
    for (at, (name, on)) in machines.iter().enumerate().skip(first) {
        if x + cells(at) > width + 1 {
            break;
        }
        let style = match on {
            true => looks.bold.fg(p.accent_foreground()).bg(p.accent),
            false => looks.bold,
        };
        row.texts.push((x, format!(" {name} "), style));
        row.hits.push((x, cells(at) - 1, BoxHit::Start(StartHit::Machine(at))));
        x += cells(at);
    }
    let hint = "← → other machine";
    if x + 1 + display_width(hint) <= width {
        row.right = Some((hint.into(), looks.faint));
    }
    row
}

/// Draws the list of the agents that can be started.
pub(super) fn render_start_agent(
    b: &mut Buffer,
    view: &StartAgent,
    (programs, machines): (Programs, &[(String, bool)]),
    p: &Palette,
) -> Option<OverlayRender> {
    let looks = Looks::new(p);
    let (_, width) = columns(b);
    if let Some(folder) = &view.folder {
        let title = truncate_end(&folder.title, usize::from(width));
        let (text, cursor) = folder.text.viewport(width.saturating_sub(FOLDER_AT + 1));
        let input = Row {
            texts: vec![(0, "Folder".into(), looks.quiet), (FOLDER_AT, text.to_owned(), looks.base)],
            fill: Some((FOLDER_AT, width.saturating_sub(FOLDER_AT))),
            cursor: Some(FOLDER_AT + cursor),
            ..Row::default()
        };
        let mut body = vec![input];
        let (note, style) = match &folder.error {
            Some(error) => (error, looks.red),
            None => (&folder.note, looks.quiet),
        };
        body.extend(wrap(note, width).into_iter().map(|line| Row::text(line, style)));
        let keys = vec![
            (BoxHit::Start(StartHit::NewTab), "↵", "start"),
            (BoxHit::Start(StartHit::Close), "esc", "cancel"),
        ];
        let head = vec![Row::text(title, looks.bold)];
        return draw_box(b, BoxText { head, body, focus: 0, is_list: false, keys }, &looks, p);
    }
    let title = truncate_end("Start an agent", usize::from(width));
    let mut head = vec![Row::text(title, looks.bold)];
    if machines.len() > 1 {
        head.push(machines_row(machines, width, &looks, p));
    }
    head.push(search_row(&view.query, "search", width, &looks));
    let mut body = Vec::new();
    let mut focus = 0;
    let mut keys = vec![(BoxHit::Start(StartHit::Close), "esc", "close")];
    match programs {
        Programs::Asked => body.push(Row::text("Looking for the agents on this machine…", looks.quiet)),
        Programs::Unknown => {
            let text = "The shell of this machine did not say which agents it finds.";
            body.extend(wrap(text, width).into_iter().map(|line| Row::text(line, looks.quiet)));
        }
        Programs::Known { rows, selected, installed } => {
            if view.query.is_empty() {
                head[0].right = Some((format!("{installed} installed"), looks.faint));
            }
            let names = rows.iter().map(|row| display_width(row.name)).max().unwrap_or_default();
            let mut there = None;
            for (index, row) in rows.iter().enumerate() {
                if there != Some(row.installed) {
                    if there.is_some() {
                        body.push(Row::default());
                    }
                    let title = if row.installed { "INSTALLED" } else { "NOT INSTALLED" };
                    body.push(Row::text(title, looks.faint.add_modifier(Modifier::BOLD)));
                    there = Some(row.installed);
                }
                let on = selected == Some(index);
                if on {
                    focus = body.len();
                }
                let (icon, name, command) = if row.installed {
                    let icon = row.color.map_or(looks.bold, |color| looks.bold.fg(color));
                    (icon, looks.bold, looks.quiet)
                } else {
                    (looks.faint, looks.faint, looks.faint)
                };
                body.push(Row {
                    texts: vec![
                        (0, row.icon.clone(), icon),
                        (2, row.name.to_owned(), name),
                        (2 + names + 2, row.command.to_owned(), command),
                    ],
                    fill: on.then_some((0, width)),
                    mark: on.then_some(0),
                    hit: Some(BoxHit::Start(StartHit::Agent(row.agent))),
                    ..Row::default()
                });
            }
            if rows.is_empty() {
                body.push(Row::text("No agent has this name.", looks.quiet));
            }
            if selected.is_some() {
                let (tab, workspace) = if width >= 48 {
                    ("start in a new tab", "in a new workspace")
                } else {
                    ("new tab", "new workspace")
                };
                keys.insert(0, (BoxHit::Start(StartHit::NewTab), "↵", tab));
                keys.insert(1, (BoxHit::Start(StartHit::NewWorkspace), "^W", workspace));
            }
        }
    }
    draw_box(b, BoxText { head, body, focus, is_list: true, keys }, &looks, p)
}

/// Draws the box. Whatever SSH or a server says, nothing leaves the frame.
pub(super) fn render_machine_box(
    b: &mut Buffer,
    view: &MachineBox,
    shown: &Shown,
    p: &Palette,
) -> Option<OverlayRender> {
    let looks = Looks::new(p);
    let (_, width) = columns(b);
    let title = truncate_end(&view.title(), usize::from(width));
    let mut head = vec![Row::text(title, looks.bold)];
    let (body, focus) = match (&view.stage, &view.form) {
        (Stage::List, _) => {
            let saved = shown
                .rows
                .iter()
                .filter(|row| matches!(row.choice, crate::client::shell::machine_list::Choice::Saved(_)))
                .count();
            if saved > 0 && view.query.is_empty() {
                head[0].right = Some((format!("{saved} saved"), looks.faint));
            }
            head.push(search_row(&view.query, "search, or type you@host", width, &looks));
            list_rows(view, shown, width, &looks)
        }
        (Stage::Form, Some(form)) => form_rows(form, shown, width, &looks),
        _ => setup_rows(view, width, &looks),
    };
    let keys = view.keys(shown);
    let keys = keys.into_iter().map(|(key, name, label)| (BoxHit::Key(key), name, label));
    let is_list = matches!(view.stage, Stage::List);
    draw_box(b, BoxText { head, body, focus, is_list, keys: keys.collect() }, &looks, p)
}

/// Every line of a box, before it is cut to its height.
struct BoxText {
    head: Vec<Row>,
    body: Vec<Row>,
    /// The line of `body` that must stay visible.
    focus: usize,
    /// A list keeps one height, and its gaps.
    is_list: bool,
    keys: Vec<(BoxHit, &'static str, &'static str)>,
}

fn draw_box(b: &mut Buffer, text: BoxText, looks: &Looks, p: &Palette) -> Option<OverlayRender> {
    let BoxText { head, mut body, mut focus, is_list, keys } = text;
    let height = if is_list {
        LIST_HEIGHT
    } else {
        // The frame, a gap above and below the text, and the keys.
        u16::try_from(head.len() + body.len() + 5).unwrap_or(u16::MAX)
    };
    let (pad, width) = columns(b);
    let area = popup(b.area, WIDTH, height)?;
    let inner = panel(b, area, p.accent, p.panel_bg)?;
    let content = Rect::new(
        inner.x + pad.min(inner.width),
        inner.y,
        width.min(inner.width.saturating_sub(2 * pad)),
        inner.height,
    );
    let mut rendered = OverlayRender {
        area,
        ..OverlayRender::default()
    };
    let available = usize::from(inner.height).saturating_sub(head.len() + 1);
    // In a small window the empty lines go first.
    let gaps = body.len() + 2 <= available || available >= 8;
    let room = available - if gaps { 2 } else { 0 };
    if body.len() > room && !(gaps && is_list) {
        let before = body[..focus.min(body.len())].iter().filter(|row| row.is_gap()).count();
        focus -= before;
        body.retain(|row| !row.is_gap());
    }
    let start = focus
        .saturating_sub(room.saturating_sub(1) / 2)
        .min(body.len().saturating_sub(room));
    let hidden = |rows: &[Row]| rows.iter().filter(|row| row.hit.is_some()).count();
    let above = hidden(&body[..start]);
    let below = hidden(&body[(start + room).min(body.len())..]);

    let mut y = content.y;
    let mut draw = |b: &mut Buffer, row: Row, y: u16| {
        draw_row(b, row, Rect::new(content.x, y, content.width, 1), looks, p, &mut rendered);
    };
    for row in head {
        draw(b, row, y);
        y += 1;
    }
    let more = |count: usize, arrow: &str| Row {
        right: (count > 0).then(|| (format!("{arrow} {count} more"), looks.faint)),
        ..Row::default()
    };
    if gaps {
        draw(b, more(above, "↑"), y);
        y += 1;
    }
    for row in body.into_iter().skip(start).take(room) {
        draw(b, row, y);
        y += 1;
    }
    let bottom = inner.bottom().saturating_sub(1);
    if gaps {
        draw(b, more(below, "↓"), bottom.saturating_sub(1));
    }
    draw_keys(b, keys, Rect::new(content.x, bottom, content.width, 1), looks, &mut rendered);
    Some(rendered)
}

fn draw_row(
    b: &mut Buffer,
    row: Row,
    area: Rect,
    looks: &Looks,
    p: &Palette,
    rendered: &mut OverlayRender,
) {
    let area = area.intersection(b.area);
    if area.is_empty() {
        return;
    }
    let column = |at: u16| area.x + at.min(area.width);
    let fill = row.fill.map(|(at, width)| {
        let x = column(at);
        Rect::new(x, area.y, width.min(area.right() - x), 1)
    });
    if let Some(fill) = fill {
        b.set_style(fill, looks.base.bg(p.surface0));
    }
    let on_fill = |x: u16, style: Style| match fill {
        Some(fill) if (fill.x..fill.right()).contains(&x) => style.bg(p.surface0),
        _ => style,
    };
    for (at, text, style) in row.texts {
        let x = column(at);
        put_text(b, x, area.y, area.right() - x, &text, on_fill(x, style));
    }
    if let Some((text, style)) = row.right {
        let width = display_width(&text).min(area.width);
        let x = area.right() - width;
        put_text(b, x, area.y, width, &text, on_fill(x, style));
    }
    if let Some(at) = row.mark {
        // Just left of the column, inside the frame.
        put_text(b, column(at) - 1, area.y, 1, "▌", looks.accent);
    }
    if let Some(at) = row.cursor {
        rendered.cursor = Some(CursorState {
            x: column(at).min(area.right() - 1),
            y: area.y,
            visible: true,
            shape: 0,
        });
    }
    for (at, width, hit) in row.hits {
        let x = column(at);
        let rect = Rect::new(x, area.y, width.min(area.right() - x), 1);
        rendered.machine_box.push((rect, hit));
    }
    if let Some(hit) = row.hit {
        rendered.machine_box.push((area, hit));
    }
}

/// The keys at the bottom. The first one and the way back always fit first.
fn draw_keys(
    b: &mut Buffer,
    mut keys: Vec<(BoxHit, &str, &str)>,
    area: Rect,
    looks: &Looks,
    rendered: &mut OverlayRender,
) {
    let width = |key: &str, label: &str| display_width(key) + 1 + display_width(label);
    let mut put = |b: &mut Buffer, x: u16, (hit, key, label): (BoxHit, &str, &str)| {
        let rect = Rect::new(x, area.y, width(key, label), 1).intersection(area);
        let x = put_segment(b, rect.x, rect.y, rect.right(), key, looks.accent);
        put_segment(b, x + 1, rect.y, rect.right(), label, looks.quiet);
        rendered.machine_box.push((rect, hit));
    };
    let mut end = area.right();
    if let Some(back) = keys.pop() {
        let x = area.right().saturating_sub(width(back.1, back.2)).max(area.x);
        put(b, x, back);
        end = x.saturating_sub(2);
    }
    let mut x = area.x;
    for key in keys {
        let next = x + width(key.1, key.2);
        if next > end {
            break;
        }
        put(b, x, key);
        x = next + 3;
    }
}
