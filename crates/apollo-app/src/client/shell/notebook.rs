//! The entries of agents and terminals, two lines each and as in the Apollo app: an agent has its
//! name, then its status, where it is and for how long.
use super::*;
use crate::api::schema::AgentStatus;
use super::super::mark::{Mark, away_age, cut_front, status_before, MARK_NAME};

#[derive(Default)]
pub(super) struct Note<'a> {
    pub(super) cli: Option<crate::detect::Agent>,
    pub(super) name: &'a str,
    /// The workspace in front of the name, where no heading says it.
    pub(super) prefix: &'a str,
    /// The workspace of a name that a person gave, for the second line.
    pub(super) place: &'a str,
    /// It says who started a helper, and the time goes before it is cut.
    pub(super) place_first: bool,
    pub(super) status: Option<AgentStatus>,
    pub(super) age: Option<tree_age::Age>,
    /// A terminal without an agent supplies its own status and time.
    pub(super) terminal: Option<&'a tree::TerminalDetail>,
    /// In a list with chips a terminal says all in its second line, as an agent does.
    pub(super) says_below: bool,
    pub(super) mark: Option<Mark>,
    /// Since when its machine is out of reach.
    pub(super) away: Option<Instant>,
}

/// The words of the Apollo app.
pub(in crate::client::shell) fn status_word(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Blocked => "Needs you",
        AgentStatus::Done => "Done",
        AgentStatus::Working => "Working",
        AgentStatus::Idle => "Idle",
        AgentStatus::Unknown => "",
    }
}

/// The line over a pane of a tab with programs of several machines.
#[derive(Default)]
pub(in crate::client::shell) struct PaneHead {
    pub(in crate::client::shell) cli: Option<crate::detect::Agent>,
    pub(in crate::client::shell) name: String,
    pub(in crate::client::shell) status: Option<AgentStatus>,
    /// Of a pane without an agent.
    pub(in crate::client::shell) terminal: Option<tree::TerminalDetail>,
    /// Its machine, when that is another one.
    pub(in crate::client::shell) mark: Option<Mark>,
    pub(in crate::client::shell) is_focused: bool,
    pub(in crate::client::shell) is_away: bool,
}

/// The cells of a name that stay when there is no room for all.
const HEAD_LEAST: u16 = 3;

impl TreeHighlights {
    /// Without a name there is only the color of the line.
    pub(in crate::client::shell) fn draw_pane_head(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        head: &PaneHead,
        config: &ClientShellConfig,
    ) {
        let colors = if head.is_focused { self.active } else { self.strip };
        let row = Style::reset().patch(colors.row);
        for x in rect.left()..rect.right() {
            buffer[(x, rect.y)].reset();
            buffer[(x, rect.y)].set_style(row);
        }
        if head.name.is_empty() {
            return;
        }
        let (y, right) = (rect.y, rect.right());
        let note = Note {
            cli: head.cli,
            terminal: head.terminal.as_ref(),
            away: head.is_away.then(Instant::now),
            ..Note::default()
        };
        let x = note.draw_mark(buffer, ((rect.x + 1).min(right), y, right), colors, config);
        let end = match &head.mark {
            Some(mark) => {
                let room = right.saturating_sub(x + HEAD_LEAST + 1);
                let behind = colors.row.bg.unwrap_or(config.palette.sidebar_bg);
                let at = mark.draw(buffer, (right, y), room, behind, config);
                if at == right { right } else { at - 1 }
            }
            None => right,
        };
        let quiet = colors.row.add_modifier(Modifier::DIM);
        let name = match (head.is_away, head.is_focused) {
            (true, _) => quiet,
            (_, true) => colors.row.add_modifier(Modifier::BOLD),
            _ => colors.row,
        };
        let x = ledger_label(buffer, x, y, end, &head.name, display_width(&head.name), name);
        let status = head.status.unwrap_or(AgentStatus::Unknown);
        let (word, ink) = match &head.terminal {
            Some(terminal) if head.is_away => (away_word(terminal), quiet),
            Some(terminal) if terminal.status() == AgentStatus::Unknown => ("", quiet),
            Some(terminal) => (terminal.text.as_str(), quiet),
            None if head.is_away => (status_before(status), quiet),
            None if status == AgentStatus::Idle => (status_word(status), quiet),
            None => (status_word(status), colors.row.fg(colors.state_ink(status))),
        };
        let cells = display_width(BETWEEN) + display_width(word);
        if !word.is_empty() && end.saturating_sub(x) >= cells {
            let x = put_cells(buffer, x, y, end, BETWEEN, quiet);
            put_cells(buffer, x, y, end, word, ink);
        }
    }
}

