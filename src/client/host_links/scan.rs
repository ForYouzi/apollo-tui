//! Pure link scanner: finds plain URLs and path candidates in one row of pane
//! text. Columns are char indexes into the row. A path here is only a
//! candidate; the linker links it once the existence cache confirms it.
//!
//! Path candidates, per row (longest existing match wins in the linker):
//! (a) the name after a `git status` prefix, whole (`renamed:` takes the new
//!     name), or the name after `ls -l` columns; nothing else on such rows;
//! (b) the whole trimmed row (`ls -1`);
//! (c) cells: runs split by 2+ spaces, tabs or box drawing (`ls` columns);
//! (d) single-space tokens only when path-shaped: a separator, a `~/`, `./`
//!     or `../` start, or `name.ext` (1-10 char ext), with an optional
//!     `:line[:col]` and wrapping punctuation stripped.
//! So prose (`Building target for release`) never offers `target`.

use crate::config::LinkDetectConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SpanKind {
    Url(String),
    Path(String),
}

/// One link candidate covering chars `start..end` of the row. `raw_start..
/// raw_end` is the text as printed, before trimming punctuation; the linker
/// checks it against the pane edges, where the text may wrap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) raw_start: usize,
    pub(crate) raw_end: usize,
    pub(crate) kind: SpanKind,
}

const URL_SCHEMES: [&str; 3] = ["https://", "http://", "file://"];
const GIT_STATUS_PREFIXES: [&str; 13] = [
    "modified:",
    "new file:",
    "deleted:",
    "renamed:",
    "copied:",
    "typechange:",
    "unmerged:",
    "both modified:",
    "both added:",
    "both deleted:",
    "added by us:",
    "added by them:",
    "deleted by us:",
];
/// Most chars in one candidate; longer text is never a file name.
const MAX_CANDIDATE_CHARS: usize = 255;
const MAX_EXTENSION_CHARS: usize = 10;

pub(crate) fn scan_row(row: &str, mode: LinkDetectConfig) -> Vec<LinkSpan> {
    scan_row_for(row, mode, cfg!(windows))
}

/// `scan_row` with the path rules of Windows (`windows`) or unix.
pub(crate) fn scan_row_for(row: &str, mode: LinkDetectConfig, windows: bool) -> Vec<LinkSpan> {
    if mode == LinkDetectConfig::Off {
        return Vec::new();
    }
    let chars: Vec<char> = row.chars().collect();
    let mut spans = find_urls(&chars);
    if mode == LinkDetectConfig::UrlsAndPaths {
        let paths = find_paths(&chars, &spans, windows);
        spans.extend(paths);
        spans.sort_by_key(|span| (span.start, std::cmp::Reverse(span.end)));
    }
    spans
}

/// True for paths that must never be checked or linked: UNC and device
/// paths (`\\server`, `//server`, `\\?\`, `\\.\`) anywhere in the text on
/// every OS, and on Windows any component named like a device (`NUL`,
/// `con.txt`, `LPT1.log`).
pub(crate) fn never_stat(path: &str, windows: bool) -> bool {
    // Any two adjacent separators, mixed too: Windows reads `/\server` and
    // `\/server` as UNC as well.
    let separator = |c: char| c == '/' || c == '\\';
    let chars: Vec<char> = path.chars().collect();
    if chars
        .windows(2)
        .any(|pair| separator(pair[0]) && separator(pair[1]))
    {
        return true;
    }
    windows
        && path.split(['\\', '/']).any(|component| {
            let stem = component.split('.').next().unwrap_or(component).trim_end();
            let upper = stem.to_ascii_uppercase();
            matches!(
                upper.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) || ((upper.starts_with("COM") || upper.starts_with("LPT"))
                && upper.len() == 4
                && upper.as_bytes()[3].is_ascii_digit()
                && upper.as_bytes()[3] != b'0')
        })
}

fn text(chars: &[char], start: usize, end: usize) -> String {
    chars[start..end].iter().collect()
}

fn starts_with(chars: &[char], at: usize, prefix: &str) -> bool {
    (at..)
        .zip(prefix.chars())
        .all(|(index, expected)| chars.get(index) == Some(&expected))
}

