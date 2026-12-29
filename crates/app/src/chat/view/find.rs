//! Finding words in what was said.

use std::sync::Arc;

use gpui_kit::{App, Context, EntityId, FocusHandle, Focusable, ListOffset, Pixels};
use kernel::chat::Chat;
use kernel::session::{Answer, Item};
use kit::find::{Regex, Searched};

use super::format::{kind, title};
use super::transcript::Row;
use super::{At, ChatView};

/// The writes to a session's rows, and whether it can be cleared, by which what came before folds.
type Stamp = (EntityId, u64, bool);

/// What the transcript says, by item, and the state of the sessions it was read in.
#[derive(Clone)]
pub struct Said {
    stamp: Vec<Stamp>,
    earlier: Option<usize>,
    texts: Arc<Vec<(At, String)>>,
}

fn stamps(chat: &Chat, cx: &App) -> impl Iterator<Item = Stamp> {
    chat.sessions.iter().map(|session| {
        let s = session.read(cx);
        let clears = s.commands.iter().flatten().any(|c| c.name == "clear");
        (session.entity_id(), s.items.writes(), clears)
    })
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
        let text = |(at, item): &(At, &Item)| {
            if let Some(line) = item.own_line() {
                return Some((*at, line.to_owned()));
            }
            let text = match item {
                Item::User(text) | Item::Text(text) | Item::Thought(text) => text.clone(),
                Item::Note(text) | Item::Error(text) => text.clone(),
                Item::Tool(_) if self.held_by_ask(*at, item, cx) => return None,
                Item::Tool(tool) => format!("{} {}", kind(tool), title(tool)),
                Item::Ask {
                    tool, questions, ..
                } => questions
                    .iter()
                    .fold(title(tool), |all, q| all + "\n" + &q.question),
                _ => return None,
            };
            Some((*at, text))
        };
        Said {
            stamp: stamps(chat, cx).collect(),
            earlier: self.earlier,
            texts: Arc::new(feed[from..].iter().filter_map(text).collect()),
        }
    }

    fn is_current(&self, said: &Said, cx: &App) -> bool {
        let now = stamps(self.session.read(cx), cx);
        self.earlier == said.earlier && now.eq(said.stamp.iter().copied())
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
    pub(super) fn row_at(&self, place: &At) -> Option<usize> {
        let transcript = self.transcript.as_ref()?;
        let i = transcript.items.binary_search(place).ok()?;
        let after = transcript.rows.partition_point(|row| row.first() <= i);
        after.checked_sub(1)
    }

    /// Unfolds what `place` stands in.
    fn open_to(&mut self, place: &At, row: usize, cx: &App) {
        let Some(transcript) = self.transcript.clone() else {
            return;
        };
        let key = |at: At| Some((self.session.read(cx).sessions.get(at.0)?.entity_id(), at.1));
        match transcript.rows[row] {
            Row::Work(first, len) => {
                let work = self.work_key(first, len, &transcript.items, cx);
                let thought = key(*place);
                self.open_work.extend(work);
                self.expanded_thoughts.extend(thought);
            }
            _ => {
                let resolved = self.session.read(cx).sessions.get(place.0).and_then(|s| {
                    match s.read(cx).items.get(place.1) {
                        Some(Item::Ask { id, answer, .. }) if *answer != Answer::Waiting => {
                            Some(id.clone())
                        }
                        _ => None,
                    }
                });
                match resolved {
                    Some(id) => _ = self.open_resolved_asks.insert(id),
                    None => self.open_said.extend(key(*place)),
                }
            }
        }
    }
}
