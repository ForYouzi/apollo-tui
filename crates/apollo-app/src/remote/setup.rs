//! The guided setup of a machine: what the setup process tells the window, one
//! JSON object per line, and what the window may show of it.

pub(super) const MAX_SHOWN_LINES: usize = 12;
pub(super) const MAX_SHOWN_CHARS: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum QuestionKind {
    /// OpenSSH asks whether to trust a new machine.
    Trust,
    /// A password, passphrase, PIN or code. Always masked.
    Secret,
    /// Nothing to type, such as "touch your security key".
    Notice,
}

/// Text from another machine, safe to draw: no control codes, no invisible or
/// direction-changing characters, no blank lines and a bounded size.
pub(crate) fn shown_text(text: &str) -> String {
    let mut shown = String::new();
    let mut count = 0;
    for line in text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .take(MAX_SHOWN_LINES)
    {
        if !shown.is_empty() {
            shown.push('\n');
            count += 1;
        }
        for ch in line.chars() {
            if count >= MAX_SHOWN_CHARS {
                return shown;
            }
            let ch = if ch == '\t' { ' ' } else { ch };
            if !ch.is_control() && !is_invisible(ch) {
                shown.push(ch);
                count += 1;
            }
        }
    }
    shown
}

fn is_invisible(ch: char) -> bool {
    matches!(ch,
        '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}
