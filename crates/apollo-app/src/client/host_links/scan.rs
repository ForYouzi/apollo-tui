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
/// No system has longer paths.
const MAX_PATH_CHARS: usize = 4096;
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

/// The path that the clicked part of a word may name, as bytes: without quotes, brackets,
/// punctuation and `:line`. A word has no spaces, but it can go over many rows.
pub(crate) fn path_in_word(
    word: &str,
    clicked_byte: usize,
    windows: bool,
) -> Option<std::ops::Range<usize>> {
    if word.contains("://") {
        return None;
    }
    let chars: Vec<char> = word.chars().collect();
    let clicked = word.get(..clicked_byte)?.chars().count();
    let (start, end) = tokens(&chars)
        .into_iter()
        .map(|(start, end)| strip_token(&chars, start, end))
        .find(|(start, end)| (*start..*end).contains(&clicked))?;
    let name = text(&chars, start, end);
    if end - start > MAX_PATH_CHARS || never_stat(&name, windows) {
        return None;
    }
    let first = text(&chars, 0, start).len();
    Some(first..first + name.len())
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
    // A URL is a whole whitespace-separated token, or the inside of one
    // wrapping pair (`"…"`, `<…>`, `(…)`). The token is judged as a unit:
    // it either is one supported URL, linked exactly as printed, or stays
    // plain. A scheme is never searched for inside a token, so an outer
    // URL (`ftp://a/https://b`) never exposes an inner link.
    let mut spans = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index].is_whitespace() {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && !chars[index].is_whitespace() {
            index += 1;
        }
        if let Some(span) = url_in_token(chars, start, index) {
            spans.push(span);
        }
    }
    spans
}

/// The URL that token `chars[start..end]` is, if any.
fn url_in_token(chars: &[char], start: usize, end: usize) -> Option<LinkSpan> {
    let (mut from, mut to) = (start, end);
    // Each pane is scanned inside its own rect, so a box char in a token is
    // text the program printed: never trimmed, and never part of a URL.
    // Prose before the URL: one opening quote or bracket.
    let opener = chars[from];
    let closer = match opener {
        '"' | '\'' | '`' => Some(opener),
        '<' => Some('>'),
        '(' => Some(')'),
        '[' => Some(']'),
        '\u{201c}' => Some('\u{201d}'),
        '\u{2018}' => Some('\u{2019}'),
        _ => None,
    };
    let mut delimited = false;
    if let Some(closer) = closer {
        from += 1;
        // A quote closes at its first match (`'https://a/x','b'` is the
        // URL `https://a/x` followed by prose); a bracket at its last, so
        // the URL may hold balanced brackets. Then only sentence
        // punctuation, or prose after a quote, may follow.
        let close = if opener == closer {
            (from..to).find(|&at| chars[at] == closer)?
        } else {
            (from..to).rev().find(|&at| chars[at] == closer)?
        };
        // Anything but sentence punctuation after the closer makes the
        // pairing ambiguous (`'…/O'Reilly'`): the token stays plain.
        if !chars[close + 1..to]
            .iter()
            .all(|&c| is_trailing_punctuation(c))
        {
            return None;
        }
        // The explicit delimiters bound the URL exactly: nothing inside them
        // is trimmed. A `(` pairs only when the brackets inside balance
        // (`(see https://x/a_(b))`).
        if opener == '(' && !balanced(&chars[from..close], '(', ')') {
            return None;
        }
        to = close;
        delimited = true;
    }
    let scheme = URL_SCHEMES
        .iter()
        .find(|scheme| starts_with(chars, from, scheme))?;
    let raw_end = to;
    // Without delimiters nothing tells prose from the URL: a trailing `!`,
    // `.` or `)` may belong to the path (`file:///tmp/notes!`). Such a
    // token stays plain rather than link a shorter, different destination.
    if !delimited && to > from && ends_ambiguously(chars[to - 1]) {
        return None;
    }
    let url = &chars[from..to];
    let body = &url[scheme.chars().count()..];
    let inner_scheme = (0..body.len()).any(|at| starts_with(body, at, "://"));
    (to > from + scheme.len()
        && !inner_scheme
        && url.iter().copied().all(url_char)
        && valid_url(url, scheme))
    .then(|| LinkSpan {
        start: from,
        end: to,
        raw_start: from,
        raw_end,
        kind: SpanKind::Url(text(chars, from, to)),
    })
}