/// What a terminal did when its machine was seen last.
fn away_word(terminal: &tree::TerminalDetail) -> &'static str {
    match terminal.status() {
        AgentStatus::Working => "Was running",
        AgentStatus::Idle => "Was idle",
        _ => "Away",
    }
}

/// How many agents a folded heading hides, and the state that matters most.
pub(in crate::client::shell) fn folded_summary(count: usize, status: AgentStatus) -> String {
    match status_word(status) {
        "" => count.to_string(),
        word => format!("{count}·{word}"),
    }
}

const BETWEEN: &str = " · ";
/// The cells that a workspace keeps in front of a name that is too long.
const PREFIX_LEAST: u16 = 4;
/// The cells of the name itself before the workspace gets any.
const NAME_LEAST: u16 = 8;

/// Draws the sign of an agent that another one started, and gives the column of its text.
pub(super) fn draw_below(
    buffer: &mut Buffer,
    (x, y, right): (u16, u16, u16),
    below: u8,
    colors: TreeHighlight,
) -> u16 {
    if below == 0 {
        return x;
    }
    let at = x + 2 * (u16::from(below) - 1);
    let ink = colors.row.add_modifier(Modifier::DIM);
    put_cells(buffer, at, y, right, families::SIGN, ink);
    (at + 2).min(right)
}

