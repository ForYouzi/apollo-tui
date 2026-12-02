//! apollo host links: find plain URLs and existing file paths in pane text and
//! wrap them in OSC 8 so the host terminal (SonicTerm) can open them on click.
//! Gated by `[apollo.ui] link_detect`; unset keeps stock frames byte-identical.
//!
//! The linker only reads cells and asks the cache; it never touches the
//! filesystem. Lines wrapped across rows are not joined (out of scope).

mod cache;
mod scan;
mod worker;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

pub(crate) use cache::{Lookup, PathCache};
use scan::{scan_row, LinkSpan, SpanKind};
pub(crate) use worker::{loop_sender, spawn as spawn_worker};

use crate::config::LinkDetectConfig;
use crate::protocol::{CellData, FrameData, PaneSurfacePatchRow};

/// Distinct row texts remembered with their spans; cleared when full.
const MEMO_CAP: usize = 2048;
/// Most path candidates resolved per frame; the rest stay plain this frame.
const MAX_PATH_LOOKUPS_PER_FRAME: usize = 2048;

/// One pane as the linker sees it: where its text is in the composed frame,
/// which directory relative paths resolve from, and whether paths may link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkPane {
    pub(crate) inner: Rect,
    pub(crate) cwd: Option<PathBuf>,
    /// Local endpoint and not a remote-client/bridge process. Remote panes
    /// link URLs only: their paths name another machine's files.
    pub(crate) local: bool,
}

/// A link on one row, in cell offsets from the row start.
struct RowLink {
    start: usize,
    end: usize,
    uri: String,
}

pub(crate) struct HostLinker {
    mode: LinkDetectConfig,
    home: Option<PathBuf>,
    cache: Option<PathCache>,
    memo: HashMap<String, Vec<LinkSpan>>,
    text: String,
    char_cells: Vec<usize>,
    links: Vec<RowLink>,
    scratch: Vec<CellData>,
}

