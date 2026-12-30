//! What other processes tell through core: topics, sent with `events.emit` and never kept.

use std::sync::Arc;

use serde_json::{json, Value};

use super::{Core, CoreError, Stream, Viewer};

struct Topics<F> {
    heard: F,
    /// The start of a message whose end has not come yet.
    rest: Vec<u8>,
}

impl<F: FnMut(&str, &Value) + Send> Viewer for Topics<F> {
    fn data(&mut self, bytes: &[u8]) -> Vec<bytes::Bytes> {
        self.rest.extend_from_slice(bytes);
        let mut messages = serde_json::Deserializer::from_slice(&self.rest).into_iter::<Value>();
        let mut used = 0;
        while let Some(Ok(message)) = messages.next() {
            used = messages.byte_offset();
            let event = &message["params"];
            if let ("topic", Some(topic)) = (
                event["type"].as_str().unwrap_or_default(),
                event["data"]["topic"].as_str(),
            ) {
                (self.heard)(topic, &event["data"]["data"]);
            }
        }
        self.rest.drain(..used);
        Vec::new()
    }
}

/// Calls `heard` with the name and the data of each of these topics, on a thread of its own.
pub(crate) fn follow_topics(
    core: &Arc<Core>,
    topics: &[&str],
    heard: impl FnMut(&str, &Value) + Send + 'static,
) -> Result<Stream, CoreError> {
    let viewer = Topics {
        heard,
        rest: Vec::new(),
    };
    core.open("events.subscribe", json!({"topics": topics}), |_, _| {
        Box::new(viewer)
    })
    .map(|(_, stream)| stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_come_whole_also_when_their_bytes_are_cut() {
        let (tell, heard) = std::sync::mpsc::channel();
        let mut topics = Topics {
            heard: move |topic: &str, data: &Value| {
                tell.send((topic.to_owned(), data.clone())).unwrap()
            },
            rest: Vec::new(),
        };
        let event = |topic: &str, data: Value| {
            json!({"method": "event", "params": {"type": "topic", "data": {"topic": topic, "data": data}}})
                .to_string()
        };
        let bytes = format!(
            "{}\n{}{}\n",
            json!({"method": "heartbeat", "params": {"seq": 1}}),
            event("tui.config", json!({"from": "a"})),
            event("tui.stop", Value::Null),
        );
        for piece in bytes.as_bytes().chunks(7) {
            topics.data(piece);
        }
        assert_eq!(
            heard.try_iter().collect::<Vec<_>>(),
            [
                ("tui.config".to_owned(), json!({"from": "a"})),
                ("tui.stop".to_owned(), Value::Null),
            ]
        );
    }
}
