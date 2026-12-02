//! apollo host links: find plain URLs and existing file paths in pane text and
//! wrap them in OSC 8 so the host terminal (SonicTerm) can open them on click.
//! Gated by `[apollo.ui] link_detect`; unset keeps stock frames byte-identical.
//!
//! The linker only reads cells and asks the cache; it never touches the
//! filesystem. Frames carry no soft-wrap flag, so a span that may continue on
//! the next or previous row (it touches the pane edge next to a non-blank
//! cell) is not linked rather than linked to a truncated target.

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
/// Most path checks queued per frame; cache hits are free, and paths past
/// the budget stay plain until a later frame.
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
#[derive(Debug, PartialEq, Eq)]
struct RowLink {
    start: usize,
    end: usize,
    uri: String,
}

/// Whether a row's text may continue across the pane's side edges.
#[derive(Clone, Copy)]
struct RowContext {
    /// The row above ends in a non-blank cell at the right edge.
    from_above: bool,
    /// This is the last row, or the row below starts non-blank.
    into_below: bool,
}

/// A path span with its existence answer, in cell offsets.
struct PathCandidate {
    start: usize,
    end: usize,
    lookup: Lookup,
    uri: Option<String>,
}

fn blank(cell: Option<&CellData>) -> bool {
    cell.is_none_or(|cell| cell.symbol.trim().is_empty())
}

/// The row context of row `y` of `area`, reading cells through `cell`.
fn row_context<'a>(
    area: Rect,
    y: u16,
    cell: impl Fn(u16, u16) -> Option<&'a CellData>,
) -> RowContext {
    let right = area.right().saturating_sub(1);
    RowContext {
        from_above: y > area.top() && !blank(cell(right, y - 1)),
        into_below: y + 1 >= area.bottom() || !blank(cell(area.x, y + 1)),
    }
}