impl HostLinker {
    /// The linker for `mode`, or `None` when detection is off. Paths need the
    /// `apollo-link-stat` worker, which reports on `events`; without it (or if
    /// the thread cannot start) only URLs link.
    pub(crate) fn for_mode(
        mode: LinkDetectConfig,
        events: Option<&tokio::sync::mpsc::Sender<crate::client::ClientLoopEvent>>,
    ) -> Option<Self> {
        if mode == LinkDetectConfig::Off {
            return None;
        }
        let cache = events
            .filter(|_| mode == LinkDetectConfig::UrlsAndPaths)
            .and_then(|events| match spawn_worker(loop_sender(events.clone())) {
                Ok(paths) => Some(PathCache::new(paths)),
                Err(error) => {
                    tracing::warn!(%error, "apollo-link-stat did not start; linking URLs only");
                    None
                }
            });
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|home| !home.is_empty())
            .map(PathBuf::from);
        Some(Self::new(mode, home, cache))
    }

    pub(crate) fn new(
        mode: LinkDetectConfig,
        home: Option<PathBuf>,
        cache: Option<PathCache>,
    ) -> Self {
        Self {
            mode,
            home,
            cache,
            memo: HashMap::new(),
            text: String::new(),
            char_cells: Vec::new(),
            links: Vec::new(),
            scratch: Vec::new(),
        }
    }

    pub(crate) fn mode(&self) -> LinkDetectConfig {
        self.mode
    }

    /// Whether a retained patch must be presented as a composed frame
    /// instead: the encoder's patch path cannot carry links, so any pane row
    /// that links after the patch, or carried a link before it, goes through
    /// the diffed full-frame writer, which re-links the whole row.
    pub(crate) fn patch_needs_compose(
        &mut self,
        last: &FrameData,
        rows: &[PaneSurfacePatchRow],
        panes: &[LinkPane],
        now: Instant,
    ) -> bool {
        if self.mode == LinkDetectConfig::Off {
            return false;
        }
        let bounds = Rect::new(0, 0, last.width, last.height);
        let width = usize::from(last.width);
        let mut path_budget = MAX_PATH_LOOKUPS_PER_FRAME;
        let mut scratch = std::mem::take(&mut self.scratch);
        let mut links = std::mem::take(&mut self.links);
        let mut needs = false;
        'rows: for row in rows {
            let row_end = row
                .x
                .saturating_add(row.cells.len().min(usize::from(u16::MAX)) as u16);
            for pane in panes {
                let area = pane.inner.intersection(bounds);
                if row.y < area.top()
                    || row.y >= area.bottom()
                    || row_end <= area.left()
                    || row.x >= area.right()
                {
                    continue;
                }
                let start = usize::from(row.y) * width + usize::from(area.x);
                let Some(previous) = last.cells.get(start..start + usize::from(area.width)) else {
                    needs = true;
                    break 'rows;
                };
                if previous.iter().any(|cell| cell.hyperlink.is_some()) {
                    needs = true;
                    break 'rows;
                }
                scratch.clear();
                scratch.extend_from_slice(previous);
                for (offset, cell) in row.cells.iter().enumerate() {
                    let x = usize::from(row.x) + offset;
                    if let Some(target) = x
                        .checked_sub(usize::from(area.x))
                        .and_then(|index| scratch.get_mut(index))
                    {
                        target.clone_from(cell);
                    }
                }
                links.clear();
                self.row_links(&scratch, pane, now, &mut path_budget, &mut links);
                if !links.is_empty() {
                    needs = true;
                    break 'rows;
                }
            }
        }
        links.clear();
        self.links = links;
        self.scratch = scratch;
        needs
    }

    /// Stores worker answers; true when a frame may link differently now.
    pub(crate) fn absorb(&mut self, results: Vec<(PathBuf, bool)>, now: Instant) -> bool {
        self.cache
            .as_mut()
            .is_some_and(|cache| cache.absorb(results, now))
    }

    /// Wraps detected links on every pane row of `frame`. Cells that already
    /// carry a link and cells under `covered` (overlays, popups, toasts) are
    /// never linked; a span touching one is skipped whole.
    pub(crate) fn apply(
        &mut self,
        frame: &mut FrameData,
        panes: &[LinkPane],
        covered: &[Rect],
        now: Instant,
    ) {
        if self.mode == LinkDetectConfig::Off {
            return;
        }
        let bounds = Rect::new(0, 0, frame.width, frame.height);
        let width = usize::from(frame.width);
        let mut path_budget = MAX_PATH_LOOKUPS_PER_FRAME;
        let mut links = std::mem::take(&mut self.links);
        for pane in panes {
            let area = pane.inner.intersection(bounds);
            if area.is_empty() {
                continue;
            }
            for y in area.top()..area.bottom() {
                let row_start = usize::from(y) * width + usize::from(area.x);
                let Some(cells) = frame
                    .cells
                    .get(row_start..row_start + usize::from(area.width))
                else {
                    continue;
                };
                links.clear();
                self.row_links(cells, pane, now, &mut path_budget, &mut links);
                for link in links.drain(..) {
                    let cells = &mut frame.cells[row_start + link.start..row_start + link.end];
                    let x = area.x + link.start as u16;
                    // One cell of margin: a span ending at an overlay edge may
                    // be the visible half of a longer link.
                    let left = x.saturating_sub(1);
                    let right = x + (link.end - link.start) as u16 + 1;
                    let span = Rect::new(left, y, right - left, 1);
                    if cells.iter().any(|cell| cell.hyperlink.is_some())
                        || covered.iter().any(|rect| rect.intersects(span))
                    {
                        continue;
                    }
                    let index = match frame.hyperlinks.iter().position(|uri| *uri == link.uri) {
                        Some(index) => index,
                        None => {
                            frame.hyperlinks.push(link.uri);
                            frame.hyperlinks.len() - 1
                        }
                    } as u32;
                    for cell in cells {
                        cell.hyperlink = Some(index);
                    }
                }
            }
        }
        self.links = links;
    }

    /// Links detected on one pane row of `cells` (the row's inner slice).
    fn row_links(
        &mut self,
        cells: &[CellData],
        pane: &LinkPane,
        now: Instant,
        path_budget: &mut usize,
        out: &mut Vec<RowLink>,
    ) {
        let Self {
            mode,
            home,
            cache,
            memo,
            text,
            char_cells,
            ..
        } = self;
        text.clear();
        char_cells.clear();
        // A wide char's spacer cells add no chars. Pane frames mark them with
        // an empty symbol and ratatui round trips with a blank, so skip by the
        // wide char's display width, as the encoder does.
        let mut spacers = 0usize;
        for (offset, cell) in cells.iter().enumerate() {
            if spacers > 0 {
                spacers -= 1;
                continue;
            }
            for ch in cell.symbol.chars() {
                text.push(ch);
                char_cells.push(offset);
            }
            spacers = cell.symbol.width().saturating_sub(1);
        }
        if text.bytes().all(|byte| byte == b' ')
            || (*mode == LinkDetectConfig::Urls && !text.contains("://"))
        {
            return;
        }
        if !memo.contains_key(text.as_str()) {
            if memo.len() >= MEMO_CAP {
                memo.clear();
            }
            memo.insert(text.clone(), scan_row(text, *mode));
        }
        let Some(spans) = memo.get(text.as_str()) else {
            return;
        };
        for span in spans {
            let uri = match &span.kind {
                SpanKind::Url(url) => url.clone(),
                SpanKind::Path(path) => {
                    if !pane.local || *path_budget == 0 {
                        continue;
                    }
                    *path_budget -= 1;
                    let (Some(cache), Some(absolute)) = (
                        cache.as_mut(),
                        resolve(path, home.as_deref(), pane.cwd.as_deref()),
                    ) else {
                        continue;
                    };
                    if cache.lookup(&absolute, now) != Lookup::Exists(true) {
                        continue;
                    }
                    let Some(uri) = file_uri(&absolute) else {
                        continue;
                    };
                    uri
                }
            };
            let start = char_cells[span.start];
            let last = char_cells[span.end - 1];
            let end = (last + cells[last].symbol.width().max(1)).min(cells.len());
            out.push(RowLink { start, end, uri });
        }
    }
}