/// RFC 3986 unreserved and reserved chars plus `%`: ASCII only.
fn url_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '-' | '.'
                | '_'
                | '~'
                | ':'
                | '/'
                | '?'
                | '#'
                | '['
                | ']'
                | '@'
                | '!'
                | '$'
                | '&'
                | '\''
                | '('
                | ')'
                | '*'
                | '+'
                | ','
                | ';'
                | '='
                | '%'
        )
}

fn find_urls(chars: &[char]) -> Vec<LinkSpan> {
    let mut spans = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let boundary = index == 0 || !chars[index - 1].is_alphanumeric();
        let Some(scheme) = URL_SCHEMES
            .iter()
            .find(|scheme| boundary && starts_with(chars, index, scheme))
        else {
            index += 1;
            continue;
        };
        let body = index + scheme.len();
        // A quoted URL ends at its closing quote: `'https://a/x','b'`.
        let quote = index
            .checked_sub(1)
            .map(|before| chars[before])
            .filter(|c| matches!(c, '\'' | '"' | '`'));
        let mut raw_end = body;
        while raw_end < chars.len() && url_char(chars[raw_end]) && Some(chars[raw_end]) != quote {
            raw_end += 1;
        }
        // The URL must end at a clear boundary: the row end, whitespace, box
        // drawing, or non-ASCII punctuation that the rest of the token does
        // not continue (`x。` ends a sentence; `docs。example.org` and `café`
        // do not). Anything else means the printed address goes on past its
        // ASCII head, which would open another place: leave it plain.
        let runs_on = !url_boundary(chars, raw_end);
        let end = trim_url_end(chars, index, raw_end);
        if end > body && !runs_on && has_authority(&chars[index..end], scheme) {
            spans.push(LinkSpan {
                start: index,
                end,
                raw_start: index,
                raw_end,
                kind: SpanKind::Url(text(chars, index, end)),
            });
        }
        index = raw_end.max(body);
    }
    spans
}

/// True when a URL may end before `chars[at]`: the row end, whitespace or
/// box drawing; or a run of non-ASCII punctuation followed by the row end,
/// whitespace, box drawing or more such punctuation (`x。`, `x）。`).
fn url_boundary(chars: &[char], at: usize) -> bool {
    let stop = |c: char| c.is_whitespace() || box_drawing(c);
    let mut index = at;
    while let Some(&c) = chars.get(index) {
        if stop(c) {
            return true;
        }
        if c.is_ascii() {
            // Only reached past non-ASCII punctuation: `。example` goes on.
            return index == at;
        }
        if !is_sentence_punctuation(c) {
            return false;
        }
        index += 1;
    }
    true
}

/// Non-ASCII sentence punctuation that may end a URL: the general
/// punctuation block, CJK symbols and punctuation, and the fullwidth forms
/// that are punctuation, never fullwidth letters or digits (`Ａ`, `１`).
fn is_sentence_punctuation(c: char) -> bool {
    match c {
        '\u{2000}'..='\u{206f}' | '\u{3000}'..='\u{303f}' => true,
        '\u{ff01}'..='\u{ff65}' => !c.is_alphanumeric(),
        _ => false,
    }
}

/// http(s) URLs need a host: `https:///notes` is not a link. `file://`
/// may have an empty host (`file:///tmp/x`).
fn has_authority(url: &[char], scheme: &str) -> bool {
    if scheme == "file://" {
        return true;
    }
    let rest = &url[scheme.chars().count()..];
    let host_end = rest
        .iter()
        .position(|c| matches!(c, '/' | '?' | '#'))
        .unwrap_or(rest.len());
    let authority = &rest[..host_end];
    let host = match authority.iter().rposition(|&c| c == '@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    // A `:port` must be digits (an IPv6 literal keeps its colons inside
    // `[...]`); `example.org:notaport` is not a URL.
    let host = match host.iter().rposition(|&c| c == ':') {
        Some(colon) if !host[colon..].contains(&']') => {
            if !host[colon + 1..].iter().all(char::is_ascii_digit) {
                return false;
            }
            &host[..colon]
        }
        _ => host,
    };
    host.iter().any(|c| c.is_ascii_alphanumeric())
}

/// Drops trailing sentence punctuation and closers with no opener in the URL.
fn trim_url_end(chars: &[char], start: usize, mut end: usize) -> usize {
    while end > start {
        let last = chars[end - 1];
        let unbalanced = |open: char| {
            let url = &chars[start..end];
            url.iter().filter(|&&c| c == last).count() > url.iter().filter(|&&c| c == open).count()
        };
        let trim = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' => true,
            ')' => unbalanced('('),
            ']' => unbalanced('['),
            '}' => unbalanced('{'),
            '>' => unbalanced('<'),
            _ => false,
        };
        if !trim {
            break;
        }
        end -= 1;
    }
    end
}

