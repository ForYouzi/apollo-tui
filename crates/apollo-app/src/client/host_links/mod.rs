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
use std::sync::Arc;
use std::time::Instant;

use ratatui::layout::Rect;

pub(crate) use cache::{Lookup, PathCache};
pub(crate) use scan::{never_stat, path_in_word};
use scan::{scan_row, LinkSpan, SpanKind};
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowContext {
    /// The row above ends in a non-blank cell at the right edge.
    from_above: bool,
    /// This is the last row, or the row below starts non-blank.
    into_below: bool,
}

/// A path span with its existence answer, in cell offsets. A candidate
/// that was not looked up (over the caps, or unresolvable) stays `Pending`,
/// so it never links and still blocks shorter overlapping candidates.
#[derive(Debug, Clone)]
struct PathCandidate {
    start: usize,
    end: usize,
    path: Option<PathBuf>,
    admitted: bool,
    lookup: Lookup,
    uri: Option<String>,
}

/// What one pane row links, and everything that decided it. Kept for the rows of
/// the last frame: a worker answer updates it, and output that scrolls shows the
/// same row again one line higher, where it need not be worked out again.
#[derive(Debug, Clone)]
struct RowScan {
    text: String,
    /// The cell of each char of `text`; `None` while every cell holds one char.
    char_cells: Option<Vec<usize>>,
    width: usize,
    context: RowContext,
    urls: Vec<RowLink>,
    candidates: Vec<PathCandidate>,
    links: Vec<RowLink>,
    /// How long the path answers hold; `None` while one is missing.
    fresh: Option<Fresh>,
}

#[derive(Debug, Clone, Copy)]
struct Fresh {
    /// The first answer to expire; `None` for a row without path candidates.
    until: Option<Instant>,
    /// `PathCache::evictions` when the answers were read.
    evictions: u64,
}

/// The scans of one pane's rows, from its first row down.
type PaneRows = Vec<Option<Arc<RowScan>>>;

/// Per-frame lookup bounds.
struct Budget {
    sends: usize,
    seen: HashSet<PathBuf>,
    pane_new: usize,
    /// An admitted path could not be queued (queue full or no sends left).
    deferred: bool,
    /// Reused rows of this pane whose paths are not in `seen` yet, and how many they may
    /// add. Hashing a path is most of the cost of a row, so it waits until these rows
    /// could reach a cap, or until another pane starts.
    reused: Vec<Arc<RowScan>>,
    uncounted: usize,
}

impl Budget {
    fn new() -> Self {
        Self {
            sends: MAX_PATH_LOOKUPS_PER_FRAME,
            seen: HashSet::new(),
            pane_new: 0,
            deferred: false,
            reused: Vec::new(),
            uncounted: 0,
        }
    }

    fn start_pane(&mut self) {
        self.count_reused();
        self.pane_new = 0;
    }

    /// Whether `paths` more paths fit both caps, even if none was seen before.
    fn surely_fits(&self, paths: usize) -> bool {
        self.pane_new + self.uncounted + paths <= PANE_PATH_CAP
            && self.seen.len() + self.uncounted + paths <= FRAME_PATH_CAP
    }

    /// Counts the reused rows' distinct paths.
    fn count_reused(&mut self) {
        for scan in std::mem::take(&mut self.reused) {
            for path in scan.candidates.iter().filter_map(|c| c.path.as_ref()) {
                if !self.seen.contains(path) {
                    self.seen.insert(path.clone());
                    self.pane_new += 1;
                }
            }
        }
        self.uncounted = 0;
    }

    /// Whether `path` may be looked up: already counted this frame, or
    /// within both the pane and the frame caps.
    fn admit(&mut self, path: &Path) -> bool {
        if self.seen.contains(path) {
            return true;
        }
        if !self.surely_fits(1) {
            self.count_reused();
            if self.seen.contains(path) {
                return true;
            }
            if !self.surely_fits(1) {
                return false;
            }
        }
        self.seen.insert(path.to_path_buf());
        self.pane_new += 1;
        true
    }