impl Note<'_> {
    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        colors: TreeHighlight,
        config: &ClientShellConfig,
        now: Instant,
        deadline: &mut Option<Instant>,
    ) {
        if rect.is_empty() {
            return;
        }
        let next = match self.terminal {
            Some(terminal) if self.says_below => {
                self.draw_terminal_below(buffer, rect, colors, (terminal, now), config)
            }
            Some(terminal) => self.draw_terminal(buffer, rect, colors, (terminal, now), config),
            None => self.draw_agent(buffer, rect, colors, now, config),
        };
        if let Some(next) = next {
            *deadline = Some(deadline.map_or(next, |at| at.min(next)));
        }
    }

    /// Draws the mark in front of a name, and gives the column of the name.
    fn draw_mark(
        &self,
        buffer: &mut Buffer,
        (x, y, end): (u16, u16, u16),
        colors: TreeHighlight,
        config: &ClientShellConfig,
    ) -> u16 {
        let (icon, ink) = if self.terminal.is_some() {
            (config.sidebar_icons.terminal.clone(), config.palette.blue)
        } else {
            let (icon, ink) = cli_icon(self.cli, &config.tab_look);
            (icon, ink.unwrap_or(config.palette.text))
        };
        if icon.is_empty() || tab_look::cell_width(&icon).saturating_add(2) > end.saturating_sub(x) {
            return x;
        }
        // Lightened or darkened only where the row's background needs it.
        let under = colors.row.bg.unwrap_or(config.palette.sidebar_bg);
        let ink = match self.away {
            Some(_) => mix(signal_color(ink, under), under, 0.45),
            None => signal_color(ink, under),
        };
        put_cells(buffer, x, y, end, &icon, colors.row.fg(ink)) + 1
    }

    /// Gives the time when the entry looks different.
    fn draw_agent(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        colors: TreeHighlight,
        now: Instant,
        config: &ClientShellConfig,
    ) -> Option<Instant> {
        let (y, right) = (rect.y, rect.right());
        let quiet = colors.row.add_modifier(Modifier::DIM);
        let start = self.draw_mark(buffer, (rect.x, y, right), colors, config);
        let mut x = start;
        // The workspace gives way first: the name says more.
        let room = right.saturating_sub(x);
        let width = display_width(self.prefix);
        let name = display_width(self.name);
        let least = width.min(PREFIX_LEAST) + display_width(BETWEEN) + name.min(NAME_LEAST);
        if width > 0 && room >= least {
            let taken = name.saturating_add(display_width(BETWEEN));
            let cells = width.min(room.saturating_sub(taken).max(PREFIX_LEAST));
            let end = x.saturating_add(cells).min(right);
            let end = ledger_label(buffer, x, y, end, self.prefix, width, quiet);
            x = put_cells(buffer, end, y, right, BETWEEN, quiet);
        }
        let status = self.status.unwrap_or(AgentStatus::Unknown);
        let mut name = colors.row.add_modifier(Modifier::BOLD);
        if self.away.is_some() {
            name = quiet;
        } else if status == AgentStatus::Idle {
            name = name.fg(colors.rest);
        }
        ledger_label(buffer, x, y, right, self.name, display_width(self.name), name);
        if rect.height < 2 {
            return None;
        }
        let (mut x, y) = (start, rect.y + 1);
        let word = match self.away {
            Some(_) => status_before(status),
            None => status_word(status),
        };
        // Nothing to look at: as quiet as in the app.
        let ink = match status {
            _ if self.away.is_some() => colors.state_ink(AgentStatus::Unknown),
            AgentStatus::Idle => colors.state_ink(AgentStatus::Unknown),
            status => colors.state_ink(status),
        };
        let ink = colors.row.fg(ink);
        ledger_label(buffer, x, y, right, word, display_width(word), ink);
        x = x.saturating_add(display_width(word)).min(right);
        // The time stays whole, and the workspace gets what is left.
        let time = match self.away {
            Some(since) => away_age(since, now),
            None => self.age.map(|age| (age.label(now), age.next(now))),
        };
        let (right, time) = self.draw_mark_at_end(buffer, (x, y, right), colors, time, config);
        // Who started a helper says more than the time.
        let whole = display_width(self.place) + 2 * display_width(BETWEEN);
        let has_room = |label: &str| right.saturating_sub(x) >= whole + display_width(label);
        let time = time.filter(|(label, _)| !self.place_first || has_room(label));
        let between = |first: bool| if first { "" } else { BETWEEN };
        let time_cells = time.as_ref().map_or(0, |(label, _)| {
            display_width(label).saturating_add(display_width(BETWEEN))
        });
        let mut first = word.is_empty();
        let width = display_width(self.place);
        let gap = display_width(between(first));
        let room = right.saturating_sub(x).saturating_sub(time_cells);
        if width > 0 && room >= gap + width.min(PREFIX_LEAST) {
            x = put_cells(buffer, x, y, right, between(first), quiet);
            let end = x + width.min(room - gap);
            (x, first) = (ledger_label(buffer, x, y, end, self.place, width, quiet), false);
        }
        let (label, next) = time?;
        let gap = between(first);
        if right.saturating_sub(x) < display_width(gap) + display_width(&label) {
            return None;
        }
        x = put_cells(buffer, x, y, right, gap, quiet);
        put_cells(buffer, x, y, right, &label, quiet);
        Some(next)
    }

    /// Draws the chip, and gives the column where the text ends and the time, if that still fits.
    /// The status stays whole. The chip is next, then the time.
    fn draw_mark_at_end(
        &self,
        buffer: &mut Buffer,
        (x, y, right): (u16, u16, u16),
        colors: TreeHighlight,
        time: Option<(String, Instant)>,
        config: &ClientShellConfig,
    ) -> (u16, Option<(String, Instant)>) {
        let Some(mark) = &self.mark else {
            return (right, time);
        };
        let room = right.saturating_sub(x).saturating_sub(1);
        let between = display_width(BETWEEN);
        let time_cells = time.as_ref().map_or(0, |(label, _)| display_width(label) + between);
        let beside = room.saturating_sub(time_cells);
        let short = display_width(&cut_front(&mark.name, MARK_NAME)) + 2;
        let (room, time) = match beside >= short {
            true => (beside, time),
            false => (room, None),
        };
        let behind = colors.row.bg.unwrap_or(config.palette.sidebar_bg);
        let at = mark.draw(buffer, (right, y), room, behind, config);
        match at == right {
            true => (right, time),
            false => (at.saturating_sub(1).max(x), time),
        }
    }

    /// A terminal where its second line says everything, and the first one has only its name.
    fn draw_terminal_below(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        colors: TreeHighlight,
        (terminal, now): (&tree::TerminalDetail, Instant),
        config: &ClientShellConfig,
    ) -> Option<Instant> {
        let right = rect.right();
        let quiet = colors.row.add_modifier(Modifier::DIM);
        let x = self.draw_mark(buffer, (rect.x, rect.y, right), colors, config);
        let name = match self.away {
            Some(_) => quiet,
            None => colors.row.add_modifier(Modifier::BOLD),
        };
        let wide = display_width(self.name);
        ledger_label(buffer, x, rect.y, right, self.name, wide, name);
        if rect.height < 2 {
            return None;
        }
        let y = rect.y + 1;
        let runs = terminal.status() == AgentStatus::Working;
        let (text, time) = match self.away {
            Some(since) => {
                (away_word(terminal).to_owned(), away_age(since, now))
            }
            None => {
                let program = terminal.text.split_once(": ").map(|(_, program)| program);
                let text = match program.filter(|_| runs && rect.width < 26) {
                    Some(program) => format!("▶ {program}"),
                    None => terminal.text.clone(),
                };
                let time = terminal.age(now);
                (text, time.map(|(label, next)| (label, next.unwrap_or(now + tree_age::REDRAW))))
            }
        };
        // A long name of a program gives way to the chip.
        let least = self.mark.as_ref().map_or(0, |mark| {
            (display_width(&cut_front(&mark.name, MARK_NAME)) + 3).min(rect.width / 2)
        });
        let wide = display_width(&text);
        let end = x.saturating_add(wide).min(right.saturating_sub(least)).max(x);
        let end = ledger_label(buffer, x, y, end, &text, wide, quiet);
        let (right, time) = self.draw_mark_at_end(buffer, (end, y, right), colors, time, config);
        let (label, next) = time?;
        if right.saturating_sub(end) < display_width(BETWEEN) + display_width(&label) {
            return None;
        }
        let at = put_cells(buffer, end, y, right, BETWEEN, quiet);
        put_cells(buffer, at, y, right, &label, quiet);
        Some(next)
    }

    fn draw_terminal(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        colors: TreeHighlight,
        (terminal, now): (&tree::TerminalDetail, Instant),
        config: &ClientShellConfig,
    ) -> Option<Instant> {
        let right = rect.right();
        let quiet = colors.row.add_modifier(Modifier::DIM);
        let status = terminal.status();
        let runs = status == AgentStatus::Working;
        let word = if runs { "running" } else { status_text(status) };
        let glyph = if runs { "▶" } else { status_icon(status, config.status_indicators) };
        let tone = colors.row.fg(colors.state_ink(status)).add_modifier(Modifier::BOLD);
        let mut end = right;
        if rect.width >= word.len() as u16 + 7 {
            let at = right - word.len() as u16 - 2;
            put_cells(buffer, at, rect.y, right, glyph, tone);
            put_cells(buffer, at + 2, rect.y, right, word, tone);
            end = at.saturating_sub(1);
        } else {
            put_cells(buffer, right - 1, rect.y, right, glyph, tone);
            end = end.saturating_sub(2).max(rect.x);
        }
        let x = self.draw_mark(buffer, (rect.x, rect.y, end), colors, config);
        let name = colors.row.add_modifier(Modifier::BOLD);
        ledger_label(buffer, x, rect.y, end, self.name, display_width(self.name), name);
        if rect.height < 2 {
            return None;
        }
        let y = rect.y + 1;
        let (mut end, mut next) = (right, None);
        if let Some((label, at)) = terminal.age(now) {
            let start = right.saturating_sub(display_width(&label));
            if start > x {
                put_cells(buffer, start, y, right, &label, quiet);
                (end, next) = (start - 1, at);
            }
        }
        ledger_label(buffer, x, y, end, &terminal.text, display_width(&terminal.text), quiet);
        next
    }
}