/// A path candidate: `start..end` as linked, `raw` as printed.
struct Candidate {
    start: usize,
    end: usize,
    raw: (usize, usize),
}

fn find_paths(chars: &[char], urls: &[LinkSpan], windows: bool) -> Vec<LinkSpan> {
    let mut found: Vec<Candidate> = Vec::new();
    let mut push = |start: usize, end: usize, raw: (usize, usize)| {
        if start < end
            && !found
                .iter()
                .any(|known| (known.start, known.end) == (start, end))
        {
            found.push(Candidate { start, end, raw });
        }
    };
    if let Some((start, end)) = git_status_name(chars).or_else(|| ls_long_name(chars)) {
        push(start, end, (start, end));
    } else {
        let start = skip_spaces(chars, 0);
        let end = trim_end(chars, start, chars.len());
        push(start, end, (start, end));
        for (start, end) in cells(chars) {
            push(start, end, (start, end));
        }
        for (raw_start, raw_end) in tokens(chars) {
            let (start, end) = strip_token(chars, raw_start, raw_end);
            if path_shaped(&chars[start..end], windows) {
                push(start, end, (raw_start, raw_end));
            }
        }
    }
    found
        .into_iter()
        .filter(|candidate| {
            let name = &chars[candidate.start..candidate.end];
            let name_text: String = name.iter().collect();
            name.len() <= MAX_CANDIDATE_CHARS
                && !name.iter().any(|&c| c.is_control() || box_drawing(c))
                && !never_stat(&name_text, windows)
                && !urls
                    .iter()
                    .any(|url| candidate.start < url.raw_end && url.raw_start < candidate.end)
        })
        .map(|candidate| LinkSpan {
            start: candidate.start,
            end: candidate.end,
            raw_start: candidate.raw.0,
            raw_end: candidate.raw.1,
            kind: SpanKind::Path(text(chars, candidate.start, candidate.end)),
        })
        .collect()
}

fn box_drawing(c: char) -> bool {
    ('\u{2500}'..='\u{259f}').contains(&c)
}

fn skip_spaces(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    index
}

fn trim_end(chars: &[char], start: usize, mut end: usize) -> usize {
    while end > start && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    end
}

/// `git status` rows: the whole name after the prefix, spaces and all;
/// `renamed:` gives the new name after ` -> `.
fn git_status_name(chars: &[char]) -> Option<(usize, usize)> {
    let lead = skip_spaces(chars, 0);
    let prefix = GIT_STATUS_PREFIXES
        .iter()
        .find(|prefix| starts_with(chars, lead, prefix))?;
    let mut start = skip_spaces(chars, lead + prefix.chars().count());
    let end = trim_end(chars, start, chars.len());
    if matches!(*prefix, "renamed:" | "copied:") {
        if let Some(arrow) = (start..end).find(|&index| starts_with(chars, index, " -> ")) {
            start = skip_spaces(chars, arrow + 4);
        }
    }
    Some((start, end))
}

/// Whitespace-separated fields as char ranges.
fn fields(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        index = skip_spaces(chars, index);
        let start = index;
        while index < chars.len() && !chars[index].is_whitespace() {
            index += 1;
        }
        if start < index {
            out.push((start, index));
        }
    }
    out
}

fn ls_mode(field: &[char]) -> bool {
    let (body, extra) = match field.len() {
        10 => (field, None),
        11 => (&field[..10], Some(field[10])),
        _ => return false,
    };
    matches!(body[0], '-' | 'd' | 'l' | 'c' | 'b' | 'p' | 's')
        && body[1..]
            .iter()
            .all(|c| matches!(c, 'r' | 'w' | 'x' | 's' | 'S' | 't' | 'T' | '-'))
        && extra.is_none_or(|c| matches!(c, '@' | '+' | '.'))
}

fn all_digits(field: &[char]) -> bool {
    !field.is_empty() && field.iter().all(char::is_ascii_digit)
}

