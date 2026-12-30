//! The history of a full-screen agent, which only it has. Core scrolls the agent to read it, one
//! reader after the other, and puts its view back.

use std::sync::mpsc::Sender;
use std::time::Duration;

use serde_json::json;

use crate::api::schema::{ResponseResult, SuccessResponse};
use crate::app::api_helpers::limit_snapshot_lines;
use crate::app::App;
use crate::terminal::TerminalId;

/// Core scrolls for 15 seconds at most. Another reader may be first.
const PATIENCE: Duration = Duration::from_secs(40);

pub(crate) struct ScrolledRead {
    pub(crate) terminal: TerminalId,
    /// How many lines are asked for, with those on the screen.
    pub(crate) lines: usize,
    /// How many of them are on the screen.
    pub(crate) rows: usize,
    pub(crate) unwrap: bool,
}

impl App {
    /// Answers when core has read it. `screen` is the answer with what the screen shows, for when
    /// core can't read more.
    pub(crate) fn read_scrolled(&self, read: ScrolledRead, screen: String, respond_to: Sender<String>) {
        let Some(core) = self.core() else {
            return drop(respond_to.send(screen));
        };
        let unanswered = (screen.clone(), respond_to.clone());
        let reading = crate::thread_spawn::spawn_named("apollo-scrolled-read", move || {
            let params = json!({
                "terminal": read.terminal.as_str(),
                // One more tells whether there is more.
                "lines": read.lines - read.rows + 1,
                "rows": !read.unwrap,
                "scroll": "idle",
            });
            let found = match core.call_for("terminal.read", params, PATIENCE) {
                Ok(answer) => {
                    let complete = answer["complete"] == true;
                    if !complete {
                        tracing::debug!(
                            "{} could not be scrolled as far as asked: {}",
                            crate::logging::terminal(read.terminal.as_str()),
                            answer["why"].as_str().unwrap_or("no reason")
                        );
                    }
                    let text = answer["text"].as_str().filter(|_| answer["how"] == "stitched");
                    text.map(|text| (text.to_owned(), complete))
                }
                Err(error) => {
                    tracing::debug!(
                        "{} was not read: {}",
                        crate::logging::terminal(read.terminal.as_str()),
                        crate::logging::known(&error)
                    );
                    None
                }
            };
            let whole = found.and_then(|(text, complete)| {
                with_text(&screen, text, read.lines, complete)
            });
            let _ = respond_to.send(whole.unwrap_or(screen));
        });
        if reading.is_err() {
            let (screen, respond_to) = unanswered;
            let _ = respond_to.send(screen);
        }
    }
}

/// The answer `screen` with the last `lines` of `text` in it. Without `complete`, `text` has less
/// than was asked for.
fn with_text(screen: &str, mut text: String, lines: usize, complete: bool) -> Option<String> {
    let mut answer: SuccessResponse = serde_json::from_str(screen).ok()?;
    let ResponseResult::PaneRead { read } = &mut answer.result else {
        return None;
    };
    if !text.is_empty() {
        text.push('\n');
    }
    let snapshot = limit_snapshot_lines(text, Some(lines));
    (read.text, read.truncated) = (snapshot.text, snapshot.truncated || !complete);
    serde_json::to_string(&answer).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{PaneReadResult, ReadFormat, ReadSource};

    #[test]
    fn an_answer_says_when_there_is_more_than_it_has() {
        let screen = serde_json::to_string(&SuccessResponse {
            id: "read".into(),
            result: ResponseResult::PaneRead {
                read: PaneReadResult {
                    pane_id: "w1:p1".into(),
                    workspace_id: "w1".into(),
                    tab_id: "w1:t1".into(),
                    source: ReadSource::Recent,
                    format: ReadFormat::Text,
                    text: "3\n".into(),
                    revision: 0,
                    truncated: false,
                },
            },
        })
        .unwrap();
        let read = |lines, complete| {
            let answer = with_text(&screen, "1\n2\n3".into(), lines, complete).unwrap();
            let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
            let read = &answer["result"]["read"];
            (read["text"].as_str().unwrap().to_owned(), read["truncated"] == true)
        };
        assert_eq!(read(2, true), ("2\n3\n".into(), true));
        assert_eq!(read(3, true), ("1\n2\n3\n".into(), false));
        assert_eq!(read(9, false), ("1\n2\n3\n".into(), true));
        assert_eq!(with_text(r#"{"id":"read","error":{}}"#, "1".into(), 1, true), None);
    }
}
