//! One screen as cells with their colors, images and the cursor, in a text form that diffs well.

use std::fmt::Write as _;

use ghostty_vt::{
    CellColor, CellStyle, CellWide, Error, RenderState, RowCells, RowIterator, Terminal,
};
use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Cell {
    text: String,
    look: String,
    /// The right half of a wide character.
    tail: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Frame {
    rows: Vec<Vec<Cell>>,
    cursor: String,
    images: Vec<String>,
}

impl Frame {
    pub fn read(terminal: &Terminal) -> Result<Self, Error> {
        let mut state = RenderState::new()?;
        state.update(terminal)?;
        let mut rows = Vec::new();
        let mut row_iterator = RowIterator::new()?;
        let mut row_cells = RowCells::new()?;
        let mut iter = state.populate_row_iterator(&mut row_iterator)?;
        while iter.next() {
            let y = rows.len() as u32;
            let mut row = Vec::new();
            let mut cells = iter.populate_cells(&mut row_cells)?;
            while cells.next() {
                let data = cells.basic_data()?;
                let mut style = data.style;
                if let Some(color) = cells.content_bg_color()? {
                    style.bg_color = Some(color);
                }
                let mut look = look(&style);
                if data.has_hyperlink {
                    if let Some(uri) = terminal.viewport_hyperlink_uri(row.len() as u16, y)? {
                        let _ = write!(look, " link={uri}");
                    }
                }
                let text = cells.grapheme_text()?;
                row.push(Cell {
                    text: if text.is_empty() { " ".into() } else { text },
                    look: look.trim().to_owned(),
                    tail: data.wide == CellWide::SpacerTail,
                });
            }
            rows.push(row);
        }
        let cursor = state.cursor()?;
        let cursor = match cursor.viewport {
            Some(at) if cursor.visible => format!(
                "{},{} {:?}{}",
                at.x,
                at.y,
                cursor.visual_style,
                if cursor.blinking { " blinking" } else { "" }
            ),
            _ => "hidden".to_owned(),
        };
        let mut images: Vec<_> = terminal
            .kitty_image_placements()?
            .iter()
            .map(|image| {
                let at = image.render;
                format!(
                    "{},{} {}x{} cells, z={}, offset {},{}, source {},{} {}x{} of {}x{}, data {:016x}",
                    at.viewport_col,
                    at.viewport_row,
                    at.grid_cols,
                    at.grid_rows,
                    image.z,
                    image.x_offset,
                    image.y_offset,
                    at.source_x,
                    at.source_y,
                    at.source_width,
                    at.source_height,
                    image.image_width,
                    image.image_height,
                    image.data_fingerprint,
                )
            })
            .collect();
        images.sort();
        Ok(Self {
            rows,
            cursor,
            images,
        })
    }

    /// The plain text of the screen, one line per row.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for row in &self.rows {
            out.push_str(row_text(row).trim_end());
            out.push('\n');
        }
        out
    }

    /// Where `needle` starts: column and row of its first cell.
    pub fn find(&self, needle: &str) -> Option<(u16, u16)> {
        self.rows.iter().enumerate().find_map(|(y, row)| {
            let at = row_text(row).find(needle)?;
            Some((column_of(row, at) as u16, y as u16))
        })
    }

    /// Writes `0` over every digit in a match of `pattern`. The colors stay and nothing moves.
    pub fn mask(&mut self, pattern: &Regex) {
        for row in &mut self.rows {
            let text = row_text(row);
            for found in pattern.find_iter(&text) {
                let (from, to) = (column_of(row, found.start()), column_of(row, found.end()));
                for cell in &mut row[from..to] {
                    if !cell.tail && cell.text.chars().all(|c| c.is_ascii_digit()) {
                        cell.text = "0".to_owned();
                    }
                }
            }
        }
    }

    /// Replaces `from` by `to` in the text and in link targets. Both have the same number of
    /// characters, so nothing moves.
    pub fn replace(&mut self, from: &str, to: &str) {
        for row in &mut self.rows {
            let mut from_byte = 0;
            while let Some(at) = row_text(row)[from_byte..].find(from) {
                let start = column_of(row, from_byte + at);
                for (cell, c) in row[start..].iter_mut().zip(to.chars()) {
                    cell.text = c.to_string();
                }
                from_byte += at + to.len();
            }
            for cell in row {
                if cell.look.contains(from) {
                    cell.look = cell.look.replace(from, to);
                }
            }
        }
    }

    /// The form that is stored: the text, then the look of each run of cells.
    pub fn encode(&self) -> String {
        let mut out = String::new();
        let cols = self.rows.first().map_or(0, Vec::len);
        let _ = writeln!(out, "size {cols}x{}", self.rows.len());
        let _ = writeln!(out, "cursor {}", self.cursor);
        for image in &self.images {
            let _ = writeln!(out, "image {image}");
        }
        for (y, row) in self.rows.iter().enumerate() {
            let _ = writeln!(out, "{y:02}|{}|", row_text(row));
        }
        // Rows that look the same follow each other often: they share their lines.
        let looks: Vec<_> = self.rows.iter().map(|row| row_looks(row)).collect();
        let mut y = 0;
        while y < looks.len() {
            let end = (y..looks.len())
                .find(|&i| looks[i] != looks[y])
                .unwrap_or(looks.len());
            let rows = if end - y == 1 {
                format!("{y:02}")
            } else {
                format!("{y:02}-{:02}", end - 1)
            };
            for look in &looks[y] {
                let _ = writeln!(out, "{rows}:{look}");
            }
            y = end;
        }
        out
    }
}

