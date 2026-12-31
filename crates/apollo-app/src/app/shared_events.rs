//! Events for the subscribers of every process. One process tells what happened, on a topic; all
//! others hear it. What a process didn't hear, it finds in the layout itself.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::plugins_on_core::{Fate, Noted};
use super::App;
use crate::api::schema::{EventEnvelope, EventKind};
use crate::events::{AppEvent, CoreNews};
use crate::shared::events::{difference, LayoutEvent};
use crate::shared::layout::{Layout, DOCUMENT};
use crate::shared::sync::{ChangeError, Clock, Emit, SystemClock};

/// The topic: `{from, sent, events}` with `{event}` for each event. `sent` goes up with every message
/// of a process.
/// What goes with a write of the layout has its version in `layout`, also when there is no event.
/// What is too long for one topic comes in parts, `{from, sent, id, part, parts, text}`: core gives no
/// word that they arrive in order.
pub(super) const TOPIC: &str = "tui.event";
/// Core sends the events of a write right behind it. So long after a layout without any, its writer
/// tells none, as the Apollo app.
const SILENT: Duration = Duration::from_millis(100);
/// Core takes 64 KiB, and JSON in JSON can become twice as long.
const LONGEST: usize = 30 * 1024;

/// An event that a process tells.
#[derive(Serialize, Deserialize)]
struct Told {
    event: EventEnvelope,
}

/// The parts of a long message that came, by their number.
type Parts = BTreeMap<u64, String>;

#[derive(Default)]
pub(super) struct SharedEvents {
    /// Events that nobody has heard yet.
    outbox: Vec<EventEnvelope>,
    /// Events of the change that is going on. They count once it is written.
    staged: Vec<EventEnvelope>,
    /// What hooks of plugins will hear of them.
    staged_hooks: Noted,
    /// The version that the layout gets with that change.
    staged_for: u64,
    /// How many messages this process made. The last one can be on its way, or never go.
    sent: u64,
    /// The last layout whose events were all heard here, and what was heard since.
    known: Layout,
    heard: Vec<(EventKind, String)>,
    /// The versions whose writers told what they mean, since `known`.
    told: BTreeSet<u64>,
    /// The version of `known`, and since when the state has a newer one.
    known_version: u64,
    behind: Option<Instant>,
    /// Events of layouts up to this version were found in the layout.
    found: u64,
    /// Long messages that didn't come as a whole yet, by their id.
    parts: HashMap<String, Parts>,
}

/// What an event is about, so that one that was found is the same as one that was heard.
fn subject(event: &EventEnvelope) -> (EventKind, String) {
    let data = serde_json::to_value(&event.data).unwrap_or_default();
    let inside = ["pane", "tab", "workspace", "layout"].map(|name| &data[name]);
    let field = |name: &str| {
        std::iter::once(&data)
            .chain(inside)
            .find_map(|value| value[name].as_str())
            .unwrap_or_default()
    };
    let label = &data["label"];
    let subject = [field("pane_id"), field("tab_id"), field("workspace_id")].join(" ");
    (event.event, format!("{subject} {label}"))
}

/// A message as it is, or cut into several that each fit into a topic.
fn in_parts(message: Value, id: impl FnOnce() -> u64) -> Vec<Value> {
    let text = message.to_string();
    if text.len() <= LONGEST {
        return vec![message];
    }
    let (from, sent) = (&message["from"], &message["sent"]);
    let id = format!("{}-{:x}", from.as_str().unwrap_or_default(), id());
    let mut texts = Vec::new();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let mut end = rest.len().min(LONGEST);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (text, after) = rest.split_at(end);
        texts.push(text);
        rest = after;
    }
    let parts = texts.len();
    texts
        .into_iter()
        .enumerate()
        .map(|(part, text)| {
            json!({"from": from, "sent": sent, "id": id, "part": part, "parts": parts, "text": text})
        })
        .collect()
}

/// The whole message once all its parts came, and `None` before.
fn whole(waiting: &mut HashMap<String, Parts>, message: Value) -> Option<Value> {
    let (Some(id), Some(part), Some(text)) = (
        message["id"].as_str(),
        message["part"].as_u64(),
        message["text"].as_str(),
    ) else {
        return Some(message);
    };
    let parts = waiting.entry(id.to_owned()).or_default();
    parts.insert(part, text.to_owned());
    if message["parts"] != parts.len() {
        return None;
    }
    let text: String = waiting.remove(id)?.into_values().collect();
    let mut whole: Value = serde_json::from_str(&text).ok()?;
    whole["layout"] = message["layout"].clone();
    Some(whole)
}

/// What goes out with a write of `document`.
pub(super) fn of_write(document: &str, version: u64, emit: &[Emit]) -> Vec<Value> {
    let mut messages: Vec<_> = emit
        .iter()
        .map(|emit| json!({"topic": emit.topic, "data": emit.data}))
        .collect();
    if document == DOCUMENT {
        if messages.is_empty() {
            messages.push(json!({"topic": TOPIC, "data": {}}));
        }
        for message in &mut messages {
            message["data"]["layout"] = json!(version);
        }
    }
    messages
}