/// True when every `open` in `text` has its `close` and none closes early.
fn balanced(text: &[char], open: char, close: char) -> bool {
    let mut depth = 0usize;
    for &c in text {
        if c == open {
            depth += 1;
        } else if c == close {
            let Some(next) = depth.checked_sub(1) else {
                return false;
            };
            depth = next;
        }
    }
    depth == 0
}

/// Punctuation that may follow a URL's closing quote or bracket.
fn is_trailing_punctuation(c: char) -> bool {
    matches!(c, '.' | ',' | ';' | ':' | '!' | '?') || is_cjk_sentence_mark(c)
}

/// CJK sentence marks that end prose around a URL; nothing else non-ASCII
/// (`〜`, `〇`, letters) is ever trimmed.
fn is_cjk_sentence_mark(c: char) -> bool {
    matches!(
        c,
        '\u{3002}' // 。
            | '\u{3001}' // 、
            | '\u{ff0c}' // ，
            | '\u{ff1b}' // ；
            | '\u{ff1a}' // ：
            | '\u{ff01}' // ！
            | '\u{ff1f}' // ？
            | '\u{ff09}' // ）
            | '\u{300d}' // 」
            | '\u{300f}' // 』
            | '\u{3011}' // 】
            | '\u{300b}' // 》
            | '\u{3009}' // 〉
            | '\u{2026}' // …
    )
}

/// The whole candidate is one valid URL: a real host and port for http(s),
/// and no `.`/`..` path segment at the end, which a browser would resolve
/// to another path.
fn valid_url(url: &[char], scheme: &str) -> bool {
    let rest: String = url[scheme.chars().count()..].iter().collect();
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(at) => rest.split_at(at),
        None => (rest.as_str(), ""),
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    // `%2e` is a `.` to a browser's path resolver.
    let path = path.replace("%2e", ".").replace("%2E", ".");
    let path = path.as_str();
    let last = path.rsplit('/').next().unwrap_or("");
    if path.starts_with('/') && matches!(last, "." | "..") {
        return false;
    }
    if path
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return false;
    }
    if scheme == "file://" {
        return authority.is_empty() || valid_host(authority);
    }
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let (host, port) = if let Some(v6) = host_port.strip_prefix('[') {
        let Some((inside, after)) = v6.split_once(']') else {
            return false;
        };
        if inside.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        match after {
            "" => ("[v6]", None),
            port => match port.strip_prefix(':') {
                Some(port) => ("[v6]", Some(port)),
                None => return false,
            },
        }
    } else {
        match host_port.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        }
    };
    let port_ok = port.is_none_or(|port| {
        !port.is_empty()
            && port.bytes().all(|b| b.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|port| port > 0)
    });
    port_ok && (host == "[v6]" || valid_host(host))
}

/// A DNS name or IPv4 address: dot-separated labels of ASCII letters,
/// digits and inner hyphens.
fn valid_host(host: &str) -> bool {
    // A browser parses a host whose last label starts with a digit as IPv4
    // (`reports.123`, `0x7f.1`), so it must be a plain dotted quad.
    let last = host.rsplit('.').next().unwrap_or("");
    if last.starts_with(|c: char| c.is_ascii_digit()) {
        return host.parse::<std::net::Ipv4Addr>().is_ok();
    }
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}