pub(crate) struct HostLinker {
    mode: LinkDetectConfig,
    home: Option<PathBuf>,
    cache: Option<PathCache>,
    memo: HashMap<String, Vec<LinkSpan>>,
    text: String,
    char_cells: Vec<usize>,
    links: Vec<RowLink>,
    previous_links: Vec<RowLink>,
    candidates: Vec<PathCandidate>,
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
            previous_links: Vec::new(),
            candidates: Vec::new(),
        }
    }

    pub(crate) fn mode(&self) -> LinkDetectConfig {
        self.mode
    }

    /// Whether a retained patch must be presented as a composed frame
    /// instead. The encoder's patch path cannot carry links, so a patch goes
    /// through the diffed full-frame writer when it changes the link set of a
    /// row: each patched row is rebuilt whole from all of its runs, and it and
    /// its neighbours (whose wrap context it may change) are rescanned old vs
    /// new. An edit that leaves every link set alone keeps the fast path.
    pub(crate) fn patch_needs_compose(
        &mut self,
        last: &FrameData,
        rows: &[PaneSurfacePatchRow],
        panes: &[LinkPane],
        now: Instant,
    ) -> bool {
        if self.mode == LinkDetectConfig::Off || rows.is_empty() {
            return false;
        }
        let width = usize::from(last.width);
        let mut patched: Vec<(u16, Vec<CellData>)> = Vec::new();
        for row in rows {
            let start = usize::from(row.y) * width;
            let Some(old) = last.cells.get(start..start + width) else {
                return true;
            };
            let index = match patched.iter().position(|(y, _)| *y == row.y) {
                Some(index) => index,
                None => {
                    patched.push((row.y, old.to_vec()));
                    patched.len() - 1
                }
            };
            let line = &mut patched[index].1;
            for (offset, cell) in row.cells.iter().enumerate() {
                let Some(target) = line.get_mut(usize::from(row.x) + offset) else {
                    return true;
                };
                target.clone_from(cell);
            }
        }
        let old_cell = |x: u16, y: u16| last.cells.get(usize::from(y) * width + usize::from(x));
        let new_cell = |x: u16, y: u16| match patched.iter().find(|(row, _)| *row == y) {
            Some((_, line)) => line.get(usize::from(x)),
            None => old_cell(x, y),
        };
        let mut affected: Vec<u16> = patched
            .iter()
            .flat_map(|(y, _)| [y.saturating_sub(1), *y, y.saturating_add(1)])
            .collect();
        affected.sort_unstable();
        affected.dedup();
        let bounds = Rect::new(0, 0, last.width, last.height);
        let mut sends = MAX_PATH_LOOKUPS_PER_FRAME;
        let mut old_links = std::mem::take(&mut self.previous_links);
        let mut new_links = std::mem::take(&mut self.links);
        let mut changed = false;
        'panes: for pane in panes {
            let area = pane.inner.intersection(bounds);
            for &y in affected
                .iter()
                .filter(|&&y| y >= area.top() && y < area.bottom())
            {
                let start = usize::from(area.x);
                let end = start + usize::from(area.width);
                let old_row = usize::from(y) * width;
                let old_cells = &last.cells[old_row + start..old_row + end];
                let new_cells = match patched.iter().find(|(row, _)| *row == y) {
                    Some((_, line)) => &line[start..end],
                    None => old_cells,
                };
                old_links.clear();
                new_links.clear();
                let old_context = row_context(area, y, old_cell);
                self.row_links(
                    old_cells,
                    pane,
                    old_context,
                    now,
                    &mut sends,
                    &mut old_links,
                );
                let new_context = row_context(area, y, new_cell);
                self.row_links(
                    new_cells,
                    pane,
                    new_context,
                    now,
                    &mut sends,
                    &mut new_links,
                );
                if old_links != new_links {
                    changed = true;
                    break 'panes;
                }
            }
        }
        old_links.clear();
        new_links.clear();
        self.previous_links = old_links;
        self.links = new_links;
        changed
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
        let mut sends = MAX_PATH_LOOKUPS_PER_FRAME;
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
                let context = row_context(area, y, |x, y| {
                    frame.cells.get(usize::from(y) * width + usize::from(x))
                });
                links.clear();
                self.row_links(cells, pane, context, now, &mut sends, &mut links);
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
    /// URLs link as found. Paths link only once the cache confirms them,
    /// longest first, and never while a longer overlapping candidate is
    /// unanswered: `b.txt` in `a b.txt` may be the tail of the real name.
    fn row_links(
        &mut self,
        cells: &[CellData],
        pane: &LinkPane,
        context: RowContext,
        now: Instant,
        sends: &mut usize,
        out: &mut Vec<RowLink>,
    ) {
        let Self {
            mode,
            home,
            cache,
            memo,
            text,
            char_cells,
            candidates,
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
        candidates.clear();
        for span in spans {
            let start = char_cells[span.start];
            let last = char_cells[span.end - 1];
            let end = (last + cells[last].symbol.width().max(1)).min(cells.len());
            // No soft-wrap flag: a span at an edge may be half of a longer one.
            if (start == 0 && context.from_above) || (end == cells.len() && context.into_below) {
                continue;
            }
            match &span.kind {
                SpanKind::Url(url) => out.push(RowLink {
                    start,
                    end,
                    uri: url.clone(),
                }),
                SpanKind::Path(path) => {
                    if !pane.local {
                        continue;
                    }
                    let (Some(cache), Some(absolute)) = (
                        cache.as_mut(),
                        resolve(path, home.as_deref(), pane.cwd.as_deref()),
                    ) else {
                        continue;
                    };
                    let lookup = cache.lookup_within(&absolute, now, sends);
                    let uri = (lookup == Lookup::Exists(true))
                        .then(|| file_uri(&absolute))
                        .flatten();
                    candidates.push(PathCandidate {
                        start,
                        end,
                        lookup,
                        uri,
                    });
                }
            }
        }
        candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.end - candidate.start));
        let urls = out.len();
        for index in 0..candidates.len() {
            let candidate = &candidates[index];
            let overlaps =
                |start: usize, end: usize| candidate.start < end && start < candidate.end;
            let Some(uri) = candidate.uri.as_ref() else {
                continue;
            };
            if out.iter().any(|link| overlaps(link.start, link.end))
                || candidates[..index].iter().any(|longer| {
                    longer.lookup == Lookup::Pending && overlaps(longer.start, longer.end)
                })
            {
                continue;
            }
            out.push(RowLink {
                start: candidate.start,
                end: candidate.end,
                uri: uri.clone(),
            });
        }
        out[urls..].sort_by_key(|link| link.start);
    }
}

