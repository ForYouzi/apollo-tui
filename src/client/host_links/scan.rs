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
const MAX_EXTENSION_CHARS: usize = 10;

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

fn find_paths(chars: &[char], urls: &[LinkSpan]) -> Vec<LinkSpan> {
    let named = git_status_names(chars).or_else(|| ls_long_names(chars));
    let candidates = named.unwrap_or_else(|| general_tokens(chars, urls));
    candidates
        .into_iter()
        .filter(|&(start, end)| !urls.iter().any(|url| start < url.end && url.start < end))
        .map(|(start, end)| LinkSpan {
            start,
            end,
            kind: SpanKind::Path(text(chars, start, end)),
        })
        .collect()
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

fn token_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '/' | '~' | '+' | '@')
}

fn general_tokens(chars: &[char], urls: &[LinkSpan]) -> Vec<(usize, usize)> {
    let in_url = |index: usize| urls.iter().any(|url| (url.start..url.end).contains(&index));
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if !token_char(chars[index]) || in_url(index) {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && token_char(chars[index]) && !in_url(index) {
            index += 1;
        }
        let mut end = index;
        while end > start && chars[end - 1] == '.' {
            end -= 1;
        }
        if path_candidate(&chars[start..end]) {
            out.push((start, end));
        }
    }
    out
}

fn path_candidate(token: &[char]) -> bool {
    if token.is_empty() || token.contains(&'@') || !token.iter().any(|c| c.is_alphabetic()) {
        return false;
    }
    let token: String = token.iter().collect();
    if ["/", "~/", "./", "../"]
        .iter()
        .any(|prefix| token.starts_with(prefix))
        || token.contains('/')
    {
        return true;
    }
    if let Some(dotfile) = token.strip_prefix('.') {
        return dotfile.starts_with(|c: char| c.is_ascii_alphabetic());
    }
    let Some((stem, extension)) = token.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && stem.chars().any(char::is_alphabetic)
        && !version_like(&token)
        && (1..=MAX_EXTENSION_CHARS).contains(&extension.chars().count())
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

    fn spans(row: &str) -> Vec<(usize, usize, SpanKind)> {
        scan_row(row, LinkDetectConfig::UrlsAndPaths)
            .into_iter()
            .map(|span| (span.start, span.end, span.kind))
            .collect()
    }

    fn paths(row: &str) -> Vec<String> {
        scan_row(row, LinkDetectConfig::UrlsAndPaths)
            .into_iter()
            .filter_map(|span| match span.kind {
                SpanKind::Path(path) => Some(path),
                SpanKind::Url(_) => None,
            })
            .collect()
    }

    fn url(text: &str) -> SpanKind {
        SpanKind::Url(text.into())
    }

    fn path(text: &str) -> SpanKind {
        SpanKind::Path(text.into())
    }

    #[test]
    fn url_trims_unbalanced_trailing_punctuation() {
        assert_eq!(
            spans("see https://a.b/c)."),
            vec![(4, 17, url("https://a.b/c"))]
        );
        assert_eq!(
            spans("(https://a.b/wiki/X_(y))"),
            vec![(1, 23, url("https://a.b/wiki/X_(y)"))]
        );
        assert_eq!(spans("http://x.y, then"), vec![(0, 10, url("http://x.y"))]);
    }

    #[test]
    fn file_urls_are_urls() {
        assert_eq!(spans("file:///tmp/x"), vec![(0, 13, url("file:///tmp/x"))]);
    }

    #[test]
    fn url_stops_at_quotes_and_box_drawing() {
        assert_eq!(
            spans("\"https://a.b/c\" https://d.e/f│x"),
            vec![
                (1, 14, url("https://a.b/c")),
                (16, 29, url("https://d.e/f"))
            ]
        );
        assert!(spans("https://").is_empty());
    }

    #[test]
    fn git_status_prefix_is_stripped() {
        assert_eq!(
            spans("\tmodified:   src/main.rs"),
            vec![(13, 24, path("src/main.rs"))]
        );
    }

    #[test]
    fn bare_names_with_an_extension_are_paths() {
        assert_eq!(
            spans("Cargo.toml  notes.txt"),
            vec![(0, 10, path("Cargo.toml")), (12, 21, path("notes.txt"))]
        );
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
    fn versions_times_emails_and_words_are_not_paths() {
        for row in [
            "v0.9.5",
            "herdr 1.2.3 released",
            "at 12:34 today",
            "mail me@example.com now",
            "hello world Makefile",
            "--- +++ ... -rw-r--r--",
        ] {
            assert!(spans(row).is_empty(), "{row:?} gave {:?}", spans(row));
        }
    }

    #[test]
    fn a_slash_inside_a_url_is_not_a_path() {
        assert_eq!(
            spans("https://a.b/src/main.rs"),
            vec![(0, 23, url("https://a.b/src/main.rs"))]
        );
    }

    #[test]
    fn prefixed_and_slashed_tokens_are_paths() {
        assert_eq!(
            paths("/tmp/x ~/notes ./run ../up src/lib"),
            vec!["/tmp/x", "~/notes", "./run", "../up", "src/lib"]
        );
        assert!(paths("/ ~ // ./").is_empty());
    }

    #[test]
    fn compiler_locations_and_sentence_ends_keep_the_path() {
        assert_eq!(paths("  --> src/main.rs:12:5"), vec!["src/main.rs"]);
        assert_eq!(paths("open notes.txt."), vec!["notes.txt"]);
        assert_eq!(paths("(see docs/a.md)"), vec!["docs/a.md"]);
    }

    #[test]
    fn columns_count_chars_not_bytes() {
        assert_eq!(spans("日本 notes.txt"), vec![(3, 12, path("notes.txt"))]);
    }

    #[test]
    fn git_status_sample() {
        let sample = [
            "On branch main",
            "Changes to be committed:",
            "  (use \"git restore --staged <file>...\" to unstage)",
            "\tnew file:   docs/guide.md",
            "\trenamed:    old_name.rs -> src/new_name.rs",
            "\tdeleted:    Makefile",
            "",
            "Changes not staged for commit:",
            "\tmodified:   README",
        ];
        let found: Vec<String> = sample.iter().flat_map(|row| paths(row)).collect();
        assert_eq!(
            found,
            vec![
                "docs/guide.md",
                "old_name.rs",
                "src/new_name.rs",
                "Makefile",
                "README"
            ]
        );
    }

    #[test]
    fn ls_long_sample() {
        let sample = [
            "total 16",
            "drwxr-xr-x   4 demo  staff   128 Dec  1 12:34 src",
            "-rw-r--r--   1 demo  staff  1234 Dec  1 12:34 Cargo.toml",
            "lrwxr-xr-x@  1 demo  staff     9 Dec  1  2025 latest -> notes.txt",
            "-rw-r--r--   1 demo  staff  1.2K 2026-12-01 12:34 a b.txt",
        ];
        let found: Vec<String> = sample.iter().flat_map(|row| paths(row)).collect();
        assert_eq!(
            found,
            vec!["src", "Cargo.toml", "latest", "notes.txt", "a b.txt"]
        );
    }
}