/// A last char that may be either prose or part of the URL: sentence
/// punctuation, any closing bracket or quote, or a non-ASCII char.
fn ends_ambiguously(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '>' | '\'' | '"'
    ) || !c.is_ascii()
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

    #[test]
    fn a_word_gives_the_path_that_was_clicked() {
        for (word, path) in [
            ("/srv/api/main.rs:12:4", "/srv/api/main.rs"),
            ("(src/main.rs),", "src/main.rs"),
            ("\"~/notes\"", "~/notes"),
            ("target", "target"),
            ("\u{2502}h\u{e4}user/plan.txt\u{2502}", "h\u{e4}user/plan.txt"),
        ] {
            let at = word.find(path).unwrap();
            let last = at + path.char_indices().last().unwrap().0;
            for clicked in [at, last] {
                assert_eq!(
                    path_in_word(word, clicked, false),
                    Some(at..at + path.len()),
                    "{word}"
                );
            }
        }
        for word in ["https://example.org/a", "file:///etc", "//server/share", "..."] {
            assert_eq!(path_in_word(word, 0, false), None, "{word}");
        }
        assert_eq!(path_in_word("NUL.txt", 0, true), None);
        assert_eq!(path_in_word("a.rs:12", 5, false), None, "on the number");
    }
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
    fn url_ending_in_punctuation_without_delimiters_stays_plain() {
        // `.`, `)` or `,` may be prose or part of the URL: never guess.
        assert!(urls("see https://a.b/c).").is_empty());
        assert!(urls("http://x.y, then").is_empty());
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
            urls("(https://x.org/a_(b))"),
            vec![(1, 20, "https://x.org/a_(b)".into())]
        );
        // Bare, a final `)` may be prose: plain. Delimited, it is exact.
        assert!(urls("see https://x.org/a_(b) now").is_empty());
    }

    #[test]
    fn url_chars_are_ascii_only() {
        assert!(urls("参见 https://example.org/x。").is_empty());
        assert!(
            urls("https://a.b/c{d}").is_empty(),
            "braces are not URL chars"
        );
        assert_eq!(
            urls("https://a.b/%E4?q=1#f"),
            vec![(0, 21, "https://a.b/%E4?q=1#f".into())]
        );
    }

    #[test]
    fn url_raw_end_is_the_delimited_end() {
        let span = &spans_on("<https://example.org/a?>", false)[0];
        assert_eq!((span.start, span.end, span.raw_end), (1, 23, 23));
        assert!(spans_on("https://example.org/a?", false).is_empty());
    }

    #[test]
    fn file_urls_are_urls() {
        assert_eq!(urls("file:///tmp/x"), vec![(0, 13, "file:///tmp/x".into())]);
    }

    #[test]
    fn url_stops_at_quotes_and_box_drawing() {
        // Each pane is scanned in its own rect, so a box-drawing char inside
        // a token is text: `f│x` is not a URL that ends at `f`.
        assert_eq!(
            urls("\"https://a.b/c\" https://d.e/f│x https://g.h/i"),
            vec![
                (1, 14, "https://a.b/c".into()),
                (32, 45, "https://g.h/i".into())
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
        let found = names("Building target for release in 12:34 with apollo v0.9.5 1.2.3");
        assert_eq!(
            found,
            vec!["Building target for release in 12:34 with apollo v0.9.5 1.2.3"]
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
        assert!(urls("\u{53c2}\u{89c1} https://example.org/x\u{ff09}\u{3002}").is_empty());
        assert_eq!(
            urls("https://example.org:8443"),
            vec![(0, 24, "https://example.org:8443".into())]
        );
        assert!(urls("https://example.org/\u{ff21}/menu").is_empty());
        assert_eq!(
            urls("https://[::1]:8080/x"),
            vec![(0, 20, "https://[::1]:8080/x".into())]
        );
        assert!(urls("https://example.org:8443/x。").is_empty());
        assert_eq!(
            urls("https://example.org:8443/x"),
            vec![(0, 26, "https://example.org:8443/x".into())]
        );
        assert_eq!(urls("file:///tmp/x"), vec![(0, 13, "file:///tmp/x".into())]);
        assert!(urls("see https://example.org/日本 now").is_empty());
        assert!(urls("参见 https://example.org/x。").is_empty());
        // Prose after a closing quote makes the pairing ambiguous: plain.
        assert!(urls("'https://a.example/x','module'").is_empty());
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

    /// Every printed token links to exactly what was printed, or not at all.
    #[test]
    fn urls_link_the_whole_printed_token_or_nothing() {
        let cases: &[(&str, Option<&str>)] = &[
            ("https://docs.example\u{3007}", None),
            ("https://example.org/a/..", None),
            ("https://example.org/a/./b", None),
            ("https://example.org/a{b}/c", None),
            ("git+https://example.org/repo", None),
            ("xhttps://example.org", None),
            ("https://example.org:65536/x", None),
            ("https://example.org:0/x", None),
            ("https://[not-ipv6]/x", None),
            ("https://-bad.example/x", None),
            ("https://docs\u{3002}example.org/help", None),
            ("https://example.org:notaport/x", None),
            ("https://example.org/cafe\u{301}/menu", None),
            ("https:///notes", None),
            ("https://:443/notes", None),
            ("see https://example.org/x.", None),
            ("see https://example.org/x\u{ff09}\u{3002}", None),
            (
                "see https://example.org/x now",
                Some("https://example.org/x"),
            ),
            // Tech Lead re-review 6: a trailing char may belong to the path.
            ("file:///tmp/notes!", None),
            ("https://example.org/search?q=hello!", None),
            ("https://example.org/path\u{3002}", None),
            (
                "<https://example.org/search?q=hello!>",
                Some("https://example.org/search?q=hello!"),
            ),
            ("<file:///tmp/notes!>", Some("file:///tmp/notes!")),
            ("(https://x.org/a_(b))", Some("https://x.org/a_(b)")),
            (
                "'https://example.org/wow!'",
                Some("https://example.org/wow!"),
            ),
            (
                "https://example.org:8443/x?q=1#f",
                Some("https://example.org:8443/x?q=1#f"),
            ),
            ("https://[::1]:8080/x", Some("https://[::1]:8080/x")),
            (
                "https://user@example.org/x",
                Some("https://user@example.org/x"),
            ),
            ("file:///tmp/x", Some("file:///tmp/x")),
            ("https://a.b/%E4?q=1#f", Some("https://a.b/%E4?q=1#f")),
            // Tech Lead re-review 4.
            ("ftp://files.example/pub/https://docs.example/manual", None),
            ("\"https://docs\u{2502}archive.example/help\"", None),
            (
                "<https://example.org/hello!>",
                Some("https://example.org/hello!"),
            ),
            ("https://example.org/a/%2e.", None),
            ("https://example.org/a/%2E%2e/b", None),
            ("https://example.org:+443/x", None),
            ("https://999.1.1.1/x", None),
            ("https://1.2.3.4/x", Some("https://1.2.3.4/x")),
            ("(see https://x.org/a_(b))", None),
            ("(https://x.org/y).", Some("https://x.org/y")),
            ("'https://example.org/x'.", Some("https://example.org/x")),
            (
                "\u{201c}https://example.org/x\u{201d}",
                Some("https://example.org/x"),
            ),
            ("https://a.example/x?r=https://b.example", None),
            ("\u{2502}https://example.org/x\u{2502}", None),
            // Tech Lead re-review 5.
            ("https://docs.example\u{301c}", None),
            ("https://docs.example\u{2502}", None),
            ("'https://example.org/O'Reilly'", None),
            ("https://reports.123/x", None),
            ("https://0x7f.1/x", None),
            ("https://docs.example\u{3002}", None),
            ("https://example.org/x\u{301c}", None),
            ("\u{53c2}\u{89c1}https://example.org/x\u{3002}", None),
            ("https://example.org/x\u{3002}", None),
            ("https://example.org/x\"", None),
            ("https://example.org/\u{2502}x", None),
        ];
        for (row, expected) in cases {
            let found: Vec<String> = urls(row).into_iter().map(|(_, _, url)| url).collect();
            assert_eq!(
                found,
                expected
                    .iter()
                    .map(|url| url.to_string())
                    .collect::<Vec<_>>(),
                "{row:?}"
            );
        }
    }

    #[test]
    fn candidates_are_bounded_in_length() {
        let long = "x".repeat(300);
        assert!(names(&long).is_empty());
    }
}
