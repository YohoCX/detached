//! Finding words in what was said.

use std::sync::Arc;

use gpui_kit::{App, Context, EntityId, FocusHandle, Focusable, ListOffset, Pixels};
use kernel::session::Item;
use kit::find::{Regex, Searched};

use super::format::{kind, title};
use super::transcript::Row;
use super::{At, ChatView};

type Stamp = (EntityId, usize, u64, u64, bool);

/// What the transcript says, by item, and the state of the sessions it was read in.
#[derive(Clone)]
pub struct Said {
    stamp: Vec<Stamp>,
    earlier: Option<usize>,
    texts: Arc<Vec<(At, Arc<str>)>>,
}

fn session_stamp(session: &gpui_kit::Entity<kernel::session::Session>, cx: &App) -> Stamp {
    let s = session.read(cx);
    let clear = s
        .commands
        .as_deref()
        .is_some_and(|c| c.iter().any(|c| c.name == "clear"));
    (
        session.entity_id(),
        s.items.len(),
        s.structure_rev(),
        s.last_item_rev(),
        clear,
    )
}

impl Focusable for ChatView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input_focus(cx)
    }
}

impl Searched for ChatView {
    type Text = Said;
    type Place = At;

    fn searched(&self, cx: &App) -> Said {
        let chat = self.session.read(cx);
        let feed: Vec<_> = chat.feed(cx).collect();
        let cut = chat.cleared(&feed, cx);
        let folded = cut.is_some() && self.earlier != cut;
        let from = cut.filter(|_| folded).unwrap_or(0);
        let stamp = chat
            .sessions
            .iter()
            .map(|session| session_stamp(session, cx));
        let texts = feed[from..]
            .iter()
            .filter_map(|(at, item)| Some((*at, self.item_text(*at, item, cx)?)))
            .collect();
        Said {
            stamp: stamp.collect(),
            earlier: self.earlier,
            texts: Arc::new(texts),
        }
    }

    fn refresh_searched(&self, prev: &Said, cx: &App) -> Said {
        let chat = self.session.read(cx);
        let Some((last, before)) = chat.sessions.split_last() else {
            return self.searched(cx);
        };
        let last_si = before.len();
        let Some(&was) = prev.stamp.get(last_si) else {
            return self.searched(cx);
        };
        if self.earlier != prev.earlier
            || chat.sessions.len() != prev.stamp.len()
            || !before
                .iter()
                .zip(&prev.stamp)
                .all(|(session, was)| session_stamp(session, cx) == *was)
        {
            return self.searched(cx);
        }
        let now = session_stamp(last, cx);
        let at = (last_si, now.1.saturating_sub(1));
        let s = last.read(cx);
        if (now.0, now.1, now.2, now.4) == (was.0, was.1, was.2, was.4)
            && prev.texts.last().is_some_and(|(a, _)| *a == at)
            && let Some(item @ (Item::Text(_) | Item::Thought(_))) = s.items.last()
            && let Some(text) = self.item_text(at, item, cx)
        {
            let mut stamp = prev.stamp.clone();
            stamp[last_si] = now;
            let mut texts = (*prev.texts).clone();
            if let Some(slot) = texts.last_mut() {
                slot.1 = text;
            }
            return Said {
                stamp,
                earlier: self.earlier,
                texts: Arc::new(texts),
            };
        }
        self.searched(cx)
    }

    fn is_current(&self, said: &Said, cx: &App) -> bool {
        let chat = self.session.read(cx);
        self.earlier == said.earlier
            && chat.sessions.len() == said.stamp.len()
            && chat
                .sessions
                .iter()
                .zip(&said.stamp)
                .all(|(session, was)| session_stamp(session, cx) == *was)
    }

    fn places(said: &Said, words: &Regex) -> Vec<At> {
        let texts = said.texts.iter();
        let found = texts.filter(|(_, text)| words.is_match(text));
        found.map(|(at, _)| *at).collect()
    }

    fn selected_words(&self, _: &App) -> String {
        String::new()
    }

    fn is_ahead(&self, place: &At, last: Option<&At>, past: bool) -> bool {
        match last {
            Some(last) if past => place > last,
            Some(last) => place >= last,
            None => {
                let top = self.list.logical_scroll_top().item_ix;
                self.row_at(place).is_none_or(|row| row >= top)
            }
        }
    }

    fn go_to(&mut self, place: &At, cx: &mut Context<Self>) {
        let Some(row) = self.row_at(place) else {
            return;
        };
        self.open_to(place, row, cx);
        self.list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: Pixels::ZERO,
        });
        self.stick = false;
        cx.notify();
    }
}

impl ChatView {
    fn item_text(&self, at: At, item: &Item, cx: &App) -> Option<Arc<str>> {
        if let Some(line) = item.own_line() {
            return Some(Arc::from(line));
        }
        let text = match item {
            Item::User(text) | Item::Text(text) | Item::Thought(text) => text.as_str(),
            Item::Note(text) | Item::Error(text) => text.as_str(),
            Item::Tool(_) if self.held_by_ask(at, item, cx) => return None,
            Item::Tool(tool) => return Some(format!("{} {}", kind(tool), title(tool)).into()),
            Item::Ask {
                tool, questions, ..
            } => {
                return Some(
                    questions
                        .iter()
                        .fold(title(tool), |all, q| all + "\n" + &q.question)
                        .into(),
                );
            }
            _ => return None,
        };
        Some(Arc::from(text))
    }

    pub(super) fn row_at(&self, place: &At) -> Option<usize> {
        let transcript = self.transcript.as_ref()?;
        let i = transcript.items.binary_search(place).ok()?;
        let after = transcript.rows.partition_point(|row| row.first() <= i);
        after.checked_sub(1)
    }

    /// Unfolds what `place` stands in.
    fn open_to(&mut self, place: &At, row: usize, cx: &App) {
        let Some(transcript) = &self.transcript else {
            return;
        };
        let key = |at: At| Some((self.session.read(cx).sessions.get(at.0)?.entity_id(), at.1));
        match transcript.rows[row] {
            Row::Work(first, _) => {
                let work = transcript.items.get(first).and_then(|at| key(*at));
                self.open_work.extend(work);
                self.expanded_thoughts.extend(key(*place));
            }
            _ => self.open_said.extend(key(*place)),
        }
    }
}
