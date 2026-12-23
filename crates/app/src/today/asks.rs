//! The card of each thing that waits, answered in place.

use std::collections::{BTreeMap, HashMap};

use detached_core::backend::{Question, Tool};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, SharedString, Styled,
    Subscription, Window, div,
};
use kernel::calls::ChatAction;
use kernel::session::Answer;
use kernel::session::plan_loop::{StepState, StepView};
use kernel::waiting::{Entry, Kind};
use kit::basis::{row, small};
use kit::controls::{Button, FieldEvent, FieldState, State, button, field, mark};
use kit::patterns::{Ask, ask, choice};
use kit::tokens::space;

use super::needs::{Need, What, lead, mission, restart};
use super::page::Today;
use crate::sessions::attention::Attention;
use crate::{chat, util, waiting};

/// The lines of a command or a change that show; the chat has the rest.
const LINES: usize = 12;

/// The answers to one question before they are sent.
#[derive(Default)]
pub(super) struct Picked {
    options: Vec<usize>,
    own: Option<(Entity<FieldState>, Subscription)>,
}

impl Picked {
    fn words(&self, question: &Question, cx: &App) -> Option<String> {
        let own = self.own.as_ref();
        let own = own.map(|(field, _)| field.read(cx).value().trim().to_owned());
        let picked = self.options.iter().filter_map(|&o| question.options.get(o));
        let words: Vec<_> = picked
            .map(|o| o.label.clone())
            .chain(own.filter(|own| !own.is_empty()))
            .collect();
        (!words.is_empty()).then(|| words.join(", "))
    }
}

pub(super) type Picks = HashMap<String, Vec<Picked>>;

fn id(name: &str, i: usize) -> SharedString {
    format!("today.{name}.{i}").into()
}

/// What is asked, and the word that agrees to it.
fn words(tool: &Tool) -> (String, &'static str) {
    let input = |key: &str| Some(tool.input.as_ref()?[key].as_str()?.trim().to_owned());
    let title = tool.title.clone().unwrap_or_default();
    let (title, yes) = match tool.kind.as_deref() {
        Some(kernel::council::launch::KIND) => ("Start a Council?".into(), "Start"),
        Some(kernel::workset::assembly::KIND) => ("Add these worktrees?".into(), "Add worktrees"),
        Some(kernel::session::work::KIND) => ("Start a worker?".into(), "Start"),
        Some(kernel::session::plan_loop::KIND) if input("resume_reason").is_some() => {
            ("Go on with the plan?".into(), "Go on")
        }
        Some(kernel::session::plan_loop::KIND) => ("Start this plan?".into(), "Start"),
        Some(kernel::proc::DEFINE) => ("Add this process?".into(), "Allow once"),
        Some(kernel::finish::KIND) => ("Finish this mission?".into(), "Allow once"),
        Some(kernel::jira::ACT_KIND) => ("Update the issue?".into(), "Update"),
        Some(kernel::forge::ACT_KIND) if !title.is_empty() => {
            (format!("{}?", util::first_line(&title)), "Allow once")
        }
        Some("mission") => ("Start on this mission?".into(), "Start"),
        _ if tool.is_command() => ("Run this command?".into(), "Allow once"),
        _ => (format!("Allow {}?", tool.label()), "Allow once"),
    };
    (title, yes)
}

fn clipped(text: &str) -> String {
    match text.lines().nth(LINES) {
        Some(_) => text
            .lines()
            .take(LINES)
            .chain(["…"])
            .collect::<Vec<_>>()
            .join("\n"),
        None => text.trim_end().to_owned(),
    }
}

/// Exactly what would be done.
fn exactly(tool: &Tool, repo: &str) -> Option<String> {
    let diff = chat::ask_diff_in(tool, Some(repo)).map(|lines| chat::diff_text(&lines));
    let text = diff
        .or_else(|| chat::ask_input(tool).map(|(text, _)| text))
        .or_else(|| chat::tool_title_in(tool, Some(repo), None))?;
    Some(clipped(&text)).filter(|text| !text.trim().is_empty())
}

