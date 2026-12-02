//! Pure link scanner: finds plain URLs and path candidates in one row of pane
//! text. Columns are char indexes into the row. A path here is only a
//! candidate; the linker links it once the existence cache confirms it.

use crate::config::LinkDetectConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SpanKind {
    Url(String),
    Path(String),
}

/// One link candidate covering chars `start..end` of the row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) kind: SpanKind,
}

const URL_SCHEMES: [&str; 3] = ["https://", "http://", "file://"];
const GIT_STATUS_PREFIXES: [&str; 9] = [
    "modified:",
    "new file:",
    "deleted:",
    "renamed:",
    "copied:",
    "typechange:",
    "both modified:",
    "both added:",
    "both deleted:",
];

pub(crate) fn scan_row(row: &str, mode: LinkDetectConfig) -> Vec<LinkSpan> {
    if mode == LinkDetectConfig::Off {
        return Vec::new();
    }
    let chars: Vec<char> = row.chars().collect();
    let mut spans = find_urls(&chars);
    if mode == LinkDetectConfig::UrlsAndPaths {
        let paths = find_paths(&chars, &spans);
        spans.extend(paths);
        spans.sort_by_key(|span| span.start);
    }
    spans
}

fn text(chars: &[char], start: usize, end: usize) -> String {
    chars[start..end].iter().collect()
}

fn starts_with(chars: &[char], at: usize, prefix: &str) -> bool {
    (at..)
        .zip(prefix.chars())
        .all(|(index, expected)| chars.get(index) == Some(&expected))
}

fn url_char(c: char) -> bool {
    !(c.is_whitespace()
        || c.is_control()
        || matches!(c, '<' | '>' | '"' | '\'' | '`')
        // Box drawing and block elements are pane borders, never URL text.
        || ('\u{2500}'..='\u{259f}').contains(&c))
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
        let mut end = body;
        while end < chars.len() && url_char(chars[end]) {
            end += 1;
        }
        end = trim_url_end(chars, index, end);
        if end > body {
            spans.push(LinkSpan {
                start: index,
                end,
                kind: SpanKind::Url(text(chars, index, end)),
            });
            index = end;
        } else {
            index = body;
        }
    }
    spans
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
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => unbalanced('('),
            ']' => unbalanced('['),
            '}' => unbalanced('{'),
            _ => false,
        };
        if !trim {
            break;
        }
        end -= 1;
    }
    end
}

/// Path candidates. Each name region (the text after a `git status` or
/// `ls -l` prefix, else the trimmed row) is offered whole, which covers names
/// with spaces, then as whitespace tokens with and without wrapping
/// punctuation or a `:line:col` suffix. Only candidates the existence cache
/// confirms ever link, and the linker prefers the longest one.
fn find_paths(chars: &[char], urls: &[LinkSpan]) -> Vec<LinkSpan> {
    let regions = git_status_names(chars)
        .or_else(|| ls_long_names(chars))
        .unwrap_or_else(|| {
            let start = skip_spaces(chars, 0);
            let end = trim_end(chars, start, chars.len());
            if start < end {
                vec![(start, end)]
            } else {
                Vec::new()
            }
        });
    let mut found: Vec<(usize, usize)> = Vec::new();
    let mut push = |range: (usize, usize)| {
        if !found.contains(&range) {
            found.push(range);
        }
    };
    for (start, end) in regions {
        let region = &chars[start..end];
        if region.iter().any(|c| c.is_whitespace()) && whole_region_candidate(region) {
            push((start, end));
        }
        for (token_start, token_end) in tokens(chars, start, end) {
            for range in token_variants(chars, token_start, token_end) {
                if path_candidate(&chars[range.0..range.1]) {
                    push(range);
                }
            }
        }
    }
    let mut spans: Vec<LinkSpan> = found
        .into_iter()
        .filter(|&(start, end)| !urls.iter().any(|url| start < url.end && url.start < end))
        .map(|(start, end)| LinkSpan {
            start,
            end,
            kind: SpanKind::Path(text(chars, start, end)),
        })
        .collect();
    spans.sort_by_key(|span| span.start);
    spans
}

