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

use crate::config::LinkDetectConfig;
use crate::protocol::{CellData, FrameData};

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
}

impl HostLinker {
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
        }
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
                    let span = Rect::new(x, y, (link.end - link.start) as u16, 1);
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