impl App {
    /// Whether `emit_event` has to wait for its change.
    pub(super) fn hold_event(&mut self, event: EventEnvelope) -> Option<EventEnvelope> {
        if self.tells_only_here() {
            return Some(event);
        }
        // The window that a command points to tells where it goes.
        let told_by_window = matches!(
            event.event,
            EventKind::WorkspaceFocused | EventKind::TabFocused | EventKind::PaneFocused
        ) && self.points_window();
        match self.shared_events() {
            Some(_) if told_by_window => None,
            Some(events) => {
                events.outbox.push(event);
                None
            }
            None => Some(event),
        }
    }

    /// Takes the events of a change that is about to be written.
    pub(super) fn stage_events(&mut self) -> Vec<Emit> {
        let events = self
            .shared_events()
            .map(|events| std::mem::take(&mut events.outbox))
            .unwrap_or_default();
        let version = self.shared_layout().map_or(0, |(_, version)| version) + 1;
        let hooks = self.note_for_hooks(&events, Some(version));
        let emits = self.messages(&events);
        if let Some(shared) = self.shared_events() {
            shared.staged = events;
            shared.staged_hooks = hooks;
            shared.staged_for = version;
        }
        emits
    }

    /// The change runs again, or it is over without an answer: its events didn't happen. Unless
    /// this is `surely` so, `settle_events` decides about those that were staged.
    pub(super) fn take_back_events(&mut self, surely: bool) {
        let Some(events) = self.shared_events() else {
            return;
        };
        events.outbox.clear();
        if surely {
            events.staged.clear();
            let hooks = std::mem::take(&mut events.staged_hooks);
            self.settle_hooks(hooks, Fate::Not);
        }
    }

    /// The change is written, and the other processes got its events with it; or it never
    /// happened.
    pub(super) fn settle_events<R>(&mut self, result: &Result<R, ChangeError>) {
        let Some(events) = self.shared_events() else {
            return;
        };
        let staged = std::mem::take(&mut events.staged);
        let hooks = std::mem::take(&mut events.staged_hooks);
        let (version, sent) = (events.staged_for, events.sent);
        match result {
            Ok(_) => {
                self.settle_hooks(hooks, Fate::Happened(sent));
                for event in staged {
                    self.note_heard(&event);
                    self.event_hub.push(event);
                }
            }
            Err(error) => {
                // Its answer can be lost. Then the layout says whether it happened.
                let unclear = matches!(error, ChangeError::Store(_));
                let fate = match unclear && self.can_be_written(version) {
                    true => Fate::Unclear(version),
                    false => Fate::Not,
                };
                self.settle_hooks(hooks, fate);
            }
        }
    }

    /// Whether the layout has this version, as far as anybody knows.
    fn can_be_written(&self, version: u64) -> bool {
        let latest = self.store().map(|store| store.get(DOCUMENT));
        !matches!(latest, Some(Ok((_, latest))) if latest < version)
    }

    /// Tells everybody the events that came without a change of the layout.
    pub(super) fn send_events(&mut self) {
        let Some(events) = self.shared_events() else {
            return;
        };
        let events = std::mem::take(&mut events.outbox);
        if events.is_empty() {
            return;
        }
        let noted = self.note_for_hooks(&events, None);
        if let Some(core) = self.core() {
            for message in self.messages(&events) {
                let message = json!({"topic": message.topic, "data": message.data});
                super::on_core::emit(&core, message);
            }
        }
        // What was noted runs already.
        if let (Noted::Late(_), Some(sent)) = (&noted, self.shared_events().map(|events| events.sent)) {
            self.settle_hooks(noted, Fate::Happened(sent));
        }
        events.into_iter().for_each(|event| self.event_hub.push(event));
    }

    fn messages(&mut self, events: &[EventEnvelope]) -> Vec<Emit> {
        if events.is_empty() {
            return Vec::new();
        }
        let sent = self.shared_events().map(|events| {
            events.sent += 1;
            events.sent
        });
        let events: Vec<_> = events.iter().map(|event| json!({"event": event})).collect();
        let message = json!({"from": self.my_name(), "sent": sent, "events": events});
        in_parts(message, || SystemClock.random())
            .into_iter()
            .map(|data| Emit {
                topic: TOPIC.to_owned(),
                data,
            })
            .collect()
    }

    fn note_heard(&mut self, event: &EventEnvelope) {
        if let Some(events) = self.shared_events() {
            events.heard.push(subject(event));
        }
    }

    /// A process told something.
    pub(super) fn hear_event(&mut self, message: Value) {
        let Some(events) = self.shared_events() else {
            return;
        };
        let Some(mut message) = whole(&mut events.parts, message) else {
            return;
        };
        let layout = message["layout"].as_u64();
        let found = layout.is_some_and(|version| version <= events.found);
        if !found && !self.is_from_me(&message) && !message["events"].is_null() {
            match serde_json::from_value::<Vec<Told>>(message["events"].take()) {
                Ok(told) => {
                    for told in told {
                        if layout.is_some() {
                            self.note_heard(&told.event);
                        }
                        self.event_hub.push(told.event);
                    }
                }
                Err(error) => {
                    tracing::debug!(
                        "an event of another window is not readable: {}",
                        crate::logging::known(&error)
                    );
                }
            }
        }
        let now = self.shared_layout().map(|(_, version)| version);
        let (Some(told), Some(events)) = (layout, self.shared_events()) else {
            return;
        };
        events.told.insert(told);
        // Somebody who tells nothing can have written in between. That is found out later.
        let all_told = |version| (events.known_version + 1..=version).all(|one| events.told.contains(&one));
        if layout == now && all_told(told) {
            self.all_heard();
        }
    }