fn why(tool: &Tool) -> Option<String> {
    let said = tool.input.as_ref()?["description"].as_str()?.trim();
    (!said.is_empty()).then(|| util::clip(said, 240))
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
        };
        let card = card.map(|card| card.into_any_element());
        head.into_iter().chain(card).collect()
    }

    fn entry(&self, i: usize, entry: &Entry, open: Button, cx: &mut Context<Self>) -> Option<Ask> {
        let card_id = SharedString::from(waiting::key(entry));
        let online = entry
            .scope
            .as_ref()
            .is_none_or(|scope| chat::route(scope, cx).is_some_and(|route| route.is_connected()));
        let (ask_id, session) = match &entry.kind {
            Kind::Ask { id, session, .. } => (id, session.upgrade()?),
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
                return Some(card.answer(merge).answer(drop).answer(open));
            }
            Kind::Council { count, .. } => {
                let what = kit::fmt::count(*count, "finding", "findings");
                let card = ask(card_id, format!("Council found {what}"))
                    .why(waiting::checkout_name(entry, cx));
                return Some(card.answer(open.main()));
            }
        };
        let run = session.read(cx);
        let (tool, rule, questions) = waiting::ask_item(run, ask_id)?;
        if !questions.is_empty() {
            let questions = questions.to_vec();
            return Some(self.questions((i, ask_id), entry, &questions, online, cx));
        }
        let (title, yes) = words(tool);
        let always = rule.or_else(|| run.ask_rule(ask_id)).map(str::to_owned);
        let card = ask(card_id, title);
        let listed = run.ask_danger(ask_id).map(|d| format!("{}.", d.why));
        let card = match listed.or_else(|| why(tool)) {
            Some(why) => card.why(why),
            None => card,
        };
        let card = match exactly(tool, &entry.repo) {
            Some(exactly) => card.exactly(exactly),
            None => card,
        };
        if !online {
            return Some(card.why("Its machine cannot be reached").answer(open));
        }
        let act = |name, label: &'static str, answer| {
            let entry = entry.clone();
            button(id(name, i), label)
                .on_click(move |_, _, cx| _ = waiting::answer(&entry, answer, cx))
        };
        let card = match waiting::council_blocked(tool) {
            true => card,
            false => card.answer(act("allow", yes, Answer::Once).main()),
        };
        let card = match always {
            Some(rule) => card.answer(
                act("always", "Always allow", Answer::Always)
                    .tip(format!("From now on allows {rule}, with no question")),
            ),
            None => card,
        };
        Some(card.answer(act("deny", "Not now", Answer::Rejected).quiet()))
    }

    fn questions(
        &self,
        (i, ask_id): (usize, &str),
        entry: &Entry,
        questions: &[Question],
        online: bool,
        cx: &mut Context<Self>,
    ) -> Ask {
        let title = match questions {
            [one] => one.question.clone(),
            many => format!("{} questions", many.len()),
        };
        let mut card = ask(SharedString::from(waiting::key(entry)), title);
        for (q, question) in questions.iter().enumerate() {
            if questions.len() > 1 {
                let words = small(question.question.clone()).strong().wraps();
                card = card.child(div().px(space::SM).pt(space::SM).child(words));
            }
            card = card.children(self.choices((i, q), ask_id, question, cx));
        }
        if !online {
            return card.why("Its machine cannot be reached");
        }
        let ready = self.answers(ask_id, questions, cx).is_some();
        let (send, skip) = (entry.clone(), entry.clone());
        let send = button(id("answer", i), "Answer")
            .main()
            .disabled(!ready)
            .on_click(cx.listener(move |this, _, _, cx| this.send(&send, cx)));
        let skip = button(id("deny", i), "Skip")
            .quiet()
            .on_click(move |_, _, cx| _ = waiting::answer(&skip, Answer::Rejected, cx));
        card.answer(send).answer(skip)
    }

    fn choices(
        &self,
        (i, q): (usize, usize),
        ask_id: &str,
        question: &Question,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let picked = self.picks.get(ask_id).and_then(|p| p.get(q));
        let many = question.multi;
        let line = |name: String, label: String, on: bool| {
            let line = choice(SharedString::from(name), label).picked(on);
            if many { line.many() } else { line }
        };
        let mut rows = Vec::new();
        for (o, option) in question.options.iter().enumerate() {
            let on = picked.is_some_and(|p| p.options.contains(&o));
            let row = line(
                format!("today.option.{i}.{q}.{o}"),
                option.label.clone(),
                on,
            );
            let row = match option.description.is_empty() {
                true => row,
                false => row.note(option.description.clone()),
            };
            let ask = ask_id.to_owned();
            let row = row.on_click(cx.listener(move |this, _, _, cx| {
                let picked = this.picked(&ask, q);
                match picked.options.iter().position(|x| *x == o) {
                    Some(at) if many => _ = picked.options.remove(at),
                    _ if many => picked.options.push(o),
                    _ => (picked.options, picked.own) = (vec![o], None),
                }
                cx.notify();
            }));
            rows.push(row.into_any_element());
        }
        let own = picked.and_then(|p| p.own.as_ref());
        let ask = ask_id.to_owned();
        let row = line(
            format!("today.own.{i}.{q}"),
            "In my own words".into(),
            own.is_some(),
        );
        let row = row.on_click(cx.listener(move |this, _, window, cx| {
            this.own_words(&ask, q, many, window, cx);
        }));
        rows.push(row.into_any_element());
        if let Some((text, _)) = own {
            let words = SharedString::from(format!("today.words.{i}.{q}"));
            let text = field(words, text, "Your answer");
            rows.push(
                div()
                    .px(space::SM)
                    .pt(space::XS)
                    .child(text)
                    .into_any_element(),
            );
        }
        rows
    }

    fn picked(&mut self, ask: &str, q: usize) -> &mut Picked {
        let picks = self.picks.entry(ask.to_owned()).or_default();
        if picks.len() <= q {
            picks.resize_with(q + 1, Picked::default);
        }
        &mut picks[q]
    }

    fn own_words(
        &mut self,
        ask: &str,
        q: usize,
        many: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = self.picked(ask, q);
        if !many {
            picked.options.clear();
        }
        let id = ask.to_owned();
        let (text, _) = picked.own.get_or_insert_with(|| {
            let text = cx.new(|cx| FieldState::new(window, cx).placeholder("Your answer"));
            let typed = cx.subscribe(&text, move |this, _, event, cx| match event {
                FieldEvent::Change => cx.notify(),
                FieldEvent::PressEnter { .. } => {
                    let entry = kernel::waiting::Waiting::get(cx).ask(&id).cloned();
                    if let Some(entry) = entry {
                        this.send(&entry, cx);
                    }
                }
                _ => {}
            });
            (text, typed)
        });
        text.update(cx, |text, cx| text.focus(window, cx));
        cx.notify();
    }

    /// The words of every answer, once each question has one.
    fn answers(&self, ask: &str, all: &[Question], cx: &App) -> Option<BTreeMap<String, String>> {
        let picks = self.picks.get(ask)?;
        let answer = |(q, question): (usize, &Question)| {
            let words = picks.get(q)?.words(question, cx)?;
            Some((question.question.clone(), words))
        };
        all.iter().enumerate().map(answer).collect()
    }

    fn send(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let Kind::Ask { id, session, .. } = &entry.kind else {
            return;
        };
        let Some(session) = session.upgrade() else {
            return;
        };
        let answers = waiting::ask_item(session.read(cx), id)
            .and_then(|(_, _, questions)| self.answers(id, questions, cx));
        if let Some(answers) = answers {
            waiting::answer_questions(entry, answers, cx);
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
