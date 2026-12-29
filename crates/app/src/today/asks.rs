//! The card of each thing that waits, answered in place.

use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, SharedString, Styled, Window, div,
};
use kernel::calls::{ChatAction, FindingRef, FixAction};
use kernel::council::live;
use kernel::waiting::{Entry, Kind};
use kit::basis::row;
use kit::controls::{Button, State, button, mark};
use kit::patterns::{Ask, ask};
use kit::tokens::{space, width};

use super::needs::{Need, What, mission};
use super::page::Today;
use crate::sessions::attention::Attention;
use crate::{chat, council, util, waiting};

fn id(name: &str, i: usize) -> SharedString {
    format!("today.{name}.{i}").into()
}

impl Today {
    /// The mission's name over the first of its cards, then the card.
    pub(super) fn need(
        &self,
        i: usize,
        need: &Need,
        named: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let open = |name: &str, label: String| {
            let key = need.key.clone();
            button(id(name, i), label)
                .quiet()
                .on_click(cx.listener(move |_, _, _, cx| open(&key, cx)))
        };
        let head = named.then(|| {
            let name = mission(need.of.as_ref(), cx);
            let name = open("mission", name.clone()).tip(name);
            row()
                .gap(space::XS)
                .pt(space::SM)
                .child(div().pl(space::XS).child(mark(State::Waiting)))
                .child(name.plain().shrinks(width::page()))
                .into_any_element()
        });
        let card = match &need.what {
            What::Entry(entry) => self.entry(i, entry, open("open", "Open".into()), window, cx),
            What::Stuck(Attention::Failed(chat)) => {
                Some(failed(i, chat, open("open", "Open".into()), cx))
            }
            What::Stuck(Attention::Council(council)) => {
                Some(paused_council(i, council, open("open", "Open".into()), cx))
            }
            What::Stuck(Attention::Task(task)) => {
                let card = ask(id("task", i), task.title.clone());
                let card = match &task.why {
                    Some(why) => card.why(why.to_string()),
                    None => card,
                };
                Some(card.answer(open("open", "Answer".into()).main()))
            }
        };
        let card = card.map(|card| card.into_any_element());
        head.into_iter().chain(card).collect()
    }

    fn entry(
        &self,
        i: usize,
        entry: &Entry,
        open: Button,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Ask> {
        let card_id = SharedString::from(waiting::key(entry));
        let online = chat::entry_online(entry, cx);
        match &entry.kind {
            Kind::Ask { .. } => {
                let card = chat::ask_card(
                    ("today", i),
                    card_id,
                    entry,
                    &self.picks,
                    |this| &mut this.picks,
                    window,
                    cx,
                )?;
                Some(if online { card } else { card.answer(open) })
            }
            Kind::Fix {
                task,
                round,
                finding,
                title,
                review,
            } => {
                let finding = FindingRef::from([&*entry.repo, task, round, finding]);
                let act = {
                    let entry = entry.clone();
                    move |action: FixAction, cx: &mut App| {
                        if let Some(scope) = waiting::route(&entry, cx) {
                            council::act_on_fix(&scope, finding.clone(), action, cx);
                        }
                    }
                };
                let branch = review.branch.clone();
                let why = match review.mergeable {
                    true => title.clone(),
                    false => format!("{title}. {}", council::KEPT_FIX),
                };
                let card = ask(card_id, "Take this fix?")
                    .why(why)
                    .exactly(branch.clone());
                let take = review.mergeable.then(|| {
                    let act = act.clone();
                    let take = FixAction::Merge {
                        branch: branch.clone(),
                        head: review.head.clone(),
                        force: false,
                    };
                    council::take_it(id("fix.take", i))
                        .on_click(move |_, _, cx| act(take.clone(), cx))
                });
                let discard = FixAction::Discard {
                    branch: branch.clone(),
                };
                let away = move |_: &mut Window, cx: &mut App| act(discard.clone(), cx);
                let away = council::throw_away(id("fix.away", i), &branch, away);
                let answers = take.into_iter().chain([away]);
                let away = (!online).then_some("Its machine cannot be reached");
                let answers = answers.map(|b| b.grey(away));
                Some(answers.fold(card, Ask::answer).answer(open))
            }
            Kind::Council { count, .. } => {
                let what = kit::fmt::count(*count, "finding", "findings");
                let card = ask(card_id, format!("Council found {what}"));
                let card = card.why(waiting::checkout_name(entry, cx));
                Some(card.answer(open.main()))
            }
        }
    }
}

fn open(key: &str, cx: &mut App) {
    let needs = super::needs::needs(cx);
    if let Some(need) = needs.iter().find(|need| need.key == key) {
        need.open(cx);
    }
}

/// What went wrong with `chat`, and what was said of it.
fn went_wrong(chat: &chat::Chat, cx: &App) -> (&'static str, Option<String>) {
    use kernel::session::{End, Item, State};
    if let Some(error) = chat.preparing().and_then(|p| p.error.clone()) {
        return ("The mission could not begin", Some(error));
    }
    let run = chat.current().map(|s| s.read(cx));
    let said = run.and_then(|s| match &s.state {
        State::Ended(End::Crashed(said) | End::Failed(said)) => Some(said),
        State::Ended(_) => None,
        _ => s.items.iter().rev().find_map(|item| match item {
            Item::Error(said) => Some(said),
            _ => None,
        }),
    });
    let title = match run.map(|s| &s.state) {
        Some(State::Ended(_)) | None => "The agent stopped",
        Some(_) => "The agent could not answer",
    };
    (title, said.cloned())
}

fn failed(i: usize, entity: &Entity<chat::Chat>, open: Button, cx: &App) -> Ask {
    let chat = entity.read(cx);
    let (title, why) = went_wrong(chat, cx);
    let why = why.map(|said| util::clip(said.trim(), 240));
    let topic = || chat.topic(cx).map(util::row_line);
    let key = chat.scope().ui_key("needs.failed", &[chat.id()]);
    let card = ask(SharedString::from(key), title);
    let card = match why.filter(|w| !w.is_empty()).or_else(topic) {
        Some(why) => card.why(why),
        None => card,
    };
    let away = (!chat::connected(chat, cx)).then_some("Its machine cannot be reached");
    let again = entity.clone();
    let act = if chat.preparing().is_some() {
        button(id("prepare", i), "Try again")
            .grey(away)
            .on_click(move |_, _, cx| chat::command(&again, ChatAction::Prepare, cx))
    } else if chat.can_restart(cx) {
        button(id("restart", i), "Restart")
            .grey(away)
            .on_click(move |_, _, cx| chat::restart(&again, cx))
    } else {
        return card.answer(open.main());
    };
    card.answer(act.main()).answer(open)
}

fn paused_council(i: usize, council: &Entity<live::Council>, open: Button, cx: &App) -> Ask {
    let c = council.read(cx);
    let reason = c.state.paused.clone().unwrap_or_default();
    let card = ask(
        SharedString::from(format!("today.council.{}", c.run)),
        format!("{} is paused", c.title()),
    )
    .why(reason);
    let go = crate::council::go_on(id("council.go", i), council, cx).main();
    card.answer(go).answer(open)
}