/// `~/x` from home, `/x` as is, anything else from the pane's cwd; lexically
/// cleaned of `.` parts. Never touches the filesystem.
fn resolve(path: &str, home: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    let joined = if let Some(rest) = path.strip_prefix("~/") {
        home?.join(rest)
    } else if Path::new(path).has_root() {
        PathBuf::from(path)
    } else {
        cwd?.join(path)
    };
    let cleaned: PathBuf = joined.components().collect();
    cleaned.has_root().then_some(cleaned)
}

/// `file://` URI with every byte outside the unreserved path set encoded.
fn file_uri(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    let text: std::borrow::Cow<'_, str> = if cfg!(windows) {
        text.replace('\\', "/").into()
    } else {
        text.into()
    };
    let mut uri = String::with_capacity(text.len() + 8);
    uri.push_str("file://");
    if !text.starts_with('/') {
        uri.push('/');
    }
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    Some(uri)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::FrameData;
    use ratatui::buffer::Buffer;
    use std::sync::mpsc::{sync_channel, Receiver};

    fn frame(lines: &[&str]) -> FrameData {
        FrameData::from_ratatui_buffer(&Buffer::with_lines(lines.iter().copied()), None)
    }

    fn pane(frame: &FrameData, local: bool) -> LinkPane {
        LinkPane {
            inner: Rect::new(0, 0, frame.width, frame.height),
            cwd: Some(PathBuf::from("/repo dir")),
            local,
        }
    }

    fn linker(mode: LinkDetectConfig) -> (HostLinker, Receiver<PathBuf>) {
        let (tx, rx) = sync_channel(256);
        let linker = HostLinker::new(
            mode,
            Some(PathBuf::from("/home/demo")),
            Some(PathCache::new(tx)),
        );
        (linker, rx)
    }

    /// The URI on cell `x` of row `y`, if any.
    fn link_at(frame: &FrameData, x: u16, y: u16) -> Option<&str> {
        let cell = &frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)];
        cell.hyperlink
            .map(|index| frame.hyperlinks[index as usize].as_str())
    }

    #[test]
    fn plain_url_is_wrapped() {
        let mut f = frame(&["see https://plain.example/x now"]);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], Instant::now());
        assert_eq!(link_at(&f, 3, 0), None);
        for x in 4..27 {
            assert_eq!(link_at(&f, x, 0), Some("https://plain.example/x"), "x={x}");
        }
        assert_eq!(link_at(&f, 27, 0), None);
        assert_eq!(f.hyperlinks, vec!["https://plain.example/x"]);
    }

    #[test]
    fn repeated_urls_share_one_hyperlink_entry() {
        let mut f = frame(&["https://a.example/x", "https://a.example/x"]);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], Instant::now());
        assert_eq!(f.hyperlinks, vec!["https://a.example/x"]);
        assert_eq!(link_at(&f, 0, 1), Some("https://a.example/x"));
    }

    #[test]
    fn pre_linked_cells_keep_their_link() {
        let mut f = frame(&["https://plain.example/x"]);
        f.hyperlinks.push("https://pane.example/".into());
        f.cells[5].hyperlink = Some(0);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], Instant::now());
        assert_eq!(f.cells[5].hyperlink, Some(0));
        assert_eq!(
            link_at(&f, 0, 0),
            None,
            "a span touching a pane link is left alone"
        );
        assert_eq!(f.hyperlinks, vec!["https://pane.example/"]);
    }

    #[test]
    fn relative_path_links_once_the_cache_confirms_it() {
        let mut f = frame(&["notes.txt"]);
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let panes = [pane(&f, true)];
        let now = Instant::now();
        linker.apply(&mut f, &panes, &[], now);
        assert_eq!(link_at(&f, 0, 0), None, "a pending path stays plain");
        assert_eq!(rx.try_recv().unwrap(), PathBuf::from("/repo dir/notes.txt"));

        assert!(linker.absorb(vec![(PathBuf::from("/repo dir/notes.txt"), true)], now));
        let mut f = frame(&["notes.txt"]);
        linker.apply(&mut f, &panes, &[], now);
        for x in 0..9 {
            assert_eq!(link_at(&f, x, 0), Some("file:///repo%20dir/notes.txt"));
        }
    }

    #[test]
    fn missing_paths_stay_plain_and_home_paths_resolve_from_home() {
        let now = Instant::now();
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let mut f = frame(&["gone.txt ~/a.md"]);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], now);
        let queued: Vec<PathBuf> = rx.try_iter().collect();
        assert_eq!(
            queued,
            vec![
                PathBuf::from("/repo dir/gone.txt"),
                PathBuf::from("/home/demo/a.md")
            ]
        );
        linker.absorb(
            vec![
                (PathBuf::from("/repo dir/gone.txt"), false),
                (PathBuf::from("/home/demo/a.md"), true),
            ],
            now,
        );
        linker.apply(&mut f, &panes, &[], now);
        assert_eq!(link_at(&f, 0, 0), None);
        assert_eq!(link_at(&f, 9, 0), Some("file:///home/demo/a.md"));
    }

    #[test]
    fn remote_panes_link_urls_only() {
        let mut f = frame(&["notes.txt https://plain.example/x"]);
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let panes = [pane(&f, false)];
        linker.apply(&mut f, &panes, &[], Instant::now());
        assert_eq!(link_at(&f, 0, 0), None);
        assert_eq!(link_at(&f, 10, 0), Some("https://plain.example/x"));
        assert!(
            rx.try_recv().is_err(),
            "a remote path is never checked locally"
        );
    }

    #[test]
    fn text_under_an_overlay_is_not_linked() {
        let mut f = frame(&["https://a.example/x", "https://b.example/y"]);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let panes = [pane(&f, true)];
        // A popup edge covers the tail of the first URL only.
        linker.apply(&mut f, &panes, &[Rect::new(15, 0, 10, 1)], Instant::now());
        assert_eq!(link_at(&f, 0, 0), None);
        assert_eq!(link_at(&f, 0, 1), Some("https://b.example/y"));
    }

    #[test]
    fn a_span_cut_by_an_overlay_edge_is_not_linked() {
        // The overlay at col 12 hides the rest of the URL; "https://a.ex" is
        // a truncated target, so it must not link.
        let mut f = frame(&["https://a.ex│menu", "https://b.ex │menu"]);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let panes = [pane(&f, true)];
        let covered = [Rect::new(12, 0, 5, 1), Rect::new(13, 1, 5, 1)];
        linker.apply(&mut f, &panes, &covered, Instant::now());
        assert_eq!(link_at(&f, 0, 0), None);
        assert_eq!(link_at(&f, 0, 1), Some("https://b.ex"));
    }

    /// G5 profile: linker time per frame at 200x50 with 1 and 15 populated
    /// panes, cold (first frame) and warm (row memo hit, paths answered).
    /// Run with `--nocapture` to see the numbers.
    #[test]
    fn profile_linker_frame_time_at_fixed_geometry() {
        const COLS: u16 = 200;
        const ROWS: u16 = 50;
        const FRAMES: u32 = 50;
        let lines = [
            "\tmodified:   src/client/state.rs",
            "see https://github.com/ForYouzi/apollo-tui/issues/1 for details",
            "-rw-r--r--   1 demo  staff  1234 Dec  1 12:34 Cargo.toml",
            "  --> src/client/host_links/mod.rs:12:5",
            "Compiling herdr v0.9.5 (/repo dir) in 1.2s at 12:34",
            "notes.txt README.md docs/guide.md ~/a.md ./run ../up",
            "plain words with no links at all, just text to scan",
            "",
        ];
        for pane_count in [1u16, 15] {
            // 1 pane: the whole frame. 15 panes: a 5x3 grid.
            let (grid_cols, grid_rows) = if pane_count == 1 { (1, 1) } else { (5, 3) };
            let pane_width = COLS / grid_cols;
            let pane_height = ROWS / grid_rows;
            let mut rows = vec![String::new(); usize::from(ROWS)];
            let mut panes = Vec::new();
            for gy in 0..grid_rows {
                for gx in 0..grid_cols {
                    let inner =
                        Rect::new(gx * pane_width, gy * pane_height, pane_width, pane_height);
                    panes.push(LinkPane {
                        inner,
                        cwd: Some(PathBuf::from(format!("/repo{}", panes.len()))),
                        local: true,
                    });
                    for y in 0..pane_height {
                        let text = lines[usize::from(y) % lines.len()];
                        let cell: String = text.chars().take(usize::from(pane_width)).collect();
                        rows[usize::from(inner.y + y)]
                            .push_str(&format!("{cell:<width$}", width = usize::from(pane_width)));
                    }
                }
            }
            let rows: Vec<String> = rows
                .into_iter()
                .map(|row| format!("{row:<width$}", width = usize::from(COLS)))
                .collect();
            let base = FrameData::from_ratatui_buffer(
                &Buffer::with_lines(rows.iter().map(String::as_str)),
                None,
            );
            let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
            let now = Instant::now();

            let mut cold = base.clone();
            let started = Instant::now();
            linker.apply(&mut cold, &panes, &[], now);
            let cold_time = started.elapsed();
            let answers: Vec<(PathBuf, bool)> = rx.try_iter().map(|path| (path, true)).collect();
            assert!(!answers.is_empty());
            linker.absorb(answers, now);

            let mut frames: Vec<FrameData> = (0..FRAMES).map(|_| base.clone()).collect();
            let started = Instant::now();
            for frame in &mut frames {
                linker.apply(frame, &panes, &[], now);
            }
            let warm_time = started.elapsed() / FRAMES;
            let linked = frames[0]
                .cells
                .iter()
                .filter(|cell| cell.hyperlink.is_some())
                .count();
            assert!(linked > 0);
            println!(
                "linker {COLS}x{ROWS} panes={pane_count}: cold {cold_time:?}, warm {warm_time:?}/frame, {} links, {linked} linked cells",
                frames[0].hyperlinks.len()
            );
            // Generous so unoptimized CI builds stay green; release is far lower.
            assert!(
                warm_time < std::time::Duration::from_millis(25),
                "warm linker frame took {warm_time:?}"
            );
        }
    }

    #[test]
    fn only_pane_rows_are_scanned() {
        let mut f = frame(&["https://chrome.example/ https://pane.example/"]);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let mut panes = [pane(&f, true)];
        panes[0].inner = Rect::new(24, 0, 21, 1);
        linker.apply(&mut f, &panes, &[], Instant::now());
        assert_eq!(link_at(&f, 0, 0), None);
        assert_eq!(link_at(&f, 24, 0), Some("https://pane.example/"));
    }

    #[test]
    fn wide_spacers_are_skipped_and_linked_with_their_char() {
        let mut f = frame(&["日 https://a.example/日x"]);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], Instant::now());
        // `https://a.example/` is cols 3..=20, `日` takes 21 and 22, `x` is 23.
        for x in 3..24 {
            assert_eq!(link_at(&f, x, 0), Some("https://a.example/日x"), "x={x}");
        }
    }
}