/// `<first column>-<last column> <look>` for each run of cells that has one.
fn row_looks(row: &[Cell]) -> Vec<String> {
    let mut out = Vec::new();
    let mut x = 0;
    while x < row.len() {
        let end = (x..row.len())
            .find(|&i| row[i].look != row[x].look)
            .unwrap_or(row.len());
        if !row[x].look.is_empty() {
            out.push(format!("{x}-{} {}", end - 1, row[x].look));
        }
        x = end;
    }
    out
}

fn row_text(row: &[Cell]) -> String {
    row.iter()
        .filter(|cell| !cell.tail)
        .map(|cell| cell.text.as_str())
        .collect()
}

/// The column of the cell at byte `at` of [`row_text`].
fn column_of(row: &[Cell], at: usize) -> usize {
    let mut bytes = 0;
    for (x, cell) in row.iter().enumerate() {
        if cell.tail {
            continue;
        }
        if bytes >= at {
            return x;
        }
        bytes += cell.text.len();
    }
    row.len()
}

fn look(style: &CellStyle) -> String {
    let mut out = String::new();
    for (name, color) in [
        ("fg", style.fg_color),
        ("bg", style.bg_color),
        ("ul", style.underline_color),
    ] {
        match color {
            Some(CellColor::Palette(index)) => {
                let _ = write!(out, " {name}={index}");
            }
            Some(CellColor::Rgb(c)) => {
                let _ = write!(out, " {name}=#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
            }
            None => {}
        }
    }
    for (name, on) in [
        ("bold", style.bold),
        ("italic", style.italic),
        ("faint", style.faint),
        ("blink", style.blink),
        ("inverse", style.inverse),
        ("invisible", style.invisible),
        ("strike", style.strikethrough),
        ("overline", style.overline),
    ] {
        if on {
            let _ = write!(out, " {name}");
        }
    }
    if style.underline != 0 {
        let _ = write!(out, " underline={}", style.underline);
    }
    out
}

/// The lines that differ, at most `limit` of them.
pub fn differences(want: &str, got: &str, limit: usize) -> Vec<String> {
    let (want, got): (Vec<_>, Vec<_>) = (want.lines().collect(), got.lines().collect());
    let missing = want.iter().filter(|line| !got.contains(line));
    let new = got.iter().filter(|line| !want.contains(line));
    let mut out: Vec<String> = missing
        .map(|line| (line, '-'))
        .chain(new.map(|line| (line, '+')))
        .map(|(line, sign)| format!("{sign} {line}"))
        .collect();
    out.sort_by_key(|line| line[2..].split(['|', ' ']).next().map(str::to_owned));
    let more = out.len().saturating_sub(limit);
    out.truncate(limit);
    if more > 0 {
        out.push(format!("… and {more} more lines"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(bytes: &str) -> Frame {
        let mut terminal = Terminal::new(12, 3, 0).unwrap();
        terminal.write(bytes.as_bytes());
        Frame::read(&terminal).unwrap()
    }

    #[test]
    fn a_frame_keeps_text_colors_links_and_the_cursor() {
        let encoded = frame(
            "a\x1b[1;38;2;1;2;3mb\x1b[m\x1b[44m \x1b[m\x1b]8;;http://x\x1b\\l\x1b]8;;\x1b\\\r\n表x",
        )
        .encode();
        assert_eq!(
            encoded,
            "size 12x3\ncursor 3,1 Block\n00|ab l        |\n01|表x         |\n02|            |\n\
             00:1-1 fg=#010203 bold\n00:2-2 bg=4\n00:3-3 link=http://x\n"
        );
    }

    #[test]
    fn a_hidden_cursor_and_a_blank_cell_with_a_color_are_seen() {
        let shown = frame("x");
        assert_ne!(shown, frame("x\x1b[?25l"));
        assert_ne!(shown.encode(), frame("x\x1b[42m\x1b[K\x1b[m").encode());
    }

    #[test]
    fn a_mask_changes_digits_only_and_nothing_moves() {
        let mut clock = frame("表 12:34 z");
        clock.mask(&Regex::new(r"\d\d:\d\d").unwrap());
        assert_eq!(clock.text().lines().next().unwrap(), "表 00:00 z");
        assert_eq!(clock.find("z"), Some((9, 0)));
    }

    #[test]
    fn a_replaced_name_changes_text_and_links() {
        let mut path = frame("表/af-1 af-1\x1b]8;;/af-1\x1b\\x");
        path.replace("af-1", "af-0");
        assert_eq!(path.text().lines().next().unwrap(), "表/af-0 af-0");
        assert!(path.encode().ends_with("link=/af-0\n"));
    }

    #[test]
    fn equal_rows_share_their_lines() {
        let encoded = frame("\x1b[44m\x1b[K\r\n\x1b[K\x1b[m").encode();
        assert!(encoded.ends_with("|\n00-01:0-11 bg=4\n"), "{encoded}");
    }

    #[test]
    fn differences_name_the_row() {
        let lines = differences(&frame("a").encode(), &frame("b").encode(), 9);
        assert_eq!(lines, ["- 00|a           |", "+ 00|b           |"]);
        assert!(differences("a\n", "a\n", 9).is_empty());
    }
}