/// Most chars in one candidate; longer text is never a file name.
const MAX_CANDIDATE_CHARS: usize = 255;

/// A whole region may hold one name with single spaces (`ls -1`), but runs
/// of spaces or tabs separate columns.
fn whole_region_candidate(region: &[char]) -> bool {
    !region.contains(&'\t')
        && !region
            .windows(2)
            .any(|pair| pair[0].is_whitespace() && pair[1].is_whitespace())
        && path_candidate(region)
}

/// Separators inside a region: whitespace, controls and box drawing.
fn separator(c: char) -> bool {
    c.is_whitespace() || c.is_control() || ('\u{2500}'..='\u{259f}').contains(&c)
}

fn tokens(chars: &[char], start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut index = start;
    while index < end {
        while index < end && separator(chars[index]) {
            index += 1;
        }
        let token_start = index;
        while index < end && !separator(chars[index]) {
            index += 1;
        }
        if token_start < index {
            out.push((token_start, index));
        }
    }
    out
}

/// The token as printed, then without wrapping quotes and brackets, sentence
/// punctuation or a `:line[:col]` suffix.
fn token_variants(chars: &[char], start: usize, end: usize) -> Vec<(usize, usize)> {
    let (mut inner_start, mut inner_end) = (start, end);
    while inner_start < inner_end
        && matches!(chars[inner_start], '(' | '[' | '{' | '<' | '"' | '\'' | '`')
    {
        inner_start += 1;
    }
    loop {
        let before = inner_end;
        while inner_end > inner_start
            && matches!(
                chars[inner_end - 1],
                '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '>' | '"' | '\'' | '`'
            )
        {
            inner_end -= 1;
        }
        let digits = chars[inner_start..inner_end]
            .iter()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits > 0 && inner_end - digits > inner_start && chars[inner_end - digits - 1] == ':' {
            inner_end -= digits + 1;
        }
        if inner_end == before {
            break;
        }
    }
    let mut out = vec![(start, end)];
    if (inner_start, inner_end) != (start, end) && inner_start < inner_end {
        out.push((inner_start, inner_end));
    }
    out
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

/// `start..end` minus a ` -> ` split, giving one or two names.
fn arrow_names(chars: &[char], start: usize, end: usize) -> Vec<(usize, usize)> {
    let arrow = (start..end).find(|&index| starts_with(chars, index, " -> "));
    let names = match arrow {
        Some(at) => vec![
            (start, trim_end(chars, start, at)),
            (skip_spaces(chars, at + 4), end),
        ],
        None => vec![(start, end)],
    };
    names.into_iter().filter(|(s, e)| s < e).collect()
}

/// `git status` rows: everything after the status prefix names files.
fn git_status_names(chars: &[char]) -> Option<Vec<(usize, usize)>> {
    let lead = skip_spaces(chars, 0);
    let prefix = GIT_STATUS_PREFIXES
        .iter()
        .find(|prefix| starts_with(chars, lead, prefix))?;
    let start = skip_spaces(chars, lead + prefix.chars().count());
    let end = trim_end(chars, start, chars.len());
    (start < end).then(|| arrow_names(chars, start, end))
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

/// `ls -l` rows: mode, links, owner, group, size, date, then the name.
fn ls_long_names(chars: &[char]) -> Option<Vec<(usize, usize)>> {
    let fields = fields(chars);
    let field = |index: usize| fields.get(index).map(|&(s, e)| &chars[s..e]);
    if !ls_mode(field(0)?) || !all_digits(field(1)?) {
        return None;
    }
    let date = field(5)?;
    let iso = date.len() == 10 && date[4] == '-' && date[7] == '-';
    let month = date.len() == 3 && date.iter().all(char::is_ascii_alphabetic);
    let name_field = if iso {
        7
    } else if month && all_digits(field(6)?) {
        8
    } else {
        return None;
    };
    let start = fields.get(name_field)?.0;
    let end = trim_end(chars, start, chars.len());
    Some(arrow_names(chars, start, end))
}

/// Plausible file name text: something with a letter that is not a flag,
/// an email address, a URL or a version number. `#`, `%` and `?` are valid
/// in names. Whether it exists is the cache's question, not the scanner's.
fn path_candidate(token: &[char]) -> bool {
    if token.is_empty()
        || token.len() > MAX_CANDIDATE_CHARS
        || matches!(token[0], '-' | '+')
        || !token.iter().any(|c| c.is_alphabetic())
    {
        return false;
    }
    let token: String = token.iter().collect();
    !(token.contains("://")
        || (token.contains('@') && !token.contains('/'))
        || version_like(&token))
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

    fn spans(row: &str) -> Vec<(usize, usize, SpanKind)> {
        scan_row(row, LinkDetectConfig::UrlsAndPaths)
            .into_iter()
            .map(|span| (span.start, span.end, span.kind))
            .collect()
    }

    fn urls(row: &str) -> Vec<(usize, usize, SpanKind)> {
        spans(row)
            .into_iter()
            .filter(|(_, _, kind)| matches!(kind, SpanKind::Url(_)))
            .collect()
    }

    /// Path candidates as `(start, text)`.
    fn paths(row: &str) -> Vec<(usize, String)> {
        scan_row(row, LinkDetectConfig::UrlsAndPaths)
            .into_iter()
            .filter_map(|span| match span.kind {
                SpanKind::Path(path) => Some((span.start, path)),
                SpanKind::Url(_) => None,
            })
            .collect()
    }

    fn names(row: &str) -> Vec<String> {
        paths(row).into_iter().map(|(_, path)| path).collect()
    }

    fn url(text: &str) -> SpanKind {
        SpanKind::Url(text.into())
    }

    #[test]
    fn url_trims_unbalanced_trailing_punctuation() {
        assert_eq!(
            urls("see https://a.b/c)."),
            vec![(4, 17, url("https://a.b/c"))]
        );
        assert_eq!(
            urls("(https://a.b/wiki/X_(y))"),
            vec![(1, 23, url("https://a.b/wiki/X_(y)"))]
        );
        assert_eq!(urls("http://x.y, then"), vec![(0, 10, url("http://x.y"))]);
    }

    #[test]
    fn file_urls_are_urls() {
        assert_eq!(spans("file:///tmp/x"), vec![(0, 13, url("file:///tmp/x"))]);
    }

    #[test]
    fn url_stops_at_quotes_and_box_drawing() {
        assert_eq!(
            urls("\"https://a.b/c\" https://d.e/f│x"),
            vec![
                (1, 14, url("https://a.b/c")),
                (16, 29, url("https://d.e/f"))
            ]
        );
        assert!(urls("https://").is_empty());
    }

    #[test]
    fn git_status_prefix_is_stripped() {
        assert_eq!(
            paths("\tmodified:   src/main.rs"),
            vec![(13, "src/main.rs".into())]
        );
    }

    #[test]
    fn bare_names_are_candidates_with_or_without_an_extension() {
        assert_eq!(
            paths("Cargo.toml  notes.txt  Makefile"),
            vec![
                (0, "Cargo.toml".into()),
                (12, "notes.txt".into()),
                (23, "Makefile".into())
            ]
        );
    }

    #[test]
    fn the_whole_row_is_a_candidate_for_names_with_spaces() {
        // `ls -1` prints one name per row, spaces and all.
        assert_eq!(
            paths("a b.txt"),
            vec![(0, "a b.txt".into()), (0, "a".into()), (2, "b.txt".into())]
        );
        // Column output separates names with runs of spaces: no whole row.
        assert!(!names("a.txt  b.txt").contains(&"a.txt  b.txt".to_string()));
    }

    #[test]
    fn hash_percent_and_question_marks_stay_in_names() {
        assert_eq!(names("notes#1?.txt"), vec!["notes#1?.txt"]);
        assert_eq!(names("100%.md"), vec!["100%.md"]);
    }

    #[test]
    fn backslashes_stay_in_names() {
        assert_eq!(names(r"src\main.rs"), vec![r"src\main.rs"]);
    }

    #[test]
    fn urls_mode_finds_no_paths() {
        let found = scan_row(
            "Cargo.toml notes.txt ./run https://x.y/a/b",
            LinkDetectConfig::Urls,
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, url("https://x.y/a/b"));
    }

    #[test]
    fn off_mode_finds_nothing() {
        assert!(scan_row("https://x.y notes.txt", LinkDetectConfig::Off).is_empty());
    }

    #[test]
    fn versions_times_emails_and_flags_are_not_candidates() {
        for (row, rejected) in [
            ("v0.9.5", "v0.9.5"),
            ("herdr 1.2.3 released", "1.2.3"),
            ("at 12:34 today", "12:34"),
            ("mail me@example.com now", "me@example.com"),
            ("--- +++ ... -rw-r--r--", "-rw-r--r--"),
        ] {
            let found = names(row);
            assert!(
                !found.contains(&rejected.to_string()),
                "{row:?} gave {found:?}"
            );
        }
        assert!(names("v0.9.5").is_empty());
        assert!(names("--- +++ ...").is_empty());
    }

    #[test]
    fn a_slash_inside_a_url_is_not_a_path() {
        assert_eq!(
            spans("https://a.b/src/main.rs"),
            vec![(0, 23, url("https://a.b/src/main.rs"))]
        );
    }

    #[test]
    fn prefixed_and_slashed_tokens_are_candidates() {
        let found = names("/tmp/x ~/notes ./run ../up src/lib");
        for expected in ["/tmp/x", "~/notes", "./run", "../up", "src/lib"] {
            assert!(found.contains(&expected.to_string()), "{found:?}");
        }
        assert!(names("/ ~ // ./").is_empty());
    }

    #[test]
    fn compiler_locations_and_wrappers_offer_the_bare_name() {
        assert!(names("  --> src/main.rs:12:5").contains(&"src/main.rs".to_string()));
        assert!(names("open notes.txt.").contains(&"notes.txt".to_string()));
        assert!(names("(see docs/a.md)").contains(&"docs/a.md".to_string()));
        assert!(names("is it notes.txt?").contains(&"notes.txt?".to_string()));
        assert!(names("is it notes.txt?").contains(&"notes.txt".to_string()));
    }

    #[test]
    fn columns_count_chars_not_bytes() {
        assert!(paths("日本 notes.txt").contains(&(3, "notes.txt".into())));
    }

    #[test]
    fn git_status_sample() {
        let sample = [
            "\tnew file:   docs/guide.md",
            "\trenamed:    old_name.rs -> src/new_name.rs",
            "\tdeleted:    Makefile",
            "\tmodified:   docs/my notes.md",
        ];
        let found: Vec<String> = sample.iter().flat_map(|row| names(row)).collect();
        for expected in [
            "docs/guide.md",
            "old_name.rs",
            "src/new_name.rs",
            "Makefile",
            "docs/my notes.md",
        ] {
            assert!(
                found.contains(&expected.to_string()),
                "{expected} in {found:?}"
            );
        }
        assert!(!found
            .iter()
            .any(|name| name.contains("modified") || name.contains("->")));
    }

    #[test]
    fn ls_long_sample() {
        let sample = [
            "drwxr-xr-x   4 demo  staff   128 Dec  1 12:34 src",
            "-rw-r--r--   1 demo  staff  1234 Dec  1 12:34 Cargo.toml",
            "lrwxr-xr-x@  1 demo  staff     9 Dec  1  2025 latest -> notes.txt",
            "-rw-r--r--   1 demo  staff  1.2K 2026-12-01 12:34 a b.txt",
        ];
        let found: Vec<String> = sample.iter().flat_map(|row| names(row)).collect();
        for expected in ["src", "Cargo.toml", "latest", "notes.txt", "a b.txt"] {
            assert!(
                found.contains(&expected.to_string()),
                "{expected} in {found:?}"
            );
        }
        assert!(!found
            .iter()
            .any(|name| name == "demo" || name == "staff" || name == "Dec"));
    }
}