    /// Subscribers here know the layout as it is.
    pub(super) fn all_heard(&mut self) {
        let Some((layout, version)) = self.shared_layout() else {
            return;
        };
        if let Some(events) = self.shared_events() {
            events.known = layout;
            events.known_version = version;
            events.heard.clear();
            events.told.clear();
            events.behind = None;
        }
    }

    /// Finds out what a layout means whose writer tells no events.
    pub(super) fn look_for_silent_writers(&mut self) {
        let Some((_, version)) = self.shared_layout() else {
            return;
        };
        let to = self.event_tx.clone();
        let Some(events) = self.shared_events() else {
            return;
        };
        if events.known_version == version {
            events.behind = None;
        } else if events.behind.get_or_insert_with(Instant::now).elapsed() >= SILENT {
            events.behind = None;
            // Behind all that was heard and not looked at yet.
            let _ = to.try_send(AppEvent::Core(CoreNews::Silent(version)));
        }
    }

    pub(super) fn silent_writer_deadline(&self) -> Option<Instant> {
        let on = self.on_core.as_ref()?;
        on.events().behind.map(|since| since + SILENT)
    }

    pub(super) fn hear_silence(&mut self, version: u64) {
        let now = self.shared_layout().map(|(_, version)| version);
        let known = self.shared_events().map(|events| events.known_version);
        if now != Some(version) || known == now {
            return;
        }
        let events = self.unheard();
        self.hear_found(events);
    }

    /// Everybody finds these in the layout.
    fn hear_found(&mut self, found: Vec<EventEnvelope>) {
        for event in found {
            self.event_hub.push(event);
        }
        self.all_heard();
        if let Some(events) = self.shared_events() {
            events.found = events.known_version;
            events.parts.clear();
        }
    }

    /// The events that the layout of now means, and that nobody told here.
    fn unheard(&mut self) -> Vec<EventEnvelope> {
        let Some((layout, _)) = self.shared_layout() else {
            return Vec::new();
        };
        let Some(events) = self.shared_events() else {
            return Vec::new();
        };
        let changes = difference(&events.known, &layout);
        let mut heard = events.heard.clone();
        self.layout_event_list(&changes)
            .into_iter()
            .filter(|event| {
                let event = subject(event);
                match heard.iter().position(|heard| *heard == event) {
                    Some(at) => {
                        heard.swap_remove(at);
                        false
                    }
                    None => true,
                }
            })
            .collect()
    }

    /// Some news were lost: gives subscribers here what the layout says about them. Every process
    /// does this for itself.
    pub(super) fn catch_up(&mut self) {
        let events = self.unheard();
        self.hear_found(events);
    }

    fn layout_event_list(&self, events: &[LayoutEvent]) -> Vec<EventEnvelope> {
        events
            .iter()
            .filter_map(|event| self.layout_event(event))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_message_comes_in_parts_that_core_takes_in_any_order() {
        const CORE_TAKES: usize = 64 * 1024;
        let label = "\"é\\".repeat(30_000);
        let message = json!({"from": "a", "events": [{"label": label}]});
        assert_eq!(in_parts(json!({"from": "a"}), || 1), [json!({"from": "a"})]);
        let mut messages = in_parts(message.clone(), || 7);
        assert!(messages.len() > 1);
        messages.reverse();
        let mut parts = HashMap::new();
        let mut heard = Vec::new();
        for mut part in messages {
            assert!(part.to_string().len() < CORE_TAKES);
            // Somebody else's message in between changes nothing.
            let other = json!({"from": "b", "events": []});
            assert_eq!(whole(&mut parts, other.clone()), Some(other));
            part["layout"] = json!(3);
            heard.push(whole(&mut parts, part));
        }
        let mut last = heard.pop().flatten().unwrap();
        assert_eq!(last["layout"].take(), 3);
        assert_eq!(last["events"], message["events"]);
        assert!(heard.iter().all(Option::is_none) && parts.is_empty());
    }

    #[test]
    fn every_write_of_the_layout_says_its_version() {
        let events = [Emit {
            topic: TOPIC.into(),
            data: json!({"from": "a"}),
        }];
        assert_eq!(
            of_write(DOCUMENT, 7, &events),
            [json!({"topic": TOPIC, "data": {"from": "a", "layout": 7}})]
        );
        let silent = of_write(DOCUMENT, 8, &[]);
        assert_eq!(silent[0]["data"], json!({"layout": 8}));
        assert!(of_write("apollo.names", 8, &[]).is_empty());
    }
}
