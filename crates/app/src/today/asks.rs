//! The card of each thing that waits, answered in place.

use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, SharedString, Styled, Window, div,
};
use kernel::calls::{ChatAction, CouncilAction};
use kernel::council::live;
use kernel::session::plan_loop::{StepState, StepView};
use kernel::waiting::{Entry, Kind};
use kernel::workspace::Workspace;
use kit::basis::row;
use kit::controls::{Button, State, button, mark};
use kit::patterns::{Ask, ask};
use kit::tokens::space;

use super::needs::{Need, What, lead, mission, restart};
use super::page::Today;
use crate::sessions::attention::Attention;
use crate::{chat, util, waiting};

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
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let open = |name: &str, label: String| {
            let key = need.key.clone();
            button(id(name, i), label)
                .quiet()
                .on_click(cx.listener(move |_, _, window, cx| open(&key, window, cx)))
        };
        let head = named.then(|| {
            let name = open("mission", mission(need.of.as_ref(), cx));
            row()
                .gap(space::XS)
                .pt(space::SM)
                .child(div().pl(space::XS).child(mark(State::Waiting)))
                .child(name.plain())
                .into_any_element()
        });
        let card = match &need.what {
            What::Entry(entry) => self.entry(i, entry, open("open", "Open".into()), cx),
            What::Stuck(Attention::Failed(chat)) => {
                Some(failed(i, chat, open("open", "Open".into()), cx))
            }
            What::Stuck(Attention::Plan(step)) => {
                let of = need.of.as_ref();
                let lead = of.and_then(|(scope, _)| lead(scope, &step.conductor, cx));
                Some(paused(i, step, lead, open("open", "Open".into())))
            }
            What::Stuck(Attention::Council(council)) => {
                Some(paused_council(i, council, open("open", "Open".into()), cx))
            }
            What::Stuck(Attention::Task(task)) => {
                let card = ask(id("task", i), task.title.clone());
                let card = match &task.why {
                    Some(why) => card.why(why.clone()),
                    None => card,
                };
                Some(card.answer(open("open", "Answer".into()).main()))
            }
        };
        let card = card.map(|card| card.into_any_element());
        head.into_iter().chain(card).collect()
    }

    fn entry(&self, i: usize, entry: &Entry, open: Button, cx: &mut Context<Self>) -> Option<Ask> {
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
                    cx,
                )?;
                Some(if online { card } else { card.answer(open) })
            }
            Kind::Fix { title, review, .. } => {
                let act = |name, label, merge| {
                    let entry = entry.clone();
                    button(id(name, i), label)
                        .on_click(move |_, _, cx| waiting::act_on_fix(&entry, merge, cx))
                };
                let card = ask(card_id, "Take this fix?")
                    .why(title.clone())
                    .exactly(review.branch.clone());
                let merge = act("fix.merge", "Merge", true).main();
                let merge = merge.disabled(!online || !review.mergeable);
                let drop = act("fix.drop", "Drop", false).disabled(!online);
                Some(card.answer(merge).answer(drop).answer(open))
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

fn open(key: &str, window: &mut Window, cx: &mut App) {
    let needs = super::needs::needs(cx);
    if let Some(need) = needs.iter().find(|need| need.key == key) {
        need.open(window, cx);
    }
}

fn failed(i: usize, entity: &Entity<chat::Chat>, open: Button, cx: &App) -> Ask {
    let chat = entity.read(cx);
    let why = chat.current().and_then(|s| match &s.read(cx).state {
        kernel::session::State::Ended(kernel::session::End::Crashed(said)) => {
            Some(util::clip(said.trim(), 240))
        }
        _ => None,
    });
    let topic = || chat.topic(cx).map(util::first_line);
    let key = chat.scope().ui_key("needs.failed", &[chat.id()]);
    let card = ask(SharedString::from(key), "The agent stopped");
    let card = match why.filter(|w| !w.is_empty()).or_else(topic) {
        Some(why) => card.why(why),
        None => card,
    };
    let again = entity.clone();
    let can = chat.can_restart(cx) && chat::connected(chat, cx);
    card.answer(
        button(id("restart", i), "Restart")
            .main()
            .disabled(!can)
            .on_click(move |_, _, cx| restart(&again, cx)),
    )
    .answer(open)
}

fn paused(i: usize, step: &StepView, lead: Option<Entity<chat::Chat>>, open: Button) -> Ask {
    let why = match &step.state {
        StepState::Paused(why) => why.clone(),
        _ => String::new(),
    };
    let item = util::short_text_paths(&step.step.item, Some(&step.repo), Some(160));
    let card = ask(
        SharedString::from(format!("today.plan.{}", step.step.plan)),
        format!("Step {} of {} is paused", step.step.index, step.total),
    )
    .why(why)
    .exactly(item);
    let Some(lead) = lead else {
        return card.answer(open);
    };
    let (go, stop, plan) = (lead.clone(), lead, step.step.plan.clone());
    let go = button(id("plan.go", i), "Go on")
        .main()
        .on_click(move |_, _, cx| {
            let prompt = format!("Resume the paused plan {plan} using resume_loop.");
            let action = ChatAction::Prompt {
                receipt: detached_core::backend::random(),
                prompt: prompt.into(),
                waits: false,
            };
            chat::command(&go, action, cx);
        });
    let stop = button(id("plan.stop", i), "Stop")
        .on_click(move |_, window, cx| chat::stop(&stop, window, cx));
    card.answer(go).answer(stop).answer(open)
}

fn paused_council(i: usize, council: &Entity<live::Council>, open: Button, cx: &App) -> Ask {
    let c = council.read(cx);
    let reason = c.state.paused.clone().unwrap_or_default();
    let card = ask(
        SharedString::from(format!("today.council.{}", c.run)),
        format!("{} is paused", c.title()),
    )
    .why(reason);
    let scope = c.scope().clone();
    let target = c.id();
    let online = Workspace::get(cx)
        .scope_in(&scope)
        .is_some_and(|s| s.is_connected());
    let go = button(id("council.go", i), "Go on")
        .main()
        .disabled(!online)
        .on_click(move |_, _, cx| {
            if let Some(scope) = Workspace::get(cx).scope_in(&scope) {
                let done = scope.council_action(cx, target.clone(), CouncilAction::Resume);
                kernel::spawn(cx, async move |cx| {
                    if let Err(e) = done.await {
                        cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
                    }
                })
                .detach();
            }
        });
    card.answer(go).answer(open)
}