    /// Whether every path of `scan` surely fits the caps. Near a cap the row is looked up
    /// again instead, which admits its paths one by one in their own order.
    fn admit_reused(&mut self, scan: &Arc<RowScan>) -> bool {
        let paths = scan.candidates.len();
        if !self.surely_fits(paths) {
            self.count_reused();
            if !self.surely_fits(paths) {
                return false;
            }
        }
        if paths > 0 {
            self.reused.push(scan.clone());
            self.uncounted += paths;
        }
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
fn cell_bounds(
    cells: &[&CellData],
    char_cells: &[usize],
    from: usize,
    to: usize,
) -> (usize, usize) {
    let start = char_cells[from];
    let last = char_cells[to - 1];
    (
        start,
        (last + cells[last].symbol_width().max(1)).min(cells.len()),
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
        |y: u16| right > area.x && cell(right - 1, y).is_some_and(|cell| cell.symbol_width() > 1);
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
    /// The panes of the last presented frame, and the scans of their rows.
    panes: Vec<LinkPane>,
    rows: Vec<PaneRows>,
    /// The last frame left admitted paths unqueued; the next answers must
    /// bring a frame so they get queued (an idle screen sends no frame).
    deferred: bool,
    #[cfg(test)]
    scans: usize,
    /// Work every row out again, as the reference that reuse is compared with.
    #[cfg(test)]
    without_reuse: bool,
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
                    tracing::error!(
                        "cannot look for the files of links, only URLs open: {}",
                        crate::logging::known(&error)
                    );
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
            panes: Vec::new(),
            rows: Vec::new(),
            deferred: false,
            #[cfg(test)]
            scans: 0,
            #[cfg(test)]
            without_reuse: false,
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
        if self.panes != panes {
            // Every row may link elsewhere now, and a patch cannot repaint them all.
            return true;
        }
        let width = usize::from(last.width);
        let mut patched: Vec<(u16, Vec<&CellData>)> = Vec::new();
        for row in rows {
            let start = usize::from(row.y) * width;
            let Some(old) = last.cells.get(start..start + width) else {
                return true;
            };
            let index = match patched.iter().position(|(y, _)| *y == row.y) {
                Some(index) => index,
                None => {
                    patched.push((row.y, old.iter().collect()));
                    patched.len() - 1
                }
            };
            let line = &mut patched[index].1;
            for (offset, cell) in row.cells.iter().enumerate() {
                let Some(target) = line.get_mut(usize::from(row.x) + offset) else {
                    return true;
                };
                *target = cell;
            }
        }
        // Sorted for the lookups below; a patch can touch every row of a pane.
        patched.sort_unstable_by_key(|(y, _)| *y);
        let patched_row = |y: u16| {
            let index = patched.binary_search_by_key(&y, |(row, _)| *row).ok()?;
            Some(&patched[index].1)
        };
        let old_cell = |x: u16, y: u16| last.cells.get(usize::from(y) * width + usize::from(x));
        let new_cell = |x: u16, y: u16| match patched_row(y) {
            Some(line) => line.get(usize::from(x)).copied(),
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
        let mut staged: Vec<(usize, usize, Arc<RowScan>)> = Vec::new();
        let mut old_cells: Vec<&CellData> = Vec::new();
        let mut changed = false;
        'panes: for (index, pane) in panes.iter().enumerate() {
            budget.start_pane();
            let area = pane.inner.intersection(bounds);
            let known = self.rows.get(index).cloned().unwrap_or_default();
            for &y in affected
                .iter()
                .filter(|&&y| y >= area.top() && y < area.bottom())
            {
                let start = usize::from(area.x);
                let end = start + usize::from(area.width);
                let old_row = usize::from(y) * width;
                let row = usize::from(y - area.top());
                old_cells.clear();
                old_cells.extend(&last.cells[old_row + start..old_row + end]);
                let old_context = row_context(area, y, old_cell);
                self.read_row(&old_cells);
                // What the screen shows now was decided by this very scan.
                let shown = known
                    .get(row)
                    .and_then(Option::as_ref)
                    .filter(|scan| self.same_row(scan, old_cells.len(), old_context))
                    .cloned();
                let old = shown
                    .unwrap_or_else(|| self.scan(&old_cells, pane, old_context, now, &mut budget));
                let new_context = row_context(area, y, new_cell);
                let new_cells = match patched_row(y) {
                    Some(line) => {
                        self.read_row(&line[start..end]);
                        &line[start..end]
                    }
                    None => &old_cells,
                };
                let new = self
                    .reusable(&known, row, new_cells.len(), new_context, now)
                    .filter(|scan| budget.admit_reused(scan))
                    .unwrap_or_else(|| self.scan(new_cells, pane, new_context, now, &mut budget));
                if old.links != new.links {
                    changed = true;
                    break 'panes;
                }
                staged.push((index, row, new));
            }
        }
        self.deferred |= budget.deferred;
        if !changed {
            // The patch path presents these rows: keep their scans current.
            for (pane, row, scan) in staged {
                if let Some(kept) = self.rows.get_mut(pane).and_then(|rows| rows.get_mut(row)) {
                    *kept = Some(scan);
                }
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
        for scan in self.rows.iter_mut().flatten().flatten() {
            if !scan.candidates.iter().any(|candidate| {
                candidate
                    .path
                    .as_ref()
                    .is_some_and(|path| answered.contains(path))
            }) {
                continue;
            }
            let scan = Arc::make_mut(scan);
            // The answers now have other ages; the next look works them out.
            scan.fresh = None;
            for candidate in &mut scan.candidates {
                if let (true, Some(path)) = (candidate.admitted, candidate.path.as_ref()) {
                    candidate.lookup = cache.peek(path);
                    candidate.uri = (candidate.lookup == Lookup::Exists(true))
                        .then(|| file_uri(path))
                        .flatten();
                }
            }
            let mut links = scan.urls.clone();
            select_links(&mut links, &mut scan.candidates);
            if links != scan.links {
                scan.links = links;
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
        let known = std::mem::take(&mut self.rows);
        let known = if self.panes == panes {
            known
        } else {
            self.panes = panes.to_vec();
            Vec::new()
        };
        for (index, pane) in panes.iter().enumerate() {
            budget.start_pane();
            let area = pane.inner.intersection(bounds);
            let known = known.get(index).map(Vec::as_slice).unwrap_or_default();
            let mut rows: PaneRows = vec![None; usize::from(area.height)];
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
                let cells: Vec<&CellData> = cells.iter().collect();
                self.read_row(&cells);
                let row = usize::from(y - area.top());
                let scan = self
                    .reusable(known, row, cells.len(), context, now)
                    .filter(|scan| budget.admit_reused(scan))
                    .unwrap_or_else(|| self.scan(&cells, pane, context, now, &mut budget));
                for link in &scan.links {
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
                            frame.hyperlinks.push(link.uri.clone());
                            frame.hyperlinks.len() - 1
                        }
                    } as u32;
                    for cell in cells {
                        cell.hyperlink = Some(index);
                    }
                }
                rows[row] = Some(scan);
            }
            self.rows.push(rows);
        }
        self.deferred = budget.deferred;
    }

    /// Reads the text of a row into `self.text`, and which cell each char is in.
    /// A wide char's spacer cells add no chars. Pane frames mark them with an empty
    /// symbol and ratatui round trips with a blank, so skip by the wide char's
    /// display width, as the encoder does.
    fn read_row(&mut self, cells: &[&CellData]) {
        self.text.clear();
        self.char_cells.clear();
        let mut spacers = 0usize;
        for (offset, cell) in cells.iter().enumerate() {
            if spacers > 0 {
                spacers -= 1;
                continue;
            }
            for ch in cell.symbol.chars() {
                self.text.push(ch);
                self.char_cells.push(offset);
            }
            spacers = cell.symbol_width().saturating_sub(1);
        }
    }

    /// Whether `scan` is of a row like the one just read, cell for cell.
    fn same_row(&self, scan: &RowScan, width: usize, context: RowContext) -> bool {
        scan.context == context
            && scan.width == width
            && scan.text == self.text
            && match &scan.char_cells {
                Some(char_cells) => *char_cells == self.char_cells,
                None => one_char_per_cell(&self.char_cells),
            }
    }

    /// A scan of the row just read whose path answers still hold: from the same
    /// place, from one line lower (where scrolling took it from), or from elsewhere
    /// in the pane.
    fn reusable(
        &self,
        known: &[Option<Arc<RowScan>>],
        row: usize,
        width: usize,
        context: RowContext,
        now: Instant,
    ) -> Option<Arc<RowScan>> {
        #[cfg(test)]
        if self.without_reuse {
            return None;
        }
        let evictions = self.cache.as_ref().map_or(0, PathCache::evictions);
        let near = known.iter().skip(row).take(2);
        near.chain(known)
            .flatten()
            .find(|scan| {
                scan.fresh.is_some_and(|fresh| {
                    fresh
                        .until
                        .is_none_or(|until| now < until && fresh.evictions == evictions)
                }) && self.same_row(scan, width, context)
            })
            .cloned()
    }

    /// Works out the links of the row just read, whose cells are `cells` (the row's
    /// inner slice). A span whose text as printed (before punctuation is trimmed)
    /// touches a pane edge where the text may wrap is skipped: the real target may
    /// be longer.
    fn scan(
        &mut self,
        cells: &[&CellData],
        pane: &LinkPane,
        context: RowContext,
        now: Instant,
        budget: &mut Budget,
    ) -> Arc<RowScan> {
        #[cfg(test)]
        {
            self.scans += 1;
        }
        let Self {
            mode,
            home,
            cache,
            memo,
            text,
            char_cells,
            ..
        } = self;
        let mut urls = Vec::new();
        let mut candidates: Vec<PathCandidate> = Vec::new();
        let plain = text.bytes().all(|byte| byte == b' ')
            || (*mode == LinkDetectConfig::Urls && !text.contains("://"));
        if !plain && !memo.contains_key(text.as_str()) {
            if memo.len() >= MEMO_CAP {
                memo.clear();
            }
            memo.insert(text.clone(), scan_row(text, *mode));
        }
        let spans = memo
            .get(text.as_str())
            .filter(|_| !plain)
            .map(Vec::as_slice)
            .unwrap_or_default();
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
                SpanKind::Url(url) => urls.push(RowLink {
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
        let fresh = match cache.as_ref().filter(|_| !candidates.is_empty()) {
            None => Some(Fresh {
                until: None,
                evictions: 0,
            }),
            // A name that is no path at all has no answer to wait for.
            Some(cache) => candidates
                .iter()
                .filter_map(|candidate| Some((candidate, candidate.path.as_deref()?)))
                .try_fold(None, |until: Option<Instant>, (candidate, path)| {
                    let expires = cache.answer_expires(path).filter(|_| candidate.admitted)?;
                    Some(Some(until.map_or(expires, |until| until.min(expires))))
                })
                .map(|until| Fresh {
                    until,
                    evictions: cache.evictions(),
                }),
        };
        let mut links = urls.clone();
        select_links(&mut links, &mut candidates);
        Arc::new(RowScan {
            text: text.clone(),
            char_cells: (!one_char_per_cell(char_cells)).then(|| char_cells.clone()),
            width: cells.len(),
            context,
            urls,
            candidates,
            links,
            fresh,
        })
    }
}

fn one_char_per_cell(char_cells: &[usize]) -> bool {
    char_cells
        .iter()
        .enumerate()
        .all(|(char, cell)| char == *cell)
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
    use unicode_width::UnicodeWidthStr;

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
            "see https://github.com/apollo-dev-tools/apollo-tui/issues/1 for details",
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

    /// `rows` as one patch that turns `last` into `next` (both one pane wide).
    fn patch(last: &FrameData, next: &FrameData) -> Vec<PaneSurfacePatchRow> {
        let width = usize::from(last.width);
        (0..last.height)
            .filter_map(|y| {
                let row = usize::from(y) * width..(usize::from(y) + 1) * width;
                let same = last.cells[row.clone()]
                    .iter()
                    .zip(&next.cells[row.clone()])
                    .all(|(old, new)| old.symbol == new.symbol);
                (!same).then(|| PaneSurfacePatchRow {
                    x: 0,
                    y,
                    cells: next.cells[row].to_vec(),
                })
            })
            .collect()
    }

    /// Answers every queued path: names with `yes` exist.
    fn answer(linker: &mut HostLinker, rx: &Receiver<PathBuf>, now: Instant) -> bool {
        let answers: Vec<_> = rx
            .try_iter()
            .map(|path| {
                // A name with the words around it is no file.
                let name = path.to_string_lossy();
                let exists = name.contains("yes") && !name.contains("see ");
                (path, exists)
            })
            .collect();
        linker.absorb(answers, now)
    }

    #[test]
    fn scrolled_rows_are_not_worked_out_again() {
        let lines: Vec<String> = (0..60)
            .map(|line| format!("line {line} wrote src/yes{line}.rs today"))
            .collect();
        let shown = |from: usize| {
            let rows: Vec<&str> = lines[from..from + 40].iter().map(String::as_str).collect();
            let rows: Vec<String> = rows.iter().map(|row| format!("{row:<60}")).collect();
            frame_exact(&rows.iter().map(String::as_str).collect::<Vec<_>>())
        };
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let now = Instant::now();
        let mut last = shown(0);
        let panes = [pane(&last, true)];
        linker.apply(&mut last, &panes, &[], now);
        answer(&mut linker, &rx, now);
        let mut last = shown(0);
        linker.apply(&mut last, &panes, &[], now);

        for step in 1..=10 {
            let next = shown(step);
            let before = linker.scans;
            linker.patch_needs_compose(&last, &patch(&last, &next), &panes, now);
            last = next;
            linker.apply(&mut last, &panes, &[], now);
            answer(&mut linker, &rx, now);
            assert!(
                linker.scans - before <= 4,
                "step {step} worked out {} rows",
                linker.scans - before
            );
        }
    }

    #[test]
    fn a_row_is_checked_again_when_its_answers_expire() {
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let start = Instant::now();
        let base = frame(&["see src/yes.rs here", "plain"]);
        let panes = [pane(&base, true)];
        linker.apply(&mut base.clone(), &panes, &[], start);
        answer(&mut linker, &rx, start);
        // Read late in the answer's life: the row must not get a life of its own.
        let late = start + cache::TTL - std::time::Duration::from_millis(1);
        linker.apply(&mut base.clone(), &panes, &[], late);
        assert!(rx.try_recv().is_err());
        linker.apply(&mut base.clone(), &panes, &[], start + cache::TTL);
        assert!(
            rx.try_recv().is_ok(),
            "an expired answer is asked for again"
        );
    }

    #[test]
    fn the_same_text_in_other_cells_is_another_row() {
        let (mut linker, _rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let now = Instant::now();
        let mut first = frame(&["https://a.example ok", "x"]);
        let panes = [pane(&first, true)];
        let mut moved = first.clone();
        // An empty cell adds no text but moves the link one cell to the right.
        moved.cells.insert(0, moved.cells[0].clone());
        moved.cells[0].symbol.clear();
        moved.cells.remove(usize::from(moved.width));
        linker.apply(&mut first, &panes, &[], now);
        assert!(linker.patch_needs_compose(&first, &patch(&first, &moved), &panes, now));
        linker.apply(&mut moved, &panes, &[], now);
        assert_eq!(link_at(&moved, 0, 0), None);
        assert_eq!(link_at(&moved, 17, 0), Some("https://a.example"));
    }

    #[test]
    fn stacked_panes_keep_their_own_links() {
        let (mut linker, rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let now = Instant::now();
        let base = frame(&["see src/yes.rs here", "", "see src/yes.rs here", ""]);
        let at = |y: u16, cwd: &str, local: bool| LinkPane {
            inner: Rect::new(0, y, base.width, 2),
            cwd: Some(PathBuf::from(cwd)),
            local,
        };
        for (panes, below) in [
            (
                [at(0, "/a", true), at(2, "/b", true)],
                Some("file:///b/src/yes.rs"),
            ),
            ([at(0, "/a", true), at(2, "/b", false)], None),
        ] {
            for _ in 0..2 {
                linker.apply(&mut base.clone(), &panes, &[], now);
                answer(&mut linker, &rx, now);
            }
            let mut shown = base.clone();
            linker.apply(&mut shown, &panes, &[], now);
            assert_eq!(link_at(&shown, 6, 0), Some("file:///a/src/yes.rs"));
            assert_eq!(link_at(&shown, 6, 2), below);
        }
    }

    #[test]
    fn a_patch_after_the_panes_changed_draws_the_whole_frame() {
        let (mut linker, _rx) = linker(LinkDetectConfig::UrlsAndPaths);
        let now = Instant::now();
        let mut last = frame(&["see src/yes.rs here", "plain"]);
        let mut panes = [pane(&last, true)];
        linker.apply(&mut last, &panes, &[], now);
        let next = frame(&["see src/yes.rs here", "other"]);
        assert!(!linker.patch_needs_compose(&last, &patch(&last, &next), &panes, now));
        panes[0].cwd = Some(PathBuf::from("/elsewhere"));
        assert!(linker.patch_needs_compose(&last, &patch(&last, &next), &panes, now));
        linker.apply(&mut last, &panes, &[], now);
        assert!(!linker.patch_needs_compose(&last, &patch(&last, &next), &panes, now));
    }

    /// Past the caps, which rows link depends on the order paths are counted in, and a path
    /// that two rows or panes show counts once. Reused rows must count the same.
    #[test]
    fn reused_rows_count_against_the_lookup_caps() {
        // 15 names and the whole row are 16 candidates, so 32 rows fill a pane's cap.
        const ROW_PATHS: usize = 16;
        const { assert!(PANE_PATH_CAP == 32 * ROW_PATHS) };
        let row = |number: usize| -> String {
            let names: Vec<String> = (0..15)
                .map(|name| format!("yes{number}_{name}.c"))
                .collect();
            format!("{:<220}", names.join(" "))
        };
        // The height of each pane, then the first row it shows at each step.
        let one_pane = (vec![90], vec![vec![0], vec![1], vec![4]]);
        // The first pane keeps its rows and stays below its cap, while the second turns to
        // the same rows and 36 more: only those count, and 32 of them fit.
        let shared = (vec![30, 66], vec![vec![0, 200], vec![0, 0], vec![0, 1]]);
        // Each pane fills its own cap, and together they pass the frame's.
        let frame_cap = (
            vec![32; 5],
            vec![vec![0, 50, 100, 150, 200], vec![1, 50, 100, 150, 201]],
        );
        const { assert!(5 * PANE_PATH_CAP > FRAME_PATH_CAP) };
        for (heights, steps) in [one_pane, shared, frame_cap] {
            let (mut fast, fast_rx) = linker(LinkDetectConfig::UrlsAndPaths);
            let (mut slow, slow_rx) = linker(LinkDetectConfig::UrlsAndPaths);
            slow.without_reuse = true;
            let now = Instant::now();
            for starts in steps {
                let mut rows = Vec::new();
                let mut panes = Vec::new();
                for (&height, &start) in heights.iter().zip(&starts) {
                    panes.push(LinkPane {
                        inner: Rect::new(0, rows.len() as u16, 220, height),
                        cwd: Some("/repo".into()),
                        local: true,
                    });
                    rows.extend((start..start + usize::from(height)).map(row));
                }
                let base = frame_exact(&rows.iter().map(String::as_str).collect::<Vec<_>>());
                let mut plain = 0;
                // The queue takes 256 paths at a time, so the answers need a few frames.
                for _ in 0..14 {
                    let mut frames = [base.clone(), base.clone()];
                    fast.apply(&mut frames[0], &panes, &[], now);
                    slow.apply(&mut frames[1], &panes, &[], now);
                    let linked = |frame: &FrameData| -> Vec<bool> {
                        let first = |y| link_at(frame, 0, y).is_some();
                        (0..frame.height).map(first).collect()
                    };
                    let shown = linked(&frames[0]);
                    assert_eq!(shown, linked(&frames[1]), "{heights:?} {starts:?}");
                    assert_eq!(fast.deferred, slow.deferred);
                    plain = shown.iter().filter(|linked| !**linked).count();
                    answer(&mut fast, &fast_rx, now);
                    answer(&mut slow, &slow_rx, now);
                }
                let expected = match heights.len() {
                    1 => 90 - 32,
                    2 if starts[1] < 30 => 66 - (30 - starts[1]) - 32,
                    2 => 66 - 32,
                    _ => 5 * 32 - FRAME_PATH_CAP / ROW_PATHS,
                };
                assert_eq!(plain, expected, "{heights:?} {starts:?}");
            }
            assert!(fast.scans < slow.scans);
        }
    }

    /// Reusing scans must never be visible: over random output, scrolling, answers and
    /// time, a linker that works out every row again asks for the same repaints and
    /// links the same cells.
    #[test]
    fn reuse_never_changes_what_is_linked() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move |limit: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % limit as u64) as usize
        };
        let words = [
            "src/yes.rs",
            "src/no.rs",
            "yes notes.txt",
            "https://a.example/x",
            "plain",
            "\u{4e2d}\u{6587}/yes.md",
            "e\u{301}yes.txt",
            "  ",
            "~/yes",
            "modified:   yes.rs",
            "(https://b.example)",
            "../yes.c:12:3",
        ];
        const WIDTH: usize = 34;
        const HEIGHT: usize = 9;
        let mut repaints = [0usize; 2];
        let mut reused = 0usize;
        for _ in 0..60 {
            let (mut fast, fast_rx) = linker(LinkDetectConfig::UrlsAndPaths);
            let (mut slow, slow_rx) = linker(LinkDetectConfig::UrlsAndPaths);
            slow.without_reuse = true;
            let mut now = Instant::now();
            let mut rows: Vec<String> = vec![String::new(); HEIGHT];
            let draw = |rows: &[String]| {
                let mut buffer = Buffer::empty(Rect::new(0, 0, WIDTH as u16, HEIGHT as u16));
                for (y, row) in rows.iter().enumerate() {
                    buffer.set_stringn(0, y as u16, row, WIDTH, ratatui::style::Style::default());
                }
                FrameData::from_ratatui_buffer(&buffer, None)
            };
            let split = Rect::new(0, 0, WIDTH as u16, 5);
            let panes = [
                LinkPane {
                    inner: split,
                    cwd: Some("/a".into()),
                    local: true,
                },
                LinkPane {
                    inner: Rect::new(0, 5, WIDTH as u16, 4),
                    cwd: Some("/b".into()),
                    local: random(2) == 0,
                },
            ];
            let mut shown = [draw(&rows), draw(&rows)];
            fast.apply(&mut shown[0], &panes, &[], now);
            slow.apply(&mut shown[1], &panes, &[], now);
            for _ in 0..60 {
                let mut line = " ".repeat(random(3));
                for _ in 0..random(4) {
                    line += words[random(words.len())];
                    line += [" ", "  ", ""][random(3)];
                }
                match random(4) {
                    0 => rows[random(HEIGHT)] = line,
                    _ => {
                        let (top, bottom) = if random(2) == 0 { (0, 5) } else { (5, 9) };
                        rows.remove(top);
                        rows.insert(bottom - 1, line);
                    }
                }
                now += std::time::Duration::from_millis([0, 20, 900, 5000][random(4)]);
                let next = draw(&rows);
                let needs = [
                    fast.patch_needs_compose(&shown[0], &patch(&shown[0], &next), &panes, now),
                    slow.patch_needs_compose(&shown[1], &patch(&shown[1], &next), &panes, now),
                ];
                assert_eq!(needs[0], needs[1], "{rows:?}");
                repaints[usize::from(needs[0])] += 1;
                for (shown, linker) in shown.iter_mut().zip([&mut fast, &mut slow]) {
                    if needs[0] {
                        *shown = next.clone();
                        linker.apply(shown, &panes, &[], now);
                    } else {
                        // The patch path keeps the links that are on the screen.
                        for (cell, new) in shown.cells.iter_mut().zip(&next.cells) {
                            cell.symbol.clone_from(&new.symbol);
                        }
                    }
                }
                if random(2) == 0 {
                    let changed = [
                        answer(&mut fast, &fast_rx, now),
                        answer(&mut slow, &slow_rx, now),
                    ];
                    assert_eq!(changed[0], changed[1], "{rows:?}");
                    if changed[0] {
                        for (shown, linker) in shown.iter_mut().zip([&mut fast, &mut slow]) {
                            *shown = next.clone();
                            linker.apply(shown, &panes, &[], now);
                        }
                    }
                }
                let links = |frame: &FrameData| -> Vec<Option<String>> {
                    let uri =
                        |cell: &CellData| Some(frame.hyperlinks[cell.hyperlink? as usize].clone());
                    frame.cells.iter().map(uri).collect()
                };
                assert_eq!(links(&shown[0]), links(&shown[1]), "{rows:?}");
            }
            assert!(fast.scans < slow.scans);
            reused += slow.scans - fast.scans;
        }
        assert!(repaints.iter().all(|count| *count > 100), "{repaints:?}");
        assert!(reused > 10_000, "only {reused} scans were saved");
    }
}