impl TreeView<'_> {
    fn mark_of(&self, pane: &tree::RosterPane) -> Option<Mark> {
        let looks = &self.tree.highlights;
        Some(match pane.chip.as_ref()? {
            tree::Chip::Machine(at) => looks.machine_mark(self.endpoints.get(*at)?, self.icons),
            tree::Chip::Space { name, ink } => Mark {
                icon: self.icons.folder(false).to_owned(),
                name: name.clone(),
                sign: "",
                colors: ink.map_or(looks.folded_pill, |ink| looks.dim_pills[ink]),
            },
        })
    }

    /// Paint only the visible rows; section labels have no hit target.
    pub(super) fn draw_roster_entry(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        row: &RosterEntry,
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) {
        let t = self.tree;
        let x = (rect.x + 3).min(rect.right());
        let right = (rect.right() - row_pad(rect.width)).max(x);
        let title = Style::default()
            .fg(config.palette.text)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(config.palette.subtext0);
        let pane = match row {
            RosterEntry::Terminals => {
                let at = put_cells(buffer, rect.x, rect.y, right, "  Terminals", title);
                put_right_text(
                    buffer,
                    Rect::new(at, rect.y, right.saturating_sub(at), 1),
                    rect.y,
                    &t.roster.terminals.to_string(),
                    muted,
                );
                return;
            }
            RosterEntry::DetachedHeader => {
                let at = put_cells(buffer, rect.x, rect.y, right, "  BACKGROUND", title);
                put_right_text(
                    buffer,
                    Rect::new(at, rect.y, right.saturating_sub(at), 1),
                    rect.y,
                    &t.roster.detached_agents.to_string(),
                    muted,
                );
                return;
            }
            RosterEntry::DetachedAgent {
                id,
                terminal_id,
                label,
                cli,
                status,
                age,
                workspace,
            } => {
                let colors = if t.hover.as_ref() == Some(id) {
                    t.highlights.hovered
                } else {
                    t.highlights.card
                };
                put_cells(buffer, rect.x, rect.y, right, "bg", muted);
                Note {
                    cli: *cli,
                    name: label,
                    place: workspace,
                    status: Some(*status),
                    age: *age,
                    ..Note::default()
                }
                .draw(
                    buffer,
                    Rect::new(x, rect.y, right - x, rect.height),
                    colors,
                    config,
                    self.now,
                    &mut hits.tree_age_deadline,
                );
                if let Some(bg) = colors.row.bg {
                    buffer.set_style(rect, Style::default().bg(bg));
                }
                hits.detached_agents.push((
                    rect,
                    id.target.endpoint().clone(),
                    terminal_id.clone(),
                ));
                hits.tree_rows.push((rect, id.clone()));
                return;
            }
            RosterEntry::Empty(text) => {
                put_cells(buffer, x, rect.y, right, text, muted);
                return;
            }
            RosterEntry::Title(title) => {
                self.draw_machine_title(buffer, rect, right, (*title, true), config, hits);
                return;
            }
            RosterEntry::Machines(machines) => {
                self.draw_machines(buffer, rect, machines, config, hits);
                return;
            }
            RosterEntry::Management(_) | RosterEntry::Space(_) => {
                unreachable!("headings use the tree renderer")
            }
            RosterEntry::Terminal(p, ..) | RosterEntry::Agent(p, ..) => p,
        };
        let preview = t.index_preview.as_ref() == Some(&pane.id);
        let active_row = pane.focused && self.input_to_pane;
        let colors = if preview {
            t.highlights.selected
        } else if active_row {
            t.highlights.active
        } else if t.hover.as_ref() == Some(&pane.id) {
            t.highlights.hovered
        } else {
            t.highlights.card
        };
        if let Some(bg) = colors.row.bg {
            buffer.set_style(rect, Style::default().bg(bg));
        }
        // The edge at column 0, preview `>` at column 1, text from column 3.
        put_cells(
            buffer,
            rect.x + 1,
            rect.y,
            right,
            if preview { ">" } else { " " },
            colors.row.fg(colors.identity),
        );
        let x = (rect.x + 3).min(right);
        let x = draw_below(buffer, (x, rect.y, right), pane.below, colors);
        match row {
            RosterEntry::Agent(_, cli, status, age) => Note {
                cli: *cli,
                name: &pane.label,
                prefix: &pane.prefix,
                place: if pane.from.is_empty() { &pane.place } else { &pane.from },
                place_first: !pane.from.is_empty(),
                status: Some(*status),
                age: *age,
                mark: self.mark_of(pane),
                away: pane.away,
                ..Note::default()
            }
            .draw(
                buffer,
                Rect::new(x, rect.y, right - x, rect.height),
                colors,
                config,
                self.now,
                &mut hits.tree_age_deadline,
            ),
            RosterEntry::Terminal(_, detail) => Note {
                name: &pane.label,
                terminal: Some(detail),
                says_below: t.roster.spaces.is_some() || pane.chip.is_some() || pane.away.is_some(),
                mark: self.mark_of(pane),
                away: pane.away,
                ..Note::default()
            }
            .draw(
                buffer,
                Rect::new(x, rect.y, right - x, rect.height),
                colors,
                config,
                self.now,
                &mut hits.tree_age_deadline,
            ),
            _ => unreachable!(),
        }
        // A wide sign clears the cell after it, which has the ground of the sign then. The chip has
        // one of its own. The workspace header before each group is the workspace click target.
        for (x, y) in rect.positions().map(|at| (at.x, at.y)) {
            if buffer[(x, y)].bg == Color::Reset {
                let ground = buffer[(x.saturating_sub(1).max(rect.x), y)].bg;
                buffer[(x, y)].bg = ground;
            }
        }
        if let Some(ink) = pane.ink {
            let ink = colors.workspace_inks[ink];
            draw_edge(buffer, rect, ink, pane.focused, colors.row);
        }
        hits.tree_rows.push((rect, pane.id.clone()));
    }
}