/// Clears every hyperlink inside `covered`, so a pane link under an overlay
/// cannot be clicked through it: overlays redraw over pane cells and keep
/// their links wherever the symbol matches (often blanks). `popup` is the
/// pane popup's inner rect with the count of leading `covered` rects that
/// spare it, so the popup's own links survive everything but later chrome.
pub(crate) fn clear_covered_links(
    frame: &mut FrameData,
    covered: &[Rect],
    popup: Option<(usize, Rect)>,
) {
    let bounds = Rect::new(0, 0, frame.width, frame.height);
    let width = usize::from(frame.width);
    for (index, rect) in covered.iter().enumerate() {
        let keep = popup.and_then(|(spared, inner)| (index < spared).then_some(inner));
        let area = rect.intersection(bounds);
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                if keep.is_some_and(|keep| keep.contains((x, y).into())) {
                    continue;
                }
                if let Some(cell) = frame.cells.get_mut(usize::from(y) * width + usize::from(x)) {
                    cell.hyperlink = None;
                }
            }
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

/// `file://` URI for an absolute path on this OS.
fn file_uri(path: &Path) -> Option<String> {
    file_uri_from(path.to_str()?, cfg!(windows))
}

/// `file://` URI for absolute `path`. Every byte outside the unreserved path
/// set is percent-encoded, so `#`, `%`, `?` and spaces stay in the name. With
/// `windows`, backslashes are separators: `C:\x` gives `file:///C:/x` and the
/// UNC `\\server\share\x` gives `file://server/share/x`.
fn file_uri_from(path: &str, windows: bool) -> Option<String> {
    let (authority, rest) = if windows {
        let slashed = path.replace('\\', "/");
        let slashed = if let Some(unc) = slashed.strip_prefix("//?/UNC/") {
            format!("//{unc}")
        } else if let Some(local) = slashed.strip_prefix("//?/") {
            local.to_owned()
        } else {
            slashed
        };
        if let Some(unc) = slashed.strip_prefix("//") {
            let (server, share) = unc.split_once('/')?;
            if server.is_empty() || share.is_empty() {
                return None;
            }
            (server.to_owned(), format!("/{share}"))
        } else if slashed.as_bytes().get(1) == Some(&b':') {
            (String::new(), format!("/{slashed}"))
        } else {
            (String::new(), slashed)
        }
    } else {
        (String::new(), path.to_owned())
    };
    if !rest.starts_with('/') {
        return None;
    }
    let mut uri = String::with_capacity(rest.len() + authority.len() + 8);
    uri.push_str("file://");
    uri.push_str(&authority);
    for byte in rest.bytes() {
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

    /// Rows padded with blanks past the text, so no span touches the right
    /// edge (where it might wrap) unless a test asks for that.
    fn frame(lines: &[&str]) -> FrameData {
        let width = lines.iter().map(|line| line.width()).max().unwrap_or(0) + 4;
        let padded: Vec<String> = lines
            .iter()
            .map(|line| format!("{line}{}", " ".repeat(width - line.width())))
            .collect();
        frame_exact(&padded.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Rows exactly as wide as the widest line.
    fn frame_exact(lines: &[&str]) -> FrameData {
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
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let f = settle(&mut linker, &rx, &["gone.txt ~/a.md"], &["/home/demo/a.md"]);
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

    /// Applies, answers every queued path from `exists`, and applies again.
    fn settle(
        linker: &mut HostLinker,
        rx: &Receiver<PathBuf>,
        lines: &[&str],
        exists: &[&str],
    ) -> FrameData {
        let now = Instant::now();
        let mut f = frame(lines);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], now);
        let answers: Vec<(PathBuf, bool)> = rx
            .try_iter()
            .map(|path| {
                let found = exists.iter().any(|name| path == Path::new(name));
                (path, found)
            })
            .collect();
        linker.absorb(answers, now);
        let mut f = frame(lines);
        linker.apply(&mut f, &panes, &[], now);
        f
    }

    #[test]
    fn ls_one_links_whole_names_never_a_suffix() {
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let lines = ["a b.txt", "b.txt", "Makefile", "README"];
        let f = settle(
            &mut linker,
            &rx,
            &lines,
            &["/repo dir/a b.txt", "/repo dir/b.txt", "/repo dir/Makefile"],
        );
        for x in 0..7 {
            assert_eq!(
                link_at(&f, x, 0),
                Some("file:///repo%20dir/a%20b.txt"),
                "x={x}"
            );
        }
        assert_eq!(link_at(&f, 0, 1), Some("file:///repo%20dir/b.txt"));
        assert_eq!(link_at(&f, 7, 2), Some("file:///repo%20dir/Makefile"));
        assert_eq!(
            link_at(&f, 0, 3),
            None,
            "a name that does not exist stays plain"
        );
    }

    #[test]
    fn a_suffix_waits_while_a_longer_name_is_unanswered() {
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let now = Instant::now();
        let mut f = frame(&["a b.txt"]);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], now);
        let _ = rx.try_iter().count();
        // Only `b.txt` is answered; `a b.txt` is still in flight.
        linker.absorb(vec![(PathBuf::from("/repo dir/b.txt"), true)], now);
        let mut f = frame(&["a b.txt"]);
        linker.apply(&mut f, &panes, &[], now);
        assert_eq!(
            link_at(&f, 2, 0),
            None,
            "b.txt may be the tail of a longer name"
        );
    }

    #[test]
    fn cache_hits_do_not_spend_the_lookup_budget() {
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let lines = vec!["notes.txt"; MAX_PATH_LOOKUPS_PER_FRAME + 1];
        let f = settle(&mut linker, &rx, &lines, &["/repo dir/notes.txt"]);
        for y in 0..lines.len() as u16 {
            assert_eq!(
                link_at(&f, 0, y),
                Some("file:///repo%20dir/notes.txt"),
                "y={y}"
            );
        }
    }

    #[test]
    fn urls_touching_the_right_edge_are_not_linked() {
        // The pane is as wide as the first row: its URL may wrap onto row 2.
        let mut f = frame_exact(&[
            "https://a.example/xy",
            "zz/continued",
            "https://b.example/ .",
        ]);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], Instant::now());
        assert_eq!(link_at(&f, 0, 0), None);
        assert_eq!(link_at(&f, 0, 2), Some("https://b.example/"));
    }

    #[test]
    fn file_uris_encode_reserved_name_chars() {
        assert_eq!(
            file_uri_from("/r/n#1 %?.txt", false).as_deref(),
            Some("file:///r/n%231%20%25%3F.txt")
        );
    }

    #[test]
    fn windows_paths_become_file_uris_on_every_os() {
        assert_eq!(
            file_uri_from(r"\\server\share\x.txt", true).as_deref(),
            Some("file://server/share/x.txt")
        );
        assert_eq!(
            file_uri_from(r"C:\my dir\x.txt", true).as_deref(),
            Some("file:///C:/my%20dir/x.txt")
        );
        assert_eq!(
            file_uri_from(r"\\?\UNC\server\share\x.txt", true).as_deref(),
            Some("file://server/share/x.txt")
        );
        assert_eq!(
            file_uri_from(r"\\?\C:\x.txt", true).as_deref(),
            Some("file:///C:/x.txt")
        );
        assert_eq!(
            file_uri_from(r"/a\b", false).as_deref(),
            Some("file:///a%5Cb")
        );
    }

    #[test]
    fn only_pane_rows_are_scanned() {
        let mut f = frame(&["https://chrome.example/ https://pane.example/"]);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let mut panes = [pane(&f, true)];
        panes[0].inner = Rect::new(24, 0, f.width - 24, 1);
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
