//! Core's news one after the other, without a wait on the main loop of a window. Over the line to
//! another machine each look at core takes a trip, and a person who types would feel every one.

use std::collections::VecDeque;
use std::sync::Arc;

use serde_json::{json, Value};

use super::App;
use crate::core::Core;
use crate::events::{AppEvent, CoreNews};
use crate::shared::layout::DOCUMENT;

type Call = (&'static str, Value);

/// When the first of the news needs an answer of core, all after it wait too: their order stays.
#[derive(Default)]
pub(super) struct NewsInOrder {
    waiting: VecDeque<CoreNews>,
    /// The answer for the first one is on its way.
    asked: bool,
}

impl NewsInOrder {
    /// The next news to act on. `ask` says whether it asked core for what they need, and then
    /// [`CoreNews::Came`] follows.
    fn next(&mut self, ask: impl FnOnce(&CoreNews) -> bool) -> Option<CoreNews> {
        if self.asked {
            return None;
        }
        self.asked = ask(self.waiting.front()?);
        if self.asked {
            None
        } else {
            self.waiting.pop_front()
        }
    }

    fn came(&mut self) -> Option<CoreNews> {
        self.asked = false;
        self.waiting.pop_front()
    }
}

impl App {
    /// Takes news in, and gives those to act on now. [`Self::next_core_news`] has the ones after.
    pub(crate) fn take_core_news(&mut self, news: CoreNews) -> Option<CoreNews> {
        let on = self.on_core.as_mut();
        let Some(on) = on.filter(|_| crate::engine::has_window()) else {
            return Some(news);
        };
        match news {
            // No answer comes until this is over.
            CoreNews::Away | CoreNews::LineLost => Some(news),
            CoreNews::Came => on.news.came(),
            _ => {
                on.news.waiting.push_back(news);
                self.next_core_news()
            }
        }
    }

    /// The next news to act on, if core need not be asked before.
    pub(crate) fn next_core_news(&mut self) -> Option<CoreNews> {
        let core = self.core()?;
        let mut news = std::mem::take(&mut self.on_core.as_mut()?.news);
        if !news.asked {
            // What the last one left of its answer would be old for whoever asks next.
            core.drop_ahead();
        }
        let next = news.next(|first| {
            let call = self.look_for(first);
            call.is_some_and(|call| self.ask_ahead(&core, call))
        });
        self.on_core.as_mut()?.news = news;
        next
    }

    /// Whether somebody else changed the layout and the answer is on its way.
    pub(super) fn is_reading_layout(&self) -> bool {
        let news = self.on_core.as_ref().map(|on| &on.news);
        news.is_some_and(|news| {
            news.asked && matches!(news.waiting.front(), Some(CoreNews::Layout(_)))
        })
    }

    /// What these news make this process ask core.
    fn look_for(&self, news: &CoreNews) -> Option<Call> {
        let document = |name: &str| Some(("doc.get", json!({"name": name})));
        match news {
            CoreNews::Layout(version) if !self.has_layout(*version) => document(DOCUMENT),
            CoreNews::Document(name) if self.reads_document(name) => document(name),
            CoreNews::Terminal(terminal, kind, data) if self.reads_record(terminal, kind, data) => {
                Some(("terminal.get", json!({"terminal": terminal})))
            }
            _ => None,
        }
    }

    /// Whether the answer to a call is on its way. When the line is lost, it is an error, and
    /// whoever needs it asks again.
    fn ask_ahead(&self, core: &Arc<Core>, (method, params): Call) -> bool {
        if core.is_away() {
            return false;
        }
        core.send_ahead([(method, params.clone())]);
        let (core, events) = (core.clone(), self.event_tx.clone());
        let waits = crate::thread_spawn::spawn_named("apollo-news", move || {
            core.has_ahead(method, &params);
            let _ = events.blocking_send(AppEvent::Core(CoreNews::Came));
        });
        if let Err(error) = &waits {
            tracing::debug!("cannot wait for core beside the main loop: {error}");
        }
        waits.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_keep_their_order_while_one_waits_for_an_answer() {
        let mut news = NewsInOrder::default();
        let needs = |one: &CoreNews| matches!(one, CoreNews::Layout(_));
        let mut done = Vec::new();
        let mut take = |news: &mut NewsInOrder, came: Option<CoreNews>| {
            let mut next = came.or_else(|| news.next(needs));
            while let Some(one) = next {
                done.push(format!("{one:?}"));
                next = news.next(needs);
            }
            done.len()
        };
        news.waiting.push_back(CoreNews::Missed);
        assert_eq!(take(&mut news, None), 1);
        news.waiting.push_back(CoreNews::Layout(1));
        assert_eq!(take(&mut news, None), 1);
        for one in [
            CoreNews::Reconnected,
            CoreNews::Layout(2),
            CoreNews::Silent(3),
        ] {
            news.waiting.push_back(one);
            assert_eq!(take(&mut news, None), 1);
        }
        let came = news.came();
        assert_eq!(take(&mut news, came), 3);
        let came = news.came();
        assert_eq!(take(&mut news, came), 5);
        assert_eq!(
            done,
            [
                "Missed",
                "Layout(1)",
                "Reconnected",
                "Layout(2)",
                "Silent(3)"
            ]
        );
    }
}
