//! What was said: a message of mine on the right, and what comes up under an answer.

use detached_core::backend::{Chip, Model, StopReason, TurnConfig, effort_label};
use detached_core::run_record::TurnRecord;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ChatAction;
use kernel::chat::Chat;
use kernel::session::{Item, Session};
use kit::Tone;
use kit::basis::{Icon, row, tiny};
use kit::controls::{button, copy, icon_button, tip};
use kit::fmt::took_ms;
use kit::patterns::{Happened, bubble, happened};
use kit::tokens::{ICON, height, space};

use super::super::composer::read_files;
use super::super::format::{model_label, turn_labels};
use super::super::{At, ChatView};
use crate::util;

/// A message of more lines than `LONG` shows `SHORT` of them.
const LONG: usize = 12;
const SHORT: f32 = 8.;
/// About so many letters are in a line of a bubble.
const LINE: usize = 62;
const SAID: &str = "chat.said";

/// The last words of `chat`, or what it is about, on one line and without the marks of markdown.
pub(crate) fn last_words(chat: &Chat, cx: &App) -> Option<String> {
    let words = chat.last_said(cx).or_else(|| chat.topic(cx))?;
    // Read again at every draw, so only its beginning.
    let start = util::clip(words, 400);
    Some(util::row_line(&kit::markdown::clean_quote(&start)))
}

/// How a turn ended.
pub(super) struct Ended<'a> {
    pub(super) ok: bool,
    stop: Option<StopReason>,
    pub(super) ms: Option<u64>,
    pub(super) config: &'a TurnConfig,
    pub(super) record: Option<&'a TurnRecord>,
}

impl<'a> Ended<'a> {
    pub(super) fn of(item: &'a Item) -> Option<Self> {
        match item {
            Item::End {
                stop,
                ms,
                config,
                record,
            } => Some(Self {
                ok: *stop == Some(StopReason::EndTurn),
                stop: *stop,
                ms: Some(*ms),
                config,
                record: record.as_deref(),
            }),
            Item::PastTurn(config) => Some(Self {
                ok: true,
                stop: None,
                ms: None,
                config,
                record: None,
            }),
            _ => None,
        }
    }
}

fn is_long(text: &str) -> bool {
    let lines = text.lines().map(|l| 1 + l.chars().count() / LINE);
    lines.sum::<usize>() > LONG
}

/// When the message `i` of the session was sent, for a turn that has ended or still runs.
fn sent_at(s: &Session, i: usize) -> Option<i64> {
    let files = matches!(s.items.get(i + 1), Some(Item::Attached(_)));
    let after = &s.items[i + 1 + usize::from(files)..];
    let mut ends = after.iter().take_while(|it| !it.is_user_turn());
    match ends.find(|it| matches!(it, Item::End { .. })) {
        Some(Item::End { ms, record, .. }) => {
            let at = record.as_ref()?.finished_at_ms;
            Some(at - *ms as i64)
        }
        _ if after.iter().any(Item::is_user_turn) => None,
        _ => s.turn_began_ms(),
    }
}

fn clock(ms: i64) -> String {
    crate::util::at(ms / 1000, crate::util::now())
}

/// The message of a person at `at`: its words, and its files.
fn message_at(items: &[Item], at: usize) -> Option<(String, Vec<Chip>)> {
    let words = |at: Option<usize>| match items.get(at?)? {
        Item::User(text) => Some(text.clone()),
        _ => None,
    };
    let files = |at: usize| match items.get(at) {
        Some(Item::Attached(chips)) => chips.clone(),
        _ => vec![],
    };
    match items.get(at)? {
        Item::User(text) => Some((text.clone(), files(at + 1))),
        Item::Attached(chips) => {
            Some((words(at.checked_sub(1)).unwrap_or_default(), chips.clone()))
        }
        _ => None,
    }
}

/// The message that the turn of `at` answers.
fn message_before(items: &[Item], at: usize) -> Option<(String, Vec<Chip>)> {
    let begins = |it: &Item| {
        it.is_user_turn() || matches!(it, Item::Woken | Item::End { .. } | Item::PastTurn(_))
    };
    message_at(items, items[..at].iter().rposition(begins)?)
}

