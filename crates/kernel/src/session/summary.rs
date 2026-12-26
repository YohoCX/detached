//! What the lists say of an agent. Its words are not in it: they show in its chat alone.

use gpui::{Context, Entity, Subscription};

use super::resources::Usage;
use super::{Answer, Item, Session, State};

#[derive(Clone, PartialEq)]
pub struct Summary {
    id: Option<String>,
    state: State,
    busy: bool,
    retries: bool,
    waits: bool,
    asks: usize,
    tasks: usize,
    began: Option<i64>,
    failure: Option<String>,
    tokens: u64,
    usage: Option<(u64, u64)>,
    /// Of an agent on another machine; this one's come with `Resources`.
    resources: Option<Usage>,
    items: usize,
    writes: bool,
    /// The last tool call: its id, title, kind and status.
    step: Option<[Option<String>; 4]>,
}

impl Session {
    pub fn summary(&self) -> Summary {
        let waiting = |item: &&Item| {
            matches!(
                item,
                Item::Ask {
                    answer: Answer::Waiting,
                    ..
                }
            )
        };
        Summary {
            id: self.id.clone(),
            state: self.state.clone(),
            busy: self.busy(),
            retries: self.waits_to_retry(),
            waits: self.is_waiting(),
            asks: self.items.iter().filter(waiting).count(),
            tasks: self.tasks.len(),
            began: self.turn_began_ms(),
            failure: self.failure.as_ref().map(|f| f.text.clone()),
            tokens: self.tokens,
            usage: self.usage,
            resources: self.mirrored_resources,
            items: self.items.len(),
            writes: matches!(self.items.last(), Some(Item::Text(t)) if !t.trim().is_empty()),
            step: self.items.iter().rev().find_map(|item| match item {
                Item::Tool(tool) => Some([
                    Some(tool.id.clone()),
                    tool.title.clone(),
                    tool.kind.clone(),
                    tool.status.clone(),
                ]),
                _ => None,
            }),
        }
    }
}

/// The summary last told, to tell news from new words.
#[derive(Default)]
pub(crate) struct Told(Option<Summary>);

impl Told {
    pub(crate) fn news(&mut self, session: &Session) -> bool {
        let now = Some(session.summary());
        let news = now != self.0;
        self.0 = now;
        news
    }
}

/// Redraws the view when the summary of `session` changes.
pub fn observe_summary<V: 'static>(session: &Entity<Session>, cx: &mut Context<V>) -> Subscription {
    let mut told = Told(Some(session.read(cx).summary()));
    cx.observe(session, move |_, session, cx| {
        if told.news(session.read(cx)) {
            cx.notify();
        }
    })
}