/// `ls -l` rows: mode, links, owner, group, size, date, then the name. A
/// symlink offers its own name, not the target after ` -> `.
fn ls_long_name(chars: &[char]) -> Option<(usize, usize)> {
    let fields = fields(chars);
    let field = |index: usize| fields.get(index).map(|&(s, e)| &chars[s..e]);
    if !ls_mode(field(0)?) || !all_digits(field(1)?) {
        return None;
    }
    let date = field(5)?;
    let iso = date.len() == 10 && date[4] == '-' && date[7] == '-';
    let month = |field: &[char]| field.len() == 3 && field.iter().all(char::is_ascii_alphabetic);
    let name_field = if iso {
        7
    } else if (month(date) && all_digits(field(6)?)) || (all_digits(date) && month(field(6)?)) {
        // `Dec  2` or, in day-first locales, `2 Dec`.
        8
    } else {
        return None;
    };
    let start = fields.get(name_field)?.0;
    let mut end = trim_end(chars, start, chars.len());
    if field(0)?[0] == 'l' {
        if let Some(arrow) = (start..end).find(|&index| starts_with(chars, index, " -> ")) {
            end = trim_end(chars, start, arrow);
        }
    }
    Some((start, end))
}

/// Cell separators: two or more spaces, a tab, or box drawing.
fn cell_break(chars: &[char], index: usize) -> bool {
    let c = chars[index];
    c == '\t'
        || box_drawing(c)
        || (c == ' '
            && (chars.get(index + 1) == Some(&' ') || (index > 0 && chars[index - 1] == ' ')))
}

fn cells(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        while index < chars.len() && cell_break(chars, index) {
            index += 1;
        }
        let start = index;
        while index < chars.len() && !cell_break(chars, index) {
            index += 1;
        }
        let start = skip_spaces(chars, start);
        let end = trim_end(chars, start, index);
        if start < end {
            out.push((start, end));
        }
    }
    out
}

/// Single-space tokens (any whitespace or box drawing splits).
fn tokens(chars: &[char]) -> Vec<(usize, usize)> {
    let split = |c: char| c.is_whitespace() || c.is_control() || box_drawing(c);
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        while index < chars.len() && split(chars[index]) {
            index += 1;
        }
        let start = index;
        while index < chars.len() && !split(chars[index]) {
            index += 1;
        }
        if start < index {
            out.push((start, index));
        }
    }
    out
}

/// The token without wrapping quotes and brackets, sentence punctuation or
/// a `:line[:col]` suffix.
fn strip_token(chars: &[char], start: usize, end: usize) -> (usize, usize) {
    let (mut start, mut end) = (start, end);
    while start < end && matches!(chars[start], '(' | '[' | '{' | '<' | '"' | '\'' | '`') {
        start += 1;
    }
    loop {
        let before = end;
        while end > start
            && matches!(
                chars[end - 1],
                '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '>' | '"' | '\'' | '`'
            )
        {
            end -= 1;
        }
        let digits = chars[start..end]
            .iter()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits > 0 && end - digits > start && chars[end - digits - 1] == ':' {
            end -= digits + 1;
        }
        if end == before {
            break;
        }
    }
    (start, end)
}

/// Rule (d): text that reads as a path even inside prose.
fn path_shaped(token: &[char], windows: bool) -> bool {
    if token.is_empty() || matches!(token[0], '-' | '+') {
        return false;
    }
    let token: String = token.iter().collect();
    if token.contains('@') && !token.contains('/') {
        return false;
    }
    if token.contains('/')
        || (windows && token.contains('\\'))
        || ["~/", "./", "../"]
            .iter()
            .any(|prefix| token.starts_with(prefix))
    {
        return token.chars().any(char::is_alphanumeric);
    }
    let Some((stem, extension)) = token.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && !version_like(&token)
        && (1..=MAX_EXTENSION_CHARS).contains(&extension.len())
        && extension.chars().all(|c| c.is_ascii_alphanumeric())
        && extension.chars().any(|c| c.is_ascii_alphabetic())
}