#[cfg(test)]
pub(super) fn brand_color(cli: crate::detect::Agent) -> Option<Color> {
    cli_icon(Some(cli), &tab_look::TabLook::default()).1
}

/// The reported CLI, never the mutable alias, selects a mark. A user can replace
/// or suppress any known mark through the existing per-agent icon table.
/// The color is the product's own; `None` is for logos in black or white, which
/// follow the text color, and for products without a known color.
pub(in crate::client::shell) fn cli_icon(
    cli: Option<crate::detect::Agent>,
    look: &tab_look::TabLook,
) -> (String, Option<Color>) {
    let name = cli.map_or("default", crate::detect::agent_label);
    let icon = match (look.icons.get(name), cli) {
        (Some(icon), _) => icon.trim().to_owned(),
        (None, Some(cli)) => cli.icon().to_string(),
        (None, None) => "\u{f120}".to_owned(),
    };
    (icon, cli.and_then(|cli| cli.color()).map(Color::from_u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two rows of an agent whose name a workspace is in front of, or below.
    fn rows(width: u16, prefix: &str, place: &str) -> [String; 2] {
        let mut buffer = Buffer::empty(Rect::new(0, 0, width, 2));
        let note = Note {
            cli: None,
            name: "Fix the login",
            prefix,
            place,
            status: Some(AgentStatus::Working),
            ..Note::default()
        };
        let config = ClientShellConfig::from_config(&crate::config::Config::default());
        let mut looks = TreeHighlights::default();
        looks.refresh(&config.palette);
        note.draw(&mut buffer, Rect::new(0, 0, width, 2), looks.card, &config, Instant::now(), &mut None);
        [0, 1].map(|y| {
            let text: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
            text.trim_end().to_owned()
        })
    }

    #[test]
    fn a_narrow_row_keeps_the_name_before_the_workspace() {
        let first = |width| rows(width, "storefront", "")[0].chars().skip(2).collect::<String>();
        assert_eq!(first(40), "storefront · Fix the login");
        assert_eq!(first(24), "store… · Fix the login");
        assert_eq!(first(18), "sto… · Fix the …");
        assert_eq!(first(14), "Fix the log…", "no room for both");
        assert_eq!(first(8), "Fix t…");
    }

    #[test]
    fn a_cut_workspace_of_wide_glyphs_leaves_no_gap() {
        let text = |row: &str| row.replace(' ', "");
        let [name, _] = rows(26, "商店空间商店", "");
        assert!(text(&name).ends_with("…·Fixthelogin"), "{name}");
        assert!(name.contains("… · Fix") && !name.contains("…  "), "{name}");
        let [_, status] = rows(18, "", "商店空间商店");
        assert!(status.ends_with('…') && !status.contains("…  "), "{status}");
    }
    #[test]
    fn every_detected_cli_has_a_distinct_default_mark() {
        let look = tab_look::TabLook::default();
        let marks = crate::detect::Agent::ALL.map(|cli| cli_icon(Some(cli), &look).0);
        assert!(marks.iter().all(|mark| tab_look::cell_width(mark) == 1));
        assert_eq!(
            marks.iter().collect::<std::collections::HashSet<_>>().len(),
            marks.len()
        );
    }

    #[test]
    fn a_cli_mark_has_its_product_color() {
        use crate::detect::Agent;
        let look = tab_look::TabLook::default();
        let brand = |cli| cli_icon(Some(cli), &look).1;
        assert_eq!(brand(Agent::Claude), Some(Color::Rgb(0xd9, 0x77, 0x57)));
        assert_eq!(brand(Agent::Codex), Some(Color::Rgb(0x7a, 0x9d, 0xff)));
        assert_eq!(brand(Agent::Cursor), None);
        assert_eq!(cli_icon(None, &look).1, None);
    }
}