/// Every text part of the turn containing item `at`, joined for copying.
pub(super) fn answer_text(s: &Session, at: usize) -> String {
    let boundary =
        |it: &Item| it.is_user_turn() || matches!(it, Item::End { .. } | Item::PastTurn(_));
    // A menu may ask for a place that is gone since.
    let at = at.min(s.items.len());
    let from = s.items[..at]
        .iter()
        .rposition(boundary)
        .map_or(0, |b| b + 1);
    let to = s.items[at..]
        .iter()
        .position(boundary)
        .map_or(s.items.len(), |off| at + off);
    s.items[from..to]
        .iter()
        .filter_map(|it| match it {
            Item::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

impl ChatView {
    pub(super) fn mine(&self, i: usize, at: At, text: String, cx: &App) -> AnyElement {
        let session = &self.session.read(cx).sessions[at.0];
        let key = (session.entity_id(), at.1);
        let time = sent_at(session.read(cx), at.1).map(clock);
        let me = self.me.clone();
        let tools = row()
            .flex_none()
            .gap(space::XS / 2.)
            .invisible()
            .group_hover(SAID, |s| s.visible())
            .children(time.map(|t| tiny(t).faint()))
            .child(icon_button(("chat.again", i), Icon::Edit, "Edit").on_click(
                move |_, window, cx| {
                    me.update(cx, |this, cx| {
                        let items = &this.session.read(cx).sessions[at.0].read(cx).items;
                        if let Some(message) = message_at(items, at.1) {
                            this.say_again(message, true, window, cx);
                        }
                    })
                    .ok();
                },
            ))
            .child(copy(
                ("chat.copyPrompt", i),
                "Copy the message",
                text.clone(),
            ));
        let open = self.open_said.contains(&key);
        let long = is_long(&text);
        let more = long.then(|| {
            let me = self.me.clone();
            button(
                ("chat.whole", i),
                if open { "Show less" } else { "Show all" },
            )
            .quiet()
            .on_click(move |_, _, cx| {
                me.update(cx, |this, cx| {
                    if !this.open_said.remove(&key) {
                        this.open_said.insert(key);
                    }
                    cx.notify();
                })
                .ok();
            })
        });
        let words = div()
            .w_full()
            .whitespace_normal()
            .when(long && !open, |d| {
                d.max_h(height::prose() * SHORT).overflow_hidden()
            })
            .child(text.clone());
        row()
            .justify_end()
            .group(SAID)
            .gap(space::XS)
            .child(tools)
            .child(
                bubble(("chat.item", i), format!("You: {text}"))
                    .child(words)
                    .children(more.map(|b| div().ml(-space::MD).child(b))),
            )
            .into_any_element()
    }

    /// Sends a message of the chat again. One that is to be changed or has lost a file goes to the
    /// box instead.
    fn say_again(
        &mut self,
        (text, chips): (String, Vec<Chip>),
        change: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = read_files(&self.session, chips, cx);
        // Pressed twice, it goes once.
        self._again = crate::spawn_entity_in(window, cx, async move |this, cx| {
            let files = files.await;
            _ = this.update_in(cx, |this, window, cx| {
                if !change && files.iter().all(|file| file.note.is_none()) {
                    return this.give(text, files, cx);
                }
                this.attached.extend(files);
                this.put_in_box(&text, window, cx);
                this.composer_changed(cx);
            });
        });
    }

    /// Puts a message back in the box, over what is written there.
    fn put_in_box(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| {
            s.set_selected_range(0..0, cx);
            let after = if s.value().is_empty() { "" } else { "\n" };
            s.insert(format!("{text}{after}"), window, cx);
        });
        self.focus(window, cx);
    }

    /// An answer with the line about its turn under it, which comes up with the pointer.
    pub(super) fn answered(&self, answer: Option<AnyElement>, end: AnyElement) -> AnyElement {
        div()
            .group(SAID)
            .children(answer)
            .child(end)
            .into_any_element()
    }

    /// Nothing was said after `at`.
    fn is_last(&self, at: At, cx: &App) -> bool {
        let chat = self.session.read(cx);
        let later = chat.sessions[at.0 + 1..].iter().flat_map(|s| {
            let s = s.read(cx);
            &s.items[s.history.min(s.items.len())..]
        });
        let items = &chat.sessions[at.0].read(cx).items;
        let mut after = items[at.1 + 1..].iter().chain(later);
        after.all(|it| matches!(it, Item::End { .. } | Item::Note(_)))
    }

    /// What failed, with a way to say the same once more when nothing came after it.
    pub(super) fn failure(&self, i: usize, at: At, text: &str, cx: &App) -> AnyElement {
        let chat = self.session.read(cx);
        let s = chat.sessions[at.0].read(cx);
        let last = self.is_last(at, cx);
        // While a limit is out, the banner has the ways on.
        let quiet = (chat.current().map(|s| s.read(cx)))
            .is_some_and(|s| s.quiet() && s.limited_until().is_none());
        let free = last
            && quiet
            && !chat.can_restart(cx)
            && self.composer_empty(cx)
            && self.on_way(cx).is_empty();
        let said = message_before(&s.items, at.1);
        let line = happened(("chat.item", i), text.to_owned()).tone(Tone::Bad);
        let again = said.filter(|_| free).map(|said| {
            let me = self.me.clone();
            let again = button(("chat.retry", i), "Try again").grey(self.out_of_reach(cx));
            again.on_click(move |_, window, cx| {
                me.update(cx, |this, cx| {
                    this.say_again(said.clone(), false, window, cx);
                })
                .ok();
            })
        });
        match again {
            Some(again) => line.action(again),
            None => line,
        }
        .into_any_element()
    }

    /// What the app has to say, with the way on when the agent can go on only in a terminal.
    pub(super) fn note(&self, i: usize, at: At, text: &str, cx: &App) -> AnyElement {
        let chat = self.session.read(cx);
        let line = happened(("chat.item", i), text.replace('`', ""));
        let after = &chat.sessions[at.0].read(cx).items[at.1 + 1..];
        let last = at.0 + 1 == chat.sessions.len()
            && after.iter().all(|it| matches!(it, Item::End { .. }));
        let current = chat.current().map(|s| s.read(cx));
        if last && let Some(s) = current.filter(|s| s.waits_to_retry()) {
            let act = |id: &'static str, words, action: fn(String) -> ChatAction| {
                let (chat, entry) = (self.session.clone(), s.entry_id().to_owned());
                let act = button((id, i), words).grey(self.out_of_reach(cx));
                act.on_click(move |_, _, cx| {
                    crate::chat::command(&chat, action(entry.clone()), cx);
                })
            };
            let stop = act("chat.retry.stop", "Stop trying", |entry| ChatAction::Stop {
                entry,
            });
            return line
                .action(act("chat.retry.now", "Try now", |entry| {
                    ChatAction::TryNow { entry }
                }))
                .action(stop.quiet())
                .into_any_element();
        }
        let out = text == chat.provider.out_of_extra_usage();
        if !(out && last && chat.can_continue_in_terminal(cx)) {
            return line.into_any_element();
        }
        let chat = self.session.clone();
        line.action(
            button(("chat.note.terminal", i), "Continue in a terminal").on_click(
                move |_, window, cx| crate::chat::session::continue_in_terminal(&chat, window, cx),
            ),
        )
        .into_any_element()
    }

    pub(super) fn end(&self, i: usize, at: At, turn: Ended<'_>, cx: &App) -> AnyElement {
        let s = self.session.read(cx).sessions[at.0].read(cx);
        let answer = answer_text(s, at.1);
        let (full, short) = self.turn_words(at, &turn, cx);
        let time = turn.record.map(|r| clock(r.finished_at_ms));
        let shown = time.into_iter().chain(short).collect::<Vec<_>>().join(", ");
        let full = SharedString::from(full.join(" · "));
        // The agent's own record does not say why a turn stopped.
        let stop = match turn.ms {
            None if self.is_last(at, cx) => self.kept.stop,
            _ => turn.stop,
        };
        let cut = stop.and_then(|stop| self.cut_off(i, at, stop, cx));
        // What stands over it says already why the turn stopped.
        let failed =
            cut.is_some() || matches!(s.items[..at.1].last(), Some(Item::Error(_) | Item::Note(_)));
        let line = row()
            .id(("chat.item", i))
            .test_support()
            .aria_label(full.clone())
            .h(height::control())
            .gap(space::XS)
            .children((!answer.is_empty()).then(|| {
                // Its picture stands in line with the text, not its round ground.
                div().ml((ICON - height::control()) / 2.).child(copy(
                    ("chat.copy", i),
                    "Copy the answer",
                    answer,
                ))
            }))
            .child(
                div()
                    .id(("chat.end.label", i))
                    .test_support()
                    .aria_label(shown.clone())
                    .aria_description(full.clone())
                    .min_w_0()
                    .when(turn.ok || failed, |d| {
                        d.invisible().group_hover(SAID, |s| s.visible())
                    })
                    .tooltip(tip(full))
                    .child(tiny(shown).faint()),
            );
        div().children(cut).child(line).into_any_element()
    }

    /// Why there is no whole answer.
    fn cut_off(&self, i: usize, at: At, stop: StopReason, cx: &App) -> Option<Happened> {
        let chat = self.session.read(cx);
        let name = chat.provider.short_name;
        let words = match stop {
            StopReason::EndTurn | StopReason::Cancelled => return None,
            StopReason::MaxTokens => "The answer was cut off at the limit of its length".into(),
            StopReason::MaxTurnRequests => {
                format!("{name} stopped at the limit of steps in one turn")
            }
            StopReason::Refusal => format!("{name} refused to answer this"),
        };
        let goes_on = stop != StopReason::Refusal
            && self.is_last(at, cx)
            && !chat.terminal
            && !chat.busy(cx)
            && crate::chat::connected(chat, cx);
        let line = happened(("chat.short", i), words).tone(Tone::Waits);
        Some(match goes_on {
            true => line.action(self.go_on(("chat.short.goOn", i), cx)),
            false => line,
        })
    }

    /// Everything about a turn, and what is worth a word: a model or an effort only when they are
    /// not those of the turn before.
    fn turn_words(&self, at: At, turn: &Ended<'_>, cx: &App) -> (Vec<String>, Vec<String>) {
        let chat = self.session.read(cx);
        let s = chat.sessions[at.0].read(cx);
        let cur = chat.current().map(|s| s.read(cx));
        let models = match cur.map(|s| &s.models[..]) {
            Some(m) if !m.is_empty() => m,
            _ => &s.models[..],
        };
        let labels =
            |c: &TurnConfig, m: &[Model]| turn_labels(c, if m.is_empty() { models } else { m });
        let last = |s: &Session, to: usize| {
            s.items[..to]
                .iter()
                .rev()
                .find_map(Ended::of)
                .map(|e| labels(e.config, &s.models))
        };
        let before = last(s, at.1).or_else(|| {
            let mut earlier = chat.sessions[..at.0].iter().rev();
            earlier.find_map(|s| last(s.read(cx), s.read(cx).items.len()))
        });
        let (model, effort) = labels(turn.config, &s.models);
        let (was_model, was_effort) = before.unwrap_or_else(|| self.chosen_labels(models, cx));
        let mut full = vec![];
        let mut short = vec![];
        for (now, was) in [(model, was_model), (effort, was_effort)] {
            short.extend(now.clone().filter(|_| was.is_some() && was != now));
            full.extend(now);
        }
        if let Some(ms) = turn.ms {
            let took = took_ms(ms);
            full.push(match turn.ok {
                true => format!("Done in {took}"),
                false => format!("Stopped after {took}"),
            });
            short.push(match turn.ok {
                true => took,
                false => format!("Stopped after {took}"),
            });
        }
        let total = turn
            .record
            .filter(|r| r.metrics.tokens.is_some())
            .map(|r| r.metrics.total_tokens())
            .filter(|&n| n > 0);
        if let Some(total) = total {
            let count = format!("{} tokens", kit::fmt::tokens(total));
            full.push(count.clone());
            short.push(count);
        }
        (full, short)
    }

    /// The model and the effort the chat works with.
    fn chosen_labels(&self, models: &[Model], cx: &App) -> (Option<String>, Option<String>) {
        let chat = self.session.read(cx);
        let opened = chat.current().map(|s| s.read(cx));
        let opened = opened.filter(|s| s.version.is_some());
        let model = opened
            .map_or(chat.model.as_deref(), |s| s.option("model"))
            .filter(|m| *m != "default")
            .map(|m| model_label(m, models));
        let effort = opened
            .map_or(chat.effort.as_deref(), |s| {
                s.option("effort").filter(|e| !e.is_empty())
            })
            .map(effort_label);
        (model, effort)
    }
}