/// `v0.9.5`, `1.2.3-rc1` and the like.
fn version_like(token: &str) -> bool {
    let body = token.strip_prefix(['v', 'V']).unwrap_or(token);
    body.starts_with(|c: char| c.is_ascii_digit())
        && body.split('-').next().is_some_and(|core| {
            core.chars().all(|c| c.is_ascii_digit() || c == '.') && core.contains('.')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LinkDetectConfig;

    fn spans_on(row: &str, windows: bool) -> Vec<LinkSpan> {
        scan_row_for(row, LinkDetectConfig::UrlsAndPaths, windows)
    }

    fn urls(row: &str) -> Vec<(usize, usize, String)> {
        spans_on(row, false)
            .into_iter()
            .filter_map(|span| match span.kind {
                SpanKind::Url(url) => Some((span.start, span.end, url)),
                SpanKind::Path(_) => None,
            })
            .collect()
    }

    fn names_on(row: &str, windows: bool) -> Vec<String> {
        spans_on(row, windows)
            .into_iter()
            .filter_map(|span| match span.kind {
                SpanKind::Path(path) => Some(path),
                SpanKind::Url(_) => None,
            })
            .collect()
    }

    fn names(row: &str) -> Vec<String> {
        names_on(row, false)
    }

    fn has(row: &str, name: &str) -> bool {
        names(row).iter().any(|found| found == name)
    }

    #[test]
    fn url_trims_unbalanced_trailing_punctuation() {
        assert_eq!(
            urls("see https://a.b/c)."),
            vec![(4, 17, "https://a.b/c".into())]
        );
        assert_eq!(urls("http://x.y, then"), vec![(0, 10, "http://x.y".into())]);
        assert_eq!(
            urls("'https://a.b/c'"),
            vec![(1, 14, "https://a.b/c".into())]
        );
        assert_eq!(
            urls("<https://a.b/c>"),
            vec![(1, 14, "https://a.b/c".into())]
        );
    }

    #[test]
    fn url_keeps_balanced_parens() {
        assert_eq!(
            urls("(see https://x.org/a_(b))"),
            vec![(5, 24, "https://x.org/a_(b)".into())]
        );
    }

    #[test]
    fn url_chars_are_ascii_only() {
        assert_eq!(
            urls("参见 https://example.org/x。"),
            vec![(3, 24, "https://example.org/x".into())]
        );
        assert_eq!(
            urls("https://a.b/c{d}"),
            vec![(0, 13, "https://a.b/c".into())]
        );
        assert_eq!(
            urls("https://a.b/%E4?q=1#f"),
            vec![(0, 21, "https://a.b/%E4?q=1#f".into())]
        );
    }

    #[test]
    fn url_raw_end_keeps_the_trimmed_tail() {
        let span = &spans_on("https://example.org/a?", false)[0];
        assert_eq!((span.start, span.end, span.raw_end), (0, 21, 22));
    }

    #[test]
    fn file_urls_are_urls() {
        assert_eq!(urls("file:///tmp/x"), vec![(0, 13, "file:///tmp/x".into())]);
    }

    #[test]
    fn url_stops_at_quotes_and_box_drawing() {
        assert_eq!(
            urls("\"https://a.b/c\" https://d.e/f│x"),
            vec![
                (1, 14, "https://a.b/c".into()),
                (16, 29, "https://d.e/f".into())
            ]
        );
        assert!(urls("https://").is_empty());
    }

    #[test]
    fn git_status_remainder_is_one_whole_candidate() {
        assert_eq!(
            names("\tmodified:   docs/my  notes.md"),
            vec!["docs/my  notes.md"]
        );
        assert_eq!(names("\tnew file:   src/a.rs"), vec!["src/a.rs"]);
        assert_eq!(names("\ttypechange: link"), vec!["link"]);
        assert_eq!(names("\tboth added:  x.txt"), vec!["x.txt"]);
        assert_eq!(
            names("\trenamed:    old_name.rs -> src/new_name.rs"),
            vec!["src/new_name.rs"]
        );
    }

    #[test]
    fn the_whole_row_is_a_candidate() {
        assert_eq!(names("a b.txt"), vec!["a b.txt", "b.txt"]);
        assert_eq!(names("Makefile"), vec!["Makefile"]);
        assert_eq!(
            names("Building target for release"),
            vec!["Building target for release"]
        );
    }

    #[test]
    fn cells_split_on_runs_of_spaces_and_take_any_text() {
        for cell in ["src", "target", "Cargo.toml", "123", "my notes.md"] {
            assert!(
                has("src  target   Cargo.toml  123  my notes.md", cell),
                "{cell}"
            );
        }
        assert!(has("│ README │ docs │", "README"));
        assert!(has("│ README │ docs │", "docs"));
    }

    #[test]
    fn prose_words_are_not_candidates() {
        let found = names("Building target for release in 12:34 with herdr v0.9.5 1.2.3");
        assert_eq!(
            found,
            vec!["Building target for release in 12:34 with herdr v0.9.5 1.2.3"]
        );
        let found = names("mail me@example.com or run -rw-r--r-- now");
        assert!(!found
            .iter()
            .any(|name| name == "me@example.com" || name == "-rw-r--r--"));
    }

    #[test]
    fn single_space_tokens_link_only_when_path_shaped() {
        let found = names("see notes.txt, then src/lib and ~/a ./run ../up (docs/a.md) README");
        for expected in ["notes.txt", "src/lib", "~/a", "./run", "../up", "docs/a.md"] {
            assert!(
                found.contains(&expected.to_string()),
                "{expected} in {found:?}"
            );
        }
        for word in ["see", "then", "and", "README"] {
            assert!(!found.contains(&word.to_string()), "{word} in {found:?}");
        }
        assert!(!has("open notes.verylongext1 now", "notes.verylongext1"));
        assert!(has("open notes#1.txt and 100%.md now", "notes#1.txt"));
        assert!(has("open notes#1.txt and 100%.md now", "100%.md"));
    }

    #[test]
    fn compiler_locations_offer_the_bare_path() {
        assert!(has("  --> src/main.rs:12:5", "src/main.rs"));
        assert!(has("error at notes.txt:3 here", "notes.txt"));
    }

    #[test]
    fn backslash_tokens_are_path_shaped_on_windows_only() {
        assert!(names_on(r"see src\main now", true).contains(&r"src\main".to_string()));
        assert!(!names_on(r"see src\main now", false).contains(&r"src\main".to_string()));
    }

    #[test]
    fn unc_and_device_paths_are_never_candidates_on_any_os() {
        for windows in [false, true] {
            for row in [
                r"\\server\share\x.txt",
                "//srv/x.txt",
                r"\\?\C:\x.txt",
                r"\\.\pipe\x",
                r"open \\server\share\x.txt now",
                "open //srv/x.txt now",
            ] {
                assert!(
                    names_on(row, windows).is_empty(),
                    "{row:?} windows={windows}"
                );
            }
        }
        assert!(names_on("NUL", true).is_empty());
        assert!(!names_on("open con.txt now", true).contains(&"con.txt".to_string()));
        assert!(names_on(r"open C:\x\LPT1.log now", true).is_empty());
        assert_eq!(names_on("NUL", false), vec!["NUL"]);
        assert_eq!(names_on("console.txt", true), vec!["console.txt"]);
    }

    #[test]
    fn never_stat_rules_hold_on_every_os() {
        for (text, windows, refused) in [
            (r"\\server\share\x", false, true),
            (r"\\server\share\x", true, true),
            ("//srv/x", false, true),
            ("//srv/x", true, true),
            (r"\\?\C:\x", true, true),
            (r"\\.\COM1", true, true),
            (r"C:\dir\aux.c", true, true),
            (r"C:\dir\com9", true, true),
            (r"C:\dir\auxiliary.c", true, false),
            ("/tmp/aux.c", false, false),
            ("/tmp/x", false, false),
            ("notes.txt", true, false),
        ] {
            assert_eq!(
                never_stat(text, windows),
                refused,
                "{text:?} windows={windows}"
            );
        }
    }

    #[test]
    fn urls_mode_finds_no_paths() {
        let found = scan_row(
            "Cargo.toml notes.txt ./run https://x.y/a/b",
            LinkDetectConfig::Urls,
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, SpanKind::Url("https://x.y/a/b".into()));
    }

    #[test]
    fn off_mode_finds_nothing() {
        assert!(scan_row("https://x.y notes.txt", LinkDetectConfig::Off).is_empty());
    }

    #[test]
    fn a_slash_inside_a_url_is_not_a_path() {
        assert!(names("https://a.b/src/main.rs").is_empty());
    }

    #[test]
    fn columns_count_chars_not_bytes() {
        let found = spans_on("日本  notes.txt", false);
        assert!(found
            .iter()
            .any(|span| span.start == 4 && span.kind == SpanKind::Path("notes.txt".into())));
    }

    #[test]
    fn raw_bounds_cover_stripped_wrapping() {
        let span = spans_on("x (docs/a.md).", false)
            .into_iter()
            .find(|span| span.kind == SpanKind::Path("docs/a.md".into()))
            .unwrap();
        assert_eq!(
            (span.raw_start, span.start, span.end, span.raw_end),
            (2, 3, 12, 14)
        );
    }

    #[test]
    fn ls_long_rows_offer_only_the_name() {
        let sample = [
            ("drwxr-xr-x   4 demo  staff   128 Dec  1 12:34 src", "src"),
            (
                "-rw-r--r--   1 demo  staff  1234 Dec  1 12:34 Cargo.toml",
                "Cargo.toml",
            ),
            (
                "lrwxr-xr-x@  1 demo  staff     9 Dec  1  2025 latest -> notes.txt",
                "latest",
            ),
            (
                "-rw-r--r--   1 demo  staff  1.2K 2026-12-01 12:34 a b.txt",
                "a b.txt",
            ),
        ];
        for (row, name) in sample {
            assert_eq!(names(row), vec![name], "{row}");
        }
    }

    #[test]
    fn final_verify_scanner_cases() {
        // Mixed-separator UNC spellings are never checked, on any OS.
        for windows in [false, true] {
            for text in [r"/\server\share\x.txt", r"\/server\share\x.txt"] {
                assert!(never_stat(text, windows), "{text:?}");
                assert!(names_on(text, windows).is_empty(), "{text:?}");
            }
        }
        // URLs that run on into non-ASCII letters or marks stay plain.
        assert!(urls("https://café.example/docs").is_empty());
        assert!(urls("https://example.org/cafe\u{301}/menu").is_empty());
        // http(s) needs a host.
        assert!(urls("https:///notes").is_empty());
        assert!(urls("see http://@/x").is_empty());
        assert!(urls("https://:443/notes").is_empty());
        assert!(urls("https://docs\u{3002}example.org/help").is_empty());
        assert!(urls("https://example.org:notaport/x").is_empty());
        assert_eq!(
            urls("\u{53c2}\u{89c1} https://example.org/x\u{ff09}\u{3002}"),
            vec![(3, 24, "https://example.org/x".into())]
        );
        assert_eq!(
            urls("https://example.org:8443"),
            vec![(0, 24, "https://example.org:8443".into())]
        );
        assert!(urls("https://example.org/\u{ff21}/menu").is_empty());
        assert_eq!(
            urls("https://[::1]:8080/x"),
            vec![(0, 20, "https://[::1]:8080/x".into())]
        );
        assert_eq!(
            urls("https://example.org:8443/x。"),
            vec![(0, 26, "https://example.org:8443/x".into())]
        );
        assert_eq!(urls("file:///tmp/x"), vec![(0, 13, "file:///tmp/x".into())]);
        assert!(urls("see https://example.org/日本 now").is_empty());
        assert_eq!(
            urls("参见 https://example.org/x。"),
            vec![(3, 24, "https://example.org/x".into())]
        );
        // A quoted URL ends at its own closing quote.
        assert_eq!(
            urls("'https://a.example/x','module'"),
            vec![(1, 20, "https://a.example/x".into())]
        );
        // Every git status prefix takes the whole name.
        for prefix in [
            "both deleted:",
            "copied:",
            "deleted by us:",
            "added by them:",
        ] {
            assert_eq!(
                names(&format!("\t{prefix}    a  b.txt")),
                vec!["a  b.txt"],
                "{prefix}"
            );
        }
        assert_eq!(
            names("\tcopied:   old.txt -> new  copy.txt"),
            vec!["new  copy.txt"]
        );
        // Day-first `ls -l` dates, and ` -> ` kept in a regular file's name.
        assert_eq!(
            names("-rw-r--r--   1 demo  staff  0  2 Dec 12:34 a  b.txt"),
            vec!["a  b.txt"]
        );
        assert_eq!(
            names("-rw-r--r--   1 demo  staff  0 Dec  2 12:34 a -> b"),
            vec!["a -> b"]
        );
    }

    #[test]
    fn candidates_are_bounded_in_length() {
        let long = "x".repeat(300);
        assert!(names(&long).is_empty());
    }
}
