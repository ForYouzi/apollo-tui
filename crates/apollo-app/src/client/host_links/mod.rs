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

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

pub(crate) use cache::{Lookup, PathCache};
use scan::{never_stat, scan_row, LinkSpan, SpanKind};
pub(crate) use worker::{loop_sender, spawn as spawn_worker};

use crate::config::LinkDetectConfig;
use crate::protocol::{CellData, FrameData, PaneSurfacePatchRow};

/// Distinct row texts remembered with their spans; cleared when full.
const MEMO_CAP: usize = 2048;
/// Most path checks queued per frame; cache hits are free, and paths past
/// the budget stay plain until a later frame.
const MAX_PATH_LOOKUPS_PER_FRAME: usize = 2048;
/// Most distinct path candidates one pane may look up per frame; the rest
/// stay plain and are never queried. Rows are taken bottom up, so the newest
/// output keeps its links.
const PANE_PATH_CAP: usize = 512;
/// Most distinct path candidates per frame: half the cache, so one frame's
/// working set always stays cached and an unchanged frame queries nothing.
const FRAME_PATH_CAP: usize = cache::CAPACITY / 2;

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
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// A path span with its existence answer, in cell offsets. A candidate
/// that was not looked up (over the caps, or unresolvable) stays `Pending`,
/// so it never links and still blocks shorter overlapping candidates.
#[derive(Clone)]
struct PathCandidate {
    start: usize,
    end: usize,
    path: Option<PathBuf>,
    admitted: bool,
    lookup: Lookup,
    uri: Option<String>,
}

/// A visible row with path candidates, kept so a worker answer can tell
/// whether it changes what that row links.
struct RowRecord {
    /// `(pane inner x, row y)`.
    key: (u16, u16),
    urls: Vec<RowLink>,
    candidates: Vec<PathCandidate>,
    links: Vec<RowLink>,
}

/// Per-frame lookup bounds.
struct Budget {
    sends: usize,
    seen: HashSet<PathBuf>,
    pane_new: usize,
    /// An admitted path could not be queued (queue full or no sends left).
    deferred: bool,
}

impl Budget {
    fn new() -> Self {
        Self {
            sends: MAX_PATH_LOOKUPS_PER_FRAME,
            seen: HashSet::new(),
            pane_new: 0,
            deferred: false,
        }
    }

    fn start_pane(&mut self) {
        self.pane_new = 0;
    }

    /// Whether `path` may be looked up: already counted this frame, or
    /// within both the pane and the frame caps.
    fn admit(&mut self, path: &Path) -> bool {
        if self.seen.contains(path) {
            return true;
        }
        if self.pane_new >= PANE_PATH_CAP || self.seen.len() >= FRAME_PATH_CAP {
            return false;
        }
        self.seen.insert(path.to_path_buf());
        self.pane_new += 1;
        true
    }
}

/// Picks the path links of a row into `out`, which holds its URL links:
/// longest existing candidate first, never overlapping a link, and never
/// while a longer overlapping candidate is unanswered (`b.txt` in `a b.txt`
/// may be the tail of the real name).
fn select_links(out: &mut Vec<RowLink>, candidates: &mut [PathCandidate]) {
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.end - candidate.start));
    let urls = out.len();
    for index in 0..candidates.len() {
        let candidate = &candidates[index];
        let overlaps = |start: usize, end: usize| candidate.start < end && start < candidate.end;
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

/// Cell offsets `start..end` covering chars `from..to` of a row.
fn cell_bounds(cells: &[CellData], char_cells: &[usize], from: usize, to: usize) -> (usize, usize) {
    let start = char_cells[from];
    let last = char_cells[to - 1];
    (
        start,
        (last + cells[last].symbol.width().max(1)).min(cells.len()),
    )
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
    // A wide char ending the row above leaves its spacer in the last cell.
    let wide_end =
        |y: u16| right > area.x && cell(right - 1, y).is_some_and(|cell| cell.symbol.width() > 1);
    RowContext {
        from_above: y > area.top() && (!blank(cell(right, y - 1)) || wide_end(y - 1)),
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
    /// Rows of the last presented frame that have path candidates.
    rows: Vec<RowRecord>,
    /// The last frame left admitted paths unqueued; the next answers must
    /// bring a frame so they get queued (an idle screen sends no frame).
    deferred: bool,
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
            rows: Vec::new(),
            deferred: false,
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
        let mut budget = Budget::new();
        let mut old_links = std::mem::take(&mut self.previous_links);
        let mut new_links = std::mem::take(&mut self.links);
        let mut staged: Vec<((u16, u16), Option<RowRecord>)> = Vec::new();
        let mut changed = false;
        'panes: for pane in panes {
            budget.start_pane();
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
                    &mut budget,
                    &mut old_links,
                );
                let new_context = row_context(area, y, new_cell);
                let urls = self.row_links(
                    new_cells,
                    pane,
                    new_context,
                    now,
                    &mut budget,
                    &mut new_links,
                );
                if old_links != new_links {
                    changed = true;
                    break 'panes;
                }
                let key = (area.x, y);
                let record = (!self.candidates.is_empty()).then(|| RowRecord {
                    key,
                    urls: new_links[..urls].to_vec(),
                    candidates: self.candidates.clone(),
                    links: new_links.clone(),
                });
                staged.push((key, record));
            }
        }
        old_links.clear();
        new_links.clear();
        self.previous_links = old_links;
        self.links = new_links;
        self.deferred |= budget.deferred;
        if !changed {
            // The patch path presents these rows: keep their records current.
            for (key, record) in staged {
                self.rows.retain(|row| row.key != key);
                self.rows.extend(record);
            }
        }
        changed
    }

    /// Stores worker answers. True only when an answer changes what a row of
    /// the last presented frame links, so idle panes never repaint.
    pub(crate) fn absorb(&mut self, results: Vec<(PathBuf, bool)>, now: Instant) -> bool {
        let Some(cache) = self.cache.as_mut() else {
            return false;
        };
        let answered: HashSet<PathBuf> = results.iter().map(|(path, _)| path.clone()).collect();
        let answers_changed = cache.absorb(results, now);
        if self.deferred {
            // The queue has room again: a frame queues the paths left out.
            return true;
        }
        if !answers_changed {
            return false;
        }
        let mut changed = false;
        for row in &mut self.rows {
            if !row.candidates.iter().any(|candidate| {
                candidate
                    .path
                    .as_ref()
                    .is_some_and(|path| answered.contains(path))
            }) {
                continue;
            }
            for candidate in &mut row.candidates {
                if let (true, Some(path)) = (candidate.admitted, candidate.path.as_ref()) {
                    candidate.lookup = cache.peek(path);
                    candidate.uri = (candidate.lookup == Lookup::Exists(true))
                        .then(|| file_uri(path))
                        .flatten();
                }
            }
            let mut links = row.urls.clone();
            select_links(&mut links, &mut row.candidates);
            if links != row.links {
                row.links = links;
                changed = true;
            }
        }
        changed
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
        let mut budget = Budget::new();
        let mut links = std::mem::take(&mut self.links);
        self.rows.clear();
        for pane in panes {
            budget.start_pane();
            let area = pane.inner.intersection(bounds);
            if area.is_empty() {
                continue;
            }
            for y in (area.top()..area.bottom()).rev() {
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
                let urls = self.row_links(cells, pane, context, now, &mut budget, &mut links);
                if !self.candidates.is_empty() {
                    self.rows.push(RowRecord {
                        key: (area.x, y),
                        urls: links[..urls].to_vec(),
                        candidates: self.candidates.clone(),
                        links: links.clone(),
                    });
                }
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
        self.deferred = budget.deferred;
    }

    /// Links detected on one pane row of `cells` (the row's inner slice) go
    /// to `out`, URLs first; returns how many are URLs. Path candidates are
    /// left in `self.candidates`. A span whose text as printed (before
    /// punctuation is trimmed) touches a pane edge where the text may wrap is
    /// skipped: the real target may be longer.
    fn row_links(
        &mut self,
        cells: &[CellData],
        pane: &LinkPane,
        context: RowContext,
        now: Instant,
        budget: &mut Budget,
        out: &mut Vec<RowLink>,
    ) -> usize {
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
        candidates.clear();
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
            return 0;
        }
        if !memo.contains_key(text.as_str()) {
            if memo.len() >= MEMO_CAP {
                memo.clear();
            }
            memo.insert(text.clone(), scan_row(text, *mode));
        }
        let Some(spans) = memo.get(text.as_str()) else {
            return 0;
        };
        for span in spans {
            let (start, end) = cell_bounds(cells, char_cells, span.start, span.end);
            let (raw_start, raw_end) = cell_bounds(cells, char_cells, span.raw_start, span.raw_end);
            // No soft-wrap flag: a span at an edge may be half of a longer one.
            if (raw_start == 0 && context.from_above)
                || (raw_end == cells.len() && context.into_below)
            {
                continue;
            }
            match &span.kind {
                SpanKind::Url(url) => out.push(RowLink {
                    start,
                    end,
                    uri: url.clone(),
                }),
                SpanKind::Path(path) => {
                    let Some(cache) = cache.as_mut().filter(|_| pane.local) else {
                        continue;
                    };
                    let path = resolve(path, home.as_deref(), pane.cwd.as_deref());
                    let admitted = path.as_deref().is_some_and(|path| budget.admit(path));
                    let lookup = match path.as_deref() {
                        Some(path) if admitted => {
                            let lookup = cache.lookup_within(path, now, &mut budget.sends);
                            budget.deferred |= !cache.tracks(path);
                            lookup
                        }
                        _ => Lookup::Pending,
                    };
                    let uri = match path.as_deref() {
                        Some(path) if lookup == Lookup::Exists(true) => file_uri(path),
                        _ => None,
                    };
                    candidates.push(PathCandidate {
                        start,
                        end,
                        path,
                        admitted,
                        lookup,
                        uri,
                    });
                }
            }
        }
        let urls = out.len();
        select_links(out, candidates);
        urls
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
/// cleaned of `.` parts. Never touches the filesystem. UNC and device paths
/// (from the text, the cwd or home) are refused: they are never checked.
fn resolve(path: &str, home: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    let joined = if let Some(rest) = path.strip_prefix("~/") {
        home?.join(rest)
    } else if Path::new(path).has_root() {
        PathBuf::from(path)
    } else {
        cwd?.join(path)
    };
    if never_stat(joined.to_str()?, cfg!(windows)) {
        return None;
    }
    let cleaned: PathBuf = joined.components().collect();
    cleaned.has_root().then_some(cleaned)
}

/// `file://` URI for an absolute path on this OS.
fn file_uri(path: &Path) -> Option<String> {
    file_uri_from(path.to_str()?, cfg!(windows))
}

/// `file://` URI for a folder reported to the host (OSC 7).
pub(crate) fn file_uri_for_host(path: &Path) -> Option<String> {
    file_uri(path)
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
    // A file URI's authority must be an ASCII host: a UNC server name like
    // `büro` cannot be written as one without IDNA, so it gets no URI.
    if !rest.starts_with('/')
        || !authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
    {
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
            "Compiling apollo v0.9.5 (/repo dir) in 1.2s at 12:34",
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
            // A loaded parallel suite can stall any thread for seconds, so the
            // budget gates only when asked (APOLLO_LINKER_BUDGET=1, run alone);
            // otherwise the timing is reported. Release is far lower.
            if std::env::var_os("APOLLO_LINKER_BUDGET").is_some() {
                assert!(
                    warm_time < std::time::Duration::from_millis(25),
                    "warm linker frame took {warm_time:?}"
                );
            }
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
        // A non-ASCII server name cannot be a file URI authority.
        assert_eq!(file_uri_from("\\\\b\u{fc}ro\\share\\dir", true), None);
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
    fn idle_frames_send_no_queries_and_no_presents() {
        const DIGITS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
        let word = |index: usize| -> String {
            [index / 1296, index / 36 % 36, index % 36]
                .iter()
                .map(|&digit| char::from(DIGITS[digit]))
                .collect()
        };
        let lines: Vec<String> = (0..100)
            .map(|row| {
                let cells: Vec<String> = (0..49).map(|col| word(row * 49 + col)).collect();
                format!("{:<250}", cells.join("  "))
            })
            .collect();
        let base = frame_exact(&lines.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!((base.width, base.height), (250, 100));
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let panes = [pane(&base, true)];
        let now = Instant::now();
        let mut queried = std::collections::HashSet::new();
        let mut converged = false;
        for _ in 0..64 {
            let mut f = base.clone();
            linker.apply(&mut f, &panes, &[], now);
            let mut answered = 0;
            loop {
                let batch: Vec<PathBuf> = rx.try_iter().collect();
                if batch.is_empty() {
                    break;
                }
                answered += batch.len();
                queried.extend(batch.iter().cloned());
                // While admitted paths wait for queue room, answers ask for
                // a frame; once all are queued, a miss changes nothing.
                let answers = batch.into_iter().map(|path| (path, false)).collect();
                linker.absorb(answers, now);
            }
            if answered == 0 {
                converged = true;
                break;
            }
        }
        assert!(converged, "warm-up never settled");
        assert!(!queried.is_empty());
        assert!(
            queried.len() <= PANE_PATH_CAP,
            "{} paths queried",
            queried.len()
        );
        for _ in 0..20 {
            let mut f = base.clone();
            linker.apply(&mut f, &panes, &[], now);
            assert!(rx.try_recv().is_err(), "an unchanged frame queried a path");
        }
    }

    #[test]
    fn prose_words_never_link_but_ls_cells_do() {
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let f = settle(
            &mut linker,
            &rx,
            &["Building target for release", "src  target  docs"],
            &["/repo dir/target"],
        );
        assert_eq!(link_at(&f, 9, 0), None);
        assert_eq!(link_at(&f, 5, 1), Some("file:///repo%20dir/target"));
    }

    #[test]
    fn a_url_cut_after_its_punctuation_by_the_edge_stays_plain() {
        let mut f = frame_exact(&["https://example.org/a?", "page=2"]);
        assert_eq!(f.width, 22);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], Instant::now());
        assert_eq!(link_at(&f, 0, 0), None);
    }

    #[test]
    fn double_slash_cwds_and_paths_are_never_queried() {
        let mut f = frame(&["notes.txt", "//srv/x.txt", r"\\srv\share\x.txt"]);
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let mut panes = [pane(&f, true)];
        panes[0].cwd = Some(PathBuf::from("//server/share"));
        linker.apply(&mut f, &panes, &[], Instant::now());
        let queried: Vec<PathBuf> = rx.try_iter().collect();
        assert!(queried.is_empty(), "{queried:?}");
    }

    #[test]
    fn absorb_asks_for_a_present_only_when_a_visible_row_changes() {
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let now = Instant::now();
        let mut f = frame(&["notes.txt"]);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], now);
        let notes = PathBuf::from("/repo dir/notes.txt");
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![notes.clone()]);
        assert!(
            !linker.absorb(vec![(PathBuf::from("/elsewhere"), true)], now),
            "a path no visible row uses"
        );
        assert!(
            linker.absorb(vec![(notes.clone(), true)], now),
            "notes.txt now links"
        );
        assert!(
            !linker.absorb(vec![(notes.clone(), true)], now),
            "same answer"
        );
        assert!(
            linker.absorb(vec![(notes.clone(), false)], now),
            "the link goes away"
        );
        assert!(
            !linker.absorb(vec![(notes, false)], now),
            "a miss stays a miss"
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
    fn a_wide_char_ending_the_row_above_may_wrap_into_this_row() {
        // 8 columns: `./abcd界` fills row 0, its spacer is the last cell.
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let f = settle(
            &mut linker,
            &rx,
            &["./abcd界", "file.rs "],
            &["/repo dir/file.rs"],
        );
        assert_eq!(f.width, 12);
        let mut f = frame_exact(&["./abcd界", "file.rs "]);
        assert_eq!(f.width, 8);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], Instant::now());
        assert_eq!(link_at(&f, 0, 1), None, "file.rs may be the tail of row 0");
    }

    #[test]
    fn answers_bring_a_frame_while_paths_wait_for_queue_room() {
        // 300 distinct names in one pane: the 256-slot queue cannot take
        // them all, so the answers must bring a frame for the rest.
        let lines: Vec<String> = (0..300).map(|i| format!("f{i:03}.txt")).collect();
        let rows: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut base = frame(&rows);
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let panes = [pane(&base, true)];
        let now = Instant::now();
        linker.apply(&mut base, &panes, &[], now);
        let first: Vec<PathBuf> = rx.try_iter().collect();
        assert_eq!(first.len(), 256);
        let answers = first.into_iter().map(|path| (path, false)).collect();
        assert!(
            linker.absorb(answers, now),
            "paths still wait for the queue: present a frame"
        );
        let mut f = frame(&rows);
        linker.apply(&mut f, &panes, &[], now);
        let rest: Vec<PathBuf> = rx.try_iter().collect();
        assert_eq!(rest.len(), 44);
        let answers = rest.into_iter().map(|path| (path, false)).collect();
        assert!(
            !linker.absorb(answers, now),
            "everything answered, nothing changed"
        );
    }

    #[test]
    fn wide_spacers_are_skipped_and_linked_with_their_char() {
        let mut f = frame(&["日本 https://a.example/x 日"]);
        let (mut linker, _rx) = linker(LinkDetectConfig::Urls);
        let panes = [pane(&f, true)];
        linker.apply(&mut f, &panes, &[], Instant::now());
        // `日本` takes cols 0..=3, so the URL is cols 5..=23; URLs are ASCII.
        assert_eq!(link_at(&f, 4, 0), None);
        for x in 5..24 {
            assert_eq!(link_at(&f, x, 0), Some("https://a.example/x"), "x={x}");
        }
        assert_eq!(link_at(&f, 24, 0), None);
    }
}
